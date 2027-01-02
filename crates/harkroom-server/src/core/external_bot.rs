//! 외부 실행 에이전트의 입구 `POST /bot/mcp`. 봇 토큰(`hkbot_…`)만 받고, 공용 인증([`crate::auth::layer`])을 걸지 않는다.
//!
//! - 순서: 전체 스위치(꺼짐 404) → 평문 거절(설정, 기본 꺼짐) → 토큰(401, 틀린 토큰만 주소마다 세어 429) → 토큰마다 분당 60회(429)
//!   → 본문 64KiB(413) → JSON-RPC.
//! - [`BotAuth`] 는 [`crate::auth::Auth`] 와 다른 타입이다. 사람·에이전트·오퍼레이터의 토큰과 쿠키는 여기서 아무 뜻이 없다.
//! - 인증은 토큰 폐기·만료, 계정 꺼짐·삭제, 외부 실행, 전체 스위치만 본다. 봇의 켬·끔은 이벤트마다 본다.
//! - 원인·턴·오퍼레이터 머리는 읽지 않는다. 토큰은 로그에 남기지 않는다.
use super::external_agent::{BOT_PATH, can, on};
use super::external_tools;
use crate::auth::{EXTERNAL_BOT_TOKEN_PREFIX, hash_token};
use crate::directory::{internal, json_err};
use crate::rate_limit::{RateLimiter, Rule};
use crate::trust_proxy::{TrustProxy, rate_key};
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;

pub const BODY_LIMIT: usize = 64 * 1024;
const MIN: u64 = 60_000;
pub const PER_TOKEN: Rule = Rule {
    window_ms: MIN,
    max: 60,
};
pub const BAD_TOKEN: Rule = Rule {
    window_ms: 5 * MIN,
    max: 20,
};
/// 새 판부터. 상대가 아는 판을 말하면 그것으로 답한다.
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

pub const AUTH_PRIVILEGES: &[(&str, &str)] = &[
    ("external_agent_token", "SELECT"),
    ("external_agent_token.last_used_at", "UPDATE"),
];

/// 평문으로 온 요청을 가르는 머리. 어느 머리가 맞는지는 배포마다 다르므로 재 본 뒤 켠다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HttpsCheck {
    #[default]
    Off,
    /// `X-Forwarded-Proto`
    ForwardedProto,
    /// `CF-Visitor`
    CfVisitor,
}

pub const HTTPS_ENV: &str = "HARKROOM_EXTERNAL_REQUIRE_HTTPS";

pub fn https_check(raw: Option<&str>) -> Result<HttpsCheck, String> {
    match raw.map(str::trim).unwrap_or_default() {
        "" | "off" => Ok(HttpsCheck::Off),
        "x-forwarded-proto" => Ok(HttpsCheck::ForwardedProto),
        "cf-visitor" => Ok(HttpsCheck::CfVisitor),
        _ => Err(format!(
            "{HTTPS_ENV} must be off, x-forwarded-proto or cf-visitor"
        )),
    }
}

pub struct BotState {
    pub pool: PgPool,
    pub trust: Arc<TrustProxy>,
    pub https: HttpsCheck,
    pub limiter: RateLimiter,
    pub reads: external_tools::ReadGate,
}

/// 봇 토큰으로 선 계정. 이 입구 밖에서는 만들지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotAuth {
    pub agent_id: String,
    token_id: String,
}

fn bearer(h: &HeaderMap) -> Option<&str> {
    let v = h.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && token.starts_with(EXTERNAL_BOT_TOKEN_PREFIX))
        .then(|| token.trim())
}

pub async fn authenticate(pool: &PgPool, token: &str) -> sqlx::Result<Option<BotAuth>> {
    let row: Option<(String, String, bool)> = sqlx::query_as(
        "select t.agent_id::text, t.id::text, t.last_used_at is null or t.last_used_at < now() - interval '1 minute' \
           from external_agent_token t \
           join account a on a.id = t.agent_id and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null \
           join agent_config c on c.account_id = a.id and c.execution = 'external' \
          where t.token_hash = $1 and t.revoked_at is null and t.expires_at > now()",
    )
    .bind(hash_token(token))
    .fetch_optional(pool)
    .await?;
    let Some((agent_id, token_id, stale)) = row else {
        return Ok(None);
    };
    if stale {
        sqlx::query("update external_agent_token set last_used_at = now() where id = $1::uuid")
            .bind(&token_id)
            .execute(pool)
            .await?;
    }
    Ok(Some(BotAuth { agent_id, token_id }))
}

/// 믿는 프록시가 적은 두 머리의 `(X-Forwarded-Proto, CF-Visitor)`. 값은 `http`·`https`·없음으로만 읽는다.
fn schemes(parts: &Parts, trust: &TrustProxy) -> (Option<&'static str>, Option<&'static str>) {
    let trusted = parts
        .extensions
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .is_some_and(|p| trust.trusts_peer(p.0.ip()));
    if !trusted {
        return (None, None);
    }
    let known = |s: &str| match s.trim() {
        "http" => Some("http"),
        "https" => Some("https"),
        _ => None,
    };
    let text = |k: &str| parts.headers.get(k).and_then(|v| v.to_str().ok());
    // 여러 홉이 이어 적었으면 맨 앞이 손님 쪽이다.
    let xfp = text("x-forwarded-proto")
        .and_then(|v| v.split(',').next())
        .and_then(known);
    let cf = text("cf-visitor")
        .and_then(|v| serde_json::from_str::<Value>(v).ok())
        .and_then(|v| v["scheme"].as_str().and_then(known));
    (xfp, cf)
}

fn limited(retry_after_ms: u64) -> Response {
    let mut r = json_err(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "too many requests",
    );
    if let Ok(v) = retry_after_ms.div_ceil(1000).max(1).to_string().parse() {
        r.headers_mut().insert(header::RETRY_AFTER, v);
    }
    r
}

pub async fn post(State(st): State<Arc<BotState>>, req: Request) -> Response {
    if !on() {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such route");
    }
    let (parts, body) = req.into_parts();
    let (xfp, cf) = schemes(&parts, &st.trust);
    let seen = match st.https {
        HttpsCheck::Off => {
            eprintln!(
                "front: bot entry scheme x-forwarded-proto={} cf-visitor={}",
                xfp.unwrap_or("-"),
                cf.unwrap_or("-")
            );
            None
        }
        HttpsCheck::ForwardedProto => xfp,
        HttpsCheck::CfVisitor => cf,
    };
    if seen == Some("http") {
        return json_err(StatusCode::FORBIDDEN, "https_required", "use https");
    }
    let who = match bearer(&parts.headers) {
        Some(t) => match authenticate(&st.pool, t).await {
            Ok(w) => w,
            Err(e) => return internal(e),
        },
        None => None,
    };
    // 맞는 토큰은 남의 실패로 막히지 않는다 — 틀렸을 때만 주소마다 센다.
    let Some(who) = who else {
        let v = st.limiter.hit(
            &format!("botAuth:{}", rate_key(&parts, &st.trust)),
            BAD_TOKEN,
        );
        if !v.allowed {
            return limited(v.retry_after_ms);
        }
        let mut r = json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "a bot token is required",
        );
        r.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
        return r;
    };
    let v = st
        .limiter
        .hit(&format!("botToken:{}", who.token_id), PER_TOKEN);
    if !v.allowed {
        return limited(v.retry_after_ms);
    }
    let Ok(bytes) = to_bytes(body, BODY_LIMIT).await else {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the request body is too large",
        );
    };
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(&bytes) else {
        return rpc_error(StatusCode::BAD_REQUEST, Value::Null, -32700, "parse error");
    };
    let id = m.get("id").cloned();
    let method = m.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = m.get("params").cloned().unwrap_or(Value::Null);
    // 알림(id 없음)에는 답이 없다.
    let Some(id) = id.filter(|v| !v.is_null()) else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = PROTOCOLS
                .iter()
                .find(|p| **p == asked)
                .unwrap_or(&PROTOCOLS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "harkroom-bot", "version": env!("CARGO_PKG_VERSION") },
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": external_tools::list() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            match external_tools::call(&st.pool, &st.reads, &who, name, &params["arguments"]).await
            {
                Ok(external_tools::Answer::Done(v)) => tool_result(&v, false),
                Ok(external_tools::Answer::Refused(code)) => {
                    tool_result(&json!({ "error": { "code": code } }), true)
                }
                Ok(external_tools::Answer::NoTool) => {
                    return rpc_error(StatusCode::OK, id, -32602, "unknown tool");
                }
                Ok(external_tools::Answer::Busy) => {
                    return json_err(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "busy",
                        "another read is in progress",
                    );
                }
                Err(e) => return internal(e),
            }
        }
        _ => return rpc_error(StatusCode::OK, id, -32601, "method not found"),
    };
    rpc(
        StatusCode::OK,
        json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

/// `GET`(서버가 여는 흐름)은 두지 않는다.
pub async fn get() -> Response {
    let mut r = json_err(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "use POST",
    );
    r.headers_mut()
        .insert(header::ALLOW, header::HeaderValue::from_static("POST"));
    r
}

fn tool_result(v: &Value, error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": v.to_string() }], "isError": error })
}

fn rpc(status: StatusCode, v: Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        v.to_string(),
    )
        .into_response()
}

fn rpc_error(status: StatusCode, id: Value, code: i32, message: &str) -> Response {
    rpc(
        status,
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    )
}

/// 기동 한 번. 권한이 모자라거나 설정이 틀리면 입구를 달지 않는다.
pub async fn load(write: Option<&PgPool>, trust: &Arc<TrustProxy>) -> Option<Arc<BotState>> {
    let pool = write?;
    let https = match https_check(std::env::var(HTTPS_ENV).ok().as_deref()) {
        Ok(h) => h,
        Err(why) => {
            eprintln!("front: external agents entry off — {why}");
            return None;
        }
    };
    if !can(
        pool,
        "entry",
        &[
            AUTH_PRIVILEGES,
            external_tools::TOOL_PRIVILEGES,
            super::external_write::WRITE_PRIVILEGES,
        ],
    )
    .await
    {
        return None;
    }
    if https == HttpsCheck::Off {
        eprintln!("front: external agents entry — plain http is not refused ({HTTPS_ENV}=off)");
    }
    Some(Arc::new(BotState {
        pool: pool.clone(),
        trust: trust.clone(),
        https,
        limiter: Default::default(),
        reads: Default::default(),
    }))
}

/// 공용 인증도 CORS 도 걸지 않는다 — 브라우저가 부르는 길이 아니다.
pub fn routes(st: Arc<BotState>) -> crate::route_table::Routes<()> {
    let t = crate::route_table::Table::<Arc<BotState>>::new()
        .post(BOT_PATH, post)
        .get(BOT_PATH, get)
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(st),
        http: t.http,
        sockets: t.sockets,
    }
}
