//! 직접 연결 입구(`direct.rs`)를 실제 iroh 연결과 실제 Postgres 로. 중계 없이 이 기계 안의 IP 로만 붙는다.
//!
//! - 등록된 기기의 요청이 같은 라우터에 닿고, 감사에 기기·경로가 남는다. 등록 안 된 기기는 붙지 못한다.
//! - 토큰 검사는 그대로다. 로그인 길은 닫혀 있다.
//! - 서버가 둘일 때 한쪽에서 폐기하면 **양쪽** 연결이 끊긴다(주기 확인을 끈 채).
//! - 알림이 없어도 주기 확인이 역할 내림을 따라간다.
mod common;

use axum::body::Body;
use axum::http::Request;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::events::{Hub, spawn_outbox_listener};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::direct::{self, ALPN, CLOSE_REVOKED, Config, Entrance};
use http_body_util::BodyExt;
use iroh::endpoint::{Connection, ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use serde_json::Value;
use sqlx::PgPool;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

const NEVER: Duration = Duration::from_secs(3600);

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
        Ok(w) => PgPool::connect(&w).await.unwrap(),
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

async fn server(db: &Env, n: u8, recheck: Duration) -> Server {
    let events = Hub::new();
    spawn_outbox_listener(db.pool.clone(), db.url.clone(), events.clone());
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
    );
    let path = std::env::temp_dir().join(format!("hk-direct-it-{}-{n}", std::process::id()));
    std::fs::write(&path, hex::encode([n; 32])).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
    // 닫힌 포트를 중계로 준다 — 이 시험은 중계 없이 IP 로만 붙는다.
    let cfg = Config::parse(Some("http://127.0.0.1:9"), path.to_str())
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    let entrance = direct::start(
        cfg,
        app.clone(),
        db.pool.clone(),
        db.write.clone(),
        events.subscribe(),
        recheck,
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
    let (send, recv) = c.open_bi().await.unwrap();
    let io = hyper_util::rt::TokioIo::new(tokio::io::join(recv, send));
    let (mut tx, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(conn);
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "x")
        .header("authorization", format!("Bearer hkop_{token}"))
        .header("x-forwarded-for", "203.0.113.9")
        .body(Body::empty())
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(10), tx.send_request(req))
        .await
        .unwrap()
        .unwrap();
    let status = r.status().as_u16();
    let b = r.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&b).into_owned())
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
    let (s, _) = request(&ca, "de-boss", "DELETE", "/operators/self/device-key").await;
    assert_eq!(s, 204);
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
