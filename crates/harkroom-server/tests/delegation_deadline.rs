//! 위임 기한 스윕(S5.4 L1, `loops/delegation_deadline.rs` — TS `createDelegationDeadlineSweeper`)을 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! 쓰기 풀은 `HARKROOM_TEST_WRITE_DATABASE_URL`(있으면 `DELEGATION_DEADLINE_PRIVILEGES` 만 가진 역할) — 권한이 모자라면 여기서 빨개진다.
use harkroom_server::loops::delegation_deadline::{
    DELEGATION_DEADLINE_PRIVILEGES, DELEGATION_DEADLINE_SEQUENCE_PRIVILEGES, sweep,
};
use harkroom_server::loops::{GateResult, run_gated};
use serde_json::{Value, json};
use sqlx::PgPool;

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
    // 기한이 지난 위임 하나 더 — 자동 닫힘·update 가 도는 스윕에서도 그대로 열려 있다.
    let (_, stalled, stalled_msg) = due(&admin, &ch, &lead, &carol).await;
    // 자동 닫힘(idle): 결과가 온 뒤 7시간 조용 → closed/idle, 위임은 조용히 알린 것으로.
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

    // 자동 닫힘(max_age): 만든 지 25시간, 답 없음 → closed/max_age. 위임 글의 열린 목록도 비운다.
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
    assert_eq!(
        state(&admin, &idle).await,
        (Some("closed".into()), false, true, true)
    );
    let reason: Option<String> = sqlx::query_scalar(
        "select closed_reason from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(&idle)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(reason.as_deref(), Some("idle"));
    // 자동 닫힘은 깨우지 않는다.
    assert!(inbox(&admin, &lead, &idle_msg).await.is_empty());
    let aged_reason: Option<String> = sqlx::query_scalar(
        "select closed_reason from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(&aged)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(aged_reason.as_deref(), Some("max_age"));
    // 조용히 닫힌 위임 글의 열린 목록이 비고, 그 글마다 `message.updated` 가 한 번 나간다. 안 닫힌 위임 글은 그대로다.
    let quiet = events_since(&admin, before).await;
    for msg in [&aged_msg, &idle_msg] {
        let open: Value = sqlx::query_scalar(
            "select meta->'delegation'->'open' from message where id = $1::uuid",
        )
        .bind(msg)
        .fetch_one(&admin)
        .await
        .unwrap();
        assert_eq!(open, json!([]));
        let updated = quiet
            .iter()
            .filter(|e| e["type"] == "message.updated" && e["message"]["id"] == msg.as_str())
            .count();
        assert_eq!(updated, 1, "{quiet:?}");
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
