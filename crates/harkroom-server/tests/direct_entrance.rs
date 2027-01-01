//! 직접 연결 입구(`direct.rs`)를 실제 iroh 연결과 실제 Postgres 로. 중계가 필요한 시험은 이 기계 안에 중계 서버를 띄운다.
//!
//! - 등록된 기기의 요청이 같은 라우터에 닿고, 감사에 기기·경로가 남는다. 등록 안 된 기기는 붙지 못한다.
//! - 토큰 검사는 그대로다. 로그인 길은 닫혀 있다.
//! - 서버가 둘일 때 한쪽에서 폐기하면 **양쪽** 연결이 끊긴다(주기 확인을 끈 채).
//! - 역할 내림(`grant.changed`)도 바로 끊는다. 알림이 없어도 주기 확인이 따라간다.
//! - 직접 경로가 죽어 중계만 남으면 서버가 끊는다. 중계로만 붙은 기기의 요청에는 답하지 않는다.
//! - 등록 안 된 기기가 중계로 오면 악수 전에 버려져 아무 답도 받지 못한다.
//! - 중계가 둘이면 하나가 죽어도 붙고, 중계 하나만 아는 옛 오퍼레이터도 서버가 있는 중계로 온다.
//! - 같은 키로 새 서버가 떠도 옛 서버의 연결은 살고, 새 연결은 새 서버로 간다.
mod common;

use axum::body::Body;
use axum::http::Request;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::events::{Hub, spawn_outbox_listener};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::direct::{
    self, ALPN, CLOSE_NO_DIRECT, CLOSE_RELAYED, CLOSE_REVOKED, Config, Entrance, Timing,
};
use http_body_util::BodyExt;
use iroh::endpoint::{Connection, ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use serde_json::Value;
use sqlx::PgPool;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

const NEVER: Duration = Duration::from_secs(3600);

/// 주기 확인만 바꾸고 나머지는 운영 기본값.
fn every(recheck: Duration) -> Timing {
    Timing {
        recheck,
        ..Timing::default()
    }
}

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
        // 시험용 쓰기 역할은 연결이 12개까지다(`db-test-runner.sh`). 풀이 그보다 크면 한꺼번에 쓸 때 멈춘다.
        Ok(w) => sqlx::postgres::PgPoolOptions::new()
            .max_connections(6)
            .connect(&w)
            .await
            .unwrap(),
        Err(_) => pool.clone(),
    };
    Some(Env { url, pool, write })
}

async fn seed(pool: &PgPool, name: &str) -> (String, String) {
    let owner: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'admin', true) returning id::text",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap();
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'box', $2) returning id::text",
    )
    .bind(&owner)
    .bind(hash_token(&format!("hkop_{name}")))
    .fetch_one(pool)
    .await
    .unwrap();
    (owner, op)
}

async fn allow(pool: &PgPool, op: &str, key: &SecretKey) {
    sqlx::query("insert into operator_device_key(operator_id, public_key) values ($1::uuid, $2)")
        .bind(op)
        .bind(key.public().to_string())
        .execute(pool)
        .await
        .unwrap();
}

struct Server {
    entrance: Entrance,
    https: String,
}

/// 닫힌 포트 — 중계 없이 IP 로만 붙는 시험에 준다.
const NO_RELAY: &str = "http://127.0.0.1:9";

async fn server(db: &Env, n: u8, recheck: Duration) -> Server {
    server_with(db, n, "one", NO_RELAY, every(recheck)).await
}

/// 이벤트를 듣기 시작할 때까지 기다린다. 그 전에 낸 이벤트는 사라진다(운영에서는 주기 확인이 메운다).
async fn heard(db: &Env, events: &Hub) {
    let mut rx = events.subscribe();
    let ev = serde_json::json!({ "type": "grant.changed", "accountId": "00000000-0000-0000-0000-000000000000", "audience": "all" });
    for _ in 0..50 {
        let mut w = db.write.acquire().await.unwrap();
        harkroom_server::write::emit_event(&mut w, &ev)
            .await
            .unwrap();
        drop(w);
        if tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_ok()
        {
            return;
        }
    }
    panic!("이벤트를 듣지 못한다");
}

/// `n` 은 비밀 키, `name` 은 `/which` 가 답하는 이름이다(같은 키의 서버 둘을 가른다).
async fn server_with(db: &Env, n: u8, name: &'static str, relay: &str, timing: Timing) -> Server {
    server_on(db, n, name, relay, None, timing).await
}

/// 앱이 부르는 에이전트 라우트.
fn agent_routes(db: &Env) -> axum::Router {
    use harkroom_server::core::{agent_create, agent_delete};
    let auth = || AuthPools {
        read: db.pool.clone(),
        write: Some(db.pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let trust = Arc::new(harkroom_server::trust_proxy::parse(None).unwrap());
    let create = agent_create::AgentCreateState {
        pool: db.pool.clone(),
        write: Some(db.pool.clone()),
        patch_write: Some(db.pool.clone()),
        patch_rename: false,
        patch_disable: true,
        patch_codex_sandbox: false,
        trust: trust.clone(),
    };
    let delete = agent_delete::AgentDeleteState {
        write: db.pool.clone(),
        storage: harkroom_server::core::attachment_store::LocalStorage::new(std::env::temp_dir())
            .unwrap(),
        trust,
    };
    agent_create::routes(create, auth(), cors.clone())
        .router
        .merge(agent_delete::routes(delete, auth(), cors).router)
}

async fn server_on(
    db: &Env,
    n: u8,
    name: &'static str,
    relay: &str,
    extra: Option<&str>,
    timing: Timing,
) -> Server {
    let events = Hub::new();
    spawn_outbox_listener(db.pool.clone(), db.url.clone(), events.clone());
    heard(db, &events).await;
    let core = OperatorCore::new(
        db.pool.clone(),
        db.write.clone(),
        Arc::new(harkroom_server::trust_proxy::parse(Some("1")).unwrap()),
        events.clone(),
        OperatorHub::new(),
        OpTiming::default(),
    );
    let app = router(
        core,
        AuthPools {
            read: db.pool.clone(),
            write: Some(db.write.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    )
    .route("/which", axum::routing::get(move || async move { name }))
    .merge(agent_routes(db));
    let path = std::env::temp_dir().join(format!("hk-direct-it-{}-{n}-{name}", std::process::id()));
    std::fs::write(&path, hex::encode([n; 32])).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
    let cfg = Config::parse(Some(relay), extra, path.to_str())
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_file(&path);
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
        entrance,
        https: format!("http://{}", common::serve(app).await),
    }
}

fn addr(s: &Server) -> EndpointAddr {
    let mut a = EndpointAddr::new(s.entrance.endpoint.id());
    for b in s.entrance.endpoint.bound_sockets() {
        if b.is_ipv4() {
            a = a.with_ip_addr(([127, 0, 0, 1], b.port()).into());
        }
    }
    a
}

async fn device(key: &SecretKey) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key.clone())
        // 이 기계의 다른 주소로 길이 옮겨 가지 않게 묶는다 — 감사에 남는 주소가 늘 127.0.0.1 이다.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .bind()
        .await
        .unwrap()
}

async fn connect(ep: &Endpoint, s: &Server) -> Connection {
    tokio::time::timeout(Duration::from_secs(10), ep.connect(addr(s), ALPN))
        .await
        .expect("붙는 데 너무 오래 걸린다")
        .unwrap()
}

async fn request(c: &Connection, token: &str, method: &str, path: &str) -> (u16, String) {
    try_request(c, token, method, path).await.unwrap()
}

/// 요청은 보냈으나 응답을 다 받기 전에 연결이 끊기면 `Err`.
async fn try_request(
    c: &Connection,
    token: &str,
    method: &str,
    path: &str,
) -> hyper::Result<(u16, String)> {
    request_as(c, &format!("hkop_{token}"), method, path, "").await
}

/// 토큰을 그대로 싣고, `body` 가 있으면 JSON 으로 보낸다.
async fn request_as(
    c: &Connection,
    token: &str,
    method: &str,
    path: &str,
    body: &'static str,
) -> hyper::Result<(u16, String)> {
    let (send, recv) = c.open_bi().await.unwrap();
    let io = hyper_util::rt::TokioIo::new(tokio::io::join(recv, send));
    let (mut tx, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(conn);
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "x")
        .header("authorization", format!("Bearer {token}"))
        .header("x-forwarded-for", "203.0.113.9")
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(10), tx.send_request(req))
        .await
        .unwrap()?;
    let status = r.status().as_u16();
    let b = r.into_body().collect().await?.to_bytes();
    Ok((status, String::from_utf8_lossy(&b).into_owned()))
}

async fn closed_with(c: &Connection, code: u32) {
    let e = tokio::time::timeout(Duration::from_secs(8), c.closed())
        .await
        .expect("끊기지 않았다");
    match e {
        ConnectionError::ApplicationClosed(a) => assert_eq!(a.error_code, code.into()),
        e => panic!("다른 까닭으로 끊겼다: {e:?}"),
    }
}

async fn audit(
    pool: &PgPool,
    op: &str,
    action: &str,
) -> Vec<(Option<String>, Option<String>, Value)> {
    let rows: Vec<(Option<String>, Option<String>, String)> = sqlx::query_as(
        "select target, ip, detail::text from audit_log where action = $1 and target = $2 order by id",
    )
    .bind(action)
    .bind(op)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(t, i, d)| (t, i, serde_json::from_str(&d).unwrap()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn registered_device_reaches_the_same_router_and_revoke_cuts_every_server() {
    let Some(db) = env().await else {
        return;
    };
    let (_, op) = seed(&db.pool, "de-boss").await;
    let key = SecretKey::from_bytes(&[41; 32]);
    allow(&db.pool, &op, &key).await;
    let (a, b) = (server(&db, 1, NEVER).await, server(&db, 2, NEVER).await);

    let ep = device(&key).await;
    let (ca, cb) = (connect(&ep, &a).await, connect(&ep, &b).await);
    let (s, body) = request(&ca, "de-boss", "GET", "/operators/self").await;
    assert_eq!(s, 200, "{body}");
    assert!(body.contains(&op));
    let (s, body) = request(&ca, "de-boss", "POST", "/auth/login").await;
    assert_eq!(s, 403);
    assert!(body.contains("direct_not_allowed"));
    assert_eq!(
        request(&cb, "de-boss", "GET", "/operators/self").await.0,
        200
    );

    // 등록 안 된 기기.
    let stranger = device(&SecretKey::from_bytes(&[42; 32])).await;
    let tried = stranger.connect(addr(&a), ALPN);
    if let Ok(Ok(c)) = tokio::time::timeout(Duration::from_secs(10), tried).await {
        closed_with(&c, CLOSE_REVOKED).await;
    }

    // 한쪽 서버에, 직접 연결로 폐기를 보낸다 — 두 서버의 연결이 모두 끊긴다.
    // 폐기는 응답을 기다려 주지 않고 끊는다 — 끊기가 응답보다 먼저 닿을 수 있다. 폐기가 됐는지는 아래의 닫기 코드와 감사가 본다.
    if let Ok((s, _)) = try_request(&ca, "de-boss", "DELETE", "/operators/self/device-key").await {
        assert_eq!(s, 204);
    }
    closed_with(&ca, CLOSE_REVOKED).await;
    closed_with(&cb, CLOSE_REVOKED).await;

    let gone = audit(&db.pool, &op, "operator.device_key.revoked").await;
    assert_eq!(
        gone[0].1.as_deref(),
        Some("127.0.0.1"),
        "지어낸 주소가 남았다"
    );
    assert_eq!(gone[0].2["via"], "iroh");
    assert_eq!(gone[0].2["deviceOperatorId"], op.as_str());
    assert_eq!(
        audit(&db.pool, &op, "operator.direct.connected")
            .await
            .len(),
        2
    );
    let mut left = vec![];
    for _ in 0..50 {
        left = audit(&db.pool, &op, "operator.direct.disconnected").await;
        if left.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(left.len(), 2);
    for (target, _, d) in &left {
        assert_eq!(target.as_deref(), Some(op.as_str()));
        assert_eq!(d["relayBytes"], 0);
        assert!(d["directBytes"].as_u64().unwrap() > 0);
    }
    // https 입구는 그대로 산다.
    let auth = "Bearer hkop_de-boss".to_owned();
    let (s, _, _) = common::send(
        &a.https,
        axum::http::Method::GET,
        "/operators/self",
        &[("authorization", &auth)],
        "",
    )
    .await;
    assert_eq!(s, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn periodic_recheck_follows_a_role_drop() {
    let Some(db) = env().await else {
        return;
    };
    let (owner, op) = seed(&db.pool, "de-drop").await;
    let key = SecretKey::from_bytes(&[43; 32]);
    allow(&db.pool, &op, &key).await;
    let s = server(&db, 3, Duration::from_millis(500)).await;
    let ep = device(&key).await;
    let c = connect(&ep, &s).await;
    assert_eq!(
        request(&c, "de-drop", "GET", "/operators/self").await.0,
        200
    );
    sqlx::query("update account set disabled_at = now() where id = $1::uuid")
        .bind(&owner)
        .execute(&db.pool)
        .await
        .unwrap();
    closed_with(&c, CLOSE_REVOKED).await;
}

async fn relay() -> (iroh_relay::server::Server, String) {
    let mut cfg = iroh_relay::server::ServerConfig::default();
    cfg.relay = Some(iroh_relay::server::RelayConfig::new(([127, 0, 0, 1], 0)));
    let s = iroh_relay::server::Server::spawn(cfg).await.unwrap();
    let url = format!("http://{}", s.http_addr().unwrap());
    (s, url)
}

fn via(s: &Server, relay: &str) -> EndpointAddr {
    EndpointAddr::new(s.entrance.endpoint.id()).with_relay_url(relay.parse().unwrap())
}

async fn online(s: &Server) {
    tokio::time::timeout(Duration::from_secs(10), s.entrance.endpoint.online())
        .await
        .expect("서버가 중계에 붙지 못했다");
}

fn relayed(key: &SecretKey, relay: &str) -> iroh::endpoint::Builder {
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::custom([relay.parse().unwrap()]))
        .secret_key(key.clone())
}

async fn dial(ep: &Endpoint, to: EndpointAddr) -> Connection {
    tokio::time::timeout(Duration::from_secs(10), ep.connect(to, ALPN))
        .await
        .expect("붙는 데 너무 오래 걸린다")
        .unwrap()
}

/// 직접 경로가 설 때까지 기다린다.
async fn until_direct(c: &Connection) {
    for _ in 0..100 {
        if direct::direct_addr(c).is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("직접 경로가 서지 않았다");
}

/// 서버가 직접 경로를 고르기 전이면 503 이다 — 잠깐 되풀이한다.
async fn which(c: &Connection, token: &str) -> String {
    for _ in 0..50 {
        let (s, b) = request(c, token, "GET", "/which").await;
        if s == 200 {
            return b;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("답을 받지 못했다");
}

/// `[::1]` 로 온 UDP 를 `127.0.0.1` 의 서버로 나르는 다리. 끊으면(task 를 멈추면) 그 길이 죽는다.
async fn udp_bridge(
    to: std::net::SocketAddr,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let front = tokio::net::UdpSocket::bind("[::1]:0").await.unwrap();
    let back = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = front.local_addr().unwrap();
    let h = tokio::spawn(async move {
        let (mut a, mut b) = (vec![0u8; 65536], vec![0u8; 65536]);
        let mut client = None;
        loop {
            tokio::select! {
                Ok((n, from)) = front.recv_from(&mut a) => {
                    client = Some(from);
                    let _ = back.send_to(&a[..n], to).await;
                }
                Ok((n, _)) = back.recv_from(&mut b) => {
                    if let Some(c) = client { let _ = front.send_to(&b[..n], c).await; }
                }
            }
        }
    });
    (at, h)
}

#[tokio::test(flavor = "multi_thread")]
async fn role_drop_event_cuts_without_the_periodic_recheck() {
    let Some(db) = env().await else {
        return;
    };
    let (owner, op) = seed(&db.pool, "de-role").await;
    let key = SecretKey::from_bytes(&[44; 32]);
    allow(&db.pool, &op, &key).await;
    let s = server(&db, 4, NEVER).await;
    let ep = device(&key).await;
    let c = connect(&ep, &s).await;
    assert_eq!(which(&c, "de-role").await, "one");
    // 역할 라우트가 하는 일 그대로: 역할을 내리고 `grant.changed` 만 낸다.
    sqlx::query("update account set role = 'member', is_admin = false where id = $1::uuid")
        .bind(&owner)
        .execute(&db.pool)
        .await
        .unwrap();
    let ev = serde_json::json!({ "type": "grant.changed", "accountId": owner, "audience": "all" });
    let mut w = db.write.acquire().await.unwrap();
    harkroom_server::write::emit_event(&mut w, &ev)
        .await
        .unwrap();
    closed_with(&c, CLOSE_REVOKED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn server_cuts_when_only_the_relay_is_left() {
    // 경로의 유휴 한계만 줄인다(기본 15초) — 침묵을 재는 것보다 먼저 길이 버려진다.
    let timing = Timing {
        path: (Duration::from_secs(4), Duration::from_secs(1)),
        ..every(NEVER)
    };
    cut_after_the_wire_dies(
        "de-relay",
        45,
        timing,
        Some(CLOSE_RELAYED),
        "left_direct_path",
    )
    .await;
}

/// 길이 버려지기 전에 침묵을 보고 닫는다 — 보내던 답이 중계로 다시 나갈 틈이 없다.
#[tokio::test(flavor = "multi_thread")]
async fn server_cuts_a_silent_direct_path_before_it_is_abandoned() {
    let timing = Timing {
        cut_after: Duration::from_secs(5),
        ..every(NEVER)
    };
    let took = cut_after_the_wire_dies("de-silent", 90, timing, None, "silent").await;
    // iroh 가 길을 버리고 중계로 다시 보내는 것은 15초부터다.
    assert!(took < Duration::from_secs(10), "{took:?}");
}

/// 다리를 끊고 서버가 `why` 로 닫을 때까지 걸린 시간. `code` 는 기기가 들어야 할 닫음 번호다 —
/// 죽은 직접 길로 나간 닫음은 기기에 닿지 않으므로, 그때는 비우고 서버 쪽만 본다.
async fn cut_after_the_wire_dies(
    name: &str,
    seed_key: u8,
    timing: Timing,
    code: Option<u32>,
    why: &str,
) -> Duration {
    let Some(db) = env().await else {
        return Duration::ZERO;
    };
    let (_, op) = seed(&db.pool, name).await;
    let key = SecretKey::from_bytes(&[seed_key; 32]);
    allow(&db.pool, &op, &key).await;
    let (_relay, url) = relay().await;
    // 서버는 IPv4 에만, 기기는 `[::1]` 에만 묶는다. 둘 다 IPv6 에 닿으면 iroh 가 다리를 거치지 않는 직접 길을
    // 따로 열고(기기가 알린 `[::1]` 주소를 서버가 두드린다), 다리를 끊어도 그 길이 살아 서버가 끊지 않는 게 맞다.
    let timing = Timing {
        bind: Some(([127, 0, 0, 1], 0).into()),
        ..timing
    };
    let s = server_with(&db, 5, "one", &url, timing).await;
    online(&s).await;
    let port = s
        .entrance
        .endpoint
        .bound_sockets()
        .into_iter()
        .find(|a| a.is_ipv4())
        .expect("IPv4 소켓이 없다")
        .port();
    let (at, bridge) = udp_bridge(([127, 0, 0, 1], port).into()).await;
    // 첫 악수에서 중계가 이겨도 나중에 다리로 직접 길을 열게, 서버가 다리 주소를 자기 주소로 알린다.
    s.entrance.endpoint.add_external_addr(at).await;
    // 기기는 `[::1]` 에만 묶여 다리 말고는 IP 길이 없다.
    let ep = relayed(&key, &url)
        .clear_ip_transports()
        .bind_addr("[::1]:0")
        .unwrap()
        .bind()
        .await
        .unwrap();
    let c = dial(&ep, via(&s, &url).with_ip_addr(at)).await;
    until_direct(&c).await;
    assert_eq!(direct::direct_addr(&c), Some(at), "다리를 거치지 않았다");
    assert_eq!(which(&c, name).await, "one");

    let cut = std::time::Instant::now();
    bridge.abort();
    let mut left = vec![];
    while left.is_empty() && cut.elapsed() < Duration::from_secs(40) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        left = audit(&db.pool, &op, "operator.direct.disconnected").await;
    }
    let took = cut.elapsed();
    assert!(!left.is_empty(), "중계만 남았는데 끊기지 않았다");
    eprintln!("cut after {took:?} {}", left[0].2);
    assert_eq!(left[0].2["reason"], why);
    let left_to = (why == "left_direct_path").then_some("relay");
    assert_eq!(left[0].2["leftTo"].as_str(), left_to);
    assert_eq!(left[0].2["emptyPathRecovered"], 0);
    assert!(left[0].2["relayBytes"].as_u64().unwrap() > 0);
    if let Some(code) = code {
        match tokio::time::timeout(Duration::from_secs(5), c.closed()).await {
            Ok(ConnectionError::ApplicationClosed(a)) => assert_eq!(a.error_code, code.into()),
            e => panic!("다른 까닭으로 끊겼다: {e:?}"),
        }
    }
    took
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_only_device_gets_no_answer_and_a_stranger_gets_no_handshake() {
    let Some(db) = env().await else {
        return;
    };
    let (_, op) = seed(&db.pool, "de-only").await;
    let key = SecretKey::from_bytes(&[46; 32]);
    allow(&db.pool, &op, &key).await;
    let (_relay, url) = relay().await;
    // 직접 경로를 기다리는 시한만 줄인다(기본 30초).
    let timing = Timing {
        direct_wait: Duration::from_secs(3),
        ..every(NEVER)
    };
    let s = server_with(&db, 6, "one", &url, timing).await;
    online(&s).await;

    // 등록 안 된 기기: 거절 답도 오지 않는다.
    let stranger = relayed(&SecretKey::from_bytes(&[47; 32]), &url)
        .clear_ip_transports()
        .bind()
        .await
        .unwrap();
    // 중계에 붙은 뒤부터 잰다 — 느린 기계에서 닿지도 못한 채 「답이 없다」로 지나가지 않게.
    tokio::time::timeout(Duration::from_secs(10), stranger.online())
        .await
        .expect("낯선 기기가 중계에 붙지 못했다");
    let tried = stranger.connect(via(&s, &url), ALPN);
    let r = tokio::time::timeout(Duration::from_secs(2), tried).await;
    assert!(r.is_err(), "등록 안 된 기기가 답을 받았다: {r:?}");

    // 같은 길로 등록된 기기는 악수까지 된다 — 위가 길이 막혀서 그런 것이 아니다. 그래도 요청은 받지 않는다.
    let ep = relayed(&key, &url)
        .clear_ip_transports()
        .bind()
        .await
        .unwrap();
    let c = dial(&ep, via(&s, &url)).await;
    let (mut send, mut recv) = c.open_bi().await.unwrap();
    send.write_all(b"GET /which HTTP/1.1\r\nhost: x\r\n\r\n")
        .await
        .unwrap();
    let mut buf = [0u8; 1];
    let got = tokio::time::timeout(Duration::from_secs(40), recv.read(&mut buf))
        .await
        .expect("끊기지 않았다");
    assert!(got.is_err(), "중계로만 붙은 기기가 답을 받았다: {got:?}");
    closed_with(&c, CLOSE_NO_DIRECT).await;
    assert!(
        audit(&db.pool, &op, "operator.direct.connected")
            .await
            .is_empty()
    );
}

/// 첫 중계가 죽어 있으면 서버는 둘째 중계에 붙고, `relayUrl` 하나만 읽는 옛 오퍼레이터에게 그 중계를 알려 준다.
#[tokio::test(flavor = "multi_thread")]
async fn a_dead_first_relay_does_not_strand_old_or_new_operators() {
    let Some(db) = env().await else {
        return;
    };
    // 허용 목록은 서버가 뜰 때 읽는다 — 기기를 먼저 등록한다.
    let mut devices = vec![];
    for (n, name) in [(49, "de-old"), (50, "de-new")] {
        let (_, op) = seed(&db.pool, name).await;
        let key = SecretKey::from_bytes(&[n; 32]);
        allow(&db.pool, &op, &key).await;
        devices.push((name, op, key));
    }
    let (_relay, live) = relay().await;
    let s = server_on(&db, 9, "one", NO_RELAY, Some(&live), every(NEVER)).await;
    online(&s).await;
    let view = s.entrance.info.view();
    let all: Vec<&str> = view["relayUrls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(all.len(), 2);
    assert_eq!(view["relayUrl"], all[0]);
    assert_eq!(all[0].trim_end_matches('/'), live);

    // 옛 오퍼레이터는 `relayUrl` 만, 새 오퍼레이터는 `relayUrls` 를 모두 쓴다.
    for ((name, op, key), relays) in devices.into_iter().zip([&all[..1], &all[..]]) {
        let urls: Vec<iroh::RelayUrl> = relays.iter().map(|r| r.parse().unwrap()).collect();
        let ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::custom(urls.clone()))
            .secret_key(key)
            .bind()
            .await
            .unwrap();
        let to = urls
            .into_iter()
            .fold(EndpointAddr::new(s.entrance.endpoint.id()), |a, r| {
                a.with_relay_url(r)
            });
        let c = dial(&ep, to).await;
        until_direct(&c).await;
        assert_eq!(which(&c, name).await, "one");

        // 진단은 유무와 개수뿐이다.
        let detail = &audit(&db.pool, &op, "operator.direct.connected").await[0].2;
        let net = &detail["net"];
        assert!(net["publicV4"].is_boolean(), "{detail}");
        assert_eq!(net["relays"].as_array().unwrap().len(), 2);
        assert!(net["candidates"]["v4Private"].is_u64());
        assert!(!net.to_string().contains("127.0.0.1"), "{detail}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_server_with_the_same_key_takes_new_connections_only() {
    let Some(db) = env().await else {
        return;
    };
    let (_, op) = seed(&db.pool, "de-roll").await;
    let key = SecretKey::from_bytes(&[48; 32]);
    allow(&db.pool, &op, &key).await;
    let (_relay, url) = relay().await;
    // 유휴 한계를 줄인다(기본 15초, 신호 5초) — 아래에서 그보다 오래 기다린다.
    let idle = Duration::from_secs(4);
    let timing = Timing {
        idle,
        keep_alive: Duration::from_secs(1),
        path: (idle, Duration::from_secs(1)),
        ..every(NEVER)
    };
    let old = server_with(&db, 7, "old", &url, timing.clone()).await;
    online(&old).await;
    // 실제 쓰임과 같게 중계 주소만 준다 — 직접 경로는 중계에서 만나 연다.
    let ep = relayed(&key, &url).bind().await.unwrap();
    let c = dial(&ep, via(&old, &url)).await;
    until_direct(&c).await;
    assert_eq!(which(&c, "de-roll").await, "old");

    let new = server_with(&db, 7, "new", &url, timing).await;
    online(&new).await;
    let ep2 = relayed(&key, &url).bind().await.unwrap();
    let c2 = dial(&ep2, via(&new, &url)).await;
    until_direct(&c2).await;
    assert_eq!(which(&c2, "de-roll").await, "new");
    // 옛 연결은 유휴 한계를 넘겨도 산다.
    tokio::time::sleep(idle + Duration::from_secs(2)).await;
    assert_eq!(which(&c, "de-roll").await, "old");

    // 옛 서버가 내려가면 그 연결만 끊기고, 다시 붙으면 새 서버다.
    old.entrance.close().await;
    tokio::time::timeout(Duration::from_secs(20), c.closed())
        .await
        .expect("옛 서버가 내려갔는데 연결이 남았다");
    assert_eq!(which(&c2, "de-roll").await, "new");
}

/// 직접 길이 둘이면 iroh 가 하나만 남기고 닫는다. 남은 길도 직접이니 끊지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn moving_between_direct_paths_keeps_the_connection() {
    let Some(db) = env().await else {
        return;
    };
    let mut devices = vec![];
    for i in 0..40u8 {
        let name = format!("de-move-{i}");
        let (_, op) = seed(&db.pool, &name).await;
        let key = SecretKey::from_bytes(&[100 + i; 32]);
        allow(&db.pool, &op, &key).await;
        devices.push((name, key));
    }
    let s = server(&db, 8, NEVER).await;
    let mut to = addr(&s);
    for b in s.entrance.endpoint.bound_sockets() {
        if b.is_ipv6() {
            to = to.with_ip_addr((std::net::Ipv6Addr::LOCALHOST, b.port()).into());
        }
    }
    let mut all = tokio::task::JoinSet::new();
    for (name, key) in devices {
        let to = to.clone();
        all.spawn(async move {
            // `device` 와 달리 모든 주소에 열어 길이 둘 이상 서게 한다.
            let ep = Endpoint::builder(presets::Minimal)
                .relay_mode(RelayMode::Disabled)
                .secret_key(key)
                .bind()
                .await
                .unwrap();
            let c = dial(&ep, to).await;
            let cut = tokio::time::timeout(Duration::from_secs(3), c.closed()).await;
            if let Ok(e) = cut {
                return Some(format!("{name}: {e:?}"));
            }
            assert_eq!(which(&c, &name).await, "one");
            None
        });
    }
    let cut: Vec<String> = all.join_all().await.into_iter().flatten().collect();
    assert!(cut.is_empty(), "끊긴 연결 {}개: {cut:?}", cut.len());
}

/// 에이전트 끄기·켜기·삭제는 요청과 떨어진 task 에서 돈다 — 거기서 적는 감사에도 기기가 남아야 한다.
#[tokio::test(flavor = "multi_thread")]
async fn detached_agent_changes_keep_the_device_in_the_audit() {
    let Some(db) = env().await else {
        return;
    };
    let (owner, op) = seed(&db.pool, "de-agent").await;
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')")
        .bind(hash_token("de-agent-sess"))
        .bind(&owner)
        .execute(&db.pool)
        .await
        .unwrap();
    let agent: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ('de-bot', 'de-bot', 'agent') returning id::text",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&owner)
    .execute(&db.pool)
    .await
    .unwrap();
    let key = SecretKey::from_bytes(&[47; 32]);
    allow(&db.pool, &op, &key).await;
    let s = server(&db, 7, NEVER).await;
    let ep = device(&key).await;
    let c = connect(&ep, &s).await;
    let path = format!("/accounts/agents/{agent}");
    for (method, body) in [
        ("PATCH", r#"{"disabled":true}"#),
        ("PATCH", r#"{"disabled":false}"#),
        ("DELETE", ""),
    ] {
        let (code, text) = request_as(&c, "de-agent-sess", method, &path, body)
            .await
            .unwrap();
        assert!((200..300).contains(&code), "{method} {body}: {code} {text}");
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "select action, detail::text from audit_log where target = $1 or detail->>'agentId' = $1 order by id",
    )
    .bind(&agent)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert!(rows.len() >= 3, "{rows:?}");
    for (action, detail) in &rows {
        let d: Value = serde_json::from_str(detail).unwrap();
        assert_eq!(d["deviceOperatorId"], op.as_str(), "{action} {detail}");
    }
}
