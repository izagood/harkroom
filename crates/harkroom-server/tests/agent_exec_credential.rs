//! CR2 — 그 턴의 실행 자격 줄을 서버가 고르는 순서와 스레드 고정(`core/agent_exec_credential.rs`)을 실제 스키마에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
//! 시험 DB 에는 비밀 키가 없다 — 값 사슬을 다 지난 것은 「지금 판 없음」(`no_value`)으로 본다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer, Startup};
use harkroom_server::core::agent_exec_credential::{self as xc, Chosen, Denial};
use harkroom_server::core::agent_secret_reveal as reveal;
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

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    run(
        pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&id, owner],
    )
    .await;
    id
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

/// 살아 있는 임대. 원인 글은 임대마다 새로 만든다((에이전트, 원인 글)이 유일하다).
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

/// 허용 목록에 줄을 넣는다(「설정함」 표지도 같이 세운다). 풀 줄은 그 기기 주인이 넣은 것으로 적는다 — 판정이 그것만 센다.
async fn allow(pool: &PgPool, agent: &str, credential: &str, default: bool) {
    run(
        pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[agent],
    )
    .await;
    run(
        pool,
        if default {
            "insert into agent_exec_credential(agent_id, credential_id, is_default, added_by) \
             select $1::uuid, c.id, true, (select o.owner_account_id from operator o where o.id = c.operator_id) \
               from exec_credential c where c.id = $2::uuid"
        } else {
            "insert into agent_exec_credential(agent_id, credential_id, added_by) \
             select $1::uuid, c.id, (select o.owner_account_id from operator o where o.id = c.operator_id) \
               from exec_credential c where c.id = $2::uuid"
        },
        &[agent, credential],
    )
    .await;
}

/// 그 에이전트의 기본 자격을 바꾼다(허용 목록에 이미 있는 줄로).
async fn set_default(pool: &PgPool, agent: &str, credential: &str) {
    run(
        pool,
        "update agent_exec_credential set is_default = false where agent_id = $1::uuid",
        &[agent],
    )
    .await;
    run(
        pool,
        "update agent_exec_credential set is_default = true where agent_id = $1::uuid and credential_id = $2::uuid",
        &[agent, credential],
    )
    .await;
}

/// 그 (스레드, 에이전트)의 고정 줄 — `(자격 id, 누가 적었나)`. 줄이 없으면 None.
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

fn tag(a: &Answer) -> String {
    match a {
        Answer::LeaseInvalid => "lease_invalid".into(),
        Answer::Secret(d) => format!("secret:{}", d.code()),
        Answer::Chosen(Chosen::Local { .. }) => "local".into(),
        Answer::Chosen(Chosen::Pool { name, .. }) => format!("pool:{name}"),
        Answer::Chosen(Chosen::Key { .. }) => "key-without-value".into(),
        Answer::Refused(d) => d.code().into(),
        Answer::KeyCap => "key_cap".into(),
        Answer::CredentialKey { .. } => "key".into(),
        Answer::Raced => "raced".into(),
    }
}

/// 그 임대에 적힌 「턴이 실제 쓴 자격」(s307 ②, 마이그레이션 217).
async fn lease_credential(pool: &PgPool, lease: &str) -> Option<String> {
    sqlx::query_scalar("select credential_id::text from secret_turn_lease where id = $1::uuid")
        .bind(lease)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// s307 ② — 턴 답이 고른 자격 줄 id 가 그 턴의 임대에 적히고, 글 올리기 길은 그 (에이전트, 스레드)의
/// 살아 있는 최근 임대에서 그 id 를 읽는다. 다른 에이전트·다른 스레드·끝난 임대·지운 줄이면 없다.
#[tokio::test]
async fn turn_records_the_credential_it_used_and_posts_read_it() {
    use harkroom_server::core::mcp::msg_post::turn_used_credential;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('tu-owner', 'tu-owner', 'human', 'tu-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = agent(&pool, "tu-bot", &owner).await;
    let other = agent(&pool, "tu-other", &owner).await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('tu-one', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'tu', 'tu-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local'",
        &[],
    )
    .await;
    let line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('tu-pool-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'main') returning id::text",
        &[&op],
    )
    .await;

    // ── 1. 설정하지 않은 에이전트 — 로컬로 돌고, 임대에 로컬 줄 id 가 적힌다. 글 길은 그것을 읽는다.
    let r1 = message(&pool, &ch, &owner).await;
    let l1 = lease(&pool, "tu-tok-1", &bot, &op, &owner, &ch, &r1).await;
    assert_eq!(lease_credential(&pool, &l1).await, None);
    let a1 = cc::turn_credential(&st, &bot, &op, &l1, "tu-tok-1")
        .await
        .unwrap();
    assert_eq!(tag(&a1), "local");
    assert_eq!(lease_credential(&pool, &l1).await, Some(local.clone()));
    assert_eq!(
        turn_used_credential(&pool, &bot, &r1).await,
        Some(local.clone())
    );
    // 같은 스레드의 다른 에이전트는 이 임대를 읽지 않는다.
    assert_eq!(turn_used_credential(&pool, &other, &r1).await, None);

    // ── 2. 풀 줄을 기본으로 둔 뒤 새 스레드 — 그 줄이 적히고, 그 스레드의 글은 그 줄을 읽는다(앞 스레드는 그대로 로컬).
    allow(&pool, &bot, &line, true).await;
    let r2 = message(&pool, &ch, &owner).await;
    let l2 = lease(&pool, "tu-tok-2", &bot, &op, &owner, &ch, &r2).await;
    let a2 = cc::turn_credential(&st, &bot, &op, &l2, "tu-tok-2")
        .await
        .unwrap();
    assert_eq!(tag(&a2), "pool:main");
    assert_eq!(lease_credential(&pool, &l2).await, Some(line.clone()));
    assert_eq!(
        turn_used_credential(&pool, &bot, &r2).await,
        Some(line.clone())
    );
    assert_eq!(
        turn_used_credential(&pool, &bot, &r1).await,
        Some(local.clone())
    );

    // ── 3. 끝난 임대는 읽지 않는다.
    run(
        &pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&l1],
    )
    .await;
    assert_eq!(turn_used_credential(&pool, &bot, &r1).await, None);

    // ── KB1. 토큰 줄 꼬리표 — 임대에서 채널·스레드·자격 줄(과 종류)을 붙인다. 끝난 임대(l1)도 읽는다(턴 끝 보고는 끝난 뒤에 온다).
    use harkroom_server::core::measure::{tag_turn_tokens, turn_tokens_event};
    let tokens = |account: &str, lease: &str| {
        turn_tokens_event(
            account,
            &serde_json::json!({ "input": 10, "output": 5, "turnLeaseId": lease }),
        )
        .unwrap()
    };
    let e1 = tag_turn_tokens(&pool, tokens(&bot, &l1)).await;
    assert_eq!(e1.channel_id.as_deref(), Some(ch.as_str()));
    assert_eq!(e1.thread_root_id.as_deref(), Some(r1.as_str()));
    assert_eq!(e1.value, Some(15));
    let d1 = e1.detail.unwrap();
    assert_eq!(d1["credentialId"], local.as_str());
    assert_eq!(d1["credentialKind"], "local");
    let e2 = tag_turn_tokens(&pool, tokens(&bot, &l2)).await;
    assert_eq!(e2.thread_root_id.as_deref(), Some(r2.as_str()));
    let d2 = e2.detail.unwrap();
    assert_eq!(d2["credentialId"], line.as_str());
    assert_eq!(d2["credentialKind"], "pool");
    // 남의 임대 id 를 적어 보내면 아무것도 붙지 않는다(줄은 그대로 남는다).
    let ex = tag_turn_tokens(&pool, tokens(&other, &l2)).await;
    assert_eq!(ex, tokens(&other, &l2));
    // 임대 id 가 없는 줄(옛 러너)·없는 임대도 그대로다.
    let plain = turn_tokens_event(&bot, &serde_json::json!({ "input": 1 })).unwrap();
    assert_eq!(tag_turn_tokens(&pool, plain.clone()).await, plain);
    let ghost = tokens(&bot, "00000000-0000-4000-8000-00000000dead");
    assert_eq!(tag_turn_tokens(&pool, ghost.clone()).await, ghost);

    // ── 4. 줄이 지워지면 임대 칸은 비고(set null) 임대 줄은 남는다. 글 길은 없음으로 읽는다.
    run(
        &pool,
        "delete from exec_credential where id = $1::uuid",
        &[&line],
    )
    .await;
    assert_eq!(lease_credential(&pool, &l2).await, None);
    assert_eq!(turn_used_credential(&pool, &bot, &r2).await, None);
    // KB1 — 자격 줄이 지워진 임대는 스레드만 붙고 자격 칸은 없다.
    let e4 = tag_turn_tokens(&pool, tokens(&bot, &l2)).await;
    assert_eq!(e4.thread_root_id.as_deref(), Some(r2.as_str()));
    let d4 = e4.detail.unwrap();
    assert!(d4.get("credentialId").is_none() && d4.get("credentialKind").is_none());
}

#[tokio::test]
async fn credential_is_resolved_in_order_pinned_per_thread_and_never_falls_through() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);

    let admin = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('xc-admin', 'xc-admin', 'human', 'xc-admin', 'admin', true) returning id::text",
        &[],
    )
    .await;
    let bot = agent(&pool, "xc-bot", &admin).await;
    let empty = agent(&pool, "xc-empty", &admin).await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('xc-one', 'standard') returning id::text",
        &[],
    )
    .await;
    let ch2 = one(
        &pool,
        "insert into channel(name, kind) values ('xc-two', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'xc', 'xc-op-hash') returning id::text",
        &[&admin],
    )
    .await;
    let op2 = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'xc2', 'xc-op2-hash') returning id::text",
        &[&admin],
    )
    .await;
    let secret = one(
        &pool,
        "insert into secret(name, kind, owner_account_id) values ('xc-key', 'text', $1::uuid) returning id::text",
        &[&admin],
    )
    .await;
    let link = one(
        &pool,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('xc-link', 'https://llm.example.com/v1', $1::uuid, 'xc-key', $2::uuid) returning id::text",
        &[&secret, &admin],
    )
    .await;
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local'",
        &[],
    )
    .await;
    let key = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('xc-key-line', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    let pool_line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('xc-pool-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'main') returning id::text",
        &[&op],
    )
    .await;
    let codex_pool = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('xc-codex-pool', 'pool', array['codex'], $1::uuid, 'codex', 'main') returning id::text",
        &[&op],
    )
    .await;

    let mut n = 0;
    let mut turn = async |agent: &str, operator: &str, channel: &str, root: &str| {
        n += 1;
        let tok = format!("tok-{n}");
        let l = lease(&pool, &tok, agent, operator, &admin, channel, root).await;
        tag(&cc::turn_credential(&st, agent, operator, &l, &tok)
            .await
            .unwrap())
    };

    // ── 1. 한 번도 설정하지 않은 에이전트 — 로컬로 돌고, 그 스레드는 로컬 줄로 고정된다.
    let r1 = message(&pool, &ch, &admin).await;
    assert_eq!(pinned(&pool, &r1, &bot).await, None);
    assert_eq!(turn(&bot, &op, &ch, &r1).await, "local");
    assert_eq!(
        pinned(&pool, &r1, &bot).await,
        Some((Some(local.clone()), "turn".into()))
    );
    // 임대의 채널이 그 스레드 뿌리 글의 채널과 다르면 자격을 보기 전에 막힌다.
    assert_eq!(turn(&bot, &op, &ch2, &r1).await, "combo_thread_mismatch");

    // ── 2. 설정했는데 줄이 없다 — 로컬로 돌지 않고 막힌다(기동 답도 같다). 고정 줄도 생기지 않는다.
    run(
        &pool,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
        &[&empty],
    )
    .await;
    let re = message(&pool, &ch, &admin).await;
    assert_eq!(turn(&empty, &op, &ch, &re).await, "credential_blocked");
    assert!(matches!(
        cc::startup_credential(&st, &empty, &op, Some(&re))
            .await
            .unwrap(),
        Startup::Chosen(Err(Denial::Blocked))
    ));
    assert!(matches!(
        cc::startup_credential(&st, &empty, &op, None)
            .await
            .unwrap(),
        Startup::Chosen(Err(Denial::Blocked))
    ));
    assert_eq!(pinned(&pool, &re, &empty).await, None);
    // 줄은 있는데 기본이 없어도 같다 — 목록의 아무 줄이나 고르지 않는다.
    allow(&pool, &empty, &pool_line, false).await;
    assert_eq!(turn(&empty, &op, &ch, &re).await, "credential_blocked");

    // ── 3. 풀을 기본으로 설정 — 새 스레드는 풀로 돌고 고정된다. 이미 로컬로 고정된 스레드는 풀로 넘어가지 않는다.
    allow(&pool, &bot, &pool_line, true).await;
    allow(&pool, &bot, &key, false).await;
    let r2 = message(&pool, &ch, &admin).await;
    assert_eq!(turn(&bot, &op, &ch, &r2).await, "pool:main");
    assert_eq!(
        pinned(&pool, &r2, &bot).await,
        Some((Some(pool_line.clone()), "turn".into()))
    );
    // r1 은 로컬로 고정됐는데 허용 목록에 로컬이 없다 — 로컬로도, 새 기본(풀)으로도 돌지 않는다.
    assert_eq!(turn(&bot, &op, &ch, &r1).await, "combo_not_allowed");
    allow(&pool, &bot, &local, false).await;
    assert_eq!(turn(&bot, &op, &ch, &r1).await, "local");

    // 풀 줄의 허용 줄은 그 기기 주인이 넣은 것만 센다 — 넣은 사람이 비었거나 남이면 새 스레드에서 풀리지 않는다.
    let stranger = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('xc-stranger', 'xc-stranger', 'human', 'xc-stranger', 'member', false) returning id::text",
        &[],
    )
    .await;
    const ADDED_BY_SQL: &str = "update agent_exec_credential set added_by = nullif($3, '')::uuid \
          where agent_id = $1::uuid and credential_id = $2::uuid";
    for by in ["", stranger.as_str()] {
        run(&pool, ADDED_BY_SQL, &[&bot, &pool_line, by]).await;
        let rb = message(&pool, &ch, &admin).await;
        assert_eq!(
            turn(&bot, &op, &ch, &rb).await,
            "combo_not_allowed",
            "{by:?}"
        );
    }
    run(&pool, ADDED_BY_SQL, &[&bot, &pool_line, &admin]).await;

    // ── 4. 풀 줄은 그 줄의 오퍼레이터만 — 다른 기기의 물음에는 막히고, 고정하지도 않는다.
    let r3 = message(&pool, &ch, &admin).await;
    assert_eq!(turn(&bot, &op2, &ch, &r3).await, "combo_unusable");
    assert_eq!(pinned(&pool, &r3, &bot).await, None);
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op2, Some(&r3))
            .await
            .unwrap(),
        Startup::Chosen(Err(Denial::WrongOperator))
    ));
    // 기동 답의 고정은 뿌리 글이고 그 에이전트가 그 채널 멤버일 때만 — 멤버가 아니면 판정만 하고 적지 않는다.
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&r3)).await.unwrap(),
        Startup::Chosen(Ok(Chosen::Pool { ref name, .. })) if name == "main"
    ));
    assert_eq!(pinned(&pool, &r3, &bot).await, None);
    run(
        &pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&ch, &bot],
    )
    .await;
    // 답글 id 로 물으면(오퍼레이터가 준 아무 글) 판정은 같지만 그 글에도 뿌리 글에도 고정 줄이 생기지 않는다.
    let reply = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', '{}', $3::uuid) returning id::text",
        &[&ch, &admin, &r3],
    )
    .await;
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&reply))
            .await
            .unwrap(),
        Startup::Chosen(Ok(Chosen::Pool { .. }))
    ));
    assert_eq!(pinned(&pool, &reply, &bot).await, None);
    assert_eq!(pinned(&pool, &r3, &bot).await, None);
    // 남의 채널(멤버가 아닌 채널)의 뿌리 글 — 적지 않는다.
    let far = message(&pool, &ch2, &admin).await;
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&far))
            .await
            .unwrap(),
        Startup::Chosen(Ok(Chosen::Pool { .. }))
    ));
    assert_eq!(pinned(&pool, &far, &bot).await, None);
    // 기동 답도 풀을 고정한다(같은 오퍼레이터 · 뿌리 글 · 멤버).
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&r3)).await.unwrap(),
        Startup::Chosen(Ok(Chosen::Pool { ref name, .. })) if name == "main"
    ));
    assert_eq!(
        pinned(&pool, &r3, &bot).await,
        Some((Some(pool_line.clone()), "turn".into()))
    );
    // 고정된 뒤에도 다른 기기의 물음은 막힌다.
    assert_eq!(turn(&bot, &op2, &ch, &r3).await, "combo_unusable");

    // ── 5. 기본을 키로 바꾼다 — 이미 돈 스레드는 풀 그대로, 새 스레드만 키다.
    set_default(&pool, &bot, &key).await;
    assert_eq!(turn(&bot, &op, &ch, &r2).await, "pool:main");
    let r4 = message(&pool, &ch, &admin).await;
    // 기동 답 — 종류만. 주소·비밀 id 는 몸에 없고, 키는 여기서 고정하지 않는다.
    let Startup::Chosen(Ok(k)) = cc::startup_credential(&st, &bot, &op, Some(&r4))
        .await
        .unwrap()
    else {
        panic!("key expected");
    };
    let body = xc::kind_body(&k);
    assert!(body.contains("\"kind\":\"key\""));
    assert!(!body.contains("llm.example.com") && !body.contains(&secret));
    assert_eq!(pinned(&pool, &r4, &bot).await, None);
    // 부여가 없다 — 그 턴은 막힌다. 허용 목록의 다음 줄(풀·로컬)로 넘어가지 않고, 스레드도 묶지 않는다.
    assert_eq!(turn(&bot, &op, &ch, &r4).await, "secret:not_granted");
    run(
        &pool,
        "insert into secret_grant(secret_id, agent_id, channel_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)",
        &[&secret, &bot, &ch2, &admin],
    )
    .await;
    assert_eq!(turn(&bot, &op, &ch, &r4).await, "secret:wrong_channel");
    run(
        &pool,
        "update secret_grant set channel_id = $2::uuid where secret_id = $1::uuid",
        &[&secret, &ch],
    )
    .await;
    // 사슬을 다 지났다 — 시험 DB 에는 값 판이 없어 여기서 멎는다. 값이 안 나갔으니 고정도 없다.
    assert_eq!(turn(&bot, &op, &ch, &r4).await, "secret:no_value");
    assert_eq!(pinned(&pool, &r4, &bot).await, None);
    // 막힌 세 번이 전부 비밀 접근 기록에 남는다 — 조합 길과 같은 값 사슬·같은 기록이다.
    let reasons: Vec<Option<String>> = sqlx::query_scalar(
        "select reason from secret_access_log where secret_id = $1::uuid and agent_id = $2::uuid order by id",
    )
    .bind(&secret)
    .bind(&bot)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        reasons,
        ["not_granted", "wrong_channel", "no_value"].map(|s| Some(s.to_owned()))
    );

    // ── 6. 값 사슬 뒤의 고정 — 먼저 적힌 줄이 이긴다. 그 사이 다른 자격으로 고정됐으면 값을 내주지 않는다.
    assert!(
        xc::pin_after_reveal(&pool, &bot, &op, &r4, &ch, &key)
            .await
            .unwrap()
    );
    assert_eq!(
        pinned(&pool, &r4, &bot).await,
        Some((Some(key.clone()), "turn".into()))
    );
    // 같은 줄로 다시 — 그대로 참.
    assert!(
        xc::pin_after_reveal(&pool, &bot, &op, &r4, &ch, &key)
            .await
            .unwrap()
    );
    // 풀로 고정된 스레드에 키로 고정하려 든다 — 거짓(값을 내주지 않는다), 고정 줄은 그대로.
    assert!(
        !xc::pin_after_reveal(&pool, &bot, &op, &r2, &ch, &key)
            .await
            .unwrap()
    );
    assert_eq!(
        pinned(&pool, &r2, &bot).await,
        Some((Some(pool_line.clone()), "turn".into()))
    );
    // 없는 스레드에는 고정하지 못한다.
    assert!(
        !xc::pin(
            &pool,
            xc::PinWhen::Lease,
            "00000000-0000-4000-8000-000000000000",
            &bot,
            &key
        )
        .await
        .unwrap()
    );

    // ── 6b. 에이전트의 첫 지정(`agent.call` 의 credentialId) — 고정 줄이 없는 뿌리 글에만 들어간다.
    let caller = agent(&pool, "xc-caller", &admin).await;
    let pick = async |root: &str, target: &str, credential: &str| {
        let mut tx = pool.begin().await.unwrap();
        let r = xc::agent_pick(&mut tx, &ch, root, &caller, target, credential)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        r
    };
    let rp = message(&pool, &ch, &admin).await;
    // 새 해석이 꺼져 있으면 고르지 못한다.
    assert_eq!(pick(&rp, &bot, &local).await, Err(xc::PickDenial::Off));
    xc::enable(pool.clone());
    // 허용 목록에 없는 줄(다른 하네스의 풀) · 없는 줄.
    assert_eq!(
        pick(&rp, &bot, &codex_pool).await,
        Err(xc::PickDenial::NotAllowed)
    );
    assert_eq!(
        pick(&rp, &bot, "00000000-0000-4000-8000-000000000000").await,
        Err(xc::PickDenial::NotAllowed)
    );
    // 답글·다른 채널의 글에는 정하지 못한다.
    assert_eq!(
        pick(&reply, &bot, &local).await,
        Err(xc::PickDenial::NotARoot)
    );
    assert_eq!(
        pick(&far, &bot, &local).await,
        Err(xc::PickDenial::NotARoot)
    );
    // 처음 고른다 — 고정되고 누가 골랐는지 남는다. 기본(키)이 아니라 고른 줄(로컬)로 돈다.
    assert_eq!(pick(&rp, &bot, &local).await, Ok(true));
    assert_eq!(
        pinned(&pool, &rp, &bot).await,
        Some((Some(local.clone()), "agent".into()))
    );
    assert_eq!(turn(&bot, &op, &ch, &rp).await, "local");
    // 같은 줄로 다시 부르면 지나고(바뀐 것 없음), 다른 줄로는 막힌다 — 턴이 이미 고정한 스레드도 같다.
    assert_eq!(pick(&rp, &bot, &local).await, Ok(false));
    assert_eq!(
        pick(&rp, &bot, &pool_line).await,
        Err(xc::PickDenial::Pinned)
    );
    assert_eq!(pick(&r2, &bot, &local).await, Err(xc::PickDenial::Pinned));
    // X3d(security C6) — 로컬만 1단계(tier 1)로 올리면 풀·키(100)는 1단계 밖이다. 에이전트는 그 줄을 고정하지 못하고
    // 고정 줄도 안 생긴다.
    let rt = message(&pool, &ch, &admin).await;
    run(
        &pool,
        "update agent_exec_credential set tier = 1 where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &local],
    )
    .await;
    assert_eq!(
        pick(&rt, &bot, &pool_line).await,
        Err(xc::PickDenial::OutsideFirstTier)
    );
    assert_eq!(pinned(&pool, &rt, &bot).await, None);
    // 1단계 안 줄은 그대로 고른다.
    assert_eq!(pick(&rt, &bot, &local).await, Ok(true));
    run(
        &pool,
        "update agent_exec_credential set tier = 100 where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &local],
    )
    .await;
    assert_eq!(
        pinned(&pool, &r2, &bot).await,
        Some((Some(pool_line.clone()), "turn".into()))
    );

    // ── 6c. 사람의 바꿈 — 고정 줄을 고치는 것은 이 길뿐이다. 다음 턴부터 새 줄로 돈다.
    use harkroom_server::core::thread_credential as tc;
    assert_eq!(
        tc::write(&pool, &rp, &bot, &pool_line, &admin)
            .await
            .unwrap(),
        Some(Some(local.clone()))
    );
    assert_eq!(
        pinned(&pool, &rp, &bot).await,
        Some((Some(pool_line.clone()), "human".into()))
    );
    assert_eq!(turn(&bot, &op, &ch, &rp).await, "pool:main");
    // 고정 줄이 없던 스레드에 사람이 먼저 정한다 — 앞 지정 없음.
    let rh = message(&pool, &ch, &admin).await;
    assert_eq!(
        tc::write(&pool, &rh, &bot, &local, &admin).await.unwrap(),
        None
    );
    assert_eq!(turn(&bot, &op, &ch, &rh).await, "local");
    // 사람이 정한 줄도 에이전트는 덮지 못한다.
    assert_eq!(
        pick(&rh, &bot, &pool_line).await,
        Err(xc::PickDenial::Pinned)
    );
    // 고를 수 있는 목록 — 허용했고 지금 하네스로 쓸 수 있는 줄만, 기본이 맨 앞.
    let opts = tc::options(&pool, &bot).await.unwrap();
    assert_eq!(
        opts.iter().map(|o| (o.0.as_str(), o.3)).collect::<Vec<_>>(),
        [
            (key.as_str(), true),
            (local.as_str(), false),
            (pool_line.as_str(), false)
        ]
    );
    assert!(tc::options(&pool, &caller).await.unwrap().is_empty());

    // ── 6d. 사람의 바꿈과 시스템 줄은 한 트랜잭션이다 — 함께 서거나 함께 없다.
    let post_st = harkroom_server::core::msg_post::PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    const LINES: &str = "select count(*)::text from message \
         where thread_root_id = $1::uuid and meta ? 'threadAgentCredential'";
    let rl = message(&pool, &ch, &admin).await;
    assert_eq!(
        tc::write_with_line(&post_st, &ch, &rl, &admin, &bot, &local, false)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        pinned(&pool, &rl, &bot).await,
        Some((Some(local.clone()), "human".into()))
    );
    assert_eq!(one(&pool, LINES, &[&rl]).await, "1");
    // 다른 줄로 — 앞 지정을 돌려주고 줄이 하나 더 선다.
    assert_eq!(
        tc::write_with_line(&post_st, &ch, &rl, &admin, &bot, &pool_line, true)
            .await
            .unwrap(),
        Some(Some(local.clone()))
    );
    assert_eq!(one(&pool, LINES, &[&rl]).await, "2");
    // 그 사이 같은 줄이 돼 있으면 줄을 남기지 않는다(바뀐 것이 없다).
    assert_eq!(
        tc::write_with_line(&post_st, &ch, &rl, &admin, &bot, &pool_line, true)
            .await
            .unwrap(),
        Some(Some(pool_line.clone()))
    );
    assert_eq!(one(&pool, LINES, &[&rl]).await, "2");
    // 쓰기가 실패하면(없는 자격 줄) 줄도 남지 않고 지정도 그대로다.
    let rf = message(&pool, &ch, &admin).await;
    let gone = one(&pool, "select gen_random_uuid()::text", &[]).await;
    assert!(
        tc::write_with_line(&post_st, &ch, &rf, &admin, &bot, &gone, false)
            .await
            .is_err()
    );
    assert_eq!(pinned(&pool, &rf, &bot).await, None);
    assert_eq!(one(&pool, LINES, &[&rf]).await, "0");
    assert_eq!(
        one(
            &pool,
            "select count(*)::text from message where thread_root_id = $1::uuid",
            &[&rf]
        )
        .await,
        "0"
    );

    // ── 7. 옛 조합 자리(185·203)는 지워졌다(226) — 표 둘과 칸 하나가 없고, 키 연결 표는 남는다.
    assert_eq!(
        one(
            &pool,
            "select count(*)::text from information_schema.tables \
             where table_schema = current_schema() and table_name in ('exec_combo', 'agent_exec_combo')",
            &[]
        )
        .await,
        "0"
    );
    assert_eq!(
        one(
            &pool,
            "select count(*)::text from information_schema.columns \
             where table_schema = current_schema() and table_name = 'thread_agent_model' and column_name = 'combo_id'",
            &[]
        )
        .await,
        "0"
    );
    assert_eq!(
        one(
            &pool,
            "select count(*)::text from information_schema.tables \
             where table_schema = current_schema() and table_name = 'exec_key_link'",
            &[]
        )
        .await,
        "1"
    );

    // ── 8. codex 풀(C2) — 오퍼레이터가 풀 답을 읽고 러너가 codex 풀 계정으로 돈다. 로컬로 낮추지 않고 그 풀 이름이 나간다.
    run(
        &pool,
        "update agent_config set harness = 'codex' where account_id = $1::uuid",
        &[&bot],
    )
    .await;
    allow(&pool, &bot, &codex_pool, false).await;
    set_default(&pool, &bot, &codex_pool).await;
    let r6 = message(&pool, &ch, &admin).await;
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&r6))
            .await
            .unwrap(),
        Startup::Chosen(Ok(Chosen::Pool { ref name, .. })) if name == "main"
    ));
    assert_eq!(turn(&bot, &op, &ch, &r6).await, "pool:main");
    // 하네스가 바뀌면 옛 하네스의 줄로 고정된 스레드도 막힌다(다른 줄로 넘어가지 않는다).
    assert_eq!(turn(&bot, &op, &ch, &r2).await, "combo_unusable");
    run(
        &pool,
        "update agent_config set harness = 'claude-code' where account_id = $1::uuid",
        &[&bot],
    )
    .await;
    assert_eq!(turn(&bot, &op, &ch, &r2).await, "pool:main");

    // ── 9. 폐기된 오퍼레이터의 풀 — 막힌다.
    run(
        &pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&op],
    )
    .await;
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&r2))
            .await
            .unwrap(),
        Startup::Chosen(Err(Denial::WrongOperator))
    ));
    run(
        &pool,
        "update operator set revoked_at = null where id = $1::uuid",
        &[&op],
    )
    .await;

    // ── 10. 자격 줄이 지워진다 — 고정 줄은 남고 비어, 그 스레드는 막힌다(지금 기본값으로 다시 풀리지 않는다).
    set_default(&pool, &bot, &local).await;
    run(
        &pool,
        "delete from exec_credential where id = $1::uuid",
        &[&pool_line],
    )
    .await;
    assert_eq!(pinned(&pool, &r2, &bot).await, Some((None, "turn".into())));
    assert_eq!(turn(&bot, &op, &ch, &r2).await, "credential_blocked");
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, Some(&r2))
            .await
            .unwrap(),
        Startup::Chosen(Err(Denial::Gone))
    ));
    // 고정이 없는 새 스레드는 지금 기본(명시로 넣은 로컬)으로 돈다.
    let r7 = message(&pool, &ch, &admin).await;
    assert_eq!(turn(&bot, &op, &ch, &r7).await, "local");
    // 스레드가 없는 기동 물음 — 고정 없이 지금 기본으로 답한다.
    assert!(matches!(
        cc::startup_credential(&st, &bot, &op, None).await.unwrap(),
        Startup::Chosen(Ok(Chosen::Local { .. }))
    ));

    // ── 11. 스레드(뿌리 글)·에이전트가 지워지면 고정 줄도 같이 지워진다.
    run(&pool, "delete from message where id = $1::uuid", &[&r7]).await;
    assert_eq!(pinned(&pool, &r7, &bot).await, None);
}

/// s307 ③ — `message.fail` 이 자격 계열 실패에 싣는 「고칠 자격 id」는 그 (스레드, 에이전트)의 고정 줄이다.
/// 다른 에이전트·다른 스레드의 고정은 읽지 않고, 줄이 지워져 비었으면(set null) 싣지 않는다.
#[tokio::test]
async fn failure_credential_id_is_the_thread_pin_of_that_agent() {
    use harkroom_server::core::mcp::msg_post::pinned_credential;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('fc-owner', 'fc-owner', 'human', 'fc-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = agent(&pool, "fc-bot", &owner).await;
    let other = agent(&pool, "fc-other", &owner).await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('fc-one', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = message(&pool, &ch, &owner).await;
    let root2 = message(&pool, &ch, &owner).await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'fc', 'fc-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let line = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('fc-pool-line', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'main') returning id::text",
        &[&op],
    )
    .await;

    // 고정이 없으면 없다.
    assert_eq!(pinned_credential(&pool, &root, &bot).await, None);
    run(
        &pool,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'turn')",
        &[&root, &bot, &line],
    )
    .await;
    assert_eq!(
        pinned_credential(&pool, &root, &bot).await,
        Some(line.clone())
    );
    // 같은 스레드의 다른 에이전트·같은 에이전트의 다른 스레드는 그 고정을 읽지 않는다.
    assert_eq!(pinned_credential(&pool, &root, &other).await, None);
    assert_eq!(pinned_credential(&pool, &root2, &bot).await, None);
    // 줄이 지워지면 고정 줄은 남고(set null) 고칠 id 는 없다.
    run(
        &pool,
        "delete from exec_credential where id = $1::uuid",
        &[&line],
    )
    .await;
    assert_eq!(pinned(&pool, &root, &bot).await.map(|p| p.0), Some(None));
    assert_eq!(pinned_credential(&pool, &root, &bot).await, None);
}

/// C3 — 자격 계열 실패의 「고칠 자격 id」는 그 턴의 임대가 **실제로 고른** 줄이 먼저다. 스레드에 옛 고정(local 등)이 남아
/// 있어도 임대 값을 싣고, 원인 글이 있으면 그 임대를, 임대 값이 없을 때만 고정 줄로 물러선다.
#[tokio::test]
async fn failure_credential_prefers_the_turn_lease_pick_over_the_thread_pin() {
    use harkroom_server::core::mcp::msg_post::failure_credential;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('fl-owner', 'fl-owner', 'human', 'fl-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = agent(&pool, "fl-bot", &owner).await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('fl-one', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = message(&pool, &ch, &owner).await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'fl', 'fl-op-hash') returning id::text",
        &[&owner],
    )
    .await;
    let local = one(
        &pool,
        "select id::text from exec_credential where kind = 'local'",
        &[],
    )
    .await;
    let codex_pool = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('fl-codex', 'pool', array['codex'], $1::uuid, 'codex', 'default') returning id::text",
        &[&op],
    )
    .await;
    let other_pool = one(
        &pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('fl-work', 'pool', array['codex'], $1::uuid, 'codex', 'work') returning id::text",
        &[&op],
    )
    .await;
    // 옛 고정은 local 이다(이번 사고와 같은 꼴).
    run(
        &pool,
        "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by_kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'turn')",
        &[&root, &bot, &local],
    )
    .await;
    // 임대 값이 없으면 고정으로 물러선다(지금까지와 같다).
    assert_eq!(
        failure_credential(&pool, &root, &bot, None).await,
        Some(local.clone())
    );
    // 기동 답이 codex 풀을 골랐다 → 그 줄을 싣는다.
    let l1 = lease(&pool, "fl-tok-1", &bot, &op, &owner, &ch, &root).await;
    run(
        &pool,
        "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
        &[&l1, &codex_pool],
    )
    .await;
    assert_eq!(
        failure_credential(&pool, &root, &bot, None).await,
        Some(codex_pool.clone())
    );
    // 뒤에 다른 턴이 다른 줄을 골랐어도, 원인 글을 주면 그 턴의 임대를 고른다.
    let l2 = lease(&pool, "fl-tok-2", &bot, &op, &owner, &ch, &root).await;
    run(
        &pool,
        "update secret_turn_lease set credential_id = $2::uuid, created_at = now() + interval '1 second' where id = $1::uuid",
        &[&l2, &other_pool],
    )
    .await;
    assert_eq!(
        failure_credential(&pool, &root, &bot, None).await,
        Some(other_pool.clone())
    );
    let cause1 = one(
        &pool,
        "select cause_message_id::text from secret_turn_lease where id = $1::uuid",
        &[&l1],
    )
    .await;
    assert_eq!(
        failure_credential(&pool, &root, &bot, Some(&cause1)).await,
        Some(codex_pool.clone())
    );
    // 오래된 임대(15분 넘음)는 그 실패와 상관없다 → 고정으로 물러선다.
    run(
        &pool,
        "update secret_turn_lease set created_at = now() - interval '1 hour' where id = any(array[$1::uuid, $2::uuid])",
        &[&l1, &l2],
    )
    .await;
    assert_eq!(
        failure_credential(&pool, &root, &bot, None).await,
        Some(local.clone())
    );
}
