//! 키 하루 상한(`core::key_budget`, KB3·KB4)을 실제 Postgres 로 본다 — 그 키의 오늘 토큰 줄만, 임대마다 한 줄만 가중해서 더하는지와
//! 사람이 직접 부른 턴 판정(사람 계정의 사용자 글 · 자동화 아님 · 그 글의 첫 임대).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::key_budget::{
    self, Gate, HUMAN_CAUSE_SQL, Turn, USAGE_SQL, observe, verdict,
};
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

    // 한 임대로 여러 줄을 보내도 가장 먼저 적힌 한 줄만 센다: +10.
    const LEASE: &str = "6b330000-0000-4000-8000-0000000000f1";
    for (ago, input) in [("3 seconds", 10), ("2 seconds", 5000), ("1 second", 5000)] {
        sqlx::query(
            "insert into measure_event (kind, value, detail, created_at) \
             values ('turn.tokens', 1, $1::jsonb, now() - $2::interval)",
        )
        .bind(json!({ "input": input, "credentialId": KEY, "turnLeaseId": LEASE }).to_string())
        .bind(ago)
        .execute(&pool)
        .await
        .unwrap();
    }
    assert_eq!(used().await, 370);
    sqlx::query("delete from measure_event where detail->>'turnLeaseId' = $1")
        .bind(LEASE)
        .execute(&pool)
        .await
        .unwrap();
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
        others: false,
    };
    let e = observe(&pool, turn, 361, false).await.unwrap();
    let d = e.detail.unwrap();
    assert_eq!(d["branch"], "pass");
    assert_eq!(d["used"], 360);
    let e = observe(&pool, turn, 360, false).await.unwrap();
    assert_eq!(e.value, Some(1));
    assert_eq!(verdict(&e), Gate::Pass);
    let d = e.detail.unwrap();
    assert_eq!(d["branch"], "would_refuse");
    assert!(d["humanCaused"].is_null());
    // 거절 단계면 같은 판정이 거절이 된다.
    let e = observe(&pool, turn, 360, true).await.unwrap();
    assert_eq!(verdict(&e), Gate::Refuse);
    assert_eq!(e.detail.unwrap()["branch"], "refused");
    assert_eq!(
        verdict(&observe(&pool, turn, 361, true).await.unwrap()),
        Gate::Pass
    );
}

#[tokio::test]
async fn human_cause_is_a_persons_own_message_and_its_first_lease() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let account = |handle: &'static str, kind: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into account(handle, display_name, kind, login_id) \
                 values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
            )
            .bind(handle)
            .bind(kind)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let human = account("kb4-human", "human").await;
    let agent = account("kb4-agent", "agent").await;
    let peer = account("kb4-peer", "agent").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) \
         values ($1::uuid, 'kb4-op', md5(random()::text)) returning id::text",
    )
    .bind(&human)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('kb4-ch', 'standard') returning id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let message = |author: String, kind: &'static str, meta: serde_json::Value| {
        let (pool, ch) = (pool.clone(), ch.clone());
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into message(channel_id, author_id, body, kind, meta) \
                 values ($1::uuid, $2::uuid, 'hi', $3, $4::jsonb) returning id::text",
            )
            .bind(ch)
            .bind(author)
            .bind(kind)
            .bind(meta.to_string())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // 임대 하나(`ago` 만큼 전에 나왔고 `ended` 면 끝났다).
    let lease = |owner: String, cause: String, ago: &'static str, ended: bool| {
        let (pool, op, ch) = (pool.clone(), op.clone(), ch.clone());
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, \
                 thread_root_id, created_at, expires_at, ended_at) \
                 values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() - $5::interval, \
                 now() + interval '1 hour', case when $6 then now() end) returning id::text",
            )
            .bind(owner)
            .bind(op)
            .bind(cause)
            .bind(ch)
            .bind(ago)
            .bind(ended)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let human_caused = |lease: String, owner: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(HUMAN_CAUSE_SQL)
                .bind(lease)
                .bind(owner)
                .fetch_optional(&pool)
                .await
                .unwrap()
        }
    };

    // 사람의 사용자 글 — 첫 임대만 사람 턴이다. 같은 글로 다시 나온 임대(결말 깨움·기한 알림)는 아니다.
    let m = message(human.clone(), "user", json!({})).await;
    let first = lease(agent.clone(), m.clone(), "10 minutes", true).await;
    let again = lease(agent.clone(), m.clone(), "1 minute", false).await;
    assert_eq!(human_caused(first.clone(), agent.clone()).await, Some(true));
    assert_eq!(human_caused(again, agent.clone()).await, Some(false));
    // 다른 에이전트가 같은 글로 받은 임대는 그 에이전트의 첫 임대다.
    let other = lease(peer.clone(), m.clone(), "5 minutes", false).await;
    assert_eq!(human_caused(other, peer.clone()).await, Some(true));
    // 남의 임대 id 로는 아무것도 읽히지 않는다.
    assert_eq!(human_caused(first, peer.clone()).await, None);

    // 사람 이름으로 선 자동화 글 · 사람이 작성자인 시스템 줄 · 에이전트가 쓴 글은 사람 턴이 아니다.
    let auto = message(
        human.clone(),
        "user",
        json!({ "automation": { "id": "a" } }),
    )
    .await;
    let l = lease(agent.clone(), auto, "1 minute", false).await;
    assert_eq!(human_caused(l, agent.clone()).await, Some(false));
    let sys = message(human.clone(), "system", json!({})).await;
    let l = lease(agent.clone(), sys, "1 minute", false).await;
    assert_eq!(human_caused(l, agent.clone()).await, Some(false));
    let by_agent = message(peer.clone(), "user", json!({})).await;
    let l = lease(agent.clone(), by_agent, "1 minute", false).await;
    assert_eq!(human_caused(l, agent.clone()).await, Some(false));

    // 꺼진 사람 계정의 글도 아니다.
    let m2 = message(human.clone(), "user", json!({})).await;
    let l = lease(agent.clone(), m2, "1 minute", false).await;
    assert_eq!(human_caused(l.clone(), agent.clone()).await, Some(true));
    sqlx::query("update account set disabled_at = now() where id = $1::uuid")
        .bind(&human)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(human_caused(l, agent.clone()).await, Some(false));
}

/// 오늘 쓴 양을 읽지 못할 때 — 소유자 턴은 통과하고, 소유자가 시키지 않은 턴은 상한 답이 아니라 오류다. DB 없이 돈다.
#[tokio::test]
async fn an_unreadable_budget_passes_only_the_owners_turn() {
    // SAFETY: 이 파일의 다른 시험은 상한 env 를 읽지 않는다.
    unsafe { std::env::set_var(key_budget::CAP_ENV, "1000") };
    let pool = PgPool::connect_lazy("postgres://127.0.0.1:1/none").unwrap();
    pool.close().await;
    key_budget::enable(pool, key_budget::Mode::On);
    let turn = Turn {
        lease_id: "6b330000-0000-4000-8000-0000000000e2",
        agent_id: AGENT,
        channel_id: "6b330000-0000-4000-8000-0000000000c1",
        thread_root_id: "6b330000-0000-4000-8000-0000000000d1",
        credential_id: KEY,
        others: false,
    };
    assert_eq!(key_budget::gate(turn).await.unwrap(), Gate::Pass);
    let others = Turn {
        others: true,
        ..turn
    };
    assert!(key_budget::gate(others).await.is_err());
}
