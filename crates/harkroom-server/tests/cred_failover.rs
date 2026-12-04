//! 실행 자격 넘김(`core/cred_failover.rs`, 스위치 `on`)을 실제 스키마에서 본다 — 한도 표지가 선 줄을 건너뛰어 허용 목록의
//! 다음 줄로 답하는지, 넘긴 턴이 스레드를 고정하지 않는지, 사람이 고정한 스레드는 넘기지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! 스위치는 프로세스에 한 번 켠다 — 이 파일의 시험은 모두 `on` 으로 돈다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::cred_failover as cf;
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

async fn message(pool: &PgPool, channel: &str, author: &str) -> String {
    one(
        pool,
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        &[channel, author],
    )
    .await
}

/// 살아 있는 임대(원인 글은 임대마다 새로 만든다).
async fn lease(
    pool: &PgPool,
    tok: &str,
    agent: &str,
    operator: &str,
    author: &str,
    channel: &str,
    root: &str,
) -> String {
    let cause = message(pool, channel, author).await;
    one(
        pool,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, now() + interval '5 minutes') \
         returning id::text",
        &[tok, agent, operator, &cause, channel, root],
    )
    .await
}

/// 풀 줄 하나 — 그 기기의 풀 `name`.
async fn pool_line(pool: &PgPool, operator: &str, name: &str) -> String {
    one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('fo-' || $2, 'pool', array['claude-code'], $1::uuid, 'claude-code', $2) returning id::text",
        &[operator, name],
    )
    .await
}

/// 허용 목록에 `position` 자리로 넣는다(0 이 기본 줄). 풀 줄은 그 기기 주인이 넣은 것으로 적는다.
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

/// 한도 표지 — `minutes` 분 뒤에 풀린다(음수면 이미 풀린 표지).
async fn limit(pool: &PgPool, credential: &str, minutes: &str) {
    run(
        pool,
        "insert into exec_credential_limit(credential_id, reason, until, noted_at) \
         values ($1::uuid, 'quota', now() + make_interval(mins => $2::int), now() - interval '3 hours') \
         on conflict (credential_id) do update set until = excluded.until, noted_at = excluded.noted_at, reason = 'quota'",
        &[credential, minutes],
    )
    .await;
}

async fn unlimit(pool: &PgPool, credential: &str) {
    run(
        pool,
        "delete from exec_credential_limit where credential_id = $1::uuid",
        &[credential],
    )
    .await;
}

async fn pinned(pool: &PgPool, root: &str, agent: &str) -> Option<(Option<String>, String)> {
    sqlx::query_as(
        "select credential_id::text, set_by_kind from thread_agent_credential \
          where thread_root_id = $1::uuid and agent_id = $2::uuid",
    )
    .bind(root)
    .bind(agent)
    .fetch_optional(pool)
    .await
    .unwrap()
}

async fn lease_credential(pool: &PgPool, lease: &str) -> Option<String> {
    sqlx::query_scalar("select credential_id::text from secret_turn_lease where id = $1::uuid")
        .bind(lease)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn tag(a: &Answer) -> String {
    match a {
        Answer::Chosen(Chosen::Pool { name, .. }) => format!("pool:{name}"),
        Answer::Chosen(Chosen::Local { .. }) => "local".into(),
        Answer::Refused(d) => d.code().into(),
        _ => "other".into(),
    }
}

async fn startup(st: &reveal::AgentSecretRevealState, agent: &str, op: &str, root: &str) -> String {
    match cc::startup_credential(st, agent, op, Some(root))
        .await
        .unwrap()
    {
        Startup::Chosen(Ok(Chosen::Pool { name, .. })) => format!("pool:{name}"),
        Startup::Chosen(Ok(_)) => "other".into(),
        Startup::Chosen(Err(d)) => d.code().into(),
    }
}

#[tokio::test]
async fn a_limited_row_fails_over_to_the_next_row_without_pinning() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    cf::enable(cf::Mode::On);
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('fo-owner', 'fo-owner', 'human', 'fo-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('fo-bot', 'fo-bot', 'agent', 'member', false) returning id::text",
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
        "insert into channel(name, kind) values ('fo-one', 'standard') returning id::text",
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
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'fo', 'fo-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let other_op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'fo2', 'fo-op2-hash') returning id::text",
        &[&owner],
    )
    .await;
    let a = pool_line(&pool, &op, "alpha").await;
    let b = pool_line(&pool, &op, "beta").await;
    allow(&pool, &bot, &a, "0").await;
    allow(&pool, &bot, &b, "1").await;

    // ── 1. 표지가 없으면 지금 고르기 그대로 — 기본 줄로 돌고 그 줄로 고정한다.
    let r1 = message(&pool, &ch, &owner).await;
    let l1 = lease(&pool, "fo-tok-1", &bot, &op, &owner, &ch, &r1).await;
    let a1 = cc::turn_credential(&st, &bot, &op, &l1, "fo-tok-1")
        .await
        .unwrap();
    assert_eq!(tag(&a1), "pool:alpha");
    assert_eq!(
        pinned(&pool, &r1, &bot).await,
        Some((Some(a.clone()), "turn".into()))
    );

    // ── 2. 그 줄에 한도 표지 — 첫 턴이 저절로 고정한 스레드는 목록을 따라 다음 줄로 넘어간다. 고정 줄은 그대로다.
    limit(&pool, &a, "60").await;
    let l2 = lease(&pool, "fo-tok-2", &bot, &op, &owner, &ch, &r1).await;
    let a2 = cc::turn_credential(&st, &bot, &op, &l2, "fo-tok-2")
        .await
        .unwrap();
    assert_eq!(tag(&a2), "pool:beta");
    assert_eq!(lease_credential(&pool, &l2).await, Some(b.clone()));
    assert_eq!(
        pinned(&pool, &r1, &bot).await,
        Some((Some(a.clone()), "turn".into()))
    );
    // 기동 답도 같은 줄을 고른다(러너 방식·풀 이름이 턴 답과 어긋나지 않게).
    assert_eq!(startup(&st, &bot, &op, &r1).await, "pool:beta");

    // ── 3. 새 스레드 — 넘겨서 고른 줄로는 고정하지 않는다(기동 답·턴 답 모두).
    let r2 = message(&pool, &ch, &owner).await;
    assert_eq!(startup(&st, &bot, &op, &r2).await, "pool:beta");
    let l3 = lease(&pool, "fo-tok-3", &bot, &op, &owner, &ch, &r2).await;
    let a3 = cc::turn_credential(&st, &bot, &op, &l3, "fo-tok-3")
        .await
        .unwrap();
    assert_eq!(tag(&a3), "pool:beta");
    assert_eq!(pinned(&pool, &r2, &bot).await, None);

    // ── 4. 사람이 고정한 스레드는 넘기지 않는다 — 표지가 서 있어도 그 줄이다.
    run(
        &pool,
        "update thread_agent_credential set set_by_kind = 'human' where thread_root_id = $1::uuid and agent_id = $2::uuid",
        &[&r1, &bot],
    )
    .await;
    let l4 = lease(&pool, "fo-tok-4", &bot, &op, &owner, &ch, &r1).await;
    let a4 = cc::turn_credential(&st, &bot, &op, &l4, "fo-tok-4")
        .await
        .unwrap();
    assert_eq!(tag(&a4), "pool:alpha");
    assert!(cf::plan(&pool, &bot, Some(&r1)).await.unwrap().is_none());

    // ── 5. 다음 줄도 한도면 쓸 줄이 없다 — 넘김이 없던 때의 답(기본 줄)으로 돌아간다.
    limit(&pool, &b, "60").await;
    assert_eq!(startup(&st, &bot, &op, &r2).await, "pool:alpha");

    // ── 6. 다음 줄이 다른 기기의 풀이면 건너뛴다 — 그 기기의 구독으로 돌지 않는다.
    unlimit(&pool, &b).await;
    run(
        &pool,
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        &[&b, &other_op],
    )
    .await;
    assert_eq!(startup(&st, &bot, &op, &r2).await, "pool:alpha");
    run(
        &pool,
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        &[&b, &op],
    )
    .await;

    // ── 7. 이미 풀린 표지는 표지가 아니다.
    limit(&pool, &a, "-60").await;
    assert_eq!(startup(&st, &bot, &op, &r2).await, "pool:alpha");

    // ── 8. 다음 줄이 목록에서 허용이 깨진 줄이면(풀 줄을 기기 주인이 아닌 사람이 넣음) 넘기지 않고 막는다.
    limit(&pool, &a, "60").await;
    run(
        &pool,
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &b, &bot],
    )
    .await;
    assert_eq!(startup(&st, &bot, &op, &r2).await, "combo_not_allowed");
    run(
        &pool,
        "update agent_exec_credential set added_by = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &b, &owner],
    )
    .await;

    // ── 9. 키 상한 표지 — 다음 KST 자정까지, 적은 때는 서버 시각. 더 늦게 풀리는 표지가 있으면 그 때와 까닭을 둔다.
    unlimit(&pool, &b).await;
    cf::mark_key_cap(&pool, &b, now_ms()).await.unwrap();
    let (reason, live, fresh): (String, bool, bool) = sqlx::query_as(
        "select reason, until > now() and until <= now() + interval '24 hours', noted_at > now() - interval '1 minute' \
           from exec_credential_limit where credential_id = $1::uuid",
    )
    .bind(&b)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((reason.as_str(), live, fresh), ("key_cap", true, true));
    run(
        &pool,
        "update exec_credential_limit set reason = 'quota', until = now() + interval '24 hours 30 minutes', noted_at = now() \
          where credential_id = $1::uuid",
        &[&b],
    )
    .await;
    cf::mark_key_cap(&pool, &b, now_ms()).await.unwrap();
    let kept: String = one(
        &pool,
        "select reason from exec_credential_limit where credential_id = $1::uuid",
        &[&b],
    )
    .await;
    assert_eq!(kept, "quota");
}
