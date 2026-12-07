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
