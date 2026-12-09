//! 실행 자격 넘김(`core/cred_failover.rs`, 스위치 `on`)을 실제 스키마에서 본다 — 한도 표지가 선 줄을 건너뛰어 허용 목록의
//! 다음 줄로 답하는지, 넘긴 턴이 스레드를 고정하지 않는지, 사람이 고정한 스레드는 넘기지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! 스위치는 프로세스에 한 번 켠다 — 이 파일의 시험은 모두 `on` 으로 돈다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::Chosen;
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::cred_failover as cf;
use sqlx::PgPool;

/// 이 파일의 시험이 함께 쓰는 런타임 하나.
///
/// 넘김 줄 스위치(`cf::enable_line`)는 프로세스에 한 번만 서고 **처음 부른 시험의 풀**을 든다. 시험마다 런타임이
/// 따로면(`#[tokio::test]`) 그 시험이 먼저 끝나 런타임이 내려간 뒤 다른 시험이 그 풀을 쓰다 io 오류로 깨진다
/// (운영은 런타임이 하나라 해당 없음). 그래서 풀이 사는 런타임을 시험 전체가 같이 쓴다.
fn rt() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
    })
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
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         select c.id, c.operator_id, 'quota', now() + make_interval(mins => $2::int), now() - interval '3 hours' \
           from exec_credential c where c.id = $1::uuid \
         on conflict (credential_id, operator_id) do update set until = excluded.until, noted_at = excluded.noted_at, reason = 'quota'",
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

/// 그 스레드에 선 넘김 줄 수.
async fn failover_lines(pool: &PgPool, root: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from message where thread_root_id = $1::uuid \
            and kind = 'system' and meta -> 'credFailover' ->> 'kind' = 'cred.failover'",
    )
    .bind(root)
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

#[test]
fn a_limited_row_fails_over_to_the_next_row_without_pinning() {
    rt().block_on(a_limited_row_fails_over_to_the_next_row_without_pinning_body());
}

async fn a_limited_row_fails_over_to_the_next_row_without_pinning_body() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    cf::enable(cf::Mode::On);
    // 넘김 줄(C4) — 넘긴 턴마다 그 스레드에 시스템 줄 하나.
    cf::enable_line(harkroom_server::core::msg_post::PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    });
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

    // ── 2′. 넘긴 턴의 스레드에 시스템 줄이 선다 — 같은 임대로 턴 답을 다시 물어도 줄은 하나다. 기동 답은 줄을 남기지 않는다.
    assert_eq!(failover_lines(&pool, &r1).await, 1);
    let again = cc::turn_credential(&st, &bot, &op, &l2, "fo-tok-2")
        .await
        .unwrap();
    assert_eq!(tag(&again), "pool:beta");
    assert_eq!(failover_lines(&pool, &r1).await, 1);
    let (kind, author, meta): (String, String, serde_json::Value) = sqlx::query_as(
        "select kind::text, author_id::text, meta from message \
          where thread_root_id = $1::uuid and meta ? 'credFailover'",
    )
    .bind(&r1)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kind, "system");
    assert_eq!(author, bot);
    assert_eq!(meta["credFailover"]["kind"], "cred.failover");
    assert_eq!(meta["credFailover"]["reason"], "quota");
    assert_eq!(meta["credFailover"]["from"]["kind"], "pool");
    assert_eq!(meta["credFailover"]["to"]["kind"], "pool");
    assert_eq!(meta["i18n"]["key"], "system.credFailover.quota");
    assert_eq!(meta["i18n"]["args"]["agentId"], bot.as_str());
    // 줄 id·주소·비밀은 줄에 없다.
    let text = meta.to_string();
    assert!(!text.contains(&a) && !text.contains(&b), "{text}");
    // 같은 스레드의 다음 턴(새 임대)이 또 넘어가면 그 턴의 줄이 하나 더 선다.
    let l2b = lease(&pool, "fo-tok-2b", &bot, &op, &owner, &ch, &r1).await;
    let a2b = cc::turn_credential(&st, &bot, &op, &l2b, "fo-tok-2b")
        .await
        .unwrap();
    assert_eq!(tag(&a2b), "pool:beta");
    assert_eq!(failover_lines(&pool, &r1).await, 2);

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
    assert!(
        cf::plan(&pool, &bot, Some(&r1), &op)
            .await
            .unwrap()
            .is_none()
    );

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
        "update exec_credential_limit set reason = 'quota', until = now() + interval '24 hours 30 minutes', noted_at = now(), \
                operator_id = (select c.operator_id from exec_credential c where c.id = $1::uuid) \
          where credential_id = $1::uuid",
        &[&b],
    )
    .await;
    // X1: 기기 quota 표지와 어디서나 key_cap 표지는 (자격, 기기) 단위로 따로 선다 — key_cap 이 기기 표지를 덮지 않는다.
    cf::mark_key_cap(&pool, &b, now_ms()).await.unwrap();
    let kept: String = one(
        &pool,
        "select reason from exec_credential_limit where credential_id = $1::uuid and operator_id is not null",
        &[&b],
    )
    .await;
    assert_eq!(kept, "quota");
    let caps: String = one(
        &pool,
        "select count(*)::text from exec_credential_limit \
          where credential_id = $1::uuid and operator_id is null and reason = 'key_cap'",
        &[&b],
    )
    .await;
    assert_eq!(caps, "1");
}

/// 구독 한도 알림(`cf::report_quota`) — 표지는 그 임대가 턴 답에서 받은 풀 줄에만 선다.
#[test]
fn a_quota_report_marks_only_the_row_its_lease_was_given() {
    rt().block_on(a_quota_report_marks_only_the_row_its_lease_was_given_body());
}

async fn a_quota_report_marks_only_the_row_its_lease_was_given_body() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    cf::enable(cf::Mode::On);
    cf::enable_limit_report();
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
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'lr', 'lr-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let other_op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'lr2', 'lr-op2-hash') returning id::text",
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
    let report = |lease: String, root: String, name: &'static str, until: i64| {
        let (pool, bot, ch) = (pool.clone(), bot.clone(), ch.clone());
        async move {
            let l = cf::ReportLease {
                id: &lease,
                agent_id: &bot,
                channel_id: &ch,
                thread_root_id: &root,
            };
            cf::report_quota(&pool, &l, cf::RanOn::Pool(name), now_ms(), until)
                .await
                .unwrap()
        }
    };
    assert!(!report(l1.clone(), r1.clone(), "lr-alpha", now_ms() + hour).await);
    assert_eq!(marks(a.clone()).await, None);

    // ── 2. 턴 답이 풀 줄 alpha 를 줬다 — 그 줄에만 선다. 적은 때는 서버 시각이다.
    let a1 = cc::turn_credential(&st, &bot, &op, &l1, "lr-tok-1")
        .await
        .unwrap();
    assert_eq!(tag(&a1), "pool:lr-alpha");
    // 러너가 실제로 쓴 풀 이름이 임대 줄의 이름과 다르면 서지 않는다 — 이름으로 다른 줄(beta)을 고르지도 않는다.
    assert!(!report(l1.clone(), r1.clone(), "lr-beta", now_ms() + hour).await);
    assert_eq!(marks(a.clone()).await, None);
    assert_eq!(marks(b.clone()).await, None);
    assert!(report(l1.clone(), r1.clone(), "lr-alpha", now_ms() + hour).await);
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
    assert!(report(l1.clone(), r1.clone(), "lr-alpha", now_ms() + hour / 2).await);
    let until_after: String = one(
        &pool,
        "select until::text from exec_credential_limit where credential_id = $1::uuid",
        &[&a],
    )
    .await;
    assert_eq!(until_before, until_after);
    assert!(!report(l1.clone(), r1.clone(), "lr-alpha", now_ms() - hour).await);

    // ── 4. 아주 먼 때는 24시간 뒤로 잘린다(표의 검사에 걸리지 않는다).
    let l2 = lease(&pool, "lr-tok-2", &bot, &op, &owner, &ch, &r1).await;
    let a2 = cc::turn_credential(&st, &bot, &op, &l2, "lr-tok-2")
        .await
        .unwrap();
    assert_eq!(tag(&a2), "pool:lr-beta");
    assert!(report(l2.clone(), r1.clone(), "lr-beta", now_ms() + 1000 * hour).await);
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
    assert!(!report(l2.clone(), r1.clone(), "lr-beta", now_ms() + hour).await);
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
        assert!(!report(l2.clone(), r1.clone(), "lr-beta", now_ms() + hour).await);
        assert_eq!(marks(key).await, None);
    }
}

/// H12-A — 서버 풀 없이(기기 로그인으로) 돈 턴의 한도 알림. 기기 없는 로컬 줄(여러 기기·에이전트가 같이 쓰는 줄 하나)에도
/// 표지는 (줄, 임대 기기)로만 선다 — 다른 기기의 로컬은 그대로 쓸 수 있다.
#[test]
fn a_local_quota_report_marks_the_shared_local_line_on_the_lease_device_only() {
    rt().block_on(async {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        cf::enable(cf::Mode::On);
        cf::enable_limit_report();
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
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'll', 'll-op-hash') returning id::text",
            &[&owner],
        )
        .await;
        let other_op = one(
            &pool,
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'll2', 'll-op2-hash') returning id::text",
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
        let report = |on: cf::RanOn<'static>| {
            let (pool, bot, ch, l, r) = (pool.clone(), bot.clone(), ch.clone(), l.clone(), r.clone());
            async move {
                let lease = cf::ReportLease {
                    id: &l,
                    agent_id: &bot,
                    channel_id: &ch,
                    thread_root_id: &r,
                };
                cf::report_quota(&pool, &lease, on, now_ms(), now_ms() + hour)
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
        assert!(!report(cf::RanOn::Local).await);
        // ── 2. 임대 줄이 풀이면 local 알림으로는 서지 않는다(풀은 풀 이름 알림만).
        run(
            &pool,
            "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
            &[&l, &p],
        )
        .await;
        assert!(!report(cf::RanOn::Local).await);
        // ── 3. 임대 줄이 공유 로컬이면 (줄, 임대 기기)에만 선다. 풀 이름 알림으로는 서지 않는다.
        run(
            &pool,
            "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
            &[&l, &local],
        )
        .await;
        assert!(!report(cf::RanOn::Pool("ll-alpha")).await);
        assert!(report(cf::RanOn::Local).await);
        assert_eq!(marks(op.clone()).await, "1");
        assert_eq!(marks(other_op.clone()).await, "0");
        // ── 4. 넘김 후보: 그 기기에서는 로컬에 표지가 보이고, 다른 기기에서는 안 보인다.
        let here = cf::plan(&pool, &bot, Some(&r), &op).await.unwrap().unwrap();
        assert_eq!(here[0].row.id.as_deref(), Some(local.as_str()));
        assert_eq!(here[0].limit, Some(cf::Limit::Quota));
        let there = cf::plan(&pool, &bot, Some(&r), &other_op).await.unwrap().unwrap();
        assert_eq!(there[0].row.id.as_deref(), Some(local.as_str()));
        assert_eq!(there[0].limit, None, "공유 로컬 줄이라도 다른 기기는 막지 않는다");

        run(
            &pool,
            "delete from exec_credential_limit where credential_id = $1::uuid and operator_id = $2::uuid",
            &[&local, &op],
        )
        .await;
    });
}

/// 임대 발급 tx 에서 자격 적기(X3a `cf::pick_for_lease`) — 턴 답을 묻지 않는 풀 방식 턴의 임대에도 받은 줄과 넘김 줄이 남는다.
#[test]
fn a_pool_turn_gets_its_row_and_line_at_lease_time() {
    rt().block_on(a_pool_turn_gets_its_row_and_line_at_lease_time_body());
}

async fn a_pool_turn_gets_its_row_and_line_at_lease_time_body() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    cf::enable(cf::Mode::On);
    cf::enable_limit_report();
    cf::enable_line(harkroom_server::core::msg_post::PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    });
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
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'ln', 'ln-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let a = pool_line(&pool, &op, "ln-alpha").await;
    let b = pool_line(&pool, &op, "ln-beta").await;
    allow(&pool, &bot, &a, "0").await;
    allow(&pool, &bot, &b, "1").await;

    // ── 1. 표지가 없으면 맨 앞 줄이 임대에 적히고 줄은 서지 않는다.
    let r1 = message(&pool, &ch, &owner).await;
    assert_eq!(startup(&st, &bot, &op, &r1).await, "pool:ln-alpha");
    let l1 = lease(&pool, "ln-tok-1", &bot, &op, &owner, &ch, &r1).await;
    assert_eq!(lease_credential(&pool, &l1).await, None);
    let noted = cf::pick_and_settle(
        &pool,
        &cf::Turn {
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
    assert_eq!(failover_lines(&pool, &r1).await, 0);

    // ── 2. 그 임대의 한도 알림은 턴 답 없이도 그 줄에 선다.
    let l = cf::ReportLease {
        id: &l1,
        agent_id: &bot,
        channel_id: &ch,
        thread_root_id: &r1,
    };
    assert!(
        cf::report_quota(
            &pool,
            &l,
            cf::RanOn::Pool("ln-alpha"),
            now_ms(),
            now_ms() + 60 * 60 * 1000
        )
        .await
        .unwrap()
    );

    // ── 3. 다음 턴 — 기동 답이 다음 줄로 넘기고, 임대 발급 때 그 줄이 적히며 스레드에 줄 하나가 선다. 다시 불러도 하나다.
    assert_eq!(startup(&st, &bot, &op, &r1).await, "pool:ln-beta");
    assert_eq!(failover_lines(&pool, &r1).await, 0);
    let l2 = lease(&pool, "ln-tok-2", &bot, &op, &owner, &ch, &r1).await;
    let noted = cf::pick_and_settle(
        &pool,
        &cf::Turn {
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
    assert_eq!(failover_lines(&pool, &r1).await, 1);
    cf::pick_and_settle(
        &pool,
        &cf::Turn {
            lease_id: &l2,
            agent_id: &bot,
            operator_id: &op,
            channel_id: &ch,
            thread_root_id: &r1,
        },
    )
    .await
    .unwrap();
    assert_eq!(failover_lines(&pool, &r1).await, 1);
    // 앞 턴의 임대는 그대로다.
    assert_eq!(
        lease_credential(&pool, &l1).await.as_deref(),
        Some(a.as_str())
    );
}
