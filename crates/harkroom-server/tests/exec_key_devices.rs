//! API 키 줄은 사람이 고른 기기에서만 쓴다(`core::exec_line_device`, migration 327)를 실제 Postgres 와 HTTP 로.
//!
//! - 고르지 않은 기기는 그 키로 턴을 시작하지 않고, 임대가 있어도 키를 못 받는다. 같은 에이전트의 구독 풀 줄은 그대로다.
//! - 고른 기기가 모두 꺼지면 고르지 않은 기기로 넓히지 않고 다음 단계로 넘긴다.
//! - 구독이 한도에 닿아 키로 넘어갈 때도 고른 기기에서만 넘어간다. 키의 주소·모델·값을 고쳐도 고른 기기는 그대로다.
//! - 327 앞부터 있던 안 고른 줄은 고를 때까지 전처럼 돌고, 한 번 고르면 되돌아가지 않는다. 새 줄은 고를 때까지 닫혀 있다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::agent_combo_credential::{Startup, startup_credential};
use harkroom_server::core::cred_tier::{self as ct, Tier};
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::exec_line_device as ld;
use harkroom_server::core::{
    agent_secret_reveal, api_checks, exec_key_guard, exec_line_status, run_device, secret_device,
    secret_writes, switches,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap().unwrap_or_default()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

/// 기기 A·B 와, 1단계 키 줄 · 2단계 구독 풀(두 기기 모두에 있음)을 가진 에이전트. 키 줄의 기기는 아직 안 골랐다.
struct Env {
    pool: PgPool,
    base: String,
    owner: String,
    bot: String,
    a: String,
    b: String,
    channel: String,
    root: String,
    key: String,
    sub: String,
    secret: String,
    connector: String,
}

/// 그 에이전트에게 연결을 허락한다.
async fn connect(p: &PgPool, agent: &str, owner: &str, connector: &str) {
    run(
        p,
        "insert into account_grant(account_id, capability, scope, granted_by, limits) \
         values ($1::uuid, 'api.call', 'connector:' || $3, $2::uuid, '{\"methods\":[\"GET\"],\"pathPrefix\":\"/\"}'::jsonb)",
        &[agent, owner, connector],
    )
    .await;
}

async fn device(p: &PgPool, owner: &str, name: &str) -> String {
    one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, $2, $3, now()) returning id::text",
        &[owner, name, &hash_token(&format!("hkop_{name}"))],
    )
    .await
}

/// 스위치를 바꾼다.
async fn turn(p: &PgPool, value: &str) {
    run(p, "insert into switch_value (key, scope, value) values ('HARKROOM_KEY_DEVICES', 'all', $1) on conflict (key, scope) do update set value = excluded.value", &[value]).await;
    switches::reload(p).await.unwrap();
}

async fn setup() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("exec-key-devices-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k1"), "11".repeat(32)).unwrap();
    // SAFETY: 시험마다 프로세스가 따로이고 아직 다른 스레드가 env 를 읽지 않는다.
    unsafe { std::env::set_var("HARKROOM_SECRET_KEYS_DIR", &dir) };
    ld::enable();
    ld::enable_set();
    ct::enable_key_run();
    let pool = PgPool::connect(&url).await.unwrap();
    // 준비물의 줄은 335 앞부터 있던 줄로 둔다 — 새 줄이면 모델을 골라야 돈다.
    sqlx::query(
        "alter table agent_exec_credential disable trigger agent_exec_credential_model_fill",
    )
    .execute(&pool)
    .await
    .unwrap();
    let p = &pool;
    let owner = one(p, "insert into account(handle, display_name, kind, login_id) values ('kd-owner', 'o', 'human', 'kd-owner') returning id::text", &[]).await;
    let bot = one(p, "insert into account(handle, display_name, kind) values ('kd-bot', 'b', 'agent') returning id::text", &[]).await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let a = device(p, &owner, "kd-a").await;
    let b = device(p, &owner, "kd-b").await;
    for d in [&a, &b] {
        run(
            p,
            "insert into agent_operator_allow(agent_id, operator_id) values ($1::uuid, $2::uuid)",
            &[&bot, d],
        )
        .await;
    }
    run(p, "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)", &[&bot, &a, &owner]).await;
    let channel = one(
        p,
        "insert into channel(name, kind) values ('kd', 'standard') returning id::text",
        &[],
    )
    .await;
    let root = one(p, "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text", &[&channel, &owner]).await;

    // 비밀은 진짜 길로 봉인한다.
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let writes = secret_writes::load_state(pool.clone(), pool.clone(), trust)
        .await
        .unwrap();
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/secrets")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"name": "kd-key", "kind": "text", "value": "hunter2"}).to_string(),
        ))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 1))));
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id: owner.clone(),
            handle: "kd-owner".into(),
            display_name: "kd-owner".into(),
            kind: "human".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }),
        via: Some(Via::Session),
        ..Auth::default()
    });
    let made = secret_writes::create(State(Arc::new(writes)), req).await;
    assert!(made.status().is_success(), "{}", made.status());
    let secret = one(p, "select id::text from secret where name = 'kd-key'", &[]).await;
    run(
        p,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&secret, &bot, &owner],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('kd', 'https://llm.example.com/v1', $1::uuid, 'kd-key', $2::uuid) returning id::text",
        &[&secret, &owner],
    )
    .await;
    let key = one(p, "insert into exec_credential(name, kind, harnesses, key_link_id) values ('kd', 'key', array['claude-code'], $1::uuid) returning id::text", &[&link]).await;
    let sub = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('kd-sub', 'pool', array['claude-code'], $2::uuid, 'claude-code', 'kdsub', $1::uuid) returning id::text",
        &[&owner, &a],
    )
    .await;
    for d in [&a, &b] {
        run(p, "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 1)", &[&sub, d]).await;
    }
    run(
        p,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
        &[&bot],
    )
    .await;
    for (line, n) in [(&key, "0"), (&sub, "1")] {
        run(
            p,
            "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
             values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $3::int + 1, $4::uuid)",
            &[&bot, line, n, &owner],
        )
        .await;
    }
    // 같은 비밀을 쓰는 외부 API 연결.
    let connector = one(
        p,
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, secret_id, methods) \
         values ('kd-api', $1::uuid, 'https://api.example.com', 'bearer', $2::uuid, array['GET']) returning id::text",
        &[&owner, &secret],
    )
    .await;
    connect(p, &bot, &owner, &connector).await;
    turn(p, "on").await;
    let checks = api_checks::routes(
        Some(pool.clone()),
        true,
        None,
        false,
        api_checks::load_secret_opener(p).await.unwrap(),
        AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let app = agent_secret_reveal::routes(
        agent_secret_reveal::load_state(pool.clone())
            .await
            .unwrap()
            .with_credential(true),
        AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!(
        "http://{}",
        common::serve(app.router.merge(checks.router)).await
    );
    Some(Env {
        pool,
        base,
        owner,
        bot,
        a,
        b,
        channel,
        root,
        key,
        sub,
        secret,
        connector,
    })
}

impl Env {
    async fn choose(&self, devices: &[&String]) -> Result<ld::Changed, ComboError> {
        let ids: Vec<String> = devices.iter().map(|d| (*d).clone()).collect();
        ld::set(&self.pool, &self.owner, &self.bot, &self.key, &ids).await
    }

    /// 327 앞부터 있던 안 고른 줄로 만든다.
    async fn as_old_line(&self) {
        run(
            &self.pool,
            "update agent_exec_credential set devices_open = true where credential_id = $1::uuid",
            &[&self.key],
        )
        .await;
    }

    async fn seen(&self, device: &str, ago: &str) {
        run(
            &self.pool,
            "update operator set last_seen_at = now() - $2::interval where id = $1::uuid",
            &[device, ago],
        )
        .await;
    }

    /// 그 기기가 지금 고르는 줄 — `key`·`sub`·`wait`·`none`. 두 판(첫 하네스 · 줄 하네스)이 같아야 한다.
    async fn pick(&self, device: &str) -> &'static str {
        self.pick_as(device, true).await
    }

    /// `wide` — 여러 기기 잡기를 켰나. 끄면 배정된 기기만 그 에이전트를 잡는다.
    async fn pick_as(&self, device: &str, wide: bool) -> &'static str {
        let mut got = Vec::new();
        for multi in [false, true] {
            let mut c = self.pool.acquire().await.unwrap();
            let rows = ct::load_with_devices(
                &mut c,
                &self.bot,
                &self.root,
                device,
                &self.channel,
                multi,
                wide,
            )
            .await
            .unwrap()
            .unwrap();
            got.push(match ct::pick(&rows, device, Some(&self.channel)) {
                Tier::Use { chosen, .. } if chosen.id() == Some(&self.key) => "key",
                Tier::Use { chosen, .. } if chosen.id() == Some(&self.sub) => "sub",
                Tier::Use { .. } => "other",
                Tier::Wait { .. } => "wait",
                Tier::Exhausted | Tier::Refused(_) => "none",
            });
        }
        assert_eq!(got[0], got[1]);
        got[0]
    }

    /// 그 기기의 임대로 그 길을 부른 답.
    async fn ask(&self, name: &str, device: &str, path: &str, extra: Value) -> (u16, Value) {
        self.ask_as(&self.bot, name, device, path, extra).await
    }

    async fn ask_as(
        &self,
        agent: &str,
        name: &str,
        device: &str,
        path: &str,
        extra: Value,
    ) -> (u16, Value) {
        run(&self.pool, "delete from secret_turn_lease", &[]).await;
        // 이 길은 배정된 기기만 받는다 — 물음마다 그 기기로 배정을 옮긴다.
        run(
            &self.pool,
            "update agent_assignment set operator_id = $1::uuid",
            &[device],
        )
        .await;
        let tok = format!(
            "t-{}",
            one(&self.pool, "select gen_random_uuid()::text", &[]).await
        );
        let lease = one(
            &self.pool,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, principal_account_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, $6::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[&tok, agent, device, &self.root, &self.channel, &self.owner],
        )
        .await;
        let mut body = json!({"leaseId": lease, "token": tok});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let bearer = format!("Bearer hkop_{name}");
        let (s, _, b) = common::send(
            &self.base,
            Method::POST,
            path,
            &[
                ("authorization", &bearer),
                ("x-harkroom-agent", agent),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        run(
            &self.pool,
            "update agent_assignment set operator_id = $1::uuid",
            &[&self.a],
        )
        .await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn key_on(&self, name: &str, device: &str) -> (u16, Value) {
        self.ask(
            name,
            device,
            "/agent/exec-combo/credential",
            json!({"relayReady": true}),
        )
        .await
    }

    /// 비밀을 쓰는 두 길의 답 — (이름으로 꺼내기, 외부 API 연결). 막힌 답이면 코드, 열렸으면 `ok`.
    async fn both(&self, agent: &str, name: &str, device: &str) -> (String, String) {
        let said = |(s, b): (u16, Value)| match s {
            200 => {
                assert!(b["valueBase64"].is_string(), "{b}");
                "ok".to_owned()
            }
            _ => {
                assert!(b.get("valueBase64").is_none());
                format!("{s} {}", b["error"]["code"].as_str().unwrap_or_default())
            }
        };
        let named = json!({"name": "kd-key"});
        let call = json!({"connector": "kd-api", "method": "GET", "path": "/v1/x"});
        (
            said(
                self.ask_as(agent, name, device, "/agent/secrets/reveal", named)
                    .await,
            ),
            said(
                self.ask_as(agent, name, device, "/agent/api-checks", call)
                    .await,
            ),
        )
    }

    /// 같은 주인의 다른 에이전트 — 비밀과 연결은 받았고 키 줄은 없다. 두 기기 모두에서 돈다.
    async fn second(&self) -> String {
        let id = one(&self.pool, "insert into account(handle, display_name, kind) values ('kd-two', 'b2', 'agent') returning id::text", &[]).await;
        run(
            &self.pool,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&id, &self.owner],
        )
        .await;
        for d in [&self.a, &self.b] {
            run(&self.pool, "insert into agent_operator_allow(agent_id, operator_id) values ($1::uuid, $2::uuid)", &[&id, d]).await;
        }
        run(&self.pool, "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)", &[&id, &self.a, &self.owner]).await;
        run(&self.pool, "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)", &[&self.secret, &id, &self.owner]).await;
        connect(&self.pool, &id, &self.owner, &self.connector).await;
        id
    }

    async fn line(&self) -> Value {
        let m = exec_line_status::material(&self.pool, &self.bot, &self.owner, false)
            .await
            .unwrap()
            .unwrap();
        let v = exec_line_status::answer(&m, true);
        v["lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == json!(self.key))
            .unwrap()
            .clone()
    }

    async fn status(&self, device: &str) -> (Value, Value) {
        let line = self.line().await;
        let d = line["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["operatorId"] == json!(device))
            .unwrap();
        (line["keyDevices"].clone(), d.clone())
    }
}

#[tokio::test]
async fn only_a_chosen_device_starts_with_the_key_or_opens_it() {
    let Some(e) = setup().await else { return };
    e.choose(&[&e.a]).await.unwrap();
    assert_eq!(e.pick(&e.a).await, "key");
    // B 는 그 단계를 기다린다 — A 가 받는다. B 가 이미 임대를 쥐고 있어도 키는 안 나간다.
    assert_eq!(e.pick(&e.b).await, "wait");
    assert_eq!(e.key_on("kd-a", &e.a).await.0, 200);
    let (s, body) = e.key_on("kd-b", &e.b).await;
    assert_eq!(
        (s, &body["error"]["code"]),
        (403, &json!("combo_unusable")),
        "{body}"
    );
    // 이름으로 꺼내는 길도 같다.
    let by_name = json!({"name": "kd-key"});
    assert_eq!(
        e.ask("kd-a", &e.a, "/agent/secrets/reveal", by_name.clone())
            .await
            .0,
        200
    );
    let (s, body) = e.ask("kd-b", &e.b, "/agent/secrets/reveal", by_name).await;
    assert_eq!(
        (s, &body["error"]["code"]),
        (403, &json!("wrong_operator")),
        "{body}"
    );
    let (chosen, on_b) = e.status(&e.b).await;
    assert_eq!(chosen, json!([e.a]));
    assert_eq!(
        (&on_b["why"], &on_b["state"]),
        (&json!("key_device_off"), &json!("absent"))
    );

    // 더하면 둘 다, 빼면 꺼낼 때부터 막힌다.
    let c = e.choose(&[&e.a, &e.b]).await.unwrap();
    assert_eq!((c.added, c.removed), (vec![e.b.clone()], vec![]));
    assert_eq!(e.pick(&e.b).await, "key");
    let c = e.choose(&[&e.b]).await.unwrap();
    assert_eq!((c.added, c.removed), (vec![], vec![e.a.clone()]));
    assert_eq!(e.key_on("kd-a", &e.a).await.0, 403);
    assert_eq!(e.key_on("kd-b", &e.b).await.0, 200);

    // 모두 빼면 줄은 남고 어느 기기도 쓰지 않는다 — 「안 고름」이 아니다.
    e.choose(&[]).await.unwrap();
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("sub", "sub"));
    assert_eq!(e.status(&e.b).await.0, json!([]));
}

#[tokio::test]
async fn when_every_chosen_device_is_off_the_turn_moves_to_the_next_line() {
    let Some(e) = setup().await else { return };
    e.choose(&[&e.a]).await.unwrap();
    e.seen(&e.a, "10 minutes").await;
    assert_eq!(e.pick(&e.b).await, "sub");
    assert_eq!(e.key_on("kd-b", &e.b).await.0, 403);
    // 넘길 줄이 없으면 쓸 줄이 없다 — 고르지 않은 기기가 대신 쓰지 않는다.
    run(
        &e.pool,
        "delete from agent_exec_credential where credential_id = $1::uuid",
        &[&e.sub],
    )
    .await;
    assert_eq!(e.pick(&e.b).await, "none");
    e.seen(&e.a, "0 minutes").await;
    assert_eq!(e.pick(&e.a).await, "key");
}

/// 고른 기기가 켜져 있어도 그 에이전트를 잡을 수 없으면 기다리지 않고 다음 단계로 넘긴다.
#[tokio::test]
async fn a_chosen_device_that_cannot_run_the_agent_is_not_waited_for() {
    let Some(e) = setup().await else { return };
    e.choose(&[&e.b]).await.unwrap();
    // 배정은 A 다. 여러 기기 잡기가 켜져 있으면 B 도 잡으므로 A 는 기다린다.
    assert_eq!(e.pick_as(&e.a, true).await, "wait");
    assert_eq!(e.pick_as(&e.a, false).await, "sub");
    // 부여가 그 기기에 묶여 있어도 같다.
    let bind = "update secret_grant set operator_id = $1::uuid";
    run(&e.pool, bind, &[&e.b]).await;
    assert_eq!(e.pick_as(&e.a, true).await, "wait");
    assert_eq!(e.pick_as(&e.a, false).await, "sub");
    // 허용 표에서 빠지면 여러 기기 잡기에서도 B 는 못 잡는다.
    run(
        &e.pool,
        "delete from agent_operator_allow where operator_id = $1::uuid",
        &[&e.b],
    )
    .await;
    assert_eq!(e.pick_as(&e.a, true).await, "sub");
}

/// 기기를 더하며 키 줄을 함께 보낼 때 — 쓸 기기는 로그인 세션만 늘리고, 늘렸으면 감사가 한 줄 남는다.
#[tokio::test]
async fn adding_a_device_widens_the_key_only_from_a_login_session() {
    use harkroom_server::auth::{RequireAccount, RequireAdmin};
    use harkroom_server::core::device_allow as da;
    let Some(e) = setup().await else { return };
    da::enable(e.pool.clone());
    da::enable_manage();
    da::enable_lines();
    e.choose(&[&e.a]).await.unwrap();
    let me = Account {
        id: e.owner.clone(),
        handle: "kd-owner".into(),
        display_name: "kd-owner".into(),
        kind: "human".into(),
        is_admin: true,
        role: "admin".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let add = async |via: Via| {
        let auth = Auth {
            account: Some(me.clone()),
            via: Some(via),
            ..Auth::default()
        };
        let body = json!({"credentialId": e.key}).to_string();
        da::add_route(
            RequireAdmin(me.clone()),
            RequireAccount(me.clone(), auth),
            axum::extract::Path((e.bot.clone(), e.b.clone())),
            body.into(),
        )
        .await
        .status()
        .as_u16()
    };
    let audits = async || {
        one(&e.pool, "select coalesce(string_agg(detail::text, '|'), '') from audit_log where action = 'exec.credential.devices_changed'", &[]).await
    };
    // 막는 중이면 B 에서 쓸 줄이 없어 더하기도 거절되고, 아직 안 막으면 기기만 더해진다. 쓸 기기는 어느 쪽이든 그대로다.
    for (value, answer) in [("on", 409), ("shadow", 204), ("off", 204)] {
        turn(&e.pool, value).await;
        assert_eq!(add(Via::Pat).await, answer, "{value}");
        assert_eq!(e.status(&e.a).await.0, json!([e.a]), "{value}");
        assert_eq!(audits().await, "", "{value}");
    }
    turn(&e.pool, "on").await;
    assert_eq!(add(Via::Session).await, 204);
    let mut both = [e.a.clone(), e.b.clone()];
    both.sort();
    assert_eq!(e.status(&e.a).await.0, json!(both));
    let want = json!({"credentialId": e.key, "added": [e.b], "removed": [], "via": "device_allow"});
    assert_eq!(
        serde_json::from_str::<Value>(&audits().await).unwrap(),
        want
    );
    // 이미 있는 기기를 다시 더해도 감사는 늘지 않는다.
    assert_eq!(add(Via::Session).await, 204);
    assert_eq!(
        serde_json::from_str::<Value>(&audits().await).unwrap(),
        want
    );
}

#[tokio::test]
async fn an_unchosen_line_is_closed_unless_it_is_older_than_the_choice() {
    let Some(e) = setup().await else { return };
    // 새 줄 — 고를 때까지 닫혀 있고 풀은 그대로 돈다.
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("sub", "sub"));
    assert_eq!(e.key_on("kd-a", &e.a).await.0, 403);
    assert_eq!(e.status(&e.a).await.0, json!([]));
    // 옛 줄 — 고를 때까지 전처럼. 화면은 「안 고름」(null)을 받는다.
    e.as_old_line().await;
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("key", "key"));
    assert_eq!(e.key_on("kd-b", &e.b).await.0, 200);
    assert_eq!(e.status(&e.b).await.0, Value::Null);
    // 한 번 고르면, 그 기기가 폐기되거나 지워져도 다시 열리지 않는다.
    e.choose(&[&e.a]).await.unwrap();
    run(
        &e.pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&e.a],
    )
    .await;
    assert_eq!(e.pick(&e.b).await, "sub");
    run(&e.pool, "delete from agent_exec_credential_device", &[]).await;
    assert_eq!(e.pick(&e.b).await, "sub");
    assert_eq!(e.key_on("kd-b", &e.b).await.0, 403);
}

#[tokio::test]
async fn only_the_owner_chooses_and_only_their_live_devices() {
    let Some(e) = setup().await else { return };
    let other = one(&e.pool, "insert into account(handle, display_name, kind, login_id) values ('kd-other', 'x', 'human', 'kd-other') returning id::text", &[]).await;
    let theirs = device(&e.pool, &other, "kd-theirs").await;
    e.choose(&[&e.a]).await.unwrap();
    // 하나라도 내 기기가 아니면 아무것도 바뀌지 않는다.
    assert!(matches!(
        e.choose(&[&e.b, &theirs]).await,
        Err(ComboError::Invalid("operatorId"))
    ));
    assert_eq!(e.status(&e.a).await.0, json!([e.a]));
    let ids = [e.b.clone()];
    assert!(matches!(
        ld::set(&e.pool, &other, &e.bot, &e.key, &ids).await,
        Err(ComboError::Forbidden)
    ));
    // 키 줄에만 고른다.
    assert!(matches!(
        ld::set(&e.pool, &e.owner, &e.bot, &e.sub, &ids).await,
        Err(ComboError::Forbidden)
    ));
    // 에이전트의 주인이 바뀌면 앞 주인의 기기는 세지 않는다.
    run(
        &e.pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&e.bot, &other],
    )
    .await;
    assert_eq!(
        one(
            &e.pool,
            "select cardinality(exec_key_devices($1::uuid, $2::uuid))::text",
            &[&e.bot, &e.key]
        )
        .await,
        "0"
    );
}

/// 327 의 채우기 — 산 기기가 적힌 키 줄은 그 기기로, 안 적혔거나 모두 폐기된 줄은 안 고른 줄로 남는다. 풀 줄은 그대로다.
#[tokio::test]
async fn the_migration_keeps_unchosen_lines_running_and_narrows_the_rest() {
    let Some(e) = setup().await else { return };
    const M327: &str = include_str!("../migrations/327_exec_key_devices.sql");
    let open = async || {
        one(&e.pool, "select string_agg(devices_open::text, ',' order by position) from agent_exec_credential", &[]).await
    };
    let again = async || {
        run(
            &e.pool,
            "update agent_exec_credential set devices_open = false",
            &[],
        )
        .await;
        sqlx::raw_sql(M327).execute(&e.pool).await.unwrap();
    };
    again().await;
    assert_eq!(open().await, "true,false");
    e.choose(&[&e.a]).await.unwrap();
    again().await;
    assert_eq!(open().await, "false,false");
    run(
        &e.pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&e.a],
    )
    .await;
    again().await;
    assert_eq!(open().await, "true,false");
}

/// 스위치가 막는 값이 아니면 고르지 않은 기기도 그대로 돈다. 화면은 아직 안 막는다는 것을 받는다.
#[tokio::test]
async fn nothing_is_blocked_until_the_switch_is_on() {
    let Some(e) = setup().await else { return };
    e.choose(&[&e.a]).await.unwrap();
    for value in ["off", "shadow"] {
        turn(&e.pool, value).await;
        assert_eq!(e.pick(&e.b).await, "key", "{value}");
        assert_eq!(e.key_on("kd-b", &e.b).await.0, 200, "{value}");
        let by_name = json!({"name": "kd-key"});
        assert_eq!(
            e.ask("kd-b", &e.b, "/agent/secrets/reveal", by_name)
                .await
                .0,
            200,
            "{value}"
        );
        let (chosen, on_b) = e.status(&e.b).await;
        assert_eq!(
            (chosen, &on_b["usable"]),
            (json!([e.a]), &json!(true)),
            "{value}"
        );
    }
}

/// 구독이 앞 단계다. 두 기기 모두 한도에 닿으면 고른 기기만 키로 넘어가고, 고르지 않은 기기는 기다리거나 한도 줄에 남는다.
#[tokio::test]
async fn an_exhausted_subscription_moves_to_the_key_only_on_a_chosen_device() {
    let Some(e) = setup().await else { return };
    // 기본 줄은 키 그대로 둔다 — 쓸 줄이 하나도 없을 때 정한 줄(키)로 돌아가도 고르지 않은 기기에는 키가 없어야 한다.
    for (line, tier) in [(&e.sub, "1"), (&e.key, "2")] {
        run(
            &e.pool,
            "update agent_exec_credential set tier = $2::int, position = $2::int where credential_id = $1::uuid",
            &[line, tier],
        )
        .await;
    }
    e.choose(&[&e.a]).await.unwrap();
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("sub", "sub"));
    for d in [&e.a, &e.b] {
        run(
            &e.pool,
            "insert into exec_credential_limit(credential_id, operator_id, reason, until) \
             values ($1::uuid, $2::uuid, 'quota', now() + interval '1 hour')",
            &[&e.sub, d],
        )
        .await;
    }
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("key", "wait"));
    ct::enable(ct::Mode::On);
    assert_eq!(e.key_on("kd-a", &e.a).await.1["kind"], json!("key"));
    let (_, body) = e.key_on("kd-b", &e.b).await;
    assert_ne!(body["kind"], json!("key"), "{body}");
    // 고른 기기가 꺼져도 B 로 넓히지 않는다 — 한도에 닿은 구독으로 답해 한도 대기 길이 받는다.
    e.seen(&e.a, "10 minutes").await;
    assert_eq!(e.pick(&e.b).await, "none");
    let (s, body) = e.key_on("kd-b", &e.b).await;
    assert_eq!((s, &body["kind"]), (200, &json!("pool")), "{body}");
    // B 도 고르면 그때 키다.
    e.choose(&[&e.a, &e.b]).await.unwrap();
    assert_eq!(e.key_on("kd-b", &e.b).await.1["kind"], json!("key"));
}

/// 스레드 없는 물음(정리 회차·러너 기동) — 기본 줄이 이 기기를 고르지 않은 키이고 이 기기의 구독이 한도면, 거절하지 않고
/// 그 구독으로 답해 한도 대기 길이 받는다.
#[tokio::test]
async fn a_threadless_ask_waits_on_the_exhausted_subscription_when_the_default_key_is_elsewhere() {
    let Some(e) = setup().await else { return };
    ct::enable(ct::Mode::On);
    e.choose(&[&e.a]).await.unwrap();
    // 구독은 물은 기기 B 의 것이다.
    run(
        &e.pool,
        "update exec_credential set operator_id = $2::uuid where id = $1::uuid",
        &[&e.sub, &e.b],
    )
    .await;
    run(
        &e.pool,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until) \
         values ($1::uuid, $2::uuid, 'quota', now() + interval '1 hour')",
        &[&e.sub, &e.b],
    )
    .await;
    // 고른 기기가 꺼져 있어 앞 단계를 기다릴 까닭도 없다.
    e.seen(&e.a, "10 minutes").await;
    let st = agent_secret_reveal::load_state(e.pool.clone())
        .await
        .unwrap()
        .with_credential(true);
    let Startup::Chosen(got) = startup_credential(&st, &e.bot, &e.b, None).await.unwrap();
    match got {
        Ok(c) => assert_eq!(c.id(), Some(e.sub.as_str())),
        Err(d) => panic!("{}/{}", d.code(), d.reason()),
    }
}

/// 넣은 키의 주소·모델·값을 고쳐도(`PUT /exec/keys/{id}/settings`) 고른 기기는 그대로다.
#[tokio::test]
async fn editing_the_key_keeps_the_chosen_devices() {
    use harkroom_server::core::{exec_key_central, exec_key_edit as ed, exec_key_enter as ke};
    let Some(e) = setup().await else { return };
    exec_key_central::enable();
    run(&e.pool, "update secret set exec_entered = true", &[]).await;
    e.choose(&[&e.a]).await.unwrap();
    let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
    let st = ke::load_state(e.pool.clone(), trust)
        .await
        .unwrap()
        .unwrap();
    let me = Account {
        id: e.owner.clone(),
        handle: "kd-owner".into(),
        display_name: "kd-owner".into(),
        kind: "human".into(),
        is_admin: true,
        role: "admin".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let auth = Auth {
        account: Some(me.clone()),
        via: Some(Via::Session),
        ..Auth::default()
    };
    let to = json!({"baseUrl": "https://new.example.com/v1", "model": "m-2"});
    let done = ed::edit(
        &st,
        &me,
        &auth,
        &e.key,
        &ed::parse(&to).unwrap(),
        Some(b"key-two"),
    )
    .await
    .unwrap();
    assert_eq!(done.fields, ["baseUrl", "model", "value"]);
    assert_eq!(e.status(&e.a).await.0, json!([e.a]));
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("key", "wait"));
    let (s, body) = e.key_on("kd-a", &e.a).await;
    assert_eq!(
        (s, &body["baseUrl"]),
        (200, &json!("https://new.example.com/v1"))
    );
    assert_eq!(e.key_on("kd-b", &e.b).await.0, 403);
}

/// 고른 기기가 모델 서버에 닿지 못하면 고른 다른 기기가 받고, 고른 기기가 모두 닿지 못하면 다음 단계로 간다 — 고르지 않은 기기로 넓히지 않는다.
#[tokio::test]
async fn an_unreachable_device_hands_the_key_only_to_another_chosen_device() {
    let Some(e) = setup().await else { return };
    let unreachable = async |d: &str| {
        run(
            &e.pool,
            "insert into exec_credential_limit(credential_id, operator_id, reason, until) \
             values ($1::uuid, $2::uuid, 'unreachable', now() + interval '5 minutes')",
            &[&e.key, d],
        )
        .await;
    };
    e.choose(&[&e.a]).await.unwrap();
    unreachable(&e.a).await;
    // 부여가 기기에 묶여 있어도 같다.
    for bound in ["", e.a.as_str()] {
        let bind = "update secret_grant set operator_id = nullif($1, '')::uuid";
        run(&e.pool, bind, &[bound]).await;
        assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("sub", "sub"));
        assert_eq!(e.key_on("kd-b", &e.b).await.0, 403);
    }
    run(&e.pool, "update secret_grant set operator_id = null", &[]).await;
    // B 도 고르면 B 가 받는다. B 가 그 에이전트를 못 잡으면 A 는 기다리지 않는다.
    e.choose(&[&e.a, &e.b]).await.unwrap();
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("wait", "key"));
    assert_eq!(e.pick_as(&e.a, false).await, "sub");
    unreachable(&e.b).await;
    assert_eq!((e.pick(&e.a).await, e.pick(&e.b).await), ("sub", "sub"));
}

/// 도는 기기를 줄에서 정하면: 안 고른 옛 줄은 어디서도 열리지 않고, 고른 줄은 고른 기기에서만 열린다. 배정·허용 줄은 열지도 막지도
/// 않는다. 키 기기 스위치가 꺼져 있어도 같다.
#[tokio::test]
async fn turned_on_a_key_opens_only_on_a_device_it_was_given() {
    let Some(e) = setup().await else { return };
    turn(&e.pool, "off").await;
    secret_device::enable(secret_device::Mode::On);
    e.as_old_line().await;
    let by_name = || json!({"name": "kd-key"});
    let named = async |name: &str, device: &str| {
        e.ask(name, device, "/agent/secrets/reveal", by_name())
            .await
            .0
    };
    // 켜기 전에는 전처럼 열린다.
    assert_eq!(e.pick(&e.a).await, "key");
    assert_eq!(e.key_on("kd-a", &e.a).await.0, 200);
    assert_eq!(named("kd-a", &e.a).await, 200);
    assert!(e.line().await.get("keyDevicesRun").is_none());

    run_device::enable(e.pool.clone());
    // 앱은 이 칸으로 「고를 때까지 돌지 않는다」와 「고르면 그 기기에서 돈다」를 안다.
    let line = e.line().await;
    assert_eq!(line["keyDevices"], Value::Null);
    assert_eq!(line["keyDevicesRun"], json!(true));
    // 책임자가 넣지 않은 줄은 기기를 골라도 돌지 않는다.
    let by = "update agent_exec_credential set added_by = $2::uuid where credential_id = $1::uuid";
    let other: String =
        sqlx::query_scalar("select id::text from account where id <> $1::uuid limit 1")
            .bind(&e.owner)
            .fetch_one(&e.pool)
            .await
            .unwrap();
    run(&e.pool, by, &[&e.key, &other]).await;
    assert_eq!(e.line().await["keyDevicesRun"], json!(false));
    run(&e.pool, by, &[&e.key, &e.owner]).await;
    // 구독 풀이 있어 두 기기 모두 이 에이전트를 돌리지만, 키는 기기를 고를 때까지 닫힌다.
    for (name, d) in [("kd-a", &e.a), ("kd-b", &e.b)] {
        assert_eq!(e.pick(d).await, "sub", "{name}");
        assert_eq!(e.key_on(name, d).await.0, 403, "{name}");
        assert_eq!(named(name, d).await, 403, "{name}");
        assert_eq!(e.status(d).await.1["why"], json!("key_device_off"));
    }

    // 고른 기기는 허용 줄이 없어도 열리고, 배정 기기라도 고르지 않았으면 닫힌다.
    e.choose(&[&e.b]).await.unwrap();
    run(&e.pool, "delete from agent_operator_allow", &[]).await;
    assert_eq!(e.pick(&e.b).await, "key");
    assert_eq!(e.key_on("kd-b", &e.b).await.0, 200);
    assert_eq!(named("kd-b", &e.b).await, 200);
    assert_eq!(e.status(&e.b).await.1["usable"], json!(true));
    assert_eq!(e.key_on("kd-a", &e.a).await.0, 403);
    assert_eq!(named("kd-a", &e.a).await, 403);
}

const OK: &str = "ok";
const OFF: &str = "403 wrong_operator";

fn two(name: &str, api: &str) -> (String, String) {
    (name.to_owned(), api.to_owned())
}

/// 이름으로 꺼내기와 외부 API 연결의 답과 접근 기록.
#[tokio::test]
async fn every_path_reads_the_same_device_list() {
    let Some(e) = setup().await else { return };
    e.choose(&[&e.a]).await.unwrap();
    assert_eq!(e.both(&e.bot, "kd-a", &e.a).await, two(OK, OK));
    assert_eq!(e.both(&e.bot, "kd-b", &e.b).await, two(OFF, OFF));
    // 막힌 것은 접근 기록에 같은 사유로 남는다.
    let denied = "select string_agg(reason, ',') from secret_access_log where result = 'denied'";
    assert_eq!(one(&e.pool, denied, &[]).await, "key_device,key_device");
    e.choose(&[]).await.unwrap();
    assert_eq!(e.both(&e.bot, "kd-a", &e.a).await, two(OFF, OFF));
    // 아직 안 고른 옛 줄은 고를 때까지 전처럼.
    e.as_old_line().await;
    assert_eq!(e.both(&e.bot, "kd-b", &e.b).await, two(OK, OK));
}

/// 자기 줄이 있으면 그 줄의 기기를, 없으면 그 키를 쓰는 줄들이 고른 기기를 따른다.
#[tokio::test]
async fn a_key_shared_by_two_agents_keeps_its_devices() {
    let Some(e) = setup().await else { return };
    let two_id = e.second().await;
    e.choose(&[&e.a]).await.unwrap();
    assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(OK, OK));
    assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OFF, OFF));
    // 자기 줄이 있으면 자기 줄만 본다.
    run(&e.pool, "insert into agent_exec_credential(agent_id, credential_id, position) values ($1::uuid, $2::uuid, 0)", &[&two_id, &e.key]).await;
    assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(OFF, OFF));
    ld::set(
        &e.pool,
        &e.owner,
        &two_id,
        &e.key,
        std::slice::from_ref(&e.b),
    )
    .await
    .unwrap();
    assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OK, OK));
    assert_eq!(e.both(&e.bot, "kd-b", &e.b).await, two(OFF, OFF));
}

/// 자기 줄이 없으면 지금 있는 에이전트의 줄을 먼저 따르고, 그것이 없을 때만 나머지 줄을 따른다.
#[tokio::test]
async fn lines_of_present_agents_come_first() {
    let Some(e) = setup().await else { return };
    let two_id = e.second().await;
    e.choose(&[&e.a]).await.unwrap();
    let gone = one(&e.pool, "insert into account(handle, display_name, kind) values ('kd-gone', 'b3', 'agent') returning id::text", &[]).await;
    run(
        &e.pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&gone, &e.owner],
    )
    .await;
    run(&e.pool, "insert into agent_exec_credential(agent_id, credential_id, position) values ($1::uuid, $2::uuid, 0)", &[&gone, &e.key]).await;
    let b = std::slice::from_ref(&e.b);
    ld::set(&e.pool, &e.owner, &gone, &e.key, b).await.unwrap();
    // 둘 다 있으면 어느 줄이든 고른 기기다.
    assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OK, OK));
    let delete = "update account set deleted_at = now() where id = $1::uuid";
    run(&e.pool, delete, &[&gone]).await;
    let open = "update agent_exec_credential set devices_open = $2::bool where agent_id = $1::uuid";
    // 나머지 줄이 고른 줄이든 안 고른 옛 줄이든, 도는 기기를 줄에서 정하든 아니든 같다.
    let follows_present = async || {
        for old in ["false", "true"] {
            run(&e.pool, open, &[&gone, old]).await;
            assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(OK, OK), "{old}");
            assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OFF, OFF), "{old}");
        }
        run(&e.pool, open, &[&gone, "false"]).await;
    };
    // 지금 있는 에이전트의 줄이 없으면 나머지 줄이 고른 기기만 — 줄이 없는 것으로 읽지 않는다.
    let follows_rest = async || {
        assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(OFF, OFF));
        assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OK, OK));
    };
    let drop =
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid";
    follows_present().await;
    run(&e.pool, drop, &[&e.bot, &e.key]).await;
    follows_rest().await;

    run(&e.pool, "insert into agent_exec_credential(agent_id, credential_id, position) values ($1::uuid, $2::uuid, 0)", &[&e.bot, &e.key]).await;
    e.choose(&[&e.a]).await.unwrap();
    run_device::enable(e.pool.clone());
    follows_present().await;
    run(&e.pool, drop, &[&e.bot, &e.key]).await;
    follows_rest().await;
}

/// 키 넣기로 넣은 비밀 — 이름 길은 지킴이 막고, 줄이 모두 빠지면 쓸 기기가 없다. 키로 이은 적 없는 비밀은 걸리지 않는다.
#[tokio::test]
async fn an_entered_key_needs_a_chosen_device() {
    let Some(e) = setup().await else { return };
    let two_id = e.second().await;
    e.choose(&[&e.a]).await.unwrap();
    run(&e.pool, "update secret set exec_entered = true", &[]).await;
    let guarded = "403 exec_entered";
    // 지킴이 서지 못한 서버도 이름 길은 기기를 본다. 외부 API 연결은 지킴·기기와 상관없이 늘 막는다.
    assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OFF, guarded));
    exec_key_guard::enable();
    assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(guarded, guarded));
    assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(guarded, guarded));
    let drop = "delete from agent_exec_credential where credential_id = $1::uuid";
    run(&e.pool, drop, &[&e.key]).await;
    assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(guarded, guarded));
    run(&e.pool, "update secret set exec_entered = false", &[]).await;
    assert_eq!(e.both(&two_id, "kd-b", &e.b).await, two(OK, OK));
}

/// 스위치가 꺼졌거나 기록만이면 두 길 모두 그대로 열린다. 막는 값인데 목록을 못 읽으면 열지 않는다.
#[tokio::test]
async fn the_paths_follow_the_switch_and_close_when_unreadable() {
    let Some(e) = setup().await else { return };
    let two_id = e.second().await;
    e.choose(&[&e.a]).await.unwrap();
    for value in ["off", "shadow"] {
        turn(&e.pool, value).await;
        for who in [&e.bot, &two_id] {
            assert_eq!(e.both(who, "kd-b", &e.b).await, two(OK, OK), "{value}");
        }
    }
    run(
        &e.pool,
        "alter function exec_key_devices(uuid, uuid) rename to exec_key_devices_gone",
        &[],
    )
    .await;
    for value in ["off", "shadow"] {
        turn(&e.pool, value).await;
        assert_eq!(e.both(&two_id, "kd-a", &e.a).await, two(OK, OK), "{value}");
    }
    turn(&e.pool, "on").await;
    let (name, api) = e.both(&two_id, "kd-a", &e.a).await;
    assert!(
        name.starts_with("500") && api.starts_with("500"),
        "{name} {api}"
    );
}

/// 도는 기기를 줄에서 정하면 스위치가 꺼져 있어도 막고, 안 고른 옛 줄도 닫는다.
#[tokio::test]
async fn devices_from_the_lines_close_every_path() {
    let Some(e) = setup().await else { return };
    let two_id = e.second().await;
    turn(&e.pool, "off").await;
    e.as_old_line().await;
    run_device::enable(e.pool.clone());
    for who in [&e.bot, &two_id] {
        assert_eq!(e.both(who, "kd-a", &e.a).await, two(OFF, OFF));
    }
    e.choose(&[&e.b]).await.unwrap();
    for who in [&e.bot, &two_id] {
        assert_eq!(e.both(who, "kd-a", &e.a).await, two(OFF, OFF));
        assert_eq!(e.both(who, "kd-b", &e.b).await, two(OK, OK));
    }
}

/// 쓸 기기로 고르지 않은 기기에서 키 줄을 턴에 지정하면 — 표시가 없으면 다른 줄로 넘기고, 「꼭 이 연결로」면 고른 기기가 켜져 있을 때는
/// 기다리고 꺼져 있으면 거절한다.
#[tokio::test]
async fn a_turn_pick_of_a_key_stays_on_its_devices() {
    use harkroom_server::core::agent_combo_credential::{Answer, turn_credential_as_owner};
    use harkroom_server::core::msg_post::PostState;
    use harkroom_server::core::turn_lease::{Issue, issue};
    use harkroom_server::core::{cred_line, lease_pick as lp, run_pick};
    let Some(e) = setup().await else { return };
    let p = &e.pool;
    lp::enable_lease_pick();
    ct::enable(ct::Mode::On);
    run_pick::enable();
    cred_line::enable_line(PostState {
        read: p.clone(),
        write: p.clone(),
        implicit_ok: true,
    });
    run(
        p,
        "insert into switch_value (key, scope, value) values ('HARKROOM_RUN_PICK', 'all', 'on')",
        &[],
    )
    .await;
    switches::reload(p).await.unwrap();
    e.choose(&[&e.a]).await.unwrap();
    // 구독을 첫 단계이자 기본 줄로 둔다 — 키가 첫 단계면 지정이 없는 턴도 그 키를 쓸 기기를 기다린다.
    run(p, "update agent_exec_credential set is_default = false, tier = 2 where credential_id = $1::uuid", &[&e.key]).await;
    run(p, "update agent_exec_credential set is_default = true, tier = 1 where credential_id = $1::uuid", &[&e.sub]).await;
    let st = agent_secret_reveal::load_state(p.clone())
        .await
        .unwrap()
        .with_credential(true);
    // `root` 스레드에 키를 지정하고 새로 부른다.
    let call = async |required: bool| {
        run(p, "update wake set state = 'done'", &[]).await;
        run(
            p,
            "update secret_turn_lease set ended_at = now() where ended_at is null",
            &[],
        )
        .await;
        run_pick::set_turn(p, &e.bot, &e.root, &e.key, required, None, true)
            .await
            .unwrap();
        let m = one(p, "insert into message(channel_id, author_id, body, kind, thread_root_id) values ($1::uuid, $2::uuid, 'hi', 'user', $3::uuid) returning id::text", &[&e.channel, &e.owner, &e.root]).await;
        run(
            p,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
            &[&e.bot, &m],
        )
        .await;
        m
    };

    let m = call(false).await;
    let i = match issue(p, &e.bot, &e.b, &m, None).await.unwrap() {
        Issue::Ok(i) => i,
        other => panic!("표시가 없으면 다른 줄로 돈다: {other:?}"),
    };
    let turn = lp::Turn {
        lease_id: &i.lease_id,
        agent_id: &e.bot,
        operator_id: &e.b,
        channel_id: &i.channel_id,
        thread_root_id: &i.thread_root_id,
    };
    let pick = *i.pick.clone().unwrap();
    assert!(
        matches!(&pick, lp::LeasePick::Noted { id, route: Some(r), .. } if *id == e.sub && r.tag() == "turn_miss"),
        "{pick:?}"
    );
    lp::after_commit(&turn, pick).await;
    let body = one(
        p,
        "select max(body) from message where meta->'credRoute'->>'route' = 'turn_miss'",
        &[],
    )
    .await;
    assert!(body.ends_with("API 키에서 구독으로 넘어감"), "{body}");

    let m = call(true).await;
    let got = issue(p, &e.bot, &e.b, &m, None).await.unwrap();
    assert!(matches!(got, Issue::TierWait { .. }), "{got:?}");

    e.seen(&e.a, "1 hour").await;
    let i = match issue(p, &e.bot, &e.b, &m, None).await.unwrap() {
        Issue::Ok(i) => i,
        other => panic!("고른 기기가 꺼져 있으면 기다리지 않는다: {other:?}"),
    };
    assert!(matches!(i.pick.as_deref(), Some(lp::LeasePick::Gap { .. })));
    let refused = async || {
        let a = turn_credential_as_owner(&st, &e.bot, &e.b, &i.lease_id, &i.token).await;
        assert!(matches!(a.unwrap(), Answer::Refused(d) if d.reason() == "turn_pick"));
    };
    refused().await;
    // 임대가 나간 뒤 고른 기기가 켜져도 이 기기의 턴은 기본 줄로 가지 않는다.
    e.seen(&e.a, "0 seconds").await;
    refused().await;
}
