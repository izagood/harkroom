//! X5a — 하네스 집합(migration 244 `agent_harness`, `core/agent_harness.rs`)을 실제 스키마에서 본다.
//! - 옮기기: 244 앞에서 만든 에이전트의 `agent_config.harness` 가 자리 1 줄로 들어가 있다(틀 DB 는 마이그를 다 돈 상태라
//!   옮기기 SQL 을 한 번 더 돌려 다시 돌려도 같은지 본다).
//! - 트리거: 에이전트를 만들거나 첫 하네스를 바꾸면 자리 1 이 따라온다 — 자리 2 에 있던 하네스로 바꾸면 그 줄이 자리 1 로 온다.
//! - H9: 자리 2 이후를 통째로 고치던 `PUT …/harnesses` 는 걷었다 — 집합은 줄 넣기(247 트리거)가 맞춘다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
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

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, owner: &str, harness: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id, harness) values ($1::uuid, $2::uuid, $3)",
        &[&id, owner, harness],
    )
    .await;
    id
}

async fn rows(pool: &PgPool, agent: &str) -> Vec<(String, i32)> {
    sqlx::query_as(
        "select harness, position from agent_harness where agent_id = $1::uuid order by position",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn pools() -> Option<(PgPool, PgPool)> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => admin.clone(),
    };
    Some((admin, write))
}

/// 244 의 옮기기 SQL 그대로 — 다시 돌려도 같은지 본다.
const BACKFILL: &str = "insert into agent_harness (agent_id, harness, position)
select c.account_id, c.harness, 1
  from agent_config c
 where not exists (select 1 from agent_harness h where h.agent_id = c.account_id and h.position = 1)
   and not exists (select 1 from agent_harness h where h.agent_id = c.account_id and h.harness = c.harness)
on conflict do nothing";

#[tokio::test]
async fn existing_harness_becomes_the_first_row_and_follows_agent_edits() {
    let Some((admin, _)) = pools().await else {
        return;
    };
    let owner = human(&admin, "ah-owner-a").await;
    let bot = agent(&admin, "ah-bot-a", &owner, "codex").await;
    // 트리거가 넣기 때 자리 1 을 세운다.
    assert_eq!(rows(&admin, &bot).await, vec![("codex".into(), 1)]);

    // 244 앞의 에이전트처럼 줄을 지우고 옮기기를 돌리면 자리 1 로 들어간다. 다시 돌려도 같다.
    run(
        &admin,
        "delete from agent_harness where agent_id = $1::uuid",
        &[&bot],
    )
    .await;
    run(&admin, BACKFILL, &[]).await;
    assert_eq!(rows(&admin, &bot).await, vec![("codex".into(), 1)]);
    run(&admin, BACKFILL, &[]).await;
    assert_eq!(rows(&admin, &bot).await, vec![("codex".into(), 1)]);

    // 자리 2 를 더한 뒤 첫 하네스를 그 하네스로 바꾸면(에이전트 PATCH 길) 그 줄이 자리 1 로 오고, 같은 하네스가 두 자리에 서지 않는다.
    run(
        &admin,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'opencode', 2)",
        &[&bot],
    )
    .await;
    run(
        &admin,
        "update agent_config set harness = 'opencode' where account_id = $1::uuid",
        &[&bot],
    )
    .await;
    assert_eq!(rows(&admin, &bot).await, vec![("opencode".into(), 1)]);

    // 하네스가 아닌 칸만 바꾸면 손대지 않는다.
    run(
        &admin,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'pi', 2)",
        &[&bot],
    )
    .await;
    run(
        &admin,
        "update agent_config set instructions = 'x' where account_id = $1::uuid",
        &[&bot],
    )
    .await;
    assert_eq!(
        rows(&admin, &bot).await,
        vec![("opencode".into(), 1), ("pi".into(), 2)]
    );
}

/// E(목록 카드 하네스 칩) — `sets_for` 는 넘긴 id 만 읽고, 자리 차례(기본 하네스 맨 앞)로 준다. 쓰기 풀로 읽는다(목록이 그 풀을 쓴다).
#[tokio::test]
async fn sets_for_reads_only_given_agents_in_position_order() {
    let Some((admin, write)) = pools().await else {
        return;
    };
    let owner = human(&admin, "ah-owner-e").await;
    let two = agent(&admin, "ah-bot-e2", &owner, "claude-code").await;
    let one_only = agent(&admin, "ah-bot-e1", &owner, "codex").await;
    let other = agent(&admin, "ah-bot-e3", &owner, "claude-code").await;
    run(
        &admin,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'codex', 2)",
        &[&two],
    )
    .await;
    run(
        &admin,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'pi', 2)",
        &[&other],
    )
    .await;
    let got =
        harkroom_server::core::agent_harness::sets_for(&write, &[two.clone(), one_only.clone()])
            .await
            .unwrap();
    assert_eq!(
        got.get(&two).unwrap(),
        &vec!["claude-code".to_owned(), "codex".to_owned()]
    );
    assert_eq!(got.get(&one_only).unwrap(), &vec!["codex".to_owned()]);
    assert!(
        !got.contains_key(&other),
        "넘기지 않은 에이전트는 읽지 않는다"
    );
    assert!(
        harkroom_server::core::agent_harness::sets_for(&write, &[])
            .await
            .unwrap()
            .is_empty()
    );
}
