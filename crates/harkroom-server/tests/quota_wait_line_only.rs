//! 자격② 나머지 — 「대기 줄만」(`HARKROOM_QUOTA_WAIT_LINE_ONLY=on`, `HARKROOM_QUOTA_WAIT=on` 위에서)을 실제 스키마에서 본다.
//! 기다리면 풀리는 실패는 실패 글 없이 대기 줄 + 예약 행 하나만 세운다. 이미 걸려 있으면 실패 글이 지금처럼 서고,
//! 글을 세울 수 없는 채널에서는 실패 글을 세우는 길과 같은 거절이 먼저 온다(줄·예약 없음).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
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

/// 그 스레드에 그 에이전트가 세운 실패 글 수.
async fn failures(pool: &PgPool, root: &str, agent: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from message m where m.thread_root_id = $1::uuid and m.author_id = $2::uuid \
            and m.meta->>'kind' = 'failure'",
    )
    .bind(root)
    .bind(agent)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_quota_failure_leaves_only_the_wait_line() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_QUOTA_WAIT", "on");
        std::env::set_var("HARKROOM_QUOTA_WAIT_LINE_ONLY", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "qwl-alice", "human").await;
    let mate = agent(&pool, "qwl-mate", &alice).await;
    let open: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('qwl-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let until = |channel: &str, root: &str| json!({ "channelId": channel, "threadRootId": root, "body": "한도", "retryable": true, "waitUntil": "2020-01-01T00:00:00+09:00", "waitOnly": true });
    let m = mate.id.as_str();

    // ① 풀리는 때를 실은 실패 — 실패 글은 서지 않고 대기 줄 + 예약 행 하나만 선다. 답은 그 줄이다(거절이 아니다).
    let r1 = thread(&pool, &open, &alice.id).await;
    let out = answer_fail(&st, &mate, &until(&open, &r1), None, None, true)
        .await
        .expect("wait line");
    assert!(!out.contains("\"isError\":true"), "{out}");
    assert_eq!(failures(&pool, &r1, m).await, 0);
    assert_eq!(waits(&pool, &r1, m).await, (1, 1));

    // ② 이미 걸려 있으면 줄은 늘지 않고 실패 글이 지금처럼 선다.
    let out = answer_fail(&st, &mate, &until(&open, &r1), None, None, true)
        .await
        .expect("failure post");
    assert!(!out.contains("\"isError\":true"), "{out}");
    assert_eq!(failures(&pool, &r1, m).await, 1);
    assert_eq!(waits(&pool, &r1, m).await, (1, 1));

    // ③ 보통 실패는 실패 글이 서고 줄은 없다.
    let r3 = thread(&pool, &open, &alice.id).await;
    let plain = json!({ "channelId": open, "threadRootId": r3, "body": "실패", "retryable": true });
    answer_fail(&st, &mate, &plain, None, None, true)
        .await
        .expect("failure post");
    assert_eq!(failures(&pool, &r3, m).await, 1);
    assert_eq!(waits(&pool, &r3, m).await, (0, 0));

    // ③′ 풀리는 때는 실렸지만 「이유는 전부 한도」 칸이 없는 실패(칸을 모르는 러너·다른 이유가 섞인 실패) — 실패 글이 선다.
    let r5 = thread(&pool, &open, &alice.id).await;
    let mixed = json!({ "channelId": open, "threadRootId": r5, "body": "한도", "retryable": true, "waitUntil": "2020-01-01T00:00:00+09:00" });
    answer_fail(&st, &mate, &mixed, None, None, true)
        .await
        .expect("failure post");
    assert_eq!(failures(&pool, &r5, m).await, 1);

    // ④ 글을 세울 수 없는 채널(멤버가 아닌 비공개 채널) — 실패 글을 세우는 길과 같은 거절이고, 줄도 예약도 서지 않는다.
    let closed: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('qwl-priv', 'standard', 'private', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&closed)
        .bind(&alice.id)
        .execute(&pool)
        .await
        .unwrap();
    let r4 = thread(&pool, &closed, &alice.id).await;
    let out = answer_fail(&st, &mate, &until(&closed, &r4), None, None, true)
        .await
        .expect("refusal");
    assert!(out.contains("forbidden"), "{out}");
    assert_eq!(failures(&pool, &r4, m).await, 0);
    assert_eq!(waits(&pool, &r4, m).await, (0, 0));
}
