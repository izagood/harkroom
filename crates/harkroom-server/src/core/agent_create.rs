//! S5.4 — 에이전트 만들기 앞단. TS `routes/accountRoutes.ts` 의 `POST /accounts/agents` 를 옮기는 첫 조각.
//!
//! - 지금 Rust 가 하는 것: `requireCap('agent.create')` — 계정 없음 401 `unauthorized`, 능력 없음 403
//!   `forbidden` `agent.create 권한이 필요하다`. TS 도 preHandler 에서 같은 판정을 먼저 한다.
//! - 본문 zod(`handle`·`displayName`·`configFields`)를 Rust 가 판정한다 — 어긋나면 400 `invalid_request`.
//!   JSON 객체가 아닌 본문(없음·text)은 판정 전부를 TS 로 넘긴다(fastify 파서 순서까지 맞추지 않는다).
//! - `validateScopeChange(null, …)` 도 Rust 가 한다 — 400 `{error:{code:'scope_invariant', message}}`.
//! - 통과하면 쓰기 풀에 [`AGENT_CREATE_PRIVILEGES`] 가 다 있을 때 생성까지 Rust 가 한다: 집합·계정 이름 겹침 409
//!   `handle_taken` → `insert account` → `withDefaults`+`upsertConfig`(owner 는 호출자) → `getAgent` 뷰 →
//!   감사 `agent.created {handle}` → 201. 권한이 모자라면 TS 로 넘긴다(판정까지는 부작용이 없다).
use crate::auth::Auth;
use crate::directory::json_err;
use crate::write::Body;
use axum::body::to_bytes;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;

/// 생성 트랜잭션·뷰·감사가 쓰기 풀에 바라는 권한. 없으면 `main.rs` 가 `write` 를 비워 성공 길은 TS 로 넘긴다.
pub const AGENT_CREATE_PRIVILEGES: &[(&str, &str)] = &[
    ("handle_group.handle", "SELECT"),
    ("account.handle", "SELECT"),
    ("account.id", "SELECT"),
    ("account.handle", "INSERT"),
    ("account.display_name", "INSERT"),
    ("account.kind", "INSERT"),
    ("agent_defaults.id", "SELECT"),
    ("agent_defaults.harness", "SELECT"),
    ("agent_defaults.model", "SELECT"),
    ("agent_defaults.effort", "SELECT"),
    ("agent_config.account_id", "INSERT"),
    ("agent_config.instructions", "INSERT"),
    ("agent_config.harness", "INSERT"),
    ("agent_config.model", "INSERT"),
    ("agent_config.effort", "INSERT"),
    ("agent_config.working_dir", "INSERT"),
    ("agent_config.mention_permission", "INSERT"),
    ("agent_config.owner_account_id", "INSERT"),
    ("agent_config.invoke_scope", "INSERT"),
    ("agent_config.credential_scope", "INSERT"),
    // `getAgent` 뷰(`operator_stop::agent_view`).
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_runner_version", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("agent_owner_delegate", "SELECT"),
    ("agent_mcp_server", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

/// `PATCH /accounts/agents/{id}` 의 Rust 성공 길(설정·스위치 칸만)이 쓰기 풀에 바라는 권한.
/// 없으면 `main.rs` 가 `patch_write` 를 비워 성공 길은 TS 로 넘긴다(오늘과 같다).
/// PATCH 본문에 `handle` 이 있을 때 더 필요한 권한 — 이름공간 판정·UPDATE·`account.handle_changed` 이벤트.
pub const AGENT_RENAME_PRIVILEGES: &[(&str, &str)] = &[
    ("account.handle", "SELECT"),
    ("handle_group.handle", "SELECT"),
    ("account.handle", "UPDATE"),
    ("event_outbox", "INSERT"),
];
pub const AGENT_RENAME_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("event_outbox_id_seq", "USAGE")];

/// PATCH 본문에 `disabled` 가 있을 때 더 필요한 권한 — `disabled_at`·PAT 회수·`agent_disabled` grant 정지.
pub const AGENT_DISABLE_PRIVILEGES: &[(&str, &str)] = &[
    ("account.disabled_at", "UPDATE"),
    ("pat.account_id", "SELECT"),
    ("pat.label", "SELECT"),
    ("pat.revoked_at", "SELECT"),
    ("pat.revoked_at", "UPDATE"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
];

/// PATCH 본문에 `codexSandbox` 가 있을 때 더 필요한 권한(migration 257). 없으면 그 칸을 담은 PATCH 만 503 이고
/// 나머지 PATCH 는 그대로 Rust 가 한다 — 새 칸 하나 때문에 PATCH 전체가 꺼지지 않게 따로 둔다.
pub const AGENT_CODEX_SANDBOX_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_config.codex_sandbox", "INSERT"),
    ("agent_config.codex_sandbox", "UPDATE"),
];

/// 쓰기 폴더 상한 — 러너 `turn_preset::CODEX_WRITABLE_ROOTS_MAX`·`CODEX_WRITABLE_ROOT_LEN_MAX` 와 같다.
pub const CODEX_WRITABLE_ROOTS_MAX: usize = 16;
pub const CODEX_WRITABLE_ROOT_LEN_MAX: usize = 1024;

/// 쓰기 폴더 한 줄 — 러너 `turn_preset::safe_writable_root` 와 같은 규칙(절대 경로, 바이트 길이 상한, 제어 문자 없음,
/// 루트(`/`) 아님, 조각마다 비어 있지 않고 `.`·`..` 아님 — 끝의 `/` 하나만 허용). 실제 경로 풀기·홈 비교는 실행 기기의 러너가 한다.
fn safe_writable_root(r: &str) -> bool {
    let Some(body) = r.strip_prefix('/') else {
        return false;
    };
    let body = body.strip_suffix('/').unwrap_or(body);
    !body.is_empty()
        && r.len() <= CODEX_WRITABLE_ROOT_LEN_MAX
        && !r.chars().any(char::is_control)
        && body
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// PATCH `codexSandbox` 를 검사해 저장할 꼴로 접는다. `null` 이나 아무것도 열지 않는 값(끔·빈 목록)은 `None`(= 기본,
/// 칸을 비운다). 모르는 키·틀린 형·규칙에 안 맞는 경로·겹친 경로·16개 넘음은 `Err` — 러너처럼 조용히 버리지 않고
/// 거절해 소유자가 넣은 값과 저장된 값이 늘 같게 한다.
fn normalize_codex_sandbox(v: &Value) -> Result<Option<Value>, ()> {
    let o = match v {
        Value::Null => return Ok(None),
        Value::Object(o) => o,
        _ => return Err(()),
    };
    if o.keys()
        .any(|k| k != "networkAccess" && k != "writableRoots")
    {
        return Err(());
    }
    let network = match o.get("networkAccess") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(()),
    };
    let mut roots: Vec<&str> = Vec::new();
    match o.get("writableRoots") {
        None => {}
        Some(Value::Array(a)) if a.len() <= CODEX_WRITABLE_ROOTS_MAX => {
            for r in a {
                let r = r.as_str().ok_or(())?;
                if !safe_writable_root(r) || roots.contains(&r) {
                    return Err(());
                }
                roots.push(r);
            }
        }
        Some(_) => return Err(()),
    }
    if !network && roots.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        serde_json::json!({ "networkAccess": network, "writableRoots": roots }),
    ))
}

pub const AGENT_PATCH_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.display_name", "UPDATE"),
    // `upsertConfig` — insert 칸 전부 + on conflict update 칸 전부.
    ("agent_config.account_id", "INSERT"),
    ("agent_config.instructions", "INSERT"),
    ("agent_config.harness", "INSERT"),
    ("agent_config.model", "INSERT"),
    ("agent_config.effort", "INSERT"),
    ("agent_config.working_dir", "INSERT"),
    ("agent_config.mention_permission", "INSERT"),
    ("agent_config.owner_account_id", "INSERT"),
    ("agent_config.invoke_scope", "INSERT"),
    ("agent_config.credential_scope", "INSERT"),
    ("agent_config.instructions", "UPDATE"),
    ("agent_config.harness", "UPDATE"),
    ("agent_config.model", "UPDATE"),
    ("agent_config.effort", "UPDATE"),
    ("agent_config.working_dir", "UPDATE"),
    ("agent_config.mention_permission", "UPDATE"),
    ("agent_config.owner_account_id", "UPDATE"),
    ("agent_config.invoke_scope", "UPDATE"),
    ("agent_config.credential_scope", "UPDATE"),
    ("agent_config.updated_at", "UPDATE"),
    // `setTrustSiblings`·`setRequiresMacos`·`setChromeEnabled`·`setUserDecide` upsert.
    ("agent_config.trust_siblings", "INSERT"),
    ("agent_config.trust_siblings", "UPDATE"),
    ("agent_config.requires_macos", "INSERT"),
    ("agent_config.requires_macos", "UPDATE"),
    ("agent_config.chrome_enabled", "INSERT"),
    ("agent_config.chrome_enabled", "UPDATE"),
    ("agent_config.user_decide", "INSERT"),
    ("agent_config.user_decide", "UPDATE"),
    // `getAgent` 뷰(`operator_stop::agent_view`) — before·after.
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_runner_version", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("agent_owner_delegate", "SELECT"),
    ("agent_mcp_server", "SELECT"),
    // `validateMcpServers`·`setAgentMcpServers`.
    ("mcp_server.name", "SELECT"),
    ("mcp_server.credential_kind", "SELECT"),
    ("agent_mcp_server", "DELETE"),
    ("agent_mcp_server.agent_id", "INSERT"),
    ("agent_mcp_server.name", "INSERT"),
    // `suspendSecretGrants(…, 'definition_changed')` + 이미 정지된 grant 확인.
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

/// 비밀 grant 를 세우는 정의 칸 가운데 바뀐 것. MCP 목록은 이름순으로 이어 붙여 비교한다.
fn definition_changed(before: &Value, after: &Value) -> Vec<&'static str> {
    let mcp = |v: &Value| {
        let mut l: Vec<String> = v
            .get("mcpServers")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|x| x.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        l.sort();
        l.join("\n")
    };
    let mut out = Vec::new();
    for k in [
        "instructions",
        "harness",
        "ownerAccountId",
        "workingDir",
        "chromeEnabled",
        "codexSandbox",
        "mentionPermission",
    ] {
        if before.get(k) != after.get(k) {
            out.push(k);
        }
    }
    if mcp(before) != mcp(after) {
        out.push("mcpServers");
    }
    out
}

pub struct AgentCreateState {
    pub pool: PgPool,
    /// 권한이 다 있을 때만 — 그러면 생성까지 Rust 가 한다.
    pub write: Option<PgPool>,
    /// [`AGENT_PATCH_PRIVILEGES`] 가 다 있을 때만 — 그러면 PATCH 성공 길(설정·스위치 칸만)을 Rust 가 한다.
    pub patch_write: Option<PgPool>,
    /// 이름 바꾸기(`handle`)까지 Rust 가 할 수 있나 — [`AGENT_RENAME_PRIVILEGES`] 가 다 있을 때만. 아니면 TS.
    pub patch_rename: bool,
    /// `disabled` 까지 Rust 가 할 수 있나 — [`AGENT_DISABLE_PRIVILEGES`] 가 다 있을 때만. 아니면 TS.
    pub patch_disable: bool,
    /// `codexSandbox` 까지 쓸 수 있나 — [`AGENT_CODEX_SANDBOX_PRIVILEGES`] 가 다 있을 때만. 아니면 그 칸을 담은 PATCH 는 503.
    pub patch_codex_sandbox: bool,
    pub trust: Arc<crate::trust_proxy::TrustProxy>,
}

pub(super) enum Created {
    Taken(&'static str),
    /// 꺼진 하네스를 골랐다(본문이든 기본값이든).
    HarnessOff(String),
    Id(String),
}

/// `createAgentAccount` 의 트랜잭션(뷰 읽기 앞까지).
async fn create_agent_account(
    pool: &PgPool,
    m: &Map<String, Value>,
    owner_id: &str,
) -> Result<Created, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let made = create_in(&mut tx, m, owner_id).await?;
    if matches!(made, Created::Id(_)) {
        tx.commit().await?;
    }
    Ok(made)
}

/// 새 에이전트를 부르는 쪽 트랜잭션에서 만든다. [`Created::Id`] 가 아니면 부르는 쪽이 되돌린다.
pub(super) async fn create_in(
    tx: &mut sqlx::PgConnection,
    m: &Map<String, Value>,
    owner_id: &str,
) -> Result<Created, sqlx::Error> {
    let handle = m.get("handle").and_then(Value::as_str).unwrap_or_default();
    let display = m
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let group: Option<i32> =
        sqlx::query_scalar("select 1 from handle_group where lower(handle) = lower($1)")
            .bind(handle)
            .fetch_optional(&mut *tx)
            .await?;
    if group.is_some() {
        return Ok(Created::Taken("a group with this handle already exists"));
    }
    let taken: Option<i32> =
        sqlx::query_scalar("select 1 from account where lower(handle) = lower($1)")
            .bind(handle)
            .fetch_optional(&mut *tx)
            .await?;
    if taken.is_some() {
        return Ok(Created::Taken("this handle is already taken"));
    }
    let id: String = match sqlx::query_scalar(
        "insert into account (handle, display_name, kind) values ($1, $2, 'agent') returning id::text",
    )
    .bind(handle)
    .bind(display)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505") => {
            return Ok(Created::Taken("this handle is already taken"));
        }
        Err(e) => return Err(e),
    };
    // `withDefaults` — 키가 있으면(null 이라도) 그 값, 없으면 전역 기본값.
    let (dh, dm, de): (Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("select harness, model, effort from agent_defaults where id = true")
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or((None, None, None));
    let pick = |k: &str, d: Option<String>| match m.get(k) {
        Some(v) => v.as_str().map(str::to_owned),
        None => d,
    };
    let harness = pick("harness", dh);
    if let Some(h) = harness.as_deref()
        && super::extra_harness::newly_closed(h, None, super::extra_harness::on())
    {
        return Ok(Created::HarnessOff(h.to_owned()));
    }
    let s = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
    sqlx::query(
        "insert into agent_config (account_id, instructions, harness, model, effort, working_dir, mention_permission, \
                                   owner_account_id, invoke_scope, credential_scope) \
         values ($1::uuid, coalesce($2, ''), coalesce($3, 'claude-code'), $4, $5, $6, coalesce($7, 'auto'), $8::uuid, \
                 coalesce($9, 'community'), coalesce($10, 'none'))",
    )
    .bind(&id)
    .bind(s("instructions"))
    .bind(harness)
    .bind(pick("model", dm))
    .bind(pick("effort", de))
    .bind(s("workingDir"))
    .bind(s("mentionPermission"))
    .bind(owner_id)
    .bind(s("invokeScope"))
    .bind(s("credentialScope"))
    .execute(&mut *tx)
    .await?;
    // AG2 — 새 에이전트는 「기기 로그인」 줄을 1번으로 갖고 시작한다(미설정 갈래로 두지 않는다). 같은 tx 다.
    super::exec_credential::seed_created(tx, &id, owner_id).await?;
    Ok(Created::Id(id))
}

async fn create_native(
    st: &AgentCreateState,
    write: &PgPool,
    parts: &axum::http::request::Parts,
    actor: &crate::auth::Account,
    m: &Map<String, Value>,
) -> Response {
    let id = match create_agent_account(write, m, &actor.id).await {
        Ok(Created::Id(id)) => id,
        Ok(Created::Taken(msg)) => return json_err(StatusCode::CONFLICT, "handle_taken", msg),
        Ok(Created::HarnessOff(h)) => return super::extra_harness::refusal(&h),
        Err(e) => return crate::directory::internal(e),
    };
    let view = match super::operator_stop::agent_view(write, &id).await {
        Ok(Some((v, _))) => v,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent"),
        Err(e) => return crate::directory::internal(e),
    };
    let ip = crate::writes_settings::ip_of(parts, &st.trust);
    crate::write::record_audit(
        write,
        crate::write::AuditEntry {
            action: "agent.created",
            actor_id: Some(&actor.id),
            actor_handle: Some(&actor.handle),
            target: Some(&id),
            ip: ip.as_deref(),
            detail: serde_json::json!({ "handle": m.get("handle") }),
        },
    )
    .await;
    (
        StatusCode::CREATED,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        view,
    )
        .into_response()
}

/// `POST /accounts/agents`.
pub async fn post(
    State(st): State<Arc<AgentCreateState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let auth = req.extensions().get::<Auth>().cloned().unwrap_or_default();
    let actor = match crate::perm::require_cap(&st.pool, &auth, "agent.create", None).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let (parts, raw) = req.into_parts();
    let Ok(bytes) = to_bytes(raw, BODY_LIMIT).await else {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "Request body is too large",
        );
    };
    if let Ok(Body::Json(Value::Object(m))) = crate::write::fastify_body(&parts.headers, &bytes) {
        match check_body(&m) {
            Err(Refusal::Zod(field)) => {
                // 문구는 TS(zod 오류 JSON)와 다르다 — 대조는 상태·코드만 본다.
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    &format!("{field}: invalid"),
                );
            }
            Err(Refusal::Scope(code, message)) => {
                return json_err(StatusCode::BAD_REQUEST, code, message);
            }
            Ok(()) => {
                if let Some(w) = &st.write {
                    return create_native(&st, w, &parts, &actor, &m).await;
                }
            }
        }
    }
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    crate::proxy::forward(ConnectInfo(peer), req).await
}

const BODY_LIMIT: usize = 1024 * 1024;

/// shared `RUNNABLE_HARNESSES`·`MENTION_PERMISSIONS`·`INVOKE_SCOPES`·`CREDENTIAL_SCOPES`.
pub(crate) const HARNESSES: &[&str] = &[
    "claude-code",
    "codex",
    "opencode",
    "kilo",
    "pi",
    "omp",
    "grok",
];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const MENTION_PERMISSIONS: &[&str] = &["auto", "readonly"];
const INVOKE_SCOPES: &[&str] = &["owner", "list", "channel", "community"];
const CREDENTIAL_SCOPES: &[&str] = &["personal", "community", "none"];

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Zod(&'static str),
    Scope(&'static str, &'static str),
}

/// zod 문자열 길이는 UTF-16 단위다.
fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 칸 하나: 없으면 통과, `null` 은 `nullable` 일 때만, 값은 `ok` 로 본다.
fn field(
    m: &Map<String, Value>,
    key: &'static str,
    nullable: bool,
    ok: impl Fn(&str) -> bool,
) -> Result<(), Refusal> {
    match m.get(key) {
        None => Ok(()),
        Some(Value::Null) if nullable => Ok(()),
        Some(Value::String(s)) if ok(s) => Ok(()),
        _ => Err(Refusal::Zod(key)),
    }
}

/// TS 본문 zod(모르는 칸은 버린다) + `validateScopeChange(null, {invokeScope ?? 'community', credentialScope ?? 'none'})`.
pub(super) fn check_body(m: &Map<String, Value>) -> Result<(), Refusal> {
    match m.get("handle") {
        Some(Value::String(h)) if super::account_handle::is_handle(h) => {}
        _ => return Err(Refusal::Zod("handle")),
    }
    match m.get("displayName") {
        Some(Value::String(d)) if (1..=64).contains(&len16(d)) => {}
        _ => return Err(Refusal::Zod("displayName")),
    }
    field(m, "instructions", false, |s| len16(s) <= 8000)?;
    field(m, "harness", false, |s| HARNESSES.contains(&s))?;
    field(m, "model", true, |s| len16(s) <= 64)?;
    field(m, "effort", true, |s| EFFORTS.contains(&s))?;
    field(m, "workingDir", true, |s| len16(s) <= 512)?;
    field(m, "mentionPermission", false, |s| {
        MENTION_PERMISSIONS.contains(&s)
    })?;
    field(m, "ownerAccountId", true, crate::lists::is_zod_uuid)?;
    field(m, "invokeScope", false, |s| INVOKE_SCOPES.contains(&s))?;
    field(m, "credentialScope", false, |s| {
        CREDENTIAL_SCOPES.contains(&s)
    })?;
    let invoke = m
        .get("invokeScope")
        .and_then(Value::as_str)
        .unwrap_or("community");
    let cred = m
        .get("credentialScope")
        .and_then(Value::as_str)
        .unwrap_or("none");
    if cred == "personal" && invoke != "owner" {
        return Err(Refusal::Scope(
            "scope_invariant",
            "개인 자격증명(personal)을 쥔 에이전트는 소유자만 부를 수 있어야 한다(invokeScope=owner)",
        ));
    }
    Ok(())
}

fn shared_revision(m: &Map<String, Value>) -> Option<i64> {
    m.get("sharedInstructionsRevision")?
        .as_i64()
        .filter(|n| *n >= 0)
}

/// TS PATCH 본문 zod — `handle`·`displayName`·`disabled` 는 선택, 나머지는 `configFields` 와 MCP·불리언 칸.
pub(super) fn check_patch(m: &Map<String, Value>) -> Result<(), &'static str> {
    let z = |r: Result<(), Refusal>| match r {
        Err(Refusal::Zod(f)) => Err(f),
        _ => Ok(()),
    };
    z(field(m, "handle", false, super::account_handle::is_handle))?;
    z(field(m, "displayName", false, |d| {
        (1..=64).contains(&len16(d))
    }))?;
    z(field(m, "instructions", false, |s| len16(s) <= 8000))?;
    z(field(m, "harness", false, |s| HARNESSES.contains(&s)))?;
    z(field(m, "model", true, |s| len16(s) <= 64))?;
    z(field(m, "effort", true, |s| EFFORTS.contains(&s)))?;
    z(field(m, "workingDir", true, |s| len16(s) <= 512))?;
    z(field(m, "mentionPermission", false, |s| {
        MENTION_PERMISSIONS.contains(&s)
    }))?;
    z(field(m, "ownerAccountId", true, crate::lists::is_zod_uuid))?;
    z(field(m, "invokeScope", false, |s| {
        INVOKE_SCOPES.contains(&s)
    }))?;
    z(field(m, "credentialScope", false, |s| {
        CREDENTIAL_SCOPES.contains(&s)
    }))?;
    match m.get("mcpServers") {
        None => {}
        Some(Value::Array(a))
            if a.len() <= 32
                && a.iter().all(|v| {
                    v.as_str().is_some_and(|s| {
                        (1..=32).contains(&s.len())
                            && s.bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    })
                }) => {}
        _ => return Err("mcpServers"),
    }
    if let Some(v) = m.get("codexSandbox")
        && normalize_codex_sandbox(v).is_err()
    {
        return Err("codexSandbox");
    }
    for k in [
        "disabled",
        "trustSiblings",
        "requiresMacos",
        "chromeEnabled",
        "userDecide",
        "sharedInstructions",
    ] {
        if m.get(k).is_some_and(|v| !v.is_boolean()) {
            return Err(k);
        }
    }
    // 받기를 바꾸면 그 사람이 전문을 읽은 판을 같이 보낸다.
    if m.contains_key("sharedInstructions") && shared_revision(m).is_none() {
        return Err("sharedInstructionsRevision");
    }
    // 받기는 주인이 읽고 정한다 — 주인을 바꾸는 저장에 함께 실을 수 없다.
    if m.contains_key("sharedInstructions") && m.contains_key("ownerAccountId") {
        return Err("sharedInstructions");
    }
    Ok(())
}

const ADMIN_ONLY_FIELDS: &[&str] = &["ownerAccountId", "disabled", "mentionPermission"];

/// 소유자 칸을 **바꾸는** 요청은 지금 소유자 본인만 낸다. 같은 값을 다시 보내는 것은 바꾸기가 아니다.
/// `current` 는 지금 소유자(없으면 `None`), `requested` 는 PATCH 본문의 `ownerAccountId` 값.
fn owner_change_allowed(me_id: &str, current: Option<&str>, requested: &Value) -> bool {
    let same = match (current, requested) {
        (None, Value::Null) => true,
        (Some(c), Value::String(r)) => c.eq_ignore_ascii_case(r),
        _ => false,
    };
    same || current == Some(me_id)
}

/// 이 칸이 하나라도 있으면 PATCH 성공 길은 TS 로 넘긴다 — 이름 바꾸기(409·감사·WS 이벤트), 끄기(PAT 회수·
/// 감사·`agent_disabled` grant 정지)가 아직 Rust 에 없다. 이름 바꾸기·스코프·MCP 판정, 정의 변경 grant 정지는 Rust 가 한다.
const PATCH_TS_ONLY_FIELDS: &[&str] = &[];

/// TS `AUDITED_FIELDS` — 순서·종류가 같다.
const AUDITED_FIELDS: &[(&str, bool)] = &[
    ("mentionPermission", false),
    ("workingDir", false),
    ("ownerAccountId", false),
    ("harness", false),
    ("instructions", true),
    ("trustSiblings", false),
    ("chromeEnabled", false),
    ("userDecide", false),
    ("codexSandbox", false),
    ("sharedInstructions", false),
];

/// TS `diffAudited(before, after)` — 값이 바뀐 감사 칸만. `changed` 칸은 원문을 남기지 않는다.
fn diff_audited(before: &Value, after: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, changed_only) in AUDITED_FIELDS {
        let prev = before.get(*k);
        let next = after.get(*k);
        if prev == next {
            continue;
        }
        let v = if *changed_only {
            serde_json::json!({ "changed": true })
        } else {
            let mut o = Map::new();
            if let Some(p) = prev {
                o.insert("before".into(), p.clone());
            }
            if let Some(n) = next {
                o.insert("after".into(), n.clone());
            }
            Value::Object(o)
        };
        out.insert((*k).to_owned(), v);
    }
    out
}

fn json_200(body: String) -> Response {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

/// 켜고 끄기의 트랜잭션 — 끄면 `disabled_at` + 비밀 부여 정지 + PAT 전부 회수(거둔 PAT 이름을 돌려준다), 켜면 `disabled_at` 만.
async fn set_disabled(pool: &PgPool, id: &str, off: bool) -> Result<Vec<String>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let labels = if off {
        sqlx::query("update account set disabled_at = now() where id = $1::uuid")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "update secret_grant set suspended_at = now(), suspend_reason = 'agent_disabled' \
              where agent_id = $1::uuid and suspended_at is null",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query_scalar(
            "update pat set revoked_at = now() where account_id = $1::uuid and revoked_at is null returning label",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?
    } else {
        sqlx::query("update account set disabled_at = null where id = $1::uuid")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        Vec::new()
    };
    tx.commit().await?;
    Ok(labels)
}

/// PATCH 성공 길 — 설정·스위치 칸만(`PATCH_TS_ONLY_FIELDS` 가 없을 때). TS 핸들러의 순서를 그대로 따른다:
/// 비admin 소유 판정 → `getAgent`(404) → 스위치 upsert → `updateAgent`(displayName·`upsertConfig`) → `diffAudited` 감사.
async fn patch_native(
    st: &AgentCreateState,
    write: &PgPool,
    parts: &axum::http::request::Parts,
    me: &crate::auth::Account,
    human_session: bool,
    id: &str,
    m: &Map<String, Value>,
) -> Response {
    use super::relay_routes::{Verdict, check_owner_or_admin};
    if !me.is_admin {
        match check_owner_or_admin(&st.pool, me, id).await {
            Ok(Verdict::Owner | Verdict::Admin) => {}
            Ok(Verdict::Refused(s, c, msg)) => return json_err(s, c, msg),
            Err(e) => return crate::directory::internal(e),
        }
    }
    let not_found = || json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    let before = match super::operator_stop::agent_view(write, id).await {
        Ok(Some((v, _))) => v,
        Ok(None) => return not_found(),
        Err(e) => return crate::directory::internal(e),
    };
    let bv: Value = serde_json::from_str(&before).unwrap_or(Value::Null);
    if bv["external"] == true && !super::external_agent::patch_allowed(m) {
        return super::external_agent::unsupported();
    }
    let bs = |k: &str| {
        bv.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let ps = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
    if let Some(h) = ps("harness")
        && super::extra_harness::newly_closed(&h, Some(&bs("harness")), super::extra_harness::on())
    {
        return super::extra_harness::refusal(&h);
    }
    // TS: 값이 실제로 바뀔 때만 이름공간(계정·집합)을 본다.
    let renamed_to = ps("handle").filter(|h| *h != bs("handle"));
    let mut display = ps("displayName");
    if let Some(h) = &renamed_to {
        let taken = sqlx::query_scalar::<_, i32>(
            "select 1 from account where lower(handle) = lower($1) and id != $2::uuid",
        )
        .bind(h)
        .bind(id)
        .fetch_optional(write)
        .await;
        match taken {
            Ok(Some(_)) => {
                return json_err(
                    StatusCode::CONFLICT,
                    "handle_taken",
                    "this handle is already taken",
                );
            }
            Ok(None) => {}
            Err(e) => return crate::directory::internal(e),
        }
        let group = sqlx::query_scalar::<_, i32>(
            "select 1 from handle_group where lower(handle) = lower($1)",
        )
        .bind(h)
        .fetch_optional(write)
        .await;
        match group {
            Ok(Some(_)) => {
                return json_err(
                    StatusCode::CONFLICT,
                    "handle_taken",
                    "a group with this handle already exists",
                );
            }
            Ok(None) => {}
            Err(e) => return crate::directory::internal(e),
        }
        // 표시 이름이 옛 이름 그대로였다면 따라간다. 명시적으로 보낸 displayName 이 이긴다.
        if !m.contains_key("displayName") && bs("displayName") == bs("handle") {
            display = Some(h.clone());
        }
    }
    if m.contains_key("invokeScope") || m.contains_key("credentialScope") {
        let invoke = ps("invokeScope").unwrap_or_else(|| bs("invokeScope"));
        let cred = ps("credentialScope").unwrap_or_else(|| bs("credentialScope"));
        if let Some((code, msg)) = validate_scope_change(&bs("invokeScope"), &invoke, &cred) {
            return json_err(StatusCode::BAD_REQUEST, code, msg);
        }
    }
    let names: Option<Vec<String>> = m.get("mcpServers").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    });
    if names.is_some() || m.contains_key("credentialScope") {
        let list = names.clone().unwrap_or_else(|| {
            bv.get("mcpServers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        });
        let cred = ps("credentialScope").unwrap_or_else(|| bs("credentialScope"));
        if !list.is_empty() {
            let rows: Vec<(String, String)> = match sqlx::query_as(
                "select name, credential_kind from mcp_server where name = any($1::text[])",
            )
            .bind(&list)
            .fetch_all(write)
            .await
            {
                Ok(r) => r,
                Err(e) => return crate::directory::internal(e),
            };
            let unknown: Vec<&str> = list
                .iter()
                .filter(|n| !rows.iter().any(|(r, _)| r == *n))
                .map(String::as_str)
                .collect();
            if !unknown.is_empty() {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "unknown_mcp_server",
                    &format!("레지스트리에 없는 MCP 이름: {}", unknown.join(", ")),
                );
            }
            if cred != "personal" && rows.iter().any(|(_, k)| k == "personal") {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "scope_invariant",
                    "personal 자격증명의 MCP 를 붙이려면 credentialScope 가 personal 이어야 한다",
                );
            }
        }
    }
    // 받기 칸의 권한과 판은 다른 칸을 쓰기 **앞에** 한 번 본다 — 아니면 아무것도 바꾸지 않고 돌려보낸다(쓸 때 잠금 안에서 다시 본다).
    if let Some(on) = m.get("sharedInstructions").and_then(Value::as_bool) {
        use super::shared_instructions as si;
        if !si::may_receive(me, bv["ownerAccountId"].as_str(), on) {
            return si::owner_required();
        }
        let cur = async { si::current(&mut *write.acquire().await?).await }.await;
        match cur {
            Ok(c) if Some(si::revision_of(&c)) == shared_revision(m) => {}
            Ok(c) => return si::revision_conflict(c),
            Err(e) => return crate::directory::internal(e),
        }
    }
    let r: Result<(), sqlx::Error> = async {
        for (key, sql) in [
            (
                "trustSiblings",
                "insert into agent_config (account_id, trust_siblings) values ($1::uuid, $2) \
                 on conflict (account_id) do update set trust_siblings = excluded.trust_siblings, updated_at = now()",
            ),
            (
                "requiresMacos",
                "insert into agent_config (account_id, requires_macos) values ($1::uuid, $2) \
                 on conflict (account_id) do update set requires_macos = excluded.requires_macos, updated_at = now()",
            ),
            (
                "userDecide",
                "insert into agent_config (account_id, user_decide) values ($1::uuid, $2) \
                 on conflict (account_id) do update set user_decide = excluded.user_decide, updated_at = now()",
            ),
        ] {
            if let Some(on) = m.get(key).and_then(Value::as_bool) {
                sqlx::query(sql).bind(id).bind(on).execute(write).await?;
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = r {
        return crate::directory::internal(e);
    }
    // TS: 값이 실제로 바뀔 때만 — 끄면 disabled_at + 비밀 부여 정지 + PAT 전부 회수(한 트랜잭션), 켜면 disabled_at 만(PAT 는 되살리지 않는다).
    let before_disabled = bv.get("disabled").and_then(Value::as_bool).unwrap_or(false);
    let disable_to = m
        .get("disabled")
        .and_then(Value::as_bool)
        .filter(|d| *d != before_disabled);
    if let Some(off) = disable_to {
        let ip = crate::writes_settings::ip_of(parts, &st.trust);
        let (pool, agent) = (write.clone(), id.to_owned());
        let (by, by_handle) = (me.id.clone(), me.handle.clone());
        let r = super::agent_disable::detached(async move {
            let labels = set_disabled(&pool, &agent, off).await?;
            // 끄기는 다른 칸을 쓰기 앞에 바로 거둔다. 켜기는 정의를 다 쓴 뒤(맨 끝)에 민다.
            if off {
                super::agent_disable::withdraw(&pool, &agent, &by_handle, vec![]).await;
            }
            crate::write::record_audit(
                &pool,
                crate::write::AuditEntry {
                    action: if off {
                        "agent.disabled"
                    } else {
                        "agent.enabled"
                    },
                    actor_id: Some(&by),
                    actor_handle: Some(&by_handle),
                    target: Some(&agent),
                    ip: ip.as_deref(),
                    detail: if off {
                        serde_json::json!({ "revokedPats": labels })
                    } else {
                        serde_json::json!({ "patsNotRestored": true })
                    },
                },
            )
            .await;
            Ok::<_, sqlx::Error>(())
        })
        .await;
        match r {
            Some(Ok(())) => {}
            Some(Err(e)) => return crate::directory::internal(e),
            None => {
                return crate::directory::json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error",
                );
            }
        }
    }
    // `updateAgent` — 다시 본다(사이에 사라졌으면 404).
    match super::operator_stop::agent_view(write, id).await {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(),
        Err(e) => return crate::directory::internal(e),
    }
    if let Some(h) = &renamed_to
        && let Err(e) = rename(write, id, h).await
    {
        return crate::directory::internal(e);
    }
    if let Some(d) = display.as_deref()
        && let Err(e) = sqlx::query("update account set display_name = $2 where id = $1::uuid")
            .bind(id)
            .bind(d)
            .execute(write)
            .await
    {
        return crate::directory::internal(e);
    }
    let ip = crate::writes_settings::ip_of(parts, &st.trust);
    // 정의 칸·MCP 목록·받기와 그에 따른 허락 정지·정지 감사는 한 트랜잭션이다.
    let who = super::shared_instructions_apply::Actor {
        me,
        ip: ip.as_deref(),
    };
    let updated = match save_definition(write, who, human_session, id, m, names.as_deref()).await {
        Ok(Ok(v)) => v,
        Ok(Err(r)) => return r,
        Err(e) => return crate::directory::internal(e),
    };
    let b: Value = serde_json::from_str(&before).unwrap_or(Value::Null);
    let a: Value = serde_json::from_str(&updated).unwrap_or(Value::Null);
    let changes = diff_audited(&b, &a);
    if !changes.is_empty() {
        crate::write::record_audit(
            write,
            crate::write::AuditEntry {
                action: "agent.updated",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(id),
                ip: ip.as_deref(),
                detail: Value::Object(changes),
            },
        )
        .await;
    }
    if let Some(h) = &renamed_to {
        crate::write::record_audit(
            write,
            crate::write::AuditEntry {
                action: "account.handle.changed",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(id),
                ip: ip.as_deref(),
                detail: serde_json::json!({ "from": bs("handle"), "to": h }),
            },
        )
        .await;
    }
    if disable_to == Some(false) {
        super::agent_disable::enabled(write, id).await;
    }
    json_200(updated)
}

/// 설정 칸(Chrome 제어·codex 샌드박스 포함)·MCP 목록·받기(`sharedInstructions`)를 쓰고, 정의가 바뀌었으면 비밀 허락 정지와 그 감사까지 **한 트랜잭션**으로 한다.
/// 어느 하나라도 실패하면 정의 변경도 되돌아간다. 돌려주는 것은 저장한 뒤의 뷰다.
///
/// 정의가 바뀌었는지는 잠근 뒤에 읽은 앞뒤 뷰로 본다 — 줄 선 저장은 앞사람이 커밋한 값과 견준다. 허락을 남길지는
/// [`super::grant_keep`] 이 정한다. 받기만 바뀌면 공통 지시문의 규칙(`shared_instructions_apply::apply`)이다.
async fn save_definition(
    write: &PgPool,
    who: super::shared_instructions_apply::Actor<'_>,
    human_session: bool,
    id: &str,
    m: &Map<String, Value>,
    names: Option<&[String]>,
) -> sqlx::Result<Result<String, Response>> {
    use super::grant_keep as keep;
    use super::grant_pause as pause;
    use super::mcp_login_hand as hand;
    use super::operator_stop::agent_view;
    use super::shared_instructions as si;
    use super::shared_instructions_apply as ap;
    let not_found = || json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    let receive = m.get("sharedInstructions").and_then(Value::as_bool);
    let owner_sent = m.contains_key("ownerAccountId");
    let mut tx = write.begin().await?;
    // 잠금 순서: 사용 허용 → 공통 지시문 → 이 에이전트의 정의 → 설정 줄.
    if names.is_some() || owner_sent {
        super::use_grant_revoke::lock(&mut tx).await?;
    }
    if receive.is_some() || owner_sent {
        sqlx::query(si::LOCK_SQL).execute(&mut *tx).await?;
    }
    keep::lock(&mut tx, id).await?;
    sqlx::query("select 1 from agent_config where account_id = $1::uuid for no key update")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let Some((before, _)) = agent_view(&mut *tx, id).await? else {
        return Ok(Err(not_found()));
    };
    let before = parse_view(&before)?;
    let owner = before["ownerAccountId"].as_str();

    // 받기 — 판과 권한을 잠금 안에서 다시 본다. 받는 이의 셈은 쓰기 앞의 값으로 한다.
    let want = receive.map(|on| std::collections::BTreeMap::from([(id.to_lowercase(), on)]));
    let mut shared = None;
    if let Some(want) = &want {
        let cur = si::current(&mut tx).await?;
        if Some(si::revision_of(&cur)) != shared_revision(m) {
            return Ok(Err(si::revision_conflict(cur)));
        }
        let body = cur["body"].as_str().unwrap_or_default();
        let change = ap::Change::Receive(want);
        let author = cur["authorId"].as_str();
        let rows = ap::plan(&mut tx, &who.me.id, author, body, body, &change).await?;
        if let Err(r) = si::may_switch(who.me, &rows, want) {
            return Ok(Err(r));
        }
        shared = Some((si::revision_of(&cur), rows, change));
    }

    if let Some(names) = names {
        let added = write_mcp_servers(&mut tx, id, names).await?;
        hand::note_enabled(&mut tx, id, &added, &who.me.id, human_session).await?;
    }
    upsert_config(&mut *tx, id, m).await?;
    write_device_settings(&mut tx, id, m).await?;
    let mut old_turns = Vec::new();
    if owner_sent {
        // 주인이 실제로 바뀌면 사용 허용 줄을 거두고 공통 지시문 받기를 「아직 안 정함」으로 되돌린다.
        super::use_grant_revoke::revoke_on_new_owner(&mut tx, id, owner, Some(&who.me.id)).await?;
        let was = before["sharedInstructions"].as_bool();
        ap::reset_on_new_owner(&mut tx, id, (owner.map(str::to_owned), was)).await?;
    }
    let Some((after, _)) = agent_view(&mut *tx, id).await? else {
        return Ok(Err(not_found()));
    };
    let after = parse_view(&after)?;
    let mut fields = definition_changed(&before, &after);
    let mcp_changed = fields.contains(&"mcpServers");
    if fields.contains(&"ownerAccountId") {
        old_turns = hand::owner_changed(&mut tx, id).await?;
        super::setting_delegate::close_on_new_owner(&mut tx, who, id).await?;
        super::agent_role::close_on_new_owner(&mut tx, who, id).await?;
    }
    let mut stopped = Vec::new();
    if fields.is_empty() {
        if let Some((revision, rows, change)) = &shared {
            stopped = ap::apply(&mut tx, who, *revision, rows, change).await?;
            fields.push("sharedInstructions");
        }
    } else {
        let edit = keep::Edit {
            editor: &who.me.id,
            human_session,
            owner,
            fields: &fields,
        };
        let keep::Stopped { n, ids } = keep::suspend(&mut tx, id, &edit).await?;
        hand::halt(&mut tx, id, &who.me.id, human_session).await?;
        stopped = ids;
        if let Some((_, rows, change)) = &mut shared {
            ap::write_settings(&mut tx, rows, change).await?;
            // 주인 알림에는 실제로 멈춘 수를 적는다.
            for r in rows.iter_mut().filter(|r| r.affected) {
                r.suspend = i64::try_from(n).unwrap_or(i64::MAX);
                fields.push("sharedInstructions");
            }
        }
        let revision = shared.as_ref().map(|(r, _, _)| *r);
        ap::suspended_audit(&mut tx, who, id, revision, &fields, n).await?;
    }
    // 받기 칸까지 쓴 뒤의 뷰가 응답이다.
    let Some((updated, _)) = agent_view(&mut *tx, id).await? else {
        return Ok(Err(not_found()));
    };
    // 커밋과 뒷일은 한 일이다 — 커밋의 답을 기다리다 요청이 끊겨도, 저장됐으면 옛 책임자의 턴을 멈추고 켬·끔이 다시 시작 없이 기기에 닿는다.
    let (pool, agent, by) = (write.clone(), id.to_owned(), who.me.handle.clone());
    let owner_moved = fields.contains(&"ownerAccountId") && super::run_device::on();
    let former = owner.map(str::to_owned);
    super::agent_disable::detached(async move {
        tx.commit().await?;
        hand::stop(&old_turns, &by);
        if owner_moved {
            // 정의도 이 길이 다시 보낸다.
            super::agent_disable::spawn_owner_changed(&pool, agent, former);
        } else if mcp_changed {
            super::agent_disable::spawn_push_lines(&pool, vec![agent], None);
        }
        Ok(())
    })
    .await
    .unwrap_or(Err(sqlx::Error::WorkerCrashed))?;
    let new_owner = after["ownerAccountId"].as_str();
    let cause = if fields.contains(&"ownerAccountId") {
        pause::Cause::Owner {
            from: owner.map(str::to_owned),
            to: new_owner.map(str::to_owned),
        }
    } else {
        pause::Cause::Definition
    };
    pause::notify(pause::Stop::new(
        &who.me.id,
        human_session,
        cause,
        &fields,
        stopped,
    ));
    if let Some((revision, rows, _)) = &shared {
        ap::notify(ap::NoticeKind::ReceiveOff, rows, who.me, *revision);
    }
    Ok(Ok(updated))
}

/// 못 읽는 뷰로 「안 바뀌었다」고 판정하지 않는다 — 오류로 끝나 저장이 되돌아간다.
fn parse_view(v: &str) -> sqlx::Result<Value> {
    serde_json::from_str(v).map_err(|e| sqlx::Error::Protocol(e.to_string()))
}

/// Chrome 제어와 codex 샌드박스 — 본문에 있는 칸만 쓴다.
async fn write_device_settings(
    conn: &mut sqlx::PgConnection,
    id: &str,
    m: &Map<String, Value>,
) -> sqlx::Result<()> {
    if let Some(on) = m.get("chromeEnabled").and_then(Value::as_bool) {
        sqlx::query(
            "insert into agent_config (account_id, chrome_enabled) values ($1::uuid, $2) \
             on conflict (account_id) do update set chrome_enabled = excluded.chrome_enabled, updated_at = now()",
        )
        .bind(id)
        .bind(on)
        .execute(&mut *conn)
        .await?;
    }
    if let Some(v) = m.get("codexSandbox") {
        // check_patch 가 이미 걸렀다 — 여기서 Err 는 없다.
        let stored = normalize_codex_sandbox(v)
            .ok()
            .flatten()
            .map(|v| v.to_string());
        sqlx::query(
            "insert into agent_config (account_id, codex_sandbox) values ($1::uuid, $2::jsonb) \
             on conflict (account_id) do update set codex_sandbox = excluded.codex_sandbox, updated_at = now()",
        )
        .bind(id)
        .bind(stored)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// MCP 목록을 `names` 로 맞추고 새로 넣은 이름을 준다 — 뺀 서버는 사용 허용 줄에서도 뺀다. 부르는 쪽이 `use_grant_revoke::lock` 을 쥔다.
async fn write_mcp_servers(
    conn: &mut sqlx::PgConnection,
    id: &str,
    names: &[String],
) -> sqlx::Result<Vec<String>> {
    let detached: Vec<String> = sqlx::query_scalar(
        "delete from agent_mcp_server where agent_id = $1::uuid and not (name = any($2::text[])) returning name",
    )
    .bind(id)
    .bind(names)
    .fetch_all(&mut *conn)
    .await?;
    super::use_grant_revoke::detach_mcp_servers(&mut *conn, id, &detached).await?;
    let mut added = Vec::new();
    for n in names {
        let r = sqlx::query("insert into agent_mcp_server (agent_id, name) values ($1::uuid, $2) on conflict do nothing")
            .bind(id)
            .bind(n)
            .execute(&mut *conn)
            .await?;
        if r.rows_affected() > 0 {
            added.push(n.clone());
        }
    }
    Ok(added)
}

/// 이름 UPDATE 와 `account.handle_changed` 이벤트(받는 사람 everyone, outbox)를 한 트랜잭션에 — `account_handle` 과 같다.
async fn rename(write: &PgPool, id: &str, handle: &str) -> Result<(), sqlx::Error> {
    let mut tx = write.begin().await?;
    rename_in(&mut tx, id, handle).await?;
    tx.commit().await
}

async fn rename_in(
    conn: &mut sqlx::PgConnection,
    id: &str,
    handle: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("update account set handle = $1 where id = $2::uuid")
        .bind(handle)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    crate::write::emit_event(
        conn,
        &serde_json::json!({ "type": "account.handle_changed", "accountId": id, "newHandle": handle }),
    )
    .await
    .map(|_| ())
}

/// [`edit_in`] 이 바꾼 것 — 앞뒤 뷰, 비밀 허락을 세우는 칸, 이번에 멈춘 허락(커밋한 뒤 [`super::grant_pause::notify`] 로 알린다).
pub(super) struct Edited {
    pub before: Value,
    pub after: Value,
    pub fields: Vec<&'static str>,
    pub stopped: super::grant_keep::Stopped,
}

/// 에이전트가 설정 도구로 고치는 칸 — `handle`·`displayName`·`instructions`·`model` 만 읽는다. 다른 칸은 있어도 쓰지 않는다.
/// 지시문이 바뀌면 그 에이전트의 비밀 허락과 켠 도구를 멈춘다(`human_session` 이고 주인이면 앱에서 고칠 때처럼 자기 것은 남는다). 부르는 쪽이
/// [`super::grant_keep::lock`] 을 먼저 잡는다. `Err` 는 거절 코드이고, 그때 부르는 쪽이 트랜잭션을 되돌린다.
pub(super) async fn edit_in(
    conn: &mut sqlx::PgConnection,
    me: &crate::auth::Account,
    human_session: bool,
    id: &str,
    m: &Map<String, Value>,
) -> sqlx::Result<Result<Edited, &'static str>> {
    use super::operator_stop::agent_view;
    sqlx::query("select 1 from agent_config where account_id = $1::uuid for no key update")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let Some((before, _)) = agent_view(&mut *conn, id).await? else {
        return Ok(Err("not_found"));
    };
    let before = parse_view(&before)?;
    let sent = |k: &str| m.get(k).and_then(Value::as_str);
    let mut display = sent("displayName");
    if let Some(h) = sent("handle").filter(|h| before["handle"] != *h) {
        let taken: bool = sqlx::query_scalar(
            "select exists (select 1 from account where lower(handle) = lower($1) and id <> $2::uuid) \
                 or exists (select 1 from handle_group where lower(handle) = lower($1))",
        )
        .bind(h)
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
        if taken {
            return Ok(Err("handle_taken"));
        }
        rename_in(conn, id, h).await?;
        // 표시 이름이 옛 이름 그대로였다면 따라간다.
        if before["displayName"] == before["handle"] {
            display = display.or(Some(h));
        }
    }
    if let Some(d) = display {
        sqlx::query("update account set display_name = $2 where id = $1::uuid")
            .bind(id)
            .bind(d)
            .execute(&mut *conn)
            .await?;
    }
    let config: Map<String, Value> = ["instructions", "model"]
        .iter()
        .filter_map(|k| Some(((*k).to_owned(), m.get(*k)?.clone())))
        .collect();
    if !config.is_empty() {
        upsert_config(&mut *conn, id, &config).await?;
    }
    let Some((after, _)) = agent_view(&mut *conn, id).await? else {
        return Ok(Err("not_found"));
    };
    let after = parse_view(&after)?;
    let fields = definition_changed(&before, &after);
    let mut stopped = super::grant_keep::Stopped::default();
    if !fields.is_empty() {
        let edit = super::grant_keep::Edit {
            editor: &me.id,
            human_session,
            owner: before["ownerAccountId"].as_str(),
            fields: &fields,
        };
        stopped = super::grant_keep::suspend(conn, id, &edit).await?;
        super::mcp_login_hand::halt(conn, id, &me.id, human_session).await?;
        let who = super::shared_instructions_apply::Actor { me, ip: None };
        super::shared_instructions_apply::suspended_audit(conn, who, id, None, &fields, stopped.n)
            .await?;
    }
    Ok(Ok(Edited {
        before,
        after,
        fields,
        stopped,
    }))
}

/// TS `validateScopeChange(before, after)`.
fn validate_scope_change(
    before_invoke: &str,
    invoke: &str,
    cred: &str,
) -> Option<(&'static str, &'static str)> {
    if cred == "personal" && invoke != "owner" {
        return Some((
            "scope_invariant",
            "개인 자격증명(personal)을 쥔 에이전트는 소유자만 부를 수 있어야 한다(invokeScope=owner)",
        ));
    }
    if before_invoke == "owner" && invoke != "owner" {
        return Some((
            "scope_widening",
            "소유자 전용이던 에이전트는 넓힐 수 없다 — 넓히려면 새 에이전트를 만든다",
        ));
    }
    None
}

/// TS `upsertConfig` — 키 부재는 손대지 않음, `null` 은 기본값으로 되돌리기.
async fn upsert_config<'e>(
    pool: impl sqlx::PgExecutor<'e>,
    id: &str,
    m: &Map<String, Value>,
) -> Result<(), sqlx::Error> {
    let has = |k: &str| m.contains_key(k);
    let s = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
    sqlx::query(
        "insert into agent_config (account_id, instructions, harness, model, effort, working_dir, mention_permission, owner_account_id, \
                                   invoke_scope, credential_scope) \
         values ($1::uuid, coalesce($3, ''), coalesce($5, 'claude-code'), $6, $8, $10, coalesce($13, 'auto'), $15::uuid, \
                 coalesce($17, 'community'), coalesce($19, 'none')) \
         on conflict (account_id) do update set \
           instructions       = case when $2::bool  then excluded.instructions       else agent_config.instructions       end, \
           harness            = case when $4::bool  then excluded.harness            else agent_config.harness            end, \
           model              = case when $7::bool  then excluded.model              else agent_config.model              end, \
           effort             = case when $9::bool  then excluded.effort             else agent_config.effort             end, \
           working_dir        = case when $11::bool then excluded.working_dir        else agent_config.working_dir        end, \
           mention_permission = case when $12::bool then excluded.mention_permission else agent_config.mention_permission end, \
           owner_account_id   = case when $14::bool then excluded.owner_account_id   else agent_config.owner_account_id   end, \
           invoke_scope       = case when $16::bool then excluded.invoke_scope       else agent_config.invoke_scope       end, \
           credential_scope   = case when $18::bool then excluded.credential_scope   else agent_config.credential_scope   end, \
           updated_at = now()",
    )
    .bind(id)
    .bind(has("instructions"))
    .bind(s("instructions"))
    .bind(has("harness"))
    .bind(s("harness"))
    .bind(s("model"))
    .bind(has("model"))
    .bind(s("effort"))
    .bind(has("effort"))
    .bind(s("workingDir"))
    .bind(has("workingDir"))
    .bind(has("mentionPermission"))
    .bind(s("mentionPermission"))
    .bind(has("ownerAccountId"))
    .bind(s("ownerAccountId"))
    .bind(has("invokeScope"))
    .bind(s("invokeScope"))
    .bind(has("credentialScope"))
    .bind(s("credentialScope"))
    .execute(pool)
    .await?;
    Ok(())
}

/// `PATCH /accounts/agents/{id}` 앞단 — 경로·본문 zod(400)·Chrome 켜기 403·admin 전용 칸 403 을 Rust 가 판정하고
/// 비admin 의 `checkOwnerOrAdmin` 거절(404·403)도 Rust 가 한다. 나머지(쓰기·감사)는 TS 로 넘긴다. 여기까지는 부작용이 없다.
pub async fn patch(
    State(st): State<Arc<AgentCreateState>>,
    crate::auth::RequireAccount(me, auth): crate::auth::RequireAccount,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    axum::extract::Path(id): axum::extract::Path<String>,
    req: Request,
) -> Response {
    let (parts, raw) = req.into_parts();
    let Ok(bytes) = to_bytes(raw, BODY_LIMIT).await else {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "Request body is too large",
        );
    };
    if let Ok(Body::Json(Value::Object(m))) = crate::write::fastify_body(&parts.headers, &bytes) {
        if !crate::lists::is_zod_uuid(&id) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "params: invalid",
            );
        }
        if let Err(f) = check_patch(&m) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                &format!("{f}: invalid"),
            );
        }
        if m.get("chromeEnabled") == Some(&Value::Bool(true))
            && !(me.kind == "human" && auth.via == Some(crate::auth::Via::Session))
        {
            return json_err(
                StatusCode::FORBIDDEN,
                "human_session_required",
                "only a signed-in human can enable Chrome control",
            );
        }
        // 공통 지시문 받기는 켜든 끄든 사람이 로그인해서만 바꾼다(에이전트가 관리자 역할이어도 안 된다).
        if m.contains_key("sharedInstructions") {
            if !super::shared_instructions::human_session(&me, &auth) {
                return json_err(
                    StatusCode::FORBIDDEN,
                    "human_session_required",
                    "only a signed-in human can switch shared instructions",
                );
            }
            if let Err(r) = super::shared_instructions::writable() {
                return r;
            }
        }
        // 샌드박스를 여는 값(네트워크·추가 쓰기 폴더)은 사람만 넣는다 — 에이전트 토큰으로는 자기·형제의 샌드박스를
        // 넓히지 못한다. 닫기(null·끔)는 막지 않는다. 소유자·admin 판정은 아래 성공 길이 한다.
        if m.get("codexSandbox")
            .is_some_and(|v| matches!(normalize_codex_sandbox(v), Ok(Some(_))))
            && me.kind != "human"
        {
            return json_err(
                StatusCode::FORBIDDEN,
                "human_required",
                "only a human owner can open the codex sandbox",
            );
        }
        if m.contains_key("codexSandbox") && !(st.patch_write.is_some() && st.patch_codex_sandbox) {
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "codex_sandbox_unavailable",
                "codexSandbox cannot be written on this server yet",
            );
        }
        if !me.is_admin && ADMIN_ONLY_FIELDS.iter().any(|f| m.contains_key(*f)) {
            return json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "admin required for this field",
            );
        }
        if let Some(requested) = m.get("ownerAccountId") {
            let current: Option<String> = match sqlx::query_scalar::<_, Option<String>>(
                "select owner_account_id::text from agent_config where account_id = $1::uuid",
            )
            .bind(&id)
            .fetch_optional(&st.pool)
            .await
            {
                Ok(row) => row.flatten(),
                Err(e) => return crate::directory::internal(e),
            };
            if !owner_change_allowed(&me.id, current.as_deref(), requested) {
                return json_err(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "owner required to change the owner",
                );
            }
        }
        if let Some(w) = &st.patch_write
            && !PATCH_TS_ONLY_FIELDS.iter().any(|f| m.contains_key(*f))
            && (st.patch_rename || !m.contains_key("handle"))
            && (st.patch_disable || !m.contains_key("disabled"))
        {
            let human_session = me.kind == "human" && auth.via == Some(crate::auth::Via::Session);
            return patch_native(&st, w, &parts, &me, human_session, &id, &m).await;
        }
    }
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    crate::proxy::forward(ConnectInfo(peer), req).await
}

pub fn routes(
    st: AgentCreateState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AgentCreateState>>::new()
        .post("/accounts/agents", post)
        .patch("/accounts/agents/{id}", patch)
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
    use serde_json::json;

    fn m(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn owner_change_needs_the_current_owner() {
        let other = json!("11111111-1111-4111-8111-111111111111");
        // 소유자 본인은 넘기거나 비울 수 있다.
        assert!(owner_change_allowed("me", Some("me"), &other));
        assert!(owner_change_allowed("me", Some("me"), &Value::Null));
        // 소유자가 아니면(admin 이어도) 자기로도, 남으로도, 비우기도 못 한다.
        assert!(!owner_change_allowed("adm", Some("me"), &json!("adm")));
        assert!(!owner_change_allowed("adm", Some("me"), &other));
        assert!(!owner_change_allowed("adm", Some("me"), &Value::Null));
        // 소유자가 없는 에이전트를 자기 것으로 만들지 못한다.
        assert!(!owner_change_allowed("adm", None, &json!("adm")));
        // 같은 값을 다시 보내는 것은 바꾸기가 아니다 — 다른 칸(끄기 등)과 함께 와도 막지 않는다.
        assert!(owner_change_allowed("adm", Some("ME"), &json!("me")));
        assert!(owner_change_allowed("adm", None, &Value::Null));
    }

    #[test]
    fn body_zod() {
        let ok = json!({ "handle": "bot-1", "displayName": "Bot", "extra": 1 });
        assert_eq!(check_body(&m(ok)), Ok(()));
        for (v, f) in [
            (json!({ "displayName": "B" }), "handle"),
            (json!({ "handle": "Bot", "displayName": "B" }), "handle"),
            (
                json!({ "handle": "deleted-x", "displayName": "B" }),
                "handle",
            ),
            (json!({ "handle": "bot", "displayName": "" }), "displayName"),
            (
                json!({ "handle": "bot", "displayName": "B", "harness": null }),
                "harness",
            ),
            (
                json!({ "handle": "bot", "displayName": "B", "harness": "x" }),
                "harness",
            ),
            (
                json!({ "handle": "bot", "displayName": "B", "effort": "huge" }),
                "effort",
            ),
            (
                json!({ "handle": "bot", "displayName": "B", "ownerAccountId": "nope" }),
                "ownerAccountId",
            ),
            (
                json!({ "handle": "bot", "displayName": "B", "model": "m".repeat(65) }),
                "model",
            ),
        ] {
            assert_eq!(check_body(&m(v)), Err(Refusal::Zod(f)));
        }
        let nulls = json!({ "handle": "bot", "displayName": "B", "model": null, "effort": null,
            "workingDir": null, "ownerAccountId": null });
        assert_eq!(check_body(&m(nulls)), Ok(()));
    }

    #[test]
    fn patch_privileges_cover_view_and_audit() {
        for p in super::super::agent_config_read::AGENT_CONFIG_PRIVILEGES {
            if p.1 == "SELECT" {
                assert!(AGENT_PATCH_PRIVILEGES.contains(p), "{p:?}");
            }
        }
        for c in [
            "trust_siblings",
            "requires_macos",
            "chrome_enabled",
            "user_decide",
        ] {
            let col = format!("agent_config.{c}");
            for verb in ["INSERT", "UPDATE"] {
                assert!(
                    AGENT_PATCH_PRIVILEGES
                        .iter()
                        .any(|(t, v)| *t == col && *v == verb),
                    "{col} {verb}"
                );
            }
        }
        assert!(AGENT_PATCH_PRIVILEGES.contains(&("account.display_name", "UPDATE")));
        // codex_sandbox 는 따로 판정한다 — PATCH 전체 권한 목록에 넣지 않는다.
        assert!(
            !AGENT_PATCH_PRIVILEGES
                .iter()
                .any(|(t, _)| *t == "agent_config.codex_sandbox")
        );
        assert!(AGENT_PATCH_PRIVILEGES.contains(&("audit_log.detail", "INSERT")));
    }

    #[test]
    fn codex_sandbox_normalize_matches_runner_rules() {
        assert_eq!(normalize_codex_sandbox(&Value::Null), Ok(None));
        // 아무것도 열지 않으면 기본(칸 비움)으로 접는다.
        assert_eq!(normalize_codex_sandbox(&json!({})), Ok(None));
        assert_eq!(
            normalize_codex_sandbox(&json!({ "networkAccess": false, "writableRoots": [] })),
            Ok(None)
        );
        assert_eq!(
            normalize_codex_sandbox(&json!({ "networkAccess": true })),
            Ok(Some(json!({ "networkAccess": true, "writableRoots": [] })))
        );
        assert_eq!(
            normalize_codex_sandbox(&json!({ "writableRoots": ["/srv/repo", "/var/cache/x/"] })),
            Ok(Some(
                json!({ "networkAccess": false, "writableRoots": ["/srv/repo", "/var/cache/x/"] })
            ))
        );
        // 따옴표·대괄호는 경로 글자로 받는다 — 러너가 TOML 문자열로 적어 넘긴다(러너와 같은 규칙).
        assert!(normalize_codex_sandbox(&json!({ "writableRoots": ["/a\"]b"] })).is_ok());
        let long_ok = format!("/{}", "a".repeat(CODEX_WRITABLE_ROOT_LEN_MAX - 1));
        assert!(normalize_codex_sandbox(&json!({ "writableRoots": [long_ok] })).is_ok());
        let long_bad = format!("/{}", "a".repeat(CODEX_WRITABLE_ROOT_LEN_MAX));
        let sixteen: Vec<String> = (0..CODEX_WRITABLE_ROOTS_MAX)
            .map(|i| format!("/r{i}"))
            .collect();
        assert!(normalize_codex_sandbox(&json!({ "writableRoots": sixteen })).is_ok());
        let seventeen: Vec<String> = (0..=CODEX_WRITABLE_ROOTS_MAX)
            .map(|i| format!("/r{i}"))
            .collect();
        for bad in [
            json!(true),
            json!("on"),
            json!([]),
            json!({ "networkAccess": "yes" }),
            json!({ "networkAccess": null }),
            json!({ "sandboxMode": "danger-full-access" }),
            json!({ "writableRoots": "/srv" }),
            json!({ "writableRoots": [1] }),
            json!({ "writableRoots": ["relative/x"] }),
            json!({ "writableRoots": ["~/x"] }),
            json!({ "writableRoots": ["/"] }),
            json!({ "writableRoots": ["//"] }),
            json!({ "writableRoots": ["/."] }),
            json!({ "writableRoots": ["/./"] }),
            json!({ "writableRoots": ["///"] }),
            json!({ "writableRoots": ["//srv"] }),
            json!({ "writableRoots": ["/srv//x"] }),
            json!({ "writableRoots": ["/srv/./x"] }),
            json!({ "writableRoots": ["/srv/."] }),
            json!({ "writableRoots": ["/a/../etc"] }),
            json!({ "writableRoots": ["/a\nb"] }),
            json!({ "writableRoots": ["/srv", "/srv"] }),
            json!({ "writableRoots": [long_bad] }),
            json!({ "writableRoots": seventeen }),
        ] {
            assert_eq!(normalize_codex_sandbox(&bad), Err(()), "{bad}");
            assert_eq!(
                check_patch(&m(json!({ "codexSandbox": bad }))),
                Err("codexSandbox")
            );
        }
        assert_eq!(check_patch(&m(json!({ "codexSandbox": null }))), Ok(()));
        assert!(AUDITED_FIELDS.contains(&("codexSandbox", false)));
    }

    #[test]
    fn diff_audited_matches_ts() {
        let before = json!({ "mentionPermission": "auto", "trustSiblings": true, "chromeEnabled": false,
            "userDecide": true, "instructions": "a", "harness": "codex", "workingDir": null, "ownerAccountId": null });
        let mut after = before.clone();
        assert!(diff_audited(&before, &after).is_empty());
        after["chromeEnabled"] = json!(true);
        after["instructions"] = json!("b");
        let d = diff_audited(&before, &after);
        assert_eq!(
            Value::Object(d),
            json!({ "instructions": { "changed": true }, "chromeEnabled": { "before": false, "after": true } })
        );
    }

    #[test]
    fn patch_ts_only_fields_cover_admin_only_and_rename() {
        assert_eq!(
            validate_scope_change("owner", "list", "none").unwrap().0,
            "scope_widening"
        );
        assert_eq!(
            validate_scope_change("list", "list", "personal").unwrap().0,
            "scope_invariant"
        );
        assert!(validate_scope_change("owner", "owner", "personal").is_none());
        assert_eq!(
            definition_changed(
                &json!({ "harness": "a", "mcpServers": ["x", "y"] }),
                &json!({ "harness": "b", "mcpServers": ["y", "x"] })
            ),
            vec!["harness"]
        );
        let open = json!({ "networkAccess": true, "writableRoots": ["/srv/a"] });
        let off = json!({ "chromeEnabled": false, "codexSandbox": null, "trustSiblings": true });
        let on = json!({ "chromeEnabled": true, "codexSandbox": open, "trustSiblings": false });
        let both = vec!["chromeEnabled", "codexSandbox"];
        assert_eq!(definition_changed(&off, &on), both);
        assert_eq!(definition_changed(&on, &off), both);
        assert!(definition_changed(&on, &on).is_empty());
        assert!(PATCH_TS_ONLY_FIELDS.is_empty());
        for p in [
            ("account.disabled_at", "UPDATE"),
            ("pat.revoked_at", "UPDATE"),
        ] {
            assert!(AGENT_DISABLE_PRIVILEGES.contains(&p), "{p:?}");
        }
        for p in [
            ("account.handle", "UPDATE"),
            ("handle_group.handle", "SELECT"),
            ("event_outbox", "INSERT"),
        ] {
            assert!(AGENT_RENAME_PRIVILEGES.contains(&p), "{p:?}");
        }
        assert!(AGENT_RENAME_SEQUENCE_PRIVILEGES.contains(&("event_outbox_id_seq", "USAGE")));
    }

    #[test]
    fn privileges_cover_view() {
        for p in super::super::agent_config_read::AGENT_CONFIG_PRIVILEGES {
            if p.1 == "SELECT" {
                assert!(AGENT_CREATE_PRIVILEGES.contains(p), "{p:?}");
            }
        }
        assert!(AGENT_CREATE_PRIVILEGES.contains(&("audit_log.detail", "INSERT")));
    }

    #[test]
    fn patch_zod() {
        assert_eq!(check_patch(&m(json!({}))), Ok(()));
        assert_eq!(check_patch(&m(json!({ "disabled": "x" }))), Err("disabled"));
        assert_eq!(
            check_patch(&m(json!({ "mcpServers": ["A"] }))),
            Err("mcpServers")
        );
        assert_eq!(
            check_patch(&m(json!({ "mcpServers": ["gh-1"], "trustSiblings": true }))),
            Ok(())
        );
        assert_eq!(check_patch(&m(json!({ "handle": "X" }))), Err("handle"));
    }

    #[test]
    fn body_scope() {
        let bad = json!({ "handle": "bot", "displayName": "B", "credentialScope": "personal" });
        assert!(matches!(
            check_body(&m(bad)),
            Err(Refusal::Scope("scope_invariant", _))
        ));
        let ok = json!({ "handle": "bot", "displayName": "B", "credentialScope": "personal", "invokeScope": "owner" });
        assert_eq!(check_body(&m(ok)), Ok(()));
    }
}
