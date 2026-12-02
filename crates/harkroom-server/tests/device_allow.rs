//! 에이전트×기기 허용 표(`core::device_allow`)를 실제 Postgres 로 본다 — 쓰기 역할의 권한만으로 배정에 맞춰지는지, 개인 자격증명 규칙이
//! 읽을 때 적용되는지. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 맞추기·읽기는 그 역할(`DEVICE_ALLOW_PRIVILEGES` 만 더 가진 쓰기 역할)로 한다.
use harkroom_server::core::device_allow::{DEVICE_ALLOW_PRIVILEGES, list, sync_with};
use sqlx::PgPool;

/// 이 파일의 두 시험은 같은 DB 에서 병렬로 돈다. 첫 시험의 전체 맞추기(`sync_with(None)`)는 모든 에이전트의 줄을 배정대로 되돌려
/// 옆 시험이 방금 더한 줄까지 지우므로, 둘을 한 줄로 세운다.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn account(admin: &PgPool, kind: &str, tag: &str) -> String {
    sqlx::query_scalar(
        "insert into account (kind, handle, display_name, login_id) \
         values ($1, $2, $2, case when $1 = 'human' then $2 end) returning id::text",
    )
    .bind(kind)
    .bind(format!("da-{tag}-{}", &uuid_like()[..8]))
    .fetch_one(admin)
    .await
    .unwrap()
}

fn uuid_like() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{n:x}{:x}", std::process::id())
        .chars()
        .rev()
        .collect()
}

async fn operator(admin: &PgPool, owner: &str, tag: &str) -> String {
    sqlx::query_scalar(
        "insert into operator (owner_account_id, name, token_hash) values ($1::uuid, $2, $3) returning id::text",
    )
    .bind(owner)
    .bind(format!("da-{tag}"))
    .bind(format!("da-{tag}-{}", uuid_like()))
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn assign(admin: &PgPool, agent: &str, op: &str, by: &str) {
    sqlx::query(
        "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) \
         on conflict (agent_id) do update set operator_id = excluded.operator_id",
    )
    .bind(agent)
    .bind(op)
    .bind(by)
    .execute(admin)
    .await
    .unwrap();
}

#[tokio::test]
async fn follows_assignment_and_applies_the_personal_rule() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let _one = ONE_AT_A_TIME.lock().await;
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&w, DEVICE_ALLOW_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let owner = account(&admin, "human", "owner").await;
    let other = account(&admin, "human", "other").await;
    let agent = account(&admin, "agent", "agent").await;
    let bystander = account(&admin, "agent", "by").await;
    let own_op = operator(&admin, &owner, "own").await;
    let foreign_op = operator(&admin, &other, "foreign").await;
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();

    // 배정 없음 → 줄 없음.
    sync_with(&w, Some(&agent)).await.unwrap();
    assert!(list(&w, &agent).await.unwrap().is_empty());

    // 배정 → 한 줄. 다시 맞춰도 한 줄이다.
    assign(&admin, &agent, &foreign_op, &owner).await;
    assign(&admin, &bystander, &own_op, &owner).await;
    sync_with(&w, Some(&agent)).await.unwrap();
    sync_with(&w, Some(&agent)).await.unwrap();
    let rows = list(&w, &agent).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["operatorId"], foreign_op.as_str());
    assert_eq!(rows[0]["addedBy"], owner.as_str());
    assert_eq!(rows[0]["effective"], true);
    // 한 에이전트만 맞추면 다른 에이전트의 줄은 건드리지 않는다(아직 없다).
    assert!(list(&w, &bystander).await.unwrap().is_empty());

    // 개인 자격증명이 되면 남의 기기 줄은 유효하지 않게 읽힌다(줄은 그대로).
    sqlx::query(
        "update agent_config set credential_scope = 'personal' where account_id = $1::uuid",
    )
    .bind(&agent)
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(list(&w, &agent).await.unwrap()[0]["effective"], false);

    // 소유자 기기로 옮기면 옛 줄이 빠지고 새 줄이 유효하다.
    assign(&admin, &agent, &own_op, &owner).await;
    sync_with(&w, Some(&agent)).await.unwrap();
    let rows = list(&w, &agent).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["operatorId"], own_op.as_str());
    assert_eq!(rows[0]["effective"], true);

    // 회수된 오퍼레이터의 줄은 유효하지 않다.
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&own_op)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(list(&w, &agent).await.unwrap()[0]["effective"], false);

    // 전체 맞추기 — 다른 에이전트의 줄도 채우고, 배정이 지워진 줄은 지운다.
    sqlx::query("delete from agent_assignment where agent_id = $1::uuid")
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();
    sync_with(&w, None).await.unwrap();
    assert!(list(&w, &agent).await.unwrap().is_empty());
    assert_eq!(list(&w, &bystander).await.unwrap().len(), 1);
}

async fn pool_line(admin: &PgPool, agent: &str, op: &str, name: &str) {
    let line: String = sqlx::query_scalar(
        "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ($1, 'pool', array['claude'], $2::uuid, 'claude', 'main') returning id::text",
    )
    .bind(format!("{name}-{}", &uuid_like()[..12]))
    .bind(op)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_exec_credential (agent_id, credential_id) values ($1::uuid, $2::uuid)",
    )
    .bind(agent)
    .bind(&line)
    .execute(admin)
    .await
    .unwrap();
}

/// 더하기·빼기 — 등록 조건(배정·회수·개인 자격증명·그 기기에서 쓸 자격 줄), 「배정 ⊂ 허용」 맞추기, 배정 기기는 못 뺌.
#[tokio::test]
async fn extra_devices_are_added_only_when_they_can_run_the_agent() {
    use harkroom_server::core::device_allow::{Refusal, add, remove, sync_mode_with};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let _one = ONE_AT_A_TIME.lock().await;
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(
        &w,
        harkroom_server::core::device_allow::DEVICE_ALLOW_MANAGE_PRIVILEGES,
        &[],
    )
    .await
    .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let owner = account(&admin, "human", "m-owner").await;
    let other = account(&admin, "human", "m-other").await;
    let agent = account(&admin, "agent", "m-agent").await;
    let base = operator(&admin, &owner, "m-base").await;
    let extra = operator(&admin, &owner, "m-extra").await;
    let foreign = operator(&admin, &other, "m-foreign").await;
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let ops = |rows: Vec<serde_json::Value>| {
        let mut v: Vec<String> = rows
            .iter()
            .map(|r| r["operatorId"].as_str().unwrap().to_owned())
            .collect();
        v.sort();
        v
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };

    // 배정(기본 기기)이 없으면 더할 수 없다. 없는 기기·없는 에이전트는 not found.
    assert_eq!(
        add(&w, &agent, &extra, &owner).await.unwrap(),
        Err(Refusal::NotAssigned)
    );
    assert_eq!(
        add(&w, &agent, "00000000-0000-4000-8000-000000000009", &owner)
            .await
            .unwrap(),
        Err(Refusal::NotFound)
    );
    assert_eq!(
        add(&w, &owner, &extra, &owner).await.unwrap(),
        Err(Refusal::NotFound)
    );
    assign(&admin, &agent, &base, &owner).await;
    sync_mode_with(&w, Some(&agent), true).await.unwrap();

    // 그 기기에서 쓸 자격 줄이 없으면 거절 — 다른 기기의 풀 줄은 세지 않는다.
    assert_eq!(
        add(&w, &agent, &extra, &owner).await.unwrap(),
        Err(Refusal::NoCredential)
    );
    pool_line(&admin, &agent, &base, "m-base-pool").await;
    assert_eq!(
        add(&w, &agent, &extra, &owner).await.unwrap(),
        Err(Refusal::NoCredential)
    );
    assert_eq!(ops(list(&w, &agent).await.unwrap()), vec![base.clone()]);
    pool_line(&admin, &agent, &extra, "m-extra-pool").await;
    assert_eq!(add(&w, &agent, &extra, &owner).await.unwrap(), Ok(()));
    assert_eq!(add(&w, &agent, &extra, &owner).await.unwrap(), Ok(()));
    assert_eq!(
        ops(list(&w, &agent).await.unwrap()),
        sorted(vec![base.clone(), extra.clone()])
    );
    // 배정된 기기 자신은 언제나 된다(이미 있는 줄).
    assert_eq!(add(&w, &agent, &base, &owner).await.unwrap(), Ok(()));

    // 회수된 기기·개인 자격증명 에이전트의 남의 기기는 거절.
    pool_line(&admin, &agent, &foreign, "m-foreign-pool").await;
    sqlx::query(
        "update agent_config set credential_scope = 'personal' where account_id = $1::uuid",
    )
    .bind(&agent)
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(
        add(&w, &agent, &foreign, &owner).await.unwrap(),
        Err(Refusal::PersonalForeign)
    );
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&foreign)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        add(&w, &agent, &foreign, &owner).await.unwrap(),
        Err(Refusal::OperatorRevoked)
    );

    // 「배정 ⊂ 허용」 맞추기는 더한 줄을 두고, 사본 맞추기(스위치 꺼짐)는 지운다.
    sync_mode_with(&w, Some(&agent), true).await.unwrap();
    assert_eq!(list(&w, &agent).await.unwrap().len(), 2);

    // 배정된 기기의 줄은 못 뺀다. 더한 줄은 빠지고, 없는 줄을 빼도 된다.
    assert_eq!(
        remove(&w, &agent, &base).await.unwrap(),
        Err(Refusal::AssignedOperator)
    );
    assert_eq!(remove(&w, &agent, &extra).await.unwrap(), Ok(()));
    assert_eq!(remove(&w, &agent, &extra).await.unwrap(), Ok(()));
    assert_eq!(ops(list(&w, &agent).await.unwrap()), vec![base.clone()]);

    // 배정이 없어지면 더한 줄도 같이 빠진다.
    assert_eq!(add(&w, &agent, &extra, &owner).await.unwrap(), Ok(()));
    sync_with(&w, Some(&agent)).await.unwrap();
    assert_eq!(ops(list(&w, &agent).await.unwrap()), vec![base.clone()]);
    assert_eq!(add(&w, &agent, &extra, &owner).await.unwrap(), Ok(()));
    sqlx::query("delete from agent_assignment where agent_id = $1::uuid")
        .bind(&agent)
        .execute(&admin)
        .await
        .unwrap();
    sync_mode_with(&w, Some(&agent), true).await.unwrap();
    assert!(list(&w, &agent).await.unwrap().is_empty());
}
