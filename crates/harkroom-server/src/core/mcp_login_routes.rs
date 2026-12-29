//! 서버가 맡는 MCP 로그인의 HTTP 길 — `HARKROOM_MCP_LOGIN=on` 이고 권한·키가 다 있을 때만 붙는다(기본 꺼짐).
//!
//! 전부 **사람의 로그인 세션**만 받는다(PAT·에이전트·오퍼레이터는 403). 답은 `no-store` 이고 토큰 값은 어느 답에도 없다.
//! - `GET /mcp-logins` — 내 연결과 취소 상태.
//! - `POST /mcp-logins/{provider}/start` `{port}` → `{authUrl, state}`.
//! - `POST /mcp-logins/{provider}/finish` `{state, code}` → 연결.
//! - `DELETE /mcp-logins/{provider}` — 끊기. 살아 있는 토큰 전부를 취소 목록에 넣는다.
use super::exec_combo_routes::body_json;
use super::mcp_login_flow::{self as flow, FlowError, Person};
use super::mcp_login_refresh::{self as refresh, Ctx};
use super::mcp_login_revoke as revoke;
use super::mcp_login_store::{MCP_LOGIN_STORE_PRIVILEGES, StoreError, Token};
use crate::auth::{Account, Auth, RequireAccount};
use crate::directory::json_err;
use crate::rate_limit::{RateLimiter, Rule};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

pub const SWITCH_ENV: &str = "HARKROOM_MCP_LOGIN";
/// slack 은 서버가 스스로 등록하지 못한다 — 쓰는 앱의 클라이언트 id(비밀 아님).
pub const SLACK_CLIENT_ENV: &str = "HARKROOM_MCP_LOGIN_SLACK_CLIENT_ID";
const RATE: Rule = Rule {
    window_ms: 10 * 60_000,
    max: 20,
};
/// 취소·갱신 루프의 간격.
pub const LOOP_EVERY: Duration = Duration::from_secs(5);

/// `on` 만 켬이다.
pub fn enabled(raw: Option<&str>) -> bool {
    raw.map(str::trim) == Some("on")
}

const OWN_PRIVILEGES: &[(&str, &str)] = &[
    ("mcp_login_pending", "SELECT"),
    ("mcp_login_pending", "INSERT"),
    ("mcp_login_pending", "DELETE"),
    ("mcp_login_revoke", "SELECT"),
    ("mcp_login_revoke", "INSERT"),
    ("mcp_login_revoke", "UPDATE"),
    ("mcp_login_revoke", "DELETE"),
    // `for share` 는 UPDATE 권한도 요구한다.
    ("account.id", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.deleted_at", "UPDATE"),
    ("account.disabled_at", "SELECT"),
    ("session.token_hash", "SELECT"),
    ("session.account_id", "SELECT"),
    ("session.expires_at", "SELECT"),
    ("session.expires_at", "UPDATE"),
    ("audit_log", "INSERT"),
];

pub fn privileges() -> Vec<(&'static str, &'static str)> {
    MCP_LOGIN_STORE_PRIVILEGES
        .iter()
        .chain(OWN_PRIVILEGES)
        .chain(crate::secrets::verify::SECRET_KEY_CHECK_PRIVILEGES)
        .copied()
        .collect()
}

pub struct McpLoginState {
    pub ctx: Ctx,
    pub trust: Arc<crate::trust_proxy::TrustProxy>,
    pub slack_client_id: Option<String>,
    pub limiter: RateLimiter,
}

fn no_store(status: StatusCode, body: Value) -> Response {
    let head = [
        ("cache-control", "no-store"),
        ("content-type", "application/json; charset=utf-8"),
    ];
    (status, head, body.to_string()).into_response()
}

#[allow(clippy::result_large_err)] // Err 는 그대로 돌려줄 응답이다.
fn person(me: &Account, auth: &Auth) -> Result<Person, Response> {
    let refuse = || {
        json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a signed-in person can manage tool logins",
        )
    };
    if !super::exec_key_enter::session_human(me, auth) {
        return Err(refuse());
    }
    Ok(Person {
        account_id: me.id.clone(),
        session_hash: auth.credential_hash.clone().ok_or_else(refuse)?,
    })
}

fn fail(e: FlowError) -> Response {
    let (s, code, text) = match e {
        FlowError::Store(StoreError::Db(e)) => return crate::directory::internal(e),
        FlowError::Store(e) => {
            eprintln!("mcp login: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "internal error",
            )
        }
        FlowError::UnknownProvider => (StatusCode::NOT_FOUND, "not_found", "unknown provider"),
        FlowError::BadPort => (
            StatusCode::BAD_REQUEST,
            "bad_port",
            "port must be 1024-65535",
        ),
        FlowError::NoClient => (
            StatusCode::CONFLICT,
            "no_client",
            "no client id is configured",
        ),
        FlowError::BadState => (
            StatusCode::CONFLICT,
            "login_expired",
            "this login was not started here, is too old, or was already used",
        ),
        FlowError::Refused => (
            StatusCode::BAD_GATEWAY,
            "login_refused",
            "the provider refused the login",
        ),
        FlowError::Upstream => (
            StatusCode::BAD_GATEWAY,
            "provider_unreachable",
            "the provider did not give a usable answer",
        ),
    };
    json_err(s, code, text)
}

async fn audit(st: &McpLoginState, parts: &Parts, me: &Account, action: &str, provider: &str) {
    let ip = crate::writes_settings::ip_of(parts, &st.trust);
    crate::write::record_audit(
        &st.ctx.pool,
        crate::write::AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&me.id),
            ip: ip.as_deref(),
            detail: json!({ "provider": provider }),
        },
    )
    .await;
}

const LIST_SQL: &str = "select jsonb_build_object( \
    'logins', coalesce((select jsonb_agg(jsonb_build_object('provider', provider, 'state', state, 'connectedAt', created_at, \
        'refreshedAt', refreshed_at, 'refreshExpiresAt', refresh_expires_at) order by provider) \
        from mcp_login where owner_account_id = $1::uuid and ended_at is null), '[]'), \
    'revokes', coalesce((select jsonb_agg(jsonb_build_object('provider', provider, 'what', what, 'reason', reason, \
        'operatorId', operator_id, 'state', state, 'until', expires_at, 'tries', tries) order by created_at desc) \
        from (select * from mcp_login_revoke where owner_account_id = $1::uuid order by created_at desc limit 100) r), '[]'))::text";

pub async fn list(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
) -> Response {
    if let Err(r) = person(&me, &auth) {
        return r;
    }
    let r: Result<String, _> = sqlx::query_scalar(LIST_SQL)
        .bind(&me.id)
        .fetch_one(&st.ctx.pool)
        .await;
    match r {
        Ok(v) => no_store(
            StatusCode::OK,
            serde_json::from_str(&v).unwrap_or(Value::Null),
        ),
        Err(e) => crate::directory::internal(e),
    }
}

pub async fn start(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(provider): Path<String>,
    raw: axum::body::Bytes,
) -> Response {
    let who = match person(&me, &auth) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let v = st.limiter.hit(&format!("mcp-login:{}", me.id), RATE);
    if !v.allowed {
        return crate::rate_limit::too_many(v, false);
    }
    let port = body_json(&raw)
        .ok()
        .and_then(|b| b["port"].as_u64())
        .and_then(|p| u16::try_from(p).ok());
    let Some(port) = port else {
        return fail(FlowError::BadPort);
    };
    let client = match provider.as_str() {
        "slack" => st.slack_client_id.as_deref(),
        _ => None,
    };
    match flow::start(&st.ctx, &who, &provider, port, client).await {
        Ok(s) => no_store(
            StatusCode::OK,
            json!({ "authUrl": s.auth_url, "state": s.state.expose() }),
        ),
        Err(e) => fail(e),
    }
}

pub async fn finish(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(provider): Path<String>,
    parts: Parts,
    raw: axum::body::Bytes,
) -> Response {
    let who = match person(&me, &auth) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let v = st.limiter.hit(&format!("mcp-login:{}", me.id), RATE);
    if !v.allowed {
        return crate::rate_limit::too_many(v, false);
    }
    let body = body_json(&raw).unwrap_or(Value::Null);
    let field = |k: &str| {
        body[k]
            .as_str()
            .filter(|s| s.len() <= 4096)
            .and_then(|s| Token::new(s.to_owned()))
    };
    let (Some(state), Some(code)) = (field("state"), field("code")) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "state and code are required",
        );
    };
    match flow::finish(&st.ctx, &who, &provider, state, code).await {
        Ok(l) => {
            audit(&st, &parts, &me, "mcp.login.connected", &l.provider).await;
            no_store(
                StatusCode::CREATED,
                json!({ "provider": l.provider, "state": l.state }),
            )
        }
        Err(e) => fail(e),
    }
}

pub async fn disconnect(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(provider): Path<String>,
    parts: Parts,
) -> Response {
    if let Err(r) = person(&me, &auth) {
        return r;
    }
    let done = async {
        let mut tx = st.ctx.pool.begin().await?;
        let hit = revoke::end_login(&mut tx, &me.id, &provider, "disconnect").await?;
        tx.commit().await?;
        Ok::<_, StoreError>(hit)
    }
    .await;
    match done {
        Ok(true) => {
            audit(&st, &parts, &me, "mcp.login.disconnected", &provider).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => json_err(StatusCode::NOT_FOUND, "not_found", "no such login"),
        Err(e) => fail(e.into()),
    }
}

pub fn routes(
    st: Arc<McpLoginState>,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<McpLoginState>>::new()
        .get("/mcp-logins", list)
        .post("/mcp-logins/{provider}/start", start)
        .post("/mcp-logins/{provider}/finish", finish)
        .delete("/mcp-logins/{provider}", disconnect)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(st),
        http: t.http,
        sockets: t.sockets,
    }
}

/// 취소 목록·안 쓰는 연결 갱신·만료 정리. 줄마다 차례를 잡으므로 서버가 여러 벌이어도 같은 일을 두 번 하지 않는다.
pub fn spawn_loop(ctx: Ctx) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut n: u32 = 0;
        loop {
            tokio::time::sleep(LOOP_EVERY).await;
            if let Err(e) = revoke::run_due(&ctx).await {
                eprintln!("mcp login revoke loop: {e}");
            }
            // 나머지는 5분마다면 넉넉하다.
            if n.is_multiple_of(60) {
                if let Err(e) = refresh::run_idle(&ctx).await {
                    eprintln!("mcp login refresh loop: {e}");
                }
                let pruned = async {
                    let mut c = ctx.pool.acquire().await?;
                    super::mcp_login_store::prune(&mut c).await
                }
                .await;
                if let Err(e) = pruned {
                    eprintln!("mcp login prune: {e}");
                }
            }
            n = n.wrapping_add(1);
        }
    })
}

/// 켜져 있고 권한·키가 다 있으면 상태를 만든다. 아니면 까닭을 적고 `None` — 길도 루프도 붙지 않는다.
pub async fn load(
    write: Option<&sqlx::PgPool>,
    trust: &Arc<crate::trust_proxy::TrustProxy>,
) -> Option<Arc<McpLoginState>> {
    if !enabled(std::env::var(SWITCH_ENV).ok().as_deref()) {
        return None;
    }
    let off = |why: String| {
        eprintln!("front: mcp login off — {why}");
        None
    };
    let Some(pool) = write else {
        return off("no write pool".into());
    };
    match crate::write::missing_in(pool, &privileges(), &[]).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => return off(format!("missing privileges {m:?}")),
        Err(e) => {
            return off(format!(
                "privilege check failed ({})",
                crate::db_trace::kind(&e)
            ));
        }
    }
    let b = match super::mcp_login_store::LoginBox::from_env(pool).await {
        Ok(Some(b)) => b,
        Ok(None) => return off("secret store has no usable key".into()),
        Err(e) => return off(e),
    };
    // 옛 키를 먼저 빼면 그 키로 봉인한 토큰은 갱신도 취소도 못 한다 — 켜지 않고 까닭을 적는다.
    let missing = async { b.missing_keys(&mut *pool.acquire().await?).await }.await;
    match missing {
        Ok(m) if m.is_empty() => {}
        Ok(m) => return off(format!("stored logins still need keys {m:?}")),
        Err(e) => return off(e.to_string()),
    }
    eprintln!("front: mcp login on");
    Some(Arc::new(McpLoginState {
        ctx: Ctx {
            pool: pool.clone(),
            b: Arc::new(b),
            wire: super::mcp_login_wire::real(),
        },
        trust: trust.clone(),
        slack_client_id: std::env::var(SLACK_CLIENT_ENV)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        limiter: RateLimiter::default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_turns_it_on() {
        assert!(enabled(Some("on")) && enabled(Some(" on ")));
        for v in [
            None,
            Some(""),
            Some("off"),
            Some("1"),
            Some("ON"),
            Some("true"),
        ] {
            assert!(!enabled(v), "{v:?}");
        }
    }

    #[test]
    fn a_pat_an_agent_and_an_operator_are_refused() {
        use crate::auth::Via;
        let me = |kind: &str| Account {
            id: "a".into(),
            handle: "h".into(),
            display_name: "H".into(),
            kind: kind.into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        };
        let auth = |via, hash: Option<&str>| Auth {
            via: Some(via),
            credential_hash: hash.map(str::to_owned),
            ..Auth::default()
        };
        assert!(person(&me("human"), &auth(Via::Session, Some("s"))).is_ok());
        assert!(person(&me("human"), &auth(Via::Session, None)).is_err());
        assert!(person(&me("human"), &auth(Via::Pat, Some("s"))).is_err());
        assert!(person(&me("agent"), &auth(Via::Session, Some("s"))).is_err());
        assert!(person(&me("agent"), &auth(Via::Operator, Some("s"))).is_err());
    }
}
