//! 중계로만 보낼 임대를 가르는 읽기(`core::relay_others`) — 임대에 적힌 시킨 사람과 지금 소유자로. DB 가 없으면 건너뛴다.
//! 그 임대가 고른 줄이 로컬일 때의 거절은 HTTP 로 본다.
mod common;

use axum::http::Method;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::relay_others::{Gate, Mode, gate};
use harkroom_server::core::{agent_secret_reveal, secret_writes, switches};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &str, args: &[Option<&str>]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn the_lease_says_whose_work_it_is() {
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
    let p = &pool;
    let human = async |h: &str| {
        one(
            p,
            "insert into account(handle, display_name, kind, login_id, role, is_admin) \
             values ($1, $1, 'human', $1, 'member', false) returning id::text",
            &[Some(h)],
        )
        .await
    };
    let owner = human("ro-owner").await;
    let other = human("ro-other").await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ('ro-bot', 'ro-bot', 'agent', 'member', false) returning id::text",
        &[],
    )
    .await;
    one(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[Some(&bot), Some(&owner)],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('ro', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'ro', 'ro-hash', now()) returning id::text",
        &[Some(&owner)],
    )
    .await;
    let lease = async |who: Option<&str>| {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[Some(&ch), Some(&owner)],
        )
        .await;
        one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, principal_account_id, expires_at) \
             values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, $5::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[Some(&bot), Some(&op), Some(&root), Some(&ch), who],
        )
        .await
    };
    let (mine, theirs, unknown) = (
        lease(Some(&owner)).await,
        lease(Some(&other)).await,
        lease(None).await,
    );
    let ready = json!({"relayReady": true});
    let ask =
        async |l: &str, b: &serde_json::Value| gate(p, Mode::Relay, &bot, &op, l, b).await.unwrap();
    assert_eq!(ask(&mine, &ready).await, Gate::Plain);
    assert_eq!(ask(&mine, &json!({})).await, Gate::Plain);
    assert_eq!(ask(&theirs, &ready).await, Gate::Ask(Some(other.clone())));
    assert_eq!(ask(&unknown, &ready).await, Gate::Ask(None));
    for l in [&theirs, &unknown] {
        for b in [
            json!({}),
            json!({"relayReady": "true"}),
            json!({"relayReady": 1}),
        ] {
            assert_eq!(ask(l, &b).await, Gate::Refuse, "{b}");
        }
    }
    for b in [&ready, &json!({})] {
        let no_key = async |l: &str| gate(p, Mode::Refuse, &bot, &op, l, b).await.unwrap();
        assert_eq!(no_key(&mine).await, Gate::Plain);
        assert_eq!(no_key(&theirs).await, Gate::NoKey);
        assert_eq!(no_key(&unknown).await, Gate::NoKey);
    }
    // `all` 은 소유자가 시킨 턴도 중계로만 보낸다. 그 밖은 `on` 과 같다.
    let all =
        async |l: &str, b: &serde_json::Value| gate(p, Mode::All, &bot, &op, l, b).await.unwrap();
    assert_eq!(all(&mine, &ready).await, Gate::AskOwner(owner.clone()));
    assert_eq!(all(&mine, &json!({})).await, Gate::Refuse);
    for l in [&theirs, &unknown] {
        for b in [&ready, &json!({})] {
            assert_eq!(all(l, b).await, ask(l, b).await);
        }
    }
    // 다른 에이전트·오퍼레이터의 임대는 여기서 가르지 않는다(뒤에서 lease_invalid).
    assert_eq!(
        gate(p, Mode::Relay, &other, &op, &theirs, &ready)
            .await
            .unwrap(),
        Gate::Plain
    );
}

/// 로컬 줄은 소유자가 시킨 턴에만 답한다 — 남의 턴·모르는 턴은 거절이다. 풀 줄의 답과 스위치가 꺼진 서버는 그대로다.
#[tokio::test]
async fn a_local_line_answers_only_the_owners_turn() {
    const TOKEN: &str = "hkop_relay-others";
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let dir = std::env::temp_dir().join(format!("relay-others-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    let pool = PgPool::connect(&url).await.unwrap();
    // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
    sqlx::query(
        "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
    )
    .execute(&pool)
    .await
    .unwrap();
    let p = &pool;
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let owner = one(p, HUMAN, &[Some("rl-owner")]).await;
    let other = one(p, HUMAN, &[Some("rl-other")]).await;
    let bot = one(
        p,
        "insert into account(handle, display_name, kind) values ('rl-bot', 'rl-bot', 'agent') returning id::text",
        &[],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'rl', $2, now()) returning id::text",
        &[Some(&owner), Some(&hash_token(TOKEN))],
    )
    .await;
    one(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[Some(&bot), Some(&owner)],
    )
    .await;
    one(
        p,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning agent_id::text",
        &[Some(&bot), Some(&op), Some(&owner)],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('rl', 'standard') returning id::text",
        &[],
    )
    .await;
    // 봉인 키를 등록한다 — 키가 없는 서버는 이 길을 409 로 닫는다.
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    secret_writes::load_state(pool.clone(), pool.clone(), trust)
        .await
        .unwrap();
    let server = async |credential: bool| {
        let app = agent_secret_reveal::routes(
            agent_secret_reveal::load_state(pool.clone())
                .await
                .unwrap()
                .with_credential(credential),
            AuthPools {
                read: pool.clone(),
                write: Some(pool.clone()),
            },
            Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        format!("http://{}", common::serve(app.router).await)
    };
    let base = server(true).await;
    // 자격 고르기가 꺼진 서버.
    let bare = server(false).await;

    // 새 스레드의 임대로 묻는다. `line` 은 임대에 미리 적힌 자격 줄이다.
    let ask_at = async |base: &str,
                        tok: &str,
                        who: Option<&str>,
                        line: Option<&str>|
           -> (u16, Value) {
        let root = one(
            p,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[Some(&ch), Some(&owner)],
        )
        .await;
        let lease = one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, principal_account_id, credential_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, $6::uuid, $7::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[Some(tok), Some(&bot), Some(&op), Some(&root), Some(&ch), who, line],
        )
        .await;
        let bearer = format!("Bearer {TOKEN}");
        let (s, _, b) = common::send(
            base,
            Method::POST,
            "/agent/exec-combo/credential",
            &[
                ("authorization", &bearer),
                ("x-harkroom-agent", &bot),
                ("content-type", "application/json"),
            ],
            &json!({"leaseId": lease, "token": tok, "relayReady": true}).to_string(),
        )
        .await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    };
    let ask = async |tok: &str, who: Option<&str>| ask_at(&base, tok, who, None).await;

    // 스위치가 꺼져 있으면 누가 시켰든 지금까지의 답이다.
    let (s, b) = ask("off", Some(&other)).await;
    assert_eq!((s, &b["kind"]), (200, &json!("none")), "{b}");
    assert_eq!(ask_at(&bare, "off-bare", Some(&other), None).await.0, 404);

    one(
        p,
        "insert into switch_value (key, scope, value) values ('HARKROOM_RELAY_OTHERS', 'all', 'on') returning key",
        &[],
    )
    .await;
    switches::reload(p).await.unwrap();
    let (s, b) = ask("mine", Some(&owner)).await;
    assert_eq!((s, &b["kind"]), (200, &json!("none")), "{b}");
    assert!(b.get("relay").is_none(), "{b}");
    for (tok, who) in [("theirs", Some(other.as_str())), ("unknown", None)] {
        let (s, b) = ask(tok, who).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (403, &json!("device_key_owner_only")),
            "{b}"
        );
        assert!(b.get("kind").is_none(), "{b}");
    }

    // 풀 줄이면 누가 시켰든 답이 나간다.
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('rl-pool', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'main') returning id::text",
        &[Some(&op)],
    )
    .await;
    one(
        p,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict (agent_id) do update set agent_id = excluded.agent_id returning agent_id::text",
        &[Some(&bot)],
    )
    .await;
    one(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by, devices_open) \
         values ($1::uuid, $2::uuid, true, 0, 1, $3::uuid, true) returning agent_id::text",
        &[Some(&bot), Some(&line), Some(&owner)],
    )
    .await;
    for (tok, who) in [
        ("pool-mine", Some(owner.as_str())),
        ("pool-theirs", Some(other.as_str())),
        ("pool-unknown", None),
    ] {
        let (s, b) = ask(tok, who).await;
        assert_eq!((s, &b["kind"]), (200, &json!("pool")), "{b}");
        assert_eq!(b["accountPool"], "main");
    }

    // 자격 고르기가 꺼진 서버: 소유자 턴만 「길 없음」이고 그 밖은 오류다.
    let (s, _) = ask_at(&bare, "bare-mine", Some(&owner), None).await;
    assert_eq!(s, 404);
    for (tok, who) in [
        ("bare-theirs", Some(other.as_str())),
        ("bare-unknown", None),
    ] {
        let (s, b) = ask_at(&bare, tok, who, None).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (503, &json!("relay_unavailable")),
            "{b}"
        );
    }

    // 임대에 로컬 줄이 미리 적힌 턴도 같다.
    let local = one(
        p,
        "select id::text from exec_credential where kind = 'local' and operator_id is null",
        &[],
    )
    .await;
    one(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by, devices_open) \
         values ($1::uuid, $2::uuid, false, 1, 1, $3::uuid, true) returning agent_id::text",
        &[Some(&bot), Some(&local), Some(&owner)],
    )
    .await;
    harkroom_server::core::lease_pick::enable_lease_pick();
    let (s, b) = ask_at(&base, "leased-mine", Some(&owner), Some(&local)).await;
    assert_eq!((s, &b["kind"]), (200, &json!("none")), "{b}");
    for (tok, who) in [
        ("leased-theirs", Some(other.as_str())),
        ("leased-unknown", None),
    ] {
        let (s, b) = ask_at(&base, tok, who, Some(&local)).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (403, &json!("device_key_owner_only")),
            "{b}"
        );
    }

    // ── `refuse`: 키 줄(기기 로컬·서버 키)은 소유자가 시킨 턴에만 답하고, 풀 줄은 그대로다.
    let flip = async |v: &str| {
        one(
            p,
            "update switch_value set value = $1 where key = 'HARKROOM_RELAY_OTHERS' and scope = 'all' returning key",
            &[Some(v)],
        )
        .await;
        switches::reload(p).await.unwrap();
    };
    let secret = one(
        p,
        "insert into secret(name, kind, owner_account_id) values ('rl-key', 'text', $1::uuid) returning id::text",
        &[Some(&owner)],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('rl-key', 'https://llm.example.com/v1', $1::uuid, 'rl-key', $2::uuid) returning id::text",
        &[Some(&secret), Some(&owner)],
    )
    .await;
    let key = one(
        p,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('rl-key', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[Some(&link)],
    )
    .await;
    one(
        p,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid) returning secret_id::text",
        &[Some(&secret), Some(&bot), Some(&owner)],
    )
    .await;
    one(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by, devices_open) \
         values ($1::uuid, $2::uuid, false, 2, 1, $3::uuid, true) returning agent_id::text",
        &[Some(&bot), Some(&key), Some(&owner)],
    )
    .await;
    let opened = async || {
        one(
            p,
            "select count(*)::text from secret_access_log where secret_id = $1::uuid",
            &[Some(&secret)],
        )
        .await
    };
    // 소유자 턴의 답은 세 값에서 글자까지 같다. 키 줄은 값 판이 없어 값 사슬 끝의 거절까지 간다.
    let mut answers = vec![];
    for v in ["off", "refuse", "on"] {
        flip(v).await;
        let mut row = vec![];
        for (name, l) in [("local", &local), ("pool", &line), ("key", &key)] {
            row.push(ask_at(&base, &format!("{v}-mine-{name}"), Some(&owner), Some(l)).await);
        }
        row.push(ask_at(&bare, &format!("{v}-mine-bare"), Some(&owner), None).await);
        answers.push(row);
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0], answers[2]);
    assert_eq!(answers[0][2].1["error"]["code"], "no_value");
    // 꺼져 있으면 남의 턴도 소유자 턴과 같은 답이다.
    flip("off").await;
    for (name, l, want) in [("local", &local, 0), ("pool", &line, 1), ("key", &key, 2)] {
        let got = ask_at(&base, &format!("off-theirs-{name}"), Some(&other), Some(l)).await;
        assert_eq!(got, answers[0][want], "{name}");
    }

    flip("refuse").await;
    let before = opened().await;
    assert_ne!(before, "0", "소유자 턴은 값 사슬을 지났다");
    let refused = (403, json!("key_owner_only"));
    for (who_name, who) in [("theirs", Some(other.as_str())), ("unknown", None)] {
        for (name, l) in [("local", &local), ("key", &key)] {
            let (s, b) = ask_at(&base, &format!("no-{who_name}-{name}"), who, Some(l)).await;
            assert_eq!((s, b["error"]["code"].clone()), refused, "{name} {b}");
            assert!(b.get("kind").is_none() && b.get("relay").is_none(), "{b}");
        }
        let got = ask_at(&base, &format!("no-{who_name}-pool"), who, Some(&line)).await;
        assert_eq!(got, answers[0][1]);
        // 자격 고르기가 꺼진 서버도 「길 없음」이 아니라 거절이다.
        let (s, b) = ask_at(&bare, &format!("no-{who_name}-bare"), who, None).await;
        assert_eq!((s, b["error"]["code"].clone()), refused, "{b}");
    }
    assert_eq!(opened().await, before, "거절한 턴이 비밀을 풀었다");

    // ── `all`: 소유자 턴의 로컬·풀 답에도 중계 칸이 붙고, 그 밖의 턴은 `on` 과 같다.
    flip("all").await;
    for (name, l, want) in [("local", &local, 0), ("pool", &line, 1)] {
        let (s, mut b) = ask_at(&base, &format!("all-mine-{name}"), Some(&owner), Some(l)).await;
        assert_eq!(b["relay"], json!({ "who": owner }), "{name} {b}");
        b.as_object_mut().unwrap().remove("relay");
        assert_eq!((s, b), answers[0][want], "{name}");
    }
    let got = ask_at(&base, "all-mine-key", Some(&owner), Some(&key)).await;
    assert_eq!(got, answers[0][2]);
    let (s, b) = ask_at(&bare, "all-mine-bare", Some(&owner), None).await;
    assert_eq!(
        (s, &b["error"]["code"]),
        (503, &json!("relay_unavailable")),
        "{b}"
    );
    for (who_name, who) in [("theirs", Some(other.as_str())), ("unknown", None)] {
        let (s, b) = ask_at(&base, &format!("all-{who_name}"), who, Some(&local)).await;
        assert_eq!(
            (s, &b["error"]["code"]),
            (403, &json!("device_key_owner_only")),
            "{b}"
        );
    }
}
