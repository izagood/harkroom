//! AG3 — 고르기 새 규칙 그림자(`core/run_resolve.rs`)를 실제 스키마에서 본다: 재료 읽기·고정 읽기가 풀리고, 지금 고르기의
//! 답과 새 규칙의 답이 갈래대로 견줘지고, 견주기가 아무것도 적지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::run_resolve as rr;
use serde_json::Value;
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

async fn count(pool: &PgPool, sql: &str, args: &[&str]) -> i64 {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn operator(pool: &PgPool, owner: &str, name: &str) -> String {
    one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2 || '-hash') returning id::text",
        &[owner, name],
    )
    .await
}

async fn message(pool: &PgPool, channel: &str, author: &str) -> String {
    one(
        pool,
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[channel, author],
    )
    .await
}

/// 허용 목록에 줄을 넣는다(「설정함」 표지도 같이). 넣은 사람 = `by`.
async fn allow(
    pool: &PgPool,
    agent: &str,
    credential: &str,
    position: &str,
    default: bool,
    by: &str,
) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, position, is_default, added_by) \
         values ($1::uuid, $2::uuid, $3::int, $4::boolean, $5::uuid)",
        &[agent, credential, position, if default { "true" } else { "false" }, by],
    )
    .await;
}

async fn set_default(pool: &PgPool, agent: &str, credential: &str) {
    run(
        pool,
        "update agent_exec_credential set is_default = false where agent_id = $1::uuid",
        &[agent],
    )
    .await;
    run(
        pool,
        "update agent_exec_credential set is_default = true where agent_id = $1::uuid and credential_id = $2::uuid",
        &[agent, credential],
    )
    .await;
}

async fn pin(pool: &PgPool, root: &str, agent: &str, credential: &str, kind: &str) {
    run(
        pool,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
         values ($1::uuid, $2::uuid, $3::uuid, $4)",
        &[root, agent, credential, kind],
    )
    .await;
}

/// 견준 줄의 `detail`(견주지 않는 물음이면 None)과 `value`.
async fn compare(
    pool: &PgPool,
    agent: &str,
    op: &str,
    root: Option<&str>,
    channel: Option<&str>,
) -> Option<(Value, i64)> {
    let e = rr::compare(pool, agent, op, root, channel, true)
        .await
        .unwrap()?;
    assert_eq!(e.kind, rr::KIND_SHADOW);
    assert_eq!(e.account_id.as_deref(), Some(agent));
    assert_eq!(e.thread_root_id.as_deref(), root);
    Some((e.detail.unwrap(), e.value.unwrap()))
}

#[tokio::test]
async fn shadow_compares_the_old_answer_with_the_list_order_rule_and_writes_nothing() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('rr-owner', 'rr-owner', 'human', 'rr-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('rr-bot', 'rr-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    run(
        &pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('rr-one', 'standard') returning id::text",
        &[],
    )
    .await;
    // 기기 둘: a = 배정 · b = 더한 기기(둘 다 주인 것). c = 이 에이전트의 도는 기기가 아니다.
    let a = operator(&pool, &owner, "rr-op-a").await;
    let b = operator(&pool, &owner, "rr-op-b").await;
    let c = operator(&pool, &owner, "rr-op-c").await;
    run(
        &pool,
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &a, &owner],
    )
    .await;
    run(
        &pool,
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
        &[&bot, &b],
    )
    .await;

    // ── 1. 한 번도 설정하지 않은 에이전트 — 둘 다 로컬. 에이전트가 아닌 계정은 견주지 않는다.
    let (d, v) = compare(&pool, &bot, &a, None, None).await.unwrap();
    assert_eq!((d["class"].as_str(), v), (Some("same"), 0));
    assert_eq!(d["old"], "local");
    assert_eq!(d["new"], "local");
    assert_eq!(d["asked"], "startup");
    assert_eq!(d["lines"], 0);
    assert!(compare(&pool, &owner, &a, None, None).await.is_none());

    // ── 2. 줄 둘: a 의 풀 줄(맨 위·기본) · 로컬. 제 기기에서는 같은 답이다.
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local'",
        &[],
    )
    .await;
    let pool_line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('rr-pool-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'rr-pool-name') returning id::text",
        &[&a],
    )
    .await;
    allow(&pool, &bot, &pool_line, "0", true, &owner).await;
    allow(&pool, &bot, &local, "1", false, &owner).await;
    let (d, v) = compare(&pool, &bot, &a, None, None).await.unwrap();
    assert_eq!((d["class"].as_str(), v), (Some("same"), 0));
    assert_eq!(d["old"], pool_line.as_str());
    assert_eq!(d["new"], pool_line.as_str());
    assert_eq!(d["deviceListed"], true);
    assert_eq!(d["lines"], 2);

    // ── 3. 다른 기기(b) — 지금은 기본 줄(a 의 풀)에서 막히고, 새 규칙은 그 줄을 건너뛰어 로컬로 돈다.
    let (d, v) = compare(&pool, &bot, &b, None, None).await.unwrap();
    assert_eq!((d["class"].as_str(), v), (Some("unblocked"), 1));
    assert_eq!(d["old"], "combo_unusable");
    assert_eq!(d["new"], "local");
    assert_eq!(d["skipped"], serde_json::json!(["other_device"]));

    // ── 4. 도는 기기 목록에 없는 기기(c) — 새 규칙은 「이 기기에서 쓸 줄 없음」. 둘 다 막혀 다른 답으로 세지 않는다.
    let (d, v) = compare(&pool, &bot, &c, None, None).await.unwrap();
    assert_eq!((d["class"].as_str(), v), (Some("blocked_both"), 0));
    assert_eq!(d["new"], rr::NO_LINE);
    assert_eq!(d["deviceListed"], false);

    // ── 5. 기본 표지가 둘째 줄(로컬)에 있으면 — 지금은 로컬, 새 규칙은 맨 위 풀 줄.
    set_default(&pool, &bot, &local).await;
    let (d, v) = compare(&pool, &bot, &a, None, None).await.unwrap();
    assert_eq!((d["class"].as_str(), v), (Some("other_line"), 1));
    assert_eq!(d["old"], "local");
    assert_eq!(d["new"], pool_line.as_str());
    assert_eq!(d["turnPinned"], false);
    set_default(&pool, &bot, &pool_line).await;

    // ── 6. 첫 턴이 저절로 적은 고정(`turn`)이 로컬이면 — 지금은 고정대로 로컬, 새 규칙은 맨 위 줄로 옮겨 간다(턴 답).
    let root = message(&pool, &ch, &owner).await;
    pin(&pool, &root, &bot, &local, "turn").await;
    let (d, v) = compare(&pool, &bot, &a, Some(&root), Some(&ch))
        .await
        .unwrap();
    assert_eq!((d["class"].as_str(), v), (Some("turn_pin_moved"), 1));
    assert_eq!(d["asked"], "turn");
    assert_eq!(d["old"], "local");
    assert_eq!(d["new"], pool_line.as_str());
    assert_eq!(d["turnPinned"], true);

    // ── 7. 사람·에이전트가 고른 고정은 견주지 않는다.
    for kind in ["human", "agent"] {
        run(
            &pool,
            "update thread_agent_credential set set_by_kind = $3 where thread_root_id = $1::uuid and agent_id = $2::uuid",
            &[&root, &bot, kind],
        )
        .await;
        assert!(
            compare(&pool, &bot, &a, Some(&root), Some(&ch))
                .await
                .is_none(),
            "{kind}"
        );
    }

    // ── 8. 견주기는 읽기만 한다 — 고정 없는 스레드를 견줘도 고정이 생기지 않고, 있던 고정도 그대로다.
    let fresh = message(&pool, &ch, &owner).await;
    let (d, _) = compare(&pool, &bot, &a, Some(&fresh), Some(&ch))
        .await
        .unwrap();
    assert_eq!(d["class"], "same");
    assert_eq!(
        count(
            &pool,
            "select count(*) from thread_agent_credential where thread_root_id = $1::uuid",
            &[&fresh],
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &pool,
            "select count(*) from thread_agent_credential where agent_id = $1::uuid",
            &[&bot],
        )
        .await,
        1
    );

    // ── 9. 줄에는 id·코드뿐 — 풀 이름·자격 줄 이름은 없다.
    let (d, _) = compare(&pool, &bot, &b, None, None).await.unwrap();
    let text = d.to_string();
    for hidden in ["rr-pool-name", "rr-pool-line", "rr-op-"] {
        assert!(!text.contains(hidden), "줄에 {hidden} 이 실렸다");
    }
}
