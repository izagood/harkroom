//! 폰 기기 키(`core/session_device_key.rs`, migration 297)와 폰의 직접 연결을 실제 Postgres·실제 iroh 연결로. 쓰기는 좁은 역할로 돈다.
//!
//! - 사람의 살아 있는 로그인 세션, owner·admin 만 등록한다. 만료된 세션·멤버·에이전트(PAT)·오퍼레이터 토큰은 안 된다.
//! - 로그아웃·비밀번호 변경·기기 끊기·역할 내림이 서버 둘의 열린 연결을 바로 끊는다(주기 확인을 끈 채).
//! - 폰의 연결은 자기 세션만 나른다: 다른 세션의 토큰과 `/ws` 티켓, PAT, 오퍼레이터 토큰은 거절된다.
//! - 다시 로그인하면 새 키로 붙고 옛 키는 거절된다.
mod common;

use axum::body::Body;
use axum::http::{Method, Request};
use futures_util::StreamExt;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::events::{Hub, spawn_outbox_listener};
use harkroom_server::core::session_device_key::{
    self as phone, ALLOWED_SQL, SESSION_KEY_PRIVILEGES, SessionKeyState, signed_message,
};
use harkroom_server::core::{auth_light, auth_password, ws};
use harkroom_server::direct::{self, ALPN, CLOSE_REVOKED, Config, Entrance, Timing};
use http_body_util::BodyExt;
use iroh::endpoint::{Connection, ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

const KEY: &str = "/auth/device-key";
const PASSWORD: &str = "old-password";

struct Env {
    url: String,
    pool: PgPool,
    write: PgPool,
}

async fn env() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => sqlx::postgres::PgPoolOptions::new()
            .max_connections(3)
            .connect(&w)
            .await
            .unwrap(),
        Err(_) => pool.clone(),
    };
    let missing = harkroom_server::write::missing_in(&write, SESSION_KEY_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role missing {missing:?}");
    Some(Env { url, pool, write })
}

async fn person(pool: &PgPool, name: &str, role: &str) -> String {
    let hash = harkroom_server::password::hash_async(PASSWORD.into()).await;
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin, password_hash) \
         values ($1, $1, 'human', $1, $2, $2 in ('owner', 'admin'), $3) returning id::text",
    )
    .bind(name)
    .bind(role)
    .bind(hash)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn sign_in(pool: &PgPool, account: &str, token: &str, life: &str) {
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + $3::interval)")
        .bind(hash_token(token))
        .bind(account)
        .bind(life)
        .execute(pool)
        .await
        .unwrap();
}

struct Server {
    https: String,
    entrance: Entrance,
}

async fn server(db: &Env, n: u8) -> Server {
    let events = Hub::new();
    spawn_outbox_listener(db.pool.clone(), db.url.clone(), events.clone());
    let mut heard = events.subscribe();
    for _ in 0..50 {
        phone::announce(&db.write).await;
        let got = tokio::time::timeout(Duration::from_millis(200), heard.recv()).await;
        if got.is_ok() {
            break;
        }
    }
    let auth = || AuthPools {
        read: db.pool.clone(),
        write: Some(db.write.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::parse(None).unwrap());
    let state = SessionKeyState {
        write: db.write.clone(),
        trust: trust.clone(),
    };
    let light = auth_light::AuthLightState {
        read: db.pool.clone(),
        write: db.write.clone(),
        trust: trust.clone(),
    };
    let password = auth_password::AuthPasswordState {
        write: db.write.clone(),
        trust,
    };
    let sockets = ws::Core::new(
        db.pool.clone(),
        events.clone(),
        None,
        ws::Timing::from_env(),
    );
    let app = phone::routes(state, auth(), cors.clone())
        .router
        .merge(auth_light::routes(light, auth(), cors.clone()).router)
        .merge(auth_password::routes(password, auth(), cors.clone()).router)
        .merge(ws::router(sockets, auth(), cors))
        .route("/open", axum::routing::get(|| async { "open" }));
    let file = std::env::temp_dir().join(format!("hk-phone-it-{}-{n}", std::process::id()));
    std::fs::write(&file, hex::encode([n; 32])).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).unwrap();
    // 닫힌 포트 — 중계 없이 IP 로만 붙는다.
    let cfg = Config::parse(Some("http://127.0.0.1:9"), None, file.to_str())
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    let timing = Timing {
        recheck: Duration::from_secs(3600),
        ..Timing::default()
    };
    let entrance = direct::start(
        cfg,
        app.clone(),
        db.pool.clone(),
        db.write.clone(),
        events.subscribe(),
        timing,
    )
    .await
    .unwrap();
    Server {
        https: format!("http://{}", common::serve(app).await),
        entrance,
    }
}

async fn call(s: &Server, m: Method, path: &str, token: &str, body: Value) -> (u16, Value) {
    let auth = format!("Bearer {token}");
    let mut h = vec![("authorization", auth.as_str())];
    let body = if body.is_null() {
        String::new()
    } else {
        h.push(("content-type", "application/json"));
        body.to_string()
    };
    let (st, _, b) = common::send(&s.https, m, path, &h, &body).await;
    (st.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
}

async fn challenge(s: &Server, token: &str) -> (u16, Value) {
    let path = "/auth/device-key/challenge";
    call(s, Method::POST, path, token, Value::Null).await
}

fn proof(key: &SecretKey, account: &str, nonce: &str) -> Value {
    let public = key.public().to_string();
    let sig = key.sign(&signed_message(account, nonce, &public));
    json!({ "publicKey": public, "nonce": nonce, "signature": hex::encode(sig.to_bytes()) })
}

async fn register(s: &Server, token: &str, key: &SecretKey) -> (u16, Value) {
    let (st, c) = challenge(s, token).await;
    assert_eq!(st, 200, "{c}");
    let body = proof(
        key,
        c["accountId"].as_str().unwrap(),
        c["nonce"].as_str().unwrap(),
    );
    call(s, Method::PUT, KEY, token, body).await
}

/// 폰이 연 연결. 연결은 `Endpoint` 를 붙들지 않고, `Endpoint` 가 사라지면 연결도 끊긴다 — 쓰는 동안 함께 쥔다.
struct Dialed {
    conn: Connection,
    _endpoint: Endpoint,
}

impl std::ops::Deref for Dialed {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

async fn dial(key: &SecretKey, s: &Server) -> Result<Dialed, String> {
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key.clone())
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .bind()
        .await
        .unwrap();
    let mut to = EndpointAddr::new(s.entrance.endpoint.id());
    for b in s.entrance.endpoint.bound_sockets() {
        if b.is_ipv4() {
            to = to.with_ip_addr(([127, 0, 0, 1], b.port()).into());
        }
    }
    let conn = tokio::time::timeout(Duration::from_secs(10), ep.connect(to, ALPN))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(Dialed {
        conn,
        _endpoint: ep,
    })
}

/// 등록이 다른 서버의 허용 목록에 닿을 때까지 되풀이해 붙는다. 첫 요청이 답을 받아야 붙은 것이다.
async fn connect(key: &SecretKey, s: &Server) -> Dialed {
    for _ in 0..50 {
        if let Ok(c) = dial(key, s).await
            && let Ok((200, _)) = over(&c, "/open", &[]).await
        {
            return c;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("붙지 못했다");
}

/// 직접 연결로 GET 하나.
async fn over(
    c: &Connection,
    path: &str,
    headers: &[(&str, String)],
) -> Result<(u16, String), String> {
    let (send, recv) = c.open_bi().await.map_err(|e| e.to_string())?;
    let io = hyper_util::rt::TokioIo::new(tokio::io::join(recv, send));
    let (mut tx, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|e| e.to_string())?;
    tokio::spawn(conn);
    let mut req = Request::builder().uri(path).header("host", "x");
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let r = tokio::time::timeout(
        Duration::from_secs(10),
        tx.send_request(req.body(Body::empty()).unwrap()),
    )
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let st = r.status().as_u16();
    let b = r.into_body().collect().await.map_err(|e| e.to_string())?;
    Ok((st, String::from_utf8_lossy(&b.to_bytes()).into_owned()))
}

async fn as_(c: &Connection, token: &str) -> (u16, String) {
    let auth = [("authorization", format!("Bearer {token}"))];
    over(c, "/auth/me", &auth).await.unwrap()
}

/// 직접 연결로 `/ws` 를 열어 첫 프레임을 본다.
async fn socket(c: &Connection, ticket: &str) -> tokio_tungstenite::tungstenite::Message {
    let (send, recv) = c.open_bi().await.unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(
        format!("ws://x/ws?ticket={ticket}"),
        tokio::io::join(recv, send),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

async fn cut(c: &Connection) {
    match tokio::time::timeout(Duration::from_secs(8), c.closed())
        .await
        .expect("끊기지 않았다")
    {
        ConnectionError::ApplicationClosed(a) => assert_eq!(a.error_code, CLOSE_REVOKED.into()),
        e => panic!("다른 까닭으로 끊겼다: {e:?}"),
    }
}

async fn is_allowed(pool: &PgPool, key: &SecretKey) -> bool {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as(ALLOWED_SQL).fetch_all(pool).await.unwrap();
    rows.iter().any(|r| r.0 == key.public().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_live_owner_or_admin_session_registers() {
    let Some(db) = env().await else {
        return;
    };
    let s = server(&db, 61).await;
    let boss = person(&db.pool, "sk-boss", "admin").await;
    let member = person(&db.pool, "sk-member", "member").await;
    sign_in(&db.pool, &boss, "sk-boss-1", "1 day").await;
    sign_in(&db.pool, &boss, "sk-boss-old", "-1 minute").await;
    sign_in(&db.pool, &member, "sk-member-1", "1 day").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'box', $2) returning id::text",
    )
    .bind(&boss)
    .bind(hash_token("hkop_sk"))
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let agent: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ('sk-bot', 'sk-bot', 'agent') returning id::text",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    sqlx::query("insert into pat(account_id, token_hash, label) values ($1::uuid, $2, 'x')")
        .bind(&agent)
        .bind(hash_token("sk-pat"))
        .execute(&db.pool)
        .await
        .unwrap();

    for (token, want) in [
        ("sk-member-1", 403),
        ("sk-boss-old", 401),
        ("sk-pat", 403),
        ("hkop_sk", 401),
    ] {
        assert_eq!(challenge(&s, token).await.0, want, "{token}");
    }

    let key = SecretKey::from_bytes(&[71; 32]);
    let (st, b) = register(&s, "sk-boss-1", &key).await;
    assert_eq!(st, 200, "{b}");
    assert!(is_allowed(&db.pool, &key).await);

    // 값은 한 번만 쓴다. 남의 이름으로 한 서명도 안 된다.
    let (_, c) = challenge(&s, "sk-boss-1").await;
    let nonce = c["nonce"].as_str().unwrap();
    let wrong = proof(&key, &member, nonce);
    let right = proof(&key, &boss, nonce);
    for body in [wrong, right] {
        let (st, b) = call(&s, Method::PUT, KEY, "sk-boss-1", body).await;
        assert_eq!(
            (st, &b["error"]["code"]),
            (403, &json!("device_key_proof_failed"))
        );
    }

    // 다른 세션·오퍼레이터가 쥔 키는 받지 않는다.
    sign_in(&db.pool, &boss, "sk-boss-2", "1 day").await;
    assert_eq!(register(&s, "sk-boss-2", &key).await.0, 409);
    let held = SecretKey::from_bytes(&[72; 32]);
    sqlx::query("insert into operator_device_key(operator_id, public_key) values ($1::uuid, $2)")
        .bind(&op)
        .bind(held.public().to_string())
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(register(&s, "sk-boss-2", &held).await.0, 409);

    // 만료된 세션은 행이 남아도 받지 않는다.
    sqlx::query(
        "update session set expires_at = now() - interval '1 second' where token_hash = $1",
    )
    .bind(hash_token("sk-boss-1"))
    .execute(&db.pool)
    .await
    .unwrap();
    assert!(!is_allowed(&db.pool, &key).await);

    // 세션 해시는 감사에 남지 않는다.
    let leaked: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where target = $1 or detail::text like '%' || $1 || '%'",
    )
    .bind(hash_token("sk-boss-1"))
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(leaked, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_the_session_cuts_every_server() {
    let Some(db) = env().await else {
        return;
    };
    let (a, b) = (server(&db, 62).await, server(&db, 63).await);
    let me = person(&db.pool, "sk-cut", "owner").await;
    sign_in(&db.pool, &me, "sk-desk", "1 day").await;

    for (i, how) in ["logout", "password", "device", "role"]
        .into_iter()
        .enumerate()
    {
        let token = format!("sk-phone-{how}");
        sign_in(&db.pool, &me, &token, "1 day").await;
        let key = SecretKey::from_bytes(&[80 + i as u8; 32]);
        assert_eq!(register(&a, &token, &key).await.0, 200, "{how}");
        let (ca, cb) = (connect(&key, &a).await, connect(&key, &b).await);
        assert_eq!(as_(&ca, &token).await.0, 200, "{how}");
        match how {
            "logout" => {
                let (st, _) = call(&a, Method::POST, "/auth/logout", &token, Value::Null).await;
                assert_eq!(st, 204);
            }
            "password" => {
                let body = json!({ "currentPassword": PASSWORD, "newPassword": "new-password" });
                let (st, _) = call(&a, Method::POST, "/auth/password", "sk-desk", body).await;
                assert_eq!(st, 204);
            }
            "device" => {
                let (_, l) = call(&a, Method::GET, "/auth/devices", "sk-desk", Value::Null).await;
                let l = l["devices"].as_array().unwrap().clone();
                assert_eq!(l.len(), 1, "{l:?}");
                assert_eq!(l[0]["current"], false);
                let path = format!("/auth/devices/{}", l[0]["id"].as_str().unwrap());
                // 남의 기기는 없는 것과 같다.
                let other = person(&db.pool, "sk-other", "owner").await;
                sign_in(&db.pool, &other, "sk-other-1", "1 day").await;
                let theirs = call(&a, Method::DELETE, &path, "sk-other-1", Value::Null).await;
                assert_eq!(theirs.0, 404);
                let mine = call(&a, Method::DELETE, &path, "sk-desk", Value::Null).await;
                assert_eq!(mine.0, 204);
                assert_eq!(call(&a, Method::GET, KEY, &token, Value::Null).await.0, 401);
            }
            _ => {
                sqlx::query(
                    "update account set role = 'member', is_admin = false where id = $1::uuid",
                )
                .bind(&me)
                .execute(&db.pool)
                .await
                .unwrap();
                let ev = json!({ "type": "grant.changed", "accountId": me, "audience": "all" });
                let mut w = db.write.acquire().await.unwrap();
                harkroom_server::write::emit_event(&mut w, &ev)
                    .await
                    .unwrap();
            }
        }
        cut(&ca).await;
        cut(&cb).await;
        assert!(!is_allowed(&db.pool, &key).await, "{how}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_connection_carries_only_its_own_session() {
    let Some(db) = env().await else {
        return;
    };
    let s = server(&db, 64).await;
    let me = person(&db.pool, "sk-own", "owner").await;
    sign_in(&db.pool, &me, "sk-own-a", "1 day").await;
    sign_in(&db.pool, &me, "sk-own-b", "1 day").await;
    let key = SecretKey::from_bytes(&[91; 32]);
    assert_eq!(register(&s, "sk-own-a", &key).await.0, 200);
    let c = connect(&key, &s).await;

    assert_eq!(as_(&c, "sk-own-a").await.0, 200);
    // 다른 세션·PAT·오퍼레이터 토큰은 모두 같은 403 이다 — 표를 보기 전에 견준다.
    for token in ["sk-own-b", "some-pat", "hkop_any"] {
        let (st, b) = as_(&c, token).await;
        assert_eq!(st, 403, "{token}");
        assert!(b.contains("direct_session_mismatch"), "{b}");
    }
    // 머리를 둘 실어도, Bearer 가 아니어도 안 된다.
    let two = [
        ("authorization", "Bearer sk-own-a".to_owned()),
        ("authorization", "Bearer sk-own-b".to_owned()),
    ];
    assert_eq!(over(&c, "/auth/me", &two).await.unwrap().0, 403);
    let basic = [("authorization", "Basic eA==".to_owned())];
    assert_eq!(over(&c, "/auth/me", &basic).await.unwrap().0, 403);

    // 티켓은 `Authorization` 없이 온다.
    let mut tickets = vec![];
    for token in ["sk-own-a", "sk-own-b"] {
        let (st, t) = call(&s, Method::POST, "/ws-ticket", token, Value::Null).await;
        assert_eq!(st, 200);
        tickets.push(t["ticket"].as_str().unwrap().to_owned());
    }
    assert!(socket(&c, &tickets[0]).await.is_text());
    match socket(&c, &tickets[1]).await {
        tokio_tungstenite::tungstenite::Message::Close(Some(f)) => {
            assert_eq!(u16::from(f.code), 4403);
            assert_eq!(f.reason.as_str(), "direct_session_mismatch");
        }
        m => panic!("다른 세션의 티켓이 통했다: {m:?}"),
    }

    // 다시 로그인: 새 키로 붙고 옛 키는 거절된다.
    let (st, _) = call(&s, Method::POST, "/auth/logout", "sk-own-a", Value::Null).await;
    assert_eq!(st, 204);
    cut(&c).await;
    let fresh = SecretKey::from_bytes(&[92; 32]);
    assert_eq!(register(&s, "sk-own-b", &fresh).await.0, 200);
    let c = connect(&fresh, &s).await;
    assert_eq!(as_(&c, "sk-own-b").await.0, 200);
    if let Ok(old) = dial(&key, &s).await {
        cut(&old).await;
    }

    // 감사에는 폰으로 남는다.
    let marks: Vec<(String, Option<String>)> = sqlx::query_as(
        "select action, target from audit_log where action like 'phone.direct.%' order by id",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert!(marks.iter().any(|m| m.0 == "phone.direct.connected"));
    assert!(
        marks
            .iter()
            .all(|m| m.1.as_deref() != Some(&hash_token("sk-own-a")))
    );
}
