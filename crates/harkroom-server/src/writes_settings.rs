//! 가벼운 쓰기①(S5.2 P4a) — 설정 PUT 둘과 스킬 승인·비활성·사용 기록.
//!
//! TS 짝: `routes/settingsRoutes.ts`(PUT agent-defaults) · `routes/skillRoutes.ts`(POST usage·approve, DELETE).
//! 순서는 TS 와 같다: fastify 본문 읽기 → preHandler(인증·권한) → zod. 거절은 상태·코드가 같아야 하고(문구는 zod 와 다르다),
//! 성공은 본문까지 같아야 한다(`test/rustFrontDb.test.ts`).
use crate::auth::{RequireAccount, RequireAdmin};
use crate::directory::{internal, json_err, json_ok};
use crate::routes::AppState;
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, Body, read_body, record_audit};
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;

/// shared `RUNNABLE_HARNESSES`.
const RUNNABLE_HARNESSES: &[&str] = &[
    "claude-code",
    "codex",
    "opencode",
    "kilo",
    "pi",
    "omp",
    "grok",
];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// services/skills.ts `SKILL_USE_MAX_SLUGS`.
const SKILL_USE_MAX_SLUGS: usize = 20;
/// services/skills.ts `BUILTIN_SKILL_PREFIX`.
const BUILTIN_SKILL_PREFIX: &str = "harkroom-";

pub(crate) fn bad(msg: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "invalid_request", msg)
}

/// zod `.max(n)` 은 UTF-16 단위로 센다.
pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 쓰기 풀 — 마운트 조건이라 늘 있다.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy 1.99).
pub(crate) fn write_pool(st: &AppState) -> Result<&PgPool, Response> {
    st.write.as_ref().ok_or_else(|| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
    })
}

/// 본문을 읽고(fastify) 추출기 하나를 돌린다(preHandler).
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy 1.99).
pub(crate) async fn body_then<T: FromRequestParts<()>>(
    req: Request,
) -> Result<(Body, T, axum::http::request::Parts), Response>
where
    T::Rejection: Into<Response>,
{
    let (mut parts, body) = req.into_parts();
    let body = read_body(&parts.headers, body).await?;
    let t = T::from_request_parts(&mut parts, &())
        .await
        .map_err(Into::into)?;
    Ok((body, t, parts))
}

/// 감사의 ip 칸 — TS 의 fastify `req.ip` 와 같은 규칙(env `TRUST_PROXY`, `trust_proxy.rs`).
pub(crate) fn ip_of(parts: &axum::http::request::Parts, trust: &TrustProxy) -> Option<String> {
    crate::trust_proxy::request_ip(parts, trust)
}

// ── 설정 ──────────────────────────────────────────────────────────────

/// 바꾸는 칸 — `None` 은 손대지 않음, `Some(None)` 은 null 로 지우기.
#[derive(Debug, Default, PartialEq)]
pub struct DefaultsPatch {
    pub harness: Option<String>,
    pub model: Option<Option<String>>,
    pub effort: Option<Option<String>>,
}

/// zod `{ harness: enum.optional(), model: string.max(64).nullable().optional(), effort: enum.nullable().optional() }`.
/// 모르는 키는 버린다(strict 아님). `undefined` 와 키 없음은 같다 — JSON 에는 `undefined` 가 없다.
pub fn parse_defaults(body: &Body) -> Result<DefaultsPatch, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("expected object");
    };
    let mut p = DefaultsPatch::default();
    match o.get("harness") {
        None => {}
        Some(Value::String(h)) if RUNNABLE_HARNESSES.contains(&h.as_str()) => {
            p.harness = Some(h.clone())
        }
        Some(_) => return Err("harness"),
    }
    match o.get("model") {
        None => {}
        Some(Value::Null) => p.model = Some(None),
        Some(Value::String(m)) if js_len(m) <= 64 => p.model = Some(Some(m.clone())),
        Some(_) => return Err("model"),
    }
    match o.get("effort") {
        None => {}
        Some(Value::Null) => p.effort = Some(None),
        Some(Value::String(e)) if EFFORTS.contains(&e.as_str()) => p.effort = Some(Some(e.clone())),
        Some(_) => return Err("effort"),
    }
    Ok(p)
}

macro_rules! defaults_json {
    () => {
        "json_build_object('harness', harness, 'model', model, 'effort', effort)::text"
    };
}
const DEFAULTS_BEFORE: &str = concat!(
    "select ",
    defaults_json!(),
    " from agent_defaults where id = true"
);
const DEFAULTS_UPDATE: &str = concat!(
    "update agent_defaults set \
       harness = case when $1::bool then $2::text else harness end, \
       model   = case when $3::bool then $4::text else model   end, \
       effort  = case when $5::bool then $6::text else effort  end \
     where id = true returning ",
    defaults_json!()
);

/// `PUT /settings/agent-defaults` — admin. 감사 `agent.defaults.updated` {before, after}.
pub async fn put_agent_defaults(State(st): State<AppState>, req: Request) -> Response {
    let (body, RequireAdmin(me), parts) = match body_then::<RequireAdmin>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let patch = match parse_defaults(&body) {
        Ok(p) => p,
        Err(f) => return bad(f),
    };
    let pool = match write_pool(&st) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let before: Result<String, _> = sqlx::query_scalar(DEFAULTS_BEFORE).fetch_one(pool).await;
    let before = match before {
        Ok(b) => b,
        Err(e) => return internal(e),
    };
    if let Some(h) = patch.harness.as_deref() {
        let was: Option<String> = serde_json::from_str::<Value>(&before)
            .ok()
            .and_then(|v| v.get("harness")?.as_str().map(str::to_owned));
        if crate::core::extra_harness::newly_closed(
            h,
            was.as_deref(),
            crate::core::extra_harness::on(),
        ) {
            return crate::core::extra_harness::refusal(h);
        }
    }
    let after: Result<String, _> = sqlx::query_scalar(DEFAULTS_UPDATE)
        .bind(patch.harness.is_some())
        .bind(patch.harness.clone())
        .bind(patch.model.is_some())
        .bind(patch.model.clone().flatten())
        .bind(patch.effort.is_some())
        .bind(patch.effort.clone().flatten())
        .fetch_one(pool)
        .await;
    let after = match after {
        Ok(a) => a,
        Err(e) => return internal(e),
    };
    audit_change(
        pool,
        &st.trust,
        "agent.defaults.updated",
        &me,
        &parts,
        &before,
        &after,
    )
    .await;
    json_ok(after)
}

async fn audit_change(
    pool: &PgPool,
    trust: &TrustProxy,
    action: &str,
    me: &crate::auth::Account,
    parts: &axum::http::request::Parts,
    before: &str,
    after: &str,
) {
    let parse = |s: &str| serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
    let ip = ip_of(parts, trust);
    record_audit(
        pool,
        AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: None,
            ip: ip.as_deref(),
            detail: json!({ "before": parse(before), "after": parse(after) }),
        },
    )
    .await;
}

// ── 스킬 ──────────────────────────────────────────────────────────────

/// `RETURNING` 과 같은 칸(lists.rs `skill_cols!` 와 같은 꼴 — ISO 밀리초 UTC).
macro_rules! skill_row {
    () => {
        concat!(
            "s.slug, s.body, s.proposed_by as \"proposedBy\", ",
            crate::iso!("s.proposed_at"),
            " as \"proposedAt\", s.approved_by as \"approvedBy\", ",
            crate::iso!("s.approved_at"),
            " as \"approvedAt\", ",
            crate::iso!("s.disabled_at"),
            " as \"disabledAt\", ",
            crate::iso!("s.flagged_at"),
            " as \"flaggedAt\", s.flag_reason as \"flagReason\", ",
            crate::iso!("s.unconfirmed_at"),
            " as \"unconfirmedAt\", s.confirmed_body as \"confirmedBody\""
        )
    };
}

/// 아직 승인 안 됐고, 지금 본문이 사람이 본 본문(`$3`)과 같은 것만. 비교와 승인이 한 UPDATE 라 그 사이에 새 제안이 끼지
/// 못한다 — 겹친 제안이 먼저 커밋되면 Postgres 가 새 행으로 `where` 를 다시 본다.
const APPROVE_SQL: &str = concat!(
    "with u as (update workspace_skill set approved_by = $2::uuid, approved_at = now(), \
         unconfirmed_at = null, confirmed_body = null \
       where slug = $1 and approved_at is null and body = $3 returning *) \
     select row_to_json(x)::text from (select ",
    skill_row!(),
    " from u s) x"
);
/// 에이전트가 바로 쓴 본문을 사람이 확인한다. 켜고 끄지 않는다. 비교가 한 UPDATE 인 까닭은 위와 같다.
const CONFIRM_SQL: &str = concat!(
    "with u as (update workspace_skill set approved_by = $2::uuid, unconfirmed_at = null, confirmed_body = null \
       where slug = $1 and approved_at is not null and unconfirmed_at is not null and body = $3 returning *) \
     select row_to_json(x)::text from (select ",
    skill_row!(),
    " from u s) x"
);
/// TS `disableSkill` — 아직 비활성 아닌 것만.
const DISABLE_SQL: &str = concat!(
    "with u as (update workspace_skill set disabled_at = now() \
       where slug = $1 and disabled_at is null returning *) \
     select row_to_json(x)::text from (select ",
    skill_row!(),
    " from u s) x"
);

/// 스킬에 하는 일 — 승인은 사람이 본 본문을 함께 든다.
#[derive(Clone, Copy)]
pub enum SkillOp<'a> {
    Approve { seen_body: &'a str },
    Confirm { seen_body: &'a str },
    Disable,
}

/// 승인하려는 본문이 사람이 본 것과 다르다(읽는 사이 다시 제안됐다).
pub const SKILL_CHANGED: &str = "skill_changed";
/// 본 본문을 보내지 않는 옛 앱의 승인 — 무엇을 읽었는지 알 수 없어 거절한다. 옛 앱은 이 글을 그대로 보인다.
const SKILL_APPROVE_UPDATE_MESSAGE: &str = "이 앱은 읽은 내용을 함께 보내지 않아 승인하지 않았다. 앱을 업데이트한 뒤 다시 승인한다. (Not approved, because this app doesn’t send the text you read. Update the app, then approve again.)";

/// 승인 요청의 `{ body }` — 사람이 화면에서 본 본문. 칸이 없으면 `None`(옛 앱), 글자가 아니면 400.
pub fn parse_seen_body(body: &Body) -> Result<Option<&str>, &'static str> {
    match body {
        Body::None => Ok(None),
        Body::Json(Value::Object(o)) => match o.get("body") {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err("body must be a string"),
        },
        _ => Err("expected object"),
    }
}

/// `POST /skills/{slug}/approve` `{ body }` — `agent.privileged`. 이미 승인됐으면 409 `already_approved`, 본문이 본 것과
/// 다르면 409 `skill_changed`, 본 본문이 없으면 409 `app_update_required`.
pub async fn approve_skill(
    State(st): State<AppState>,
    Path(slug): Path<String>,
    req: Request,
) -> Response {
    skill_op(st, slug, req, Asked::Approve).await
}

/// `DELETE /skills/{slug}` — `agent.privileged`. 이미 비활성이면 409.
pub async fn disable_skill(
    State(st): State<AppState>,
    Path(slug): Path<String>,
    req: Request,
) -> Response {
    skill_op(st, slug, req, Asked::Disable).await
}

/// `POST /skills/{slug}/confirm` `{ body }` — 에이전트가 바로 쓴 본문을 읽고 확인한다. 그때부터 설정을 맡은 에이전트도 이 본문을 받는다.
/// 로그인한 사람만. 확인할 것이 없으면 409 `already_confirmed`, 나머지 거절은 승인과 같다.
pub async fn confirm_skill(
    State(st): State<AppState>,
    Path(slug): Path<String>,
    req: Request,
) -> Response {
    skill_op(st, slug, req, Asked::Confirm).await
}

#[derive(Clone, Copy, PartialEq)]
enum Asked {
    Approve,
    Confirm,
    Disable,
}

async fn skill_op(st: AppState, slug: String, req: Request, asked: Asked) -> Response {
    let (body, RequireAccount(_, auth), _) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let me = match crate::perm::require_cap(&st.pool, &auth, "agent.privileged", None).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if asked == Asked::Confirm && !crate::core::decide_routes::human_session(&me, &auth) {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a person signed in to the app can confirm a skill",
        );
    }
    let op = if asked != Asked::Disable {
        match parse_seen_body(&body) {
            Ok(Some(seen_body)) if asked == Asked::Confirm => SkillOp::Confirm { seen_body },
            Ok(Some(seen_body)) => SkillOp::Approve { seen_body },
            Ok(None) => {
                return json_err(
                    StatusCode::CONFLICT,
                    crate::core::owner_ask::UPDATE_REQUIRED,
                    SKILL_APPROVE_UPDATE_MESSAGE,
                );
            }
            Err(m) => return bad(m),
        }
    } else {
        SkillOp::Disable
    };
    let pool = match write_pool(&st) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match run_skill_op(pool, &slug, &me.id, op).await {
        Ok(Ok(row)) => json_ok(row),
        Ok(Err((status, code, msg))) => json_err(status, code, msg),
        Err(e) => internal(e),
    }
}

pub type SkillReject = (StatusCode, &'static str, &'static str);

/// TS `approveSkill`·`disableSkill` + `emitEvent({ type: 'skill.approved' | 'skill.disabled', skill })` — 같은 트랜잭션.
pub async fn run_skill_op(
    pool: &PgPool,
    slug: &str,
    actor: &str,
    op: SkillOp<'_>,
) -> Result<Result<String, SkillReject>, sqlx::Error> {
    let (sql, ty, already) = match op {
        SkillOp::Approve { .. } => (
            APPROVE_SQL,
            "skill.approved",
            ("already_approved", "skill already approved"),
        ),
        // 앱은 이 이벤트로 목록을 다시 읽는다 — 확인도 같은 신호면 된다.
        SkillOp::Confirm { .. } => (
            CONFIRM_SQL,
            "skill.approved",
            ("already_confirmed", "nothing to confirm"),
        ),
        SkillOp::Disable => (
            DISABLE_SQL,
            "skill.disabled",
            ("already_disabled", "skill already disabled"),
        ),
    };
    let mut tx = pool.begin().await?;
    let q = sqlx::query_scalar::<_, String>(sql).bind(slug);
    let q = match op {
        SkillOp::Approve { seen_body } | SkillOp::Confirm { seen_body } => {
            q.bind(actor).bind(seen_body)
        }
        SkillOp::Disable => q,
    };
    let row: Option<String> = q.fetch_optional(&mut *tx).await?;
    let Some(row) = row else {
        tx.rollback().await?;
        let state: Option<(bool, bool)> = sqlx::query_as(
            "select approved_at is not null, unconfirmed_at is not null from workspace_skill where slug = $1",
        )
        .bind(slug)
        .fetch_optional(pool)
        .await?;
        return Ok(Err(match (state, op) {
            (None, _) => (StatusCode::NOT_FOUND, "not_found", "skill not found"),
            (Some((false, _)), SkillOp::Approve { .. })
            | (Some((true, true)), SkillOp::Confirm { .. }) => (
                StatusCode::CONFLICT,
                SKILL_CHANGED,
                "the skill now has different text — read it again before deciding",
            ),
            (Some(_), _) => (StatusCode::CONFLICT, already.0, already.1),
        }));
    };
    let skill: Value = serde_json::from_str(&row).unwrap_or(Value::Null);
    crate::write::emit_event(&mut tx, &json!({ "type": ty, "skill": skill })).await?;
    tx.commit().await?;
    Ok(Ok(row))
}

/// zod strict `{ slugs: string.max(200)[] .max(100) }` → 거른 slug(유효·중복 없음·앞 20개).
pub fn parse_usage(body: &Body) -> Result<Vec<String>, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("expected object");
    };
    if o.keys().any(|k| k != "slugs") {
        return Err("unrecognized key");
    }
    let Some(Value::Array(a)) = o.get("slugs") else {
        return Err("slugs");
    };
    if a.len() > SKILL_USE_MAX_SLUGS * 5 {
        return Err("slugs");
    }
    let mut out: Vec<String> = vec![];
    for v in a {
        let Value::String(s) = v else {
            return Err("slugs");
        };
        if js_len(s) > 200 {
            return Err("slugs");
        }
        if is_valid_skill_slug(s) && !out.contains(s) {
            out.push(s.clone());
        }
    }
    out.truncate(SKILL_USE_MAX_SLUGS);
    Ok(out)
}

/// services/skills.ts `SKILL_SLUG_REGEX` = `^[a-z0-9-]{2,40}$`.
fn is_valid_skill_slug(s: &str) -> bool {
    (2..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `POST /skills/usage` — 에이전트만(사람은 zod 보다 먼저 400 `invalid_account`). 감사 없음(매 턴 일어난다).
pub async fn post_usage(State(st): State<AppState>, req: Request) -> Response {
    let (body, RequireAccount(me, _), _) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if me.kind != "agent" {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_account",
            "skill usage is only for agent accounts",
        );
    }
    let slugs = match parse_usage(&body) {
        Ok(s) => s,
        Err(f) => return bad(f),
    };
    let pool = match write_pool(&st) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match record_use(pool, &me.id, &slugs).await {
        Ok(recorded) => json_ok(json!({ "recorded": recorded }).to_string()),
        Err(e) => internal(e),
    }
}

/// TS `recordSkillUse` — 워크스페이스 것(승인·비활성 아님만) 다음 내장 것.
async fn record_use(
    pool: &PgPool,
    account_id: &str,
    slugs: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    let (builtin, workspace): (Vec<String>, Vec<String>) = slugs
        .iter()
        .cloned()
        .partition(|s| s.starts_with(BUILTIN_SKILL_PREFIX));
    let mut recorded = vec![];
    if !workspace.is_empty() {
        let rows: Vec<String> = sqlx::query_scalar(
            "insert into workspace_skill_usage (slug, account_id) \
             select s.slug, $2::uuid from workspace_skill s \
             where s.slug = any($1::text[]) and s.approved_at is not null and s.disabled_at is null \
             returning slug",
        )
        .bind(&workspace)
        .bind(account_id)
        .fetch_all(pool)
        .await?;
        recorded.extend(rows);
    }
    if !builtin.is_empty() {
        let rows: Vec<String> = sqlx::query_scalar(
            "insert into builtin_skill_usage (slug, account_id) \
             select unnest($1::text[]), $2::uuid returning slug",
        )
        .bind(&builtin)
        .bind(account_id)
        .fetch_all(pool)
        .await?;
        recorded.extend(rows);
    }
    Ok(recorded)
}

// ── MCP 레지스트리 ─────────────────────────────────────────────────────

/// `PUT·DELETE /mcp-servers/{name}` 가 쓰는 칸 — 쓰기 풀 GRANT 와 같아야 한다.
pub const MCP_SERVER_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("mcp_server", "SELECT"),
    ("mcp_server", "INSERT"),
    ("mcp_server.credential_kind", "UPDATE"),
    ("mcp_server", "DELETE"),
    ("audit_log", "INSERT"),
];

/// TS `nameParam` = `^[a-z0-9-]{1,32}$`.
fn is_mcp_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// zod `{ credentialKind: enum['community','personal'] }`(모르는 키는 버린다). 본문 없음은 `{}` 로 본다(`req.body ?? {}`).
pub fn parse_mcp_kind(body: &Body) -> Option<&'static str> {
    let o = match body {
        Body::None => return None,
        Body::Json(Value::Object(o)) => o,
        _ => return None,
    };
    match o.get("credentialKind").and_then(Value::as_str) {
        Some("community") => Some("community"),
        Some("personal") => Some("personal"),
        _ => None,
    }
}

/// `PUT /mcp-servers/{name}` — `agent.privileged`. 이름과 자격증명 종류를 등록·갱신.
pub async fn put_mcp_server(
    State(st): State<AppState>,
    Path(name): Path<String>,
    req: Request,
) -> Response {
    let (body, RequireAccount(_, auth), parts) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let me = match crate::perm::require_cap(&st.pool, &auth, "agent.privileged", None).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if !is_mcp_name(&name) {
        return bad("name");
    }
    let Some(kind) = parse_mcp_kind(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "credentialKind");
    };
    let pool = match write_pool(&st) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let row: Result<String, _> = sqlx::query_scalar(concat!(
        "insert into mcp_server (name, credential_kind, created_by) values ($1, $2, $3::uuid) \
         on conflict (name) do update set credential_kind = excluded.credential_kind \
         returning json_build_object('name', name, 'credentialKind', credential_kind, 'createdBy', created_by, 'createdAt', ",
        crate::iso!("created_at"),
        ")::text"
    ))
    .bind(&name)
    .bind(kind)
    .bind(&me.id)
    .fetch_one(pool)
    .await;
    let row = match row {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let ip = ip_of(&parts, &st.trust);
    record_audit(
        pool,
        AuditEntry {
            action: "mcp_server.set",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&name),
            ip: ip.as_deref(),
            detail: json!({ "credentialKind": kind }),
        },
    )
    .await;
    json_ok(row)
}

/// `DELETE /mcp-servers/{name}` — `agent.privileged`. 없으면 404, 지웠으면 204(에이전트 쪽은 cascade).
pub async fn delete_mcp_server(
    State(st): State<AppState>,
    Path(name): Path<String>,
    req: Request,
) -> Response {
    let (_, RequireAccount(_, auth), parts) = match body_then::<RequireAccount>(req).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let me = match crate::perm::require_cap(&st.pool, &auth, "agent.privileged", None).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if !is_mcp_name(&name) {
        return bad("name");
    }
    let pool = match write_pool(&st) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let deleted = async {
        let mut tx = pool.begin().await?;
        crate::core::use_grant_revoke::drop_mcp_server(&mut tx, &name).await?;
        let n = sqlx::query("delete from mcp_server where name = $1")
            .bind(&name)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok::<_, sqlx::Error>(n)
    }
    .await;
    let n = match deleted {
        Ok(n) => n,
        Err(e) => return internal(e),
    };
    if n == 0 {
        return json_err(StatusCode::NOT_FOUND, "not_found", "그런 MCP 이름이 없다");
    }
    let ip = ip_of(&parts, &st.trust);
    record_audit(
        pool,
        AuditEntry {
            action: "mcp_server.deleted",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&name),
            ip: ip.as_deref(),
            detail: json!({}),
        },
    )
    .await;
    axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    #[test]
    fn approval_without_the_seen_body_is_an_old_app() {
        assert_eq!(parse_seen_body(&Body::None), Ok(None));
        assert_eq!(parse_seen_body(&Body::Json(json!({}))), Ok(None));
        assert_eq!(
            parse_seen_body(&Body::Json(json!({ "body": "x" }))),
            Ok(Some("x"))
        );
        // 빈 글자는 「본 본문이 없다」가 아니다 — 서버의 본문과 견줘 `skill_changed` 로 떨어진다.
        assert_eq!(
            parse_seen_body(&Body::Json(json!({ "body": "" }))),
            Ok(Some(""))
        );
        assert!(parse_seen_body(&Body::Json(json!({ "body": null }))).is_err());
        assert!(parse_seen_body(&Body::Text("x".into())).is_err());
    }

    #[test]
    fn mcp_server_inputs_follow_zod() {
        assert!(is_mcp_name("a") && is_mcp_name("gh-01"));
        assert!(!is_mcp_name("") && !is_mcp_name("A") && !is_mcp_name(&"a".repeat(33)));
        assert_eq!(
            parse_mcp_kind(&Body::Json(json!({ "credentialKind": "personal", "x": 1 }))),
            Some("personal")
        );
        assert_eq!(parse_mcp_kind(&Body::None), None);
        assert_eq!(
            parse_mcp_kind(&Body::Json(json!({ "credentialKind": "other" }))),
            None
        );
    }

    use super::*;

    fn j(v: Value) -> Body {
        Body::Json(v)
    }

    #[test]
    fn defaults_shape() {
        assert_eq!(parse_defaults(&j(json!({}))), Ok(DefaultsPatch::default()));
        assert_eq!(
            parse_defaults(&j(json!({ "model": null, "effort": "max", "x": 1 }))),
            Ok(DefaultsPatch {
                harness: None,
                model: Some(None),
                effort: Some(Some("max".into()))
            })
        );
        assert!(parse_defaults(&j(json!({ "harness": null }))).is_err());
        assert!(parse_defaults(&j(json!({ "harness": "nope" }))).is_err());
        assert!(parse_defaults(&j(json!({ "model": "a".repeat(65) }))).is_err());
        assert!(parse_defaults(&j(json!([]))).is_err());
        assert!(parse_defaults(&Body::None).is_err());
    }

    #[test]
    fn usage_shape() {
        assert_eq!(
            parse_usage(&j(json!({ "slugs": ["ab", "ab", "X", "harkroom-x", "a"] }))),
            Ok(vec!["ab".into(), "harkroom-x".into()])
        );
        assert!(parse_usage(&j(json!({ "slugs": [], "extra": 1 }))).is_err());
        assert!(parse_usage(&j(json!({ "slugs": [1] }))).is_err());
        assert!(parse_usage(&j(json!({ "slugs": vec!["ab"; 101] }))).is_err());
        let many: Vec<String> = (0..30).map(|i| format!("s{i:02}")).collect();
        assert_eq!(parse_usage(&j(json!({ "slugs": many }))).unwrap().len(), 20);
    }
}
