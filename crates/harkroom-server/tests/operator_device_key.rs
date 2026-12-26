//! 기기 키(`core/operator_device_key.rs`, migration 286)를 실제 Postgres 로. 쓰기는 좁은 역할로 돈다.
//!
//! - 등록: 1회용 값 → 서명 → 등록. 같은 값 두 번·남의 서명·만료·멤버의 기기·에이전트로 선 요청은 거절한다.
//! - 한 키는 한 오퍼레이터에만. 교체하면 앞 키는 바로 빠진다. 폐기된 오퍼레이터가 쥔 키는 다시 등록할 수 있다.
//! - 허용 목록(`ALLOWED_SQL`)은 오퍼레이터 폐기·역할 내림을 바로 따른다.
//! - 서버가 둘이어도 폐기가 양쪽에 닿는다(outbox).
mod common;

use axum::http::{Method, StatusCode};
use futures_util::StreamExt;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::events::{Hub, spawn_outbox_listener};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_device_key::{
    ALLOWED_SQL, DEVICE_KEY_PRIVILEGES, signed_message,
};
use harkroom_server::core::operator_hub::OperatorHub;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const KEY: &str = "/operators/self/device-key";
const CHALLENGE: &str = "/operators/self/device-key/challenge";

async fn person(pool: &PgPool, name: &str, role: &str) -> (String, String) {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, $2, $2 in ('owner', 'admin')) returning id::text",
    )
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let sess = format!("{name}-sess");
    sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')")
        .bind(hash_token(&sess))
        .bind(&id)
        .execute(pool)
        .await
        .unwrap();
    (id, sess)
}

async fn operator(pool: &PgPool, owner: &str, token: &str) -> String {
    sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'box', $2) returning id::text",
    )
    .bind(owner)
    .bind(hash_token(token))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn call(
    base: &str,
    m: Method,
    path: &str,
    token: &str,
    extra: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let auth = format!("Bearer {token}");
    let mut h = vec![("authorization", auth.as_str())];
    h.extend_from_slice(extra);
    if body.is_some() {
        h.push(("content-type", "application/json"));
    }
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let (s, _, b) = common::send(base, m, path, &h, &body).await;
    (s, serde_json::from_str(&b).unwrap_or(Value::Null))
}

fn proof(seed: u8, operator_id: &str, nonce: &str) -> (String, Value) {
    let kp = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let key = hex::encode(kp.public_key().as_ref());
    let sig = hex::encode(kp.sign(&signed_message(operator_id, nonce, &key)));
    (
        key.clone(),
        json!({ "publicKey": key, "nonce": nonce, "signature": sig }),
    )
}

async fn nonce(base: &str, token: &str) -> String {
    let (s, c) = call(base, Method::POST, CHALLENGE, token, &[], None).await;
    assert_eq!(s, StatusCode::OK, "{c}");
    c["nonce"].as_str().unwrap().to_owned()
}

async fn allowed(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as(ALLOWED_SQL).fetch_all(pool).await.unwrap()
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
        Ok(w) => sqlx::postgres::PgPoolOptions::new()
            .max_connections(3)
            .connect(&w)
            .await
            .unwrap(),
        Err(_) => pool.clone(),
    };
    let missing = harkroom_server::write::missing_in(&write, DEVICE_KEY_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role missing {missing:?}");
    Some(Env { url, pool, write })
}

/// 서버 하나 — 자기 허브와 outbox 리스너를 따로 가진다. 주기 재검증은 꺼 둔다(이벤트로 끊기는지 보려고).
async fn server(e: &Env) -> (String, OperatorHub) {
    let events = Hub::new();
    spawn_outbox_listener(e.pool.clone(), e.url.clone(), events.clone());
    let hub = OperatorHub::new();
    let core = OperatorCore::new(
        e.pool.clone(),
        e.write.clone(),
        Arc::new(harkroom_server::trust_proxy::parse(None).unwrap()),
        events,
        hub.clone(),
        OpTiming {
            heartbeat: Duration::from_secs(3600),
            revalidate: Duration::from_secs(3600),
            ..OpTiming::default()
        },
    );
    let app = router(
        core,
        AuthPools {
            read: e.pool.clone(),
            write: Some(e.write.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    (format!("http://{}", common::serve(app).await), hub)
}

#[tokio::test]
async fn device_key_register_replace_revoke() {
    let Some(e) = env().await else { return };
    let (base, _) = server(&e).await;
    let (boss, boss_sess) = person(&e.pool, "dk-boss", "admin").await;
    let (member, member_sess) = person(&e.pool, "dk-member", "member").await;
    let op = operator(&e.pool, &boss, "hkop_boss").await;
    let op2 = operator(&e.pool, &boss, "hkop_boss2").await;
    let op3 = operator(&e.pool, &member, "hkop_member").await;

    // 세션으로는 못 하고, 멤버의 기기도 못 한다.
    let (s, _) = call(&base, Method::POST, CHALLENGE, &boss_sess, &[], None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, b) = call(&base, Method::POST, CHALLENGE, "hkop_member", &[], None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(b["error"]["code"], "device_key_forbidden", "{b}");

    // 에이전트로 선 요청(러너)은 오퍼레이터 토큰을 달고 와도 거절한다.
    let agent: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ('dk-agent', 'dk-agent', 'agent') returning id::text",
    )
    .fetch_one(&e.pool)
    .await
    .unwrap();
    sqlx::query("insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)")
        .bind(&agent)
        .bind(&op)
        .bind(&boss)
        .execute(&e.pool)
        .await
        .unwrap();
    let as_agent = [("x-harkroom-agent", agent.as_str())];
    for (m, p) in [
        (Method::POST, CHALLENGE),
        (Method::GET, KEY),
        (Method::PUT, KEY),
        (Method::DELETE, KEY),
    ] {
        let (s, b) = call(&base, m.clone(), p, "hkop_boss", &as_agent, None).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{m} {p} {b}");
        assert_eq!(b["error"]["code"], "operator_only", "{b}");
    }

    // 등록. 같은 값을 다시 쓰면 거절.
    let n = nonce(&base, "hkop_boss").await;
    let (key1, body) = proof(1, &op, &n);
    let (s, b) = call(
        &base,
        Method::PUT,
        KEY,
        "hkop_boss",
        &[],
        Some(body.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (s, b) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(body)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(b["error"]["code"], "device_key_proof_failed", "{b}");
    let (_, b) = call(&base, Method::GET, KEY, "hkop_boss", &[], None).await;
    assert_eq!(b["publicKey"], json!(key1));
    assert_eq!(allowed(&e.pool).await, vec![(key1.clone(), op.clone())]);

    // 틀린 서명도 값을 써 버린다 — 이어서 맞는 서명을 대도 거절.
    let n = nonce(&base, "hkop_boss").await;
    let (_, wrong) = proof(2, &op2, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(wrong)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "signature for another operator");
    let (_, right) = proof(2, &op, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(right)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "challenge is spent");

    // 만료된 값.
    let n = nonce(&base, "hkop_boss").await;
    sqlx::query("update operator_device_challenge set expires_at = now() - interval '1 second'")
        .execute(&e.pool)
        .await
        .unwrap();
    let (_, late) = proof(2, &op, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(late)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "expired");

    // 한 키는 한 오퍼레이터에만.
    let n = nonce(&base, "hkop_boss2").await;
    let (_, dup) = proof(1, &op2, &n);
    let (s, b) = call(&base, Method::PUT, KEY, "hkop_boss2", &[], Some(dup)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(b["error"]["code"], "device_key_taken", "{b}");

    // 교체하면 앞 키는 허용 목록에서 빠진다.
    let n = nonce(&base, "hkop_boss").await;
    let (key2, body) = proof(2, &op, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(body)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(allowed(&e.pool).await, vec![(key2.clone(), op.clone())]);

    // 역할을 내리면 곧바로 빠지고, 새 등록도 막힌다.
    let role = async |r: &str| {
        sqlx::query("update account set role = $2, is_admin = ($2 in ('owner','admin')) where id = $1::uuid")
            .bind(&boss)
            .bind(r)
            .execute(&e.pool)
            .await
            .unwrap();
    };
    let n = nonce(&base, "hkop_boss").await;
    role("member").await;
    assert!(allowed(&e.pool).await.is_empty(), "demoted owner");
    let (_, body) = proof(3, &op, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(body)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "demoted between the two steps");
    role("admin").await;

    // 폐기: 남의 기기는 멤버가 못 건드리고, 관리자는 기기 키만 지울 수 있다(오퍼레이터는 산다).
    let by_id = format!("/operators/{op}/device-key");
    let (s, _) = call(&base, Method::DELETE, &by_id, &member_sess, &[], None).await;
    assert!(
        s == StatusCode::FORBIDDEN || s == StatusCode::NOT_FOUND,
        "{s}"
    );
    assert_eq!(allowed(&e.pool).await.len(), 1);
    let (s, _) = call(&base, Method::DELETE, &by_id, &boss_sess, &[], None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(allowed(&e.pool).await.is_empty());
    let (s, _) = call(&base, Method::GET, KEY, "hkop_boss", &[], None).await;
    assert_eq!(s, StatusCode::OK, "operator itself stays");
    let (s, _) = call(&base, Method::DELETE, KEY, "hkop_boss", &[], None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // 사람이 폐기한 기기는 `auto` 가 있든 없든 돌아오지 못한다.
    for auto in [false, true] {
        let n = nonce(&base, "hkop_boss").await;
        let (_, mut body) = proof(4, &op, &n);
        body["auto"] = json!(auto);
        let (s, b) = call(&base, Method::PUT, KEY, "hkop_boss", &[], Some(body)).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert_eq!(b["error"]["code"], "device_key_revoked", "{b}");
    }
    let op = operator(&e.pool, &boss, "hkop_boss_again").await;

    // 오퍼레이터를 폐기하면 키도 끝나고, 같은 키를 새 오퍼레이터로 다시 등록할 수 있다.
    let n = nonce(&base, "hkop_boss_again").await;
    let (key4, body) = proof(4, &op, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_boss_again", &[], Some(body)).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(
        &base,
        Method::DELETE,
        &format!("/operators/{op}"),
        &boss_sess,
        &[],
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(allowed(&e.pool).await.is_empty(), "revoked operator");
    let n = nonce(&base, "hkop_boss2").await;
    let (_, body) = proof(4, &op2, &n);
    let (s, b) = call(&base, Method::PUT, KEY, "hkop_boss2", &[], Some(body)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(allowed(&e.pool).await, vec![(key4, op2.clone())]);

    // 감사 — 키 값은 적지 않는다.
    let audit: Vec<(String, String)> = sqlx::query_as(
        "select action, detail::text from audit_log where action like 'operator.device_key.%' order by id",
    )
    .fetch_all(&e.pool)
    .await
    .unwrap();
    let actions: Vec<&str> = audit.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        actions,
        [
            "operator.device_key.registered",
            "operator.device_key.replaced",
            "operator.device_key.revoked",
            "operator.device_key.registered",
            "operator.device_key.registered",
        ]
    );
    assert!(audit.iter().all(|(_, d)| d == "{}"), "{audit:?}");
    let _ = op3;
}

async fn put(base: &str, token: &str, op: &str, seed: u8, auto: bool) -> (StatusCode, String) {
    let n = nonce(base, token).await;
    let (_, mut body) = proof(seed, op, &n);
    if auto {
        body["auto"] = json!(true);
    }
    let (s, b) = call(base, Method::PUT, KEY, token, &[], Some(body)).await;
    (s, b["error"]["code"].as_str().unwrap_or("").to_owned())
}

/// 자동 등록은 키를 둔 적이 없는 기기에만 된다. 사람의 폐기는 키가 없어도, 등록과 겹쳐도 이긴다.
#[tokio::test]
async fn auto_register_never_brings_back_a_removed_device() {
    let Some(e) = env().await else { return };
    let (base, _) = server(&e).await;
    let (boss, sess) = person(&e.pool, "dk-auto", "owner").await;
    let refused = |r: &(StatusCode, String), code: &str| assert_eq!(r.1, code, "{r:?}");

    // 처음이면 된다. 감사에 `auto` 가 남는다. 다른 키로 바꾸는 것은 스스로 못 한다.
    let a = operator(&e.pool, &boss, "hkop_a").await;
    assert_eq!(put(&base, "hkop_a", &a, 11, true).await.0, StatusCode::OK);
    refused(
        &put(&base, "hkop_a", &a, 12, true).await,
        "auto_register_refused",
    );
    let detail: String = sqlx::query_scalar("select detail::text from audit_log where target = $1")
        .bind(&a)
        .fetch_one(&e.pool)
        .await
        .unwrap();
    assert_eq!(detail, r#"{"auto": true}"#);

    // 기기에서 지우면 자동으로는 안 되고 손으로는 된다.
    let (s, _) = call(&base, Method::DELETE, KEY, "hkop_a", &[], None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    refused(
        &put(&base, "hkop_a", &a, 11, true).await,
        "auto_register_refused",
    );
    assert_eq!(put(&base, "hkop_a", &a, 11, false).await.0, StatusCode::OK);

    // 키가 없을 때 사람이 폐기해도 남는다. 받아 둔 1회용 값도 쓸 수 없다.
    let b = operator(&e.pool, &boss, "hkop_b").await;
    let n = nonce(&base, "hkop_b").await;
    let by_id = format!("/operators/{b}/device-key");
    let (s, _) = call(&base, Method::DELETE, &by_id, &sess, &[], None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, body) = proof(13, &b, &n);
    let (s, _) = call(&base, Method::PUT, KEY, "hkop_b", &[], Some(body)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    refused(
        &put(&base, "hkop_b", &b, 13, true).await,
        "device_key_revoked",
    );
    refused(
        &put(&base, "hkop_b", &b, 13, false).await,
        "device_key_revoked",
    );

    // 표시를 모르는 옛 서버가 지운 것 — 감사로 안다.
    let c = operator(&e.pool, &boss, "hkop_c").await;
    assert_eq!(put(&base, "hkop_c", &c, 14, false).await.0, StatusCode::OK);
    sqlx::query("delete from operator_device_key where operator_id = $1::uuid")
        .bind(&c)
        .execute(&e.pool)
        .await
        .unwrap();
    refused(
        &put(&base, "hkop_c", &c, 14, true).await,
        "auto_register_refused",
    );
    sqlx::query("insert into audit_log (action, actor_handle, target) values ('operator.device_key.revoked', 'x', $1)")
        .bind(&c)
        .execute(&e.pool)
        .await
        .unwrap();
    refused(
        &put(&base, "hkop_c", &c, 14, false).await,
        "device_key_revoked",
    );

    // 폐기와 등록이 동시에 와도 키가 남지 않는다.
    for i in 0..8u8 {
        let token = format!("hkop_race{i}");
        let d = operator(&e.pool, &boss, &token).await;
        let n = nonce(&base, &token).await;
        let (_, mut body) = proof(20 + i, &d, &n);
        body["auto"] = json!(true);
        let by_id = format!("/operators/{d}/device-key");
        let (_, gone) = tokio::join!(
            call(&base, Method::PUT, KEY, &token, &[], Some(body)),
            call(&base, Method::DELETE, &by_id, &sess, &[], None),
        );
        assert_eq!(gone.0, StatusCode::NO_CONTENT);
        assert!(!allowed(&e.pool).await.iter().any(|(_, o)| *o == d));
    }
}

/// 서버 둘. 한쪽에 붙은 오퍼레이터를 다른 쪽에서 폐기해도 재검증 주기를 기다리지 않고 끊긴다.
#[tokio::test]
async fn revoke_reaches_the_other_server() {
    let Some(e) = env().await else { return };
    let (a, _) = server(&e).await;
    let (b, b_hub) = server(&e).await;
    let (boss, sess) = person(&e.pool, "dk2-boss", "owner").await;
    let op = operator(&e.pool, &boss, "hkop_two").await;

    let mut req = format!("{}/operator", b.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("authorization", "Bearer hkop_two".parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
    assert!(b_hub.is_online(&op));
    // 리스너가 LISTEN 을 걸 시간.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let (s, _) = call(
        &a,
        Method::DELETE,
        &format!("/operators/{op}"),
        &sess,
        &[],
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let code = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(m) = ws.next().await {
            if let Ok(Message::Close(f)) = m {
                return f.map(|f| u16::from(f.code));
            }
        }
        None
    })
    .await
    .expect("closed without waiting for the periodic check");
    assert_eq!(code, Some(4401));
}
