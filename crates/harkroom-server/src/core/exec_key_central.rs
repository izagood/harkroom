//! 키를 한곳에서 넣고 다루기 — 「AI 연결」 화면이 쓰는 길. 에이전트마다 넣는 길([`super::exec_key_enter`])과 달리 **에이전트를 고르지
//! 않아도** 저장되고, 마지막 에이전트 목록에서 빠져도 키가 남는다(`exec_key_link.kept`, migration 272).
//!
//! | 줄 | 하는 일 |
//! |---|---|
//! | `GET /exec/keys` | 내가 넣은 키 목록(이름·공급자·주소·쓰는 에이전트) |
//! | `GET /exec/keys/impact?provider=` · `?credentialId=` | 내 에이전트마다 「이 키를 주면 멈출 비밀 허락 수」 |
//! | `POST /exec/keys` | `{ provider \| baseUrl, value, model?, env?, agentIds?, operatorId? }` → 저장하고, 고른 에이전트가 있으면 같은 tx 로 준다 |
//! | `PUT /exec/keys/{credentialId}/agents/{agentId}` | 저장된 키를 내 에이전트에게 준다(목록 끝 + 비밀 부여) |
//! | `PUT /exec/keys/{credentialId}/value` | 값만 새 판으로 바꾼다 |
//! | `DELETE /exec/keys/{credentialId}` | 키(줄·연결·비밀)를 지운다 — 쓰던 에이전트 목록에서도 빠진다 |
//!
//! - 누가: **사람의 로그인 세션**(PAT·에이전트·오퍼레이터 토큰·손님은 거절)이고, 저장된 키는 **그 비밀의 주인**만 다룬다. 관리자도 남의
//!   키는 못 다룬다. 에이전트는 자기 것에게만 준다. 없는 것·남의 것은 가르지 않고 `Forbidden` 이다.
//! - 주소: 공급자 표([`ke::PROVIDERS`])이거나, 관리자가 정한 직접 주소다. 직접 주소는 Anthropic 방식만 — 하네스를 `claude-code` 로
//!   고정하고 다른 하네스를 받지 않는다.
//! - 하네스: 공급자 키 줄은 그 공급자의 하네스를 전부 싣는다. 에이전트 목록에 들 때 247 트리거가 그 에이전트의 기본 하네스(목록에 없으면
//!   첫 하네스)로 줄을 채운다.
//! - 값: 답·감사·오류·로그 어디에도 싣지 않는다. 끝 글자도 저장하지 않는다.
//! - 부여는 모든 채널·기기 안 고름이라, 에이전트에게 주는 일은 기기 판정이 실제로 막을 때만([`ke::gate_open`]) 받는다. 저장만 하는 것은
//!   부여를 세우지 않으므로 그 조건이 없다.
use super::exec_combo::{ComboError, human, uuid};
use super::exec_credential as xc;
use super::exec_key_enter::{self as ke, KeyEnterState, KeyInput, Sealed};
use super::exec_key_remove as rm;
use super::exec_key_replace as rp;
use super::exec_line_device::Recorded;
use crate::auth::{Account, Auth, RequireAccount};
use crate::write::{AuditEntry, record_audit};
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 한 사람이 한곳에 둘 수 있는 키 수 — 에이전트에 묶이지 않은 줄이 끝없이 쌓이지 않게 한다.
pub const KEPT_PER_OWNER_MAX: i64 = 32;
/// 한 번에 줄 수 있는 에이전트 수.
pub const AGENTS_MAX: usize = 32;
/// 직접 주소 키가 도는 하네스 — Anthropic 방식만 받는다.
pub const CUSTOM_HARNESS: &str = "claude-code";

/// 넣기·바꾸기·빼기 길의 권한에 더해 쓰는 것. 전부 비밀 부여·비밀 지우기·자격 줄 길이 이미 쓰는 권한이다(새 GRANT 없음).
pub const CENTRAL_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential", "INSERT"),
    ("agent_exec_credential", "UPDATE"),
    ("agent_exec_credential", "DELETE"),
    ("agent_exec_credential_set", "SELECT"),
    ("agent_exec_credential_set", "INSERT"),
    ("exec_credential", "INSERT"),
    ("agent_harness", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.channel_id", "SELECT"),
    ("secret_grant.operator_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.granted_by", "UPDATE"),
    ("secret_grant.granted_at", "UPDATE"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
    ("secret_grant", "DELETE"),
];

/// 켤 때 보는 권한 전부.
pub fn privileges() -> Vec<(&'static str, &'static str)> {
    let mut out = ke::privileges();
    for p in rp::KEY_REPLACE_PRIVILEGES
        .iter()
        .chain(rm::KEY_REMOVE_PRIVILEGES)
        .chain(CENTRAL_PRIVILEGES)
    {
        if !out.contains(p) {
            out.push(*p);
        }
    }
    out
}

static ON: AtomicBool = AtomicBool::new(false);

/// `main.rs` 가 [`privileges`] 를 다 본 뒤 켠다 — 목록에서 뺄 때 부여도 거두는 것([`revoke_unlisted`])·넣을 때 부여를 세우는 것([`key_grant`])이 이것을 본다.
pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------------------------
// 비밀 목록의 연결 이름
// ---------------------------------------------------------------------------------------------

/// 비밀(`s`)을 쓰는 연결들 — 비밀 목록·한 줄 읽기의 JSON 에 붙는 조각. 그 비밀을 볼 수 있는 사람(주인·관리자)에게만 나가는 답 안이다.
/// 공급자 글자는 [`ke::PROVIDERS`] 와 같아야 한다(시험이 본다).
macro_rules! secret_connections {
    () => {
        ", 'connections', (select coalesce(json_agg(json_build_object(\
           'credentialId', xc.id, 'name', coalesce(xc.name, xk.name), 'baseUrl', xk.base_url, \
           'provider', case xk.base_url when 'https://api.anthropic.com' then 'anthropic' \
             when 'https://api.openai.com' then 'openai' \
             when 'https://api.x.ai' then 'xai' else 'custom' end) \
           order by xk.created_at, xk.id, xc.name), '[]'::json) \
           from exec_key_link xk left join exec_credential xc on xc.key_link_id = xk.id where xk.secret_id = s.id)"
    };
}
pub(crate) use secret_connections;

/// 읽기 풀이 `connections` 칸을 읽는 데 드는 권한 — 없으면 그 칸만 빠진다(비밀 목록은 그대로 돈다).
pub const CONNECTIONS_READ_PRIVILEGES: &[(&str, &str)] =
    &[("exec_key_link", "SELECT"), ("exec_credential", "SELECT")];

static CONNECTIONS_ON: AtomicBool = AtomicBool::new(false);

pub fn enable_connections() {
    CONNECTIONS_ON.store(true, Ordering::Relaxed);
}

/// 지금 쓸 비밀 읽기 문장 — `with` 는 [`secret_connections`] 조각이 든 문장, 꺼져 있으면 조각을 뺀 것(`without` 에 한 번 짓는다).
pub fn connections_sql(
    with: &'static str,
    without: &'static std::sync::OnceLock<String>,
) -> &'static str {
    if CONNECTIONS_ON.load(Ordering::Relaxed) {
        with
    } else {
        without.get_or_init(|| with.replacen(secret_connections!(), "", 1))
    }
}

// ---------------------------------------------------------------------------------------------
// 입력
// ---------------------------------------------------------------------------------------------

/// 이 길에 들어올 수 있나 — 사람의 로그인 세션이고 손님이 아니다.
pub fn may_enter(account: &Account, auth: &Auth) -> bool {
    ke::session_human(account, auth) && account.role != "guest"
}

fn actor<'a>(account: &'a Account, auth: &Auth) -> Result<&'a str, ComboError> {
    if !may_enter(account, auth) {
        return Err(ComboError::Forbidden);
    }
    human(account, auth)
}

/// `agentIds` — 없거나 빈 배열이면 저장만. 소문자로 맞추고 정렬한다(잠금 순서). 겹침·[`AGENTS_MAX`] 초과는 거절.
pub fn parse_agents(v: Option<&Value>) -> Result<Vec<String>, ComboError> {
    const F: &str = "agentIds";
    let list = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) if a.len() <= AGENTS_MAX => a,
        Some(_) => return Err(ComboError::Invalid(F)),
    };
    let mut out = Vec::with_capacity(list.len());
    for id in list {
        let id = id.as_str().ok_or(ComboError::Invalid(F))?;
        uuid(id, F)?;
        out.push(id.to_ascii_lowercase());
    }
    out.sort();
    let n = out.len();
    out.dedup();
    if out.len() != n {
        return Err(ComboError::Invalid(F));
    }
    Ok(out)
}

/// 본문을 푼다 — 공급자·직접 주소 규칙은 [`ke::parse_with`] 그대로다. `harness` 는 받지 않는다: 공급자 키는 그 공급자의 하네스 전부,
/// 직접 주소는 [`CUSTOM_HARNESS`] 하나로 정해진다. 값은 `body` 에서 이미 꺼낸 뒤다.
pub fn parse(
    body: &mut Value,
    account: &Account,
    auth: &Auth,
) -> Result<(KeyInput, Vec<String>), ComboError> {
    let o = body.as_object_mut().ok_or(ComboError::Invalid("body"))?;
    if o.contains_key("harness") {
        return Err(ComboError::Invalid("harness"));
    }
    let agents = parse_agents(o.remove("agentIds").as_ref())?;
    let provider = o
        .get("provider")
        .and_then(Value::as_str)
        .and_then(ke::provider);
    let harness = provider.map_or(CUSTOM_HARNESS, |p| p.harnesses[0]);
    let mut input = ke::parse_with(body, account, auth, harness, false)?;
    if let Some(p) = provider {
        input.harnesses = p.harnesses.iter().map(|h| (*h).to_owned()).collect();
    }
    Ok((input, agents))
}

// ---------------------------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------------------------

/// 한 사람의 저장을 줄 세운다 — 상한([`KEPT_PER_OWNER_MAX`])을 나란히 넘지 못하게.
pub const OWNER_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('exec-key-owner:' || $1::uuid::text, 0))";

pub const KEPT_COUNT_SQL: &str = "select count(*) from exec_key_link k join secret s on s.id = k.secret_id \
      where k.kept and s.exec_entered and s.owner_account_id = $1::uuid";

/// 비밀 줄 — 주인은 넣는 사람(`$3`), 에이전트를 묻지 않는다.
pub const SECRET_INSERT_SQL: &str = "insert into secret (id, name, kind, filename, description, owner_account_id, exec_entered) \
     values ($1::uuid, $2, 'text', null, '', $3::uuid, true)";

/// [`ke::KEY_LINK_INSERT_EXTRA_SQL`] 에 「남긴다」 표지를 세운 것.
pub const KEPT_LINK_INSERT_SQL: &str = "insert into exec_key_link (name, base_url, secret_id, secret_name, created_by, model, env, kept) \
     select $2, $3, s.id, s.name, $1::uuid, $5, $6::jsonb, true \
       from secret s where s.id = $4::uuid and s.owner_account_id = $1::uuid \
     returning id::text";

/// 내가 넣은 키 줄 하나 — (비밀 id, 연결 id, 줄의 하네스). 에이전트마다 넣은 키도 주인이면 여기서 다룬다.
macro_rules! owned {
    ($tail:literal) => {
        concat!(
            "select s.id::text, k.id::text, c.harnesses from exec_credential c \
               join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
              where c.id = $2::uuid and c.kind = 'key' and s.exec_entered and s.kind = 'text' \
                and s.owner_account_id = $1::uuid",
            $tail
        )
    };
}
pub const OWNED_SQL: &str = owned!("");
/// 값 바꾸기용 — 비밀 줄을 잠근다(같은 비밀의 다른 바꾸기·지우기와 줄 선다).
pub const OWNED_FOR_UPDATE_SQL: &str = owned!(" for update of s");

const HAS_LINE_SQL: &str = "select exists (select 1 from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid)";

const ACTIVE_GRANTS_SQL: &str =
    "select count(*) from secret_grant where agent_id = $1::uuid and suspended_at is null";

/// 부여 — 모든 채널·기기 안 고름. 전에 받은 부여가 살아 있으면 그대로 쓴다(그때 고른 기기는 넓히지 않는다). 멈춰 있던 부여는 풀지 않는다
/// (0줄) — **이 tx 가** 멈춘 것(`now()`, 새 하네스의 247 트리거)만 다시 켠다. 목록에 **새로** 들 때만 부른다.
pub const GRANT_GIVE_SQL: &str = "insert into secret_grant (secret_id, agent_id, channel_id, operator_id, granted_by) \
     values ($1::uuid, $2::uuid, null, null, $3::uuid) \
     on conflict (secret_id, agent_id, coalesce(channel_id, '00000000-0000-0000-0000-000000000000'::uuid)) \
     do update set granted_by = excluded.granted_by, granted_at = now(), suspended_at = null, suspend_reason = null \
       where secret_grant.suspended_at is null or secret_grant.suspended_at = now()";

/// 한곳에서 넣은 키를 에이전트 목록에서 뺄 때 그 에이전트의 부여도 거둔다 — 키가 남으니 부여도 남는다. `$1` 뺀 사람(비밀 주인).
pub const KEPT_REVOKE_SQL: &str = "delete from secret_grant g \
      using exec_credential c, exec_key_link k, secret s \
      where c.id = $3::uuid and c.kind = 'key' and k.id = c.key_link_id and k.kept \
        and s.id = k.secret_id and s.exec_entered and s.owner_account_id = $1::uuid \
        and g.secret_id = s.id and g.agent_id = $2::uuid \
      returning g.secret_id::text";

/// 에이전트마다 넣은 키(남기지 않는 키)를 목록에서 뺄 때 거두는 부여 — [추가]·키 넣기가 세우는 꼴(모든 채널·기기 안 고름)만이다.
/// 채널이나 기기를 골라 따로 준 부여는 그대로 둔다. 바인드는 [`KEPT_REVOKE_SQL`] 과 같다.
pub const ENTERED_REVOKE_SQL: &str = "delete from secret_grant g \
      using exec_credential c, exec_key_link k, secret s \
      where c.id = $3::uuid and c.kind = 'key' and k.id = c.key_link_id and not k.kept \
        and s.id = k.secret_id and s.exec_entered and s.owner_account_id = $1::uuid \
        and g.secret_id = s.id and g.agent_id = $2::uuid \
        and g.channel_id is null and g.operator_id is null \
      returning g.secret_id::text";

const LIVE_GRANT_SQL: &str = "select exists (select 1 from secret_grant \
      where secret_id = $1::uuid and agent_id = $2::uuid and suspended_at is null)";

/// 「키 넣기」로 만든 줄이면 (비밀 id, 비밀 주인이 `$1` 인가, 이미 `$2` 의 목록에 있나). 그 밖의 줄은 0줄.
pub const ENTERED_LINE_SQL: &str = "select s.id::text, coalesce(s.owner_account_id = $1::uuid, false), \
       exists (select 1 from agent_exec_credential a where a.agent_id = $2::uuid and a.credential_id = c.id) \
       from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
      where c.id = $3::uuid and c.kind = 'key' and s.exec_entered";

/// 그 줄을 목록에 둔 에이전트와 그 주인 — id 순(잠금 순서).
const HOLDERS_SQL: &str = "select a.agent_id::text, g.owner_account_id::text from agent_exec_credential a \
       left join agent_config g on g.account_id = a.agent_id where a.credential_id = $1::uuid order by a.agent_id::text";

const UNLIST_ALL_SQL: &str = "delete from agent_exec_credential where credential_id = $1::uuid";

/// 내가 넣은 키 목록. `agentIds` 는 지금 목록에 둔, 지워지지 않은 에이전트다.
pub const LIST_SQL: &str = "select coalesce(json_agg(json_build_object(\
       'id', c.id, 'name', c.name, 'baseUrl', k.base_url, 'harnesses', c.harnesses, 'kept', k.kept, 'secretId', s.id, \
       'agentIds', (select coalesce(json_agg(a.agent_id order by a.agent_id), '[]'::json) from agent_exec_credential a \
          join account x on x.id = a.agent_id and x.deleted_at is null where a.credential_id = c.id)) \
       order by k.created_at, c.id), '[]'::json)::text \
     from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
    where c.kind = 'key' and s.exec_entered and s.owner_account_id = $1::uuid";

/// 내 에이전트마다, 하네스 묶음(`$2`)의 키를 주면 새로 들 하네스와 그때 멈출 비밀 허락 수. `$3` = 이미 있는 키 줄(없으면 null).
/// 줄 하네스·새 하네스 규칙은 migration 247 의 함수·트리거와 같다(DB 시험이 실제로 준 결과와 견준다).
pub const IMPACT_SQL: &str = "with mine as ( \
         select c.account_id as id, c.harness as base, \
                case when c.harness = any($2::text[]) then c.harness else ($2::text[])[1] end as h, \
                exists (select 1 from agent_exec_credential l where l.agent_id = c.account_id and l.credential_id = $3::uuid) as has \
           from agent_config c join account a on a.id = c.account_id \
          where c.owner_account_id = $1::uuid and a.kind = 'agent' and a.deleted_at is null), \
       judged as ( \
         select m.id, m.h, m.has, (not m.has \
                and not exists (select 1 from agent_harness x where x.agent_id = m.id and x.harness = m.h) \
                and not (m.base = m.h and not exists (select 1 from agent_harness x where x.agent_id = m.id)) \
                and coalesce((select max(x.position) from agent_harness x where x.agent_id = m.id), 1) < 16) as fresh \
           from mine m) \
     select coalesce(json_agg(json_build_object('agentId', j.id, 'has', j.has, \
              'lineModels', true, 'newHarness', case when j.fresh then j.h end, \
              'grantsToSuspend', case when j.fresh then (select count(*) from secret_grant g where g.agent_id = j.id and g.suspended_at is null) else 0 end, \
              'secretsToSuspend', case when j.fresh then (select count(distinct g.secret_id) from secret_grant g where g.agent_id = j.id and g.suspended_at is null) else 0 end) \
              order by j.id), '[]'::json)::text from judged j";

// ---------------------------------------------------------------------------------------------
// 쓰기
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub enum CentralError {
    Combo(ComboError),
    /// 그 에이전트의 「키 넣기」 줄이 이미 상한이다.
    AgentFull,
    /// 한곳에 둔 키가 이미 [`KEPT_PER_OWNER_MAX`] 개다.
    OwnerFull,
}

impl From<ComboError> for CentralError {
    fn from(e: ComboError) -> Self {
        Self::Combo(e)
    }
}
impl From<sqlx::Error> for CentralError {
    fn from(e: sqlx::Error) -> Self {
        Self::Combo(e.into())
    }
}

/// 에이전트 하나에게 준 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Given {
    pub agent_id: String,
    /// 이미 목록에 있었다 — 줄·부여는 그대로다. 기기 모름이던 줄에 기기만 적었을 수 있다(`device`).
    pub already: bool,
    /// 이 일로 하네스 집합에 새로 든 하네스.
    pub new_harness: Option<String>,
    /// 새 하네스인지 읽지 못했다.
    pub harness_unknown: bool,
    /// 새 하네스가 들어 멈춘 비밀 허락 수.
    pub suspended: i64,
    /// 그 허락들의 id(정지 알림이 켜져 있을 때만).
    pub stopped: Vec<String>,
    /// 보낸 기기가 이 줄에 적혔나.
    pub device: Recorded,
}

impl Given {
    fn json(&self) -> Value {
        json!({ "agentId": self.agent_id, "already": self.already,
                "newHarness": self.new_harness, "grantsSuspended": self.suspended,
                "deviceRecorded": self.device.on_line() })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entered {
    pub credential_id: String,
    pub provider: Option<&'static str>,
    pub given: Vec<Given>,
}

async fn lock(tx: &mut sqlx::PgConnection, sql: &'static str, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(sql).bind(id).execute(tx).await.map(|_| ())
}

/// 줄 하나를 에이전트 하나의 목록 끝에 넣고 부여한다. 그 비밀의 부여가 멈춰 있으면 거절한다. 목록·정의·줄 잠금을 잡은 tx 에서만 부른다. 실패하면 부른 쪽이 tx 를 버린다.
async fn give_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    secret_id: &str,
    harnesses: &[String],
    device: Option<&str>,
) -> Result<Given, CentralError> {
    let base: String = sqlx::query_scalar(ke::AGENT_HARNESS_SQL)
        .bind(actor)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let mut out = Given {
        agent_id: agent_id.to_owned(),
        already: true,
        new_harness: None,
        harness_unknown: false,
        suspended: 0,
        stopped: Vec::new(),
        device: Recorded::No,
    };
    if sqlx::query_scalar::<_, bool>(HAS_LINE_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_one(&mut *tx)
        .await?
    {
        out.device =
            super::exec_line_device::fill_in(&mut *tx, actor, agent_id, credential_id, device)
                .await?;
        return Ok(out);
    }
    if super::grant_keep::paused(&mut *tx, secret_id, agent_id).await? {
        return Err(ComboError::GrantSuspended.into());
    }
    // 줄 하네스 판이 꺼진 서버는 기본 하네스로만 고른다 — 맞지 않는 키는 넣어도 쓰이지 않으니 받지 않는다.
    if !xc::line_harness_on() && !harnesses.contains(&base) {
        return Err(ComboError::Invalid("harness").into());
    }
    let have: i64 = sqlx::query_scalar(ke::ENTERED_COUNT_SQL)
        .bind(agent_id)
        .fetch_one(&mut *tx)
        .await?;
    if have >= ke::KEYS_PER_AGENT_MAX {
        return Err(CentralError::AgentFull);
    }
    let active: i64 = sqlx::query_scalar(ACTIVE_GRANTS_SQL)
        .bind(agent_id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(xc::ALLOW_SEED_LOCAL_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let asked = xc::line_new_harness(&mut *tx, agent_id, credential_id).await;
    out.harness_unknown = asked.is_err();
    let new_harness = asked.ok().flatten();
    sqlx::query_scalar::<_, i32>(xc::allow_add_sql(xc::wide_devices(), xc::tier_on()))
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    // 부여는 줄을 넣은 뒤에 건다 — 새 하네스로 앞의 부여가 멈춰도 방금 준 이 키의 부여는 산다(`exec_key_enter::enter` 와 같다).
    if !grant_in(&mut *tx, actor, agent_id, secret_id).await? {
        return Err(ComboError::GrantSuspended.into());
    }
    out.device =
        super::exec_line_device::record_in(&mut *tx, actor, agent_id, credential_id, device)
            .await?;
    for sql in [xc::ALLOW_PROMOTE_SQL, xc::ALLOW_MARK_SQL] {
        sqlx::query(sql)
            .bind(actor)
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
    }
    let reason = super::agent_harness::SUSPEND_REASON;
    out.stopped = super::grant_pause::stopped_in(&mut *tx, agent_id, reason).await;
    out.already = false;
    out.suspended = if new_harness.is_some() { active } else { 0 };
    out.new_harness = new_harness;
    Ok(out)
}

/// 한 tx 로 저장한다: 고른 에이전트 목록 잠금 → 정의 잠금 → 주인 잠금·상한 → 비밀 → 봉인 1판 → 키 연결(남긴다) → 키 줄 → 에이전트마다 주기.
/// 에이전트 하나라도 안 되면 키도 저장되지 않는다.
pub async fn enter(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    input: &KeyInput,
    agents: &[String],
    s: Sealed<'_>,
) -> Result<Entered, CentralError> {
    let actor = actor(account, auth)?;
    let mut tx = pool.begin().await?;
    for id in agents {
        lock(&mut tx, xc::ALLOW_LOCK_SQL, id).await?;
    }
    for id in agents {
        super::grant_keep::lock(&mut tx, id).await?;
    }
    lock(&mut tx, OWNER_LOCK_SQL, actor).await?;
    if agents.is_empty() {
        super::exec_line_device::check_in(&mut tx, actor, input.device.as_deref()).await?;
    }
    let kept: i64 = sqlx::query_scalar(KEPT_COUNT_SQL)
        .bind(actor)
        .fetch_one(&mut *tx)
        .await?;
    if kept >= KEPT_PER_OWNER_MAX {
        return Err(CentralError::OwnerFull);
    }
    let (secret_name, link_name, line_name) = ke::names(s.secret_id, &input.label);
    sqlx::query(SECRET_INSERT_SQL)
        .bind(s.secret_id)
        .bind(&secret_name)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    sqlx::query(ke::VERSION_INSERT_SQL)
        .bind(s.secret_id)
        .bind(s.sealed)
        .bind(s.size_bytes)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    let env = ke::env_column(&input.env, s.env)?;
    let link_id: String = sqlx::query_scalar(KEPT_LINK_INSERT_SQL)
        .bind(actor)
        .bind(&link_name)
        .bind(&input.base_url)
        .bind(s.secret_id)
        .bind(input.model.as_deref())
        .bind(env)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let credential_id: String = sqlx::query_scalar(xc::KEY_INSERT_SQL)
        .bind(actor)
        .bind(&line_name)
        .bind(&link_id)
        .bind(&input.harnesses)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let mut given = Vec::with_capacity(agents.len());
    for id in agents {
        given.push(
            give_in(
                &mut tx,
                actor,
                id,
                &credential_id,
                s.secret_id,
                &input.harnesses,
                input.device.as_deref(),
            )
            .await?,
        );
    }
    tx.commit().await?;
    Ok(Entered {
        credential_id,
        provider: input.provider,
        given,
    })
}

/// 저장된 내 키를 내 에이전트에게 준다. 이미 목록에 있으면 기기 모름을 채우는 것 말고는 바꾸지 않는다(멈춘 부여를 되살리지 않는다 — 그것은 다시 허락의 일이다).
pub async fn give(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
    agent_id: &str,
    device: Option<&str>,
) -> Result<Given, CentralError> {
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    uuid(agent_id, "agentId")?;
    let mut tx = pool.begin().await?;
    lock(&mut tx, xc::ALLOW_LOCK_SQL, agent_id).await?;
    super::grant_keep::lock(&mut tx, agent_id).await?;
    lock(&mut tx, rm::CREDENTIAL_LOCK_SQL, credential_id).await?;
    let (secret_id, _, harnesses): (String, String, Vec<String>) = sqlx::query_as(OWNED_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let given = give_in(
        &mut tx,
        actor,
        agent_id,
        credential_id,
        &secret_id,
        &harnesses,
        device,
    )
    .await?;
    tx.commit().await?;
    Ok(given)
}

/// 이 요청이 목록 넣기와 함께 키 부여를 세울 수 있나 — 조건은 키 넣기·주기 길과 같다. 비밀·에이전트의 주인인지는 tx 안에서 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyGrant {
    Allowed,
    /// 사람의 로그인 세션이 아니거나 손님이다.
    Denied,
    /// 기기 판정이 막는 방식이 아니거나 이 묶음의 권한이 없다([`enabled`]).
    GateOff,
}

pub fn key_grant(account: &Account, auth: &Auth) -> KeyGrant {
    if !may_enter(account, auth) {
        KeyGrant::Denied
    } else if !enabled() || !ke::gate_open(super::secret_device::mode()) {
        KeyGrant::GateOff
    } else {
        KeyGrant::Allowed
    }
}

/// 목록에 **새로** 넣은 「키 넣기」 줄의 비밀을 그 에이전트에게 준다. 줄을 넣은 뒤에 부른다(까닭은 [`give_in`] 과 같다).
/// `false` 면 멈춰 있던 부여라 주지 않았다 — 부른 쪽은 **tx 를 버려야 한다**.
pub(crate) async fn grant_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    secret_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query(GRANT_GIVE_SQL)
        .bind(secret_id)
        .bind(agent_id)
        .bind(actor)
        .execute(tx)
        .await
        .map(|done| done.rows_affected() > 0)
}

/// 목록에서 뺀 **뒤** 같은 tx 에서 부른다 — 「키 넣기」로 만든 내 키면 그 에이전트의 부여를 거두고 `true`. 한곳에서 넣은 키는 전부,
/// 에이전트마다 넣은 키는 [추가]·키 넣기가 세우는 꼴만([`ENTERED_REVOKE_SQL`]). 꺼져 있거나 다른 줄이면 아무것도 안 한다.
pub async fn revoke_unlisted(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
) -> Result<bool, sqlx::Error> {
    if !enabled() {
        return Ok(false);
    }
    let plain: Option<String> = sqlx::query_scalar(ENTERED_REVOKE_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(secret) = plain {
        // 따로 준 부여가 살아 있으면 사용 허용 줄의 항목은 남긴다.
        let live: bool = sqlx::query_scalar(LIVE_GRANT_SQL)
            .bind(&secret)
            .bind(agent_id)
            .fetch_one(&mut *tx)
            .await?;
        if !live {
            super::use_grant_revoke::drop_secret_of_agent(tx, &secret, agent_id).await?;
        }
        return Ok(true);
    }
    let secrets: Vec<String> = sqlx::query_scalar(KEPT_REVOKE_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_all(&mut *tx)
        .await?;
    // 줄 하나는 비밀 하나를 가리킨다 — 채널마다 준 부여가 여럿이면 같은 id 가 되풀이된다.
    if let Some(secret) = secrets.first() {
        super::use_grant_revoke::drop_secret_of_agent(tx, secret, agent_id).await?;
    }
    Ok(!secrets.is_empty())
}

/// 값만 새 판으로 — 줄·부여·목록은 그대로다. `seal` 은 판 번호가 정해진 뒤 한 번 불린다.
pub async fn replace<F>(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
    seal: F,
) -> Result<rp::Replaced, ComboError>
where
    F: FnOnce(&str, i32) -> rp::SealedVersion + Send,
{
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let mut tx = pool.begin().await?;
    let (secret_id, _, _): (String, String, Vec<String>) = sqlx::query_as(OWNED_FOR_UPDATE_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let done = rp::bump(&mut tx, actor, &secret_id, seal).await?;
    tx.commit().await?;
    Ok(done)
}

/// 키를 지운다 — 쓰던 에이전트 목록에서 빼고 줄·연결·비밀(판·부여는 cascade)을 한 tx 로 지운 뒤, 기본 줄을 잃은 에이전트는 맨 앞 줄을
/// 기본으로 세운다. 쓰던 에이전트 id 를 돌려준다. 잠그는 사이 새 에이전트가 끼면 `Conflict` 다(다시 부르면 된다).
pub async fn delete(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
) -> Result<Vec<String>, ComboError> {
    type Holder = (String, Option<String>);
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let mut tx = pool.begin().await?;
    super::use_grant_revoke::lock(&mut tx).await?;
    // 남의 키의 에이전트 목록을 잠그지 않도록 주인부터 본다.
    sqlx::query(OWNED_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let before: Vec<Holder> = sqlx::query_as(HOLDERS_SQL)
        .bind(credential_id)
        .fetch_all(&mut *tx)
        .await?;
    for (id, _) in &before {
        lock(&mut tx, xc::ALLOW_LOCK_SQL, id).await?;
    }
    lock(&mut tx, rm::CREDENTIAL_LOCK_SQL, credential_id).await?;
    let holders: Vec<Holder> = sqlx::query_as(HOLDERS_SQL)
        .bind(credential_id)
        .fetch_all(&mut *tx)
        .await?;
    if holders
        .iter()
        .any(|(id, _)| !before.iter().any(|(b, _)| b == id))
    {
        return Err(ComboError::Conflict);
    }
    let (secret_id, link_id, _): (String, String, Vec<String>) = sqlx::query_as(OWNED_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    super::use_grant_revoke::drop_secret(&mut tx, &secret_id).await?;
    sqlx::query(UNLIST_ALL_SQL)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?;
    for (sql, a, b) in [
        (rm::LINE_DELETE_SQL, credential_id, link_id.as_str()),
        (rm::LINK_DELETE_SQL, link_id.as_str(), secret_id.as_str()),
        (rm::SECRET_DELETE_SQL, secret_id.as_str(), actor),
    ] {
        let n = sqlx::query(sql)
            .bind(a)
            .bind(b)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(ComboError::Conflict);
        }
    }
    for (id, owner) in &holders {
        if let Some(owner) = owner {
            sqlx::query(xc::ALLOW_PROMOTE_SQL)
                .bind(owner)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(holders.into_iter().map(|(id, _)| id).collect())
}

// ---------------------------------------------------------------------------------------------
// 읽기
// ---------------------------------------------------------------------------------------------

/// 주소 → 공급자 id, 표에 없으면 `custom`.
pub fn provider_of(base_url: &str) -> &'static str {
    ke::PROVIDERS
        .iter()
        .find(|p| p.base_url == base_url)
        .map_or("custom", |p| p.id)
}

pub async fn list(pool: &PgPool, account: &Account, auth: &Auth) -> Result<Value, ComboError> {
    let actor = actor(account, auth)?;
    let text: String = sqlx::query_scalar(LIST_SQL)
        .bind(actor)
        .fetch_one(pool)
        .await?;
    let mut rows: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
    for r in &mut rows {
        let p = provider_of(r["baseUrl"].as_str().unwrap_or_default());
        r["provider"] = json!(p);
    }
    Ok(Value::Array(rows))
}

/// 무엇을 줄 때의 영향인가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImpactOf {
    /// 아직 안 넣은 키 — 공급자 id 또는 `custom`.
    New(Vec<String>),
    /// 저장된 내 키.
    Key(String),
}

pub fn parse_impact(q: &HashMap<String, String>) -> Result<ImpactOf, ComboError> {
    match (q.get("provider"), q.get("credentialId")) {
        (Some(p), None) if p == "custom" => Ok(ImpactOf::New(vec![CUSTOM_HARNESS.to_owned()])),
        (Some(p), None) => {
            let p = ke::provider(p).ok_or(ComboError::Invalid("provider"))?;
            Ok(ImpactOf::New(
                p.harnesses.iter().map(|h| (*h).to_owned()).collect(),
            ))
        }
        (None, Some(id)) => {
            uuid(id, "credentialId")?;
            Ok(ImpactOf::Key(id.clone()))
        }
        _ => Err(ComboError::Invalid("provider")),
    }
}

pub async fn impact(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    of: &ImpactOf,
) -> Result<Value, ComboError> {
    let actor = actor(account, auth)?;
    let (harnesses, credential) = match of {
        ImpactOf::New(h) => (h.clone(), None),
        ImpactOf::Key(id) => {
            let (_, _, h): (String, String, Vec<String>) = sqlx::query_as(OWNED_SQL)
                .bind(actor)
                .bind(id)
                .fetch_optional(pool)
                .await?
                .ok_or(ComboError::Forbidden)?;
            (h, Some(id.as_str()))
        }
    };
    let text: String = sqlx::query_scalar(IMPACT_SQL)
        .bind(actor)
        .bind(&harnesses)
        .bind(credential)
        .fetch_one(pool)
        .await?;
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!([])))
}

// ---------------------------------------------------------------------------------------------
// HTTP 길
// ---------------------------------------------------------------------------------------------

type St = State<Arc<KeyEnterState>>;

fn fail(e: CentralError) -> Response {
    use crate::directory::json_err;
    match e {
        CentralError::Combo(e) => super::exec_combo_routes::fail(e),
        CentralError::AgentFull => json_err(
            StatusCode::CONFLICT,
            "too_many_keys",
            "this agent already has the maximum number of entered keys",
        ),
        CentralError::OwnerFull => json_err(
            StatusCode::CONFLICT,
            "too_many_saved_keys",
            "you already have the maximum number of saved keys",
        ),
    }
}

fn gate_off() -> Response {
    crate::directory::json_err(
        StatusCode::CONFLICT,
        "device_gate_off",
        "giving a key to an agent needs the device check to be on",
    )
}

/// 감사 한 줄 — 값·주소·비밀 id 는 싣지 않는다.
async fn audit(
    st: &KeyEnterState,
    parts: &Parts,
    me: &Account,
    action: &str,
    target: &str,
    detail: Value,
) {
    let ip = crate::writes_settings::ip_of(parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(target),
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
}

/// 에이전트에게 준 것의 감사 — 허용 목록 넣기 길(`exec_credential_routes::allow_add`)과 같은 줄이다.
async fn audit_given(
    st: &KeyEnterState,
    parts: &Parts,
    me: &Account,
    credential_id: &str,
    g: &Given,
    device: Option<&str>,
) {
    let recorded = device.filter(|_| g.device == Recorded::Now);
    if g.already {
        if let Some(d) = recorded {
            let detail = json!({ "credentialId": credential_id, "operatorId": d });
            let action = "exec.credential.device_recorded";
            audit(st, parts, me, action, &g.agent_id, detail).await;
        }
        return;
    }
    if let Some(h) = &g.new_harness {
        let detail = json!({ "credentialId": credential_id, "added": [h] });
        audit(st, parts, me, "agent.harnesses.auto", &g.agent_id, detail).await;
    }
    if let Some(detail) =
        xc::suspended_detail(g.new_harness.as_deref(), g.harness_unknown, credential_id)
    {
        audit(st, parts, me, "secret.grant.suspended", &g.agent_id, detail).await;
    }
    let mut detail = json!({ "credentialId": credential_id });
    if let Some(d) = recorded {
        detail["operatorId"] = json!(d);
    }
    let action = "exec.credential.allow_added";
    audit(st, parts, me, action, &g.agent_id, detail).await;
}

pub async fn list_route(State(st): St, RequireAccount(me, auth): RequireAccount) -> Response {
    match list(&st.write, &me, &auth).await {
        Ok(v) => super::exec_combo_routes::json_ok(StatusCode::OK, json!({ "keys": v })),
        Err(e) => fail(e.into()),
    }
}

pub async fn impact_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    RawQuery(raw): RawQuery,
) -> Response {
    let q = url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes())
        .into_owned()
        .collect();
    let of = match parse_impact(&q) {
        Ok(v) => v,
        Err(e) => return fail(e.into()),
    };
    match impact(&st.write, &me, &auth, &of).await {
        Ok(v) => super::exec_combo_routes::json_ok(StatusCode::OK, json!({ "agents": v })),
        Err(e) => fail(e.into()),
    }
}

/// `POST /exec/keys` → 201 `{ id, agents: [{ agentId, already, newHarness, grantsSuspended, deviceRecorded }] }`.
/// 순서: 로그인 세션 → 속도 제한 → 값 꼴 → 입력 → (에이전트를 골랐으면) 기기 판정 → 한 tx.
pub async fn enter_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !may_enter(&me, &auth) {
        return fail(ComboError::Forbidden.into());
    }
    // 에이전트마다 넣는 길과 한 통으로 센다.
    let verdict = st.limiter.hit(&format!("exec-key:{}", me.id), ke::RATE);
    if !verdict.allowed {
        return crate::rate_limit::too_many(verdict, false);
    }
    let mut body = match super::exec_combo_routes::body_json(&raw) {
        Ok(v) => v,
        Err(e) => return fail(e.into()),
    };
    let Some(value) = ke::key_value(&body) else {
        return fail(ComboError::Invalid("value").into());
    };
    let (input, agents) = match parse(&mut body, &me, &auth) {
        Ok(v) => v,
        Err(e) => return fail(e.into()),
    };
    if !agents.is_empty() && !ke::gate_open(super::secret_device::mode()) {
        return gate_off();
    }
    let secret_id: String = match sqlx::query_scalar(ke::NEW_ID_SQL)
        .fetch_one(&st.write)
        .await
    {
        Ok(v) => v,
        Err(e) => return fail(e.into()),
    };
    let sealed = st.keyring.seal(
        &value,
        &crate::secrets::keyring::SecretAad {
            secret_id: &secret_id,
            version: 1,
            kind: crate::secrets::keyring::SecretKind::Text,
        },
    );
    let env = ke::seal_env(&st.keyring, &secret_id, &input.env);
    // 저장부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let s = Sealed {
            secret_id: &secret_id,
            sealed: &sealed,
            size_bytes: value.len() as i32,
            env: env.as_deref(),
        };
        match enter(&st.write, &me, &auth, &input, &agents, s).await {
            Ok(done) => {
                let given = done.given.iter().map(|g| g.agent_id.clone()).collect();
                super::exec_credential_push::agents_changed(&st.write, given);
                let id = &done.credential_id;
                let detail = json!({ "credentialId": id, "provider": done.provider.unwrap_or("custom"),
                    "kept": true, "agents": done.given.len() });
                audit(&st, &parts, &me, "exec.key.entered", id, detail).await;
                let stopped = done.given.iter().flat_map(|g| g.stopped.clone()).collect();
                super::grant_pause::notify_line(&me, true, stopped);
                for g in &done.given {
                    audit_given(&st, &parts, &me, id, g, input.device.as_deref()).await;
                }
                let agents: Vec<Value> = done.given.iter().map(Given::json).collect();
                super::exec_combo_routes::json_ok(
                    StatusCode::CREATED,
                    json!({ "id": id, "agents": agents }),
                )
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed).into()))
}

/// 주기 요청의 본문 — 비었으면(옛 앱) 기기 없음, 있으면 `{ operatorId? }`.
fn give_device(raw: &Bytes) -> Result<Option<String>, ComboError> {
    if raw.is_empty() {
        return Ok(None);
    }
    let body = super::exec_combo_routes::body_json(raw)?;
    super::exec_line_device::device_of(body.get("operatorId"))
}

/// `PUT /exec/keys/{credentialId}/agents/{agentId}` — 본문 없음 또는 `{ operatorId? }` → 200 `{ agentId, already, newHarness, grantsSuspended, deviceRecorded }`.
pub async fn give_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path((credential_id, agent_id)): Path<(String, String)>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !may_enter(&me, &auth) {
        return fail(ComboError::Forbidden.into());
    }
    if !ke::gate_open(super::secret_device::mode()) {
        return gate_off();
    }
    let device = match give_device(&raw) {
        Ok(v) => v,
        Err(e) => return fail(e.into()),
    };
    // 주기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let given = give(
            &st.write,
            &me,
            &auth,
            &credential_id,
            &agent_id,
            device.as_deref(),
        )
        .await;
        match given {
            Ok(g) => {
                super::exec_credential_push::agents_changed(&st.write, vec![agent_id.clone()]);
                super::grant_pause::notify_line(&me, true, g.stopped.clone());
                audit_given(&st, &parts, &me, &credential_id, &g, device.as_deref()).await;
                super::exec_combo_routes::json_ok(StatusCode::OK, g.json())
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed).into()))
}

/// `PUT /exec/keys/{credentialId}/agents/{agentId}/devices` — `{ operatorIds }` → 200 `{ agentId, operatorIds }`. 그 에이전트가 이 키를
/// 쓸 기기를 통째로 바꾼다. 키 값·부여는 건드리지 않는다. 권한이 없는 서버는 404.
pub async fn devices_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path((credential_id, agent_id)): Path<(String, String)>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    use super::exec_line_device as ld;
    if !ld::set_on() {
        return crate::directory::json_err(StatusCode::NOT_FOUND, "not_found", "not found");
    }
    if !may_enter(&me, &auth) {
        return fail(ComboError::Forbidden.into());
    }
    // 바꾸기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let out = async {
            uuid(&credential_id, "credentialId")?;
            uuid(&agent_id, "agentId")?;
            let devices = ld::devices_of(&super::exec_combo_routes::body_json(&raw)?)?;
            ld::set(
                &st.write,
                actor(&me, &auth)?,
                &agent_id,
                &credential_id,
                &devices,
            )
            .await
        }
        .await;
        match out {
            Ok(c) => {
                if !c.added.is_empty() || !c.removed.is_empty() {
                    super::exec_credential_push::agents_changed(&st.write, vec![agent_id.clone()]);
                    let detail = json!({ "credentialId": credential_id, "added": c.added, "removed": c.removed });
                    let action = "exec.credential.devices_changed";
                    audit(&st, &parts, &me, action, &agent_id, detail).await;
                }
                super::exec_combo_routes::json_ok(
                    StatusCode::OK,
                    json!({ "agentId": agent_id, "operatorIds": c.devices }),
                )
            }
            Err(e) => fail(e.into()),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed).into()))
}

/// `PUT /exec/keys/{credentialId}/value` — `{ value }` → 200 `{ id }`.
pub async fn replace_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !may_enter(&me, &auth) {
        return fail(ComboError::Forbidden.into());
    }
    let key = format!("exec-key-replace:{}", me.id);
    let verdict = st.limiter.hit(&key, rp::RATE);
    if !verdict.allowed {
        return crate::rate_limit::too_many(verdict, false);
    }
    let Some(value) = rp::value_of(&raw) else {
        return fail(ComboError::Invalid("value").into());
    };
    // 바꾸기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        let seal =
            |secret_id: &str, version: i32| rp::seal_text(&st.keyring, &value, secret_id, version);
        match replace(&st.write, &me, &auth, &credential_id, seal).await {
            Ok(done) => {
                let detail = json!({ "credentialId": credential_id, "version": done.version });
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.key.replaced",
                    &credential_id,
                    detail,
                )
                .await;
                super::exec_combo_routes::json_ok(StatusCode::OK, json!({ "id": credential_id }))
            }
            Err(e) => fail(e.into()),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed).into()))
}

/// `DELETE /exec/keys/{credentialId}` → 204.
pub async fn delete_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
    parts: Parts,
) -> Response {
    // 지우기부터 답까지 한 일이다 — 요청이 끊겨도, 지워졌으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        match delete(&st.write, &me, &auth, &credential_id).await {
            Ok(agents) => {
                super::exec_credential_push::agents_changed(&st.write, agents.clone());
                let detail = json!({ "credentialId": credential_id, "agents": agents });
                audit(&st, &parts, &me, "exec.key.deleted", &credential_id, detail).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e.into()),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed).into()))
}

pub fn routes(
    st: KeyEnterState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use super::exec_key_models as km;
    use crate::route_table::Table;
    let mut t = Table::<Arc<KeyEnterState>>::new();
    if km::enabled() {
        t = t
            .get("/exec/keys/{credentialId}/models", km::read_route)
            .put("/exec/keys/{credentialId}/models", km::save_route);
    }
    let t = t
        .get("/exec/keys", list_route)
        .post("/exec/keys", enter_route)
        .get("/exec/keys/impact", impact_route)
        .put("/exec/keys/{credentialId}/agents/{agentId}", give_route)
        .put(
            "/exec/keys/{credentialId}/agents/{agentId}/devices",
            devices_route,
        )
        .put("/exec/keys/{credentialId}/value", replace_route)
        .delete("/exec/keys/{credentialId}", delete_route)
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
    use crate::auth::Via;

    fn person(role: &str) -> Account {
        Account {
            id: "00000000-0000-4000-8000-000000000001".into(),
            handle: "h".into(),
            display_name: "H".into(),
            kind: "human".into(),
            is_admin: matches!(role, "owner" | "admin"),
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
    fn a_provider_key_carries_all_its_harnesses_and_needs_no_agent() {
        let mut b = json!({"provider": "openai", "value": "k"});
        let (k, agents) = parse(&mut b, &person("member"), &via(Via::Session)).unwrap();
        assert_eq!(k.harnesses, ["codex", "pi", "omp"]);
        assert_eq!(k.provider, Some("openai"));
        assert!(agents.is_empty());
    }

    #[test]
    fn a_custom_address_is_for_managers_and_claude_code_only() {
        let s = via(Via::Session);
        let body = json!({"baseUrl": "https://gw.example.com", "value": "k", "model": "m-1"});
        let (k, _) = parse(&mut body.clone(), &person("admin"), &s).unwrap();
        assert_eq!(
            (k.provider, k.harnesses),
            (None, vec!["claude-code".to_owned()])
        );
        assert_eq!(k.model.as_deref(), Some("m-1"));
        assert!(matches!(
            parse(&mut body.clone(), &person("member"), &s),
            Err(ComboError::Forbidden)
        ));
        for h in ["codex", "claude-code"] {
            let mut b = body.clone();
            b["harness"] = json!(h);
            assert!(matches!(
                parse(&mut b, &person("admin"), &s),
                Err(ComboError::Invalid("harness"))
            ));
        }
    }

    #[test]
    fn agent_ids_are_sorted_unique_uuids() {
        let (a, b) = (
            "0000000a-0000-4000-8000-000000000001",
            "0000000B-0000-4000-8000-000000000001",
        );
        let got = parse_agents(Some(&json!([b, a]))).unwrap();
        assert_eq!(got, [a.to_owned(), b.to_ascii_lowercase()]);
        for bad in [
            json!([a, a]),
            json!(["x"]),
            json!([1]),
            json!("x"),
            json!(vec![a; 33]),
        ] {
            assert!(parse_agents(Some(&bad)).is_err(), "{bad}");
        }
        assert!(parse_agents(Some(&Value::Null)).unwrap().is_empty());
    }

    #[test]
    fn only_a_login_session_of_a_member_gets_in() {
        assert!(may_enter(&person("member"), &via(Via::Session)));
        assert!(!may_enter(&person("guest"), &via(Via::Session)));
        assert!(!may_enter(&person("owner"), &via(Via::Pat)));
        assert!(!may_enter(&person("owner"), &via(Via::Operator)));
    }

    #[test]
    fn impact_takes_exactly_one_question() {
        let q = |v: &[(&str, &str)]| {
            parse_impact(&v.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect())
        };
        assert_eq!(
            q(&[("provider", "custom")]).unwrap(),
            ImpactOf::New(vec!["claude-code".into()])
        );
        assert!(q(&[("provider", "openai")]).is_ok());
        assert!(q(&[]).is_err());
        assert!(q(&[("provider", "nope")]).is_err());
        assert!(q(&[("credentialId", "x")]).is_err());
        let id = "0000000a-0000-4000-8000-000000000001";
        assert!(q(&[("credentialId", id), ("provider", "openai")]).is_err());
    }

    /// 비밀 목록의 공급자 글자는 서버의 공급자 표와 같다 — 표에 더하면 여기도 더한다.
    #[test]
    fn connection_providers_match_the_table_and_the_fragment_can_be_dropped() {
        let f = secret_connections!();
        assert_eq!(f.matches(" when '").count(), ke::PROVIDERS.len());
        for p in ke::PROVIDERS {
            assert!(f.contains(&format!("when '{}' then '{}'", p.base_url, p.id)));
            assert_eq!(provider_of(p.base_url), p.id);
        }
        for sql in [
            super::super::secrets_read::SECRET_SQL,
            super::super::secret_writes::LIST_SQL,
        ] {
            assert_eq!(sql.matches(f).count(), 1);
            assert!(!sql.replacen(f, "", 1).contains("exec_key_link"));
        }
    }

    #[test]
    fn every_statement_on_a_saved_key_checks_the_secret_owner() {
        for sql in [
            OWNED_SQL,
            OWNED_FOR_UPDATE_SQL,
            KEPT_REVOKE_SQL,
            ENTERED_REVOKE_SQL,
            LIST_SQL,
        ] {
            assert!(sql.contains("s.owner_account_id = $1::uuid"), "{sql}");
            assert!(sql.contains("s.exec_entered"), "{sql}");
        }
    }
}
