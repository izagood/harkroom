//! 무거운 읽기의 자리(`core/read_gate.rs`)를 실제 Postgres 와 라우트로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! - 스레드 글 목록·받은함·검색이 한꺼번에 몰려 모두 막혀도 인증은 읽기 풀에서 연결을 얻는다.
//! - 막힌 것이 풀리면 기다리던 조회도 모두 답을 받는다.
//! - 자리는 그 자리로 빌린 연결이 풀에 돌아온 뒤에 난다.
//! - 목록 조회가 제 자리를 다 써도 에이전트의 `inbox.poll` 은 바로 끝난다.
mod common;

use axum::http::{HeaderMap, Method};
use harkroom_server::auth::{Account, AuthPools, Resolved, hash_token, resolve_with};
use harkroom_server::core::mcp::inbox_poll;
use harkroom_server::core::wake_origin::{Stamp, WakeOrigin};
use harkroom_server::core::wake_write::write_now;
use harkroom_server::core::{inbox_rest, msg_list, search_rest};
use harkroom_server::inbox_today;
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

/// 운영의 읽기 풀과 같은 크기.
const POOL: u32 = 4;
/// 목록과 검색이 함께 쥐는 연결 · 거기에 에이전트 폴까지 더한 연결.
const LISTS: i64 = 2;
const SEATED: i64 = 3;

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

/// 잠금을 기다리는 읽기 풀 연결이 `want` 개가 될 때까지 기다렸다가, 조금 더 두고 다시 세어 돌려준다.
async fn settled(pool: &PgPool, want: i64) -> i64 {
    for _ in 0..80 {
        if stuck(pool).await >= want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    stuck(pool).await
}

struct World {
    admin: PgPool,
    read: PgPool,
    me: String,
    agent: Account,
    base: String,
    thread: String,
}

impl World {
    /// 사람 하나·글 하나·그 글로 불린 에이전트 하나와 목록·받은함·검색 라우트. DB 가 없으면 `None`.
    async fn new() -> Option<Self> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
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
        let agent = one(
            &admin,
            "insert into account(handle, display_name, kind) values ('rg-a', 'rg-a', 'agent') returning id::text",
            &[],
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
        let mut tx = admin.begin().await.unwrap();
        sqlx::query("insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'mention')")
            .bind(&agent)
            .bind(&root)
            .execute(&mut *tx)
            .await
            .unwrap();
        let stamp = Stamp::unknown(WakeOrigin::HumanReply);
        write_now(&mut tx, &root, std::slice::from_ref(&agent), &stamp)
            .await
            .unwrap();
        tx.commit().await.unwrap();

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
        Some(World {
            base: format!("http://{}", common::serve(app).await),
            thread: format!("/channels/{ch}/messages?thread={root}"),
            agent: Account {
                id: agent,
                handle: "rg-a".into(),
                display_name: "rg-a".into(),
                kind: "agent".into(),
                is_admin: false,
                role: "member".into(),
                status: "active".into(),
                status_text: None,
                avatar_attachment_id: None,
            },
            admin,
            read,
            me,
        })
    }

    /// 표 하나를 잠가 그것을 읽는 조회를 멈춘다 — 느린 디스크 대신이다.
    async fn lock(&self, sql: &'static str) -> sqlx::Transaction<'static, sqlx::Postgres> {
        let mut tx = self.admin.begin().await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx
    }

    fn ask(&self, path: &str) -> tokio::task::JoinHandle<u16> {
        let (base, path) = (self.base.clone(), path.to_owned());
        tokio::spawn(async move {
            let h = [("authorization", "Bearer rg-s")];
            common::send(&base, Method::GET, &path, &h, "")
                .await
                .0
                .as_u16()
        })
    }

    fn poll(&self) -> tokio::task::JoinHandle<Option<String>> {
        let (read, agent) = (self.read.clone(), self.agent.clone());
        tokio::spawn(async move { inbox_poll::answer(&read, &agent, &serde_json::json!({})).await })
    }

    async fn signs_in(&self) {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer rg-s".parse().unwrap());
        for _ in 0..5 {
            match resolve_with(&self.read, None, &h, true).await {
                Ok(Resolved::Ok(a)) => assert_eq!(a.account.unwrap().id, self.me),
                Ok(_) => panic!("not signed in"),
                Err(e) => panic!("auth could not get a connection: {e}"),
            }
        }
    }
}

const LOCK_MESSAGE: &str = "lock table message in access exclusive mode";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auth_gets_a_connection_while_heavy_reads_are_stuck() {
    let Some(w) = World::new().await else { return };
    // 글 표를 잠가 무거운 조회를 모두 멈춘다. 인증은 이 표를 읽지 않는다.
    let lock = w.lock(LOCK_MESSAGE).await;
    // 한 번에 하나씩 보낸다 — 앞의 것이 멈춘 뒤에 다음 것의 인증이 지나가게.
    let mut lists = vec![];
    let mut searches = vec![];
    let mut polls = vec![];
    for i in 0..4 {
        lists.push(w.ask(&w.thread));
        lists.push(w.ask("/inbox"));
        polls.push(w.poll());
        if i < 2 {
            searches.push(w.ask("/search?q=hello"));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(settled(&w.admin, SEATED).await, SEATED);
    w.signs_in().await;

    lock.rollback().await.unwrap();
    for t in lists {
        assert_eq!(t.await.unwrap(), 200);
    }
    for t in polls {
        assert!(t.await.unwrap().is_some());
    }
    // 검색은 제 시한(2초)이 짧아 503 으로 끝났을 수 있다 — 500 만 아니면 된다.
    for t in searches {
        let s = t.await.unwrap();
        assert!(s == 200 || s == 503, "search answered {s}");
    }
}

/// 자리는 연결이 돌아온 뒤에 난다 — 요청이 먼저 끝나도 같은 수만 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_is_freed_after_its_connection_returns() {
    let Some(w) = World::new().await else { return };
    let lock = w.lock(LOCK_MESSAGE).await;
    let first = [w.ask(&w.thread), w.ask("/inbox")];
    assert_eq!(settled(&w.admin, LISTS).await, LISTS);
    for t in &first {
        t.abort();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let next = [w.ask(&w.thread), w.ask("/inbox")];
    // 뒤의 둘이 연결을 더 쥘 틈을 준 다음 센다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    w.signs_in().await;
    assert_eq!(stuck(&w.admin).await, LISTS);

    lock.rollback().await.unwrap();
    for t in next {
        assert_eq!(t.await.unwrap(), 200);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_poll_does_not_wait_for_stuck_lists() {
    let Some(w) = World::new().await else { return };
    // 받은함 목록만 읽는 표 — 폴은 이 표를 읽지 않는다.
    let lock = w
        .lock("lock table permission_request in access exclusive mode")
        .await;
    let lists = [(); 2].map(|_| {
        let (read, me) = (w.read.clone(), w.me.clone());
        tokio::spawn(async move { inbox_today::open_body(&read, &me, true, false).await })
    });
    assert_eq!(settled(&w.admin, LISTS).await, LISTS);
    let got = tokio::time::timeout(Duration::from_secs(2), w.poll())
        .await
        .expect("poll waited for the lists")
        .unwrap()
        .expect("poll answered");
    assert!(got.contains("hello gate"), "{got}");
    w.signs_in().await;

    lock.rollback().await.unwrap();
    for t in lists {
        assert!(t.await.unwrap().is_ok());
    }
}
