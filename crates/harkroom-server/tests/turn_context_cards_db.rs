//! EC1 작업 사실 줄의 「열린 내 카드」(`turn_context_facts::read_facts` 의 `cards`)를 실제 Postgres 로 본다 —
//! 답만 찍히고(`answeredWith`·`answeredAt`) `closedAt` 이 빈 카드는 열린 카드가 아니다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::core::turn_context_facts::read_facts;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn answered_card_is_not_open() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ('ec1_h', 'ec1_h', 'human', 'ec1_h') returning id::text",
        &[],
    )
    .await;
    let me = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('ec1_a', 'ec1_a', 'agent') returning id::text",
        &[],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('ec1-cards', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    let mut ids = Vec::new();
    for meta in [
        json!({"kind": "ask", "ask": {"prompt": "OPEN"}}),
        json!({"kind": "ask", "ask": {"prompt": "ANSWERED", "answeredWith": "a", "answeredAt": "2026-12-01T00:00:00Z"}}),
        json!({"kind": "ask", "ask": {"prompt": "CLOSED", "closedAt": "2026-12-01T00:00:00Z"}}),
    ] {
        ids.push(
            one(
                &pool,
                "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) values ($1::uuid, $2::uuid, 'card', 'user', $3::uuid, $4::jsonb) returning id::text",
                &[&ch, &me, &root, &meta.to_string()],
            )
            .await,
        );
    }
    let facts = read_facts(&pool, &me, &root, &ch, None).await.unwrap();
    let cards: Vec<&str> = facts["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c: &Value| c["messageId"].as_str().unwrap())
        .collect();
    assert_eq!(cards, vec![ids[0].as_str()], "{facts}");
}

/// V3 — 넘긴 일의 「마지막 진행 소식」: 담당이 위임 뒤 이 스레드에 쓴 마지막 보통 글·진행 줄 하나. 결과 글·지운 글·다른 스레드 글·
/// 위임 앞 글은 아니고, 보고된 의무에는 붙지 않는다. 남이 위임자인 행은 읽히지 않는다.
#[tokio::test]
async fn delegated_out_carries_the_last_progress_news() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let acct = |h: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
            )
            .bind(h)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let (lead, worker, done, other) = (
        acct("v3n_lead").await,
        acct("v3n_worker").await,
        acct("v3n_done").await,
        acct("v3n_other").await,
    );
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('v3n-news', 'standard') returning id::text",
        &[],
    )
    .await;
    const POST: &str = "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
        values ($1::uuid, $2::uuid, $3, $4, nullif($5, '')::uuid, $6::jsonb) returning id::text";
    let root = one(&pool, POST, &[&ch, &lead, "root", "user", "", "{}"]).await;
    let elsewhere = one(&pool, POST, &[&ch, &lead, "root2", "user", "", "{}"]).await;
    // 위임 앞 글 — 소식이 아니다.
    one(&pool, POST, &[&ch, &worker, "BEFORE", "user", &root, "{}"]).await;
    let call = one(
        &pool,
        POST,
        &[
            &ch,
            &lead,
            "call",
            "user",
            &root,
            r#"{"kind":"delegation"}"#,
        ],
    )
    .await;
    let d = one(
        &pool,
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate') returning id::text",
        &[&call, &lead, &ch, &root],
    )
    .await;
    for (who, outcome) in [(&worker, ""), (&done, "reported")] {
        sqlx::query(
            "insert into team_delegation_item(delegation_id, delegate_account_id, outcome) \
             values ($1::uuid, $2::uuid, nullif($3, ''))",
        )
        .bind(&d)
        .bind(who)
        .bind(outcome)
        .execute(&pool)
        .await
        .unwrap();
    }
    one(&pool, POST, &[&ch, &worker, "FIRST", "user", &root, "{}"]).await;
    let last = one(
        &pool,
        POST,
        &[&ch, &worker, "LAST", "progress", &root, "{}"],
    )
    .await;
    one(
        &pool,
        POST,
        &[
            &ch,
            &worker,
            "REPORT",
            "user",
            &root,
            r#"{"kind":"report"}"#,
        ],
    )
    .await;
    one(
        &pool,
        POST,
        &[&ch, &worker, "ELSEWHERE", "user", &elsewhere, "{}"],
    )
    .await;
    one(
        &pool,
        POST,
        &[&ch, &done, "AFTER REPORT", "user", &root, "{}"],
    )
    .await;
    let gone = one(&pool, POST, &[&ch, &worker, "DELETED", "user", &root, "{}"]).await;
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&gone)
        .execute(&pool)
        .await
        .unwrap();

    let facts = read_facts(&pool, &lead, &root, &ch, None).await.unwrap();
    let open = facts["delegatedOut"][0]["open"].as_array().unwrap();
    let of = |a: &str| open.iter().find(|o| o["accountId"] == a).unwrap().clone();
    assert_eq!(of(&worker)["news"]["messageId"], last.as_str(), "{facts}");
    assert_eq!(of(&worker)["news"]["text"], "LAST");
    assert!(of(&done)["news"].is_null(), "{facts}");
    // 남이 위임자인 행은 읽히지 않는다.
    let theirs = read_facts(&pool, &other, &root, &ch, None).await.unwrap();
    assert_eq!(theirs["delegatedOut"], json!([]));
}
