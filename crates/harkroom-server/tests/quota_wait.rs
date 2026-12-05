//! s245 W-B — 한도 대기 길을 실제 스키마에서 본다(`core/quota_wait.rs`, 스위치 `HARKROOM_QUOTA_WAIT=on`).
//! 기다리면 풀리는 실패 글(API 키 하루 상한 `key_cap` · 풀리는 때 `waitUntil` 을 실은 실패)은 위임 의무를 닫지 않고
//! 대기 줄 + 예약 행 하나를 세운다. 같은 스레드에서 다시 부딪혀도 줄은 늘지 않고, 보통 실패는 지금처럼 닫는다.
//! 스위치가 꺼졌을 때의 길은 `delegation_close_match.rs` 끝에서 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::answer_fail;
use harkroom_server::core::msg_post::PostState;
use serde_json::json;
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

/// 새 스레드 머리.
async fn thread(pool: &PgPool, channel: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(channel)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 열린 위임 하나(위임 글 + 의무 한 줄)를 세운다 — `step` 은 걸린 계획 단계.
async fn deleg(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    mate: &str,
    step: Option<&str>,
) -> String {
    let msg: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, '해 줘', 'user', $4::jsonb) returning id::text",
    )
    .bind(channel)
    .bind(lead)
    .bind(root)
    .bind(json!({ "kind": "delegation", "delegation": { "open": [] } }).to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let d: String = sqlx::query_scalar(
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, plan_step_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', $5) returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .bind(step)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&d)
    .bind(mate)
    .execute(pool)
    .await
    .unwrap();
    d
}

/// (결말, 닫은 글 id, 대기 중 update 글 id).
async fn item(pool: &PgPool, d: &str) -> (Option<String>, Option<String>, Option<String>) {
    sqlx::query_as(
        "select outcome, closed_by_message_id::text, update_pending_message_id::text \
           from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(d)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 그 스레드에 걸린 (살아 있는 예약 수, 한도 대기 줄 수).
async fn waits(pool: &PgPool, root: &str, agent: &str) -> (i64, i64) {
    sqlx::query_as(
        "select (select count(*) from agent_wake k join message m on m.id = k.message_id \
                  where k.account_id = $2::uuid and k.fired_at is null and k.canceled_at is null \
                    and m.thread_root_id = $1::uuid), \
                (select count(*) from message m where m.thread_root_id = $1::uuid and m.author_id = $2::uuid \
                    and m.meta->'wake' ? 'quotaWait')",
    )
    .bind(root)
    .bind(agent)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_quota_failure_waits_instead_of_closing() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_DELEGATION_V2", "on");
        std::env::set_var("HARKROOM_QUOTA_WAIT", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "qw-alice", "human").await;
    let lead = agent(&pool, "qw-lead", &alice).await;
    let mate = agent(&pool, "qw-mate", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('qw-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = channel.as_str();
    let (l, m) = (lead.id.as_str(), mate.id.as_str());
    let fail = |args: serde_json::Value| {
        let (st, mate) = (&st, mate.clone());
        async move {
            let out = answer_fail(st, &mate, &args, None, None, true)
                .await
                .expect("failed post");
            assert!(!out.contains("\"isError\":true"), "{out}");
        }
    };
    let key_cap = |root: &str| json!({ "channelId": channel, "threadRootId": root, "body": "키 상한", "retryable": true, "code": "provider_lane", "laneCode": "key_cap" });

    // ① 키 하루 상한 — 실패 글은 서되 의무는 열린 채이고, 대기 줄 + 예약 행이 하나 선다.
    let r1 = thread(&pool, ch, &alice.id).await;
    let d1 = deleg(&pool, ch, &r1, l, m, None).await;
    fail(key_cap(&r1)).await;
    assert_eq!(
        item(&pool, &d1).await.0,
        None,
        "기다림은 의무를 닫지 않는다"
    );
    assert_eq!(waits(&pool, &r1, m).await, (1, 1));
    // 예약은 다음 KST 자정 — 지금부터 하루 안이고, 대기 줄 meta 의 wakeAt 과 같은 값이다.
    let (in_a_day, same): (bool, bool) = sqlx::query_as(
        "select k.wake_at > now() and k.wake_at <= now() + interval '24 hours', \
                k.wake_at = (m.meta->'wake'->>'wakeAt')::timestamptz \
           from agent_wake k join message m on m.id = k.message_id where m.thread_root_id = $1::uuid",
    )
    .bind(&r1)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(in_a_day && same);
    // 같은 한도에 다시 부딪혀도 줄은 늘지 않고 의무도 그대로다.
    fail(key_cap(&r1)).await;
    assert_eq!(item(&pool, &d1).await.0, None);
    assert_eq!(waits(&pool, &r1, m).await, (1, 1));

    // ② 풀리는 때를 실은 실패(구독 한도) — 표지가 없어도 기다림이다. 지난 시각은 하한(1분 뒤)으로 잘린다.
    let r2 = thread(&pool, ch, &alice.id).await;
    let d2 = deleg(&pool, ch, &r2, l, m, None).await;
    fail(json!({ "channelId": channel, "threadRootId": r2, "body": "한도", "retryable": true, "waitUntil": "2020-01-01T00:00:00+09:00" })).await;
    assert_eq!(item(&pool, &d2).await.0, None);
    assert_eq!(waits(&pool, &r2, m).await, (1, 1));
    let soon: bool = sqlx::query_scalar(
        "select k.wake_at > now() and k.wake_at <= now() + interval '2 minutes' \
           from agent_wake k join message m on m.id = k.message_id where m.thread_root_id = $1::uuid",
    )
    .bind(&r2)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(soon, "지난 waitUntil 은 하한으로 잘린다");

    // ③ 보통 실패 · 다른 까닭의 provider_lane · 못 읽는 waitUntil 은 지금처럼 닫고 줄을 세우지 않는다.
    for extra in [
        json!({}),
        json!({ "code": "provider_lane", "laneCode": "credential_blocked" }),
        json!({ "waitUntil": "4:10pm (Asia/Seoul)" }),
    ] {
        let r = thread(&pool, ch, &alice.id).await;
        let d = deleg(&pool, ch, &r, l, m, None).await;
        let mut args =
            json!({ "channelId": channel, "threadRootId": r, "body": "실패", "retryable": true });
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        fail(args).await;
        assert_eq!(
            item(&pool, &d).await.0.as_deref(),
            Some("failed"),
            "{extra}"
        );
        assert_eq!(waits(&pool, &r, m).await, (0, 0), "{extra}");
    }

    // ④ 사람의 새 발화 없이 대기 줄이 연속 상한(`turn.wake` 와 같은 20)에 닿았으면 더 기다리지 않고 닫는다.
    let r4 = thread(&pool, ch, &alice.id).await;
    let d4 = deleg(&pool, ch, &r4, l, m, None).await;
    for _ in 0..19 {
        sqlx::query(
            "insert into message(channel_id, author_id, thread_root_id, body, kind) \
             values ($1::uuid, $2::uuid, $3::uuid, '기다린다', 'wake')",
        )
        .bind(ch)
        .bind(m)
        .bind(&r4)
        .execute(&pool)
        .await
        .unwrap();
    }
    // 19번 — 아직 상한 아래라 기다린다(이 대기 줄이 20번째다).
    let until = |root: &str| json!({ "channelId": channel, "threadRootId": root, "body": "한도", "retryable": true, "waitUntil": "2020-01-01T00:00:00+09:00" });
    fail(until(&r4)).await;
    assert_eq!(item(&pool, &d4).await.0, None);
    assert_eq!(waits(&pool, &r4, m).await, (1, 1));
    // 그 예약이 터진 뒤 또 실패하면 — 20번에 닿아 닫히고 새 줄은 서지 않는다.
    sqlx::query(
        "update agent_wake k set fired_at = now() from message m \
          where m.id = k.message_id and m.thread_root_id = $1::uuid",
    )
    .bind(&r4)
    .execute(&pool)
    .await
    .unwrap();
    fail(until(&r4)).await;
    assert_eq!(item(&pool, &d4).await.0.as_deref(), Some("failed"));
    assert_eq!(waits(&pool, &r4, m).await, (0, 1));
}
