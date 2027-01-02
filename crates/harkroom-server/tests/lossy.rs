//! 잃어도 되는 쓰기의 풀(`lossy.rs`)을 디스크 저장이 느린 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//!
//! 저장이 느린 것은 이 DB 에만 거는 `commit_delay`(저장 앞에 100ms 쉼)로 만든다 — 이웃 시험의 DB 에는 닿지 않는다.
//! - 측정·접속 상태가 몰려도 글을 쓰는 풀은 곧바로 연결을 내준다. 몰린 쓰기도 모두 남는다.
//! - `synchronous_commit=off` 는 그 풀의 연결에만 걸린다.
use harkroom_server::core::{measure, relay_live};
use harkroom_server::loops::outbox_prune;
use sqlx::PgPool;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BURST: i64 = 400;

async fn setting(pool: &PgPool, name: &str) -> String {
    sqlx::query_scalar("select current_setting($1)")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn message_writes_get_a_connection_while_syncs_are_slow() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let (me, channel): (String, String) = sqlx::query_as(
        "with a as (insert into account(handle, display_name, kind, role) values ('lo-bot', 'lo-bot', 'agent', 'member') returning id), \
              c as (insert into channel(kind, name) values ('standard', 'lo') returning id) \
         select a.id::text, c.id::text from a, c",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into event_outbox(event, created_at) values ('{}', now() - interval '1 hour')",
    )
    .execute(&admin)
    .await
    .unwrap();
    for set in ["commit_delay = 100000", "commit_siblings = 0"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "do $$ begin execute format('alter database %I set {set}', current_database()); end $$"
        )))
        .execute(&admin)
        .await
        .unwrap();
    }

    // 운영의 쓰기 풀과 같은 크기. 시한은 짧게 둔다 — 못 얻으면 곧 드러나게.
    let write = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(1))
        .connect(&url)
        .await
        .unwrap();
    assert_eq!(setting(&write, "commit_delay").await, "100000");
    let lossy = harkroom_server::lossy::open(&url).await.unwrap();
    assert_eq!(setting(&lossy, "synchronous_commit").await, "off");
    assert_eq!(setting(&write, "synchronous_commit").await, "on");
    harkroom_server::lossy::enable(lossy);

    measure::enable(write.clone());
    for i in 0..BURST {
        measure::record(measure::Event {
            kind: measure::KIND_QUEUE_WAIT,
            value: Some(i),
            ..Default::default()
        });
    }
    let presence = relay_live::PresenceMark::new(
        write.clone(),
        None,
        Arc::new(|what, e| panic!("{what}: {e}")),
    );
    presence.mark(&me);
    let prune = {
        let w = write.clone();
        tokio::spawn(async move { outbox_prune::prune(&w).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;

    for i in 0..5 {
        let asked = Instant::now();
        let mut tx = write
            .begin()
            .await
            .unwrap_or_else(|e| panic!("message write {i} got no connection: {e}"));
        let waited = asked.elapsed();
        sqlx::query(
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user')",
        )
        .bind(&channel)
        .bind(&me)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert!(waited < Duration::from_millis(500), "waited {waited:?}");
    }

    assert_eq!(prune.await.unwrap().unwrap(), 1);
    let mut seen = (0_i64, 0_i64);
    for _ in 0..200 {
        seen = sqlx::query_as(
            "select (select count(*) from measure_event), (select count(*) from agent_presence)",
        )
        .fetch_one(&admin)
        .await
        .unwrap();
        if seen == (BURST, 1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(seen, (BURST, 1));
}
