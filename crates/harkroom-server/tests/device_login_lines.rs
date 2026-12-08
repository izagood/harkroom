//! C4 — 기기가 hello·`capabilities` 로 올린 「깔린 하네스」마다 기기 로그인 줄(`local` + 기기 + 하네스 하나)이 서는지
//! 실제 스키마에서 본다. 옛 Local 줄은 그대로고, 폐기된 기기에는 서지 않으며, 새 에이전트 심기는 옛 Local 줄만 심는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::exec_credential::{
    ALLOW_ADD_SQL, ALLOW_ADD_TIER_SQL, ALLOW_SEED_LOCAL_SQL, CREATE_SEED_SQL,
};
use harkroom_server::core::operator_logins as ol;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, $2, $1) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn operator(pool: &PgPool, owner: &str, name: &str) -> String {
    sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5($2)) returning id::text",
    )
    .bind(owner)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// (하네스, 주인, 줄 이름) — 그 기기의 기기 로그인 줄.
async fn lines(pool: &PgPool, operator: &str) -> Vec<(Vec<String>, Option<String>, String)> {
    sqlx::query_as(
        "select harnesses, owner_account_id::text, name from exec_credential \
          where kind = 'local' and operator_id = $1::uuid order by harnesses",
    )
    .bind(operator)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn line_id(pool: &PgPool, operator: &str, harness: &str) -> String {
    sqlx::query_scalar(
        "select id::text from exec_credential where kind = 'local' and operator_id = $1::uuid and harnesses = array[$2::text]",
    )
    .bind(operator)
    .bind(harness)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn allowed(pool: &PgPool, agent: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select credential_id::text from agent_exec_credential where agent_id = $1::uuid order by position, credential_id",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn old_local(pool: &PgPool) -> Vec<(String, Vec<String>)> {
    sqlx::query_as(
        "select id::text, harnesses from exec_credential where kind = 'local' and operator_id is null order by id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

fn hello(installed: &[(&str, bool)]) -> Map<String, Value> {
    let mut h = Map::new();
    for (k, v) in installed {
        h.insert((*k).into(), json!({"installed": v, "loggedIn": true}));
    }
    json!({"type": "hello", "capabilities": {"agentIds": [], "harnesses": h}})
        .as_object()
        .cloned()
        .unwrap()
}

async fn report(pool: &PgPool, operator: &str, f: &Map<String, Value>) -> usize {
    ol::record(pool, operator, &ol::installed_harnesses(f))
        .await
        .unwrap()
        .len()
}

#[tokio::test]
async fn installed_harnesses_become_per_device_login_lines_and_old_local_stays() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let a = account(&pool, "c4-a", "human").await;
    let b = account(&pool, "c4-b", "human").await;
    let a1 = operator(&pool, &a, "c4-a1").await;
    let a2 = operator(&pool, &a, "c4-a2").await;
    let b1 = operator(&pool, &b, "c4-b1").await;
    let before = old_local(&pool).await;

    // 깔린 것만 — codex·claude 두 줄, 안 깔린 opencode 는 없음.
    let f = hello(&[("claude-code", true), ("codex", true), ("opencode", false)]);
    assert_eq!(report(&pool, &a1, &f).await, 2);
    let got = lines(&pool, &a1).await;
    assert_eq!(
        got.iter().map(|l| l.0.clone()).collect::<Vec<_>>(),
        vec![vec!["claude-code".to_string()], vec!["codex".to_string()]]
    );
    // 주인은 기기 주인(트리거), 줄 이름에 기기 이름이 없다.
    for (_, owner, name) in &got {
        assert_eq!(owner.as_deref(), Some(a.as_str()));
        assert!(!name.contains("c4-a1"), "{name}");
        assert!(name.contains(" login "), "{name}");
    }

    // 다시 올려도 늘지 않는다.
    assert_eq!(report(&pool, &a1, &f).await, 0);
    assert_eq!(lines(&pool, &a1).await.len(), 2);

    // 같은 주인 다른 기기는 제 줄을 따로 세운다(기기에 묶인 줄).
    assert_eq!(report(&pool, &a2, &hello(&[("codex", true)])).await, 1);
    assert_eq!(lines(&pool, &a2).await.len(), 1);

    // 다른 주인의 기기 — 제 줄만, a 의 줄은 그대로.
    assert_eq!(report(&pool, &b1, &hello(&[("codex", true)])).await, 1);
    let bl = lines(&pool, &b1).await;
    assert_eq!(bl.len(), 1);
    assert_eq!(bl[0].1.as_deref(), Some(b.as_str()));
    assert_eq!(lines(&pool, &a1).await.len(), 2);

    // 하네스를 지운 기기의 줄은 남는다(지우지 않는다).
    assert_eq!(report(&pool, &a1, &hello(&[("codex", false)])).await, 0);
    assert_eq!(lines(&pool, &a1).await.len(), 2);

    // 옛 Local 줄은 그대로(D9).
    assert_eq!(old_local(&pool).await, before);

    // 폐기된 기기에는 서지 않는다.
    let r = operator(&pool, &a, "c4-revoked").await;
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&r)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(report(&pool, &r, &hello(&[("codex", true)])).await, 0);
    assert!(lines(&pool, &r).await.is_empty());

    // 모르는 하네스는 표에 닿지 않는다(부르는 쪽이 거르지 않아도).
    assert!(
        ol::record(&pool, &a2, &["gemini"])
            .await
            .unwrap()
            .is_empty()
    );

    // 새 에이전트 심기는 옛 Local 줄만 — 기기 로그인 줄(남의 기기 포함)을 심지 않는다.
    let (old_id, _) = before.first().expect("205 가 심은 옛 Local 줄").clone();
    let fresh = account(&pool, "c4-agent", "agent").await;
    sqlx::query(CREATE_SEED_SQL)
        .bind(&fresh)
        .bind(&a)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(allowed(&pool, &fresh).await, vec![old_id.clone()]);

    // b 의 에이전트: 첫 넣기 심기(기본 표지 없이 넣는 문장 — 거르지 않으면 기기 줄이 다 들어간다)도 옛 Local 줄만.
    let agent = account(&pool, "c4-b-agent", "agent").await;
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&b)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(ALLOW_SEED_LOCAL_SQL)
        .bind(&b)
        .bind(&agent)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(allowed(&pool, &agent).await, vec![old_id.clone()]);

    // 기기 로그인 줄 넣기는 그 기기 주인만 — b 는 a 기기의 codex 줄을 제 에이전트에 못 넣는다(꺼짐·단계 판 둘 다).
    let a_codex = line_id(&pool, &a1, "codex").await;
    for sql in [ALLOW_ADD_SQL, ALLOW_ADD_TIER_SQL] {
        let hit: Option<i32> = sqlx::query_scalar(sql)
            .bind(&b)
            .bind(&agent)
            .bind(&a_codex)
            .fetch_optional(&pool)
            .await
            .unwrap();
        assert!(hit.is_none());
    }
    // 제 기기 줄은 넣는다.
    let b_codex = line_id(&pool, &b1, "codex").await;
    let hit: Option<i32> = sqlx::query_scalar(ALLOW_ADD_SQL)
        .bind(&b)
        .bind(&agent)
        .bind(&b_codex)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert_eq!(hit, Some(1));
    let mut want = vec![old_id, b_codex];
    want.sort();
    let mut got = allowed(&pool, &agent).await;
    got.sort();
    assert_eq!(got, want);
}
