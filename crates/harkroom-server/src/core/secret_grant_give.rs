//! S5.4 SE2 — 비밀 부여(`PUT /secrets/:id/grants`). TS `routes/secretRoutes.ts` 의 같은 줄을 옮긴다. 값은 읽지 않는다.
//!
//! - 판정 순서는 TS 와 같다: `requireAccount`(401) → 사람만(403 `forbidden`) → 로그인 세션만(403 `session_required`) → 경로 id(400) → 소유자·admin 아니면 404 →
//!   소유자만 403 `owner_only` → 본문(400 `bad_request`) → 만료 409 `secret_expired` → 에이전트 없음 404 →
//!   내 에이전트가 아님 403 `not_own_agent` → 채널 없음 404 → `operator: current` 인데 배정 없음 409 `not_assigned` →
//!   이 비밀의 멈춘 부여가 이 에이전트에 있음 409 `grant_suspended`(TS 에 없던 판정 — 푸는 길은 다시 승인뿐이다) → upsert → 감사 `secret.grant.given` → 200 `{grantId, operatorId}`.
//! - 판정 읽기는 읽기 풀, upsert·감사는 쓰기 풀. 권한은 [`SECRET_GRANT_GIVE_PRIVILEGES`] — 없으면 TS 에 남는다.
//! - 다시 승인 `POST /secrets/:id/grants/:grantId/reapprove`([`reapprove`])도 여기서 맡는다 — 같은 상태·같은 권한 묶음.
use crate::auth::{Account, Auth, RequireAccount};
use crate::core::secrets_read::{SecretsReadState, load};
use crate::directory::{internal, json_err, json_ok};
use crate::write::{AuditEntry, Body, record_audit};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use std::sync::Arc;

/// 쓰기 풀이 쓰는 칸 권한(upsert 의 INSERT·DO UPDATE SET·충돌 칸과 `returning` 의 SELECT).
pub const SECRET_GRANT_GIVE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_grant.id", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.channel_id", "SELECT"),
    ("secret_grant.secret_id", "INSERT"),
    ("secret_grant.agent_id", "INSERT"),
    ("secret_grant.channel_id", "INSERT"),
    ("secret_grant.operator_id", "INSERT"),
    ("secret_grant.granted_by", "INSERT"),
    ("secret_grant.operator_id", "UPDATE"),
    ("secret_grant.granted_by", "UPDATE"),
    ("secret_grant.granted_at", "UPDATE"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
    // 다시 승인(`POST /secrets/{id}/grants/{g}/reapprove`)의 조건부 갱신이 WHERE 에서 읽는 칸.
    ("secret_grant.suspended_at", "SELECT"),
    ("account.id", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.expires_at", "SELECT"),
    ("agent_assignment.agent_id", "SELECT"),
    ("agent_assignment.operator_id", "SELECT"),
    ("audit_log.action", "SELECT"),
    ("audit_log.target", "SELECT"),
    ("audit_log.at", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

/// `operator: <기기 id>` 를 받는가 — 문지기 켬(`HARKROOM_MULTI_DEVICE=on`, MO2b)과 꺼내기 기기 판정(`HARKROOM_SECRET_DEVICE`)이
/// 둘 다 켜져 있을 때만. 그림자(`shadow`)에서는 받지 않는다 — 그때 고른 부여가 켜는 순간 조용히 살아나지 않게(security n2).
/// 꺼져 있으면 지금처럼 400 이다.
fn device_pick_on() -> bool {
    super::device_allow::manage_on()
        && super::gate_shadow::gate_on()
        && super::secret_device::mode() != super::secret_device::Mode::Off
}

const EXPIRED_SQL: &str = "select 1 from secret where id = $1::uuid and expires_at <= now()";
const AGENT_SQL: &str = "select a.id::text, asg.operator_id::text, c.owner_account_id::text from account a \
       left join agent_assignment asg on asg.agent_id = a.id \
       left join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
const CHANNEL_SQL: &str = "select 1 from channel where id = $1::uuid";
const UPSERT_SQL: &str = "insert into secret_grant (secret_id, agent_id, channel_id, operator_id, granted_by) \
       values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid) \
       on conflict (secret_id, agent_id, coalesce(channel_id, '00000000-0000-0000-0000-000000000000'::uuid)) \
       do update set operator_id = excluded.operator_id, granted_by = excluded.granted_by, \
                     granted_at = now() \
       where secret_grant.suspended_at is null \
       returning id::text";

#[derive(Debug, PartialEq)]
struct Grant {
    agent_id: String,
    channel_id: Option<String>,
    current: bool,
    /// MO4 — `operator: <기기 id>`: 소유자가 고른 기기 하나(그 에이전트에 배정됐거나 허용 표에 유효해야 한다).
    device: Option<String>,
}

/// zod `grantBody` — 모르는 키는 버린다. 본문이 없으면 `{}`(TS `req.body ?? {}`).
fn parse(body: &Body) -> Option<Grant> {
    let empty = serde_json::Map::new();
    let o = match body {
        Body::None | Body::Json(Value::Null) => &empty,
        Body::Json(Value::Object(o)) => o,
        _ => return None,
    };
    let agent_id = o.get("agentId")?.as_str()?;
    if !crate::lists::is_zod_uuid(agent_id) {
        return None;
    }
    let channel_id = match o.get("channelId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if crate::lists::is_zod_uuid(s) => Some(s.clone()),
        _ => return None,
    };
    let (current, device) = match o.get("operator") {
        None => (true, None),
        Some(Value::String(s)) if s == "current" => (true, None),
        Some(Value::String(s)) if s == "any" => (false, None),
        Some(Value::String(s)) if crate::lists::is_zod_uuid(s) => (false, Some(s.clone())),
        _ => return None,
    };
    Some(Grant {
        agent_id: agent_id.to_owned(),
        channel_id,
        current,
        device,
    })
}

/// 허락을 주거나 다시 켜는 두 길은 사람의 로그인 세션만 받는다. 에이전트는 여기서 거르지 않는다 — `load` 가 403 `forbidden` 이다.
fn session_required(me: &Account, auth: &Auth) -> Option<Response> {
    (me.kind != "agent" && !super::decide_routes::human_session(me, auth)).then(|| {
        json_err(
            StatusCode::FORBIDDEN,
            "session_required",
            "only a signed-in session can grant a secret",
        )
    })
}

/// `PUT /secrets/:id/grants`.
pub async fn give(
    State(st): State<Arc<SecretsReadState>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (body, RequireAccount(me, auth), parts) =
        match crate::writes_settings::body_then::<RequireAccount>(req).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    if let Some(r) = session_required(&me, &auth) {
        return r;
    }
    let s = match load(&st.read, &me, &id).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if s.owner != me.id {
        return json_err(
            StatusCode::FORBIDDEN,
            "owner_only",
            "only the secret owner can grant it",
        );
    }
    let Some(g) = parse(&body).filter(|g| g.device.is_none() || device_pick_on()) else {
        // 문구는 TS(zod 오류 JSON)와 다르다 — 대조는 상태·코드만 본다.
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "body: invalid");
    };
    match sqlx::query(EXPIRED_SQL)
        .bind(&id)
        .fetch_optional(&st.read)
        .await
    {
        Ok(Some(_)) => {
            return json_err(
                StatusCode::CONFLICT,
                "secret_expired",
                "the secret has expired; replace its value or extend expiresAt first",
            );
        }
        Ok(None) => {}
        Err(e) => return internal(e),
    }
    type A = (String, Option<String>, Option<String>);
    let agent: Option<A> = match sqlx::query_as(AGENT_SQL)
        .bind(&g.agent_id)
        .fetch_optional(&st.read)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let Some((_, operator_id, owner)) = agent else {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    };
    if owner.as_deref() != Some(me.id.as_str()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "not_own_agent",
            "secrets can only be given to your own agents",
        );
    }
    if let Some(ch) = &g.channel_id {
        match sqlx::query(CHANNEL_SQL)
            .bind(ch)
            .fetch_optional(&st.read)
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "not_found", "no such channel"),
            Err(e) => return internal(e),
        }
    }
    if g.current && operator_id.is_none() {
        return json_err(
            StatusCode::CONFLICT,
            "not_assigned",
            "the agent is not assigned to an operator; assign it first or grant with operator: \"any\"",
        );
    }
    let bound = if g.current {
        operator_id
    } else {
        g.device.clone()
    };
    // MO4 — 기기를 고르면 그 기기가 이 에이전트에 열리는지 쓰기 문장 안에서 다시 읽는다. 없는·회수된·허용 안 된 기기는 같은 409.
    // 줄에서 정하면 배정 기기도 에이전트가 도는 기기가 아닐 수 있어, 기기에 묶는 부여는 모두 다시 읽는다.
    let sql = if bound.is_some() && super::run_device::on() {
        super::secret_device::GIVE_ON_DEVICE_LINES_SQL
    } else if g.device.is_some() {
        super::secret_device::GIVE_ON_DEVICE_SQL
    } else {
        UPSERT_SQL
    };
    let written = async {
        let mut tx = st.write.begin().await?;
        super::grant_keep::lock(&mut tx, &g.agent_id).await?;
        if super::grant_keep::paused(&mut tx, &id, &g.agent_id).await? {
            return Ok(Err(paused()));
        }
        let grant: Option<String> = sqlx::query_scalar(sql)
            .bind(&id)
            .bind(&g.agent_id)
            .bind(&g.channel_id)
            .bind(&bound)
            .bind(&me.id)
            .fetch_optional(&mut *tx)
            .await?;
        // 0줄 — 그 사이 멈췄거나, 고른 기기가 이 에이전트에 열리지 않는다.
        if grant.is_none() && super::grant_keep::paused(&mut tx, &id, &g.agent_id).await? {
            return Ok(Err(paused()));
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(grant))
    }
    .await;
    let grant_id: String = match written {
        Ok(Ok(Some(v))) => v,
        Ok(Err(refused)) => return refused,
        Ok(Ok(None)) => {
            return json_err(
                StatusCode::CONFLICT,
                "operator_not_allowed",
                "that operator cannot run this agent",
            );
        }
        Err(e) => return internal(e),
    };
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action: "secret.grant.given",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&id),
            ip: ip.as_deref(),
            detail: json!({ "name": s.name, "grantId": grant_id, "agentId": g.agent_id, "channelId": g.channel_id, "operatorId": bound }),
        },
    )
    .await;
    json_ok(json!({ "grantId": grant_id, "operatorId": bound }).to_string())
}

const RE_CUR_SQL: &str = "select g.agent_id::text, g.channel_id::text, g.operator_id::text, \
       to_char(g.suspended_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), g.suspend_reason, \
       asg.operator_id::text, c.owner_account_id::text, a.deleted_at is not null \
       from secret_grant g join account a on a.id = g.agent_id \
       left join agent_assignment asg on asg.agent_id = g.agent_id \
       left join agent_config c on c.account_id = g.agent_id \
      where g.id = $1::uuid and g.secret_id = $2::uuid";
const RE_DISABLED_SQL: &str =
    "select 1 from account where id = $1::uuid and disabled_at is not null";
/// TS `newer(seen)` — 본 뒤(또는 본 것이 없는데 정지 뒤)에 남은 `secret.grant.suspended` 기록.
macro_rules! re_newer {
    ($seen:literal) => {
        concat!(
            "select 1 from audit_log al where al.action = 'secret.grant.suspended' and al.target = g.agent_id::text \
               and al.at >= g.suspended_at and (",
            $seen,
            "::timestamptz is null or date_trunc('milliseconds', al.at) > ",
            $seen,
            "::timestamptz)"
        )
    };
}
const RE_CHANGED_SQL: &str = concat!(
    "select 1 from secret_grant g where g.id = $1::uuid and exists (",
    re_newer!("$2"),
    ")"
);
const RE_UPDATE_SQL: &str = concat!(
    "update secret_grant g set granted_by = $4::uuid, granted_at = now(), \
       suspended_at = null, suspend_reason = null \
      where g.id = $1::uuid and g.secret_id = $2::uuid and g.suspended_at is not null \
        and exists (select 1 from account a join agent_config c on c.account_id = a.id \
                     where a.id = g.agent_id and a.deleted_at is null and a.disabled_at is null and c.owner_account_id = $4::uuid) \
        and not exists (select 1 from secret x where x.id = g.secret_id and x.expires_at <= now()) \
        and g.operator_id is not distinct from $3::uuid \
        and not exists (",
    re_newer!("$5"),
    ")"
);

/// 부여의 기기(`$2`)에서 그 에이전트(`$1`)가 돌 수 있나 — 기기 고르기([`device_pick_on`])가 꺼져 있으면 배정된 기기뿐이다.
const RE_DEVICE_ASSIGNED_SQL: &str = "select exists (select 1 from agent_assignment asg \
      where asg.agent_id = $1::uuid and asg.operator_id = $2::uuid)";
/// [`RE_DEVICE_ASSIGNED_SQL`] 의 기기 고르기 켬 판 — 기기를 골라 줄 때와 같은 조건이다.
const RE_DEVICE_SQL: &str = concat!(
    "select ",
    super::secret_device::bound_ok_sql!("$1::uuid", "$2::uuid")
);
/// [`RE_DEVICE_SQL`] 의 줄 판. 거짓은 그 기기의 로그인이 모두 풀린 것이고, 그 기기에 근거가 없으면 null 이다.
const RE_DEVICE_LINES_SQL: &str = concat!(
    super::run_device::run_device_ctes!("a.id = $1::uuid"),
    " select bool_or(b.awake) from basis b where b.operator_id = $2::uuid"
);

/// 부여의 기기에서 그 에이전트가 지금 돌 수 있나 — 정지 카드가 다시 승인 앞에 보이는 값이다. 판정은 [`reapprove`] 가 다시 한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeviceState {
    Runs,
    /// 근거는 있는데 그 기기의 로그인이 모두 풀렸다.
    SignedOut,
    /// 배정으로만 판정하는 서버인데 배정이 없다.
    Unassigned,
    Elsewhere,
    /// 읽지 못했다.
    Unknown,
}

impl DeviceState {
    pub(super) fn code(self) -> &'static str {
        match self {
            DeviceState::Runs => "runs",
            DeviceState::SignedOut => "signed_out",
            DeviceState::Unassigned => "unassigned",
            DeviceState::Elsewhere => "elsewhere",
            DeviceState::Unknown => "unknown",
        }
    }
}

/// 기기에 묶인 부여 하나 — 에이전트, 부여의 기기, 지금 배정된 기기.
pub(super) struct Bound {
    pub agent: String,
    pub device: String,
    pub assigned: Option<String>,
}

const STATES_PICK_SQL: &str = concat!(
    "select ",
    super::secret_device::bound_ok_sql!("x.agent", "x.device"),
    " from unnest($1::text[]::uuid[], $2::text[]::uuid[]) with ordinality x(agent, device, n) order by x.n"
);

/// 부여마다 지금 상태. [`reapprove`] 와 같은 기준이다. 답의 차례는 `of` 와 같다.
pub(super) async fn device_states(read: &sqlx::PgPool, of: &[Bound]) -> Vec<DeviceState> {
    let states = async {
        let agents: Vec<String> = of.iter().map(|b| b.agent.clone()).collect();
        if let Some(stands) = super::run_device::stands_now(&agents).await? {
            let at = |b: &Bound| {
                stands
                    .iter()
                    .find(|(a, d, _)| *a == b.agent && *d == b.device)
                    .map(|s| s.2)
            };
            return Ok(of
                .iter()
                .map(|b| match at(b) {
                    Some(true) => DeviceState::Runs,
                    Some(false) => DeviceState::SignedOut,
                    None => DeviceState::Elsewhere,
                })
                .collect());
        }
        if device_pick_on() {
            let devices: Vec<&str> = of.iter().map(|b| b.device.as_str()).collect();
            let ok: Vec<bool> = sqlx::query_scalar(STATES_PICK_SQL)
                .bind(&agents)
                .bind(&devices)
                .fetch_all(read)
                .await?;
            return Ok(ok
                .into_iter()
                .map(|ok| match ok {
                    true => DeviceState::Runs,
                    false => DeviceState::Elsewhere,
                })
                .collect());
        }
        Ok::<Vec<_>, sqlx::Error>(
            of.iter()
                .map(|b| match &b.assigned {
                    None => DeviceState::Unassigned,
                    Some(a) if *a == b.device => DeviceState::Runs,
                    Some(_) => DeviceState::Elsewhere,
                })
                .collect(),
        )
    };
    match states.await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("grant device states: {}", crate::db_trace::kind(&e));
            vec![DeviceState::Unknown; of.len()]
        }
    }
}

/// zod `{ seenChangedAt: datetime({offset:true}).nullable() }.strict()` — 본문이 없으면 `{}`(→ 거절).
/// `Some(None)` 은 null, `Some(Some(s))` 는 원문 그대로(TS 도 원문을 `::timestamptz` 로 넘긴다).
fn parse_seen(body: &Body) -> Option<Option<String>> {
    let o = match body {
        Body::Json(Value::Object(o)) => o,
        _ => return None,
    };
    if o.len() != 1 {
        return None;
    }
    match o.get("seenChangedAt")? {
        Value::Null => Some(None),
        Value::String(s) if crate::write::zod_datetime_offset(s).is_ok() => Some(Some(s.clone())),
        _ => None,
    }
}

fn no_grant() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such grant")
}

fn conflict(code: &str, msg: &str) -> Response {
    json_err(StatusCode::CONFLICT, code, msg)
}

/// 멈춘 부여에 온 주기 — [`reapprove`] 로 보낸다.
fn paused() -> Response {
    use super::grant_keep::{PAUSED_CODE, PAUSED_MESSAGE};
    conflict(PAUSED_CODE, PAUSED_MESSAGE)
}

/// `POST /secrets/:id/grants/:grantId/reapprove` — 정지된 부여를 소유자가 다시 승인한다(TS 같은 줄).
/// 부여의 기기는 바꾸지 않는다 — 다른 기기에 주려면 거두고 다시 준다.
/// 순서: 401 → 로그인 세션만 403 `session_required` → 사람·불러오기(`load`) → 소유자만 403 `owner_only` → grantId uuid 아니면 404 → 본문 400 →
/// 없거나 지운 에이전트 404 → 정지 아님 409 → 만료 409 → 내 에이전트 아님 403 → 꺼짐 409 → 배정 없음 409 →
/// 본 뒤 바뀜 409 `changed_since` → 부여의 기기에서 에이전트가 돌 수 없음 409 `operator_not_allowed`(로그인이 풀린 것뿐이면 `device_signed_out`) → 조건부 갱신 0 줄이면 409 `state_changed` → 감사 `secret.grant.reapproved` → 200.
pub async fn reapprove(
    State(st): State<Arc<SecretsReadState>>,
    Path((id, grant_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (body, RequireAccount(me, auth), parts) =
        match crate::writes_settings::body_then::<RequireAccount>(req).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    if let Some(r) = session_required(&me, &auth) {
        return r;
    }
    let s = match load(&st.read, &me, &id).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    if s.owner != me.id {
        return json_err(
            StatusCode::FORBIDDEN,
            "owner_only",
            "only the secret owner can re-approve a grant",
        );
    }
    if !crate::lists::is_zod_uuid(&grant_id) {
        return no_grant();
    }
    let Some(seen) = parse_seen(&body) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "seenChangedAt (the lastChangedAt you reviewed, or null) is required",
        );
    };
    type Cur = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
    );
    let cur: Option<Cur> = match sqlx::query_as(RE_CUR_SQL)
        .bind(&grant_id)
        .bind(&id)
        .fetch_optional(&st.read)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let Some((
        agent_id,
        channel_id,
        operator_id,
        suspended_at,
        suspend_reason,
        assigned,
        agent_owner,
        deleted,
    )) = cur
    else {
        return no_grant();
    };
    if deleted {
        return no_grant();
    }
    let Some(suspended_at) = suspended_at else {
        return conflict("not_suspended", "the grant is not suspended");
    };
    match sqlx::query(EXPIRED_SQL)
        .bind(&id)
        .fetch_optional(&st.read)
        .await
    {
        Ok(Some(_)) => {
            return conflict(
                "secret_expired",
                "the secret has expired; replace its value or extend expiresAt first",
            );
        }
        Ok(None) => {}
        Err(e) => return internal(e),
    }
    if agent_owner.as_deref() != Some(me.id.as_str()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "not_own_agent",
            "secrets can only be given to your own agents",
        );
    }
    match sqlx::query(RE_DISABLED_SQL)
        .bind(&agent_id)
        .fetch_optional(&st.read)
        .await
    {
        Ok(Some(_)) => return conflict("agent_disabled", "enable the agent before re-approving"),
        Ok(None) => {}
        Err(e) => return internal(e),
    }
    if operator_id.is_some() && assigned.is_none() && !device_pick_on() && !super::run_device::on()
    {
        return conflict(
            "not_assigned",
            "the agent is not assigned to an operator; assign it first, or revoke this grant and grant again with operator: \"any\"",
        );
    }
    match sqlx::query(RE_CHANGED_SQL)
        .bind(&grant_id)
        .bind(&seen)
        .fetch_optional(&st.read)
        .await
    {
        Ok(Some(_)) => {
            return conflict(
                "changed_since",
                "the agent definition changed after you reviewed it; reload and review again",
            );
        }
        Ok(None) => {}
        Err(e) => return internal(e),
    }
    // 정의 저장과 줄을 선다 — 저장 중이면 그 정지 기록이 커밋된 뒤에 「본 뒤 바뀌었나」를 본다.
    let written = async {
        let mut tx = st.write.begin().await?;
        super::grant_keep::lock(&mut tx, &agent_id).await?;
        if let Some(device) = &operator_id {
            let sql = if super::run_device::on() {
                RE_DEVICE_LINES_SQL
            } else if device_pick_on() {
                RE_DEVICE_SQL
            } else {
                RE_DEVICE_ASSIGNED_SQL
            };
            let runs: Option<bool> = sqlx::query_scalar(sql)
                .bind(&agent_id)
                .bind(device)
                .fetch_one(&mut *tx)
                .await?;
            // 로그인이 풀렸다는 답은 줄 판에서만 온다 — 나머지 둘의 거짓은 「그 기기에서 돌지 않는다」다.
            match runs {
                Some(true) => {}
                Some(false) if super::run_device::on() => {
                    return Ok(Err(DeviceState::SignedOut));
                }
                _ => return Ok(Err(DeviceState::Elsewhere)),
            }
        }
        let n = sqlx::query(RE_UPDATE_SQL)
            .bind(&grant_id)
            .bind(&id)
            .bind(&operator_id)
            .bind(&me.id)
            .bind(&seen)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(n))
    }
    .await;
    let n = match written {
        Ok(Ok(n)) => n,
        Ok(Err(DeviceState::SignedOut)) => {
            return conflict(
                "device_signed_out",
                "the agent is signed out on the device of this grant; sign in there and re-approve again",
            );
        }
        Ok(Err(_)) => {
            return conflict(
                "operator_not_allowed",
                "the agent no longer runs on the device of this grant; revoke the grant and give it again",
            );
        }
        Err(e) => return internal(e),
    };
    if n == 0 {
        return conflict(
            "state_changed",
            "the grant or agent changed while re-approving; reload and try again",
        );
    }
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action: "secret.grant.reapproved",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&id),
            ip: ip.as_deref(),
            detail: json!({
                "name": s.name, "grantId": grant_id, "agentId": agent_id, "channelId": channel_id,
                "operatorId": operator_id, "previousOperatorId": operator_id,
                "suspendReason": suspend_reason, "suspendedAt": suspended_at,
            }),
        },
    )
    .await;
    json_ok(json!({ "grantId": grant_id, "operatorId": operator_id }).to_string())
}

pub fn routes(
    st: SecretsReadState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<SecretsReadState>>::new()
        .put("/secrets/{id}/grants", give)
        .post("/secrets/{id}/grants/{grant_id}/reapprove", reapprove)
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

    const A: &str = "0b9f6c1e-1d2a-4c3b-9e8f-7a6b5c4d3e2f";

    #[test]
    fn parse_matches_zod() {
        let ok = parse(&Body::Json(json!({ "agentId": A, "x": 1 }))).unwrap();
        assert_eq!(ok.channel_id, None);
        assert!(ok.current);
        let any = parse(&Body::Json(
            json!({ "agentId": A, "channelId": A, "operator": "any" }),
        ))
        .unwrap();
        assert_eq!(any.channel_id.as_deref(), Some(A));
        assert!(!any.current);
        assert!(parse(&Body::None).is_none());
        assert!(parse(&Body::Text("x".into())).is_none());
        assert!(parse(&Body::Json(json!({ "agentId": A, "operator": "x" }))).is_none());
        // MO4 — 기기 id 는 uuid 모양일 때만(켜졌는지는 `give` 가 본다).
        let dev = parse(&Body::Json(json!({ "agentId": A, "operator": A }))).unwrap();
        assert!(!dev.current);
        assert_eq!(dev.device.as_deref(), Some(A));
        assert!(ok.device.is_none() && any.device.is_none());
        assert!(!device_pick_on());
        assert!(parse(&Body::Json(json!({ "agentId": A, "channelId": "nope" }))).is_none());
        assert!(parse(&Body::Json(json!({ "agentId": "nope" }))).is_none());
    }

    #[test]
    fn only_a_signed_in_human_passes() {
        use crate::auth::Via;
        let who = |kind: &str| Account {
            id: A.into(),
            handle: "h".into(),
            display_name: "H".into(),
            kind: kind.into(),
            is_admin: true,
            role: "owner".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        };
        let via = |via| Auth {
            via,
            ..Auth::default()
        };
        assert!(session_required(&who("human"), &via(Some(Via::Session))).is_none());
        for v in [Some(Via::Pat), Some(Via::Operator), None] {
            assert!(session_required(&who("human"), &via(v)).is_some(), "{v:?}");
        }
    }

    #[test]
    fn never_reads_values() {
        for q in [
            EXPIRED_SQL,
            AGENT_SQL,
            CHANNEL_SQL,
            UPSERT_SQL,
            RE_CUR_SQL,
            RE_DISABLED_SQL,
            RE_CHANGED_SQL,
            RE_UPDATE_SQL,
            RE_DEVICE_ASSIGNED_SQL,
            RE_DEVICE_SQL,
        ] {
            assert!(!q.contains("sealed"), "{q}");
        }
    }

    #[test]
    fn parse_seen_matches_zod_strict() {
        assert_eq!(
            parse_seen(&Body::Json(json!({ "seenChangedAt": null }))),
            Some(None)
        );
        let t = "2026-01-02T03:04:05.123+09:00";
        assert_eq!(
            parse_seen(&Body::Json(json!({ "seenChangedAt": t }))),
            Some(Some(t.to_owned()))
        );
        assert!(parse_seen(&Body::None).is_none());
        assert!(parse_seen(&Body::Json(json!({}))).is_none());
        assert!(parse_seen(&Body::Json(json!({ "seenChangedAt": null, "x": 1 }))).is_none());
        assert!(parse_seen(&Body::Json(json!({ "seenChangedAt": "yesterday" }))).is_none());
        assert!(parse_seen(&Body::Json(json!({ "seenChangedAt": 1 }))).is_none());
    }

    #[test]
    fn reapprove_sql_rechecks_and_binds_seen() {
        assert!(RE_CHANGED_SQL.contains("$2::timestamptz is null"));
        assert!(RE_UPDATE_SQL.contains("$5::timestamptz is null"));
        assert!(RE_UPDATE_SQL.contains("a.disabled_at is null"));
        assert!(RE_UPDATE_SQL.contains("g.suspended_at is not null"));
        assert!(!RE_UPDATE_SQL.contains("$6"));
        assert!(!RE_UPDATE_SQL.contains("set operator_id"));
        assert!(RE_UPDATE_SQL.contains("g.operator_id is not distinct from $3::uuid"));
    }

    #[test]
    fn giving_never_revives_a_paused_grant() {
        for q in [UPSERT_SQL, super::super::secret_device::GIVE_ON_DEVICE_SQL] {
            assert!(!q.contains("suspended_at = null"), "{q}");
            assert!(q.contains("where secret_grant.suspended_at is null"), "{q}");
        }
    }

    #[test]
    fn privileges_cover_reapprove_and_audit() {
        for p in [
            ("secret_grant.suspended_at", "SELECT"),
            ("account.disabled_at", "SELECT"),
            ("audit_log.at", "SELECT"),
            ("audit_log.detail", "INSERT"),
        ] {
            assert!(SECRET_GRANT_GIVE_PRIVILEGES.contains(&p), "{p:?}");
        }
    }
}
