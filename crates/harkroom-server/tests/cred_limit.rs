//! 한도 표지(`core/cred_limit.rs`)를 실제 스키마에서 본다 — 한도 알림이 그 임대가 받은 줄에만 서는지, 표지가 선 줄을 단계
//! 고르기가 건너뛰는지. 단계 고르기는 `on` 으로 돈다(표지는 그때만 적는다).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::{
    cred_limit as cl, cred_tier as ct, gate_shadow as gs, lease_pick as lp,
};
use sqlx::PgPool;

/// 운영 기동과 같은 순서로 켠다.
fn switches_on() {
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    cl::enable_limit_report();
    cl::enable_lease_limit();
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
    // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
    sqlx::query(
        "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
    )
    .execute(&pool)
    .await
    .unwrap();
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

    // ── 5. 풀 줄 하나를 여러 기기가 같이 쓴다 — 줄에 적힌 첫 기기가 다른 기기여도, 임대의 기기에 그 풀이 있으면(있음 줄) 선다.
    //    그 기기에 풀이 없으면 서지 않는다. 키 줄에도 서지 않는다.
    unlimit(&pool, &b).await;
    run(
        &pool,
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        &[&b, &other_op],
    )
    .await;
    assert!(report(l2.clone(), "lr-beta", now_ms() + hour).await);
    assert_eq!(
        marks(b.clone()).await,
        Some(("quota".into(), true, true, true))
    );
    unlimit(&pool, &b).await;
    run(
        &pool,
        "delete from credential_presence where credential_id = $1::uuid and operator_id = $2::uuid",
        &[&b, &op],
    )
    .await;
    assert!(!report(l2.clone(), "lr-beta", now_ms() + hour).await);
    assert_eq!(marks(b.clone()).await, None);
    run(
        &pool,
        "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 50)",
        &[&b, &op],
    )
    .await;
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
        // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
        sqlx::query(
            "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
        )
        .execute(&pool)
        .await
        .unwrap();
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
    // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
    sqlx::query(
        "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
    )
    .execute(&pool)
    .await
    .unwrap();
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

/// 풀 줄 하나를 기기 둘(L1·L2)이 같이 쓰고 줄에는 L2 가 적힌 판. 1단계 = 그 풀, 2단계 = 키. 운영처럼 하네스 집합 고르기와
/// 여러 기기 잡기를 켠다.
struct Shared {
    pool: PgPool,
    owner: String,
    ch: String,
    l1: String,
    l2: String,
    line: String,
    key: String,
    secret: String,
}

impl Shared {
    async fn new() -> Option<Self> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
        sqlx::query(
            "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
        )
        .execute(&pool)
        .await
        .unwrap();
        switches_on();
        ct::enable_harness_pick();
        gs::enable(pool.clone(), true);
        let owner = one(
            &pool,
            "insert into account(handle, display_name, kind, login_id, role, is_admin) \
             values ('sp-owner', 'sp-owner', 'human', 'sp-owner', 'member', false) returning id::text",
            &[],
        )
        .await;
        let ch = one(
            &pool,
            "insert into channel(name, kind) values ('sp-one', 'standard') returning id::text",
            &[],
        )
        .await;
        let mut ops = Vec::new();
        for name in ["sp-l1", "sp-l2"] {
            ops.push(
                one(
                    &pool,
                    "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
                     values ($1::uuid, $2, $2 || '-hash', now()) returning id::text",
                    &[&owner, name],
                )
                .await,
            );
        }
        let (l1, l2) = (ops[0].clone(), ops[1].clone());
        let line = pool_line(&pool, &l2, "sp-main").await;
        run(
            &pool,
            "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 3, 3)",
            &[&line, &l1],
        )
        .await;
        let secret = one(
            &pool,
            "insert into secret(name, kind, owner_account_id) values ('sp-key', 'text', $1::uuid) returning id::text",
            &[&owner],
        )
        .await;
        let link = one(
            &pool,
            "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
             values ('sp-link', 'https://llm.example.com/v1', $1::uuid, 'sp-key', $2::uuid) returning id::text",
            &[&secret, &owner],
        )
        .await;
        let key = one(
            &pool,
            "insert into exec_credential(name, kind, harnesses, key_link_id) \
             values ('sp-k', 'key', array['claude-code'], $1::uuid) returning id::text",
            &[&link],
        )
        .await;
        Some(Self {
            pool,
            owner,
            ch,
            l1,
            l2,
            line,
            key,
            secret,
        })
    }

    /// 허용 기기가 `ops` 인 에이전트(배정은 첫 기기).
    async fn bot(&self, handle: &str, ops: &[&str]) -> String {
        let p = &self.pool;
        let bot = one(
            p,
            "insert into account(handle, display_name, kind, role, is_admin) \
             values ($1, $1, 'agent', 'member', false) returning id::text",
            &[handle],
        )
        .await;
        run(
            p,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&bot, &self.owner],
        )
        .await;
        run(
            p,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&self.ch, &bot],
        )
        .await;
        for op in ops {
            run(
                p,
                "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
                &[&bot, op],
            )
            .await;
        }
        run(
            p,
            "insert into agent_assignment (agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $1::uuid)",
            &[&bot, ops[0]],
        )
        .await;
        allow(p, &bot, &self.line, "0").await;
        allow(p, &bot, &self.key, "1").await;
        run(
            p,
            "update agent_exec_credential set tier = 2 where agent_id = $1::uuid and credential_id = $2::uuid",
            &[&bot, &self.key],
        )
        .await;
        run(
            p,
            "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
            &[&self.secret, &bot, &self.ch, &self.owner],
        )
        .await;
        bot
    }

    /// 사람이 새 글로 그 에이전트를 불렀다.
    async fn call(&self, bot: &str) -> String {
        let m = message(&self.pool, &self.ch, &self.owner).await;
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
            &[bot, &m],
        )
        .await;
        m
    }

    /// 그 기기에서 임대를 발급받는다 — (임대 id, 고른 줄). 기다림이면 `Err(단계)`.
    async fn turn(&self, bot: &str, op: &str, cause: &str) -> Result<(String, String), i16> {
        match issue(&self.pool, bot, op, cause, None).await.unwrap() {
            Issue::Ok(i) => {
                let c = lease_credential(&self.pool, &i.lease_id)
                    .await
                    .expect("고른 줄");
                Ok((i.lease_id, c))
            }
            Issue::TierWait { t_star } => Err(t_star),
            other => panic!("{other:?}"),
        }
    }

    /// 새 부름 하나를 그 기기에서 돌리면 고르는 줄.
    async fn next(&self, bot: &str, op: &str) -> Result<String, i16> {
        let cause = self.call(bot).await;
        self.turn(bot, op, &cause).await.map(|(_, c)| c)
    }

    /// 운영과 같은 길의 한도 알림 — 그 기기의 새 턴 하나가 한도에 닿는다.
    async fn hit_limit(&self, lease: &str) -> bool {
        cl::report_quota(
            &self.pool,
            lease,
            cl::RanOn::Pool("sp-main"),
            now_ms() + 60 * 60 * 1000,
        )
        .await
        .unwrap()
    }
}

/// 줄에 적힌 기기(L2)가 아닌 기기(L1)에서 돈 턴의 한도 알림도 표지를 남긴다 — 다시 띄운 같은 부름과 다음 턴이 뒤 단계 키로 간다.
/// 표지는 그 기기에만 서고, 한도가 풀리면 앞 단계 풀로 돌아온다.
#[tokio::test]
async fn a_limit_on_a_device_sharing_the_pool_moves_on_to_the_key() {
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-l1", &[&x.l1]).await;
    let cause = x.call(&bot).await;
    let (lease, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, x.line);
    assert!(x.hit_limit(&lease).await, "L1 의 한도 알림이 표지를 남긴다");
    assert_eq!(
        one(
            &x.pool,
            "select string_agg(operator_id::text, ',') from exec_credential_limit where credential_id = $1::uuid",
            &[&x.line],
        )
        .await,
        x.l1,
        "표지는 알린 기기에만 선다"
    );
    // 같은 부름을 다시 띄운다(QUOTA_REWAKE_SQL) — 새 깨움 없이 새 임대를 받고 키를 고른다.
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&lease],
    )
    .await;
    assert_eq!(x.turn(&bot, &x.l1, &cause).await.unwrap().1, x.key);
    assert_eq!(x.next(&bot, &x.l1).await, Ok(x.key.clone()));
    // 한도가 풀리면 앞 단계로 돌아온다.
    run(
        &x.pool,
        "update exec_credential_limit set noted_at = now() - interval '2 hours', until = now() - interval '1 second' \
          where credential_id = $1::uuid",
        &[&x.line],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l1).await, Ok(x.line.clone()));
}

/// L2 만 한도에 걸렸다. 에이전트가 L1 에서 돌 수 없으면 L1 의 풀을 기다리지 않고 키로 간다.
#[tokio::test]
async fn a_free_pool_on_a_device_the_agent_cannot_run_on_is_not_waited_for() {
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-l2", &[&x.l2]).await;
    let cause = x.call(&bot).await;
    let (lease, got) = x.turn(&bot, &x.l2, &cause).await.unwrap();
    assert_eq!(got, x.line);
    assert!(x.hit_limit(&lease).await);
    assert_eq!(x.next(&bot, &x.l2).await, Ok(x.key.clone()));
}

/// L2 만 한도에 걸렸고 에이전트가 L1 에서도 돌 수 있다 — 키로 넘기지 않는다. L2 는 기다리고 L1 이 풀을 쓴다. 두 기기가 다
/// 한도에 걸리거나, L1 을 허용 기기에서 빼면 그때 키로 간다.
#[tokio::test]
async fn a_free_pool_on_another_device_the_agent_can_run_on_is_used_before_the_key() {
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-both", &[&x.l2, &x.l1]).await;
    let cause = x.call(&bot).await;
    let (lease, _) = x.turn(&bot, &x.l2, &cause).await.unwrap();
    assert!(x.hit_limit(&lease).await);
    assert_eq!(x.next(&bot, &x.l2).await, Err(1), "L2 는 기다린다");
    let cause = x.call(&bot).await;
    let (on_l1, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, x.line, "L1 은 앞 단계 풀을 쓴다");
    // L1 을 허용 기기에서 빼면 L2 는 더 기다리지 않는다.
    run(
        &x.pool,
        "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid",
        &[&bot, &x.l1],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l2).await, Ok(x.key.clone()));
    run(
        &x.pool,
        "insert into agent_operator_allow (agent_id, operator_id) values ($1::uuid, $2::uuid)",
        &[&bot, &x.l1],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l2).await, Err(1));
    // L1 도 한도 — 이제 두 기기 모두 키다.
    assert!(x.hit_limit(&on_l1).await);
    assert_eq!(x.next(&bot, &x.l1).await, Ok(x.key.clone()));
    assert_eq!(x.next(&bot, &x.l2).await, Ok(x.key.clone()));
}

/// 뒤 단계에 쓸 줄이 없는 에이전트(풀 하나뿐)가 L1 에서 한도에 닿았다 — 「설정이 잘못됨」(`wrong_operator`)으로 거절하지 않고 그 풀을
/// 그대로 준다(그 턴이 한도에 닿아 한도 대기 길이 받는다). 기동 답·임대·스레드 없는 물음이 같은 줄이고, 줄에 적힌 기기(L2)와 같다.
/// 그 기기에 풀이 없으면 지금처럼 막힌다.
#[tokio::test]
async fn a_pool_only_agent_keeps_its_limited_pool_on_a_device_sharing_it() {
    let Some(x) = Shared::new().await else { return };
    let st = reveal::load_state(x.pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let bot = x.bot("sp-bot-only", &[&x.l1, &x.l2]).await;
    run(
        &x.pool,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &x.key],
    )
    .await;
    for op in [&x.l1, &x.l2] {
        let cause = x.call(&bot).await;
        let (lease, got) = x.turn(&bot, op, &cause).await.unwrap();
        assert_eq!(got, x.line);
        assert!(x.hit_limit(&lease).await);
    }
    let mut got = Vec::new();
    for (name, op) in [("L2", &x.l2), ("L1", &x.l1)] {
        let cause = x.call(&bot).await;
        got.push(format!(
            "{name} 기동 {}",
            startup(&st, &bot, op, &cause).await
        ));
        let Issue::Ok(i) = issue(&x.pool, &bot, op, &cause, None).await.unwrap() else {
            panic!("임대를 받는다")
        };
        let line = lease_credential(&x.pool, &i.lease_id).await;
        got.push(format!("{name} 임대 {}", line.as_ref() == Some(&x.line)));
        let Startup::Chosen(v) = cc::startup_credential(&st, &bot, op, None).await.unwrap();
        got.push(match v {
            Ok(Chosen::Pool { name: n, .. }) => format!("{name} 스레드 없음 pool:{n}"),
            Ok(_) => format!("{name} 스레드 없음 other"),
            Err(d) => format!("{name} 스레드 없음 {}", d.code()),
        });
    }
    assert_eq!(
        got,
        [
            "L2 기동 pool:sp-main",
            "L2 임대 true",
            "L2 스레드 없음 pool:sp-main",
            "L1 기동 pool:sp-main",
            "L1 임대 true",
            "L1 스레드 없음 pool:sp-main",
        ]
    );
    // L1 에 풀이 없으면 한도 줄로 낮춰 주지 않는다.
    run(
        &x.pool,
        "delete from credential_presence where credential_id = $1::uuid and operator_id = $2::uuid",
        &[&x.line, &x.l1],
    )
    .await;
    let cause = x.call(&bot).await;
    assert_eq!(startup(&st, &bot, &x.l1, &cause).await, "combo_unusable");
}

/// 키만 쓰는 두 기기 에이전트 — 한 기기가 모델 서버에 닿지 못하면 그 기기는 비키고 다른 기기가 같은 키로 받는다. 두 기기가 모두
/// 닿지 못하면 다음 단계로 간다. 같은 부름은 새 임대를 한 번 더 받는다.
#[tokio::test]
async fn an_unreachable_device_hands_the_key_turn_over() {
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-reach", &[&x.l1, &x.l2]).await;
    key_first(&x, &bot).await;
    let cause = x.call(&bot).await;
    let (on_l1, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, x.key);
    let other = x.call(&bot).await;
    let (on_l2, got) = x.turn(&bot, &x.l2, &other).await.unwrap();
    assert_eq!(got, x.key);
    assert!(cl::report_unreachable(&x.pool, &on_l1).await.unwrap());
    assert_eq!(
        one(
            &x.pool,
            "select string_agg(reason || ':' || (operator_id = $2::uuid)::text || ':' || (until <= now() + interval '10 minutes')::text, ',') \
               from exec_credential_limit where credential_id = $1::uuid",
            &[&x.key, &x.l1],
        )
        .await,
        "unreachable:true:true",
        "표지는 알린 기기에만, 짧게 선다"
    );
    // 닿지 못한 기기는 기다리고(다음 단계로 새지 않는다), 다른 기기는 같은 키를 쓴다.
    assert_eq!(x.next(&bot, &x.l1).await, Err(2));
    assert_eq!(x.next(&bot, &x.l2).await, Ok(x.key.clone()));
    // 두 기기 모두 닿지 못하면 다음 단계다 — 앞서 끝난 같은 부름도 새 임대를 받는다.
    assert!(cl::report_unreachable(&x.pool, &on_l2).await.unwrap());
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&on_l1],
    )
    .await;
    assert_eq!(x.turn(&bot, &x.l1, &cause).await.unwrap().1, x.line);
    assert_eq!(x.next(&bot, &x.l2).await, Ok(x.line.clone()));
    // 풀 줄을 받은 임대로는 적지 않는다.
    let c = x.call(&bot).await;
    let (on_pool, _) = x.turn(&bot, &x.l1, &c).await.unwrap();
    assert!(!cl::report_unreachable(&x.pool, &on_pool).await.unwrap());
    // 시간이 지나면 키로 돌아온다.
    run(
        &x.pool,
        "update exec_credential_limit set noted_at = now() - interval '1 hour', until = now() - interval '1 second' \
          where credential_id = $1::uuid",
        &[&x.key],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l1).await, Ok(x.key.clone()));
}

/// 한 기기에서만 도는 에이전트는 기다리지 않고 바로 다음 단계로 간다. 그 표지가 다른 기기에서 도는 에이전트의 키를 막지 않는다.
#[tokio::test]
async fn an_unreachable_only_device_moves_on_to_the_next_tier() {
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-one", &[&x.l1]).await;
    let elsewhere = x.bot("sp-bot-else", &[&x.l2]).await;
    key_first(&x, &bot).await;
    key_first(&x, &elsewhere).await;
    let cause = x.call(&bot).await;
    let (lease, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, x.key);
    assert!(cl::report_unreachable(&x.pool, &lease).await.unwrap());
    assert_eq!(x.next(&bot, &x.l1).await, Ok(x.line.clone()));
    assert_eq!(x.next(&elsewhere, &x.l2).await, Ok(x.key.clone()));
}

/// 기기의 오퍼레이터가 보내는 몸 그대로 `POST /agent/exec-combo/credential/limit` 를 부른다 — (상태, 답).
async fn post_limit(
    x: &Shared,
    agent: &str,
    op: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    use harkroom_server::auth::{Account, Auth, Operator, Via};
    let st = reveal::load_state(x.pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let mut req = axum::extract::Request::builder()
        .method("POST")
        .uri("/agent/exec-combo/credential/limit")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id: agent.into(),
            handle: "sp-bot".into(),
            display_name: "sp-bot".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }),
        operator: Some(Operator {
            id: op.into(),
            owner_account_id: x.owner.clone(),
            name: "sp".into(),
        }),
        via: Some(Via::Operator),
        ..Auth::default()
    });
    let res = cc::limit(axum::extract::State(std::sync::Arc::new(st)), req).await;
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// 기기가 실제로 보내는 알림(`{leaseId, token, reason: "unreachable"}`)을 받아 다음 턴이 다른 기기, 그다음 단계로 간다. 몸에 줄·기기·때를
/// 적어도 읽지 않고, 토큰이 틀리거나 다른 기기·끝난 임대면 표지를 적지 않는다.
#[tokio::test]
async fn the_unreachable_notice_a_device_sends_moves_the_next_turn() {
    use serde_json::json;
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-http", &[&x.l1, &x.l2]).await;
    key_first(&x, &bot).await;
    let issued = |op: String| {
        let (x, bot) = (&x, &bot);
        async move {
            let cause = x.call(bot).await;
            match issue(&x.pool, bot, &op, &cause, None).await.unwrap() {
                Issue::Ok(i) => (i.lease_id.clone(), i.token.clone()),
                other => panic!("{other:?}"),
            }
        }
    };
    let marks = || {
        one(
            &x.pool,
            "select count(*)::text from exec_credential_limit where $1 <> ''",
            &["x"],
        )
    };
    let (lease, token) = issued(x.l1.clone()).await;
    let (lease2, token2) = issued(x.l2.clone()).await;
    let notice = |l: &str, t: &str| json!({"leaseId": l, "token": t, "reason": "unreachable"});

    // 틀린 토큰 · 다른 기기 · 모르는 까닭은 아무것도 적지 않는다.
    let (s, v) = post_limit(&x, &bot, &x.l1, notice(&lease, "nope")).await;
    assert_eq!((s, &v["error"]["code"]), (403, &json!("lease_invalid")));
    let (s, _) = post_limit(&x, &bot, &x.l2, notice(&lease, &token)).await;
    assert_eq!(s, 403);
    let (s, _) = post_limit(
        &x,
        &bot,
        &x.l1,
        json!({"leaseId": lease, "token": token, "reason": "auth"}),
    )
    .await;
    assert_eq!(s, 400);
    assert_eq!(marks().await, "0");

    // 몸의 줄·기기·때는 읽지 않는다 — 임대의 키 줄과 기기에, 서버가 정한 짧은 때까지만 선다.
    let mut body = notice(&lease, &token);
    body["credentialId"] = json!(x.line);
    body["operatorId"] = json!(x.l2);
    body["untilMs"] = json!(now_ms() + 20 * 60 * 60 * 1000);
    let (s, v) = post_limit(&x, &bot, &x.l1, body).await;
    assert_eq!((s, v), (200, json!({"ok": true, "marked": true})));
    assert_eq!(
        one(
            &x.pool,
            "select string_agg(concat_ws('|', credential_id, operator_id, reason, until <= now() + interval '10 minutes'), ',') \
               from exec_credential_limit where $1 <> ''",
            &["x"],
        )
        .await,
        format!("{}|{}|unreachable|t", x.key, x.l1)
    );
    assert_eq!(x.next(&bot, &x.l1).await, Err(2), "이 기기는 비킨다");
    assert_eq!(
        x.next(&bot, &x.l2).await,
        Ok(x.key.clone()),
        "다른 기기가 받는다"
    );

    // 끝난 임대의 알림은 받지 않는다. 살아 있는 임대로 다른 기기도 알리면 다음 단계다.
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&lease],
    )
    .await;
    let (s, _) = post_limit(&x, &bot, &x.l1, notice(&lease, &token)).await;
    assert_eq!(s, 403);
    let (s, v) = post_limit(&x, &bot, &x.l2, notice(&lease2, &token2)).await;
    assert_eq!((s, v), (200, json!({"ok": true, "marked": true})));
    assert_eq!(x.next(&bot, &x.l1).await, Ok(x.line.clone()));
    assert_eq!(x.next(&bot, &x.l2).await, Ok(x.line.clone()));
}

/// 키를 구독 풀보다 앞 단계로 둔다.
async fn key_first(x: &Shared, bot: &str) {
    run(
        &x.pool,
        "update agent_exec_credential set tier = 3 where agent_id = $1::uuid and credential_id = $2::uuid",
        &[bot, &x.line],
    )
    .await;
}

/// 로그인이 없는 기기 — 1단계가 기기 로그인, 2단계가 키다. 알림이 그 기기의 로그인 줄만 짧게 빼 두고, 같은 부름을 다시 띄우면 키로
/// 돈다. 시간이 지나면 로그인으로 돌아온다. 알림이 없으면(로그인이 있는 기기) 늘 로그인이다.
#[tokio::test]
async fn a_device_without_a_login_moves_on_to_the_key_for_a_short_while() {
    let Some(x) = Shared::new().await else { return };
    cl::enable_login_missing();
    let bot = x.bot("sp-bot-nologin", &[&x.l1]).await;
    let local = one(
        &x.pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    run(
        &x.pool,
        "update agent_exec_credential set credential_id = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &x.line, &local],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l1).await, Ok(local.clone()));
    let cause = x.call(&bot).await;
    let (lease, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, local);
    assert!(
        cl::report_quota(&x.pool, &lease, cl::RanOn::NoLogin, 0)
            .await
            .unwrap()
    );
    assert_eq!(
        one(
            &x.pool,
            "select string_agg(reason || ' ' || (operator_id = $2::uuid)::text || ' ' || \
                    (until between now() + interval '14 minutes' and now() + interval '15 minutes')::text, ',') \
               from exec_credential_limit where credential_id = $1::uuid",
            &[&local, &x.l1],
        )
        .await,
        "auth true true"
    );
    // 같은 부름을 다시 띄운다 — 사람이 다시 부르지 않아도 새 임대가 키를 고른다.
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&lease],
    )
    .await;
    let (again, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, x.key);
    // 키로 돈 턴의 알림은 아무 줄도 빼지 않는다.
    assert!(
        !cl::report_quota(&x.pool, &again, cl::RanOn::NoLogin, 0)
            .await
            .unwrap()
    );
    run(
        &x.pool,
        "update exec_credential_limit set noted_at = now() - interval '1 hour', until = now() - interval '1 second' \
          where credential_id = $1::uuid",
        &[&local],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l1).await, Ok(local));
}

/// 기기 로그인 줄 하나뿐인 에이전트 — 알림 뒤 같은 부름을 다시 띄워도 기다리거나 「설정이 잘못됨」으로 막히지 않고 로그인 줄을 그대로
/// 받는다. 그 턴이 또 로그인이 없다고 알려 러너가 까닭을 적은 실패 글로 끝낸다.
#[tokio::test]
async fn a_login_only_agent_gets_its_login_line_again_so_the_turn_can_say_why() {
    let Some(x) = Shared::new().await else { return };
    cl::enable_login_missing();
    let bot = x.bot("sp-bot-loginonly", &[&x.l1]).await;
    let local = one(
        &x.pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    run(
        &x.pool,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &x.key],
    )
    .await;
    run(
        &x.pool,
        "update agent_exec_credential set credential_id = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &x.line, &local],
    )
    .await;
    let cause = x.call(&bot).await;
    let (lease, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, local);
    assert!(
        cl::report_quota(&x.pool, &lease, cl::RanOn::NoLogin, 0)
            .await
            .unwrap()
    );
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&lease],
    )
    .await;
    let (_, got) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(got, local);
    // 표지가 서 있는 동안의 새 부름도 같다.
    assert_eq!(x.next(&bot, &x.l1).await, Ok(local));
}

/// 로그인 없음 표지는 알린 에이전트와 그 하네스에만 걸린다 — 같은 기기에서 같은 로컬 줄을 쓰는 다른 Claude 에이전트와 Codex 에이전트는
/// 로그인이 멀쩡할 수 있으므로 요금이 드는 키로 넘어가지 않는다. 기기 없는 로컬 줄과 기기 로그인 줄이 같다.
#[tokio::test]
async fn a_missing_login_moves_only_the_agent_and_harness_that_reported_it() {
    let Some(x) = Shared::new().await else { return };
    cl::enable_login_missing();
    let shared = one(
        &x.pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    let device = one(
        &x.pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, owner_account_id) \
         values ('sp-device', 'local', '{}', $1::uuid, $2::uuid) returning id::text",
        &[&x.l1, &x.owner],
    )
    .await;
    // 키를 두 하네스가 다 쓴다 — Codex 가 키로 넘어갈 수 있는 판이어야 넘어가지 않는 것을 볼 수 있다.
    run(
        &x.pool,
        "update exec_credential set harnesses = array['claude-code', 'codex'] where id = $1::uuid",
        &[&x.key],
    )
    .await;
    let codex = async |bot: &str| {
        run(
            &x.pool,
            "update agent_config set harness = 'codex' where account_id = $1::uuid",
            &[bot],
        )
        .await;
        run(
            &x.pool,
            "update agent_exec_credential set harness = 'codex' where agent_id = $1::uuid",
            &[bot],
        )
        .await;
    };
    for (n, local) in [("shared", &shared), ("device", &device)] {
        let mut bots = Vec::new();
        for who in ["a", "b", "c"] {
            let bot = x.bot(&format!("sp-{n}-{who}"), &[&x.l1]).await;
            run(
                &x.pool,
                "update agent_exec_credential set credential_id = $3::uuid, added_by = $4::uuid \
                  where agent_id = $1::uuid and credential_id = $2::uuid",
                &[&bot, &x.line, local, &x.owner],
            )
            .await;
            bots.push(bot);
        }
        let (a, b, c) = (&bots[0], &bots[1], &bots[2]);
        codex(c).await;
        for bot in [a, b, c] {
            assert_eq!(x.next(bot, &x.l1).await, Ok(local.clone()), "{n} 알림 전");
        }
        let cause = x.call(a).await;
        let (lease, _) = x.turn(a, &x.l1, &cause).await.unwrap();
        let cause = x.call(b).await;
        let (neighbour, _) = x.turn(b, &x.l1, &cause).await.unwrap();
        assert!(
            cl::report_quota(&x.pool, &lease, cl::RanOn::NoLogin, 0)
                .await
                .unwrap()
        );
        assert_eq!(x.next(a, &x.l1).await, Ok(x.key.clone()), "{n} 알린 Claude");
        assert_eq!(x.next(b, &x.l1).await, Ok(local.clone()), "{n} 다른 Claude");
        assert_eq!(x.next(c, &x.l1).await, Ok(local.clone()), "{n} Codex");
        // 다른 에이전트의 사용 한도는 로그인 없음 표지에 가려지지 않는다 — 더 일찍 풀려도 그 줄을 쓰는 모두에 걸린다.
        assert!(
            cl::report_quota(
                &x.pool,
                &neighbour,
                cl::RanOn::Local,
                now_ms() + 5 * 60 * 1000
            )
            .await
            .unwrap()
        );
        assert_eq!(x.next(b, &x.l1).await, Ok(x.key.clone()), "{n} 한도");
        // 거꾸로 로그인 없음이 살아 있는 한도를 지우지도 않는다.
        assert!(
            cl::report_quota(&x.pool, &lease, cl::RanOn::NoLogin, 0)
                .await
                .unwrap()
        );
        assert_eq!(x.next(b, &x.l1).await, Ok(x.key.clone()), "{n} 한도가 남음");
        // 한도가 걷힌 뒤 로그인 없음만 남은 판에서, 알린 에이전트도 하네스를 Codex 로 바꾸면 로그인 줄로 돈다.
        run(
            &x.pool,
            "delete from exec_credential_limit where credential_id = $1::uuid",
            &[local],
        )
        .await;
        assert!(
            cl::report_quota(&x.pool, &lease, cl::RanOn::NoLogin, 0)
                .await
                .unwrap()
        );
        assert_eq!(x.next(a, &x.l1).await, Ok(x.key.clone()), "{n} 알린 Claude");
        codex(a).await;
        assert_eq!(x.next(a, &x.l1).await, Ok(local.clone()), "{n} 하네스 바꿈");
    }
}

/// 누가 알렸나를 임대에서 읽을 권한이 없는 서버 — 로그인 없음 표지를 적지 않고, 다른 서버가 적은 것이 있어도 걸지 않는다. 키로 넘어가지 않는다.
#[tokio::test]
async fn without_the_lease_grants_a_missing_login_never_moves_to_the_key() {
    let Some(x) = Shared::new().await else { return };
    let bot = x.bot("sp-bot-nogrant", &[&x.l1]).await;
    let local = one(
        &x.pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    run(
        &x.pool,
        "update agent_exec_credential set credential_id = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &x.line, &local],
    )
    .await;
    let cause = x.call(&bot).await;
    let (lease, _) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert!(
        !cl::report_quota(&x.pool, &lease, cl::RanOn::NoLogin, 0)
            .await
            .unwrap()
    );
    run(
        &x.pool,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         values ($1::uuid, $2::uuid, 'auth', now() + interval '15 minutes', now())",
        &[&local, &x.l1],
    )
    .await;
    assert_eq!(x.next(&bot, &x.l1).await, Ok(local));
}

/// 두 넘김이 한 부름에서 잇따른다 — 로그인이 없는 기기의 부름이 키로 넘어가고, 그 키의 모델 서버에도 닿지 못하면 다음 단계(풀)로 간다.
/// 두 표지는 서로 지우지 않고, 알린 기기의 제 줄에만 선다.
#[tokio::test]
async fn a_missing_login_then_an_unreachable_key_moves_one_call_through_both() {
    use serde_json::json;
    let Some(x) = Shared::new().await else { return };
    cl::enable_login_missing();
    let bot = x.bot("sp-bot-both", &[&x.l1, &x.l2]).await;
    let local = login_first(&x, &bot).await;
    allow(&x.pool, &bot, &x.line, "2").await;
    key_first(&x, &bot).await;
    let cause = x.call(&bot).await;
    let mut got = Vec::new();
    for (op, reason) in [(&x.l1, "login"), (&x.l1, "unreachable")] {
        let Issue::Ok(i) = issue(&x.pool, &bot, op, &cause, None).await.unwrap() else {
            panic!("임대를 못 받았다: {reason}")
        };
        got.push(lease_credential(&x.pool, &i.lease_id).await.unwrap());
        let body = json!({"leaseId": i.lease_id, "token": i.token, "reason": reason});
        let (s, v) = post_limit(&x, &bot, op, body).await;
        assert_eq!(
            (s, v),
            (200, json!({"ok": true, "marked": true})),
            "{reason} {got:?} 로그인 줄 {local} · 키 줄 {}",
            x.key
        );
        end(&x, &i.lease_id).await;
    }
    assert_eq!(got, [local.clone(), x.key.clone()]);
    assert_eq!(
        one(
            &x.pool,
            "select string_agg(concat_ws('|', credential_id, operator_id, reason), ',' order by reason) \
               from exec_credential_limit where $1 <> ''",
            &["x"],
        )
        .await,
        format!("{local}|{l1}|auth,{key}|{l1}|unreachable", l1 = x.l1, key = x.key)
    );
    // 다른 기기가 그 키에 닿을 수 있으니 이 기기는 비키고, 다른 기기는 제 로그인으로 받는다.
    assert_eq!(x.next(&bot, &x.l1).await, Err(2));
    assert_eq!(x.next(&bot, &x.l2).await, Ok(local.clone()));
    // 다른 기기도 로그인이 없고 닿지 못하면 같은 부름이 세 번째 자격(풀)으로 간다.
    let other = x.call(&bot).await;
    let (l, c) = x.turn(&bot, &x.l2, &other).await.unwrap();
    assert_eq!(c, local);
    assert!(
        cl::report_quota(&x.pool, &l, cl::RanOn::NoLogin, 0)
            .await
            .unwrap()
    );
    end(&x, &l).await;
    let (l, c) = x.turn(&bot, &x.l2, &other).await.unwrap();
    assert_eq!(c, x.key);
    assert!(cl::report_unreachable(&x.pool, &l).await.unwrap());
    end(&x, &l).await;
    assert_eq!(x.turn(&bot, &x.l1, &cause).await.unwrap().1, x.line);
}

/// 자격이 기기 로그인과 키뿐인 한 기기 에이전트 — 둘 다 막히면 남은 단계를 기다리며 매달리지 않고 줄 하나를 받아 까닭을 알릴 수 있다.
#[tokio::test]
async fn a_single_device_with_both_marks_still_gets_a_line_to_fail_with() {
    let Some(x) = Shared::new().await else { return };
    cl::enable_login_missing();
    let bot = x.bot("sp-bot-stuck", &[&x.l1]).await;
    let local = login_first(&x, &bot).await;
    let cause = x.call(&bot).await;
    let (l, _) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert!(
        cl::report_quota(&x.pool, &l, cl::RanOn::NoLogin, 0)
            .await
            .unwrap()
    );
    end(&x, &l).await;
    let (l, c) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert_eq!(c, x.key);
    assert!(cl::report_unreachable(&x.pool, &l).await.unwrap());
    end(&x, &l).await;
    let (_, c) = x.turn(&bot, &x.l1, &cause).await.unwrap();
    assert!(c == local || c == x.key, "{c}");
}

/// 풀 줄을 기기 로그인 줄로 바꾼다 — 1단계 로그인, 2단계 키. 로그인 줄의 id 를 돌려준다.
async fn login_first(x: &Shared, bot: &str) -> String {
    let local = one(
        &x.pool,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    run(
        &x.pool,
        "update agent_exec_credential set credential_id = $3::uuid where agent_id = $1::uuid and credential_id = $2::uuid",
        &[bot, &x.line, &local],
    )
    .await;
    local
}

async fn end(x: &Shared, lease: &str) {
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[lease],
    )
    .await;
}
