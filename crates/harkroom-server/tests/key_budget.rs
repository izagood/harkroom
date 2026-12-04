//! 키 하루 상한 그림자(`core::key_budget`, KB3)를 실제 Postgres 로 본다 — 그 키의 오늘 토큰 줄만 가중해서 더하는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::key_budget::{Turn, USAGE_SQL, observe};
use harkroom_server::core::measure::{Event, KIND_QUEUE_WAIT, KIND_TURN_TOKENS, record_with};
use serde_json::json;
use sqlx::PgPool;

const KEY: &str = "6b330000-0000-4000-8000-000000000001";
const OTHER_KEY: &str = "6b330000-0000-4000-8000-000000000002";
const AGENT: &str = "6b330000-0000-4000-8000-0000000000a1";

async fn tokens(pool: &PgPool, kind: &'static str, detail: serde_json::Value) {
    record_with(
        pool,
        Event {
            kind,
            account_id: Some(AGENT.into()),
            value: Some(1),
            detail: Some(detail),
            ..Event::default()
        },
    )
    .await;
}

#[tokio::test]
async fn usage_sums_todays_weighted_tokens_of_one_key() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let used = || async {
        sqlx::query_scalar::<_, i64>(USAGE_SQL)
            .bind(KEY)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    // 줄이 없으면 0.
    assert_eq!(used().await, 0);

    // 100 + 20*5 + 8*1.25 + 1000*0.1 = 310.
    tokens(
        &pool,
        KIND_TURN_TOKENS,
        json!({ "input": 100, "output": 20, "cacheWrite": 8, "cacheRead": 1000, "credentialId": KEY, "credentialKind": "key" }),
    )
    .await;
    // 빠진 칸은 0 으로 센다: 50.
    tokens(
        &pool,
        KIND_TURN_TOKENS,
        json!({ "input": 50, "credentialId": KEY }),
    )
    .await;
    // 다른 키 · 자격 꼬리표 없는 줄 · 다른 종류의 줄은 안 센다.
    tokens(
        &pool,
        KIND_TURN_TOKENS,
        json!({ "input": 7000, "credentialId": OTHER_KEY }),
    )
    .await;
    tokens(&pool, KIND_TURN_TOKENS, json!({ "input": 7000 })).await;
    tokens(
        &pool,
        KIND_QUEUE_WAIT,
        json!({ "input": 7000, "credentialId": KEY }),
    )
    .await;
    assert_eq!(used().await, 360);

    // 이틀 전 줄은 오늘 합에 없다.
    sqlx::query(
        "insert into measure_event (kind, value, detail, created_at) \
         values ('turn.tokens', 1, $1::jsonb, now() - interval '2 days')",
    )
    .bind(json!({ "input": 9000, "credentialId": KEY }).to_string())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(used().await, 360);

    // 임대를 못 찾으면(없는 임대) 깨운 글은 모름 — 사람 아님으로 판정한다.
    let turn = Turn {
        lease_id: "6b330000-0000-4000-8000-0000000000e1",
        agent_id: AGENT,
        channel_id: "6b330000-0000-4000-8000-0000000000c1",
        thread_root_id: "6b330000-0000-4000-8000-0000000000d1",
        credential_id: KEY,
    };
    let e = observe(&pool, turn, 361).await.unwrap();
    let d = e.detail.unwrap();
    assert_eq!(d["branch"], "pass");
    assert_eq!(d["used"], 360);
    let e = observe(&pool, turn, 360).await.unwrap();
    assert_eq!(e.value, Some(1));
    let d = e.detail.unwrap();
    assert_eq!(d["branch"], "would_refuse");
    assert!(d["humanCaused"].is_null());
}
