//! 키가 하루 상한에 닿은 턴 답 — 표지를 적고 **같은 물음에서** 단계 고르기로 다음 키 줄을 고른다. 다음 줄이 키가 아니면 상한 답이다.
//! 상한(env)·스위치는 프로세스 전역이라 파일을 나눈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer};
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::relay_others::Asker;
use harkroom_server::core::{cred_limit as cl, cred_tier as ct, key_budget, lease_pick as lp};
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

/// 부여가 있는 키 줄 하나(값 판은 없다 — 값 사슬까지 가면 `no_value` 로 멎는다). (자격 줄, 비밀) id.
async fn key_line(pool: &PgPool, name: &str, owner: &str, bot: &str) -> (String, String) {
    let secret = one(
        pool,
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
        &[name, owner],
    )
    .await;
    let link = one(
        pool,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ($1, 'https://llm.example.com/v1', $2::uuid, $1, $3::uuid) returning id::text",
        &[name, &secret, owner],
    )
    .await;
    let line = one(
        pool,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ($1, 'key', array['claude-code'], $2::uuid) returning id::text",
        &[name, &link],
    )
    .await;
    run(
        pool,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&secret, bot, owner],
    )
    .await;
    (line, secret)
}

async fn allow(pool: &PgPool, bot: &str, line: &str, position: &str, tier: &str, by: &str) {
    run(
        pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by, devices_open) \
         values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $4::smallint, $5::uuid, true)",
        &[bot, line, position, tier, by],
    )
    .await;
}

/// 그 키로 오늘 상한을 넘게 썼다.
async fn spend(pool: &PgPool, line: &str) {
    run(
        pool,
        "insert into measure_event(kind, detail) \
         values ('turn.tokens', jsonb_build_object('credentialId', $1, 'turnLeaseId', gen_random_uuid()::text, 'input', 5000))",
        &[line],
    )
    .await;
}

fn tag(a: &Answer) -> String {
    match a {
        Answer::KeyCap => "key_cap".into(),
        Answer::KeyOwnerOnly => "key_owner_only".into(),
        Answer::Secret(d) => format!("secret:{}", d.code()),
        Answer::Refused(d) => d.code().into(),
        Answer::CredentialKey { credential_id, .. } => format!("key:{credential_id}"),
        _ => "other".into(),
    }
}

#[tokio::test]
async fn a_capped_key_moves_to_the_next_key_in_the_same_turn() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 이 파일의 시험은 하나뿐이고, 다른 스레드가 env 를 읽기 전(첫 줄)이다.
    unsafe { std::env::set_var(key_budget::CAP_ENV, "1000") };
    let pool = PgPool::connect(&url).await.unwrap();
    let p = &pool;
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    key_budget::enable(pool.clone(), key_budget::Mode::On);
    assert_eq!(key_budget::cap_from_env(), Some(1000));
    let st = reveal::load_state(pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let owner = one(
        p,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('ck-owner', 'ck-owner', 'human', 'ck-owner', 'member', false) returning id::text",
        &[],
    )
    .await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('ck-bot', 'ck-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('ck', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'ck', 'ck-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let (a, _) = key_line(p, "ck-alpha", &owner, &bot).await;
    let (b, secret_b) = key_line(p, "ck-beta", &owner, &bot).await;
    let local = one(
        p,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    run(
        p,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[&bot],
    )
    .await;
    allow(p, &bot, &a, "0", "1", &owner).await;
    allow(p, &bot, &b, "1", "1", &owner).await;
    allow(p, &bot, &local, "2", "2", &owner).await;

    // 에이전트가 부른 턴의 임대(사람이 직접 부른 턴은 상한이 막지 않는다). 발급이 첫 키 줄 alpha 를 적어 뒀다.
    let turn = async |tok: &str, leased: &str| {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&ch, &bot],
        )
        .await;
        let lease = one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, credential_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, $6::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[tok, &bot, &op, &root, &ch, leased],
        )
        .await;
        tag(&cc::turn_credential_as_owner(&st, &bot, &op, &lease, tok)
            .await
            .unwrap())
    };
    let capped = async |line: &str| {
        one(
            p,
            "select count(*)::text from exec_credential_limit \
              where credential_id = $1::uuid and reason = 'key_cap' and until > now()",
            &[line],
        )
        .await
    };
    let opened_b = async || {
        one(
            p,
            "select count(*)::text from secret_access_log where secret_id = $1::uuid",
            &[&secret_b],
        )
        .await
    };

    // ── 1. alpha 가 상한이면 표지를 적고 같은 물음에서 beta 의 값 사슬로 간다.
    spend(p, &a).await;
    assert_eq!(turn("ck-1", &a).await, "secret:no_value");
    assert_eq!(opened_b().await, "1", "beta 의 값 사슬을 지났다");
    assert_eq!(
        (capped(&a).await, capped(&b).await),
        ("1".into(), "0".into())
    );

    // ── 2. beta 도 상한이면 남은 줄은 로컬(키가 아님)이다 — 이 물음은 상한 답이고, 값 사슬에 들어가지 않는다.
    spend(p, &b).await;
    assert_eq!(turn("ck-2", &b).await, "key_cap");
    assert_eq!(opened_b().await, "1");
    assert_eq!(capped(&b).await, "1");

    // ── 3. 남은 줄이 아예 없어도 상한 답이다(기본 줄로 돌아와 되풀이하지 않는다).
    run(
        p,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &local],
    )
    .await;
    assert_eq!(turn("ck-3", &a).await, "key_cap");

    // ── 4. 키가 하나뿐이고 상한에 닿아 표지까지 섰을 때, 사람이 직접 부른 턴 — 소유자가 시킨 것이면 그 키로 가고, 아니면 상한 답이다.
    run(
        p,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &b],
    )
    .await;
    let called = async |tok: &str, leased: Option<&str>, asker: Asker| {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&ch, &owner],
        )
        .await;
        let lease = one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, credential_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, nullif($6, '')::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[tok, &bot, &op, &root, &ch, leased.unwrap_or("")],
        )
        .await;
        tag(&cc::turn_credential_for(&st, &bot, &op, &lease, tok, asker)
            .await
            .unwrap())
    };
    run(p, "delete from exec_credential_limit", &[]).await;
    assert_eq!(called("ck-4", Some(&a), Asker::Others).await, "key_cap");
    assert_eq!(capped(&a).await, "1", "거절한 턴이 표지를 남겼다");
    // 표지가 선 뒤에도 — 발급이 그 줄을 적어 뒀든, 비워 둬서 여기서 고르든.
    assert_eq!(
        called("ck-5", Some(&a), Asker::Owner).await,
        "secret:no_value"
    );
    assert_eq!(called("ck-6", None, Asker::Owner).await, "secret:no_value");
    assert_eq!(called("ck-7", None, Asker::Others).await, "key_cap");

    // ── 5. 키 줄을 내주지 않는 턴 — 상한에 닿은 키에서도 다음 키로 가지 않고, 표지·값 사슬 기록을 남기지 않는다.
    allow(p, &bot, &b, "1", "1", &owner).await;
    run(p, "delete from exec_credential_limit", &[]).await;
    let opened = async || one(p, "select count(*)::text from secret_access_log", &[]).await;
    let before = opened().await;
    for (tok, leased) in [
        ("ck-8", Some(a.as_str())),
        ("ck-9", Some(b.as_str())),
        ("ck-10", None),
    ] {
        assert_eq!(
            called(tok, leased, Asker::OthersNoKey).await,
            "key_owner_only",
            "{tok}"
        );
    }
    assert_eq!(opened().await, before);
    assert_eq!(
        (capped(&a).await, capped(&b).await),
        ("0".into(), "0".into())
    );
}
