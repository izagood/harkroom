//! X1 — 풀 정체 = (주인, 하네스, 풀 이름) · 있음 표 · 한도 표지 기기 칸 · 단계(tier) 옮기기(migration 238)를 실제 스키마에서 본다.
//! M1~M7 = 설계 최종판의 옮기기 시험. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! 마이그레이션 문장은 DB 전체를 옮기므로 이 파일은 시험 하나만 둔다(시험 파일마다 DB 가 따로다).
use harkroom_server::core::operator_pools as op;
use sqlx::PgPool;

const MIGRATION: &str = include_str!("../migrations/238_credential_owner_presence_tier.sql");

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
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

/// 옛 꼴(기기마다 풀 줄)을 다시 만들 수 있게 새 유일 조건을 잠시 걷는다 — 마이그레이션이 다시 세운다.
async fn old_shape(pool: &PgPool) {
    sqlx::raw_sql("drop index if exists exec_credential_pool_owner_uniq")
        .execute(pool)
        .await
        .unwrap();
}

async fn pool_row(pool: &PgPool, operator: &str, name: &str, tag: &str) -> String {
    sqlx::query_scalar(
        "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ($3, 'pool', array['claude-code'], $1::uuid, 'claude-code', $2) returning id::text",
    )
    .bind(operator)
    .bind(name)
    .bind(tag)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn allow(pool: &PgPool, agent: &str, cred: &str, by: &str, position: i32, default: bool) {
    sqlx::query(
        "insert into agent_exec_credential (agent_id, credential_id, added_by, position, is_default) \
         values ($1::uuid, $2::uuid, $3::uuid, $4, $5)",
    )
    .bind(agent)
    .bind(cred)
    .bind(by)
    .bind(position)
    .bind(default)
    .execute(pool)
    .await
    .unwrap();
}

async fn pools_named(pool: &PgPool, name: &str) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "select id::text, owner_account_id::text from exec_credential \
          where kind = 'pool' and pool_name = $1 order by created_at, id",
    )
    .bind(name)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn presence(pool: &PgPool, cred: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select operator_id::text from credential_presence where credential_id = $1::uuid order by operator_id",
    )
    .bind(cred)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// (자격, 단계, 자리, 기본) — 목록 순서.
async fn lines(pool: &PgPool, agent: &str) -> Vec<(String, i16, i32, bool)> {
    sqlx::query_as(
        "select credential_id::text, tier, position, is_default from agent_exec_credential \
          where agent_id = $1::uuid order by tier, position, credential_id",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// X3 이 고를 때 다시 볼 조건과 같은 꼴 — 기기 주인 = 자격 주인 ∧ 기기 안 폐기.
async fn live_presence(pool: &PgPool, cred: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from credential_presence p join exec_credential c on c.id = p.credential_id \
           join operator o on o.id = p.operator_id \
          where p.credential_id = $1::uuid and o.owner_account_id = c.owner_account_id and o.revoked_at is null",
    )
    .bind(cred)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn pools_merge_only_within_owner_and_tiers_follow_order() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    old_shape(&pool).await;
    let a = account(&pool, "x1-a", "human").await;
    let b = account(&pool, "x1-b", "human").await;
    let agent = account(&pool, "x1-agent", "agent").await;
    let a1 = operator(&pool, &a, "x1-a1").await;
    let a2 = operator(&pool, &a, "x1-a2").await;
    let b1 = operator(&pool, &b, "x1-b1").await;

    // M1·M2 준비: A 기기 두 대와 B 기기 한 대가 모두 「x1def」를 올렸다(옛 꼴 — 기기마다 줄).
    let pa1 = pool_row(&pool, &a1, "x1def", "x1 a1").await;
    let pa2 = pool_row(&pool, &a2, "x1def", "x1 a2").await;
    let pb1 = pool_row(&pool, &b1, "x1def", "x1 b1").await;
    // 트리거가 주인을 기기 주인으로 채운다.
    let owners: Vec<Option<String>> = pools_named(&pool, "x1def")
        .await
        .into_iter()
        .map(|r| r.1)
        .collect();
    assert_eq!(
        owners,
        vec![Some(a.clone()), Some(a.clone()), Some(b.clone())]
    );

    // 허용 목록(지금 순서): a2 풀(기본) → a1 풀 → B 풀(넣은 사람 = A — 주인 아님, M5).
    allow(&pool, &agent, &pa2, &a, 0, true).await;
    allow(&pool, &agent, &pa1, &a, 1, false).await;
    allow(&pool, &agent, &pb1, &a, 2, false).await;
    sqlx::query("update agent_exec_credential set tier = 100 where agent_id = $1::uuid")
        .bind(&agent)
        .execute(&pool)
        .await
        .unwrap();
    // M6 준비: 없어질 줄(a2)에 그 기기의 quota 표지.
    sqlx::query(
        "insert into exec_credential_limit (credential_id, operator_id, reason, until) \
         values ($1::uuid, $2::uuid, 'quota', now() + interval '1 hour')",
    )
    .bind(&pa2)
    .bind(&a2)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();

    // M1: 이름이 같아도 주인이 다르면 합치지 않는다 — 줄 2개(A 하나, B 하나).
    let after = pools_named(&pool, "x1def").await;
    assert_eq!(
        after,
        vec![
            (pa1.clone(), Some(a.clone())),
            (pb1.clone(), Some(b.clone()))
        ]
    );
    // M2: A 기기 두 대는 줄 1개(먼저 만든 a1) + 있음 2.
    let mut want = vec![a1.clone(), a2.clone()];
    want.sort();
    assert_eq!(presence(&pool, &pa1).await, want);
    assert_eq!(presence(&pool, &pb1).await, vec![b1.clone()]);
    // M5: 넣은 사람 ≠ 풀 주인인 B 풀 허용 줄은 지워지고 감사가 남는다.
    // D6·M6: 남은 A 풀 하나 — 앞선 자리(0)·단계(1)·기본을 물려받는다.
    assert_eq!(lines(&pool, &agent).await, vec![(pa1.clone(), 1, 0, true)]);
    let dropped: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'exec_credential.allow_drop_foreign' and target = $1",
    )
    .bind(&agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(dropped, 1);
    // M6: 표지는 같은 주인 남는 줄의 (줄, 그 기기)로 다시 걸린다.
    let marks: Vec<(String, String)> = sqlx::query_as(
        "select credential_id::text, operator_id::text from exec_credential_limit where reason = 'quota'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(marks, vec![(pa1.clone(), a2.clone())]);

    // M3: B 기기가 A 의 풀 이름을 올려도 A 줄에 있음이 서지 않는다(B 제 줄에만).
    op::record(&pool, &b1, &[("claude-code".into(), "x1def".into())], 64)
        .await
        .unwrap();
    assert_eq!(presence(&pool, &pa1).await, want);
    // A 의 새 기기가 같은 이름을 올리면 새 줄 없이 A 줄에 있음만 선다.
    let a3 = operator(&pool, &a, "x1-a3").await;
    let made = op::record(&pool, &a3, &[("claude-code".into(), "x1def".into())], 64)
        .await
        .unwrap();
    assert!(made.is_empty());
    assert_eq!(presence(&pool, &pa1).await.len(), 3);

    // M4: 기기 폐기 → 고를 때 다시 보는 조건에서 빠진다.
    assert_eq!(live_presence(&pool, &pa1).await, 3);
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&a2)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(live_presence(&pool, &pa1).await, 2);

    // 표지 조건: quota·auth 는 기기 필수, key_cap 만 어디서나.
    let bad = sqlx::query(
        "insert into exec_credential_limit (credential_id, reason, until) values ($1::uuid, 'auth', now() + interval '1 hour')",
    )
    .bind(&pb1)
    .execute(&pool)
    .await;
    assert!(bad.is_err());

    // 새 유일 조건: 같은 주인·하네스·이름의 둘째 줄은 들어가지 않는다.
    let dup = sqlx::query(
        "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('x1 dup', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'x1def')",
    )
    .bind(&a3)
    .execute(&pool)
    .await;
    assert!(dup.is_err());

    // M7: 두 번 돌려도 같다.
    let before = (
        lines(&pool, &agent).await,
        pools_named(&pool, "x1def").await,
        presence(&pool, &pa1).await,
    );
    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
    let again = (
        lines(&pool, &agent).await,
        pools_named(&pool, "x1def").await,
        presence(&pool, &pa1).await,
    );
    assert_eq!(before, again);
}
