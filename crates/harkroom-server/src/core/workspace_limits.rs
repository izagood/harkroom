//! env 정리 ⑤-a — 서버 env 로만 정하던 워크스페이스 값을 DB(`workspace_profile`·`agent_config`, 237)에서 읽는다.
//!
//! 읽는 순서는 **DB → env → 코드 기본값**이다. DB 칸이 null 이면 지금처럼 env 를 읽으므로, 마이그를 깔아도 운영 동작은
//! 바뀌지 않는다. 관리자가 값을 적은 뒤 매니페스트의 env 를 지운다.
//!
//! 꼴 판정은 원래 자리의 파서가 정본이다(`review_verdict::Gates::parse`·`merge_scope::Owners::parse`) — DB 글자도 같은
//! 파서를 지난다. 숫자 칸은 마이그의 check 가 범위를 막고, 여기서는 범위 밖이면 없는 값으로 본다(두 번 막는다).
//!
//! 권한이 모자라면([`WORKSPACE_LIMITS_PRIVILEGES`]) DB 를 읽지 않고 env 로 머문다 — 칸 GRANT 가 늦게 깔려도 기동이 깨지지 않는다.
//!
//! 쓰는 자리는 요청 길(머지 판정·키 예산·잡기)이라 쓰임마다 DB 를 읽지 않는다. 프로세스에 사본([`snapshot`])을 하나 두고
//! [`spawn_refresh`] 가 1분마다, 관리자 저장([`routes`]) 이 저장 직후 새로 읽는다. 사본이 비어 있으면(권한 없음·첫 읽기 전) env 그대로다.
use crate::auth::{Account, Auth, RequireAccount, RequireAdmin, Via};
use crate::directory::{internal, json_err, json_ok};
use crate::write::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};

/// 읽기 풀이 쓰는 칸 권한.
pub const WORKSPACE_LIMITS_PRIVILEGES: &[(&str, &str)] = &[
    ("workspace_profile.review_gates", "SELECT"),
    ("workspace_profile.merge_scope_owners", "SELECT"),
    ("workspace_profile.key_daily_token_cap", "SELECT"),
    ("workspace_profile.root_turn_cap", "SELECT"),
    ("workspace_profile.background_daily_max", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.turn_cap", "SELECT"),
    ("agent_config.self_piece_cap", "SELECT"),
];

/// 관리자 저장(`PUT /settings/workspace-limits`·`/settings/agent-limits`)이 쓰기 풀에 바라는 권한.
pub const WORKSPACE_LIMITS_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("workspace_profile.review_gates", "UPDATE"),
    ("workspace_profile.merge_scope_owners", "UPDATE"),
    ("workspace_profile.key_daily_token_cap", "UPDATE"),
    ("workspace_profile.root_turn_cap", "UPDATE"),
    ("workspace_profile.background_daily_max", "UPDATE"),
    ("agent_config.turn_cap", "UPDATE"),
    ("agent_config.self_piece_cap", "UPDATE"),
    ("audit_log", "INSERT"),
];

/// 숫자 칸의 범위(마이그 check 와 같다).
pub const KEY_CAP_RANGE: std::ops::RangeInclusive<i64> = 1..=1_000_000_000_000_000;
pub const ROOT_TURN_RANGE: std::ops::RangeInclusive<i64> = 1..=10_000;
pub const BACKGROUND_RANGE: std::ops::RangeInclusive<i64> = 0..=1000;
/// 에이전트 칸 — 0 은 상한 없음.
pub const AGENT_CAP_RANGE: std::ops::RangeInclusive<i64> = 0..=256;

/// 백그라운드 하루 합의 기본값 — `bg_produce::daily_max(None)` 과 같다.
pub const BACKGROUND_DAILY_DEFAULT: i64 = 50;

/// `workspace_profile` 의 새 칸 원문(null 은 None).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub review_gates: Option<String>,
    pub merge_scope_owners: Option<String>,
    pub key_daily_token_cap: Option<i64>,
    pub root_turn_cap: Option<i64>,
    pub background_daily_max: Option<i64>,
}

/// 한 행을 읽는다. 행이 없으면(077 이 늘 하나 넣는다) 빈 값.
pub async fn load(pool: &PgPool) -> sqlx::Result<Row> {
    type Raw = (
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i32>,
        Option<i32>,
    );
    let r: Option<Raw> =
        sqlx::query_as(
            "select review_gates, merge_scope_owners, key_daily_token_cap, root_turn_cap, background_daily_max \
             from workspace_profile where id",
        )
        .fetch_optional(pool)
        .await?;
    Ok(r.map(|(g, o, k, rt, bg)| Row {
        review_gates: g,
        merge_scope_owners: o,
        key_daily_token_cap: k,
        root_turn_cap: rt.map(i64::from),
        background_daily_max: bg.map(i64::from),
    })
    .unwrap_or_default())
}

/// 에이전트 한 줄의 칸(null 은 None — 워크스페이스 env·기본). 0 은 상한 없음.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AgentCaps {
    pub turn_cap: Option<i64>,
    pub self_piece_cap: Option<i64>,
}

/// 프로세스 사본 — 워크스페이스 행 + 칸이 적힌 에이전트(소문자 id).
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub ws: Row,
    pub agents: HashMap<String, AgentCaps>,
}

static SNAP: LazyLock<RwLock<Arc<Snapshot>>> = LazyLock::new(Default::default);

/// 지금 사본(읽기 실패·권한 없음이면 빈 사본 = env 그대로).
pub fn snapshot() -> Arc<Snapshot> {
    SNAP.read().map(|g| g.clone()).unwrap_or_default()
}

fn install(s: Snapshot) {
    if let Ok(mut g) = SNAP.write() {
        *g = Arc::new(s);
    }
}

/// 칸이 적힌 에이전트만 읽는다.
pub async fn load_agents(pool: &PgPool) -> sqlx::Result<HashMap<String, AgentCaps>> {
    let rows: Vec<(String, Option<i32>, Option<i32>)> = sqlx::query_as(
        "select account_id::text, turn_cap, self_piece_cap from agent_config \
          where turn_cap is not null or self_piece_cap is not null",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, t, p)| {
            (
                id.to_ascii_lowercase(),
                AgentCaps {
                    turn_cap: t.map(i64::from),
                    self_piece_cap: p.map(i64::from),
                },
            )
        })
        .collect())
}

/// DB 에서 사본을 새로 읽어 갈아 끼운다. 실패하면 앞 사본을 그대로 둔다.
pub async fn refresh(pool: &PgPool) -> sqlx::Result<()> {
    let ws = load(pool).await?;
    let agents = load_agents(pool).await?;
    install(Snapshot { ws, agents });
    Ok(())
}

/// 1분마다 사본을 새로 읽는다(`main.rs` 가 권한이 다 있을 때만 띄운다). 첫 읽기는 바로 한다.
pub fn spawn_refresh(pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(60));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            if let Err(e) = refresh(&pool).await {
                eprintln!(
                    "loop workspace.limits: refresh failed ({})",
                    e.as_database_error().map_or("io", |_| "db")
                );
            }
        }
    })
}

/// 에이전트 칸(순수): DB 0 = 상한 없음(None), 1..=256 = 그 값, null·범위 밖 = `fallback`(env·기본).
pub fn agent_cap(db: Option<i64>, fallback: impl FnOnce() -> Option<i64>) -> Option<i64> {
    match db {
        Some(0) => None,
        Some(n) if AGENT_CAP_RANGE.contains(&n) => Some(n),
        _ => fallback(),
    }
}

/// 백그라운드 하루 합 — 지금 사본과 env 로(회차마다 부른다).
pub fn background_daily_max_now() -> i64 {
    let env = std::env::var("HARKROOM_BACKGROUND_DAILY_MAX").ok();
    background_daily_max(snapshot().ws.background_daily_max, env.as_deref())
}

/// 글자 칸: DB 값이 있으면(빈 문자열 아님) 그것, 아니면 env(순수).
pub fn text_or_env<'a>(db: Option<&'a str>, env: Option<&'a str>) -> Option<&'a str> {
    db.filter(|s| !s.trim().is_empty()).or(env)
}

/// 숫자 칸: DB 값이 범위 안이면 그것, 아니면 env 를 그 칸의 파서로(순수).
pub fn num_or_env(
    db: Option<i64>,
    range: std::ops::RangeInclusive<i64>,
    env: Option<&str>,
    parse_env: impl Fn(Option<&str>) -> Option<i64>,
) -> Option<i64> {
    match db {
        Some(n) if range.contains(&n) => Some(n),
        _ => parse_env(env),
    }
}

/// 백그라운드 하루 합: DB(0..=1000, 0 은 끔) → env(`bg_produce::daily_max` 규칙 — 빈 글자 = 0) → 기본 50(순수).
/// DB 칸의 null 은 「기본」이다 — env 빈 글자의 0(끔)과 다르다.
pub fn background_daily_max(db: Option<i64>, env: Option<&str>) -> i64 {
    match db {
        Some(n) if (0..=1000).contains(&n) => n,
        _ if env.is_some() => crate::loops::bg_produce::daily_max(env),
        _ => BACKGROUND_DAILY_DEFAULT,
    }
}

// ── 관리자 API ────────────────────────────────────────────────────────────────

/// 한 칸의 바꿈: 칸이 본문에 없으면 그대로, `null` 이면 비움(env·기본으로 돌아감), 값이면 그 값.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Patch<T> {
    #[default]
    Keep,
    Set(Option<T>),
}

impl<T> Patch<T> {
    fn given(&self) -> bool {
        matches!(self, Patch::Set(_))
    }
    fn value(&self) -> Option<&T> {
        match self {
            Patch::Set(Some(v)) => Some(v),
            _ => None,
        }
    }
}

/// `PUT /settings/workspace-limits` 본문.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WsPatch {
    pub review_gates: Patch<String>,
    pub merge_scope_owners: Patch<String>,
    pub key_daily_token_cap: Patch<i64>,
    pub root_turn_cap: Patch<i64>,
    pub background_daily_max: Patch<i64>,
}

fn num_patch(v: &Value, range: &std::ops::RangeInclusive<i64>) -> Result<Patch<i64>, ()> {
    match v {
        Value::Null => Ok(Patch::Set(None)),
        Value::Number(n) => match n.as_i64() {
            Some(n) if range.contains(&n) => Ok(Patch::Set(Some(n))),
            _ => Err(()),
        },
        _ => Err(()),
    }
}

/// 본문 → 바꿈(순수). 모르는 칸·꼴 틀림은 그 칸 이름으로 거절한다. 글자 칸은 원래 자리 파서를 지나야 한다(반쯤 읽히는 값은 못 적는다).
pub fn parse_ws_patch(body: &Value) -> Result<WsPatch, &'static str> {
    let Value::Object(o) = body else {
        return Err("body");
    };
    let mut p = WsPatch::default();
    for (k, v) in o {
        match k.as_str() {
            "reviewGates" => {
                p.review_gates = match v {
                    Value::Null => Patch::Set(None),
                    Value::String(s) if s.trim().is_empty() => Patch::Set(None),
                    Value::String(s)
                        if s.len() <= 8192
                            && !super::review_verdict::Gates::parse(Some(s)).is_empty() =>
                    {
                        Patch::Set(Some(s.trim().to_owned()))
                    }
                    _ => return Err("reviewGates"),
                }
            }
            "mergeScopeOwners" => {
                p.merge_scope_owners = match v {
                    Value::Null => Patch::Set(None),
                    Value::String(s) if s.trim().is_empty() => Patch::Set(None),
                    Value::String(s)
                        if s.len() <= 4096
                            && !super::merge_scope::Owners::parse(Some(s)).is_empty() =>
                    {
                        Patch::Set(Some(s.trim().to_owned()))
                    }
                    _ => return Err("mergeScopeOwners"),
                }
            }
            "keyDailyTokenCap" => {
                p.key_daily_token_cap =
                    num_patch(v, &KEY_CAP_RANGE).map_err(|_| "keyDailyTokenCap")?
            }
            "rootTurnCap" => {
                p.root_turn_cap = num_patch(v, &ROOT_TURN_RANGE).map_err(|_| "rootTurnCap")?
            }
            "backgroundDailyMax" => {
                p.background_daily_max =
                    num_patch(v, &BACKGROUND_RANGE).map_err(|_| "backgroundDailyMax")?
            }
            _ => return Err("unknown_field"),
        }
    }
    Ok(p)
}

/// `PUT /settings/agent-limits` 본문(순수) — `agentId` 와 두 칸(없으면 그대로, null 은 비움, 0 은 상한 없음).
pub fn parse_agent_patch(body: &Value) -> Result<(String, Patch<i64>, Patch<i64>), &'static str> {
    let Value::Object(o) = body else {
        return Err("body");
    };
    let mut id = None;
    let (mut t, mut pc) = (Patch::Keep, Patch::Keep);
    for (k, v) in o {
        match k.as_str() {
            "agentId" => match v.as_str().filter(|s| is_uuid(s)) {
                Some(u) => id = Some(u.to_ascii_lowercase()),
                None => return Err("agentId"),
            },
            "turnCap" => t = num_patch(v, &AGENT_CAP_RANGE).map_err(|_| "turnCap")?,
            "selfPieceCap" => pc = num_patch(v, &AGENT_CAP_RANGE).map_err(|_| "selfPieceCap")?,
            _ => return Err("unknown_field"),
        }
    }
    Ok((id.ok_or("agentId")?, t, pc))
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[derive(Clone)]
pub struct LimitsState {
    pub read: PgPool,
    /// 쓰기 풀 — 있으면 `PUT` 둘도 단다.
    pub write: Option<PgPool>,
    pub trust: Arc<crate::trust_proxy::TrustProxy>,
}

fn row_json(r: &Row) -> Value {
    json!({
        "reviewGates": r.review_gates, "mergeScopeOwners": r.merge_scope_owners,
        "keyDailyTokenCap": r.key_daily_token_cap, "rootTurnCap": r.root_turn_cap,
        "backgroundDailyMax": r.background_daily_max,
    })
}

/// 지금 적용 값(DB → env → 기본) — 화면의 「기본」 칩·회색 값에 쓴다.
fn effective_json() -> Value {
    json!({
        "reviewGatesSet": !super::review_verdict::Gates::from_env().is_empty(),
        "mergeScopeOwnersSet": !super::merge_scope::Owners::from_env().is_empty(),
        "keyDailyTokenCap": super::key_budget::cap_from_env(),
        "rootTurnCap": super::root_budget::turn_cap_from_env(),
        "backgroundDailyMax": background_daily_max_now(),
        "agentTurnCap": super::turn_cap::env_cap(),
        "selfPieceCap": super::mcp::delegate_gate::env_piece_cap(),
    })
}

async fn view(pool: &PgPool) -> sqlx::Result<Value> {
    let ws = load(pool).await?;
    let agents = load_agents(pool).await?;
    let mut list: Vec<Value> = agents
        .iter()
        .map(|(id, c)| json!({ "agentId": id, "turnCap": c.turn_cap, "selfPieceCap": c.self_piece_cap }))
        .collect();
    list.sort_by(|a, b| a["agentId"].as_str().cmp(&b["agentId"].as_str()));
    Ok(json!({ "workspace": row_json(&ws), "agents": list, "effective": effective_json() }))
}

/// `GET /settings/workspace-limits` — admin.
pub async fn get_limits(State(st): State<Arc<LimitsState>>, _: RequireAdmin) -> Response {
    match view(&st.read).await {
        Ok(v) => json_ok(v.to_string()),
        Err(e) => internal(e),
    }
}

fn body_json(body: &Body) -> Option<&Value> {
    match body {
        Body::Json(v) => Some(v),
        _ => None,
    }
}

async fn audit(
    pool: &PgPool,
    st: &LimitsState,
    parts: &axum::http::request::Parts,
    me: &crate::auth::Account,
    action: &str,
    target: Option<&str>,
    detail: Value,
) {
    let ip = crate::trust_proxy::request_ip(parts, &st.trust);
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target,
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
}

/// 설정 저장은 관리자 **사람이 로그인 세션으로** 할 때만 받는다. 머지 규칙(검토 게이트·범위 owner)은 owner 만.
/// 거절이면 403 에 실을 사유를 돌려준다.
pub fn write_refusal(me: &Account, auth: &Auth, merge_rules: bool) -> Option<&'static str> {
    if !me.is_admin {
        return Some("admin only");
    }
    if me.kind != "human" || auth.via != Some(Via::Session) {
        return Some("only a signed-in person can change these settings");
    }
    if merge_rules && me.role != "owner" {
        return Some("merge rules are changed by the workspace owner only");
    }
    None
}

/// `PUT /settings/workspace-limits` — admin. 준 칸만 바꾸고 사본을 새로 읽는다. `workspace.limits.updated` 감사.
pub async fn put_limits(State(st): State<Arc<LimitsState>>, req: Request) -> Response {
    let (body, RequireAccount(me, auth), parts) =
        match crate::writes_settings::body_then::<RequireAccount>(req).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let p = match body_json(&body).ok_or("body").and_then(parse_ws_patch) {
        Ok(p) => p,
        Err(f) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", f),
    };
    let merge_rules = p.review_gates.given() || p.merge_scope_owners.given();
    if let Some(why) = write_refusal(&me, &auth, merge_rules) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", why);
    }
    let Some(pool) = st.write.as_ref() else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        );
    };
    let before = match load(&st.read).await {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    let r = sqlx::query(
        "update workspace_profile set \
           review_gates = case when $1 then $2 else review_gates end, \
           merge_scope_owners = case when $3 then $4 else merge_scope_owners end, \
           key_daily_token_cap = case when $5 then $6 else key_daily_token_cap end, \
           root_turn_cap = case when $7 then $8::int else root_turn_cap end, \
           background_daily_max = case when $9 then $10::int else background_daily_max end \
         where id",
    )
    .bind(p.review_gates.given())
    .bind(p.review_gates.value())
    .bind(p.merge_scope_owners.given())
    .bind(p.merge_scope_owners.value())
    .bind(p.key_daily_token_cap.given())
    .bind(p.key_daily_token_cap.value())
    .bind(p.root_turn_cap.given())
    .bind(p.root_turn_cap.value())
    .bind(p.background_daily_max.given())
    .bind(p.background_daily_max.value())
    .execute(pool)
    .await;
    if let Err(e) = r {
        return internal(e);
    }
    if let Err(e) = refresh(&st.read).await {
        return internal(e);
    }
    let after = snapshot().ws.clone();
    // 검토자 id·owner 이름은 감사에 그대로 둔다(관리자만 읽는다). 숫자도 그대로.
    audit(
        pool,
        &st,
        &parts,
        &me,
        "workspace.limits.updated",
        None,
        json!({ "before": row_json(&before), "after": row_json(&after) }),
    )
    .await;
    match view(&st.read).await {
        Ok(v) => json_ok(v.to_string()),
        Err(e) => internal(e),
    }
}

/// `PUT /settings/agent-limits` — admin. 그 에이전트의 두 칸. 에이전트 줄이 없으면 404.
pub async fn put_agent_limits(State(st): State<Arc<LimitsState>>, req: Request) -> Response {
    let (body, RequireAccount(me, auth), parts) =
        match crate::writes_settings::body_then::<RequireAccount>(req).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let (id, t, pc) = match body_json(&body).ok_or("body").and_then(parse_agent_patch) {
        Ok(v) => v,
        Err(f) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", f),
    };
    if let Some(why) = write_refusal(&me, &auth, false) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", why);
    }
    let Some(pool) = st.write.as_ref() else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        );
    };
    let before = snapshot().agents.get(&id).copied().unwrap_or_default();
    let r = sqlx::query(
        "update agent_config set \
           turn_cap = case when $2 then $3::int else turn_cap end, \
           self_piece_cap = case when $4 then $5::int else self_piece_cap end \
         where account_id = $1::uuid",
    )
    .bind(&id)
    .bind(t.given())
    .bind(t.value())
    .bind(pc.given())
    .bind(pc.value())
    .execute(pool)
    .await;
    match r {
        Err(e) => return internal(e),
        Ok(d) if d.rows_affected() == 0 => {
            return json_err(StatusCode::NOT_FOUND, "not_found", "agent");
        }
        Ok(_) => {}
    }
    if let Err(e) = refresh(&st.read).await {
        return internal(e);
    }
    let after = snapshot().agents.get(&id).copied().unwrap_or_default();
    audit(
        pool,
        &st,
        &parts,
        &me,
        "agent.limits.updated",
        Some(&id),
        json!({
            "before": { "turnCap": before.turn_cap, "selfPieceCap": before.self_piece_cap },
            "after": { "turnCap": after.turn_cap, "selfPieceCap": after.self_piece_cap },
        }),
    )
    .await;
    json_ok(
        json!({ "agentId": id, "turnCap": after.turn_cap, "selfPieceCap": after.self_piece_cap })
            .to_string(),
    )
}

pub fn routes(
    st: LimitsState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<LimitsState>>::new().get("/settings/workspace-limits", get_limits);
    let t = if st.write.is_some() {
        t.put("/settings/workspace-limits", put_limits)
            .put("/settings/agent-limits", put_agent_limits)
    } else {
        t
    };
    let t = t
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

    fn acct(kind: &str, role: &str, admin: bool) -> Account {
        Account {
            id: "00000000-0000-0000-0000-000000000001".into(),
            handle: "x".into(),
            display_name: "x".into(),
            kind: kind.into(),
            is_admin: admin,
            role: role.into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    fn via(v: Via) -> Auth {
        Auth {
            via: Some(v),
            ..Auth::default()
        }
    }

    #[test]
    fn settings_write_needs_human_session_admin() {
        let s = via(Via::Session);
        assert_eq!(
            write_refusal(&acct("human", "admin", true), &s, false),
            None
        );
        assert_eq!(write_refusal(&acct("human", "owner", true), &s, true), None);
        // 에이전트 admin·PAT·오퍼레이터 토큰·admin 아님은 403
        assert!(write_refusal(&acct("agent", "admin", true), &s, false).is_some());
        assert!(write_refusal(&acct("human", "admin", true), &via(Via::Pat), false).is_some());
        assert!(write_refusal(&acct("human", "owner", true), &via(Via::Operator), true).is_some());
        assert!(write_refusal(&acct("human", "member", false), &s, false).is_some());
        // 머지 규칙은 owner 만
        assert!(write_refusal(&acct("human", "admin", true), &s, true).is_some());
    }

    #[test]
    fn db_text_wins_blank_falls_back() {
        assert_eq!(text_or_env(Some("a"), Some("b")), Some("a"));
        assert_eq!(text_or_env(Some("  "), Some("b")), Some("b"));
        assert_eq!(text_or_env(None, Some("b")), Some("b"));
        assert_eq!(text_or_env(None, None), None);
    }

    #[test]
    fn db_number_in_range_wins() {
        let p = crate::core::root_budget::parse_turn_cap;
        assert_eq!(num_or_env(Some(30), 1..=10_000, Some("5"), p), Some(30));
        assert_eq!(num_or_env(Some(0), 1..=10_000, Some("5"), p), Some(5));
        assert_eq!(num_or_env(None, 1..=10_000, Some("5"), p), Some(5));
        assert_eq!(num_or_env(None, 1..=10_000, None, p), None);
    }

    #[test]
    fn background_null_is_default_not_off() {
        assert_eq!(background_daily_max(None, None), 50);
        assert_eq!(background_daily_max(Some(0), Some("80")), 0);
        assert_eq!(background_daily_max(Some(7), None), 7);
        assert_eq!(background_daily_max(None, Some("80")), 80);
        assert_eq!(background_daily_max(Some(5000), None), 50);
    }

    #[test]
    fn agent_cap_zero_is_uncapped_null_falls_back() {
        assert_eq!(agent_cap(Some(0), || Some(8)), None);
        assert_eq!(agent_cap(Some(4), || Some(8)), Some(4));
        assert_eq!(agent_cap(None, || Some(8)), Some(8));
        assert_eq!(agent_cap(Some(999), || Some(8)), Some(8));
        // env 도 없으면(기본) 상한 없음 — 설정 칸에 적은 에이전트만 조인다.
        let env = || crate::core::turn_cap::parse_cap(None);
        assert_eq!(agent_cap(None, env), None);
        assert_eq!(agent_cap(Some(4), env), Some(4));
    }

    #[test]
    fn ws_patch_validates_each_field() {
        let id = "11111111-1111-1111-1111-111111111111";
        let p = parse_ws_patch(
            &json!({ "reviewGates": format!("security={id}"), "rootTurnCap": null }),
        )
        .unwrap();
        assert_eq!(p.review_gates, Patch::Set(Some(format!("security={id}"))));
        assert_eq!(p.root_turn_cap, Patch::Set(None));
        assert_eq!(p.merge_scope_owners, Patch::Keep);
        assert_eq!(
            parse_ws_patch(&json!({ "reviewGates": "security=nope" })),
            Err("reviewGates")
        );
        assert_eq!(
            parse_ws_patch(&json!({ "mergeScopeOwners": "a/*" })),
            Err("mergeScopeOwners")
        );
        assert_eq!(
            parse_ws_patch(&json!({ "rootTurnCap": 0 })),
            Err("rootTurnCap")
        );
        assert_eq!(
            parse_ws_patch(&json!({ "backgroundDailyMax": 0 }))
                .unwrap()
                .background_daily_max,
            Patch::Set(Some(0))
        );
        assert_eq!(
            parse_ws_patch(&json!({ "keyDailyTokenCap": 1.5 })),
            Err("keyDailyTokenCap")
        );
        assert_eq!(parse_ws_patch(&json!({ "x": 1 })), Err("unknown_field"));
        assert_eq!(
            parse_ws_patch(&json!({ "mergeScopeOwners": "" }))
                .unwrap()
                .merge_scope_owners,
            Patch::Set(None)
        );
    }

    #[test]
    fn agent_patch_needs_id() {
        let id = "11111111-1111-1111-1111-111111111111";
        let (a, t, p) = parse_agent_patch(&json!({ "agentId": id, "turnCap": 0 })).unwrap();
        assert_eq!((a.as_str(), t, p), (id, Patch::Set(Some(0)), Patch::Keep));
        assert_eq!(parse_agent_patch(&json!({ "turnCap": 1 })), Err("agentId"));
        assert_eq!(
            parse_agent_patch(&json!({ "agentId": id, "selfPieceCap": 257 })),
            Err("selfPieceCap")
        );
    }
}
