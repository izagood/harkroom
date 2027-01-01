//! 키 주소가 주는 모델 목록(`core::exec_key_models`, migration 326)을 실제 Postgres 와 HTTP 로.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::exec_combo::ComboError;
use harkroom_server::core::{
    agent_secret_reveal, exec_key_models as km, exec_line_device as ld, secret_writes, switches,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const TOKEN: &str = "hkop_key-models";
const URL: &str = "https://llm.example.com/v1";
const ROW: &str = "select concat_ws('|', models::text, failed_code, ask_id is null) from exec_key_models where credential_id = $1::uuid";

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

struct Env {
    pool: PgPool,
    base: String,
    owner: String,
    other: String,
    bot: String,
    op: String,
    channel: String,
    line: String,
    secret: String,
}

async fn setup() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("key-models-{}", std::process::id()));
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
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let owner = one(p, HUMAN, &["km-owner"]).await;
    let other = one(p, HUMAN, &["km-other"]).await;
    let bot = one(p, AGENT, &["km-bot"]).await;
    let peer = one(p, AGENT, &["km-peer"]).await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'km', $2, now()) returning id::text",
        &[&owner, &hash_token(TOKEN)],
    )
    .await;
    for a in [&bot, &peer] {
        run(
            p,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[a, &owner],
        )
        .await;
        run(
            p,
            "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[a, &op, &owner],
        )
        .await;
    }
    let channel = one(
        p,
        "insert into channel(name, kind) values ('km', 'standard') returning id::text",
        &[],
    )
    .await;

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
            json!({"name": "km-key", "kind": "text", "value": "hunter2"}).to_string(),
        ))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 1))));
    req.extensions_mut().insert(Auth {
        account: Some(Account {
            id: owner.clone(),
            handle: "km-owner".into(),
            display_name: "km-owner".into(),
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
    let secret = one(p, "select id::text from secret where name = 'km-key'", &[]).await;
    run(
        p,
        "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&secret, &bot, &owner],
    )
    .await;
    run(
        p,
        "update secret set exec_entered = true where id = $1::uuid",
        &[&secret],
    )
    .await;
    let link = one(
        p,
        "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
         values ('km', 'https://llm.example.com/v1', $1::uuid, 'km-key', $2::uuid) returning id::text",
        &[&secret, &owner],
    )
    .await;
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, key_link_id) \
         values ('km', 'key', array['claude-code'], $1::uuid) returning id::text",
        &[&link],
    )
    .await;
    run(
        p,
        "insert into agent_exec_credential_set(agent_id) values ($1::uuid) on conflict do nothing",
        &[&bot],
    )
    .await;
    run(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, true, 0, 1, $3::uuid)",
        &[&bot, &line, &owner],
    )
    .await;
    run(
        p,
        "insert into switch_value (key, scope, value) values ('HARKROOM_RELAY_OTHERS', 'all', 'refuse')",
        &[],
    )
    .await;
    switches::reload(p).await.unwrap();

    km::enable();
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
    let base = format!("http://{}", common::serve(app.router).await);
    Some(Env {
        pool,
        base,
        owner,
        other,
        bot,
        op,
        channel,
        line,
        secret,
    })
}

impl Env {
    async fn call(&self, agent: &str, path: &str, body: Value) -> (u16, Value) {
        self.call_as(TOKEN, agent, path, body).await
    }

    async fn call_as(&self, token: &str, agent: &str, path: &str, body: Value) -> (u16, Value) {
        let bearer = format!("Bearer {token}");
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
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    /// 시킨 사람을 정한 임대(빈 글자면 모름). 토큰은 `tok`.
    async fn lease(&self, tok: &str, who: &str) -> String {
        let root = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.channel, &self.owner],
        )
        .await;
        one(
            &self.pool,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, principal_account_id, expires_at) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, nullif($6, '')::uuid, now() + interval '5 minutes') \
             returning id::text",
            &[tok, &self.bot, &self.op, &root, &self.channel, who],
        )
        .await
    }

    async fn credential(&self, lease: &str, tok: &str) -> (u16, Value) {
        self.call(
            &self.bot,
            "/agent/exec-combo/credential",
            json!({"leaseId": lease, "token": tok, "relayReady": true, "modelsReady": true}),
        )
        .await
    }

    /// 소유자가 시킨 새 턴 — (임대, 자격 답의 청함).
    async fn turn(&self, tok: &str) -> (String, Option<String>) {
        let lease = self.lease(tok, &self.owner).await;
        let (s, b) = self.credential(&lease, tok).await;
        assert_eq!((s, &b["kind"]), (200, &json!("key")), "{b}");
        (lease, b["modelsAsk"].as_str().map(str::to_owned))
    }

    async fn report(&self, lease: &str, tok: &str, ask: &str, got: Value) -> (u16, Value) {
        let mut body = json!({"leaseId": lease, "token": tok, "askId": ask});
        body.as_object_mut()
            .unwrap()
            .extend(got.as_object().unwrap().clone());
        self.call(&self.bot, km::REPORT_PATH, body).await
    }

    async fn row(&self) -> String {
        one(&self.pool, ROW, &[&self.line]).await
    }

    async fn next_day(&self) {
        run(
            &self.pool,
            "update exec_key_models set asked_day = asked_day - 1",
            &[],
        )
        .await;
    }

    async fn new_version(&self) {
        run(
            &self.pool,
            "insert into secret_version(secret_id, version, sealed, size_bytes) \
             select secret_id, max(version) + 1, max(sealed), 1 from secret_version where secret_id = $1::uuid group by secret_id",
            &[&self.secret],
        )
        .await;
    }

    async fn url(&self, url: &str) {
        run(
            &self.pool,
            "update exec_key_link set base_url = $2 where secret_id = $1::uuid",
            &[&self.secret, url],
        )
        .await;
    }
}

fn person(id: &str) -> Account {
    Account {
        id: id.to_owned(),
        handle: "h".into(),
        display_name: "H".into(),
        kind: "human".into(),
        is_admin: true,
        role: "admin".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

fn via(v: Via) -> Auth {
    Auth {
        via: Some(v),
        ..Auth::default()
    }
}

/// 겹친 두 턴 가운데 하나만 청함을 받고, 답이 없어도 그날은 다시 청하지 않는다.
#[tokio::test]
async fn overlapping_turns_ask_once_a_day() {
    let Some(e) = setup().await else { return };
    let (a, b) = (e.lease("a", &e.owner).await, e.lease("b", &e.owner).await);
    let (x, y) = tokio::join!(e.credential(&a, "a"), e.credential(&b, "b"));
    assert_eq!((x.0, y.0), (200, 200));
    let asked = [&x.1, &y.1]
        .iter()
        .filter(|v| v["modelsAsk"].is_string())
        .count();
    assert_eq!(asked, 1);
    assert_eq!(e.turn("c").await.1, None);
    e.next_day().await;
    let (lease, ask) = e.turn("d").await;
    let ask = ask.unwrap();
    // 못 받은 것도 그날 몫이다.
    let (_, r) = e
        .report(&lease, "d", &ask, json!({"failed": "timeout"}))
        .await;
    assert_eq!(r["saved"], true);
    assert_eq!(e.turn("e").await.1, None);
}

/// 키를 내주지 않는 턴·목록을 못 받는 옛 오퍼레이터·공급자 주소에는 청하지 않고, 그날 몫도 쓰지 않는다.
#[tokio::test]
async fn no_key_or_no_reader_means_no_ask() {
    let Some(e) = setup().await else { return };
    let l = e.lease("o", &e.other).await;
    assert_eq!(e.credential(&l, "o").await.0, 403);
    let l = e.lease("p", &e.owner).await;
    let (s, b) = e
        .call(
            &e.bot,
            "/agent/exec-combo/credential",
            json!({"leaseId": l, "token": "p", "relayReady": true}),
        )
        .await;
    assert!(s == 200 && b.get("modelsAsk").is_none(), "{s}");
    e.url("https://api.anthropic.com").await;
    assert_eq!(e.turn("q").await.1, None);
    assert_eq!(
        one(&e.pool, "select count(*)::text from exec_key_models", &[]).await,
        "0"
    );
    e.url(URL).await;
    assert!(e.turn("r").await.1.is_some());
}

/// 막기를 켜면 고르지 않은 기기는 키도, 모델 목록 요청도 받지 못하고 그날 몫도 쓰지 않는다.
#[tokio::test]
async fn an_unchosen_device_gets_neither_the_key_nor_the_ask() {
    let Some(e) = setup().await else { return };
    ld::enable();
    ld::enable_set();
    let elsewhere = one(
        &e.pool,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'km-b', $2, now()) returning id::text",
        &[&e.owner, &hash_token("hkop_key-models-b")],
    )
    .await;
    run(
        &e.pool,
        "insert into switch_value (key, scope, value) values ('HARKROOM_KEY_DEVICES', 'all', 'on')",
        &[],
    )
    .await;
    switches::reload(&e.pool).await.unwrap();
    let choose = async |device: &String| {
        ld::set(
            &e.pool,
            &e.owner,
            &e.bot,
            &e.line,
            std::slice::from_ref(device),
        )
        .await
        .unwrap();
    };

    choose(&elsewhere).await;
    let lease = e.lease("a", &e.owner).await;
    let (s, b) = e.credential(&lease, "a").await;
    assert_eq!(
        (s, &b["error"]["code"]),
        (403, &json!("combo_unusable")),
        "{b}"
    );
    let said = b.to_string();
    assert!(
        !said.contains("modelsAsk") && !said.contains("hunter2"),
        "{said}"
    );
    assert_eq!(
        one(&e.pool, "select count(*)::text from exec_key_models", &[]).await,
        "0"
    );

    // 같은 기기를 고르면 둘 다 받는다 — 막은 것은 기기뿐이다.
    choose(&e.op).await;
    assert!(e.turn("b").await.1.is_some());
}

/// 답은 청한 그 임대에서 한 번만 받고, 턴 도중 임대의 자격 칸이 바뀌어도 청한 키에 적는다.
#[tokio::test]
async fn a_report_lands_once_on_the_key_that_was_asked() {
    let Some(e) = setup().await else { return };
    let (lease, ask) = e.turn("a").await;
    let ask = ask.unwrap();
    let other = one(
        &e.pool,
        "with k as (insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
           values ('km2', $1, $2::uuid, 'km-key', $3::uuid) returning id) \
         insert into exec_credential(name, kind, harnesses, key_link_id) select 'km2', 'key', array['claude-code'], id from k returning id::text",
        &[URL, &e.secret, &e.owner],
    )
    .await;
    run(
        &e.pool,
        "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
        &[&lease, &other],
    )
    .await;
    let stranger = e.lease("z", &e.owner).await;
    let models = json!({"models": ["m-1", "m-2"], "credentialId": other});
    assert_eq!(
        e.report(&stranger, "z", &ask, models.clone()).await.1["saved"],
        false
    );
    assert_eq!(e.report(&lease, "wrong", &ask, models.clone()).await.0, 403);
    assert_eq!(
        e.report(&lease, "a", &ask, json!({"models": ["-p"]}))
            .await
            .0,
        400
    );
    assert_eq!(e.report(&lease, "a", &ask, models).await.1["saved"], true);
    assert_eq!(e.row().await, "[\"m-1\", \"m-2\"]|t");
    let again = e
        .report(&lease, "a", &ask, json!({"models": ["fake"]}))
        .await;
    assert_eq!(again.1["saved"], false);
    assert_eq!(e.row().await, "[\"m-1\", \"m-2\"]|t");
    assert_eq!(
        one(&e.pool, "select count(*)::text from exec_key_models", &[]).await,
        "1"
    );
}

/// 부르는 사이 키가 바뀌었으면 버린다 — 주소를 바꿨다가 되돌려도(키 판이 다르다) 같다.
#[tokio::test]
async fn a_key_edited_meanwhile_drops_the_list() {
    let Some(e) = setup().await else { return };
    let (lease, ask) = e.turn("a").await;
    e.url("https://other.example.com").await;
    let got = json!({"models": ["m-1"]});
    assert_eq!(
        e.report(&lease, "a", &ask.unwrap(), got.clone()).await.1["saved"],
        false
    );
    assert_eq!(e.row().await, "t");

    e.url(URL).await;
    e.next_day().await;
    let (lease, ask) = e.turn("b").await;
    e.url("https://other.example.com").await;
    e.new_version().await;
    e.url(URL).await;
    assert_eq!(
        e.report(&lease, "b", &ask.unwrap(), got).await.1["saved"],
        false
    );
    assert_eq!(e.row().await, "t");
}

/// 읽기·적기는 그 키 주인의 로그인 세션만. 목록을 준 주소가 저장된 주소와 달라지면 보이지 않는다.
#[tokio::test]
async fn only_the_owner_session_reads_and_saves() {
    let Some(e) = setup().await else { return };
    let (p, me, s) = (&e.pool, person(&e.owner), via(Via::Session));
    let body = json!({"baseUrl": URL, "models": ["m-1"]});
    for (who, auth) in [
        (person(&e.other), via(Via::Session)),
        (person(&e.owner), via(Via::Pat)),
    ] {
        assert!(matches!(
            km::read(p, &who, &auth, &e.line).await,
            Err(ComboError::Forbidden)
        ));
        assert!(matches!(
            km::save(p, &who, &auth, &e.line, &body).await,
            Err(ComboError::Forbidden)
        ));
    }
    let wrong = json!({"baseUrl": "https://other.example.com", "models": ["m-1"]});
    assert!(matches!(
        km::save(p, &me, &s, &e.line, &wrong).await,
        Err(ComboError::Invalid("baseUrl"))
    ));
    assert_eq!(
        km::read(p, &me, &s, &e.line).await.unwrap()["models"],
        json!([])
    );

    // 주인이 적으면 그날 턴에는 청하지 않는다.
    km::save(p, &me, &s, &e.line, &body).await.unwrap();
    let got = km::read(p, &me, &s, &e.line).await.unwrap();
    assert_eq!(
        (&got["models"], &got["custom"]),
        (&json!(["m-1"]), &json!(true))
    );
    assert!(got["fetchedAt"].is_string() && got["failed"].is_null());
    assert_eq!(e.turn("a").await.1, None);

    // 뒤에 못 받아도 받은 목록은 남는다.
    e.next_day().await;
    let (lease, ask) = e.turn("b").await;
    e.report(
        &lease,
        "b",
        &ask.unwrap(),
        json!({"failed": "unauthorized"}),
    )
    .await;
    let got = km::read(p, &me, &s, &e.line).await.unwrap();
    assert_eq!(
        (&got["models"], &got["failed"]),
        (&json!(["m-1"]), &json!("unauthorized"))
    );

    e.url("https://other.example.com").await;
    let got = km::read(p, &me, &s, &e.line).await.unwrap();
    assert!(got["models"] == json!([]) && got["fetchedAt"].is_null());

    // 공급자 주소의 키에는 적지 못한다.
    e.url("https://api.openai.com").await;
    let official = json!({"baseUrl": "https://api.openai.com", "models": ["m-1"]});
    assert!(km::save(p, &me, &s, &e.line, &official).await.is_err());
}
