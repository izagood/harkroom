//! 무거운 읽기의 자리(`core/read_gate.rs`)를 실제 Postgres 와 라우트로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! - 스레드 글 목록·받은함·검색이 한꺼번에 몰려 모두 막혀도 인증은 읽기 풀에서 연결을 얻는다.
//! - 막힌 것이 풀리면 기다리던 조회도 모두 답을 받는다.
mod common;

use axum::http::{HeaderMap, Method};
use harkroom_server::auth::{AuthPools, Resolved, hash_token, resolve_with};
use harkroom_server::core::{inbox_rest, msg_list, read_gate, search_rest};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

/// 운영의 읽기 풀과 같은 크기.
const POOL: u32 = 4;

async fn one(pool: &PgPool, sql: &'static str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

/// `message` 를 읽다 잠금을 기다리는 읽기 풀 연결 수.
async fn stuck(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "select count(*) from pg_stat_activity where datname = current_database() \
           and application_name = 'gate-read' and wait_event_type = 'Lock'",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auth_gets_a_connection_while_heavy_reads_are_stuck() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let read = sqlx::postgres::PgPoolOptions::new()
        .max_connections(POOL)
        .acquire_timeout(Duration::from_secs(1))
        .connect_with(
            url.parse::<sqlx::postgres::PgConnectOptions>()
                .unwrap()
                .application_name("gate-read"),
        )
        .await
        .unwrap();
    let me = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id, role) values ('rg', 'rg', 'human', 'rg', 'member') returning id::text",
        &[],
    )
    .await;
    one(
        &admin,
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day') returning 'ok'",
        &[&hash_token("rg-s"), &me],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(kind, name) values ('standard', 'rg') returning id::text",
        &[],
    )
    .await;
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hello gate', 'user') returning id::text",
        &[&ch, &me],
    )
    .await;

    let auth = || AuthPools {
        read: read.clone(),
        write: None,
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let app = msg_list::routes(read.clone(), auth(), cors.clone())
        .router
        .merge(
            inbox_rest::routes(
                inbox_rest::InboxRestState { pool: read.clone() },
                auth(),
                cors.clone(),
            )
            .router,
        )
        .merge(
            search_rest::routes(
                search_rest::SearchState { pool: read.clone() },
                auth(),
                cors,
            )
            .router,
        );
    let base = format!("http://{}", common::serve(app).await);

    // 글 표를 잠가 무거운 조회를 모두 멈춘다 — 느린 디스크 대신이다. 인증은 이 표를 읽지 않는다.
    let mut lock = admin.begin().await.unwrap();
    sqlx::query("lock table message in access exclusive mode")
        .execute(&mut *lock)
        .await
        .unwrap();
    let thread = format!("/channels/{ch}/messages?thread={root}");
    let ask = |path: String| {
        let base = base.clone();
        tokio::spawn(async move {
            common::send(
                &base,
                Method::GET,
                &path,
                &[("authorization", "Bearer rg-s")],
                "",
            )
            .await
            .0
            .as_u16()
        })
    };
    // 한 번에 하나씩 보낸다 — 앞의 것이 멈춘 뒤에 다음 것의 인증이 지나가게.
    let mut lists = vec![];
    let mut searches = vec![];
    for i in 0..4 {
        lists.push(ask(thread.clone()));
        lists.push(ask("/inbox".into()));
        if i < 2 {
            searches.push(ask("/search?q=hello".into()));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    for _ in 0..40 {
        if stuck(&admin).await >= read_gate::HEAVY_CONCURRENCY as i64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(stuck(&admin).await >= read_gate::HEAVY_CONCURRENCY as i64);

    let mut h = HeaderMap::new();
    h.insert("authorization", "Bearer rg-s".parse().unwrap());
    for _ in 0..5 {
        match resolve_with(&read, None, &h, true).await {
            Ok(Resolved::Ok(a)) => assert_eq!(a.account.unwrap().id, me),
            Ok(_) => panic!("not signed in"),
            Err(e) => panic!("auth could not get a connection: {e}"),
        }
    }

    lock.rollback().await.unwrap();
    for t in lists {
        assert_eq!(t.await.unwrap(), 200);
    }
    // 검색은 제 시한(2초)이 짧아 503 으로 끝났을 수 있다 — 500 만 아니면 된다.
    for t in searches {
        let s = t.await.unwrap();
        assert!(s == 200 || s == 503, "search answered {s}");
    }
}
