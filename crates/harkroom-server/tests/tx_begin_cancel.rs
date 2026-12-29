//! 트랜잭션을 여는 도중(`BEGIN` 의 답을 받기 전)에 요청이 끊겨도, 같은 연결을 이어 쓰는 다음 쓰기가 저장되는지 실제 DB 로 본다.
//! sqlx 0.9.0 은 이때 열린 트랜잭션을 그대로 풀에 돌려줬다 — 다음 쓰기는 성공으로 답하고도 커밋되지 않았다(0.9.1 에서 고침).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::db_trace;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use std::future::Future;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

const BEGIN_WITH: &str = "begin isolation level repeatable read read write";

/// 바쁜 기계에서는 `BEGIN` 의 답이 첫 poll 안에 와서 버릴 틈이 없을 때가 있다 — 그때는 되돌리고 다시 해 본다.
const MAX_TRIES: usize = 100;

/// `fut` 이 `n` 번째로 기다리게 된 자리에서 버린다. 그 전에 끝나면 결과를 준다.
async fn cancel_at<F: Future>(fut: F, n: usize) -> Option<F::Output> {
    let mut fut = pin!(fut);
    let mut waits = 0;
    std::future::poll_fn(move |cx| match fut.as_mut().poll(cx) {
        Poll::Ready(v) => Poll::Ready(Some(v)),
        Poll::Pending => {
            waits += 1;
            if waits >= n {
                Poll::Ready(None)
            } else {
                Poll::Pending
            }
        }
    })
    .await
}

/// 운영 쓰기 풀과 같은 꼴에 연결만 하나 — 끊긴 쪽이 쓰던 연결을 다음 쓰기가 반드시 이어받는다. 둘째는 풀 밖에서 읽는 연결이다.
async fn setup() -> Option<(PgPool, PgConnection)> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = db_trace::with_work(
        PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10)),
        "hk-write",
    )
    .connect(&url)
    .await
    .unwrap();
    let mut outside = PgConnection::connect(&url).await.unwrap();
    sqlx::query("create table if not exists tx_begin_cancel (label text primary key)")
        .execute(&mut outside)
        .await
        .unwrap();
    Some((pool, outside))
}

/// 풀로 한 줄을 쓰고, 다른 연결에서 그 줄이 보이는지 본다(커밋됐는가).
async fn next_write_is_saved(pool: &PgPool, outside: &mut PgConnection, label: &str) -> bool {
    let done = sqlx::query("insert into tx_begin_cancel (label) values ($1)")
        .bind(label)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        done.rows_affected(),
        1,
        "{label}: the write reports success"
    );
    sqlx::query_scalar("select exists(select 1 from tx_begin_cancel where label = $1)")
        .bind(label)
        .fetch_one(outside)
        .await
        .unwrap()
}

/// `BEGIN` 을 보내고 답을 받기 전에 버린다 — `begin` 과 `begin_with` 둘 다.
#[tokio::test]
async fn write_after_begin_cancelled_before_reply_is_saved() {
    let mut lost = Vec::new();
    for label in ["begin", "begin_with"] {
        // 앞 경우가 남긴 연결 상태가 섞이지 않게 풀을 새로 연다.
        let Some((pool, mut outside)) = setup().await else {
            return;
        };
        let mut conn = pool.acquire().await.unwrap();
        let mut cancelled = false;
        for _ in 0..MAX_TRIES {
            let finished = if label == "begin" {
                cancel_at(conn.begin(), 1).await
            } else {
                cancel_at(conn.begin_with(BEGIN_WITH), 1).await
            };
            let Some(tx) = finished else {
                cancelled = true;
                break;
            };
            tx.unwrap().rollback().await.unwrap();
        }
        assert!(
            cancelled,
            "{label}: never dropped while waiting for the reply"
        );
        drop(conn);
        if !next_write_is_saved(&pool, &mut outside, label).await {
            lost.push(label);
        }
    }
    assert!(lost.is_empty(), "writes lost after a cancelled {lost:?}");
}

/// `pool.begin()` 이 기다리는 자리마다(연결 빌리기 → `BEGIN`) 한 번씩 버려 본다.
#[tokio::test]
async fn write_after_pool_begin_cancelled_at_any_wait_is_saved() {
    let Some((pool, mut outside)) = setup().await else {
        return;
    };
    let mut lost = Vec::new();
    let mut n = 1;
    let mut tries = 1;
    loop {
        let finished = cancel_at(pool.begin(), n).await;
        let end = finished.is_some();
        if let Some(tx) = finished {
            tx.unwrap().rollback().await.unwrap();
        }
        if !next_write_is_saved(&pool, &mut outside, &format!("wait {n} try {tries}")).await {
            lost.push(n);
        }
        if end {
            // 한 번도 버리지 못하고 끝났으면 본 것이 없다 — 처음부터 다시.
            if n == 1 && tries < MAX_TRIES {
                tries += 1;
                continue;
            }
            break;
        }
        n += 1;
        assert!(n < 100, "pool.begin() never finished");
    }
    assert!(n > 1, "pool.begin() was never cancelled");
    assert!(
        lost.is_empty(),
        "writes lost after cancelling at wait {lost:?} of {n}"
    );
}
