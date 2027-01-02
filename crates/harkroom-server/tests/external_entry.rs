//! 외부 실행 에이전트의 입구 `/bot/mcp` — 살아 있는 봇 토큰만 받고, 그 토큰은 다른 길에서 통하지 않는다.
// HARKROOM_TEST_DATABASE_URL 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 시험마다 새 DB 를 넘긴다).
mod common;
#[path = "common/external.rs"]
mod external;

use axum::http::{Method, StatusCode};
use external::{channel, person, pool, rpc, run, seed_bot, switch};
use harkroom_server::auth::AuthPools;
use harkroom_server::core::external_bot::{self, BotState, HttpsCheck};
use harkroom_server::core::msg_post::{self, PostState, RestState};
use harkroom_server::trust_proxy::TrustProxy;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

fn bot_state(p: &PgPool, https: HttpsCheck, trust: TrustProxy) -> Arc<BotState> {
    Arc::new(BotState {
        pool: p.clone(),
        trust: Arc::new(trust),
        https,
        limiter: Default::default(),
        reads: Default::default(),
    })
}

#[tokio::test]
async fn the_entry_takes_only_live_bot_tokens() {
    let Some(p) = pool().await else { return };
    let owner = person(&p, "ef-owner", "owner").await;
    let channel = channel(&p, "ef-lab").await;
    let (_, token) = seed_bot(&p, "ef-bot", &owner, None).await;
    let post = PostState {
        read: p.clone(),
        write: p.clone(),
        implicit_ok: true,
    };
    let rest = RestState {
        post,
        models: false,
        chat_decide: false,
        chat: None,
    };
    let auth = AuthPools {
        read: p.clone(),
        write: Some(p.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let app = msg_post::routes(rest, auth, cors)
        .router
        .merge(external_bot::routes(bot_state(&p, HttpsCheck::Off, TrustProxy::None)).router);
    let base = format!("http://{}", common::serve(app).await);
    let list = async |t: &str| rpc(&base, t, &[], "tools/list", Value::Null).await;
    let (s, v) = list(&token).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 2);
    let (_, v) = rpc(
        &base,
        &token,
        &[],
        "initialize",
        json!({ "protocolVersion": "2025-03-26" }),
    )
    .await;
    assert_eq!(v["result"]["protocolVersion"], "2025-03-26");
    // 봇의 켬·끔은 인증이 보지 않는다.
    run(
        &p,
        "update external_agent set state = 'paused', paused_reason = 'key_rejected'",
        &[],
    )
    .await;
    assert_eq!(list(&token).await.0, StatusCode::OK);
    run(
        &p,
        "update external_agent set state = 'off', paused_reason = null",
        &[],
    )
    .await;
    // 봇 토큰은 다른 길에서 통하지 않고, 다른 토큰은 여기서 통하지 않는다.
    let auth = format!("Bearer {token}");
    let h = [("authorization", auth.as_str())];
    let path = format!("/channels/{channel}/messages");
    let (s, _, b) = common::send(&base, Method::POST, &path, &h, "").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{b}");
    for bad in ["web-ef-owner", "hkbot_nope", ""] {
        assert_eq!(list(bad).await.0, StatusCode::UNAUTHORIZED, "{bad}");
    }
    let (s, _, _) = common::send(&base, Method::GET, "/bot/mcp", &h, "").await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    let big = "x".repeat(65 * 1024);
    let (s, _, _) = common::send(&base, Method::POST, "/bot/mcp", &h, &big).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    // 같은 주소에서 틀린 토큰이 넘쳐도 맞는 토큰은 통과한다.
    for _ in 0..20 {
        list("hkbot_wrong").await;
    }
    assert_eq!(list("hkbot_wrong").await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(list(&token).await.0, StatusCode::OK);

    // 계정 꺼짐·만료·폐기 401, 전체 스위치 404. 새 앱으로 나눠 세어 위의 429 와 섞이지 않게 한다.
    for (change, undo, want) in [
        (
            "update account set disabled_at = now() where handle = 'ef-bot'",
            "update account set disabled_at = null where handle = 'ef-bot'",
            401,
        ),
        (
            "update external_agent_token set created_at = now() - interval '91 days', expires_at = now() - interval '1 day'",
            "update external_agent_token set created_at = now(), expires_at = now() + interval '1 day'",
            401,
        ),
        (
            "update external_agent_token set revoked_at = now()",
            "update external_agent_token set revoked_at = null",
            401,
        ),
    ] {
        let app = external_bot::routes(bot_state(&p, HttpsCheck::Off, TrustProxy::None)).router;
        let base = format!("http://{}", common::serve(app).await);
        sqlx::query(change).execute(&p).await.unwrap();
        let (s, _) = rpc(&base, &token, &[], "tools/list", Value::Null).await;
        assert_eq!(s.as_u16(), want, "{change}");
        sqlx::query(undo).execute(&p).await.unwrap();
        let (s, _) = rpc(&base, &token, &[], "tools/list", Value::Null).await;
        assert_eq!(s, StatusCode::OK, "{undo}");
    }
    // 평문 거절 — 켰을 때만, 믿는 프록시가 적은 머리만.
    for (check, trust, header, want) in [
        (
            HttpsCheck::ForwardedProto,
            TrustProxy::All,
            ("x-forwarded-proto", "http"),
            403,
        ),
        (
            HttpsCheck::ForwardedProto,
            TrustProxy::All,
            ("x-forwarded-proto", "https"),
            200,
        ),
        (
            HttpsCheck::ForwardedProto,
            TrustProxy::None,
            ("x-forwarded-proto", "http"),
            200,
        ),
        (
            HttpsCheck::CfVisitor,
            TrustProxy::All,
            ("cf-visitor", r#"{"scheme":"http"}"#),
            403,
        ),
        (
            HttpsCheck::Off,
            TrustProxy::All,
            ("x-forwarded-proto", "http"),
            200,
        ),
    ] {
        let app = external_bot::routes(bot_state(&p, check, trust)).router;
        let base = format!("http://{}", common::serve(app).await);
        let (s, _) = rpc(&base, &token, &[header], "tools/list", Value::Null).await;
        assert_eq!(s.as_u16(), want, "{check:?} {header:?}");
    }
    switch(&p, "off").await;
    assert_eq!(list(&token).await.0, StatusCode::NOT_FOUND);
    assert_eq!(list("hkbot_wrong").await.0, StatusCode::NOT_FOUND);
}
