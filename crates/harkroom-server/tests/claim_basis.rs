//! 잡은 줄 그림자(`core::claim_basis`, C1)의 읽기 한 문장(`READ_SQL`)이 실제 Postgres 에서 세 갈래를 맞게 가르는지 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - 읽기는 쓰기 역할(`HARKROOM_TEST_WRITE_DATABASE_URL`)로 한다 — 그 역할에 `CLAIM_BASIS_PRIVILEGES` 가 없으면 넓은 풀로 본다.
use harkroom_server::core::claim_basis::{CLAIM_BASIS_PRIVILEGES, READ_FAILED, Turn, read};
use sqlx::PgPool;

async fn account(admin: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn operator(admin: &PgPool, owner: &str, name: &str) -> String {
    sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
    )
    .bind(owner)
    .bind(name)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 스레드 뿌리가 될 글 하나.
async fn root(admin: &PgPool, ch: &str, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
    )
    .bind(ch)
    .bind(author)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 그 스레드에 그 에이전트가 담당인 열린 작업 행.
async fn open_work(admin: &PgPool, ch: &str, root: &str, agent: &str) -> String {
    sqlx::query_scalar(
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, channel_id, thread_root_id, root_id, source_message_id, assignee_account_id) \
         select g.id, $1::uuid, $2::uuid, g.id, $2::uuid, $3::uuid from g returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(agent)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 그 작업의 잡은 줄을 그 기기 것으로 세운다(`secs` 뒤 만료 — 음수면 이미 만료).
async fn claim(admin: &PgPool, work: &str, agent: &str, op: &str, secs: i32) {
    sqlx::query(
        "insert into work_claim(work_id, agent_id, operator_id, lease_expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + make_interval(secs => $4)) \
         on conflict (work_id) do update set operator_id = excluded.operator_id, \
           lease_expires_at = excluded.lease_expires_at, released_at = null, release_reason = null",
    )
    .bind(work)
    .bind(agent)
    .bind(op)
    .bind(secs)
    .execute(admin)
    .await
    .unwrap();
}

#[tokio::test]
async fn read_sql_splits_held_not_held_no_work() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let narrow = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&narrow, CLAIM_BASIS_PRIVILEGES, &[])
        .await
        .unwrap();
    let r = if missing.is_empty() {
        narrow
    } else {
        admin.clone()
    };
    let human = account(&admin, "c1_human", "human").await;
    let agent = account(&admin, "c1_agent", "agent").await;
    let other_agent = account(&admin, "c1_other", "agent").await;
    let op1 = operator(&admin, &human, "op-c1-1").await;
    let op2 = operator(&admin, &human, "op-c1-2").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('c1-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let t1 = root(&admin, &ch, &human).await;
    let t2 = root(&admin, &ch, &human).await;
    let turn = |op: &str, agent: &str, thread: &str| Turn {
        lease_id: "00000000-0000-0000-0000-000000000001".into(),
        agent_id: agent.to_string(),
        operator_id: op.to_string(),
        channel_id: ch.clone(),
        thread_root_id: thread.to_string(),
        reissue: false,
    };

    // 열린 작업 행이 없다.
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t1)).await,
        ("no_work", Some(false))
    );
    // 열린 작업 행은 있는데 아무도 안 쥠.
    let w1 = open_work(&admin, &ch, &t1, &agent).await;
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t1)).await,
        ("not_held", Some(false))
    );
    // 다른 스레드·다른 에이전트는 그 작업 행을 못 본다.
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t2)).await,
        ("no_work", Some(false))
    );
    assert_eq!(
        read(&r, &turn(&op1, &other_agent, &t1)).await,
        ("no_work", Some(false))
    );
    // 이 기기가 쥠 — 다른 기기에서 보면 「안 쥠 + 다른 기기의 살아 있는 줄」.
    claim(&admin, &w1, &agent, &op1, 90).await;
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t1)).await,
        ("held", Some(false))
    );
    assert_eq!(
        read(&r, &turn(&op2, &agent, &t1)).await,
        ("not_held", Some(true))
    );
    // 만료된 줄은 쥔 것이 아니다.
    claim(&admin, &w1, &agent, &op1, -1).await;
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t1)).await,
        ("not_held", Some(false))
    );
    // 반납한 줄도 쥔 것이 아니다.
    claim(&admin, &w1, &agent, &op1, 90).await;
    sqlx::query(
        "update work_claim set released_at = now(), release_reason = 'released' where work_id = $1::uuid",
    )
    .bind(&w1)
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t1)).await,
        ("not_held", Some(false))
    );
    // 작업이 닫혀도 살아 있는 줄이 있으면 쥠이다(줄 읽기는 작업 행 읽기와 따로다).
    claim(&admin, &w1, &agent, &op1, 90).await;
    sqlx::query("update work set closed_at = now() where id = $1::uuid")
        .bind(&w1)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        read(&r, &turn(&op1, &agent, &t1)).await,
        ("held", Some(false))
    );
    // uuid 가 아닌 자리는 못 읽음으로 떨어진다 — 턴은 이 읽기와 무관하게 나간다.
    let mut bad = turn(&op1, &agent, &t1);
    bad.operator_id = "not-a-uuid".into();
    assert_eq!(read(&r, &bad).await, (READ_FAILED, None));
}
