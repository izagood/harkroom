//! 한도 표지(`core/cred_limit.rs`)를 실제 스키마에서 본다 — 한도 알림이 그 임대가 받은 줄에만 서는지, 표지가 선 줄을 단계
//! 고르기가 건너뛰는지. 단계 고르기는 `on` 으로 돈다(표지는 그때만 적는다).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::{cred_limit as cl, cred_tier as ct, lease_pick as lp};
use sqlx::PgPool;

/// 운영 기동과 같은 순서로 켠다.
fn switches_on() {
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    cl::enable_limit_report();
}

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

/// 풀 줄 하나 — 그 기기의 풀 `name`. 그 기기에 로그인이 하나 있다(용량은 시험의 임대 수보다 넉넉하다).
async fn pool_line(pool: &PgPool, operator: &str, name: &str) -> String {
    let id = one(
        pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         select 'fo-' || $2, 'pool', array['claude-code'], o.id, 'claude-code', $2, o.owner_account_id \
           from operator o where o.id = $1::uuid returning id::text",
        &[operator, name],
    )
    .await;
    run(
        pool,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 50)",
        &[&id, operator],
    )
    .await;
    id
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
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         select $1::uuid, c.id, $3::int = 0, $3::int, 1, (select o.owner_account_id from operator o where o.id = c.operator_id) \
           from exec_credential c where c.id = $2::uuid",
        &[agent, credential, position],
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

/// 구독 한도 알림(`cl::report_quota`) — 표지는 그 임대가 턴 답에서 받은 풀 줄에만 선다.
#[tokio::test]
async fn a_quota_report_marks_only_the_row_its_lease_was_given() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    switches_on();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('lr-owner', 'lr-owner', 'human', 'lr-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('lr-bot', 'lr-bot', 'agent', 'member', false) returning id::text",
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
        "insert into channel(name, kind) values ('lr-one', 'standard') returning id::text",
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
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'lr', 'lr-op-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let other_op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'lr2', 'lr-op2-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let a = pool_line(&pool, &op, "lr-alpha").await;
    let b = pool_line(&pool, &op, "lr-beta").await;
    allow(&pool, &bot, &a, "0").await;
    allow(&pool, &bot, &b, "1").await;
    let marks = |id: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, bool, bool, bool)>(
                "select reason, until > now(), until <= now() + interval '24 hours', \
                        noted_at between now() - interval '1 minute' and now() \
                   from exec_credential_limit where credential_id = $1::uuid",
            )
            .bind(id)
            .fetch_optional(&pool)
            .await
            .unwrap()
        }
    };
    let hour = 60 * 60 * 1000;

    // ── 1. 턴 답을 받기 전의 임대에는 자격이 안 적혔다 — 알려도 아무 줄에도 서지 않는다.
    let r1 = message(&pool, &ch, &owner).await;
    let l1 = lease(&pool, "lr-tok-1", &bot, &op, &owner, &ch, &r1).await;
    let report = |lease: String, name: &'static str, until: i64| {
        let pool = pool.clone();
        async move {
            cl::report_quota(&pool, &lease, cl::RanOn::Pool(name), until)
                .await
                .unwrap()
        }
    };
    assert!(!report(l1.clone(), "lr-alpha", now_ms() + hour).await);
    assert_eq!(marks(a.clone()).await, None);

    // ── 2. 턴 답이 풀 줄 alpha 를 줬다 — 그 줄에만 선다. 적은 때는 서버 시각이다.
    let a1 = cc::turn_credential_as_owner(&st, &bot, &op, &l1, "lr-tok-1")
        .await
        .unwrap();
    assert_eq!(tag(&a1), "pool:lr-alpha");
    // 러너가 실제로 쓴 풀 이름이 임대 줄의 이름과 다르면 서지 않는다 — 이름으로 다른 줄(beta)을 고르지도 않는다.
    assert!(!report(l1.clone(), "lr-beta", now_ms() + hour).await);
    assert_eq!(marks(a.clone()).await, None);
    assert_eq!(marks(b.clone()).await, None);
    assert!(report(l1.clone(), "lr-alpha", now_ms() + hour).await);
    assert_eq!(
        marks(a.clone()).await,
        Some(("quota".into(), true, true, true))
    );
    assert_eq!(marks(b.clone()).await, None);
    // 표지가 섰으니 다음 턴은 다음 줄로 넘어간다.
    assert_eq!(startup(&st, &bot, &op, &r1).await, "pool:lr-beta");

    // ── 3. 더 이른 때를 다시 알려도 늦은 때가 남는다. 지난 때는 적지 않는다(DB 시각으로 다시 본다).
    let until_before: String = one(
        &pool,
        "select until::text from exec_credential_limit where credential_id = $1::uuid",
        &[&a],
    )
    .await;
    assert!(report(l1.clone(), "lr-alpha", now_ms() + hour / 2).await);
    let until_after: String = one(
        &pool,
        "select until::text from exec_credential_limit where credential_id = $1::uuid",
        &[&a],
    )
    .await;
    assert_eq!(until_before, until_after);
    assert!(!report(l1.clone(), "lr-alpha", now_ms() - hour).await);

    // ── 4. 아주 먼 때는 24시간 뒤로 잘린다(표의 검사에 걸리지 않는다).
    let l2 = lease(&pool, "lr-tok-2", &bot, &op, &owner, &ch, &r1).await;
    let a2 = cc::turn_credential_as_owner(&st, &bot, &op, &l2, "lr-tok-2")
        .await
        .unwrap();
    assert_eq!(tag(&a2), "pool:lr-beta");
    assert!(report(l2.clone(), "lr-beta", now_ms() + 1000 * hour).await);
    assert_eq!(
        marks(b.clone()).await,
        Some(("quota".into(), true, true, true))
    );

    // ── 5. 그 줄이 이제 다른 기기 것이면 서지 않는다. 키 줄에도 서지 않는다.
    unlimit(&pool, &b).await;
    run(
        &pool,
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        &[&b, &other_op],
    )
    .await;
    assert!(!report(l2.clone(), "lr-beta", now_ms() + hour).await);
    assert_eq!(marks(b.clone()).await, None);
    run(
        &pool,
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        &[&b, &op],
    )
    .await;
    let key: Option<String> =
        sqlx::query_scalar("select id::text from exec_credential where kind = 'key' limit 1")
            .fetch_optional(&pool)
            .await
            .unwrap();
    if let Some(key) = key {
        run(
            &pool,
            "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
            &[&l2, &key],
        )
        .await;
        assert!(!report(l2.clone(), "lr-beta", now_ms() + hour).await);
        assert_eq!(marks(key).await, None);
    }
}

/// H12-A — 서버 풀 없이(기기 로그인으로) 돈 턴의 한도 알림. 기기 없는 로컬 줄(여러 기기·에이전트가 같이 쓰는 줄 하나)에도
/// 표지는 (줄, 임대 기기)로만 선다 — 다른 기기의 로컬은 그대로 쓸 수 있다.
#[tokio::test]
async fn a_local_quota_report_marks_the_shared_local_line_on_the_lease_device_only() {
    {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        switches_on();
        let owner = one(
            &pool,
            "insert into account(handle, display_name, kind, login_id, role, is_admin) \
             values ('ll-owner', 'll-owner', 'human', 'll-owner', 'member', false) returning id::text",
            &[],
        )
        .await;
        let bot = one(
            &pool,
            "insert into account(handle, display_name, kind, role, is_admin) \
             values ('ll-bot', 'll-bot', 'agent', 'member', false) returning id::text",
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
            "insert into channel(name, kind) values ('ll-one', 'standard') returning id::text",
            &[],
        )
        .await;
        let op = one(
            &pool,
            "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'll', 'll-op-hash', now()) returning id::text",
            &[&owner],
        )
        .await;
        let other_op = one(
            &pool,
            "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'll2', 'll-op2-hash', now()) returning id::text",
            &[&owner],
        )
        .await;
        // 기기 없는 로컬 줄은 하나뿐이다(마이그레이션이 세웠다).
        let local = one(
            &pool,
            "select id::text from exec_credential where kind = 'local' and operator_id is null",
            &[],
        )
        .await;
        let p = pool_line(&pool, &op, "ll-alpha").await;
        allow(&pool, &bot, &local, "0").await;
        allow(&pool, &bot, &p, "1").await;
        let r = message(&pool, &ch, &owner).await;
        let l = lease(&pool, "ll-tok-1", &bot, &op, &owner, &ch, &r).await;
        let hour = 60 * 60 * 1000;
        let report = |on: cl::RanOn<'static>| {
            let (pool, l) = (pool.clone(), l.clone());
            async move {
                cl::report_quota(&pool, &l, on, now_ms() + hour)
                    .await
                    .unwrap()
            }
        };
        let marks = |op: String| {
            let (pool, local) = (pool.clone(), local.clone());
            async move {
                one(
                    &pool,
                    "select count(*)::text from exec_credential_limit \
                      where credential_id = $1::uuid and operator_id = $2::uuid and reason = 'quota' and until > now()",
                    &[&local, &op],
                )
                .await
            }
        };

        // ── 1. 자격이 안 적힌 임대 — 서지 않는다.
        assert!(!report(cl::RanOn::Local).await);
        // ── 2. 임대 줄이 풀이면 local 알림으로는 서지 않는다(풀은 풀 이름 알림만).
        run(
            &pool,
            "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
            &[&l, &p],
        )
        .await;
        assert!(!report(cl::RanOn::Local).await);
        // ── 3. 임대 줄이 공유 로컬이면 (줄, 임대 기기)에만 선다. 풀 이름 알림으로는 서지 않는다.
        run(
            &pool,
            "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
            &[&l, &local],
        )
        .await;
        assert!(!report(cl::RanOn::Pool("ll-alpha")).await);
        assert!(report(cl::RanOn::Local).await);
        assert_eq!(marks(op.clone()).await, "1");
        assert_eq!(marks(other_op.clone()).await, "0");
        // ── 4. 단계 고르기의 재료: 그 기기에서는 로컬에 표지가 보이고, 다른 기기에서는 안 보인다.
        let mut c = pool.acquire().await.unwrap();
        let limited = async |c: &mut sqlx::PgConnection, op: &str| {
            let rows = ct::load(c, &bot, &r, op, &ch).await.unwrap().unwrap();
            let line = rows
                .iter()
                .find(|x| x.row.id.as_deref() == Some(local.as_str()))
                .unwrap();
            line.limited_here
        };
        assert_eq!(limited(&mut c, &op).await, Some(cl::Limit::Quota));
        assert_eq!(
            limited(&mut c, &other_op).await,
            None,
            "공유 로컬 줄이라도 다른 기기는 막지 않는다"
        );
        drop(c);

        run(
            &pool,
            "delete from exec_credential_limit where credential_id = $1::uuid and operator_id = $2::uuid",
            &[&local, &op],
        )
        .await;
    }
}

/// 임대 발급 tx 에서 자격 적기(X3a `lp::pick_for_lease`) — 턴 답을 묻지 않는 풀 방식 턴의 임대에도 받은 줄이 남는다.
#[tokio::test]
async fn a_pool_turn_gets_its_row_at_lease_time() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    switches_on();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('ln-owner', 'ln-owner', 'human', 'ln-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        &pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('ln-bot', 'ln-bot', 'agent', 'member', false) returning id::text",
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
        "insert into channel(name, kind) values ('ln-one', 'standard') returning id::text",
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
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'ln', 'ln-op-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let a = pool_line(&pool, &op, "ln-alpha").await;
    let b = pool_line(&pool, &op, "ln-beta").await;
    allow(&pool, &bot, &a, "0").await;
    allow(&pool, &bot, &b, "1").await;

    // ── 1. 표지가 없으면 맨 앞 줄이 임대에 적힌다.
    let r1 = message(&pool, &ch, &owner).await;
    assert_eq!(startup(&st, &bot, &op, &r1).await, "pool:ln-alpha");
    let l1 = lease(&pool, "ln-tok-1", &bot, &op, &owner, &ch, &r1).await;
    assert_eq!(lease_credential(&pool, &l1).await, None);
    let noted = lp::pick_and_settle(
        &pool,
        &lp::Turn {
            lease_id: &l1,
            agent_id: &bot,
            operator_id: &op,
            channel_id: &ch,
            thread_root_id: &r1,
        },
    )
    .await
    .unwrap();
    assert_eq!(noted.as_deref(), Some(a.as_str()));
    assert_eq!(
        lease_credential(&pool, &l1).await.as_deref(),
        Some(a.as_str())
    );

    // ── 2. 그 임대의 한도 알림은 턴 답 없이도 그 줄에 선다.
    assert!(
        cl::report_quota(
            &pool,
            &l1,
            cl::RanOn::Pool("ln-alpha"),
            now_ms() + 60 * 60 * 1000
        )
        .await
        .unwrap()
    );

    // ── 3. 다음 턴 — 기동 답이 다음 줄로 넘기고, 임대 발급 때 그 줄이 적힌다.
    assert_eq!(startup(&st, &bot, &op, &r1).await, "pool:ln-beta");
    let l2 = lease(&pool, "ln-tok-2", &bot, &op, &owner, &ch, &r1).await;
    let noted = lp::pick_and_settle(
        &pool,
        &lp::Turn {
            lease_id: &l2,
            agent_id: &bot,
            operator_id: &op,
            channel_id: &ch,
            thread_root_id: &r1,
        },
    )
    .await
    .unwrap();
    assert_eq!(noted.as_deref(), Some(b.as_str()));
    assert_eq!(
        lease_credential(&pool, &l2).await.as_deref(),
        Some(b.as_str())
    );
    lp::pick_and_settle(
        &pool,
        &lp::Turn {
            lease_id: &l2,
            agent_id: &bot,
            operator_id: &op,
            channel_id: &ch,
            thread_root_id: &r1,
        },
    )
    .await
    .unwrap();
    // 앞 턴의 임대는 그대로다.
    assert_eq!(
        lease_credential(&pool, &l1).await.as_deref(),
        Some(a.as_str())
    );
}

/// 키 상한 표지 — 다음 KST 자정까지, 적은 때는 서버 시각. 기기 quota 표지와 어디서나 key_cap 표지는 (자격, 기기) 단위로 따로 선다.
#[tokio::test]
async fn a_key_cap_mark_stands_beside_a_device_quota_mark() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('kc-owner', 'kc-owner', 'human', 'kc-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'kc', 'kc-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let b = pool_line(&pool, &op, "kc-beta").await;
    cl::mark_key_cap(&pool, &b, now_ms()).await.unwrap();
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
        "update exec_credential_limit set reason = 'quota', until = now() + interval '24 hours 30 minutes', noted_at = now(), \
                operator_id = $2::uuid where credential_id = $1::uuid",
        &[&b, &op],
    )
    .await;
    cl::mark_key_cap(&pool, &b, now_ms()).await.unwrap();
    let kinds = one(
        &pool,
        "select string_agg(reason || ':' || (operator_id is null), ',' order by reason) \
           from exec_credential_limit where credential_id = $1::uuid",
        &[&b],
    )
    .await;
    assert_eq!(kinds, "key_cap:true,quota:false");
}
