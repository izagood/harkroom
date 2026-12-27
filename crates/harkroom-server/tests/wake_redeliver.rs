//! 깨움 재전달 그림자(`core::wake_redeliver`, N4-1)를 실제 Postgres 로 본다 — ack 뒤 창이 지난 깨움 가운데 아직 `delivered` 이고
//! 그 원인 글의 턴 임대가 없는 것만 걸리는지, 줄 서 있는 표지가 맞는지, 한 번만 판정하는지, 그림자는 아무것도 고치지 않는지.
//! 켬(R2): 놓친 깨움만 `pending` 으로 돌아가는지, 줄 선 깨움은 그대로인지, 임대가 선 깨움은 다시 안 가는지, 되풀이 상한에서 멈추는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::wake_redeliver::{
    MAX_REDELIVERS, Mode, REDELIVER_AFTER_SECS, Tracker, WAKE_REDELIVER_PRIVILEGES, judge,
    sweep_with,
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
        "insert into wake(origin, account_id, message_id, channel_id, thread_root_id, reason, state) \
         values ('human_post', $1::uuid, $2::uuid, $3::uuid, $4::uuid, 'mention', $5) returning id::text",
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
    let shadow = |_: &str| (Mode::Shadow, false);
    let early = sweep_with(&admin, &mut tr, t0 + Duration::from_secs(10), shadow)
        .await
        .unwrap();
    assert_eq!(early.missed, 0);
    assert_eq!(tr.len(), 5);
    let at = t0 + Duration::from_secs(REDELIVER_AFTER_SECS);
    let got = sweep_with(&admin, &mut tr, at, shadow).await.unwrap();
    assert_eq!(got.missed, 2);
    assert!(got.resent.is_empty());
    assert!(tr.is_empty());
    assert_eq!(
        sweep_with(&admin, &mut tr, at, shadow)
            .await
            .unwrap()
            .missed,
        0
    );
    // 꺼짐이면 걸려도 적지 않는다.
    tr.note(&lost, t0);
    assert_eq!(
        sweep_with(&admin, &mut tr, at, |_| (Mode::Off, false))
            .await
            .unwrap()
            .missed,
        0
    );

    // 아무것도 고치지 않았다.
    let states: Vec<String> = sqlx::query_scalar("select state from wake order by created_at, id")
        .fetch_all(&admin)
        .await
        .unwrap();
    assert_eq!(states.iter().filter(|s| *s == "delivered").count(), 3);
    assert_eq!(states.iter().filter(|s| *s == "pending").count(), 1);
    assert!(judge(&admin, &[]).await.unwrap().is_empty());

    // ── 켬(R2) ──
    let state = |id: String| {
        let admin = admin.clone();
        async move {
            sqlx::query_scalar::<_, String>("select state from wake where id = $1::uuid")
                .bind(id)
                .fetch_one(&admin)
                .await
                .unwrap()
        }
    };
    let on = |_: &str| (Mode::On, true);
    // 아무것도 돌리지 않는 다른 에이전트: 놓친 깨움 하나 + 임대가 선 깨움 하나(끝난 임대).
    let idle = one(&admin, acct, &["wr-idle", "agent"]).await;
    let m5 = one(&admin, msg, &[&ch, &human]).await;
    let m6 = one(&admin, msg, &[&ch, &human]).await;
    let missed = wake(&admin, &idle, &m5, &ch, &m5, "delivered").await;
    let ran = wake(&admin, &idle, &m6, &ch, &m6, "delivered").await;
    lease(&admin, "wr-t2", &idle, &op, &m6, &ch, &m6).await;
    sqlx::query("update secret_turn_lease set ended_at = now() where token_hash = 'wr-t2'")
        .execute(&admin)
        .await
        .unwrap();
    let mut tr = Tracker::default();
    for id in [&missed, &ran, &lost, &queued] {
        tr.note(id, t0);
    }
    let got = sweep_with(&admin, &mut tr, at, on).await.unwrap();
    // 놓친 것만 돌아간다. `lost` 는 그 에이전트가 다른 턴을 돌리고 있어(살아 있는 임대 1) 줄 선 것, `queued` 는 그 스레드가 돌고 있다.
    assert_eq!(got.resent, vec![missed.clone()]);
    assert_eq!(got.missed, 3, "resent 1 + queued 2");
    assert_eq!(state(missed.clone()).await, "pending");
    assert_eq!(state(ran.clone()).await, "delivered");
    assert_eq!(state(lost.clone()).await, "delivered");
    assert_eq!(state(queued.clone()).await, "delivered");
    // 줄 선 둘은 다음 창에 다시 본다. 되돌린 것은 다음 ack 가 다시 건다.
    assert_eq!(tr.len(), 2);
    assert_eq!(tr.counts(&missed), (1, 0));
    assert_eq!(tr.counts(&lost), (0, 1));

    // 다시 받았다고 답했는데도 임대가 없으면 상한까지 되돌리고 멈춘다.
    let mut at_n = at;
    for n in 2..=MAX_REDELIVERS + 1 {
        sqlx::query("update wake set state = 'delivered' where id = $1::uuid")
            .bind(&missed)
            .execute(&admin)
            .await
            .unwrap();
        let mut one_tr = Tracker::default();
        // 앞 회차의 수를 잇는다.
        for _ in 0..tr.counts(&missed).0 {
            one_tr.resent(&missed);
        }
        one_tr.note(&missed, at_n);
        at_n += Duration::from_secs(REDELIVER_AFTER_SECS);
        let got = sweep_with(&admin, &mut one_tr, at_n, on).await.unwrap();
        if n <= MAX_REDELIVERS {
            assert_eq!(got.resent, vec![missed.clone()], "try {n}");
            assert_eq!(state(missed.clone()).await, "pending");
            tr.resent(&missed);
        } else {
            assert!(got.resent.is_empty(), "capped");
            assert_eq!(got.missed, 1, "gave_up line");
            assert_eq!(state(missed.clone()).await, "delivered");
            assert_eq!(one_tr.counted(), 0);
        }
    }

    // 되돌린 뒤 임대가 서면(턴이 떴다) 다시 받았다는 답이 와도 더 보내지 않는다 — 같은 깨움으로 턴 둘이 안 선다.
    lease(&admin, "wr-t3", &idle, &op, &m5, &ch, &m5).await;
    sqlx::query("update secret_turn_lease set ended_at = now() where token_hash = 'wr-t3'")
        .execute(&admin)
        .await
        .unwrap();
    let mut tr = Tracker::default();
    tr.note(&missed, t0);
    let got = sweep_with(&admin, &mut tr, at, on).await.unwrap();
    assert!(got.resent.is_empty() && got.missed == 0);
    assert_eq!(state(missed).await, "delivered");
    assert_eq!(
        harkroom_server::core::wake_redeliver::revert(&admin, &ran)
            .await
            .unwrap(),
        0
    );

    // ── 되돌린 깨움 따라가기 ── 임대가 처음 보인 뒤 한 창을 더 보고 한 줄(`turned`, 임대 수)을 적는다. 아무것도 고치지 않는다.
    use harkroom_server::core::wake_redeliver::{FOLLOW_SETTLE_SECS, FollowEnd, follow_up};
    let m7 = one(&admin, msg, &[&ch, &human]).await;
    let w7 = wake(&admin, &idle, &m7, &ch, &m7, "delivered").await;
    let mut ft = Tracker::default();
    ft.note(&w7, t0);
    let got = sweep_with(&admin, &mut ft, at, on).await.unwrap();
    assert_eq!(got.resent, vec![w7.clone()]);
    assert_eq!((got.followed, ft.following()), (0, 1));
    // 임대가 없으면 기다린다.
    assert!(
        follow_up(&admin, &mut ft, at + Duration::from_secs(60))
            .await
            .unwrap()
            .is_empty()
    );
    lease(&admin, "wr-t4", &idle, &op, &m7, &ch, &m7).await;
    let seen = at + Duration::from_secs(100);
    assert!(follow_up(&admin, &mut ft, seen).await.unwrap().is_empty());
    assert_eq!(ft.following(), 1);
    let done = follow_up(
        &admin,
        &mut ft,
        seen + Duration::from_secs(FOLLOW_SETTLE_SECS),
    )
    .await
    .unwrap();
    assert_eq!(done, vec![(w7.clone(), FollowEnd::Turned, 1)]);
    assert_eq!(ft.following(), 0);
    assert_eq!(state(w7).await, "pending");
}
