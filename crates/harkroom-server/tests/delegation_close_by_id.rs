//! s75 — `HARKROOM_DELEGATION_CLOSE_BY_ID=on` 의 닫기 두 자리(`delegation_shadow::plan_close`)를 실제 스키마에서 본다:
//! 닫는 조건이 `reply` 인 의무 둘 가운데 이 턴을 깨운 글에 찍힌 것만 닫힘(다른 물음은 열린 채) · 찍힌 값이 없으면 예전처럼 전부 닫힘 ·
//! 결과 글이 찍힌 의무 하나만 닫음(옛 고르기는 못 고르던 자리) · 찍힌 의무가 이미 닫혔으면 옛 고르기 그대로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::auth::Account;
use harkroom_server::core::delegation_shadow::{READ_PRIVILEGES, enable};
use harkroom_server::core::mcp::msg_post::{answer, answer_report};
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

/// 열린 위임 하나 — (위임 id, 위임 글 id). `reply` 면 닫는 조건이 첫 답글이다.
async fn deleg(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    mate: &str,
    reply: bool,
) -> (String, String) {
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
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .fetch_one(pool)
    .await
    .unwrap();
    if reply {
        sqlx::query("update team_delegation set close_on = 'reply' where id = $1::uuid")
            .bind(&d)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&d)
    .bind(mate)
    .execute(pool)
    .await
    .unwrap();
    (d, msg)
}

/// 깨움 행에 위임 id 를 찍는다 — (담당, 깨운 글, 위임).
async fn stamp(pool: &PgPool, mate: &str, message: &str, delegation: &str) {
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state, delegation_id) \
         values ('delegation', $1::uuid, $2::uuid, 'delegation', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', $3::uuid)",
    )
    .bind(mate)
    .bind(message)
    .bind(delegation)
    .execute(pool)
    .await
    .unwrap();
}

async fn outcome(pool: &PgPool, d: &str) -> Option<String> {
    sqlx::query_scalar("select outcome from team_delegation_item where delegation_id = $1::uuid")
        .bind(d)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn on_closes_only_the_stamped_duty_and_falls_back_otherwise() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 한 번만 읽힌다 — 처음 읽기 전에 정한다(이 시험은 프로세스 하나에서 홀로 돈다).
    unsafe { std::env::set_var("HARKROOM_DELEGATION_CLOSE_BY_ID", "on") };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, READ_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    enable();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "cbi-alice", "human").await;
    let lead = agent(&pool, "cbi-lead", &alice).await;
    let other = agent(&pool, "cbi-other", &alice).await;
    let mate = agent(&pool, "cbi-mate", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('cbi-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = channel.as_str();
    let (l, o, m) = (lead.id.as_str(), other.id.as_str(), mate.id.as_str());
    // 담당의 보통 답글 — `cause` 는 이 턴을 깨운 글.
    let reply = |root: &str, cause: &str| {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": "답이다" });
        let (st, mate, cause) = (&st, mate.clone(), cause.to_owned());
        async move {
            let out = answer(st, &mate, &args, Some(cause.as_str()), None, true)
                .await
                .expect("posted");
            assert!(!out.contains("\"isError\":true"), "{out}");
        }
    };
    let report = |root: &str, cause: &str| {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": "끝냈다", "checks": ["봤다"] });
        let (st, mate, cause) = (&st, mate.clone(), cause.to_owned());
        async move {
            let out = answer_report(st, &mate, &args, Some(cause.as_str()), None, true)
                .await
                .expect("reported");
            assert!(!out.contains("\"isError\":true"), "{out}");
        }
    };

    // ① 한 스레드에 두 위임자의 물음(닫는 조건 `reply`) 둘. 첫 물음으로 깬 턴의 답글은 그 물음만 닫는다 — 다른 물음은 열린 채 남는다.
    let r1 = thread(&pool, ch, &alice.id).await;
    let (qa, qa_msg) = deleg(&pool, ch, &r1, l, m, true).await;
    let (qb, qb_msg) = deleg(&pool, ch, &r1, o, m, true).await;
    stamp(&pool, m, &qa_msg, &qa).await;
    reply(&r1, &qa_msg).await;
    assert_eq!(outcome(&pool, &qa).await.as_deref(), Some("reported"));
    assert_eq!(
        outcome(&pool, &qb).await,
        None,
        "찍힌 물음이 아닌 것은 닫지 않는다"
    );
    // ② 찍힌 값이 없는 턴(깨움 행에 위임 id 없음)의 답글은 예전처럼 남은 `reply` 의무를 닫는다.
    reply(&r1, &qb_msg).await;
    assert_eq!(outcome(&pool, &qb).await.as_deref(), Some("reported"));

    // ③ 결과 글 — 열린 의무 둘(단계 없음), 이 턴을 깨운 글은 위임 글이 아니다(예약 등). 옛 고르기는 못 고르지만 찍힌 의무 하나는 닫는다.
    let r2 = thread(&pool, ch, &alice.id).await;
    let (d1, _) = deleg(&pool, ch, &r2, l, m, false).await;
    let (d2, _) = deleg(&pool, ch, &r2, o, m, false).await;
    stamp(&pool, m, &r2, &d2).await;
    report(&r2, &r2).await;
    assert_eq!(outcome(&pool, &d2).await.as_deref(), Some("reported"));
    assert_eq!(
        outcome(&pool, &d1).await,
        None,
        "찍힌 의무가 아닌 것은 닫지 않는다"
    );
    // ④ 찍힌 의무가 이미 닫혔으면(c1) 옛 고르기 그대로 — 하나 남은 의무를 닫는다.
    report(&r2, &r2).await;
    assert_eq!(outcome(&pool, &d1).await.as_deref(), Some("reported"));
}
