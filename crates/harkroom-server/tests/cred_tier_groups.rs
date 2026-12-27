//! P3(s46) D7 — 단계 다시 매기기 스크립트(`scripts/cred-tier-renumber/`)를 실제 Postgres 로 본다.
//! - dry-run 은 읽기만 하고, (단계, 자리) 순으로 같은 단계를 한 그룹으로 1..n 다시 매긴 전/후를 낸다.
//! - 맨 앞 줄이 바뀌는 에이전트(`first_changed`)를 가린다 — s42 qa-cc-sub 처럼 위치 0 이 단계 100(키)인 경우.
//! - apply 는 같은 결과를 적고 감사 한 줄을 남기며, 다시 돌려도 바뀌지 않는다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::exec_credential::{TIER_RENUMBER_APPLY_SQL, TIER_RENUMBER_DRY_RUN_SQL};
use sqlx::{PgPool, Row as _};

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

/// 풀 줄 하나(기기 없는 로컬은 하나뿐이라 풀 이름으로 줄을 나눈다). 기기는 이름마다 새로.
async fn line(pool: &PgPool, name: &str) -> String {
    let owner = one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1 || '-o', $1 || '-o', 'human', $1 || '-o', 'member', false) returning id::text",
        &[name],
    )
    .await;
    let op = one(
        pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2 || '-hash') returning id::text",
        &[&owner, name],
    )
    .await;
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ($2, 'pool', array['claude-code'], $1::uuid, 'claude-code', $2, $3::uuid) returning id::text",
        &[&op, name, &owner],
    )
    .await
}

async fn allow(pool: &PgPool, agent: &str, cred: &str, position: &str, tier: &str, added: &str) {
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_at) \
         values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $4::smallint, now() - make_interval(mins => $5::int))",
        &[agent, cred, position, tier, added],
    )
    .await;
}

/// (줄 id, 단계, 자리, 기본) — 자리 순.
async fn state(pool: &PgPool, agent: &str) -> Vec<(String, i16, i32, bool)> {
    sqlx::query_as(
        "select credential_id::text, tier, position, is_default from agent_exec_credential \
          where agent_id = $1::uuid order by position, credential_id",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// dry-run 줄 중 이 에이전트 것: (줄 id, 전 단계, 후 단계, 후 자리, 바뀜, 맨 앞 바뀜).
async fn dry(pool: &PgPool, agent: &str) -> Vec<(String, i16, i32, i32, bool, bool)> {
    sqlx::query(sqlx::AssertSqlSafe(TIER_RENUMBER_DRY_RUN_SQL.to_owned()))
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.get::<String, _>("agent_id") == agent)
        .map(|r| {
            (
                r.get("credential_id"),
                r.get("old_tier"),
                r.get("new_tier"),
                r.get("new_position"),
                r.get("changed"),
                r.get("first_changed"),
            )
        })
        .collect()
}

#[tokio::test]
async fn renumber_groups_by_tier_then_position_and_is_idempotent() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let p = &PgPool::connect(&url).await.unwrap();
    let agent = |h: &'static str| async move {
        one(
            p,
            "insert into account(handle, display_name, kind, role, is_admin) values ($1, $1, 'agent', 'member', false) returning id::text",
            &[h],
        )
        .await
    };
    // A: s42 꼴 — 키(위치 0, 기본, 단계 100) · 풀(1, 단계 1) · 로컬(2, 단계 2) → 풀 1 · 로컬 2 · 키 3, 맨 앞이 바뀐다.
    let a = agent("p3-a").await;
    let (k, pl, lo) = (
        line(p, "p3-k").await,
        line(p, "p3-pool").await,
        line(p, "p3-local").await,
    );
    allow(p, &a, &k, "0", "100", "1").await;
    allow(p, &a, &pl, "1", "1", "3").await;
    allow(p, &a, &lo, "2", "2", "2").await;
    // B: 같은 단계 둘(1·1)과 단계 5 — 그룹 둘(1, 2). 맨 앞은 그대로.
    let b = agent("p3-b").await;
    let (b1, b2, b3) = (
        line(p, "p3-b1").await,
        line(p, "p3-b2").await,
        line(p, "p3-b3").await,
    );
    allow(p, &b, &b1, "0", "1", "3").await;
    allow(p, &b, &b2, "1", "1", "2").await;
    allow(p, &b, &b3, "2", "5", "1").await;

    let before_a = state(p, &a).await;
    let da = dry(p, &a).await;
    assert_eq!(
        da.iter()
            .map(|r| (r.0.clone(), r.1, r.2, r.3))
            .collect::<Vec<_>>(),
        vec![
            (pl.clone(), 1, 1, 0),
            (lo.clone(), 2, 2, 1),
            (k.clone(), 100, 3, 2)
        ]
    );
    assert!(da.iter().all(|r| r.5), "A 는 맨 앞 줄이 바뀐다(키 → 풀)");
    let db = dry(p, &b).await;
    assert_eq!(
        db.iter()
            .map(|r| (r.0.clone(), r.2, r.3))
            .collect::<Vec<_>>(),
        vec![(b1.clone(), 1, 0), (b2.clone(), 1, 1), (b3.clone(), 2, 2)]
    );
    assert!(db.iter().all(|r| !r.5), "B 는 맨 앞 그대로");
    assert_eq!(
        state(p, &a).await,
        before_a,
        "dry-run 은 아무것도 바꾸지 않는다"
    );

    sqlx::raw_sql(sqlx::AssertSqlSafe(TIER_RENUMBER_APPLY_SQL.to_owned()))
        .execute(p)
        .await
        .unwrap();
    assert_eq!(
        state(p, &a).await,
        vec![
            (pl.clone(), 1, 0, true),
            (lo.clone(), 2, 1, false),
            (k.clone(), 3, 2, false)
        ]
    );
    assert_eq!(
        state(p, &b).await,
        vec![
            (b1.clone(), 1, 0, true),
            (b2.clone(), 1, 1, false),
            (b3.clone(), 2, 2, false)
        ]
    );
    let audits = one(
        p,
        "select count(*)::text from audit_log where action = 'exec.credential.tiers_renumber' and target = any($1::text[])",
        &[&format!("{{{a},{b}}}")],
    )
    .await;
    assert_eq!(audits, "2", "바뀐 에이전트마다 한 줄");

    // 다시 돌려도 같다 — 바뀌는 줄·감사 없음.
    assert!(dry(p, &a).await.iter().all(|r| !r.4 && !r.5));
    sqlx::raw_sql(sqlx::AssertSqlSafe(TIER_RENUMBER_APPLY_SQL.to_owned()))
        .execute(p)
        .await
        .unwrap();
    let audits = one(
        p,
        "select count(*)::text from audit_log where action = 'exec.credential.tiers_renumber' and target = any($1::text[])",
        &[&format!("{{{a},{b}}}")],
    )
    .await;
    assert_eq!(audits, "2");
}
