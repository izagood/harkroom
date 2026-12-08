//! X3a(D10) — 임대 발급 때 자격을 한 번 골라 같은 tx 에서 임대에 적고, 턴 답은 그 값을 **읽기만** 하는지 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//!
//! 발급 때 고르기 스위치(`cf::enable_lease_pick`)는 프로세스 전역이라 이 시험은 다른 시험과 파일을 나눈다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer};
use harkroom_server::core::agent_exec_credential::{Chosen, Denial};
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::cred_failover::{self as cf, LeasePick};
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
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

/// 사람이 쓴 뿌리 글 하나와, 그 글로 에이전트를 부른 깨움 행.
async fn called(pool: &PgPool, ch: &str, author: &str, agent: &str) -> String {
    let m = one(
        pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
        &[ch, author],
    )
    .await;
    run(
        pool,
        "insert into wake(account_id, message_id, reason, wire_id, state, created_at) \
         values ($1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
        &[agent, &m],
    )
    .await;
    m
}

async fn pool_line(pool: &PgPool, operator: &str, name: &str) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('lp-' || $2, 'pool', array['claude-code'], $1::uuid, 'claude-code', $2) returning id::text",
        &[operator, name],
    )
    .await
}

async fn allow(pool: &PgPool, agent: &str, credential: &str, position: &str) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, added_by) \
         select $1::uuid, c.id, $3::int = 0, $3::int, (select o.owner_account_id from operator o where o.id = c.operator_id) \
           from exec_credential c where c.id = $2::uuid",
        &[agent, credential, position],
    )
    .await;
}

async fn lease_credential(pool: &PgPool, lease: &str) -> Option<String> {
    sqlx::query_scalar("select credential_id::text from secret_turn_lease where id = $1::uuid")
        .bind(lease)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn pinned(pool: &PgPool, root: &str, agent: &str) -> Option<String> {
    sqlx::query_scalar(
        "select credential_id::text from thread_agent_credential where thread_root_id = $1::uuid and agent_id = $2::uuid",
    )
    .bind(root)
    .bind(agent)
    .fetch_optional(pool)
    .await
    .unwrap()
}

fn tag(a: &Answer) -> String {
    match a {
        Answer::Chosen(Chosen::Pool { id, .. }) => format!("pool:{id}"),
        Answer::Chosen(Chosen::Local { .. }) => "local".into(),
        Answer::Refused(d) => d.code().into(),
        Answer::Raced => "raced".into(),
        _ => "other".into(),
    }
}

async fn issued(pool: &PgPool, agent: &str, op: &str, cause: &str) -> Issued {
    match issue(pool, agent, op, cause, None).await.unwrap() {
        Issue::Ok(i) => i,
        other => panic!("lease not issued: {other:?}"),
    }
}

#[tokio::test]
async fn the_lease_is_the_one_place_a_turn_credential_is_picked() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    cf::enable_lease_pick();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('lp-owner', 'lp-owner', 'human', 'lp-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('lp-bot', 'lp-bot', 'agent', 'member', false) returning id::text",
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
        "insert into channel(name, kind) values ('lp-one', 'standard') returning id::text",
        &[],
    )
    .await;
    run(
        &pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&ch, &bot],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'lp', 'lp-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let a = pool_line(&pool, &op, "lp-alpha").await;
    let b = pool_line(&pool, &op, "lp-beta").await;
    allow(&pool, &bot, &a, "0").await;
    allow(&pool, &bot, &b, "1").await;

    // ── 1. 발급 tx 가 기본 줄을 골라 임대에 적고 스레드를 고정한다 — 커밋된 임대에 값이 이미 있다(비동기 적기 없음).
    let r1 = called(&pool, &ch, &owner, &bot).await;
    let i1 = issued(&pool, &bot, &op, &r1).await;
    assert_eq!(
        i1.pick.as_deref(),
        Some(&LeasePick::Noted {
            id: a.clone(),
            over: None,
            harness: None,
            route: None
        })
    );
    assert_eq!(lease_credential(&pool, &i1.lease_id).await, Some(a.clone()));
    assert_eq!(
        pinned(&pool, &i1.thread_root_id, &bot).await,
        Some(a.clone())
    );

    // ── 2. 턴 답은 임대 값을 읽는다.
    let t1 = cc::turn_credential(&st, &bot, &op, &i1.lease_id, &i1.token)
        .await
        .unwrap();
    assert_eq!(tag(&t1), format!("pool:{a}"));

    // ── 3. 읽기만 한다 — 임대 값이 기본 줄과 달라도(넘겨서 고른 줄) 그 줄로 답하고, 스레드를 그 줄로 고정하지 않는다.
    let r2 = called(&pool, &ch, &owner, &bot).await;
    let i2 = issued(&pool, &bot, &op, &r2).await;
    run(
        &pool,
        "delete from thread_agent_credential where thread_root_id = $1::uuid and agent_id = $2::uuid",
        &[&i2.thread_root_id, &bot],
    )
    .await;
    run(
        &pool,
        "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
        &[&i2.lease_id, &b],
    )
    .await;
    let t2 = cc::turn_credential(&st, &bot, &op, &i2.lease_id, &i2.token)
        .await
        .unwrap();
    assert_eq!(tag(&t2), format!("pool:{b}"));
    assert_eq!(pinned(&pool, &i2.thread_root_id, &bot).await, None);
    assert_eq!(lease_credential(&pool, &i2.lease_id).await, Some(b.clone()));

    // ── 4. 발급 뒤 사람이 그 스레드를 다른 줄로 고정했으면 임대 값은 낡았다 — 값을 내주지 않는다(raced).
    run(
        &pool,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'human')",
        &[&i2.thread_root_id, &bot, &a],
    )
    .await;
    let t3 = cc::turn_credential(&st, &bot, &op, &i2.lease_id, &i2.token)
        .await
        .unwrap();
    assert_eq!(tag(&t3), "raced");

    // ── 5. 발급 뒤 허용 목록에서 빠진 줄은 다시 판정해 막는다 — 임대 값은 지우지 않는다.
    let r3 = called(&pool, &ch, &owner, &bot).await;
    let i3 = issued(&pool, &bot, &op, &r3).await;
    run(
        &pool,
        "delete from thread_agent_credential where thread_root_id = $1::uuid and agent_id = $2::uuid",
        &[&i3.thread_root_id, &bot],
    )
    .await;
    run(
        &pool,
        "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
        &[&i3.lease_id, &b],
    )
    .await;
    run(
        &pool,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &b],
    )
    .await;
    let t4 = cc::turn_credential(&st, &bot, &op, &i3.lease_id, &i3.token)
        .await
        .unwrap();
    assert_eq!(tag(&t4), Denial::NotAllowed.code());
    assert_eq!(lease_credential(&pool, &i3.lease_id).await, Some(b.clone()));

    // ── 6. 다른 기기의 턴은 그 풀 줄을 못 쓴다 — 고르기가 막혀도 임대는 나가고 칸만 빈다(셈 갈래 e4).
    let other = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'lp2', 'lp-op2-hash') returning id::text",
        &[&owner],
    )
    .await;
    let r4 = called(&pool, &ch, &owner, &bot).await;
    let i4 = issued(&pool, &bot, &other, &r4).await;
    assert!(matches!(
        i4.pick.as_deref(),
        Some(&LeasePick::Gap {
            cause: harkroom_server::core::measure::LeaseGap::Refused,
            ..
        })
    ));
    assert_eq!(lease_credential(&pool, &i4.lease_id).await, None);
    assert_eq!(pinned(&pool, &i4.thread_root_id, &bot).await, None);
}
