//! 키 하루 토큰 상한은 없다(소유자 결정 2026-12-29) — 옛 설정(env·DB 칸)과 옛 서버가 적은 `key_cap` 표지가 남아 있어도 키를 내준다.
//! 스위치는 프로세스 전역이라 파일을 나눈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::agent_combo_credential::{self as cc, Answer};
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::relay_others::Asker;
use harkroom_server::core::{cred_limit as cl, cred_tier as ct, lease_pick as lp};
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

/// 그 키로 오늘 옛 상한을 넘게 썼다.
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
        Answer::KeyOwnerOnly => "key_owner_only".into(),
        Answer::Secret(d) => format!("secret:{}", d.code()),
        Answer::Refused(d) => d.code().into(),
        Answer::CredentialKey { credential_id, .. } => format!("key:{credential_id}"),
        _ => "other".into(),
    }
}

#[tokio::test]
async fn a_key_is_given_no_matter_how_much_it_was_used_today() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // SAFETY: 이 파일의 시험은 하나뿐이고, 다른 스레드가 env 를 읽기 전(첫 줄)이다.
    unsafe {
        std::env::set_var("HARKROOM_KEY_DAILY_TOKEN_CAP", "1000");
        std::env::set_var("HARKROOM_KEY_BUDGET", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
    sqlx::query(
        "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
    )
    .execute(&pool)
    .await
    .unwrap();
    let p = &pool;
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    cl::enable_marks();
    run(
        p,
        "update workspace_profile set key_daily_token_cap = 1000 where id",
        &[],
    )
    .await;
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
    let (a, secret_a) = key_line(p, "ck-alpha", &owner, &bot).await;
    let (b, _) = key_line(p, "ck-beta", &owner, &bot).await;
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
    allow(p, &bot, &b, "1", "2", &owner).await;
    allow(p, &bot, &local, "2", "3", &owner).await;

    spend(p, &a).await;
    // 옛 서버가 상한에 닿았다고 적어 둔 표지.
    run(
        p,
        "insert into exec_credential_limit(credential_id, reason, until, noted_at) \
         values ($1::uuid, 'key_cap', now() + interval '10 hours', now())",
        &[&a],
    )
    .await;

    // 임대에 적힌 줄이든 여기서 고르는 줄이든, 누가 시켰든 alpha 의 값 사슬로 간다(beta·로컬로 새지 않는다).
    let called = async |tok: &str, author: &str, leased: &str, asker: Asker| {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&ch, author],
        )
        .await;
        let lease = one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, credential_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, nullif($6, '')::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[tok, &bot, &op, &root, &ch, leased],
        )
        .await;
        tag(&cc::turn_credential_for(&st, &bot, &op, &lease, tok, asker)
            .await
            .unwrap())
    };
    let opened = async || {
        one(
            p,
            "select count(*)::text from secret_access_log where secret_id = $1::uuid",
            &[&secret_a],
        )
        .await
    };
    for (n, (author, leased, asker)) in [
        (&bot, a.as_str(), Asker::Owner),
        (&bot, "", Asker::Owner),
        (&owner, a.as_str(), Asker::Relayed),
        (&owner, "", Asker::Relayed),
    ]
    .into_iter()
    .enumerate()
    {
        let got = called(&format!("ck-{n}"), author, leased, asker).await;
        assert_eq!(got, "secret:no_value", "{n}");
        assert_eq!(opened().await, (n + 1).to_string(), "{n}: alpha 의 값 사슬");
    }
    // 키를 내주지 않기로 한 턴은 그대로 막힌다.
    let got = called("ck-no", &owner, &a, Asker::OthersNoKey).await;
    assert_eq!(got, "key_owner_only");
    assert_eq!(opened().await, "4");
}
