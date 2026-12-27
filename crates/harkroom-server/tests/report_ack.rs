//! V5 — 보고 「받음」 닫힘(`core/report_ack.rs`)을 실제 스키마에서 본다: 꺼져 있으면 후보만 세고 그대로, 켜면 턴이 서기 전에
//! 보고된 의무만 닫는다. 열린 의무·턴 도중에 온 보고·남의 위임·그 턴이 같은 담당에게 새 위임을 낸 의무는 그대로다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::report_ack::{ack_with, candidates, close};
use serde_json::json;
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> String {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a)
    .bind(owner)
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

/// 위임 하나(위임 글 + 의무 한 줄). `state` — `open`(열림) · `before`(턴이 서기 1분 전에 보고됨) · `during`(지금 보고됨).
async fn deleg(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    mate: &str,
    state: &str,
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
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, created_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', now() - interval '10 minutes') \
         returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_at) \
         values ($1::uuid, $2::uuid, case when $3 = 'open' then null else 'reported' end, \
                 case $3 when 'before' then now() - interval '1 minute' when 'during' then now() + interval '1 minute' end)",
    )
    .bind(&d)
    .bind(mate)
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
    d
}

/// (결말, 닫힌 까닭).
async fn item(pool: &PgPool, d: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as(
        "select outcome, closed_reason from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(d)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn reported() -> (Option<String>, Option<String>) {
    (Some("reported".into()), None)
}

fn acked() -> (Option<String>, Option<String>) {
    (Some("closed".into()), Some("delegator_close".into()))
}

#[tokio::test]
async fn a_report_that_stood_before_the_turn_is_closed_when_the_turn_ends() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = mk(&pool, "rack-owner", "human").await;
    let lead = agent(&pool, "rack-lead", &owner).await;
    let other = agent(&pool, "rack-other-lead", &owner).await;
    let m1 = agent(&pool, "rack-m1", &owner).await;
    let m2 = agent(&pool, "rack-m2", &owner).await;
    let m3 = agent(&pool, "rack-m3", &owner).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('rack-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = channel.as_str();
    let root = thread(&pool, ch, &owner).await;
    let elsewhere = thread(&pool, ch, &owner).await;
    // 이 턴의 임대가 선 시각 = 지금.
    let since: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&pool)
        .await
        .unwrap();

    let before = deleg(&pool, ch, &root, &lead, &m1, "before").await;
    let open = deleg(&pool, ch, &root, &lead, &m2, "open").await;
    let during = deleg(&pool, ch, &root, &lead, &m3, "during").await;
    let theirs = deleg(&pool, ch, &root, &other, &m1, "before").await;
    let far = deleg(&pool, ch, &elsewhere, &lead, &m1, "before").await;

    // 후보는 턴이 서기 전에 보고된 내 의무 하나뿐이다.
    let found = candidates(&pool, &lead, &root, &since).await.unwrap();
    assert_eq!(found, vec![(before.clone(), m1.clone())]);

    // 꺼짐 — 세기만 하고 아무것도 바꾸지 않는다. 쓰기 풀이 없을 때도 같다.
    assert_eq!(
        ack_with(&pool, Some(&pool), &lead, &root, &since, false)
            .await
            .unwrap(),
        (1, 0)
    );
    assert_eq!(
        ack_with(&pool, None, &lead, &root, &since, true)
            .await
            .unwrap(),
        (1, 0)
    );
    assert_eq!(item(&pool, &before).await, reported());

    // 켬 — 그 하나만 닫힌다.
    assert_eq!(
        ack_with(&pool, Some(&pool), &lead, &root, &since, true)
            .await
            .unwrap(),
        (1, 1)
    );
    assert_eq!(item(&pool, &before).await, acked());
    assert_eq!(item(&pool, &open).await, (None, None), "열린 의무는 그대로");
    assert_eq!(
        item(&pool, &during).await,
        reported(),
        "턴 도중에 온 보고는 다음 턴 몫"
    );
    assert_eq!(item(&pool, &theirs).await, reported(), "남의 위임");
    assert_eq!(item(&pool, &far).await, reported(), "다른 스레드");

    // 되풀이해도 더 닫지 않는다.
    assert_eq!(
        ack_with(&pool, Some(&pool), &lead, &root, &since, true)
            .await
            .unwrap(),
        (0, 0)
    );

    // 닫기는 고른 짝이라도 보고된 것만 닫는다 — 열린 의무를 짝으로 줘도 닫지 않는다.
    let none = close(&pool, &lead, &[(open.clone(), m2.clone())])
        .await
        .unwrap();
    assert!(none.is_empty());
    assert_eq!(item(&pool, &open).await, (None, None));
    // 남의 위임을 짝으로 줘도 닫지 않는다.
    let none = close(&pool, &lead, &[(theirs.clone(), m1.clone())])
        .await
        .unwrap();
    assert!(none.is_empty());
    assert_eq!(item(&pool, &theirs).await, reported());
}

#[tokio::test]
async fn a_duty_whose_delegate_was_called_again_in_the_turn_is_left_alone() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = mk(&pool, "rack2-owner", "human").await;
    let lead = agent(&pool, "rack2-lead", &owner).await;
    let mate = agent(&pool, "rack2-mate", &owner).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('rack2-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = channel.as_str();
    let root = thread(&pool, ch, &owner).await;
    let since: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&pool)
        .await
        .unwrap();
    let before = deleg(&pool, ch, &root, &lead, &mate, "before").await;
    // 그 턴이 같은 담당에게 낸 새 위임(턴이 선 뒤에 섰다).
    let again = deleg(&pool, ch, &root, &lead, &mate, "open").await;
    sqlx::query(
        "update team_delegation set created_at = now() + interval '1 minute' where id = $1::uuid",
    )
    .bind(&again)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        ack_with(&pool, Some(&pool), &lead, &root, &since, true)
            .await
            .unwrap(),
        (0, 0)
    );
    assert_eq!(item(&pool, &before).await, reported());
    assert_eq!(item(&pool, &again).await, (None, None));
}
