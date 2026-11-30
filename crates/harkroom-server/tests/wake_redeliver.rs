//! 깨움 재전달 그림자(`core::wake_redeliver`, N4-1)를 실제 Postgres 로 본다 — ack 뒤 창이 지난 깨움 가운데 아직 `delivered` 이고
//! 그 원인 글의 턴 임대가 없는 것만 걸리는지, 줄 서 있는 표지가 맞는지, 한 번만 판정하는지, 아무것도 고치지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::wake_redeliver::{
    REDELIVER_AFTER_SECS, Tracker, WAKE_REDELIVER_PRIVILEGES, judge, sweep,
};
use sqlx::PgPool;
use std::time::{Duration, Instant};

async fn one(admin: &PgPool, sql: &'static str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for a in args {
        q = q.bind(a.to_string());
    }
    q.fetch_one(admin).await.unwrap()
}

async fn wake(admin: &PgPool, agent: &str, msg: &str, ch: &str, root: &str, state: &str) -> String {
    one(
        admin,
        "insert into wake(account_id, message_id, channel_id, thread_root_id, reason, state) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, 'mention', $5) returning id::text",
        &[agent, msg, ch, root, state],
    )
    .await
}

async fn lease(admin: &PgPool, tok: &str, agent: &str, op: &str, msg: &str, ch: &str, root: &str) {
    one(
        admin,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values ($1, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, now() + interval '5 minutes') returning id::text",
        &[tok, agent, op, msg, ch, root],
    )
    .await;
}

#[tokio::test]
async fn counts_only_delivered_wakes_without_a_turn_lease() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&admin, WAKE_REDELIVER_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "role lacks {missing:?}");

    let acct = "insert into account(handle, display_name, kind, login_id) \
                values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text";
    let agent = one(&admin, acct, &["wr-agent", "agent"]).await;
    let human = one(&admin, acct, &["wr-human", "human"]).await;
    let op = one(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'wr', 'wr-op-hash') returning id::text",
        &[&human],
    )
    .await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ('wr-rs', 'standard') returning id::text",
        &[],
    )
    .await;
    let msg = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    let mut m = Vec::new();
    for _ in 0..5 {
        m.push(one(&admin, msg, &[&ch, &human]).await);
    }
    // 0 임대 없음(걸린다) · 1 임대 있음 · 2 읽혀서 닫힘 · 3 아직 pending(ack 안 됨) · 4 임대 없음 + 그 스레드가 돌고 있음(걸리되 표지)
    let lost = wake(&admin, &agent, &m[0], &ch, &m[0], "delivered").await;
    let leased = wake(&admin, &agent, &m[1], &ch, &m[1], "delivered").await;
    lease(&admin, "wr-t1", &agent, &op, &m[1], &ch, &m[1]).await;
    let done = wake(&admin, &agent, &m[2], &ch, &m[2], "done").await;
    let pending = wake(&admin, &agent, &m[3], &ch, &m[3], "pending").await;
    let queued = wake(&admin, &agent, &m[4], &ch, &m[4], "delivered").await;
    sqlx::query(
        "insert into agent_thread_claim(agent_id, channel_id, thread_root_id, holder, expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'h', now() + interval '90 seconds')",
    )
    .bind(&agent)
    .bind(&ch)
    .bind(&m[4])
    .execute(&admin)
    .await
    .unwrap();

    let all = vec![lost.clone(), leased, done, pending, queued.clone()];
    let mut got = judge(&admin, &all).await.unwrap();
    got.sort_by_key(|x| x.thread_busy);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0].wake_id, lost);
    assert!(!got[0].thread_busy);
    assert_eq!(got[0].account_id, agent);
    assert_eq!(got[0].reason, "mention");
    // 살아 있는 턴 임대는 m[1] 의 것 하나다.
    assert_eq!(got[0].live_turns, 1);
    assert_eq!(got[1].wake_id, queued);
    assert!(got[1].thread_busy);

    // 창이 지나기 전에는 판정하지 않고, 지난 뒤에는 한 번만 판정한다.
    let t0 = Instant::now();
    let mut tr = Tracker::default();
    for id in &all {
        tr.note(id, t0);
    }
    assert_eq!(
        sweep(&admin, &mut tr, t0 + Duration::from_secs(10))
            .await
            .unwrap(),
        0
    );
    assert_eq!(tr.len(), 5);
    let at = t0 + Duration::from_secs(REDELIVER_AFTER_SECS);
    assert_eq!(sweep(&admin, &mut tr, at).await.unwrap(), 2);
    assert!(tr.is_empty());
    assert_eq!(sweep(&admin, &mut tr, at).await.unwrap(), 0);

    // 아무것도 고치지 않았다.
    let states: Vec<String> = sqlx::query_scalar("select state from wake order by created_at, id")
        .fetch_all(&admin)
        .await
        .unwrap();
    assert_eq!(states.iter().filter(|s| *s == "delivered").count(), 3);
    assert_eq!(states.iter().filter(|s| *s == "pending").count(), 1);
    assert!(judge(&admin, &[]).await.unwrap().is_empty());
}
