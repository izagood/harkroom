//! 거절 기록·권한 요청에 하루 상한이 없다(소유자 결정 2026-12-04, 「상한을 아예 없애」)를 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
//!
//! 재현: 24시간 창에 거절 기록 20행(쓴·버린 행 포함)이 차 있으면 예전에는 새 기록이 안 생겨 카드용 `denialId` 가
//! 나오지 않았고, 권한 요청 20행이면 `message.ask` 가 `too_many` 로 막혔다. 이제는 둘 다 새 줄이 생긴다.
use harkroom_server::core::merge_checks::record_card_denial;
use harkroom_server::core::permission_card::{NewRequest, open_request};
use sqlx::PgPool;

const NOW: &str = "2026-03-02T12:00:00.000Z";
const THREAD: &str = "00000000-0000-0000-0000-0000000000d1";
const LEASE: &str = "00000000-0000-0000-0000-0000000000d2";

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

async fn agent_and_channel(pool: &PgPool, tag: &str) -> (String, String) {
    let agent: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(format!("nocap_{tag}"))
    .fetch_one(pool)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("nocap-{tag}"))
    .fetch_one(pool)
    .await
    .unwrap();
    (agent, ch)
}

/// `minutes_ago` 분 전에 만든 거절 기록 한 줄. `state` 는 live·used·obsoleted.
async fn seed_denial(pool: &PgPool, agent: &str, ch: &str, pr: i32, minutes_ago: i32, state: &str) {
    sqlx::query(
        "insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, created_at, expires_at, reason, used_at, obsoleted_at) \
         values ($1::uuid, 'repo:o/seed', $2, 'seedhead', $3::uuid, $4::uuid, $5::uuid, \
                 $6::timestamptz - make_interval(mins => $7), $6::timestamptz + interval '1 day', 'no_mandate_line', \
                 case when $8 = 'used' then $6::timestamptz end, case when $8 = 'obsoleted' then $6::timestamptz end)",
    )
    .bind(agent)
    .bind(pr)
    .bind(ch)
    .bind(THREAD)
    .bind(LEASE)
    .bind(NOW)
    .bind(minutes_ago)
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
}

async fn deny(pool: &PgPool, agent: &str, ch: &str, pr: i64, head: &str) -> String {
    record_card_denial(
        pool,
        agent,
        "repo:o/r",
        ch,
        THREAD,
        LEASE,
        pr,
        head,
        "no_mandate_line",
        NOW,
    )
    .await
    .unwrap()
}

const HEAD_A: &str = "0123456789abcdef0123456789abcdef01234567";
const HEAD_B: &str = "fedcba9876543210fedcba9876543210fedcba98";

#[tokio::test]
async fn full_window_of_denials_still_records() {
    let Some(pool) = pool().await else { return };
    let (agent, ch) = agent_and_channel(&pool, "deny").await;
    // 운영 실측 모양(12-04 16:57 KST): 창 안 20행 — 쓴 것·버린 것이 대부분이고 살아 있는 것도 있다. 그 위에 살아 있는 행 10 더.
    for i in 0..8 {
        seed_denial(&pool, &agent, &ch, 100 + i, 60 + i, "used").await;
    }
    for i in 0..9 {
        seed_denial(&pool, &agent, &ch, 200 + i, 90 + i, "obsoleted").await;
    }
    for i in 0..13 {
        seed_denial(&pool, &agent, &ch, 300 + i, 30 + i, "live").await;
    }
    let id = deny(&pool, &agent, &ch, 7, HEAD_A).await;
    assert!(!id.is_empty());
}

#[tokio::test]
async fn same_pr_head_reuses_and_new_head_obsoletes() {
    let Some(pool) = pool().await else { return };
    let (agent, ch) = agent_and_channel(&pool, "reuse").await;
    // 남는 방어: 같은 스레드·PR·head·사유는 같은 기록을 다시 쓰고, 새 head 는 앞 기록을 버린다 — 살아 있는 행은 PR 마다 하나.
    let a1 = deny(&pool, &agent, &ch, 9, HEAD_A).await;
    let a2 = deny(&pool, &agent, &ch, 9, HEAD_A).await;
    assert_eq!(a1, a2, "same PR·head·code must reuse the row");
    let b = deny(&pool, &agent, &ch, 9, HEAD_B).await;
    assert_ne!(a1, b);
    let live: i64 = sqlx::query_scalar(
        "select count(*) from merge_denial where agent_id = $1::uuid and pr_number = 9 \
           and used_at is null and obsoleted_at is null",
    )
    .bind(&agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live, 1, "a new head obsoletes the old row");
}

async fn seed_request(pool: &PgPool, agent: &str, ch: &str, status: &str) {
    sqlx::query(
        "insert into permission_request (agent_id, kind, target, reason, channel_id, thread_root_id, status, created_at, expires_at) \
         values ($1::uuid, 'tool', 'Bash(nocap seed:*)', 'r', $2::uuid, $3::uuid, $4, \
                 $5::timestamptz - interval '1 hour', $5::timestamptz + interval '1 day')",
    )
    .bind(agent)
    .bind(ch)
    .bind(THREAD)
    .bind(status)
    .bind(NOW)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn full_day_of_requests_still_opens() {
    let Some(pool) = pool().await else { return };
    let (agent, ch) = agent_and_channel(&pool, "preq").await;
    // 운영 실측: approved_once 8 · granted 10 · obsolete 1 · pending 1 = 20. 그 위에 기다리는·거절된 요청 10 더.
    for (status, n) in [
        ("approved_once", 8),
        ("granted", 10),
        ("obsolete", 1),
        ("pending", 6),
        ("denied", 5),
    ] {
        for _ in 0..n {
            seed_request(&pool, &agent, &ch, status).await;
        }
    }
    let mut tx = pool.begin().await.unwrap();
    let id = open_request(
        &mut tx,
        &NewRequest {
            kind: "tool",
            agent: &agent,
            target: "Bash(nocap new:*)",
            reason: "again",
            warnings: &[],
            channel: &ch,
            thread: THREAD,
            denial: None,
            mandate: None,
            asker: None,
            now: NOW,
            expires: "2026-03-03T12:00:00.000Z",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(!id.is_empty());
}
