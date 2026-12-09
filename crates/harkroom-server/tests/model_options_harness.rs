//! H12-D — `agent.modelOptions` 의 자격 목록(`core/thread_credential.rs` OPTIONS_SQL·`options_line_sql`)과 하네스별 줄
//! (`core/agent_model_options.rs` OTHERS_SQL)을 실제 스키마에서 본다. homelab 꼴: 기본 하네스 claude-code 의 로컬 줄 +
//! codex 풀 줄이 같은 1단계에 있다 — 줄 하네스 판 목록에 codex 줄이 보이고, 그 id 는 `agent.call` picks 판정을 지난다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::agent_exec_credential::{PICK_ALLOWED_SQL, pick_allowed_line_sql};
use harkroom_server::core::agent_model_options::OTHERS_SQL;
use harkroom_server::core::thread_credential::{OPTIONS_SQL, options_line_sql};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
        &[handle, kind],
    )
    .await
}

async fn allow(pool: &PgPool, agent: &str, credential: &str, position: &str, added_by: &str) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, $3::int = 0, $3::int, 1, $4::uuid)",
        &[agent, credential, position, added_by],
    )
    .await;
}

/// (id, 이름, 종류, 기본인가, 줄 하네스).
type Opt = (String, String, String, bool, String);

async fn options(pool: &PgPool, sql: &str, agent: &str) -> Vec<Opt> {
    sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned()))
        .bind(agent)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn picks(pool: &PgPool, sql: &str, agent: &str, credential: &str) -> Option<bool> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .bind(agent)
        .bind(credential)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn codex_pool_line_is_listed_and_pickable_on_the_line_harness_board() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let p = &PgPool::connect(&url).await.unwrap();
    let owner = account(p, "mo-h12d-owner", "human").await;
    let bot = account(p, "mo-h12d-bot", "agent").await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'mo-h12d-op', 'mo-h12d-op-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    // 1단계: 배정 기기 로컬 로그인(claude-code) · codex 풀 default(기기가 hello 로 올린 꼴).
    let local = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, owner_account_id) \
         values ('mo-h12d-local', 'local', array['claude-code'], $2::uuid, $1::uuid) returning id::text",
        &[&owner, &op],
    )
    .await;
    let codex = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('mo-h12d-codex', 'pool', array['codex'], $2::uuid, 'codex', 'default', $1::uuid) returning id::text",
        &[&owner, &op],
    )
    .await;
    allow(p, &bot, &local, "0", &owner).await;
    allow(p, &bot, &codex, "1", &owner).await;
    // 247 — 줄 하네스는 채우기 규칙으로 codex, 집합에도 저절로 든다.
    assert_eq!(
        one(
            p,
            "select coalesce(harness, '') from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
            &[&bot, &codex]
        )
        .await,
        "codex"
    );

    // ── 단일 하네스 판(옛 판정): 기본 하네스 claude-code 하나로 거른다 — codex 줄은 안 보이고 picks 도 막힌다(지금 그대로).
    let single = options(p, OPTIONS_SQL, &bot).await;
    assert_eq!(
        single.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(),
        [local.as_str()]
    );
    assert_eq!(single[0].4, "claude-code");
    assert_eq!(picks(p, PICK_ALLOWED_SQL, &bot, &codex).await, Some(false));

    // ── 줄 하네스 판: 두 줄 다 보이고 줄마다 제 하네스를 싣는다. 목록에 보인 id 는 picks 판정을 지난다.
    let line = options(p, options_line_sql(), &bot).await;
    let by: std::collections::HashMap<_, _> =
        line.iter().map(|o| (o.0.clone(), o.4.clone())).collect();
    assert_eq!(by.get(&local).map(String::as_str), Some("claude-code"));
    assert_eq!(by.get(&codex).map(String::as_str), Some("codex"));
    for o in &line {
        assert_eq!(
            picks(p, pick_allowed_line_sql(), &bot, &o.0).await,
            Some(true),
            "목록의 {} 는 picks 를 지난다",
            o.1
        );
    }

    // ── 하네스별 줄(OTHERS_SQL): 기본 하네스 밖 codex 한 줄, 그 하네스의 기본 모델과 함께.
    run(
        p,
        "update agent_harness set model = 'gpt-5', effort = 'high' where agent_id = $1::uuid and harness = 'codex'",
        &[&bot],
    )
    .await;
    let others: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(OTHERS_SQL)
        .bind(&bot)
        .bind("claude-code")
        .fetch_all(p)
        .await
        .unwrap();
    assert_eq!(
        others,
        [(
            "codex".to_string(),
            Some("gpt-5".to_string()),
            Some("high".to_string())
        )]
    );

    // ── 주인이 집합에서 codex 를 빼면 목록에서도 빠지고 picks 도 막힌다(목록과 판정이 같은 식이다).
    run(
        p,
        "delete from agent_harness where agent_id = $1::uuid and harness = 'codex'",
        &[&bot],
    )
    .await;
    let line = options(p, options_line_sql(), &bot).await;
    assert!(
        line.iter().all(|o| o.0 != codex),
        "집합 밖 하네스 줄은 안 보인다"
    );
    assert_eq!(
        picks(p, pick_allowed_line_sql(), &bot, &codex).await,
        Some(false)
    );
}
