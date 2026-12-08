//! X5a — 하네스 집합(migration 244 `agent_harness`, `core/agent_harness.rs`)을 실제 스키마에서 본다.
//! - 옮기기: 244 앞에서 만든 에이전트의 `agent_config.harness` 가 자리 1 줄로 들어가 있다(틀 DB 는 마이그를 다 돈 상태라
//!   옮기기 SQL 을 한 번 더 돌려 다시 돌려도 같은지 본다).
//! - 트리거: 에이전트를 만들거나 첫 하네스를 바꾸면 자리 1 이 따라온다 — 자리 2 에 있던 하네스로 바꾸면 그 줄이 자리 1 로 온다.
//! - 쓰기: 소유자만, 첫 칸은 지금 첫 하네스여야 하고, 자리 2 부터 통째로 바뀐다. 쓰기는 좁은 쓰기 역할로 돈다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::agent_harness::{self as ah, Refusal};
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

#[tokio::test]
async fn only_the_owner_rewrites_the_rest_and_the_first_stays_the_agent_harness() {
    let Some((admin, write)) = pools().await else {
        return;
    };
    let owner = human(&admin, "ah-owner-b").await;
    let other = human(&admin, "ah-other-b").await;
    let bot = agent(&admin, "ah-bot-b", &owner, "claude-code").await;
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();

    // 주인 아닌 쓰기는 거절, 표는 그대로.
    assert_eq!(
        ah::save(&write, &other, &bot, &s(&["claude-code", "codex"]))
            .await
            .unwrap(),
        Err(Refusal::OwnerOnly)
    );
    assert_eq!(rows(&admin, &bot).await, vec![("claude-code".into(), 1)]);

    // 첫 칸이 지금 첫 하네스가 아니면 거절(첫 하네스는 에이전트 PATCH 로만 바꾼다).
    assert_eq!(
        ah::save(&write, &owner, &bot, &s(&["codex", "claude-code"]))
            .await
            .unwrap(),
        Err(Refusal::PrimaryViaAgent("claude-code".into()))
    );
    assert_eq!(rows(&admin, &bot).await, vec![("claude-code".into(), 1)]);

    // 없는 에이전트.
    assert_eq!(
        ah::save(
            &write,
            &owner,
            "00000000-0000-0000-0000-000000000000",
            &s(&["claude-code"])
        )
        .await
        .unwrap(),
        Err(Refusal::NotFound)
    );

    // 주인 쓰기 — 자리 2 부터 통째로.
    assert_eq!(
        ah::save(
            &write,
            &owner,
            &bot,
            &s(&["claude-code", "codex", "opencode"])
        )
        .await
        .unwrap()
        .map(|x| x.harnesses),
        Ok(s(&["claude-code", "codex", "opencode"]))
    );
    assert_eq!(
        rows(&admin, &bot).await,
        vec![
            ("claude-code".into(), 1),
            ("codex".into(), 2),
            ("opencode".into(), 3)
        ]
    );
    assert_eq!(
        ah::save(&write, &owner, &bot, &s(&["claude-code", "pi"]))
            .await
            .unwrap()
            .map(|x| x.harnesses),
        Ok(s(&["claude-code", "pi"]))
    );
    assert_eq!(
        rows(&admin, &bot).await,
        vec![("claude-code".into(), 1), ("pi".into(), 2)]
    );
    assert_eq!(
        ah::list(&write, &bot, "claude-code").await.unwrap(),
        s(&["claude-code", "pi"])
    );
    assert_eq!(
        ah::save(&write, &owner, &bot, &s(&["claude-code"]))
            .await
            .unwrap()
            .map(|x| x.harnesses),
        Ok(s(&["claude-code"]))
    );
    assert_eq!(rows(&admin, &bot).await, vec![("claude-code".into(), 1)]);

    // 쓰기 역할로 에이전트 첫 하네스를 바꿔도(트리거는 SECURITY DEFINER) 자리 1 이 따라온다.
    run(
        &write,
        "update agent_config set harness = 'codex' where account_id = $1::uuid",
        &[&bot],
    )
    .await;
    assert_eq!(rows(&admin, &bot).await, vec![("codex".into(), 1)]);
}

/// X5b·security ① — 하네스를 **더하면** 비밀 부여가 정지된다(에이전트 PATCH 의 정의 변경과 같은 까닭 글자). 빼기·차례 바꾸기는 그대로.
#[tokio::test]
async fn adding_a_harness_suspends_secret_grants_like_a_definition_change() {
    let Some((admin, write)) = pools().await else {
        return;
    };
    let owner = human(&admin, "ah-owner-c").await;
    let bot = agent(&admin, "ah-bot-c", &owner, "claude-code").await;
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let secret = one(
        &admin,
        "insert into secret(name, kind, owner_account_id) values ('ah-c', 'text', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    let grant = || async {
        run(
            &admin,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&secret, &bot, &owner],
        )
        .await
    };
    let live = || async {
        one(
            &admin,
            "select count(*)::text from secret_grant where agent_id = $1::uuid and suspended_at is null",
            &[&bot],
        )
        .await
    };
    grant().await;
    assert_eq!(live().await, "1");

    // 더함 → 정지(까닭 definition_changed).
    let saved = ah::save(&write, &owner, &bot, &s(&["claude-code", "codex"]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.added, s(&["codex"]));
    assert_eq!(saved.suspended, 1);
    assert!(saved.any_suspended);
    assert_eq!(live().await, "0");
    assert_eq!(
        one(
            &admin,
            "select suspend_reason from secret_grant where agent_id = $1::uuid limit 1",
            &[&bot]
        )
        .await,
        ah::SUSPEND_REASON
    );

    // 다시 승인한 뒤 빼기만 하면 그대로.
    run(
        &admin,
        "delete from secret_grant where agent_id = $1::uuid",
        &[&bot],
    )
    .await;
    grant().await;
    let saved = ah::save(&write, &owner, &bot, &s(&["claude-code"]))
        .await
        .unwrap()
        .unwrap();
    assert!(saved.added.is_empty());
    assert_eq!(saved.suspended, 0);
    assert_eq!(live().await, "1");
}
