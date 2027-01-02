//! 서버가 맡는 MCP 로그인의 HTTP 길 — `HARKROOM_MCP_LOGIN=on` 이고 권한·키가 다 있을 때만 붙는다(기본 꺼짐).
//!
//! 전부 **사람의 로그인 세션**만 받는다(PAT·에이전트·오퍼레이터는 403). 답은 `no-store` 이고 토큰 값은 어느 답에도 없다.
//! - `GET /mcp-logins` — 내 연결과 취소 상태, 다시 켜야 쓸 수 있는 내 에이전트(`reenable`).
//! - `POST /mcp-logins/{provider}/start` `{port}` → `{authUrl, state}`.
//! - `POST /mcp-logins/{provider}/finish` `{state, code}` → 연결.
//! - `DELETE /mcp-logins/{provider}` — 끊기. 살아 있는 토큰 전부를 취소 목록에 넣는다.
//! - `PUT /mcp-logins/{provider}/use` `{on}` → `{changed}` — 이 도구를 서버 로그인으로 쓸지. `changed` 는 이 요청이 바꿨는가 — 앱은 자기가 켠 것만 되돌린다.
//! - `GET /mcp-logins/devices/{operatorId}` — 그 기기에 준 토큰과 거둔 결과. 남의 기기를 보는 관리자에게는 도구 이름이 없다.
//!
//! 아래 둘은 거꾸로 **오퍼레이터를 거친 에이전트 턴**만 받는다. 에이전트의 도구로는 열지 않는다.
//! - `POST /agent/mcp-tokens` `{leaseId, token, name}` → `{loginId, tokenNo, url, token, expiresAt}`.
//! - `POST /agent/mcp-tokens/rejected` `{loginId, tokenNo}` — 받은 토큰이 거절됐다.
//!
//! 아래 둘은 **오퍼레이터 자신**만 받는다.
//! - `GET /operator/mcp-logins` — 주인이 서버 로그인으로 쓰는 도구. 기기는 그 도구의 옛 로그인을 지운다.
//! - `POST /operator/mcp-logins/cleared` `{provider, accepted}` — 지웠다.
//!
//! **끄는 절차:** 책임자가 「서버 로그인 사용」을 끈다 → 기기들이 `not_server_login` 답을 받는다 → `drain` 으로 바꿔 띄운다 → 길은 닫히고 연결을 모두 끊어 취소를 보낸다 → 로그에 「drained」 가 나오면 `off` 로 바꾼다.
//! 바로 `off` 로 바꾸면 남은 토큰이 취소되지 않으므로 기동 로그에 크게 적는다.
use super::exec_combo_routes::body_json;
use super::mcp_login_flow::{self as flow, FlowError, Person};
use super::mcp_login_hand::{self as hand, Ask, Denial};
use super::mcp_login_refresh::{self as refresh, Ctx};
use super::mcp_login_revoke as revoke;
use super::mcp_login_store::{MCP_LOGIN_STORE_PRIVILEGES, StoreError, Token};
use crate::auth::{Account, Auth, RequireAccount, RequireOperator};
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

/// 턴마다 도구 둘을 청해도 넉넉하다.
const HAND_RATE: Rule = Rule {
    window_ms: 10 * 60_000,
    max: 120,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// 비우는 중 — 길은 닫고 취소만 이어 간다.
    Drain,
    On,
}

/// `on`·`drain` 말고는 모두 꺼짐이다.
pub fn mode_of(raw: Option<&str>) -> Mode {
    match raw.map(str::trim) {
        Some("on") => Mode::On,
        Some("drain") => Mode::Drain,
        _ => Mode::Off,
    }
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
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.deleted_at", "UPDATE"),
    ("account.disabled_at", "SELECT"),
    ("session.token_hash", "SELECT"),
    ("session.account_id", "SELECT"),
    ("session.expires_at", "SELECT"),
    ("session.expires_at", "UPDATE"),
    ("audit_log", "INSERT"),
    // 토큰 주기(`mcp_login_hand`).
    ("mcp_login_use", "SELECT"),
    ("mcp_login_use", "INSERT"),
    ("mcp_login_use", "DELETE"),
    ("mcp_login_device", "SELECT"),
    ("mcp_login_device", "INSERT"),
    ("mcp_login_device", "UPDATE"),
    ("mcp_login_device", "DELETE"),
    ("agent_mcp_server", "SELECT"),
    ("agent_mcp_server.enabled_by", "UPDATE"),
    ("agent_mcp_server.halted_at", "UPDATE"),
    ("agent_config", "SELECT"),
    ("agent_config.updated_at", "UPDATE"),
    ("operator", "SELECT"),
    ("operator.revoked_at", "UPDATE"),
    ("agent_assignment", "SELECT"),
    ("agent_operator_allow", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    ("secret_turn_lease.ended_at", "UPDATE"),
    ("message", "SELECT"),
    ("automation", "SELECT"),
    ("automation_run", "SELECT"),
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
    pub mode: Mode,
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
    audit_with(st, ip, me, action, provider).await;
}

async fn audit_with(
    st: &McpLoginState,
    ip: Option<String>,
    me: &Account,
    action: &str,
    provider: &str,
) {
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

/// `removed` 는 내가 지운 기기 가운데 토큰을 받은 적이 있는 것 — 취소가 모두 끝나고 하루가 지나면 뺀다.
const LIST_SQL: &str = "select jsonb_build_object( \
    'logins', coalesce((select jsonb_agg(jsonb_build_object('provider', provider, 'state', state, 'connectedAt', created_at, \
        'refreshedAt', refreshed_at, 'refreshExpiresAt', refresh_expires_at, \
        'until', (select max(k.expires_at) from mcp_login_token k where k.login_id = mcp_login.id)) order by provider) \
        from mcp_login where owner_account_id = $1::uuid and ended_at is null), '[]'), \
    'uses', coalesce((select jsonb_agg(provider order by provider) from mcp_login_use where owner_account_id = $1::uuid), '[]'), \
    'cleared', coalesce((select jsonb_agg(jsonb_build_object('provider', d.provider, 'operatorId', d.operator_id, \
        'accepted', d.accepted, 'at', d.cleared_at) order by d.provider, d.operator_id) \
        from mcp_login_device d join operator o on o.id = d.operator_id and o.owner_account_id = $1::uuid), '[]'), \
    'reenable', coalesce((select jsonb_agg(jsonb_build_object('provider', m.name, 'agentId', m.agent_id) order by m.name, m.agent_id) \
        from agent_mcp_server m join agent_config c on c.account_id = m.agent_id and c.owner_account_id = $1::uuid \
        join mcp_login_use u on u.owner_account_id = $1::uuid and u.provider = m.name \
        join account a on a.id = m.agent_id and a.deleted_at is null \
        where m.enabled_by is distinct from $1::uuid or m.halted_at is not null), '[]'), \
    'revokes', coalesce((select jsonb_agg(jsonb_build_object('provider', provider, 'what', what, 'reason', reason, \
        'operatorId', operator_id, 'state', state, 'until', expires_at, 'tries', tries) order by created_at desc) \
        from (select * from mcp_login_revoke where owner_account_id = $1::uuid order by created_at desc limit 100) r), '[]'), \
    'removed', coalesce((select jsonb_agg(jsonb_build_object('operatorId', d.id, 'name', d.name, 'at', d.revoked_at, 'tools', d.tools) \
            order by d.revoked_at desc, d.id) \
        from (select o.id, coalesce(o.label, o.name) as name, o.revoked_at, \
                     jsonb_agg(jsonb_build_object('provider', t.provider, 'state', t.state, 'until', t.until, 'tries', t.tries, \
                         'loginEnded', t.ended) order by t.provider) as tools \
                from operator o join lateral (select r.provider, \
                         case when bool_or(r.state = 'wait') then 'wait' when bool_or(r.state = 'expired') then 'expired' else 'done' end as state, \
                         max(r.expires_at) as until, max(r.tries) filter (where r.state = 'wait') as tries, \
                         bool_and(l.ended_at is not null) as ended, max(r.ended_at) as ended_at \
                    from mcp_login_revoke r join mcp_login l on l.id = r.login_id \
                   where r.owner_account_id = $1::uuid and r.what = 'access' and (r.operator_id = o.id or r.operator_id is null \
                         and exists (select 1 from mcp_login_handed h where h.operator_id = o.id and h.login_id = r.login_id and h.token_no = r.token_no)) \
                   group by r.provider) t on true \
               where o.owner_account_id = $1::uuid and o.revoked_at is not null \
               group by o.id \
              having bool_or(t.state = 'wait') or max(t.ended_at) > now() - interval '1 day') d), '[]'))::text";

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
    // 감사까지 한 일로 — 요청이 끊겨도 저장된 연결의 기록이 빠지지 않는다.
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    let done = tokio::spawn(async move {
        let r = flow::finish(&st.ctx, &who, &provider, state, code).await;
        if let Ok(l) = &r {
            audit_with(&st, ip, &me, "mcp.login.connected", &l.provider).await;
        }
        r
    });
    match done.await.unwrap_or(Err(FlowError::Upstream)) {
        Ok(l) => no_store(
            StatusCode::CREATED,
            json!({ "provider": l.provider, "state": l.state }),
        ),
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

pub async fn set_use(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(provider): Path<String>,
    parts: Parts,
    raw: axum::body::Bytes,
) -> Response {
    if let Err(r) = person(&me, &auth) {
        return r;
    }
    if super::mcp_login_provider::find(&provider).is_none() {
        return fail(FlowError::UnknownProvider);
    }
    let Some(on) = body_json(&raw).ok().and_then(|b| b["on"].as_bool()) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "on is required");
    };
    let done = async {
        let mut tx = st.ctx.pool.begin().await?;
        let hit = hand::set_use(&mut tx, &me.id, &provider, on).await?;
        tx.commit().await?;
        Ok::<_, StoreError>(hit)
    }
    .await;
    match done {
        Ok(changed) => {
            if changed {
                let action = if on {
                    "mcp.login.use_on"
                } else {
                    "mcp.login.use_off"
                };
                audit(&st, &parts, &me, action, &provider).await;
            }
            no_store(StatusCode::OK, json!({ "changed": changed }))
        }
        Err(e) => fail(e.into()),
    }
}

/// 기기 주인에게는 도구까지, 남의 기기를 보는 관리자에게는 취소하지 못한 토큰이 있는지만. 그 밖은 404.
pub async fn device(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(operator): Path<String>,
) -> Response {
    if let Err(r) = person(&me, &auth) {
        return r;
    }
    let not_found = || json_err(StatusCode::NOT_FOUND, "not_found", "no such device");
    if !super::msg_read::is_uuid(&operator) {
        return not_found();
    }
    let r = async {
        let mut c = st.ctx.pool.acquire().await?;
        let mine: Option<bool> = sqlx::query_scalar(
            "select coalesce(owner_account_id = $2::uuid, false) from operator where id = $1::uuid",
        )
        .bind(&operator)
        .bind(&me.id)
        .fetch_optional(&mut *c)
        .await?;
        match mine {
            Some(mine) if mine || me.is_admin => {
                hand::device_view(&mut c, &operator, mine).await.map(Some)
            }
            _ => Ok(None),
        }
    }
    .await;
    match r {
        Ok(Some(v)) => no_store(
            StatusCode::OK,
            serde_json::from_str(&v).unwrap_or(Value::Null),
        ),
        Ok(None) => not_found(),
        Err(e) => crate::directory::internal(e),
    }
}

/// 오퍼레이터를 거친 에이전트인가 — 그 기기의 id.
#[allow(clippy::result_large_err)] // Err 는 그대로 돌려줄 응답이다.
fn via_operator(st: &McpLoginState, me: &Account, auth: &Auth) -> Result<String, Response> {
    let op = match (&me.kind[..], auth.operator.as_ref()) {
        ("agent", Some(op)) => op.id.clone(),
        _ => {
            return Err(json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "only an agent through its operator can do this",
            ));
        }
    };
    let v = st.limiter.hit(&format!("mcp-hand:{}", me.id), HAND_RATE);
    if v.allowed {
        Ok(op)
    } else {
        Err(crate::rate_limit::too_many(v, false))
    }
}

pub async fn give(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    raw: axum::body::Bytes,
) -> Response {
    let op = match via_operator(&st, &me, &auth) {
        Ok(op) => op,
        Err(r) => return r,
    };
    let parsed = body_json(&raw)
        .ok()
        .and_then(|b| super::agent_secret_reveal::parse_body(&b));
    let Some((lease_id, token, name)) = parsed else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "leaseId, token and name are required",
        );
    };
    let ask = Ask {
        agent_id: &me.id,
        operator_id: &op,
        lease_id: &lease_id,
        lease_token_hash: &crate::auth::hash_token(&token),
        name: &name,
    };
    match hand::give(&st.ctx, ask).await {
        Ok(Ok(h)) => no_store(
            StatusCode::OK,
            json!({ "loginId": h.login_id, "tokenNo": h.token_no, "url": h.url,
                "token": h.token.expose(), "expiresAt": h.expires_at }),
        ),
        Ok(Err(d)) => {
            let s = match d {
                Denial::NotServerLogin => StatusCode::NOT_FOUND,
                Denial::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::FORBIDDEN,
            };
            let text = format!("token not given: {}", d.code());
            super::agent_secret_reveal::no_store(json_err(s, d.code(), &text))
        }
        Err(e) => fail(e.into()),
    }
}

pub async fn moved(
    State(st): State<Arc<McpLoginState>>,
    RequireOperator(op, _): RequireOperator,
) -> Response {
    match hand::moved_for(&st.ctx.pool, &op.id).await {
        Ok(v) => no_store(
            StatusCode::OK,
            serde_json::from_str(&v).unwrap_or(Value::Null),
        ),
        Err(e) => crate::directory::internal(e),
    }
}

pub async fn cleared(
    State(st): State<Arc<McpLoginState>>,
    RequireOperator(op, _): RequireOperator,
    raw: axum::body::Bytes,
) -> Response {
    let b = body_json(&raw).unwrap_or(Value::Null);
    let Some(p) = b["provider"]
        .as_str()
        .and_then(super::mcp_login_provider::find)
    else {
        return fail(FlowError::UnknownProvider);
    };
    match hand::device_cleared(&st.ctx.pool, &op.id, p.key, b["accepted"].as_bool()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => crate::directory::internal(e),
    }
}

/// 언제나 204 — 갱신했는지는 알리지 않는다.
pub async fn rejected(
    State(st): State<Arc<McpLoginState>>,
    RequireAccount(me, auth): RequireAccount,
    raw: axum::body::Bytes,
) -> Response {
    let op = match via_operator(&st, &me, &auth) {
        Ok(op) => op,
        Err(r) => return r,
    };
    let b = body_json(&raw).unwrap_or(Value::Null);
    let id = b["loginId"]
        .as_str()
        .filter(|s| super::msg_read::is_uuid(s));
    let (Some(id), Some(no)) = (id, b["tokenNo"].as_i64()) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "loginId and tokenNo are required",
        );
    };
    if let Err(e) = refresh::on_rejected(&st.ctx, id, no, &op).await {
        eprintln!("mcp login rejected report: {e}");
    }
    StatusCode::NO_CONTENT.into_response()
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
        .put("/mcp-logins/{provider}/use", set_use)
        .get("/mcp-logins/devices/{operatorId}", device)
        .get("/operator/mcp-logins", moved)
        .post("/operator/mcp-logins/cleared", cleared)
        .post("/agent/mcp-tokens", give)
        .post("/agent/mcp-tokens/rejected", rejected)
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
/// 비우는 중이면 연결을 끊고 취소만 이어 간다.
pub fn spawn_loop(ctx: Ctx, mode: Mode) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut n: u32 = 0;
        loop {
            tokio::time::sleep(LOOP_EVERY).await;
            if mode == Mode::Drain && n.is_multiple_of(12) {
                match hand::drain(&ctx).await {
                    Ok(0) => eprintln!("front: mcp login drained — safe to turn off"),
                    Ok(left) => eprintln!("front: mcp login draining — {left} revokes left"),
                    Err(e) => eprintln!("front: mcp login drain: {e}"),
                }
            }
            // 첫 바퀴에 꺼져 있던 동안의 것을 메운다. 그 뒤는 꺼진 다른 서버가 놓친 것이다.
            if n.is_multiple_of(60)
                && let Err(e) = revoke::catch_up(&ctx.pool).await
            {
                eprintln!("mcp login catch up: {e}");
            }
            if let Err(e) = revoke::run_due(&ctx).await {
                eprintln!("mcp login revoke loop: {e}");
            }
            // 나머지는 5분마다면 넉넉하다.
            if n.is_multiple_of(60) {
                if mode == Mode::On
                    && let Err(e) = refresh::run_idle(&ctx).await
                {
                    eprintln!("mcp login refresh loop: {e}");
                }
                let pruned = async {
                    let mut c = ctx.pool.acquire().await?;
                    flow::prune(&mut c).await?;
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

/// 켜져 있고 권한·키가 다 있으면 상태를 만든다. 아니면 `None` — 길도 루프도 붙지 않고, 꺼져 있는 동안 켠 사람을 비워 둔다.
pub async fn load(
    write: Option<&sqlx::PgPool>,
    trust: &Arc<crate::trust_proxy::TrustProxy>,
) -> Option<Arc<McpLoginState>> {
    let st = try_load(write, trust).await;
    if st.is_none()
        && let Some(pool) = write
    {
        hand::spawn_forget_enabled(pool.clone());
    }
    st
}

async fn try_load(
    write: Option<&sqlx::PgPool>,
    trust: &Arc<crate::trust_proxy::TrustProxy>,
) -> Option<Arc<McpLoginState>> {
    let mode = mode_of(std::env::var(SWITCH_ENV).ok().as_deref());
    if mode == Mode::Off {
        // 비우지 않고 껐으면 알린다. 권한이 없어 못 읽는 것은 켠 적이 없다는 뜻이다.
        if let Some(pool) = write {
            let left: Result<bool, _> = sqlx::query_scalar(
                "select exists (select 1 from mcp_login where ended_at is null) \
                     or exists (select 1 from mcp_login_revoke where state = 'wait')",
            )
            .fetch_one(pool)
            .await;
            if let Ok(true) = left {
                eprintln!(
                    "front: mcp login off with live logins or pending revokes — set {SWITCH_ENV}=drain first"
                );
            }
        }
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
    revoke::activate();
    eprintln!("front: mcp login {mode:?}");
    Some(Arc::new(McpLoginState {
        mode,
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
        assert_eq!(mode_of(Some(" on ")), Mode::On);
        assert_eq!(mode_of(Some("drain")), Mode::Drain);
        for v in [
            None,
            Some(""),
            Some("off"),
            Some("1"),
            Some("ON"),
            Some("true"),
        ] {
            assert_eq!(mode_of(v), Mode::Off, "{v:?}");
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
