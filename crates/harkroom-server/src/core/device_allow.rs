//! 에이전트×기기 허용 표(H1) — 표 `agent_operator_allow`(migration 180). 「이 에이전트를 이 오퍼레이터에서 돌려도 된다」 한 쌍이 한 줄.
//!
//! - **기록만 한다.** 배정·러너 등록 판정은 여전히 `agent_assignment` 만 읽는다. 이 표는 배정을 따라 맞춰지는 사본이다.
//! - 스위치 [`SWITCH_ENV`] 가 `shadow` 면 관리자가 줄을 더하고 뺄 수 있다([`add`]·[`remove`]) — 「배정 ⊂ 허용」. 그때 맞추기는
//!   더한 줄을 지우지 않고, 배정이 아예 없어진 에이전트의 줄만 지운다. 스위치가 없으면 지금 그대로(사본, 더하기·빼기 라우트 404)다.
//!   더할 수 있는 조건은 [`refusal`] 한 곳이 정한다.
//! - 맞추는 길은 [`sync`] 하나다 — 배정을 쓰는 곳(배정·해제·오퍼레이터 교체·에이전트/계정 지우기)이 **커밋 뒤에** 부른다. 요청 밖
//!   (`tokio::spawn`)에서 돌고 실패는 로그 한 줄로 삼킨다: 이 표가 없거나 권한이 빠져도 배정 자체는 그대로 된다.
//!   `sync` 는 「배정에 없는 줄을 지우고, 배정에 있는 줄을 넣는다」를 다시 해도 같은 결과로 하므로, 놓친 한 번은 다음 부름이나 기동 때 맞춰진다.
//! - 켜는 곳은 `main.rs` 한 군데([`enable`]) — 쓰기 풀에 [`DEVICE_ALLOW_PRIVILEGES`] 가 다 있을 때만. 오퍼레이터 코어 권한 묶음
//!   (`write::OPERATOR_PRIVILEGES`)에 넣지 않는다: 거기 넣으면 GRANT 가 늦을 때 오퍼레이터 표면 전체가 꺼진다.
//! - 개인 자격증명 에이전트는 소유자 자신의 기기만 유효하다 — 읽을 때 줄마다 판정한다([`LIST_SQL`] 의 `effective`).
use super::exec_credential::{AddRefused, Added};
use super::exec_key_central::KeyGrant;
use serde_json::Value;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 이 기능이 쓰는 권한 — homelab GRANT 와 같아야 한다. 없으면 `main.rs` 가 켜지 않는다(나머지는 그대로 돈다).
pub const DEVICE_ALLOW_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_operator_allow", "SELECT"),
    ("agent_operator_allow", "INSERT"),
    ("agent_operator_allow", "DELETE"),
];

/// 더하기·빼기가 등록 조건을 읽는 데 쓰는 권한(전부 읽기). 없으면 더하기·빼기만 꺼진다.
pub const DEVICE_ALLOW_MANAGE_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("operator", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_exec_credential", "SELECT"),
    ("exec_credential", "SELECT"),
    ("exec_key_link", "SELECT"),
];

/// MO4 — 빼기가 그 기기에 묶인 비밀 부여를 세우는 데 쓰는 칸(`secret_device::SUSPEND_ON_REMOVE_SQL`). 없으면 빼기는 그대로 되고
/// 세우기만 빠진다(로그 한 줄) — 막는 곳은 꺼내기 판정이다.
pub const DEVICE_ALLOW_SUSPEND_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.operator_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
];

static SUSPEND: OnceLock<()> = OnceLock::new();

/// 빼기의 부여 세우기를 켠다 — `main.rs` 가 [`DEVICE_ALLOW_SUSPEND_PRIVILEGES`] 를 본 뒤.
pub fn enable_suspend() {
    let _ = SUSPEND.set(());
}

/// 더하기·빼기 스위치.
pub const SWITCH_ENV: &str = "HARKROOM_MULTI_DEVICE";

/// 스위치 글자 → 더하기·빼기를 여는가(순수). `on` 은 여기에 더해 문지기를 허용 표로 판정한다(`gate_shadow::parse_on`, MO2b).
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

pub fn switch_from_env() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::MULTI_DEVICE))
}

static POOL: OnceLock<PgPool> = OnceLock::new();
static MANAGE: OnceLock<()> = OnceLock::new();

/// 더하기·빼기를 켠다(프로세스에 한 번) — [`enable`] 뒤에, 스위치와 [`DEVICE_ALLOW_MANAGE_PRIVILEGES`] 가 다 있을 때만.
pub fn enable_manage() {
    let _ = MANAGE.set(());
}

/// 더하기·빼기가 켜졌나.
pub fn manage_on() -> bool {
    POOL.get().is_some() && MANAGE.get().is_some()
}

static LINES: OnceLock<()> = OnceLock::new();

/// AG4 — 더하기 판정을 실행 줄 상태([`super::exec_line_status::usable_on`])로 하고, 기기와 줄을 한 번에 넣고, 뺄 때 그 기기의
/// 풀 줄을 같이 빼는 것을 켠다. `main.rs` 가 실행 자격 길과 줄 상태 읽기 권한이 다 있을 때 부른다.
pub fn enable_lines() {
    let _ = LINES.set(());
}

/// 이 기기(`$2`)의 주인이 이 에이전트(`$1`)의 실행 줄에 넣은 계정 풀 가운데 이 기기에 있는 것 — 정의의 `linePools`.
/// 에이전트 주인 = 기기 주인 = 줄 주인 = 줄을 넣은 사람일 때만 나온다. 오퍼레이터가 자기 값으로 다시 잰다.
pub const LINE_POOLS_SQL: &str = "select distinct e.pool_harness, e.pool_name \
       from agent_exec_credential a \
       join exec_credential e on e.id = a.credential_id and e.kind = 'pool' \
       join operator o on o.id = $2::uuid and o.revoked_at is null \
       join agent_config c on c.account_id = a.agent_id \
      where a.agent_id = $1::uuid \
        and c.owner_account_id = o.owner_account_id \
        and e.owner_account_id = o.owner_account_id \
        and a.added_by = o.owner_account_id \
        and e.pool_harness is not null and e.pool_name is not null \
        and (e.operator_id = o.id \
             or exists (select 1 from credential_presence p where p.credential_id = e.id and p.operator_id = o.id)) \
      order by 1, 2";

pub async fn line_pools_with(
    db: impl sqlx::PgExecutor<'_>,
    agent: &str,
    operator: &str,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(LINE_POOLS_SQL)
        .bind(agent)
        .bind(operator)
        .fetch_all(db)
        .await
}

/// 그 기기로 보낼 정의에 `linePools` 를 단다. 줄 상태 읽기 권한([`enable_lines`])이 없거나 못 읽으면 달지 않는다 —
/// 그러면 오퍼레이터는 지금처럼 로컬 설정에 있는 것만 받는다. 시한에 걸린 읽기만 오류다: 풀이 빠진 정의를 보내지 않고 부른 쪽이
/// 다시 해 본다. 차례([`super::agent_disable::in_order`]) 안에서 부른다.
pub(super) async fn with_line_pools(
    mut def: Value,
    agent: &str,
    operator: &str,
) -> sqlx::Result<Value> {
    let (Some(pool), true) = (POOL.get(), LINES.get().is_some()) else {
        return Ok(def);
    };
    let read = async {
        let mut tx = super::agent_disable::read_tx(pool).await?;
        let rows = line_pools_with(&mut *tx, agent, operator).await?;
        tx.commit().await?;
        Ok(rows)
    };
    match read.await {
        Ok(rows) if rows.is_empty() => {}
        Ok(rows) => {
            if let Some(o) = def.as_object_mut() {
                let v = rows
                    .into_iter()
                    .map(|(harness, name)| serde_json::json!({ "harness": harness, "name": name }))
                    .collect();
                o.insert("linePools".into(), Value::Array(v));
            }
        }
        Err(e) if super::mcp::search::is_statement_timeout(&e) => return Err(e),
        Err(e) => eprintln!(
            "core: line pools read failed ({})",
            crate::db_trace::kind(&e)
        ),
    }
    Ok(def)
}

/// `linePools` 를 달 수 있나([`with_line_pools`]) — 아니면 풀이 바뀌어도 정의가 그대로라 다시 보낼 까닭이 없다.
pub fn line_pools_ready() -> bool {
    POOL.get().is_some() && LINES.get().is_some()
}

/// AG4 가 켜졌나 — 더하기·빼기가 켜져 있고([`manage_on`]) 줄 상태 읽기가 될 때.
pub fn lines_on() -> bool {
    manage_on() && LINES.get().is_some()
}

/// 더하기 조건 「그 기기에서 쓸 수 있는 줄이 있나」를 무엇으로 보나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judge {
    /// 옛 판정([`CHECK_SQL`] 의 `has_credential`) — 줄 상태 읽기가 안 될 때.
    Legacy,
    /// 줄 상태 판정([`line_on_device`]). `device_gate` 는 기기 판정(`secret_device`)이 막는 중인가.
    Lines { device_gate: bool },
}

/// 지금 쓸 판정.
pub fn judge_now() -> Judge {
    if lines_on() {
        Judge::Lines {
            device_gate: super::secret_device::mode() == super::secret_device::Mode::On,
        }
    } else {
        Judge::Legacy
    }
}

/// AG4 — 그 기기(`operator`)에서 쓸 수 있는 줄이 하나라도 있나(순수). 판정은 줄 상태 읽기와 같은
/// [`super::exec_line_status::usable_on`] 이다. **기기 없는 옛 로컬 줄은 세지 않는다**: 그 줄은 그 기기에 로그인된 계정으로 도는데,
/// 그 기기 주인이 이 에이전트에게 내놓았다는 표시가 줄에 없다(키 줄은 부여가, 풀 줄은 「기기 주인이 넣음」이 그 표시다).
/// 기기 로그인 줄(`operator_id` 있음)은 풀 줄과 같은 표시(그 기기 · 기기 주인이 넣음)를 `usable_on` 이 보므로 센다.
pub fn line_on_device(
    m: &super::exec_line_status::Material,
    operator: &str,
    device_gate: bool,
) -> bool {
    m.devices
        .iter()
        .find(|d| d.id == operator)
        .is_some_and(|d| {
            m.lines.iter().any(|l| {
                (l.kind != "local" || l.operator_id.is_some())
                    && super::exec_line_status::usable_on(m, l, d, device_gate).is_ok()
            })
        })
}

/// 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 켜졌을 때의 풀. 안 켜졌으면 `None`.
pub fn pool() -> Option<&'static PgPool> {
    POOL.get()
}

/// 배정에 없는 줄을 지운다. `$1` 이 null 이면 표 전체, 아니면 그 에이전트의 줄만.
pub const PRUNE_SQL: &str = "delete from agent_operator_allow w \
     where ($1::uuid is null or w.agent_id = $1::uuid) \
       and not exists (select 1 from agent_assignment a where a.agent_id = w.agent_id and a.operator_id = w.operator_id)";
/// 배정에 있는 줄을 넣는다(있으면 그대로). 범위는 [`PRUNE_SQL`] 과 같다.
pub const FILL_SQL: &str = "insert into agent_operator_allow (agent_id, operator_id, added_by, added_at) \
     select a.agent_id, a.operator_id, a.assigned_by, a.assigned_at from agent_assignment a \
      where ($1::uuid is null or a.agent_id = $1::uuid) \
     on conflict do nothing";

/// 배정이 하나도 없는 에이전트의 줄을 지운다(더한 줄 포함). 범위는 [`PRUNE_SQL`] 과 같다.
pub const PRUNE_UNASSIGNED_SQL: &str = "delete from agent_operator_allow w \
     where ($1::uuid is null or w.agent_id = $1::uuid) \
       and not exists (select 1 from agent_assignment a where a.agent_id = w.agent_id)";

/// 허용 표를 배정에 맞춘다 — `agent` 가 `None` 이면 전부. 두 문장은 한 트랜잭션이다.
pub async fn sync_with(pool: &PgPool, agent: Option<&str>) -> Result<(), sqlx::Error> {
    sync_mode_with(pool, agent, false).await
}

/// [`sync_with`] 와 같되 `keep_added` 면 「배정 ⊂ 허용」으로 맞춘다 — 더한 줄은 두고, 배정이 없는 에이전트의 줄만 지운다.
pub async fn sync_mode_with(
    pool: &PgPool,
    agent: Option<&str>,
    keep_added: bool,
) -> Result<(), sqlx::Error> {
    let prune = if keep_added {
        PRUNE_UNASSIGNED_SQL
    } else {
        PRUNE_SQL
    };
    let mut tx = pool.begin().await?;
    sqlx::query(prune).bind(agent).execute(&mut *tx).await?;
    sqlx::query(FILL_SQL).bind(agent).execute(&mut *tx).await?;
    tx.commit().await
}

/// best-effort 맞추기 — 기다리지 않는다. 켜지지 않았거나 런타임 밖이면 아무것도 안 한다. 배정을 쓴 트랜잭션이 **커밋된 뒤에** 부른다.
pub fn sync(agent: Option<&str>) {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let agent = agent.map(str::to_owned);
    rt.spawn(async move {
        if let Err(err) = sync_mode_with(pool, agent.as_deref(), manage_on()).await {
            eprintln!(
                "front: device allow sync failed: {}",
                crate::db_trace::kind(&err)
            );
        }
    });
}

/// 한 에이전트의 허용 줄. `effective` 는 지금 그 줄이 유효한지 — 오퍼레이터가 회수되지 않았고, 개인 자격증명 에이전트면 그 기기의
/// 소유자가 에이전트 소유자와 같아야 한다.
pub const LIST_SQL: &str = concat!(
    "select coalesce(json_agg(json_build_object(\
       'agentId', w.agent_id, 'operatorId', w.operator_id, 'addedBy', w.added_by, 'addedAt', ",
    crate::iso!("w.added_at"),
    ", 'effective', (o.revoked_at is null and (coalesce(c.credential_scope, 'none') <> 'personal' \
                     or c.owner_account_id = o.owner_account_id))\
     ) order by w.added_at, w.operator_id), '[]'::json)::text \
     from agent_operator_allow w \
     join operator o on o.id = w.operator_id \
     left join agent_config c on c.account_id = w.agent_id \
     where w.agent_id = $1::uuid"
);

pub async fn list(pool: &PgPool, agent_id: &str) -> Result<Vec<Value>, sqlx::Error> {
    let text: String = sqlx::query_scalar(LIST_SQL)
        .bind(agent_id)
        .fetch_one(pool)
        .await?;
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

/// MO6(D1) — 화면이 「추가로 돌릴 기기」를 그릴지 가르는 칸. `on` 은 문지기가 허용 표로 판정할 때(더한 줄이 실제로 돈다),
/// `shadow` 는 줄을 더하고 뺄 수만 있을 때(배정 하나만 돈다), 그 밖은 `off`. 스위치 글자가 아니라 **켜진 상태**를 말한다 —
/// 권한이 모자라 켜지지 않았으면 글자가 `on` 이어도 `on` 이라 하지 않는다.
pub fn mode_label(gate_on: bool, manage: bool) -> &'static str {
    if gate_on {
        "on"
    } else if manage {
        "shadow"
    } else {
        "off"
    }
}

pub fn mode() -> &'static str {
    mode_label(crate::core::gate_shadow::gate_on(), manage_on())
}

/// `GET /accounts/agents/{id}/allowed-operators` — 관리자만(`RequireAdmin`). 기능이 안 켜졌으면(권한 없음) 옮기지 않은 줄처럼 404.
pub async fn list_route(
    _admin: crate::auth::RequireAdmin,
    axum::extract::Path(agent_id): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::http::StatusCode;
    let Some(pool) = pool() else {
        return crate::directory::json_err(StatusCode::NOT_FOUND, "not_found", "not found");
    };
    if !crate::lists::is_zod_uuid(&agent_id) {
        return crate::directory::json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "id: invalid",
        );
    }
    match list(pool, &agent_id).await {
        Ok(rows) => {
            let mut v = serde_json::json!({ "allowed": rows, "mode": mode() });
            // 도는 기기를 연결에서 정하는 서버다 — 앱은 기기 더하기·빼기를 숨긴다.
            if super::run_device::on() {
                v["runDevice"] = true.into();
            }
            crate::directory::json_ok(v.to_string())
        }
        Err(e) => crate::directory::internal(e),
    }
}

/// 등록 조건을 읽는다 — (에이전트 `$1`, 오퍼레이터 `$2`) 한 줄.
/// `op_live`: 오퍼레이터가 있고 회수되지 않았나(없으면 null) · `agent_ok` · `base`: 배정된 기기 · `personal_foreign`: 개인 자격증명
/// 에이전트인데 기기 소유자가 다르다 · `has_credential`: 그 에이전트의 허용 자격 줄 중 이 기기에서 쓸 수 있는 것(살아 있는 키 줄
/// 또는 **이 기기의** 풀 줄)이 있다. 로컬 줄은 배정된 기기의 것이라 세지 않는다.
pub const CHECK_SQL: &str = "select \
       (select o.revoked_at is null from operator o where o.id = $2::uuid) as op_live, \
       exists (select 1 from account a where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null) as agent_ok, \
       (select a.operator_id::text from agent_assignment a where a.agent_id = $1::uuid) as base, \
       exists (select 1 from agent_config c join operator o on o.id = $2::uuid \
                where c.account_id = $1::uuid and coalesce(c.credential_scope, 'none') = 'personal' \
                  and c.owner_account_id is distinct from o.owner_account_id) as personal_foreign, \
       exists (select 1 from agent_exec_credential ac join exec_credential e on e.id = ac.credential_id \
                where ac.agent_id = $1::uuid \
                  and ((e.kind = 'key' and exists (select 1 from exec_key_link k \
                                                    where k.id = e.key_link_id and k.secret_id is not null)) \
                       or (e.kind = 'pool' and e.operator_id = $2::uuid))) as has_credential";

/// [`CHECK_SQL`] 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub op_live: Option<bool>,
    pub agent_ok: bool,
    pub base: Option<String>,
    pub personal_foreign: bool,
    pub has_credential: bool,
}

/// 더하기·빼기의 거절.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 에이전트나 오퍼레이터가 없다.
    NotFound,
    /// 회수된 오퍼레이터.
    OperatorRevoked,
    /// 배정(기본 기기)이 없는 에이전트에는 더할 수 없다.
    NotAssigned,
    /// 개인 자격증명 에이전트는 소유자 자신의 기기만.
    PersonalForeign,
    /// 그 기기에서 쓸 수 있는 자격 줄이 없다.
    NoCredential,
    /// 배정된 기기의 줄은 뺄 수 없다(배정을 옮기거나 해제한다).
    AssignedOperator,
    /// 같이 넣으려던 실행 줄이 거절됐다(에이전트 주인이 아님·줄 없음·풀 줄인데 그 기기 주인이 아님). 기기도 들어가지 않는다.
    LineRefused,
    /// 같이 넣으려던 줄이 「키 넣기」 줄인데 부여를 세울 수 없는 서버 상태다(기기 판정 꺼짐). 기기도 들어가지 않는다.
    KeyGateOff,
    /// 같이 넣으려던 줄이 「키 넣기」 줄인데 그 비밀의 부여가 멈춰 있다. 기기도 들어가지 않는다.
    GrantSuspended,
}

impl Refusal {
    pub fn status_code(self) -> (axum::http::StatusCode, &'static str, &'static str) {
        use axum::http::StatusCode as S;
        match self {
            Self::NotFound => (S::NOT_FOUND, "not_found", "not found"),
            Self::OperatorRevoked => (S::CONFLICT, "operator_revoked", "that operator is revoked"),
            Self::NotAssigned => (
                S::CONFLICT,
                "not_assigned",
                "assign the agent to an operator first",
            ),
            Self::PersonalForeign => (
                S::FORBIDDEN,
                "personal_on_foreign_operator",
                "an agent with a personal credential runs only on its owner's operators",
            ),
            Self::NoCredential => (
                S::CONFLICT,
                "no_credential_on_operator",
                "none of the agent's allowed credentials can be used on that operator",
            ),
            Self::AssignedOperator => (
                S::CONFLICT,
                "assigned_operator",
                "the assigned operator cannot be removed from the allow list",
            ),
            Self::LineRefused => (
                S::FORBIDDEN,
                "credential_not_allowed",
                "that credential cannot be added to the agent by this account",
            ),
            Self::KeyGateOff => (
                S::CONFLICT,
                "device_gate_off",
                "giving a key to an agent needs the device check to be on",
            ),
            Self::GrantSuspended => (
                S::CONFLICT,
                super::grant_keep::PAUSED_CODE,
                super::grant_keep::PAUSED_MESSAGE,
            ),
        }
    }
}

/// 더할 수 있나(순수). 배정된 기기 자신은 언제나 된다(이미 있는 줄이다).
pub fn refusal(c: &Check, operator: &str) -> Option<Refusal> {
    match c.op_live {
        _ if !c.agent_ok => Some(Refusal::NotFound),
        None => Some(Refusal::NotFound),
        Some(false) => Some(Refusal::OperatorRevoked),
        Some(true) => match c.base.as_deref() {
            None => Some(Refusal::NotAssigned),
            Some(base) if base == operator => None,
            Some(_) if c.personal_foreign => Some(Refusal::PersonalForeign),
            Some(_) if !c.has_credential => Some(Refusal::NoCredential),
            Some(_) => None,
        },
    }
}

async fn check(
    tx: &mut sqlx::PgConnection,
    agent: &str,
    operator: &str,
) -> Result<Check, sqlx::Error> {
    type Row = (Option<bool>, bool, Option<String>, bool, bool);
    let (op_live, agent_ok, base, personal_foreign, has_credential): Row =
        sqlx::query_as(CHECK_SQL)
            .bind(agent)
            .bind(operator)
            .fetch_one(tx)
            .await?;
    Ok(Check {
        op_live,
        agent_ok,
        base,
        personal_foreign,
        has_credential,
    })
}

/// 줄 하나를 더한다(있으면 그대로). 조건에 안 맞으면 쓰지 않는다.
pub async fn add(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    by: &str,
) -> Result<Result<(), Refusal>, sqlx::Error> {
    add_judged(pool, agent, operator, by, None, Judge::Legacy).await
}

/// AG4 — 기기 하나를 더한다. `credential` 이 있으면 그 실행 줄을 허용 목록에 **같은 tx 로** 넣는다(기기와 줄이 함께 서거나
/// 둘 다 안 선다). 순서: 목록 잠금 → 등록 조건(배정·회수·개인 자격증명) → 기기 줄 → 실행 줄 → 「그 기기에서 쓸 줄이 있나」.
/// 마지막 판정이 거절이면 tx 를 버린다 — 넣은 기기 줄·실행 줄·심은 로컬 줄이 남지 않는다.
/// - 실행 줄 넣기의 조건은 [`super::exec_credential::allow_add_in`] 그대로다(`by` 가 에이전트 주인, 풀 줄은 그 기기 주인).
///   `by` 가 사람이 직접 선 요청인지는 부른 쪽(라우트)이 본다. `credential` 은 [`Judge::Lines`] 일 때만 받는다.
/// - 기기 줄을 먼저 넣는 까닭: 풀 줄 넣기가 「배정 ∪ 더한 기기」를 읽는다.
pub async fn add_judged(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    by: &str,
    credential: Option<&str>,
    judge: Judge,
) -> Result<Result<(), Refusal>, sqlx::Error> {
    Ok(add_judged_harness(
        pool,
        agent,
        operator,
        by,
        credential,
        judge,
        KeyGrant::Denied,
    )
    .await?
    .map(|_| ()))
}

/// H2(security r1) — [`add_judged`] 와 같고, 같이 넣은 실행 줄의 하네스가 에이전트 하네스 집합에 **새로** 들었으면 그 이름을
/// 돌려준다. 그때 migration 247 트리거가 같은 tx 에서 집합에 넣고 비밀 부여를 정지했다 — 라우트가 감사를 남긴다.
/// 같이 넣는 줄이 「키 넣기」 줄이면 부여도 세운다 — `grant` 는 그 요청이 부여를 세울 수 있는지다. `Denied`(로그인 세션 아님)면 이미
/// 있는 키 줄의 쓸 기기도 늘리지 않는다.
pub async fn add_judged_harness(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    by: &str,
    credential: Option<&str>,
    judge: Judge,
    grant: KeyGrant,
) -> Result<Result<Added, Refusal>, sqlx::Error> {
    let mut added = Added::default();
    let mut tx = pool.begin().await?;
    let gate = match judge {
        Judge::Legacy if credential.is_some() => return Ok(Err(Refusal::NotFound)),
        Judge::Legacy => None,
        Judge::Lines { device_gate } => {
            sqlx::query(super::exec_credential::ALLOW_LOCK_SQL)
                .bind(agent)
                .execute(&mut *tx)
                .await?;
            if credential.is_some() {
                super::grant_keep::lock(&mut tx, agent).await?;
            }
            Some(device_gate)
        }
    };
    let c = check(&mut tx, agent, operator).await?;
    // 줄 상태로 판정할 때는 자격 줄 조건을 뒤로 미룬다(같이 넣는 줄이 그 조건을 채울 수 있다).
    let first = Check {
        has_credential: c.has_credential || gate.is_some(),
        ..c.clone()
    };
    if let Some(r) = refusal(&first, operator) {
        return Ok(Err(r));
    }
    sqlx::query(
        "insert into agent_operator_allow (agent_id, operator_id, added_by) \
         values ($1::uuid, $2::uuid, $3::uuid) on conflict do nothing",
    )
    .bind(agent)
    .bind(operator)
    .bind(by)
    .execute(&mut *tx)
    .await?;
    if let Some(device_gate) = gate {
        if let Some(cred) = credential {
            match super::exec_credential::allow_add_in_harness(
                &mut tx,
                by,
                agent,
                cred,
                true,
                grant,
                (by, grant != KeyGrant::Denied),
            )
            .await?
            {
                Err(AddRefused::KeyGateOff) => return Ok(Err(Refusal::KeyGateOff)),
                Err(AddRefused::GrantSuspended) => return Ok(Err(Refusal::GrantSuspended)),
                Err(_) => return Ok(Err(Refusal::LineRefused)),
                Ok(a) => added = a,
            }
            // 이 기기에서 쓰려고 함께 넣는 줄이다 — 키 줄이면 쓸 기기에도 더한다. 쓸 기기는 사람의 로그인 세션만 고른다.
            if grant != KeyGrant::Denied {
                added.key_device_added =
                    super::exec_line_device::add_in(&mut tx, by, agent, cred, operator).await?;
            }
        }
        // 배정된 기기 자신은 줄을 묻지 않는다(이미 도는 기기다).
        if c.base.as_deref() != Some(operator) {
            let text: Option<String> = sqlx::query_scalar(super::exec_line_status::status_sql())
                .bind(agent)
                .bind(by)
                .bind(true)
                .fetch_optional(&mut *tx)
                .await?;
            let usable = text
                .and_then(|t| serde_json::from_str(&t).ok())
                .is_some_and(|m| line_on_device(&m, operator, device_gate));
            if !usable {
                return Ok(Err(Refusal::NoCredential));
            }
        }
    }
    tx.commit().await?;
    Ok(Ok(added))
}

/// AG4 — 뺀 기기의 풀 줄을 그 에이전트의 허용 목록에서 뺀다(그 기기에서만 쓰는 줄이다). `$1` 에이전트 · `$2` 기기.
pub const REMOVE_POOL_LINES_SQL: &str = "delete from agent_exec_credential a using exec_credential c \
      where a.agent_id = $1::uuid and c.id = a.credential_id and c.kind = 'pool' and c.operator_id = $2::uuid";

/// X6a — [`REMOVE_POOL_LINES_SQL`] 의 단계 고르기(`CRED_TIER=on`) 판. 풀 줄은 여러 기기에 「있다」(`credential_presence`) — 뺀 기기에
/// 있던 풀 줄 가운데, 그 에이전트가 돌 수 있는 다른 기기(배정 ∪ 허용 표) 어디에도 있음 줄이 없는 것만 뺀다. 뺀 기기와 상관없는 줄은
/// 그대로 둔다. 바인드 같음.
pub const REMOVE_POOL_LINES_TIER_SQL: &str = "delete from agent_exec_credential a using exec_credential c \
      where a.agent_id = $1::uuid and c.id = a.credential_id and c.kind = 'pool' \
        and exists (select 1 from credential_presence px where px.credential_id = c.id and px.operator_id = $2::uuid) \
        and not exists (select 1 from credential_presence p \
              where p.credential_id = c.id and p.operator_id <> $2::uuid \
                and (exists (select 1 from agent_assignment asg where asg.agent_id = $1::uuid and asg.operator_id = p.operator_id) \
                  or exists (select 1 from agent_operator_allow alw where alw.agent_id = $1::uuid and alw.operator_id = p.operator_id)))";

/// AG4 — 기본 줄이 빠졌으면 맨 앞 줄을 기본으로 세운다([`super::exec_credential::ALLOW_PROMOTE_SQL`] 과 같은 순서, 주인 조건 없음 —
/// 기기 빼기는 관리자가 한다). `$1` 에이전트.
pub const REMOVE_PROMOTE_SQL: &str = "update agent_exec_credential a set is_default = true \
      where a.agent_id = $1::uuid \
        and a.credential_id = (select f.credential_id from agent_exec_credential f \
                                where f.agent_id = $1::uuid \
                                order by f.position, f.added_at, f.credential_id limit 1) \
        and not exists (select 1 from agent_exec_credential d where d.agent_id = $1::uuid and d.is_default)";

/// 줄 하나를 뺀다(없어도 된다). 배정된 기기의 줄은 빼지 않는다.
pub async fn remove(
    pool: &PgPool,
    agent: &str,
    operator: &str,
) -> Result<Result<(), Refusal>, sqlx::Error> {
    remove_with(pool, agent, operator, lines_on()).await
}

/// [`remove`] — `lines` 면 그 기기의 풀 줄도 같은 tx 로 허용 목록에서 뺀다(AG4).
pub async fn remove_with(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    lines: bool,
) -> Result<Result<(), Refusal>, sqlx::Error> {
    Ok(remove_by(pool, agent, operator, lines, false, None)
        .await?
        .map(|_| ()))
}

/// 기기 빼기가 한 일.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    /// 뺐다(없던 줄이어도 된다). 이 일로 멈춘 비밀 허락의 id 를 싣는다.
    Done(Vec<String>),
    /// 이 줄들이 그 기기에 있어 빼도 거기서 돈다 — 아무것도 바꾸지 않았다.
    HeldBy(Vec<String>),
}

/// [`remove_with`] 와 같고, 한 일을 돌려준다. `by` 가 있으면 비밀 허락 정지의 기록도 같은 tx 로 남긴다.
/// `by_lines` 는 도는 기기를 쓰는 차례의 줄에서 셈하나([`super::run_device::on`])다. 그러면 허용 줄은 도는 기기를 정하지 않는다 —
/// 줄이 그 기기에 있으면 빼지 않고 그 줄을 돌려주고, 뺄 때도 줄은 건드리지 않는다(다른 기기에서 쓰는 줄일 수 있다).
/// 비밀 허락은 허용 줄이 없던 기기여도 세운다.
pub async fn remove_by(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    lines: bool,
    by_lines: bool,
    by: Option<&crate::auth::Account>,
) -> Result<Result<Removed, Refusal>, sqlx::Error> {
    let mut stopped = Vec::new();
    let mut tx = pool.begin().await?;
    if lines {
        sqlx::query(super::exec_credential::ALLOW_LOCK_SQL)
            .bind(agent)
            .execute(&mut *tx)
            .await?;
    }
    // 이 기기를 고른 비밀 허락 주기·다시 승인과 줄을 선다 — 그쪽은 이 잠금 안에서 허용 줄을 확인한다.
    super::grant_keep::lock(&mut tx, agent).await?;
    let done = sqlx::query(
        "delete from agent_operator_allow w where w.agent_id = $1::uuid and w.operator_id = $2::uuid \
           and not exists (select 1 from agent_assignment a \
                            where a.agent_id = w.agent_id and a.operator_id = w.operator_id)",
    )
    .bind(agent)
    .bind(operator)
    .execute(&mut *tx)
    .await?;
    if by_lines {
        let held: Vec<String> = sqlx::query_scalar(super::run_device::HOLDS_SQL)
            .bind(agent)
            .bind(operator)
            .fetch_all(&mut *tx)
            .await?;
        if !held.is_empty() {
            tx.rollback().await?;
            return Ok(Ok(Removed::HeldBy(held)));
        }
    }
    let assigned: bool = done.rows_affected() == 0
        && sqlx::query_scalar(
            "select exists (select 1 from agent_assignment where agent_id = $1::uuid and operator_id = $2::uuid)",
        )
        .bind(agent)
        .bind(operator)
        .fetch_one(&mut *tx)
        .await?;
    if assigned {
        tx.rollback().await?;
        return Ok(Err(Refusal::AssignedOperator));
    }
    // 줄에서 셈하는 서버에는 허용 줄 없이 줄만으로 돌던 기기가 있다 — 그 기기의 허락도 세운다.
    if (done.rows_affected() > 0 || by_lines) && SUSPEND.get().is_some() {
        // MO4 — 그 기기에 묶인 이 에이전트의 비밀 부여를 같은 트랜잭션에서 세운다(막는 곳은 꺼내기 판정이고, 이것은 화면 위생이다).
        sqlx::query(super::secret_device::SUSPEND_ON_REMOVE_SQL)
            .bind(agent)
            .bind(operator)
            .execute(&mut *tx)
            .await?;
        if let Some(me) = by {
            let reason = "allow_removed";
            stopped = super::grant_pause::stopped_in(&mut tx, agent, reason).await;
            let who = super::grant_pause::DeviceActor {
                id: &me.id,
                handle: Some(&me.handle),
                ip: None,
            };
            // 배정 기기는 그대로다 — 이번에 멈춘 것이 있을 때만 남긴다.
            super::grant_pause::device_audit(&mut tx, who, agent, reason, false).await;
        }
    }
    if done.rows_affected() > 0 && lines && !by_lines {
        let gone = sqlx::query(if super::exec_credential::tier_on() {
            REMOVE_POOL_LINES_TIER_SQL
        } else {
            REMOVE_POOL_LINES_SQL
        })
        .bind(agent)
        .bind(operator)
        .execute(&mut *tx)
        .await?;
        if gone.rows_affected() > 0 {
            sqlx::query(REMOVE_PROMOTE_SQL)
                .bind(agent)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(Ok(Removed::Done(stopped)))
}

/// 줄 때문에 빼지 못했다는 답. 줄은 id 로만 싣는다 — 이름은 그 목록을 읽을 수 있는 화면이 붙인다.
fn held_answer(credential_ids: &[String]) -> axum::response::Response {
    use axum::response::IntoResponse;
    let body = serde_json::json!({ "error": {
        "code": "device_held_by_lines",
        "message": "the agent still runs on that device because of its connections; remove those connections from the agent instead",
        "credentialIds": credential_ids,
    } });
    (
        axum::http::StatusCode::CONFLICT,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        body.to_string(),
    )
        .into_response()
}

type PairPath = axum::extract::Path<(String, String)>;

#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다.
fn manage_gate(agent: &str, operator: &str) -> Result<&'static PgPool, axum::response::Response> {
    use axum::http::StatusCode;
    let pool = pool().filter(|_| manage_on()).ok_or_else(|| {
        crate::directory::json_err(StatusCode::NOT_FOUND, "not_found", "not found")
    })?;
    if !crate::lists::is_zod_uuid(agent) || !crate::lists::is_zod_uuid(operator) {
        return Err(crate::directory::json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "id: invalid",
        ));
    }
    Ok(pool)
}

fn manage_answer(out: Result<Result<(), Refusal>, sqlx::Error>) -> axum::response::Response {
    use axum::response::IntoResponse;
    match out {
        Ok(Ok(())) => axum::http::StatusCode::NO_CONTENT.into_response(),
        Ok(Err(r)) => {
            let (status, code, message) = r.status_code();
            crate::directory::json_err(status, code, message)
        }
        Err(e) => crate::directory::internal(e),
    }
}

/// 더하기 본문이 받는 꼴이 아니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadBody;

/// 더하기 본문(순수) — 비었으면 줄 없이, 아니면 `{ "credentialId": uuid }` 하나만. 그 밖은 `Err`.
pub fn parse_add_body(body: &[u8]) -> Result<Option<String>, BadBody> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let v: Value = serde_json::from_slice(body).map_err(|_| BadBody)?;
    let obj = v.as_object().ok_or(BadBody)?;
    if obj.is_empty() {
        return Ok(None);
    }
    if obj.keys().any(|k| k != "credentialId") {
        return Err(BadBody);
    }
    match obj.get("credentialId").and_then(Value::as_str) {
        Some(id) if crate::lists::is_zod_uuid(id) => Ok(Some(id.to_ascii_lowercase())),
        _ => Err(BadBody),
    }
}

/// `PUT /accounts/agents/{id}/allowed-operators/{operatorId}` — 관리자만. 스위치가 꺼져 있으면 404.
/// 본문 `{ "credentialId": … }`(AG4, 선택)를 주면 그 실행 줄을 같은 tx 로 허용 목록에 넣는다 — **사람이 직접 선 요청**만,
/// AG4 가 켜져 있을 때만(아니면 404). 본문이 없으면 전과 같다.
pub async fn add_route(
    crate::auth::RequireAdmin(me): crate::auth::RequireAdmin,
    crate::auth::RequireAccount(_, auth): crate::auth::RequireAccount,
    axum::extract::Path((agent, operator)): PairPath,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::http::StatusCode;
    let pool = match manage_gate(&agent, &operator) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let Ok(credential) = parse_add_body(&body) else {
        return crate::directory::json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "credentialId: invalid",
        );
    };
    if credential.is_some() {
        if !lines_on() {
            return crate::directory::json_err(StatusCode::NOT_FOUND, "not_found", "not found");
        }
        if !super::exec_combo::is_human(&me, &auth) {
            return crate::directory::json_err(StatusCode::FORBIDDEN, "forbidden", "forbidden");
        }
    }
    // 더하기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사와 기기에 보내기까지 간다.
    super::agent_disable::detached(async move {
        let out = add_judged_harness(
            pool,
            &agent,
            &operator,
            &me.id,
            credential.as_deref(),
            judge_now(),
            super::exec_key_central::key_grant(&me, &auth),
        )
        .await;
        // H2(security r1) — 줄의 하네스가 집합에 새로 들었으면 247 트리거가 부여를 정지했다. 허용 줄 넣기 라우트와 같은 감사.
        if let (Ok(Ok(added)), Some(cred)) = (&out, credential.as_deref()) {
            audit_new_harness(pool, &me, &agent, cred, added).await;
            if added.key_granted {
                audit_key_granted(pool, &me, &agent, cred).await;
            }
            if added.key_device_added {
                audit_key_device(pool, &me, &agent, cred, &operator).await;
            }
            let session = super::decide_routes::human_session(&me, &auth);
            super::grant_pause::notify_line(&me, session, added.stopped.clone());
        }
        if matches!(out, Ok(Ok(_))) {
            // 더한 기기가 이미 붙어 있으면 정의를 바로 보낸다 — 안 보내면 다음에 다시 붙을 때까지 그 기기는 이 에이전트를 모른다.
            push_to(pool, &operator, &agent).await;
            // 같이 넣은 줄이 풀이면 이미 돌던 기기의 풀 목록도 바뀐다.
            if let Some(cred) = credential.as_deref() {
                super::exec_credential_push::line_changed(pool, &agent, cred);
            }
        }
        manage_answer(out.map(|r| r.map(|_| ())))
    })
    .await
    .unwrap_or_else(|| crate::directory::internal(sqlx::Error::WorkerCrashed))
}

/// 문지기 켬일 때 막 더한 기기에 정의를 보낸다. 배정 기기거나 허용이 유효하지 않으면 보내지 않는다. 실패해도 더하기는 그대로이고,
/// 뒤에서 다시 해 본다([`super::agent_disable::now_or_later`]).
async fn push_to(pool: &PgPool, operator: &str, agent: &str) {
    let Some(hub) = super::operator_hub::process_hub() else {
        return;
    };
    let (pool, operator, agent) = (pool.clone(), operator.to_owned(), agent.to_owned());
    super::agent_disable::now_or_later("allowed-device push", move || {
        let (pool, hub) = (pool.clone(), hub.clone());
        let (operator, agent) = (operator.clone(), agent.clone());
        async move {
            // 답이 이 읽기를 기다린다 — 시한이 있는 쪽으로 읽는다.
            if !super::gate_shadow::extra_devices_in_turn(&agent)
                .await?
                .contains(&operator)
            {
                return Ok(());
            }
            super::agent_disable::push_lines(&pool, &hub, &agent, Some(&operator)).await
        }
    })
    .await;
}

/// `DELETE /accounts/agents/{id}/allowed-operators/{operatorId}` — 관리자만. 스위치가 꺼져 있으면 404. 없는 줄도 204.
/// 줄에서 도는 기기를 셈하는 서버에서는 빼도 그 기기에서 돌면 409 `device_held_by_lines`(`credentialIds`)이고 아무것도 바꾸지 않는다.
pub async fn remove_route(
    crate::auth::RequireAdmin(me): crate::auth::RequireAdmin,
    crate::auth::RequireAccount(_, auth): crate::auth::RequireAccount,
    axum::extract::Path((agent, operator)): PairPath,
) -> axum::response::Response {
    let pool = match manage_gate(&agent, &operator) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let by_lines = super::run_device::on();
    // 빼기부터 답까지 한 일이다 — 요청이 끊겨도, 빠졌으면 그 기기에서 정의를 거둔다.
    super::agent_disable::detached(async move {
        let out = remove_by(pool, &agent, &operator, lines_on(), by_lines, Some(&me)).await;
        if let Ok(Ok(Removed::HeldBy(ids))) = &out {
            return held_answer(ids);
        }
        if let Ok(Ok(Removed::Done(stopped))) = &out {
            let session = super::decide_routes::human_session(&me, &auth);
            super::grant_pause::notify_device(&me.id, session, stopped.clone());
            // MO5(security m2): 문지기 켬이면 그 기기에 이미 내려간 정의를 바로 거둔다 — 다음 hello 까지 기다리지 않는다.
            // 배정된 기기는 `remove` 가 거절하므로 여기 오는 기기는 허용으로만 받은 곳이다(없던 정의면 오퍼레이터가 무시한다).
            if by_lines {
                // 허용 줄은 도는 기기를 정하지 않는다 — 줄에서 다시 셈해 보내고 거둔다.
                super::exec_credential_push::agents_changed(pool, vec![agent.clone()]);
            } else {
                withdraw_from(&operator, &agent);
            }
        }
        manage_answer(out.map(|r| r.map(|_| ())))
    })
    .await
    .unwrap_or_else(|| crate::directory::internal(sqlx::Error::WorkerCrashed))
}

/// MO5(security m2) — 문지기 켬일 때 허용으로만 받은 기기에서 그 에이전트 정의를 거둔다(`unassign`, drain).
/// 꺼져 있으면 아무것도 안 한다(허용만 된 기기에 정의를 보내지 않았다). 소켓이 없으면 다음 hello 재전송이 빼고 보낸다.
pub fn withdraw_from(operator: &str, agent: &str) {
    if !super::gate_shadow::gate_on() {
        return;
    }
    if let Some(hub) = super::operator_hub::process_hub() {
        hub.send(operator, &withdraw_frame(agent));
    }
}

pub fn withdraw_frame(agent: &str) -> serde_json::Value {
    serde_json::json!({ "type": "unassign", "agentId": agent, "drain": true })
}

/// 기기 더하기가 키 줄의 쓸 기기도 늘렸을 때의 감사 — 기기 고르기 라우트와 같은 줄이다.
async fn audit_key_device(
    pool: &PgPool,
    me: &crate::auth::Account,
    agent: &str,
    credential_id: &str,
    operator: &str,
) {
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "exec.credential.devices_changed",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(agent),
            ip: None,
            detail: serde_json::json!({ "credentialId": credential_id, "added": [operator], "removed": [], "via": "device_allow" }),
        },
    )
    .await;
}

/// 기기 더하기로 넣은 줄이 키 부여까지 세웠을 때의 감사 — 허용 줄 넣기 라우트와 같은 줄이다.
async fn audit_key_granted(
    pool: &PgPool,
    me: &crate::auth::Account,
    agent: &str,
    credential_id: &str,
) {
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "exec.credential.allow_added",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(agent),
            ip: None,
            detail: serde_json::json!({ "credentialId": credential_id, "keyGranted": true, "via": "device_allow" }),
        },
    )
    .await;
}

/// H2(security r1) — 기기 더하기로 넣은 줄이 하네스 집합을 넓혔을 때의 감사 두 줄(`agent.harnesses.auto`·`secret.grant.suspended`).
/// 허용 줄 넣기 라우트(`exec_credential_routes::allow_add`)와 같은 꼴이다.
async fn audit_new_harness(
    pool: &PgPool,
    me: &crate::auth::Account,
    agent: &str,
    credential_id: &str,
    added: &super::exec_credential::Added,
) {
    use crate::write::{AuditEntry, record_audit};
    let new = added.new_harness.as_deref();
    let auto = new.map(|h| serde_json::json!({ "credentialId": credential_id, "added": [h] }));
    let suspended =
        super::exec_credential::suspended_detail(new, added.harness_unknown, credential_id);
    for (action, detail) in [
        ("agent.harnesses.auto", auto),
        ("secret.grant.suspended", suspended),
    ] {
        let Some(mut detail) = detail else { continue };
        detail["via"] = "device_allow".into();
        let _ = record_audit(
            pool,
            AuditEntry {
                action,
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(agent),
                ip: None,
                detail,
            },
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_label_says_on_only_when_the_gate_reads_the_allow_table() {
        assert_eq!(mode_label(true, true), "on");
        assert_eq!(mode_label(true, false), "on");
        assert_eq!(mode_label(false, true), "shadow");
        assert_eq!(mode_label(false, false), "off");
    }

    #[test]
    fn privileges_stay_out_of_the_operator_core_gate() {
        // 이 표의 GRANT 가 늦어도 오퍼레이터 코어는 떠야 한다.
        for (t, _) in crate::write::OPERATOR_PRIVILEGES {
            assert_ne!(*t, "agent_operator_allow");
        }
        assert!(
            DEVICE_ALLOW_PRIVILEGES
                .iter()
                .all(|(t, _)| *t == "agent_operator_allow")
        );
        assert!(DEVICE_ALLOW_PRIVILEGES.iter().all(|(_, p)| *p != "UPDATE"));
    }

    #[test]
    fn a_device_is_added_only_when_it_can_run_the_agent() {
        let ok = Check {
            op_live: Some(true),
            agent_ok: true,
            base: Some("base".into()),
            personal_foreign: false,
            has_credential: true,
        };
        assert_eq!(refusal(&ok, "extra"), None);
        let with = |f: fn(&mut Check)| {
            let mut c = ok.clone();
            f(&mut c);
            refusal(&c, "extra")
        };
        assert_eq!(with(|c| c.agent_ok = false), Some(Refusal::NotFound));
        assert_eq!(with(|c| c.op_live = None), Some(Refusal::NotFound));
        assert_eq!(
            with(|c| c.op_live = Some(false)),
            Some(Refusal::OperatorRevoked)
        );
        assert_eq!(with(|c| c.base = None), Some(Refusal::NotAssigned));
        assert_eq!(
            with(|c| c.personal_foreign = true),
            Some(Refusal::PersonalForeign)
        );
        assert_eq!(
            with(|c| c.has_credential = false),
            Some(Refusal::NoCredential)
        );
        // 배정된 기기 자신은 자격 줄을 묻지 않는다(이미 도는 기기다) — 회수된 기기는 그래도 안 된다.
        let base = Check {
            has_credential: false,
            personal_foreign: true,
            ..ok.clone()
        };
        assert_eq!(refusal(&base, "base"), None);
        assert_eq!(
            refusal(
                &Check {
                    op_live: Some(false),
                    ..base
                },
                "base"
            ),
            Some(Refusal::OperatorRevoked)
        );
    }

    #[test]
    fn add_body_takes_nothing_or_one_credential_id() {
        assert_eq!(parse_add_body(b""), Ok(None));
        assert_eq!(parse_add_body(b" \n"), Ok(None));
        assert_eq!(parse_add_body(b"{}"), Ok(None));
        let id = "AAAAAAAA-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        assert_eq!(
            parse_add_body(format!("{{\"credentialId\":\"{id}\"}}").as_bytes()),
            Ok(Some(id.to_ascii_lowercase()))
        );
        for bad in [
            "[]",
            "nope",
            "{\"credentialId\":1}",
            "{\"credentialId\":\"x\"}",
            "{\"credentialId\":null}",
            "{\"credentialId\":\"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa\",\"by\":\"x\"}",
        ] {
            assert_eq!(parse_add_body(bad.as_bytes()), Err(BadBody), "{bad}");
        }
    }

    #[test]
    fn a_device_counts_only_lines_its_owner_put_there() {
        use crate::core::exec_line_status::{DeviceRow, LineRow, Material};
        let dev = |id: &str, assigned: bool| DeviceRow {
            runs: None,
            id: id.into(),
            owner: Some("owner".into()),
            usable: true,
            assigned,
            allowed: true,
            installed: None,
        };
        let line = |kind: &str, op: Option<&str>, owner_added: bool| LineRow {
            key_devices: None,
            by_owner: None,
            id: format!("l-{kind}"),
            kind: kind.into(),
            position: 0,
            is_default: false,
            harness_ok: true,
            line_harness: None,
            operator_id: op.map(str::to_owned),
            operator_live: op.is_some(),
            owner_added,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("main".into()),
            base_url: None,
            secret_id: None,
            secret_owner: None,
            secret_expired: false,
            owner_inactive: false,
            has_value: false,
            grants: vec![],
            human_pins: 0,
            cred_owner: None,
            cred_owner_added: false,
            presence: None,
        };
        let m = |lines: Vec<LineRow>| Material {
            harness: "claude-code".into(),
            multi: false,
            presence: false,
            configured: true,
            agent_owner: Some("owner".into()),
            devices: vec![dev("base", true), dev("extra", false)],
            lines,
            own_devices: None,
        };
        // 로컬 줄만으로는 더한 기기가 서지 않는다.
        assert!(!line_on_device(
            &m(vec![line("local", None, false)]),
            "extra",
            true
        ));
        // 기기 로그인 줄은 풀 줄처럼 센다 — 그 기기 것이고 기기 주인이 넣었을 때만.
        assert!(line_on_device(
            &m(vec![line("local", Some("extra"), true)]),
            "extra",
            true
        ));
        assert!(!line_on_device(
            &m(vec![line("local", Some("extra"), false)]),
            "extra",
            true
        ));
        assert!(!line_on_device(
            &m(vec![line("local", Some("base"), true)]),
            "extra",
            true
        ));
        // 다른 기기의 풀 줄·기기 주인이 넣지 않은 풀 줄은 세지 않는다.
        assert!(!line_on_device(
            &m(vec![line("pool", Some("base"), true)]),
            "extra",
            true
        ));
        assert!(!line_on_device(
            &m(vec![line("pool", Some("extra"), false)]),
            "extra",
            true
        ));
        assert!(line_on_device(
            &m(vec![line("pool", Some("extra"), true)]),
            "extra",
            true
        ));
        // 답에 없는 기기는 아니다.
        assert!(!line_on_device(
            &m(vec![line("pool", Some("extra"), true)]),
            "ghost",
            true
        ));
        // 줄 없이 본문으로 줄을 받는 것은 줄 상태 판정일 때만이다.
        assert_eq!(judge_now(), Judge::Legacy);
        assert!(!lines_on());
        assert!(REMOVE_POOL_LINES_SQL.contains("c.kind = 'pool' and c.operator_id = $2::uuid"));
        assert_eq!(
            Refusal::LineRefused.status_code().1,
            "credential_not_allowed"
        );
    }

    #[test]
    fn manage_is_off_unless_switched_and_reads_only() {
        assert!(!parse_switch(None));
        assert!(!parse_switch(Some("off")));
        assert!(parse_switch(Some(" shadow ")));
        assert!(!manage_on());
        assert!(CHECK_SQL.starts_with("select "));
        assert!(
            DEVICE_ALLOW_MANAGE_PRIVILEGES
                .iter()
                .all(|(_, p)| *p == "SELECT")
        );
        // 더한 줄을 두는 맞추기도 배정 없는 에이전트의 줄은 지운다.
        assert!(PRUNE_UNASSIGNED_SQL.contains(
            "not exists (select 1 from agent_assignment a where a.agent_id = w.agent_id)"
        ));
    }

    #[test]
    fn sync_without_enable_is_a_no_op() {
        // 켜지 않은 프로세스(권한 없음)에서는 아무 일도 하지 않는다 — 패닉도 없다.
        sync(None);
        sync(Some("00000000-0000-4000-8000-000000000001"));
    }
}
