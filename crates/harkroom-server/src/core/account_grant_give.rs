//! S5.4 — grant 주기. TS `routes/grantRoutes.ts` 의 `PUT /accounts/:id/grants` 를 옮긴다.
//!
//! - 순서는 TS 와 같다: `requireAccount`(401) → 경로 zod(400) → 본문 zod(400 `bad_request`) → api.call 전용 칸(400)
//!   → `member.reset_password`(400 `not_grantable`) → capability 별 판정 → 대상 없음 404 → 전 값 읽기 → upsert
//!   → 감사 `grant.given`/`grant.updated {changed?, capability, scope, expiresAt, allowAgentCause?}` → `grant.changed` → 200 `{grants}`.
//! - `tool.allow` 는 여기서 판정한다(규칙 정규형은 `harkroom_proto::tool_rules::validate_tool_rule`, 사람 세션·소유자·만료 상한).
//! - `api.call` 도 여기서 판정한다(`checkApiGrant`·`parseLimits` — 연결 주인·메서드 부분집합·쓰기 만료 30일).
//! - 알려진 차이: zod 실패의 `message` 는 TS 가 zod issue JSON 이다 — 여기서는 `"body"`. `repo:` scope 길이는
//!   UTF-16 단위가 아니라 문자 수로 센다.
//! - 쓰기 권한은 [`ACCOUNT_GRANT_GIVE_PRIVILEGES`] — 없으면 `main.rs` 가 이 줄을 붙이지 않아 TS 에 남는다.
use super::readiness::Gate;
use crate::auth::{Account, RequireAccount};
use crate::core::mcp::grant_writes::repo_grant_scope;
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, BODY_LIMIT, Body, emit_event, record_audit};
use axum::body::to_bytes;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;

/// `grant select (account_id, owner_account_id) on agent_config`, `grant select (id, kind) on account`,
/// `grant select (account_id, capability, scope, expires_at, limits, write_needs_human_cause, delegate_depth,
///  allow_agent_cause, suspended_at, granted_by, parent_grant_id, granted_at, id, suspend_reason), insert, update on account_grant`,
/// `grant insert (action, actor_id, actor_handle, target, ip, detail) on audit_log` (+ 이벤트 outbox).
pub const ACCOUNT_GRANT_GIVE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account_grant", "SELECT"),
    ("account_grant", "INSERT"),
    ("account_grant", "UPDATE"),
    // api.call — 연결 주인·허용 메서드.
    ("api_connector.id", "SELECT"),
    ("api_connector.owner_account_id", "SELECT"),
    ("api_connector.methods", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

/// 허가 한 줄 쓰기 — 있으면 덮는다.
pub const GIVE_SQL: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause, limits, delegate_depth, write_needs_human_cause) \
         values ($1::uuid, $2, $3, $4::uuid, $5::timestamptz, $6, $7::jsonb, $8, $9) \
         on conflict on constraint account_grant_pkey do update \
           set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, \
               allow_agent_cause = excluded.allow_agent_cause, limits = excluded.limits, \
               delegate_depth = excluded.delegate_depth, parent_grant_id = null, \
               write_needs_human_cause = excluded.write_needs_human_cause, \
               suspended_at = null, suspend_reason = null";
/// [`GIVE_SQL`] 의 시킨 사람 판($10, [`super::grant_key`]).
pub const GIVE_FOR_PRINCIPAL_SQL: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause, limits, delegate_depth, write_needs_human_cause, principal_id) \
         values ($1::uuid, $2, $3, $4::uuid, $5::timestamptz, $6, $7::jsonb, $8, $9, $10::uuid) \
         on conflict on constraint account_grant_pkey do update \
           set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, \
               allow_agent_cause = excluded.allow_agent_cause, limits = excluded.limits, \
               delegate_depth = excluded.delegate_depth, parent_grant_id = null, \
               write_needs_human_cause = excluded.write_needs_human_cause, \
               suspended_at = null, suspend_reason = null";

/// 같은 규칙($4 허가)의 다른 줄 가운데 방금 준 기한($3)보다 오래 사는 것만 그 기한으로 줄인다 — 늘리거나 준 사람을 바꾸지 않는다.
const SAME_RULE_SQL: &str = "update account_grant set expires_at = $3::timestamptz \
     where account_id = $1::uuid and capability = $4 and scope = $2 \
       and (expires_at is null or expires_at > $3::timestamptz)";

pub struct AccountGrantGiveState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct GrantBody {
    capability: String,
    scope: String,
    /// `None` = 칸 없음, `Some(None)` = `null`, `Some(Some(s))` = 원문.
    expires_at: Option<Option<String>>,
    allow_agent_cause: Option<bool>,
    has_limits: bool,
    /// `limits` 원문(api.call 이 `parseLimits` 로 판정한다).
    limits: Option<Value>,
    delegate_depth: Option<i64>,
    write_needs_human_cause: Option<bool>,
}

fn hex36(s: &str) -> bool {
    s.len() == 36
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase() || b == b'-')
}

/// grantBody 의 scope 정규식.
pub(crate) fn scope_ok(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    for p in ["channel:", "team:", "agent:", "connector:"] {
        if let Some(r) = s.strip_prefix(p)
            && hex36(r)
        {
            return true;
        }
    }
    if let Some(r) = s.strip_prefix("repo:") {
        let n = r.chars().count();
        if (3..=201).contains(&n) && !r.chars().any(char::is_whitespace) {
            return true;
        }
    }
    if let Some(r) = s.strip_prefix("tool:")
        && r.len() > 37
        && r.is_char_boundary(36)
        && hex36(&r[..36])
        && r.as_bytes()[36] == b':'
    {
        let rule = &r[37..];
        let n = rule.chars().count();
        if (1..=300).contains(&n) && !rule.contains('\n') {
            return true;
        }
    }
    false
}

/// zod `z.string().datetime()`(오프셋 없이 `Z` 만).
fn zod_datetime_z(s: &str) -> bool {
    s.ends_with('Z') && crate::write::zod_datetime_offset(s).is_ok()
}

/// `grantBody.safeParse(req.body ?? {})`.
pub(crate) fn parse_body(body: &Body) -> Option<GrantBody> {
    let empty = Map::new();
    let m = match body {
        Body::None | Body::Json(Value::Null) => &empty,
        Body::Json(Value::Object(m)) => m,
        _ => return None,
    };
    let capability = match m.get("capability") {
        Some(Value::String(c)) if crate::perm::CAPABILITIES.contains(&c.as_str()) => c.clone(),
        _ => return None,
    };
    let scope = match m.get("scope") {
        None => String::new(),
        Some(Value::String(s)) if scope_ok(s) => s.clone(),
        _ => return None,
    };
    let expires_at = match m.get("expiresAt") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if zod_datetime_z(s) => Some(Some(s.clone())),
        _ => return None,
    };
    let opt_bool = |k: &str| -> Result<Option<bool>, ()> {
        match m.get(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            _ => Err(()),
        }
    };
    let allow_agent_cause = opt_bool("allowAgentCause").ok()?;
    let write_needs_human_cause = opt_bool("writeNeedsHumanCause").ok()?;
    let delegate_depth = match m.get("delegateDepth") {
        None => None,
        Some(Value::Number(n)) => {
            let f = n.as_f64()?;
            if f.fract() != 0.0 || !(0.0..=2.0).contains(&f) {
                return None;
            }
            Some(f as i64)
        }
        _ => return None,
    };
    Some(GrantBody {
        capability,
        scope,
        expires_at,
        allow_agent_cause,
        has_limits: m.contains_key("limits"),
        limits: m.get("limits").cloned(),
        delegate_depth,
        write_needs_human_cause,
    })
}

fn err(s: StatusCode, code: &str, msg: &str) -> Response {
    json_err(s, code, msg)
}

/// `select c.owner_account_id … where c.account_id = $1 and a.kind = 'agent'` — 행 없음 `None`, 소유자 없음 `Some(None)`.
async fn agent_owner(pool: &PgPool, id: &str) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "select c.owner_account_id::text from agent_config c join account a on a.id = c.account_id \
         where c.account_id = $1::uuid and a.kind = 'agent'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `checkMergeGrant` — 맞으면 정규화한 scope.
#[allow(clippy::result_large_err)]
async fn check_merge(
    pool: &PgPool,
    me: &Account,
    id: &str,
    scope: &str,
    cap: &str,
) -> Result<String, Response> {
    let rest = if scope.len() >= 5
        && scope.is_char_boundary(5)
        && scope[..5].eq_ignore_ascii_case("repo:")
    {
        &scope[5..]
    } else {
        scope
    };
    let normalized = if scope.is_empty() {
        None
    } else {
        repo_grant_scope(rest)
    };
    let Some(normalized) = normalized else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_scope",
            &format!(
                "{cap} 의 scope 는 repo:<owner>/<name> 또는 조직 전체 repo:<owner>/* 하나다 — 전역(빈 scope)·부분 패턴은 없다"
            ),
        ));
    };
    if me.kind != "human" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            &format!("{cap} 는 사람만 줄 수 있다"),
        ));
    }
    match agent_owner(pool, id).await {
        Err(e) => Err(internal(e)),
        Ok(None) => Err(err(
            StatusCode::NOT_FOUND,
            "not_found",
            &format!("{cap} 는 에이전트에게만 준다"),
        )),
        Ok(Some(o)) if o.as_deref() != Some(me.id.as_str()) => Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            &format!("{cap} 는 그 에이전트의 소유자만 준다"),
        )),
        Ok(Some(_)) => Ok(normalized),
    }
}

/// `secretCreateOwner`.
/// `cap` 은 문구 머리 — `tool.allow` 는 TS 가 `message.replace('secret.create', 'tool.allow')` 로 같은 문구를 쓴다.
#[allow(clippy::result_large_err)]
async fn check_secret_owner(
    pool: &PgPool,
    me: &Account,
    id: &str,
    cap: &str,
) -> Result<(), Response> {
    if me.kind != "human" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            &format!("{cap} 는 사람만 준다"),
        ));
    }
    match agent_owner(pool, id).await {
        Err(e) => Err(internal(e)),
        Ok(None) => Err(err(
            StatusCode::NOT_FOUND,
            "not_found",
            &format!("{cap} 는 에이전트에게만 준다"),
        )),
        Ok(Some(o)) if o.as_deref() != Some(me.id.as_str()) => Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            &format!("{cap} 는 그 에이전트의 소유자만 준다"),
        )),
        Ok(Some(_)) => Ok(()),
    }
}

/// 설정 화면 `tool.allow` 의 만료 상한(30일 + 1분 여유) — TS `TOOL_RULE_CAPPED_EXPIRY_MS`.
const TOOL_RULE_CAPPED_EXPIRY_MS: i64 = 30 * 86_400_000 + 60_000;
/// TS `TOOL_RULE_EXPIRY_CAPPED_WARNINGS`.
const TOOL_RULE_EXPIRY_CAPPED_WARNINGS: &[&str] = &[
    "runs_arbitrary",
    "executes_in_workload",
    "mutates_remote",
    "unclassified",
];

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `Date.parse(expiresAt)` — zod 를 이미 통과한 값.
fn expires_ms(s: &str) -> Option<i64> {
    let iso = iso(s)?;
    chrono::DateTime::parse_from_rfc3339(&iso)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// `tool.allow` 판정 — TS 와 같은 순서: scope 꼴·규칙 정규형(400 `bad_scope`) → 사람 세션(403) → 소유자(`secretCreateOwner`)
/// → 위험 경고면 만료 필수·30일 안 → 지난 만료(400).
#[allow(clippy::result_large_err)]
async fn check_tool_allow(
    pool: &PgPool,
    me: &Account,
    auth: &crate::auth::Auth,
    id: &str,
    b: &GrantBody,
) -> Result<(), Response> {
    use harkroom_proto::tool_rules::{ToolRuleVerdict, validate_tool_rule};
    let parsed = crate::core::mcp::reads4::parse_tool_scope(&b.scope);
    let warnings = match parsed.map(|(_, rule)| (rule, validate_tool_rule(rule))) {
        Some((
            rule,
            ToolRuleVerdict::Ok {
                rule: norm,
                warnings,
                ..
            },
        )) if norm == rule && b.allow_agent_cause.is_none() => warnings,
        _ => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "bad_scope",
                "tool.allow 의 scope 는 tool:<channelId>:<정규화한 규칙> 이고 넓은 규칙은 받지 않는다",
            ));
        }
    };
    if auth.via != Some(crate::auth::Via::Session) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "tool.allow 는 앱에 로그인한 소유자만 준다",
        ));
    }
    check_secret_owner(pool, me, id, "tool.allow").await?;
    // 여기서는 위치를 모른다 — 위치에 묶어야 하는 규칙은 명령을 청한 카드에서만 7일을 준다.
    if super::grant_place::on(id)
        && parsed.is_some_and(|(_, r)| super::grant_place::need(r) != super::grant_place::Need::No)
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_scope",
            "이 규칙은 실행하는 위치에 따라 다른 일을 해서 여기서 줄 수 없다 — 에이전트가 그 명령을 청한 카드에서 허락한다",
        ));
    }
    let exp = b.expires_at.clone().flatten();
    let exp_ms = exp.as_deref().and_then(expires_ms);
    if warnings
        .iter()
        .any(|w| TOOL_RULE_EXPIRY_CAPPED_WARNINGS.contains(w))
    {
        if exp.is_none() {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "tool_rule_needs_expiry",
                "이 규칙은 위험 경고가 붙어 만료가 필수다(30일 안)",
            ));
        }
        if exp_ms.is_some_and(|t| t > now_ms() + TOOL_RULE_CAPPED_EXPIRY_MS) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "tool_rule_expiry_too_long",
                "위험 경고가 붙은 규칙의 만료는 30일 안이다",
            ));
        }
    }
    if exp_ms.is_some_and(|t| t <= now_ms()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "만료가 이미 지났다",
        ));
    }
    Ok(())
}

/// `CONNECTOR_SCOPE_RE` 의 id 부분 — 소문자 uuid 꼴.
fn lower_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

/// TS `API_METHODS`.
const API_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];
/// 쓰기 api.call 의 만료 상한 — TS `WRITE_MAX_MS`.
const WRITE_MAX_MS: i64 = 30 * 86_400_000 + 60_000;

/// `parseLimits` — 맞으면 `{methods, pathPrefix}`(methods 는 처음 나온 순서로 하나씩).
fn parse_limits(raw: Option<&Value>, connector_methods: &[String]) -> Result<Value, String> {
    let Some(Value::Object(o)) = raw else {
        return Err("limits 가 필요하다 — {methods, pathPrefix}".into());
    };
    let extra: Vec<&str> = o
        .keys()
        .map(String::as_str)
        .filter(|k| *k != "methods" && *k != "pathPrefix")
        .collect();
    if !extra.is_empty() {
        return Err(format!("받지 않는 limits 칸: {}", extra.join(", ")));
    }
    let Some(Value::Array(methods)) = o.get("methods") else {
        return Err("limits.methods 가 비었다".into());
    };
    if methods.is_empty() {
        return Err("limits.methods 가 비었다".into());
    }
    let mut ms: Vec<String> = Vec::new();
    for m in methods {
        // `String(m)` — 글이 아니면 JSON 꼴이 메서드 목록에 없으므로 아래에서 거절된다.
        let s = m.as_str().map_or_else(|| m.to_string(), str::to_string);
        if !ms.contains(&s) {
            ms.push(s);
        }
    }
    if !ms.iter().all(|m| API_METHODS.contains(&m.as_str())) {
        return Err("limits.methods 에 모르는 메서드가 있다".into());
    }
    if !ms.iter().all(|m| connector_methods.contains(m)) {
        return Err("연결이 허용하지 않은 메서드다".into());
    }
    match o.get("pathPrefix") {
        Some(Value::String(p))
            if super::connectors_upsert::safe_path(p) && !p.contains('?') && !p.contains('%') =>
        {
            Ok(json!({ "methods": ms, "pathPrefix": p }))
        }
        _ => Err("limits.pathPrefix 는 / 로 시작하는 안전한 경로다".into()),
    }
}

/// `checkApiGrant` — 맞으면 정규화한 limits.
#[allow(clippy::result_large_err)]
async fn check_api(
    pool: &PgPool,
    me: &Account,
    id: &str,
    b: &GrantBody,
) -> Result<Value, Response> {
    let connector = b
        .scope
        .strip_prefix("connector:")
        .filter(|rest| lower_uuid(rest))
        .map(str::to_string);
    let Some(connector) = connector else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_scope",
            "api.call 의 scope 는 connector:<id> 하나다 — 전역은 없다",
        ));
    };
    if b.allow_agent_cause.is_some() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "allowAgentCause 는 repo.merge 전용이다",
        ));
    }
    if me.kind != "human" {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "api.call 은 사람만 준다",
        ));
    }
    match agent_owner(pool, id).await {
        Err(e) => return Err(internal(e)),
        Ok(None) => {
            return Err(err(
                StatusCode::NOT_FOUND,
                "not_found",
                "api.call 은 에이전트에게만 준다",
            ));
        }
        Ok(Some(o)) if o.as_deref() != Some(me.id.as_str()) => {
            return Err(err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "api.call 은 그 에이전트의 소유자만 준다",
            ));
        }
        Ok(Some(_)) => {}
    }
    let conn: Option<(String, Vec<String>)> = sqlx::query_as(
        "select owner_account_id::text, methods from api_connector where id = $1::uuid",
    )
    .bind(&connector)
    .fetch_optional(pool)
    .await
    .map_err(internal)?;
    let Some((owner, methods)) = conn else {
        return Err(err(
            StatusCode::NOT_FOUND,
            "no_connector",
            "그런 API 연결이 없다",
        ));
    };
    if owner != me.id {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "내 API 연결만 줄 수 있다",
        ));
    }
    let limits = parse_limits(b.limits.as_ref(), &methods)
        .map_err(|m| err(StatusCode::BAD_REQUEST, "bad_limits", &m))?;
    let writes = limits["methods"]
        .as_array()
        .is_some_and(|ms| ms.iter().any(|m| m.as_str() != Some("GET")));
    if writes && b.expires_at.is_none() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "write_needs_expiry",
            "쓰기 메서드가 있는 api.call 은 만료(날짜 또는 무기한 null)를 명시한다",
        ));
    }
    let exp_ms = b
        .expires_at
        .clone()
        .flatten()
        .as_deref()
        .and_then(expires_ms);
    if writes && exp_ms.is_some_and(|t| t > now_ms() + WRITE_MAX_MS) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "write_expiry_too_long",
            "쓰기 메서드가 있는 api.call 의 만료는 30일 안이다",
        ));
    }
    if exp_ms.is_some_and(|t| t <= now_ms()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "만료가 이미 지났다",
        ));
    }
    Ok(limits)
}

/// `new Date(s).toISOString()` — 이미 zod 를 통과한 값.
fn iso(s: &str) -> Option<String> {
    crate::write::zod_datetime_offset(s).ok().flatten()
}

/// `PUT /accounts/{id}/grants`.
pub async fn put_grants(
    State(st): State<Arc<AccountGrantGiveState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    ConnectInfo(_peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let (parts, raw) = req.into_parts();
    let bytes = match to_bytes(raw, BODY_LIMIT).await {
        Ok(b) => b,
        Err(_) => {
            return err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "fst_err_ctp_body_too_large",
                "Request body is too large",
            );
        }
    };
    let body = match crate::write::fastify_body(&parts.headers, &bytes) {
        Ok(b) => b,
        Err(r) => return r,
    };
    // fastify 는 본문을 preHandler 보다 먼저 읽는다 — 본문 거절(413·415·JSON)이 경로 zod 보다 앞선다.
    if !is_zod_uuid(&id) {
        return err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let Some(b) = parse_body(&body) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "body");
    };
    let cap = b.capability.as_str();
    if cap != "api.call"
        && (b.has_limits || b.delegate_depth.is_some() || b.write_needs_human_cause.is_some())
    {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "limits·delegateDepth·writeNeedsHumanCause 는 api.call 전용이다",
        );
    }
    if cap == "member.reset_password" {
        return err(
            StatusCode::BAD_REQUEST,
            "not_grantable",
            "member.reset_password 는 owner·admin 역할로만 갖는다",
        );
    }
    let mut scope = b.scope.clone();
    let allow = b.allow_agent_cause;
    let mut limits: Option<Value> = None;
    if cap == "api.call" {
        match check_api(&st.write, &me, &id, &b).await {
            Ok(l) => limits = Some(l),
            Err(r) => return r,
        }
    } else if cap == "repo.merge" || cap == "repo.read" {
        if cap == "repo.read" && allow.is_some() {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "allowAgentCause 는 repo.merge 전용이다",
            );
        }
        match check_merge(&st.write, &me, &id, &scope, cap).await {
            Ok(s) => scope = s,
            Err(r) => return r,
        }
    } else if cap == "tool.allow" {
        if let Err(r) = check_tool_allow(&st.write, &me, &auth, &id, &b).await {
            return r;
        }
    } else if cap == "secret.create" {
        if !scope.is_empty() || allow.is_some() {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_scope",
                "secret.create 의 scope 는 빈 값 하나다",
            );
        }
        if let Err(r) = check_secret_owner(&st.write, &me, &id, "secret.create").await {
            return r;
        }
    } else {
        if !me.is_admin {
            return err(StatusCode::FORBIDDEN, "forbidden", "grant 는 admin 만 준다");
        }
        if scope.starts_with("repo:")
            || scope.starts_with("connector:")
            || scope.starts_with("tool:")
            || allow.is_some()
        {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "repo: scope 는 repo.merge·repo.read 전용, allowAgentCause 는 repo.merge 전용이다",
            );
        }
    }
    // 시킨 사람별로 가를 때 설정 화면에서 준 도구·머지 허가는 준 사람 자신의 일에 쓰는 줄이다. 그 칸을 확인하기 전이면 주지 않는다.
    let keyed = matches!(cap, "tool.allow" | "repo.merge");
    let key = if keyed {
        super::grant_key::gate(&id)
    } else {
        Gate::Off
    };
    if key == Gate::Waiting {
        return err(
            StatusCode::CONFLICT,
            "not_grantable",
            super::merge_denial_grant::NOT_READY,
        );
    }
    match sqlx::query_scalar::<_, i32>("select 1 from account where id = $1::uuid")
        .bind(&id)
        .fetch_optional(&st.write)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => return err(StatusCode::NOT_FOUND, "not_found", "그런 계정이 없다"),
        Err(e) => return internal(e),
    }
    type Before = (
        Option<String>,
        Option<Value>,
        bool,
        i32,
        bool,
        bool,
        String,
        Option<String>,
    );
    let before: Option<Before> = match sqlx::query_as(
        "select to_char(expires_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), limits, \
                write_needs_human_cause, delegate_depth, allow_agent_cause, suspended_at is not null, \
                granted_by::text, parent_grant_id::text \
           from account_grant where account_id = $1::uuid and capability = $2 and scope = $3 \
          order by account_grant.expires_at desc nulls first limit 1",
    )
    .bind(&id)
    .bind(cap)
    .bind(&scope)
    .fetch_optional(&st.write)
    .await
    {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    let expires: Option<String> = b.expires_at.clone().flatten();
    let allow_v = allow.unwrap_or(false);
    let api = cap == "api.call";
    let delegate_depth: i64 = if api {
        b.delegate_depth.unwrap_or(0)
    } else {
        0
    };
    let after_wnh = api && b.write_needs_human_cause.unwrap_or(false);
    let principal = (key == Gate::Open).then_some(me.id.as_str());
    let q = match principal {
        Some(_) => GIVE_FOR_PRINCIPAL_SQL,
        None => GIVE_SQL,
    };
    let mut q = sqlx::query(q)
        .bind(&id)
        .bind(cap)
        .bind(&scope)
        .bind(&me.id)
        .bind(&expires)
        .bind(allow_v)
        .bind(limits.as_ref().map(Value::to_string))
        .bind(i32::try_from(delegate_depth).unwrap_or(0))
        .bind(after_wnh);
    if let Some(p) = principal {
        q = q.bind(p);
    }
    if let Err(e) = q.execute(&st.write).await {
        return internal(e);
    }
    // 가르지 않을 때도 시킨 사람별 줄이 남아 있을 수 있다 — 화면에서 줄인 기한보다 오래 사는 줄이 없게 한다.
    if keyed
        && principal.is_none()
        && let Err(e) = sqlx::query(SAME_RULE_SQL)
            .bind(&id)
            .bind(&scope)
            .bind(&expires)
            .bind(cap)
            .execute(&st.write)
            .await
    {
        return internal(e);
    }
    let mut detail = Map::new();
    if let Some((b_exp, b_lim, b_wnh, b_dd, b_aac, b_susp, b_by, b_parent)) = &before {
        let mut changed = Map::new();
        let after_exp = expires.as_deref().and_then(iso);
        if *b_exp != after_exp {
            changed.insert("expiresAt".into(), json!([b_exp, after_exp]));
        }
        let b_lim = b_lim.clone().unwrap_or(Value::Null);
        let a_lim = limits.clone().unwrap_or(Value::Null);
        if b_lim != a_lim {
            changed.insert("limits".into(), json!([b_lim, a_lim]));
        }
        if *b_wnh != after_wnh {
            changed.insert("writeNeedsHumanCause".into(), json!([b_wnh, after_wnh]));
        }
        if i64::from(*b_dd) != delegate_depth {
            changed.insert("delegateDepth".into(), json!([b_dd, delegate_depth]));
        }
        if *b_aac != allow_v {
            changed.insert("allowAgentCause".into(), json!([b_aac, allow_v]));
        }
        if *b_susp {
            changed.insert("suspended".into(), json!([true, false]));
        }
        if *b_by != me.id {
            changed.insert("grantedBy".into(), json!([b_by, me.id]));
        }
        if b_parent.is_some() {
            changed.insert("parentGrantId".into(), json!([b_parent, Value::Null]));
        }
        detail.insert("changed".into(), Value::Object(changed));
    }
    detail.insert("capability".into(), json!(cap));
    detail.insert("scope".into(), json!(scope));
    detail.insert("expiresAt".into(), json!(expires));
    if cap == "repo.merge" {
        detail.insert("allowAgentCause".into(), json!(allow_v));
    }
    if api {
        detail.insert("limits".into(), limits.clone().unwrap_or(Value::Null));
        detail.insert("delegateDepth".into(), json!(delegate_depth));
        detail.insert("writeNeedsHumanCause".into(), json!(after_wnh));
        // 무기한 쓰기를 감사 한 줄로 셀 수 있게(security 설계 5). TS 는 `expiresAt === null` — 칸 없음은 아니다.
        let writes = limits
            .as_ref()
            .and_then(|l| l.get("methods"))
            .and_then(Value::as_array)
            .is_some_and(|ms| ms.iter().any(|m| m.as_str() != Some("GET")));
        if writes && matches!(b.expires_at, Some(None)) {
            detail.insert("writeNoExpiry".into(), json!(true));
        }
    }
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action: if before.is_some() {
                "grant.updated"
            } else {
                "grant.given"
            },
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&id),
            ip: ip.as_deref(),
            detail: Value::Object(detail),
        },
    )
    .await;
    let ev = json!({ "type": "grant.changed", "accountId": id, "audience": "all" });
    match st.write.acquire().await {
        Ok(mut conn) => {
            if let Err(e) = emit_event(&mut conn, &ev).await {
                eprintln!(
                    "front: grant.changed event failed: {}",
                    crate::db_trace::kind(&e)
                );
            }
        }
        Err(e) => eprintln!(
            "front: grant.changed event failed: {}",
            crate::db_trace::kind(&e)
        ),
    }
    match sqlx::query_scalar::<_, String>(crate::core::account_grants_read::GRANTS_SQL)
        .bind(&id)
        .fetch_one(&st.write)
        .await
    {
        Ok(rows) => json_ok(format!("{{\"grants\":{rows}}}")),
        Err(e) => internal(e),
    }
}

pub fn routes(
    st: AccountGrantGiveState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AccountGrantGiveState>>::new()
        .put("/accounts/{id}/grants", put_grants)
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
        router: t.router.with_state(Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: &str = "0b5c6f1e-1d2a-4c3b-8e9f-0a1b2c3d4e5f";

    #[test]
    fn scope_regex() {
        assert!(scope_ok(""));
        assert!(scope_ok(&format!("channel:{U}")));
        assert!(!scope_ok(&format!("channel:{}", U.to_uppercase())));
        assert!(scope_ok("repo:a/b"));
        assert!(!scope_ok("repo:a b/c"));
        assert!(!scope_ok("repo:ab"));
        assert!(scope_ok(&format!("tool:{U}:Bash(git status)")));
        assert!(!scope_ok(&format!("tool:{U}:")));
        assert!(!scope_ok("global"));
    }

    #[test]
    fn body_shape() {
        let ok = parse_body(&Body::Json(
            json!({"capability": "repo.merge", "scope": "repo:a/b"}),
        ))
        .unwrap();
        assert_eq!(ok.scope, "repo:a/b");
        assert_eq!(ok.expires_at, None);
        assert!(parse_body(&Body::Json(json!({"capability": "nope"}))).is_none());
        assert!(parse_body(&Body::None).is_none());
        let e = parse_body(&Body::Json(
            json!({"capability": "repo.merge", "expiresAt": null}),
        ))
        .unwrap();
        assert_eq!(e.expires_at, Some(None));
        assert!(
            parse_body(&Body::Json(
                json!({"capability": "repo.merge", "expiresAt": "2026-01-01T00:00:00+09:00"})
            ))
            .is_none()
        );
        assert!(
            parse_body(&Body::Json(
                json!({"capability": "repo.merge", "expiresAt": "2026-01-01T00:00:00Z"})
            ))
            .is_some()
        );
        assert!(
            parse_body(&Body::Json(
                json!({"capability": "api.call", "delegateDepth": 3})
            ))
            .is_none()
        );
        assert!(
            parse_body(&Body::Json(
                json!({"capability": "api.call", "delegateDepth": 1.5})
            ))
            .is_none()
        );
        assert_eq!(
            parse_body(&Body::Json(
                json!({"capability": "api.call", "delegateDepth": 2})
            ))
            .unwrap()
            .delegate_depth,
            Some(2)
        );
        assert!(parse_body(&Body::Text("x".into())).is_none());
    }

    #[test]
    fn limits_shape() {
        let cm = vec!["GET".to_string(), "POST".to_string()];
        assert_eq!(
            parse_limits(
                Some(&json!({"methods": ["GET", "GET", "POST"], "pathPrefix": "/v1"})),
                &cm
            ),
            Ok(json!({"methods": ["GET", "POST"], "pathPrefix": "/v1"}))
        );
        assert_eq!(
            parse_limits(None, &cm),
            Err("limits 가 필요하다 — {methods, pathPrefix}".to_string())
        );
        assert_eq!(
            parse_limits(
                Some(&json!({"methods": ["DELETE"], "pathPrefix": "/v1"})),
                &cm
            ),
            Err("연결이 허용하지 않은 메서드다".to_string())
        );
        assert_eq!(
            parse_limits(
                Some(&json!({"methods": ["GET"], "pathPrefix": "/v1?x"})),
                &cm
            ),
            Err("limits.pathPrefix 는 / 로 시작하는 안전한 경로다".to_string())
        );
        assert!(
            parse_limits(
                Some(&json!({"methods": ["GET"], "pathPrefix": "/", "x": 1})),
                &cm
            )
            .is_err()
        );
        assert!(lower_uuid("0a1b2c3d-0000-4000-8000-00000000abcd"));
        assert!(!lower_uuid("0A1B2C3D-0000-4000-8000-00000000abcd"));
    }

    #[test]
    fn tool_allow_expiry_parse() {
        assert_eq!(expires_ms("1970-01-01T00:00:01Z"), Some(1000));
        assert_eq!(expires_ms("1970-01-01T09:00:01+09:00"), Some(1000));
        assert!(now_ms() > 0);
        assert!(TOOL_RULE_EXPIRY_CAPPED_WARNINGS.contains(&"runs_arbitrary"));
        assert!(!TOOL_RULE_EXPIRY_CAPPED_WARNINGS.contains(&"short_prefix"));
    }

    #[test]
    fn merges_with_read_and_revoke_paths() {
        // GET·PUT 이 같은 경로에 따로 붙어도 axum 이 합친다.
        // 코어 줄은 `route_table::Table` 로만 붙인다(tests/lints.rs) — 시험도 같은 길로.
        let a =
            crate::route_table::Table::<()>::new().get("/accounts/{id}/grants", || async { "" });
        let b =
            crate::route_table::Table::<()>::new().put("/accounts/{id}/grants", || async { "" });
        let _ = a.merge(b).finish();
    }
}
