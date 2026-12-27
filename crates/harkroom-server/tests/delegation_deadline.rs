//! 위임 기한 스윕(S5.4 L1, `loops/delegation_deadline.rs` — TS `createDelegationDeadlineSweeper`)을 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! 쓰기 풀은 `HARKROOM_TEST_WRITE_DATABASE_URL`(있으면 `DELEGATION_DEADLINE_PRIVILEGES` 만 가진 역할) — 권한이 모자라면 여기서 빨개진다.
use harkroom_server::core::wake_preempt::Preempted;
use harkroom_server::loops::delegation_deadline::{
    DELEGATION_DEADLINE_PRIVILEGES, DELEGATION_DEADLINE_SEQUENCE_PRIVILEGES, flush_updates_with,
    sweep,
};
use harkroom_server::loops::{GateResult, run_gated};
use serde_json::{Value, json};
use sqlx::PgPool;

/// 이 파일의 시험은 같은 DB 의 「대기 중 update」를 통째로 훑는다 — 서로의 줄을 가져가지 않게 하나씩 돈다.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn account(admin: &PgPool, handle: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(handle)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn message(
    admin: &PgPool,
    ch: &str,
    author: &str,
    root: Option<&str>,
    kind: &str,
    meta: Value,
) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5::jsonb) returning id::text",
    )
    .bind(ch)
    .bind(author)
    .bind(root)
    .bind(kind)
    .bind(meta.to_string())
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 기한이 지난 위임 하나(새 뿌리 글 + 위임 글 + 팀원 한 명). (뿌리, 위임 id, 위임 글 id).
async fn due(admin: &PgPool, ch: &str, lead: &str, member: &str) -> (String, String, String) {
    let root = message(admin, ch, lead, None, "user", json!({})).await;
    let msg = message(
        admin,
        ch,
        lead,
        Some(&root),
        "user",
        json!({ "kind": "delegation", "delegation": { "open": [member] } }),
    )
    .await;
    let d: String = sqlx::query_scalar(
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() - interval '1 minute') returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(ch)
    .bind(&root)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&d)
    .bind(member)
    .execute(admin)
    .await
    .unwrap();
    (root, d, msg)
}

/// (결말, 옛 멈춤 알림 찍힘, 위임 알림 찍힘, 기한이 미래인가).
async fn state(admin: &PgPool, d: &str) -> (Option<String>, bool, bool, bool) {
    sqlx::query_as(
        "select i.outcome, i.stalled_notified_at is not null, t.notified_at is not null, t.deadline_at > now() \
           from team_delegation t join team_delegation_item i on i.delegation_id = t.id where t.id = $1::uuid",
    )
    .bind(d)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn inbox(admin: &PgPool, who: &str, msg: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select reason from wake where account_id = $1::uuid and message_id = $2::uuid and state <> 'canceled' order by reason",
    )
    .bind(who)
    .bind(msg)
    .fetch_all(admin)
    .await
    .unwrap()
}

async fn events_since(admin: &PgPool, after: i64) -> Vec<Value> {
    sqlx::query_scalar("select event from event_outbox where id > $1 order by id")
        .bind(after)
        .fetch_all(admin)
        .await
        .unwrap()
}

async fn outbox_max(admin: &PgPool) -> i64 {
    sqlx::query_scalar("select coalesce(max(id), 0) from event_outbox")
        .fetch_one(admin)
        .await
        .unwrap()
}

fn woke(events: &[Value], who: &str) -> usize {
    events
        .iter()
        .filter(|e| e["type"] == "inbox.updated" && e["accountId"] == who)
        .count()
}

#[tokio::test]
async fn delegation_deadline_like_ts() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let _one = ONE_AT_A_TIME.lock().await;
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(
        &w,
        DELEGATION_DEADLINE_PRIVILEGES,
        DELEGATION_DEADLINE_SEQUENCE_PRIVILEGES,
    )
    .await
    .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    let lead = account(&admin, "alice").await;
    let bob = account(&admin, "bob.x-1").await;
    let carol = account(&admin, "carol").await;
    let dave = account(&admin, "dave").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('dd-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();

    // ── 옛 침묵 기한은 없다(D3) ──
    // 기한이 지났고 아무도 안 돈다 — v0 도 v1 도 닫지 않고, 밀지 않고, 위임자에게 알리지 않는다.
    let (_, silent, silent_msg) = due(&admin, &ch, &lead, &bob).await;
    let before = outbox_max(&admin).await;
    sweep(&w, false).await.unwrap();
    assert_eq!(state(&admin, &silent).await, (None, false, false, false));
    assert!(inbox(&admin, &lead, &silent_msg).await.is_empty());
    assert_eq!(woke(&events_since(&admin, before).await, &lead), 0);

    // ── v2 ──
    // 기한이 지난 위임 하나 더 — update 가 도는 스윕에서도 그대로 열려 있다.
    let (_, stalled, stalled_msg) = due(&admin, &ch, &lead, &carol).await;
    // 자동 닫힘은 없다: 결과가 온 뒤 7시간 조용해도 `reported` 그대로다(옛 idle 6시간 닫힘을 걷었다).
    let (_, idle, idle_msg) = due(&admin, &ch, &lead, &bob).await;
    sqlx::query(
        "update team_delegation set deadline_at = now() + interval '1 hour' where id = $1::uuid",
    )
    .bind(&idle)
    .execute(&admin)
    .await
    .unwrap();
    sqlx::query(
        "update team_delegation_item set outcome = 'reported', closed_at = now() - interval '7 hours', \
                last_activity_at = now() - interval '7 hours' where delegation_id = $1::uuid",
    )
    .bind(&idle)
    .execute(&admin)
    .await
    .unwrap();
    // 턴 끝 update: 팀원 글이 대기 중 2분 → 위임자에게 delegation_update, 횟수 +1.
    // 이미 40번 나간 의무여도 건너뛰지 않는다 — 옛 횟수 상한(40)은 걷었다.
    let (up_root, upd, _) = due(&admin, &ch, &lead, &dave).await;
    sqlx::query(
        "update team_delegation set deadline_at = now() + interval '1 hour' where id = $1::uuid",
    )
    .bind(&upd)
    .execute(&admin)
    .await
    .unwrap();
    let up_msg = message(&admin, &ch, &dave, Some(&up_root), "user", json!({})).await;
    sqlx::query(
        "update team_delegation_item set update_pending_message_id = $2::uuid, update_pending_at = now() - interval '2 minutes', \
                update_count = 40 \
          where delegation_id = $1::uuid",
    )
    .bind(&upd)
    .bind(&up_msg)
    .execute(&admin)
    .await
    .unwrap();

    // 자동 닫힘은 없다: 만든 지 25시간, 답 없음 → 열린 그대로다(옛 max_age 24시간 닫힘을 걷었다). 위임 글의 열린 목록도 그대로다.
    let (_, aged, aged_msg) = due(&admin, &ch, &lead, &bob).await;
    sqlx::query(
        "update team_delegation set created_at = now() - interval '25 hours', deadline_at = now() + interval '1 hour' \
          where id = $1::uuid",
    )
    .bind(&aged)
    .execute(&admin)
    .await
    .unwrap();

    let before = outbox_max(&admin).await;
    sweep(&w, true).await.unwrap();
    for (d, msg) in [(&silent, &silent_msg), (&stalled, &stalled_msg)] {
        assert_eq!(state(&admin, d).await, (None, false, false, false));
        assert!(inbox(&admin, &lead, msg).await.is_empty());
    }
    // 보고된 의무는 7시간이 지나도 닫히지 않고, 위임도 조용히 알린 것으로 찍히지 않는다.
    assert_eq!(
        state(&admin, &idle).await,
        (Some("reported".into()), false, false, true)
    );
    // 25시간 된 미결 의무도 그대로 열려 있다.
    assert_eq!(state(&admin, &aged).await, (None, false, false, true));
    for d in [&idle, &aged] {
        let reason: Option<String> = sqlx::query_scalar(
            "select closed_reason from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(d)
        .fetch_one(&admin)
        .await
        .unwrap();
        assert_eq!(reason, None);
    }
    assert!(inbox(&admin, &lead, &idle_msg).await.is_empty());
    assert!(inbox(&admin, &lead, &aged_msg).await.is_empty());
    // 위임 글의 열린 목록도 비지 않고, 그 글에 `message.updated` 도 나가지 않는다.
    let quiet = events_since(&admin, before).await;
    let aged_open: Value =
        sqlx::query_scalar("select meta->'delegation'->'open' from message where id = $1::uuid")
            .bind(&aged_msg)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(aged_open, json!([bob]));
    for msg in [&aged_msg, &idle_msg] {
        let updated = quiet
            .iter()
            .filter(|e| e["type"] == "message.updated" && e["message"]["id"] == msg.as_str())
            .count();
        assert_eq!(updated, 0, "{quiet:?}");
    }
    let still_open: Value =
        sqlx::query_scalar("select meta->'delegation'->'open' from message where id = $1::uuid")
            .bind(&stalled_msg)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(still_open, json!([carol]));
    assert_eq!(
        inbox(&admin, &lead, &up_msg).await,
        vec!["delegation_update".to_string()]
    );
    let (pending, count): (Option<String>, i32) = sqlx::query_as(
        "select update_pending_message_id::text, update_count from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(&upd)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!((pending, count), (None, 41));
    let ev = events_since(&admin, before).await;
    // update 한 번 — 옛 멈춤 알림은 없다.
    assert_eq!(woke(&ev, &lead), 1, "{ev:?}");

    // C5 조건 — 문지기 풀과 sweep 풀이 각각 연결 하나뿐이어도 돈다.
    let one = || {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_secs(3))
            .connect(&write_url)
    };
    let (gate1, work1) = (one().await.unwrap(), one().await.unwrap());
    let r = run_gated(&gate1, "delegation.deadline", || sweep(&work1, true)).await;
    assert!(matches!(r, GateResult::Ran), "{r:?}");
    assert_eq!(state(&admin, &silent).await.0, None);
}

/// 2분 전에 실린 대기 중 update 하나 — 열린 위임에 담당 글(`meta`)을 건다. (위임 id, 그 글 id).
async fn pending_update(
    admin: &PgPool,
    ch: &str,
    lead: &str,
    member: &str,
    meta: Value,
) -> (String, String) {
    let (root, d, _) = due(admin, ch, lead, member).await;
    let msg = message(admin, ch, member, Some(&root), "user", meta).await;
    sqlx::query(
        "update team_delegation_item set update_pending_message_id = $2::uuid, update_pending_at = now() - interval '2 minutes' \
          where delegation_id = $1::uuid",
    )
    .bind(&d)
    .bind(&msg)
    .execute(admin)
    .await
    .unwrap();
    (d, msg)
}

async fn pending_and_count(admin: &PgPool, d: &str) -> (Option<String>, i32) {
    sqlx::query_as(
        "select update_pending_message_id::text, update_count from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(d)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// V3 — 스위치가 켜지면 진행 소식(결과 글이 아닌 update)은 위임자를 깨우지 않고, 결과 글은 그대로 깨운다. 꺼지면 둘 다 깨운다.
#[tokio::test]
async fn progress_news_does_not_wake_the_lead_when_switched_on() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let _one = ONE_AT_A_TIME.lock().await;
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let lead = account(&admin, "v3-lead").await;
    let m1 = account(&admin, "v3-m1").await;
    let m2 = account(&admin, "v3-m2").await;
    let m3 = account(&admin, "v3-m3").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('dd-v3', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();

    // 켬: 진행 소식 하나, 결과 글 하나.
    let (news, news_msg) = pending_update(&admin, &ch, &lead, &m1, json!({})).await;
    let (late, late_msg) =
        pending_update(&admin, &ch, &lead, &m2, json!({ "kind": "report" })).await;
    let mut tx = w.begin().await.unwrap();
    let mut out = Preempted::default();
    flush_updates_with(&mut tx, &mut out, |_| (true, false))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // 진행 소식: 대기 표시는 비고, inbox·깨움·횟수는 그대로.
    assert_eq!(pending_and_count(&admin, &news).await, (None, 0));
    assert!(inbox(&admin, &lead, &news_msg).await.is_empty());
    // 결과 글: 옛 동작 그대로 위임자를 깨운다.
    assert_eq!(pending_and_count(&admin, &late).await, (None, 1));
    assert_eq!(
        inbox(&admin, &lead, &late_msg).await,
        vec!["delegation_update".to_string()]
    );
    assert_eq!(out.woke.iter().filter(|a| **a == lead).count(), 1);

    // 꺼짐: 진행 소식도 옛 동작 그대로 깨운다.
    let (old, old_msg) = pending_update(&admin, &ch, &lead, &m3, json!({})).await;
    let mut tx = w.begin().await.unwrap();
    let mut out = Preempted::default();
    flush_updates_with(&mut tx, &mut out, |_| (false, false))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(pending_and_count(&admin, &old).await, (None, 1));
    assert_eq!(
        inbox(&admin, &lead, &old_msg).await,
        vec!["delegation_update".to_string()]
    );
    assert_eq!(out.woke, vec![lead.clone()]);
}

/// 스위치는 위임자마다 읽는다 — 시험 계정이 위임자인 줄만 걷히고, 같은 훑기의 다른 위임자는 옛 동작 그대로 깬다.
#[tokio::test]
async fn the_progress_switch_is_read_per_lead() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let _one = ONE_AT_A_TIME.lock().await;
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let tried = account(&admin, "v3t-tried").await;
    let other = account(&admin, "v3t-other").await;
    let m1 = account(&admin, "v3t-m1").await;
    let m2 = account(&admin, "v3t-m2").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('dd-v3t', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let (a, a_msg) = pending_update(&admin, &ch, &tried, &m1, json!({})).await;
    let (b, b_msg) = pending_update(&admin, &ch, &other, &m2, json!({})).await;
    let mut tx = w.begin().await.unwrap();
    let mut out = Preempted::default();
    flush_updates_with(&mut tx, &mut out, |lead| (lead == tried, lead == tried))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(pending_and_count(&admin, &a).await, (None, 0));
    assert!(inbox(&admin, &tried, &a_msg).await.is_empty());
    assert_eq!(pending_and_count(&admin, &b).await, (None, 1));
    assert_eq!(
        inbox(&admin, &other, &b_msg).await,
        vec!["delegation_update".to_string()]
    );
    assert_eq!(out.woke, vec![other.clone()]);
}
