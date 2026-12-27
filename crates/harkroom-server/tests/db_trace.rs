//! `db_trace` — 잠금 대기와 풀 고갈을 일부러 만들어, 기다린 쪽·막은 쪽의 작업 이름이 남고 SQL 원문·값이 남지 않는지 실제 DB 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 줄 모으기(`tap`)가 프로세스에 하나라 시험 하나에서 차례로 본다.
use axum::extract::Path;
use axum::http::{Method, StatusCode};
use axum::routing::{get, post};
use harkroom_server::db_trace::{self, LockSpan};
use harkroom_server::http_metrics;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;

mod common;

/// 요청에 실어 보내는 값 — 어느 줄에도 나오면 안 된다.
const SECRET: &str = "hunter2-do-not-log";
const CLASS: i32 = 1_836_279_153;

async fn hold(pool: sqlx::PgPool, ms: u64) -> StatusCode {
    let run = async {
        let mut tx = pool.begin().await?;
        let mut span = LockSpan::ask(db_trace::LOCK_CHANNEL);
        sqlx::query("select pg_advisory_xact_lock($1, hashtext($2))")
            .bind(CLASS)
            .bind(SECRET)
            .execute(&mut *tx)
            .await?;
        span.got();
        tokio::time::sleep(Duration::from_millis(ms)).await;
        tx.commit().await
    };
    match run.await {
        Ok(()) => StatusCode::OK,
        Err(e) => {
            db_trace::kind(&e);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

fn find<'a>(lines: &'a [String], kind: &str, has: &[&str]) -> &'a String {
    lines
        .iter()
        .find(|l| l.starts_with(&format!("db-trace: {kind} ")) && has.iter().all(|h| l.contains(h)))
        .unwrap_or_else(|| panic!("no `{kind}` line with {has:?} in {lines:#?}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn stall_leaves_names_not_values() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    db_trace::install();
    db_trace::tap();
    // 운영 쓰기 풀과 같은 꼴 — 연결 2개, 빌리는 시한만 짧게.
    let pool = db_trace::with_work(
        PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_millis(1500)),
        "hk-write",
    )
    .connect_with(db_trace::options(&url, "hk-write").unwrap())
    .await
    .unwrap();
    let (p1, p2, p3, p4) = (pool.clone(), pool.clone(), pool.clone(), pool.clone());
    let app = axum::Router::new()
        .route(
            "/holder/{id}",
            post(move |_: Path<String>| hold(p1.clone(), 6_000)),
        )
        .route(
            "/waiter/{id}",
            post(move |_: Path<String>| hold(p2.clone(), 0)),
        )
        .route(
            "/starved/{id}",
            get(move |_: Path<String>| hold(p3.clone(), 0)),
        )
        .route(
            "/broken/{id}",
            get(move |_: Path<String>| async move {
                let e = sqlx::query("select $1::text::int")
                    .bind(SECRET)
                    .execute(&p4)
                    .await
                    .unwrap_err();
                db_trace::kind(&e);
                StatusCode::INTERNAL_SERVER_ERROR
            }),
        )
        .layer(axum::middleware::from_fn(http_metrics::observe));
    let base = format!("http://{}", common::serve(app).await);
    let call = |m: Method, path: &str| {
        let (base, path) = (base.clone(), format!("{path}/{SECRET}?token={SECRET}"));
        tokio::spawn(async move { common::send(&base, m, &path, &[], "").await.0 })
    };

    assert_eq!(call(Method::GET, "/broken").await.unwrap(), 500);
    let watch = tokio::spawn(db_trace::watch(
        url.clone(),
        None,
        vec![("write_pool_full", pool.clone())],
    ));
    let holder = call(Method::POST, "/holder");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let waiter = call(Method::POST, "/waiter");
    tokio::time::sleep(Duration::from_millis(300)).await;
    // 연결 2개가 다 나갔다 — 이 요청은 빌리지 못한다.
    assert_eq!(call(Method::GET, "/starved").await.unwrap(), 500);
    assert_eq!(holder.await.unwrap(), 200);
    assert_eq!(waiter.await.unwrap(), 200);
    // 키가 하나인 자문 잠금 — `classid` 가 대상 id 해시의 절반이라 숫자가 남으면 안 된다.
    let single = "select pg_advisory_xact_lock(hashtextextended($1, 0))";
    let mut first = pool.begin().await.unwrap();
    sqlx::query(single)
        .bind(SECRET)
        .execute(&mut *first)
        .await
        .unwrap();
    let p5 = pool.clone();
    let second = tokio::spawn(async move { sqlx::query(single).bind(SECRET).execute(&p5).await });
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    first.commit().await.unwrap();
    second.await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    watch.abort();

    let lines = db_trace::tapped();
    for l in &lines {
        println!("{l}");
    }
    let holder = "work=\"hk-write POST /holder/:id\"";
    let waiter = "work=\"hk-write POST /waiter/:id\"";
    find(
        &lines,
        "request failed",
        &["work=\"GET /broken/:id\"", "cause=db:22P02"],
    );
    find(
        &lines,
        "request failed",
        &["work=\"GET /starved/:id\"", "cause=pool_timeout"],
    );
    // 풀이 바닥난 동안에도 기다린 쪽과 막은 쪽이 한 줄에 남는다.
    let w = find(&lines, "lock wait", &["advisory:msg.channel_order"]);
    let (left, right) = w.split_once(" | by ").expect("blocker");
    assert!(left.contains(waiter), "{w}");
    assert!(right.contains(holder), "{w}");
    find(&lines, "lock wait ended", &[waiter]);
    find(&lines, "lock wait", &["lock=advisory:single waited_ms="]);
    find(&lines, "pool busy", &[holder, "idle in transaction"]);
    find(&lines, "pool busy", &[waiter, "wait=Lock:advisory"]);
    find(
        &lines,
        "lock span",
        &["work=\"POST /holder/:id\"", "lock=msg.channel_order"],
    );
    find(
        &lines,
        "slow sql",
        &[
            "work=\"POST /waiter/:id\"",
            "sql=\"select pg_advisory_xact_lock #",
        ],
    );
    for l in &lines {
        assert!(!l.contains("advisory:class:"), "해시가 남았다: {l}");
        assert!(!l.contains("hunter2"), "값이 남았다: {l}");
        assert!(
            !l.contains("hashtext") && !l.contains("$1"),
            "SQL 원문이 남았다: {l}"
        );
    }
}

/// 요청이 취소돼 DB 쪽 문장만 남아도, 막힌 연결의 이름은 그 요청이다.
#[tokio::test(flavor = "multi_thread")]
async fn canceled_request_keeps_its_name() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = db_trace::with_work(PgPoolOptions::new().max_connections(1), "hk-cancel")
        .connect_with(db_trace::options(&url, "hk-cancel").unwrap())
        .await
        .unwrap();
    let work = db_trace::scope("GET /slow/:id".into(), async {
        let _ = sqlx::query("select pg_sleep(2)").execute(&pool).await;
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(300), work)
            .await
            .is_err()
    );
    let other = sqlx::PgPool::connect(&url).await.unwrap();
    let n: i64 = sqlx::query_scalar(
        "select count(*) from pg_stat_activity where application_name = 'hk-cancel GET /slow/:id' and state = 'active'",
    )
    .fetch_one(&other)
    .await
    .unwrap();
    assert_eq!(n, 1);
}
