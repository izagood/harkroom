//! 스레드 없는 기동 물음(정리 회차·러너 기동)의 구독 고르기를 실제 Postgres 로 본다.
//! 기본 줄 하나만 판정하지 않고, 이 기기에서 쓸 수 있고 에이전트의 기본 하네스와 맞는 구독을 고른다. 없으면 거절한다 —
//! 이 기기의 로그인으로 넘기지 않는다. 단계 스위치·하네스 고르기는 프로세스 전역이다(시험마다 프로세스 하나).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::agent_combo_credential::{self as cc, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::cred_tier as ct;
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

struct T {
    pool: PgPool,
    st: reveal::AgentSecretRevealState,
    owner: String,
    here: String,
    there: String,
}

impl T {
    async fn operator(&self, name: &str) -> String {
        one(
            &self.pool,
            "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
             values ($1::uuid, $2, $2 || '-hash', now()) returning id::text",
            &[&self.owner, name],
        )
        .await
    }

    /// 기본 하네스가 claude-code 인 에이전트.
    async fn agent(&self, handle: &str) -> String {
        let id = one(
            &self.pool,
            "insert into account(handle, display_name, kind, role, is_admin) \
             values ($1, $1, 'agent', 'member', false) returning id::text",
            &[handle],
        )
        .await;
        run(
            &self.pool,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&id, &self.owner],
        )
        .await;
        id
    }

    /// 기기 `op` 에 있는 구독 풀 줄.
    async fn line(&self, name: &str, harness: &str, op: &str) -> String {
        let id = one(
            &self.pool,
            "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
             values ($1, 'pool', array[$2], $3::uuid, $2, $1, $4::uuid) returning id::text",
            &[name, harness, op, &self.owner],
        )
        .await;
        run(
            &self.pool,
            "insert into credential_presence(credential_id, operator_id, usable, capacity) \
             values ($1::uuid, $2::uuid, 1, 2)",
            &[&id, op],
        )
        .await;
        id
    }

    /// 허용 목록에 넣는다 — 맨 앞(`position` 0)이 기본이다.
    async fn allow(&self, agent: &str, line: &str, position: &str, tier: &str, default: &str) {
        run(
            &self.pool,
            "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
            &[agent],
        )
        .await;
        run(
            &self.pool,
            "insert into agent_exec_credential(agent_id, credential_id, position, tier, is_default, added_by) \
             values ($1::uuid, $2::uuid, $3::int, $4::smallint, $5::boolean, $6::uuid)",
            &[agent, line, position, tier, default, &self.owner],
        )
        .await;
    }

    async fn ask(&self, agent: &str, op: &str) -> String {
        match cc::startup_credential(&self.st, agent, op, None)
            .await
            .unwrap()
        {
            Startup::Chosen(Ok(Chosen::Pool { id, .. })) => format!("pool:{id}"),
            Startup::Chosen(Ok(Chosen::Local { .. })) => "local".into(),
            Startup::Chosen(Ok(Chosen::Key { .. })) => "key".into(),
            Startup::Chosen(Err(d)) => format!("{}/{}", d.code(), d.reason()),
        }
    }
}

async fn cases(harness_pick: bool) {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    ct::enable(ct::Mode::On);
    if harness_pick {
        ct::enable_harness_pick();
    }
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('tp-owner', 'tp-owner', 'human', 'tp-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let mut t = T {
        pool,
        st,
        owner,
        here: String::new(),
        there: String::new(),
    };
    t.here = t.operator("tp-here").await;
    t.there = t.operator("tp-there").await;
    let codex = t.line("tp-codex", "codex", &t.here).await;
    let mine = t.line("tp-claude", "claude-code", &t.here).await;
    let far = t.line("tp-far", "claude-code", &t.there).await;

    // ① 한 기기에 두 하네스가 섞이고 기본이 Codex — 기본 하네스와 맞는 줄을 고른다. 단계가 뒤여도 같다.
    for (i, tier) in ["1", "2"].into_iter().enumerate() {
        let a = t.agent(&format!("tp-mixed-{i}")).await;
        t.allow(&a, &codex, "0", "1", "true").await;
        t.allow(&a, &mine, "1", tier, "false").await;
        assert_eq!(t.ask(&a, &t.here).await, format!("pool:{mine}"));
    }

    // ② 기본이 다른 기기의 것 — 물은 기기의 줄을 고른다.
    let a = t.agent("tp-other-device").await;
    t.allow(&a, &far, "0", "1", "true").await;
    t.allow(&a, &mine, "1", "1", "false").await;
    assert_eq!(t.ask(&a, &t.here).await, format!("pool:{mine}"));
    assert_eq!(t.ask(&a, &t.there).await, format!("pool:{far}"));

    // ③ 기본 표지가 하나도 없다.
    let a = t.agent("tp-no-default").await;
    t.allow(&a, &mine, "0", "1", "false").await;
    assert_eq!(t.ask(&a, &t.here).await, format!("pool:{mine}"));

    // ④ 맞는 줄이 하나도 없다 — 거절이고 세부 까닭이 갈린다. 이 기기 로그인으로 넘기지 않는다.
    let a = t.agent("tp-only-codex").await;
    t.allow(&a, &codex, "0", "1", "true").await;
    assert_eq!(t.ask(&a, &t.here).await, "combo_unusable/harness_mismatch");
    let a = t.agent("tp-only-far").await;
    t.allow(&a, &far, "0", "1", "true").await;
    assert_eq!(t.ask(&a, &t.here).await, "combo_unusable/wrong_operator");
    let a = t.agent("tp-only-far-no-default").await;
    t.allow(&a, &far, "0", "1", "false").await;
    assert_eq!(t.ask(&a, &t.here).await, "credential_blocked/no_default");

    // ⑤ 앞 단계의 줄이 살아 있는 다른 기기에 있으면 뒤 단계로 넘기지 않는다(스레드 턴과 같은 규칙) — 그 기기가 돌린다.
    let a = t.agent("tp-tier").await;
    t.allow(&a, &far, "0", "1", "true").await;
    t.allow(&a, &mine, "1", "2", "false").await;
    // 하네스 집합 판은 에이전트가 그 기기에서 돌 수 있을 때만 그 줄을 센다 — 못 돌면 기다릴 까닭이 없어 뒤 단계다.
    if harness_pick {
        assert_eq!(t.ask(&a, &t.here).await, format!("pool:{mine}"));
    }
    for sql in [
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid)",
    ] {
        run(&t.pool, sql, &[&a, &t.there]).await;
    }
    assert_eq!(t.ask(&a, &t.here).await, "combo_unusable/wrong_operator");
    assert_eq!(t.ask(&a, &t.there).await, format!("pool:{far}"));
    // 그 기기가 꺼지면 뒤 단계다.
    run(
        &t.pool,
        "update operator set last_seen_at = now() - interval '1 hour' where id = $1::uuid",
        &[&t.there],
    )
    .await;
    assert_eq!(t.ask(&a, &t.here).await, format!("pool:{mine}"));
}

#[tokio::test]
async fn picks_a_matching_subscription_on_this_device() {
    cases(false).await;
}

#[tokio::test]
async fn picks_a_matching_subscription_with_line_harnesses() {
    cases(true).await;
}
