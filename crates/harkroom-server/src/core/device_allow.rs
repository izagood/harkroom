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
                err.as_database_error().map_or("io", |_| "db")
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
        Ok(rows) => crate::directory::json_ok(
            serde_json::json!({ "allowed": rows, "mode": mode() }).to_string(),
        ),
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
    let mut tx = pool.begin().await?;
    let c = check(&mut tx, agent, operator).await?;
    if let Some(r) = refusal(&c, operator) {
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
    tx.commit().await?;
    Ok(Ok(()))
}

/// 줄 하나를 뺀다(없어도 된다). 배정된 기기의 줄은 빼지 않는다.
pub async fn remove(
    pool: &PgPool,
    agent: &str,
    operator: &str,
) -> Result<Result<(), Refusal>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query(
        "delete from agent_operator_allow w where w.agent_id = $1::uuid and w.operator_id = $2::uuid \
           and not exists (select 1 from agent_assignment a \
                            where a.agent_id = w.agent_id and a.operator_id = w.operator_id)",
    )
    .bind(agent)
    .bind(operator)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() > 0 && SUSPEND.get().is_some() {
        // MO4 — 그 기기에 묶인 이 에이전트의 비밀 부여를 같은 트랜잭션에서 세운다(막는 곳은 꺼내기 판정이고, 이것은 화면 위생이다).
        sqlx::query(super::secret_device::SUSPEND_ON_REMOVE_SQL)
            .bind(agent)
            .bind(operator)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    if done.rows_affected() == 0 {
        let assigned: bool = sqlx::query_scalar(
            "select exists (select 1 from agent_assignment where agent_id = $1::uuid and operator_id = $2::uuid)",
        )
        .bind(agent)
        .bind(operator)
        .fetch_one(pool)
        .await?;
        if assigned {
            return Ok(Err(Refusal::AssignedOperator));
        }
    }
    Ok(Ok(()))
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

/// `PUT /accounts/agents/{id}/allowed-operators/{operatorId}` — 관리자만. 스위치가 꺼져 있으면 404.
pub async fn add_route(
    crate::auth::RequireAdmin(me): crate::auth::RequireAdmin,
    axum::extract::Path((agent, operator)): PairPath,
) -> axum::response::Response {
    let pool = match manage_gate(&agent, &operator) {
        Ok(p) => p,
        Err(r) => return r,
    };
    manage_answer(add(pool, &agent, &operator, &me.id).await)
}

/// `DELETE /accounts/agents/{id}/allowed-operators/{operatorId}` — 관리자만. 스위치가 꺼져 있으면 404. 없는 줄도 204.
pub async fn remove_route(
    _admin: crate::auth::RequireAdmin,
    axum::extract::Path((agent, operator)): PairPath,
) -> axum::response::Response {
    let pool = match manage_gate(&agent, &operator) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let out = remove(pool, &agent, &operator).await;
    if matches!(out, Ok(Ok(()))) {
        // MO5(security m2): 문지기 켬이면 그 기기에 이미 내려간 정의를 바로 거둔다 — 다음 hello 까지 기다리지 않는다.
        // 배정된 기기는 `remove` 가 거절하므로 여기 오는 기기는 허용으로만 받은 곳이다(없던 정의면 오퍼레이터가 무시한다).
        withdraw_from(&operator, &agent);
    }
    manage_answer(out)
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
