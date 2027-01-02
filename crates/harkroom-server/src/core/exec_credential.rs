//! 실행 자격 줄(CR1) — 표 `exec_credential`·`agent_exec_credential`·`agent_exec_credential_set`(migration 205).
//!
//! 「자격 줄」 = API 키 연결(`key`) · 구독 풀(`pool`) · 이 기기 로컬(`local`) 중 하나 + 그 자격을 쓸 하네스.
//! 에이전트마다 허용 목록과 기본 하나를 둔다. 조합([`super::exec_combo`])에서 자격을 떼어 내는 첫 단계다.
//!
//! - 이 모듈은 줄·허용 목록·기본을 **관리**한다. 턴이 쓸 자격은 [`super::agent_exec_credential`](CR2)이 이 표를 읽어 고른다 —
//!   그 스레드에 고정된 자격이 먼저, 없으면 에이전트의 기본 자격이다.
//! - 누가 쓰나(전부 **사람이 직접 선 요청**만 — 에이전트 계정·오퍼레이터 토큰은 읽기도 거절):
//!   - `key` 줄 = 소유자·관리자이면서 **그 키 연결이 가리키는 비밀의 소유자**. 같은 문장에서 본다.
//!   - `pool` 줄 = **그 오퍼레이터의 소유자**. 풀은 (오퍼레이터, 하네스, 이름)으로 묶는다 — 이름만으로 묶으면 같은 이름의
//!     다른 기기 풀로 풀린다. 폐기된 오퍼레이터에는 만들지 못한다.
//!   - `local` 줄 = 마이그레이션이 심은 한 줄뿐. 만들지도 지우지도 못한다.
//!   - 허용 목록·기본 = **그 에이전트의 소유자**(`agent_config.owner_account_id`, 같은 문장에서 본다).
//! - 「설정함」 표지([`ALLOW_MARK_SQL`]): 허용 목록에 처음 넣을 때 서고 다시 내려가지 않는다. 목록이 빈 까닭을 가른다 —
//!   한 번도 설정 안 했으면 로컬, 설정했는데 비었으면(줄이 지워져 cascade 로 빠짐 포함) 막는다([`empty_list`]).
//! - 못 쓰는 줄은 목록에 `usable: false` 로 남는다 — 가리키던 비밀이 지워진 키 줄(`secret_id` null), 폐기된 오퍼레이터의 풀 줄.
//!   목록에서 조용히 빠지지 않는다(빠지면 「비었음」이 로컬로 읽힌다).
//! - 풀 이름·오퍼레이터 id 는 그 오퍼레이터의 소유자와 관리자에게만 나간다. 그 밖의 사람에게는 줄 이름만 보인다.
//! - 켜는 곳은 `main.rs` — 쓰기 풀에 [`EXEC_CREDENTIAL_PRIVILEGES`]·[`EXEC_CREDENTIAL_LOOKUP_PRIVILEGES`] 가 다 있을 때만.
//!   HTTP 길은 [`super::exec_credential_routes`] 다.
use super::exec_combo::{ComboError, can_manage, human, label, uuid};
use crate::auth::{Account, Auth};
use serde_json::Value;
use sqlx::PgPool;

/// 이 기능이 쓰는 표 권한 — homelab GRANT 와 같아야 한다. 코드가 실제로 쓰는 것만 적는다.
pub const EXEC_CREDENTIAL_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential", "SELECT"),
    ("exec_credential", "INSERT"),
    ("exec_credential", "DELETE"),
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential", "INSERT"),
    ("agent_exec_credential", "UPDATE"),
    ("agent_exec_credential", "DELETE"),
    ("agent_exec_credential_set", "SELECT"),
    ("agent_exec_credential_set", "INSERT"),
];

/// 자격 줄 이름 바꾸기(`PATCH /exec/credentials/{id}`)가 더 쓰는 권한 — **`name` 칸만** UPDATE. 따로 본다: 이 GRANT 가 늦어도
/// 나머지 자격 길은 그대로 돌고 이름 바꾸기 길만 붙지 않는다.
pub const EXEC_CREDENTIAL_RENAME_PRIVILEGES: &[(&str, &str)] =
    &[("exec_credential.name", "UPDATE")];

/// 소유자 판정·감사에 드는 권한 — 세 표 밖의 것. 오퍼레이터는 id·소유자·폐기 칸만 읽는다(토큰 해시는 읽지 않는다).
pub const EXEC_CREDENTIAL_LOOKUP_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_key_link", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    // 넣는 줄이 「키 넣기」로 만든 것인지 본다 — 그러면 부여도 같이 세운다.
    ("secret.exec_entered", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("operator.id", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
    // 풀 줄은 그 에이전트가 배정된 기기의 것만 허용 목록에 넣는다.
    ("agent_assignment.agent_id", "SELECT"),
    ("agent_assignment.operator_id", "SELECT"),
    ("audit_log", "INSERT"),
];

/// 키 자격을 쓸 수 있는 하네스 — 에이전트를 만들 때 받는 목록과 같다.
pub const KEY_HARNESSES: &[&str] = &[
    "claude-code",
    "codex",
    "opencode",
    "kilo",
    "pi",
    "omp",
    "grok",
];

/// 풀 줄을 만들 수 있는 하네스 — 서버가 풀 답을 줄 수 있는 하네스와 **같은 목록**이다. 답하지 못하는 하네스의 줄은 고를 수는
/// 있는데 턴마다 막히는 줄이 되므로 만들지 않는다(오퍼레이터가 올린 이름도 같은 목록으로 거른다 — `operator_pools`).
pub const POOL_HARNESSES: &[&str] = super::agent_exec_credential::POOL_ANSWER_HARNESSES;

/// 풀 이름 문법 — 기기의 계정 풀 이름과 같다(소문자·숫자·`-`, 32자까지). 이 값은 나중에 러너 env 에 실린다.
pub fn pool_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 허용 목록이 비었을 때의 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyList {
    /// 한 번도 설정하지 않았다 — 이 기기 로컬로 돈다(지금과 같다).
    Local,
    /// 설정한 적이 있는데 비었다 — 막는다. 로컬로 대신 돌지 않는다.
    Blocked,
}

/// 빈 허용 목록을 어떻게 읽나 — 「설정함」 표지가 있으면 막는다.
pub fn empty_list(configured: bool) -> EmptyList {
    if configured {
        EmptyList::Blocked
    } else {
        EmptyList::Local
    }
}

// ---------------------------------------------------------------------------------------------
// 입력
// ---------------------------------------------------------------------------------------------

/// 만들 자격 줄 — `key` 와 `pool` 만 만든다(`local` 은 심어 둔 한 줄뿐).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialInput {
    Key {
        name: String,
        key_link_id: String,
        /// 겹침 없이 정렬해 둔다.
        harnesses: Vec<String>,
    },
    Pool {
        name: String,
        operator_id: String,
        harness: String,
        pool_name: String,
    },
}

impl CredentialInput {
    pub fn name(&self) -> &str {
        match self {
            Self::Key { name, .. } | Self::Pool { name, .. } => name,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Key { .. } => "key",
            Self::Pool { .. } => "pool",
        }
    }

    /// 본문 JSON → 입력. 종류에 안 맞는 칸이 있으면 거절한다(조용히 버리지 않는다).
    pub fn parse(body: &Value) -> Result<Self, ComboError> {
        let s = |k: &'static str| {
            body.get(k)
                .and_then(Value::as_str)
                .ok_or(ComboError::Invalid(k))
        };
        let absent = |keys: &[&'static str]| {
            keys.iter()
                .find(|k| !matches!(body.get(**k), None | Some(Value::Null)))
                .map_or(Ok(()), |k| Err(ComboError::Invalid(k)))
        };
        let name = label(s("name")?, 64).ok_or(ComboError::Invalid("name"))?;
        match s("kind")? {
            "key" => {
                absent(&["operatorId", "harness", "poolName"])?;
                let key_link_id = s("keyLinkId")?;
                uuid(key_link_id, "keyLinkId")?;
                let list = body
                    .get("harnesses")
                    .and_then(Value::as_array)
                    .ok_or(ComboError::Invalid("harnesses"))?;
                let mut harnesses = vec![];
                for h in list {
                    let h = h
                        .as_str()
                        .filter(|h| KEY_HARNESSES.contains(h))
                        .ok_or(ComboError::Invalid("harnesses"))?;
                    harnesses.push(h.to_owned());
                }
                harnesses.sort();
                harnesses.dedup();
                if harnesses.is_empty() {
                    return Err(ComboError::Invalid("harnesses"));
                }
                Ok(Self::Key {
                    name,
                    key_link_id: key_link_id.to_owned(),
                    harnesses,
                })
            }
            "pool" => {
                absent(&["keyLinkId", "harnesses"])?;
                let operator_id = s("operatorId")?;
                uuid(operator_id, "operatorId")?;
                let harness = s("harness")?;
                if !POOL_HARNESSES.contains(&harness) {
                    return Err(ComboError::Invalid("harness"));
                }
                let pool_name = s("poolName")?;
                if !pool_name_ok(pool_name) {
                    return Err(ComboError::Invalid("poolName"));
                }
                Ok(Self::Pool {
                    name,
                    operator_id: operator_id.to_owned(),
                    harness: harness.to_owned(),
                    pool_name: pool_name.to_owned(),
                })
            }
            // `local` 은 만들 수 없다 — 모르는 종류와 같은 답이다.
            _ => Err(ComboError::Invalid("kind")),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------------------------

/// 보는 사람(`$1`)이 키 줄(`k`)이 가리키는 비밀의 주인인가.
macro_rules! owns_key {
    () => {
        "exists (select 1 from secret ks where ks.id = k.secret_id and ks.owner_account_id = $1::uuid)"
    };
}

/// 자격 줄 JSON. `$1` = 보는 사람, `$2` = 관리자인가. 풀 이름·오퍼레이터 id 는 그 오퍼레이터의 소유자·관리자에게만 싣는다.
/// `accountSide`(회사/개인 표시, [`super::account_side`])는 그 줄의 주인·관리자에게만 싣는다.
/// `usable` — 키 줄은 연결의 비밀이 살아 있을 때, 풀 줄은 오퍼레이터가 폐기되지 않았고 줄의 하네스가 풀 답을 받는 하네스
/// ([`POOL_HARNESSES`], 아래 글자와 같아야 한다 — 시험이 본다)일 때, 로컬은 언제나.
macro_rules! credential_json {
    () => {
        concat!("json_build_object(\
       'id', c.id, 'name', c.name, 'kind', c.kind, 'harnesses', c.harnesses, \
       'keyLinkId', c.key_link_id, \
       'operatorId', case when $2::boolean or o.owner_account_id = $1::uuid then c.operator_id end, \
       'poolName', case when $2::boolean or o.owner_account_id = $1::uuid then c.pool_name end, \
       'accountSide', case when $2::boolean or o.owner_account_id = $1::uuid or ",
        owns_key!(),
        " then c.account_side end, \
       'usable', case c.kind \
           when 'key' then k.secret_id is not null \
           when 'pool' then o.id is not null and o.revoked_at is null \
                and coalesce(c.pool_harness in ('claude-code', 'codex', 'opencode', 'kilo', 'pi', 'grok'), false) \
           else true end)")
    };
}

/// X6a — [`credential_json`] 의 단계 고르기(`CRED_TIER=on`) 판. 바인드는 같다. 다른 것:
/// - 풀 이름·오퍼레이터 id 를 보이는 주인 = 줄의 주인(`c.owner_account_id`, 238) — 「첫 기기」의 주인이 아니다.
/// - 풀 줄 `usable` = 폐기 안 된 기기에 「있음」 줄이 하나라도 있나(`credential_presence`) — `c.operator_id`(첫 기기)를 안 읽는다.
/// - `presenceDevices` = 그 풀이 있는 살아 있는 기기 수(풀 줄을 주인·관리자가 볼 때만, 나머지는 null — `operatorId` 처럼 남에게는
///   기기 정보를 숨긴다) · `mine` = 보는 사람이 줄의 주인인가.
/// - `presence` = 그 풀이 있는 살아 있는 기기마다 `{operatorId, usable, accounts}`(usable = 쓸 수 있는 계정 수, 보고 전 null · 0 = 로그아웃 ·
///   accounts = 그 풀의 전체 계정 수, 보고 전 null · 서버가 32 에서 자른다).
///   `presenceDevices` 와 같은 가림 — 풀 줄을 주인·관리자가 볼 때만, 나머지는 null.
///
/// 꺼짐·그림자는 [`credential_json`] 그대로다(`owner_account_id` 읽기 권한은 [`super::cred_tier::CRED_TIER_PRIVILEGES`] 에만 있다).
macro_rules! credential_json_tier {
    () => {
        concat!("json_build_object(\
       'id', c.id, 'name', c.name, 'kind', c.kind, 'harnesses', c.harnesses, \
       'keyLinkId', c.key_link_id, \
       'operatorId', case when $2::boolean or c.owner_account_id = $1::uuid then c.operator_id end, \
       'poolName', case when $2::boolean or c.owner_account_id = $1::uuid then c.pool_name end, \
       'accountSide', case when $2::boolean or c.owner_account_id = $1::uuid or ",
        owns_key!(),
        " then c.account_side end, \
       'mine', coalesce(c.owner_account_id = $1::uuid, false), \
       'presenceDevices', case when c.kind = 'pool' and ($2::boolean or c.owner_account_id = $1::uuid) \
            then (select count(*) from credential_presence pp \
            join operator po on po.id = pp.operator_id and po.revoked_at is null where pp.credential_id = c.id) end, \
       'presence', case when c.kind = 'pool' and ($2::boolean or c.owner_account_id = $1::uuid) \
            then coalesce((select json_agg(json_build_object('operatorId', pp.operator_id, 'usable', pp.usable, 'accounts', pp.capacity) \
                 order by pp.operator_id) from credential_presence pp \
            join operator po on po.id = pp.operator_id and po.revoked_at is null where pp.credential_id = c.id), '[]'::json) end, \
       'usable', case c.kind \
           when 'key' then k.secret_id is not null \
           when 'pool' then exists (select 1 from credential_presence pp \
                join operator po on po.id = pp.operator_id and po.revoked_at is null where pp.credential_id = c.id) \
                and coalesce(c.pool_harness in ('claude-code', 'codex', 'opencode', 'kilo', 'pi', 'grok'), false) \
           else true end)")
    };
}

macro_rules! credential_from {
    () => {
        " exec_credential c \
       left join exec_key_link k on k.id = c.key_link_id \
       left join operator o on o.id = c.operator_id "
    };
}

/// 자격 줄 목록(워크스페이스 표 하나).
pub const CREDENTIAL_LIST_SQL: &str = concat!(
    "select coalesce(json_agg(",
    credential_json!(),
    " order by c.kind, c.name), '[]'::json)::text from",
    credential_from!()
);

/// X6a — [`CREDENTIAL_LIST_SQL`] 의 단계 고르기 판(바인드 같음).
pub const CREDENTIAL_LIST_TIER_SQL: &str = concat!(
    "select coalesce(json_agg(",
    credential_json_tier!(),
    " order by c.kind, c.name), '[]'::json)::text from",
    credential_from!()
);

/// 단계 고르기가 `on` 인가 — X6a 의 「옛 칸 안 읽기」 판을 고르는 곳 모두가 이것을 본다. 꺼짐·그림자는 지금 그대로.
pub fn tier_on() -> bool {
    super::cred_tier::mode() == Some(super::cred_tier::Mode::On)
}

/// 지금 쓸 목록 문장.
pub fn credential_list_sql(tier: bool) -> &'static str {
    if tier {
        CREDENTIAL_LIST_TIER_SQL
    } else {
        CREDENTIAL_LIST_SQL
    }
}

/// 키 줄 만들기 — 쓰는 사람(`$1`)이 그 키 연결(`$3`)이 가리키는 비밀의 소유자일 때만 들어간다.
/// 연결이 없거나 비밀이 지워진 연결이면 한 줄도 안 들어간다.
pub const KEY_INSERT_SQL: &str = "insert into exec_credential (name, kind, harnesses, key_link_id, created_by) \
     select $2::text, 'key', $4::text[], k.id, $1::uuid \
       from exec_key_link k join secret s on s.id = k.secret_id \
      where k.id = $3::uuid and s.owner_account_id = $1::uuid \
     returning id::text";

/// 풀 줄 만들기 — 쓰는 사람(`$1`)이 그 오퍼레이터(`$3`)의 소유자이고 오퍼레이터가 폐기되지 않았을 때만 들어간다.
pub const POOL_INSERT_SQL: &str = "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name, created_by) \
     select $2::text, 'pool', array[$4::text], o.id, $4::text, $5::text, $1::uuid \
       from operator o \
      where o.id = $3::uuid and o.owner_account_id = $1::uuid and o.revoked_at is null \
     returning id::text";

pub const CREDENTIAL_EXISTS_SQL: &str =
    "select exists (select 1 from exec_credential where id = $1::uuid)";

/// 지우기 — `local` 은 못 지운다. 키 줄은 그 비밀의 소유자(비밀이 지워진 줄은 관리자 누구나), 풀 줄은 그 오퍼레이터의
/// 소유자나 관리자(`$3`)가 지운다. 지우면 허용 줄도 같이 빠진다(cascade) — 「설정함」 표지는 남는다.
pub const CREDENTIAL_DELETE_SQL: &str = "delete from exec_credential c \
      where c.id = $2::uuid and ( \
        (c.kind = 'key' and $3::boolean and not exists ( \
           select 1 from exec_key_link k join secret s on s.id = k.secret_id \
            where k.id = c.key_link_id and s.owner_account_id <> $1::uuid)) \
        or (c.kind = 'pool' and ($3::boolean or exists ( \
           select 1 from operator o where o.id = c.operator_id and o.owner_account_id = $1::uuid))))";

/// 이름 바꾸기 — **풀 줄만, 그 오퍼레이터의 주인만**(`$1`). 관리자도 못 바꾼다: 풀 줄은 오퍼레이터가 올린 이름으로도 서고
/// (`operator_pools`), 그 줄 이름은 기기 주인이 채널 멤버에게 내보이는 이름이다. 키·로컬 줄은 바꾸지 않는다.
/// 바꾸는 칸은 `name` 하나다 — 풀 이름·오퍼레이터·하네스는 그대로다. 이름이 겹치면 unique 위반(→ `Conflict`).
pub const CREDENTIAL_RENAME_SQL: &str = "update exec_credential c set name = $3::text \
      where c.id = $2::uuid and c.kind = 'pool' \
        and exists (select 1 from operator o where o.id = c.operator_id and o.owner_account_id = $1::uuid) \
     returning c.id::text";

/// X6a — [`CREDENTIAL_DELETE_SQL`] 의 단계 고르기 판: 풀 줄은 **줄의 주인**(`c.owner_account_id`)이나 관리자가 지운다. 바인드 같음.
pub const CREDENTIAL_DELETE_TIER_SQL: &str = "delete from exec_credential c \
      where c.id = $2::uuid and ( \
        (c.kind = 'key' and $3::boolean and not exists ( \
           select 1 from exec_key_link k join secret s on s.id = k.secret_id \
            where k.id = c.key_link_id and s.owner_account_id <> $1::uuid)) \
        or (c.kind = 'pool' and ($3::boolean or c.owner_account_id = $1::uuid)))";

/// X6a — [`CREDENTIAL_RENAME_SQL`] 의 단계 고르기 판: **줄의 주인만**. 바인드 같음.
pub const CREDENTIAL_RENAME_TIER_SQL: &str = "update exec_credential c set name = $3::text \
      where c.id = $2::uuid and c.kind = 'pool' and c.owner_account_id = $1::uuid \
     returning c.id::text";

/// 쓰는 사람(`$1`)이 그 에이전트(`$2`)의 소유자인가 — 허용 목록을 쓰는 모든 문장이 이 조각을 같이 건다.
macro_rules! owns_agent {
    () => {
        "exists (select 1 from agent_config g \
       where g.account_id = $2::uuid and g.owner_account_id = $1::uuid)"
    };
}

/// 풀 줄(`c`)의 기기가 그 에이전트가 **지금 배정된** 기기인가. 배정 안 된 기기의 풀은 턴마다 막히므로(판정이 턴의 오퍼레이터와
/// 줄의 오퍼레이터를 견준다) 허용 목록에 넣지 않고, 배정이 옮겨 간 뒤 남은 줄은 못 쓰는 줄로 보인다.
macro_rules! pool_on_assigned_device {
    ($agent:literal) => {
        concat!(
            "exists (select 1 from agent_assignment asg where asg.agent_id = ",
            $agent,
            " and asg.operator_id = c.operator_id)"
        )
    };
}

/// AG4 — 풀 줄(`c`)의 기기가 그 에이전트가 **돌 수 있는** 기기인가: 배정된 기기이거나 더한 기기(`agent_operator_allow`).
/// 더하기·빼기가 켜져 있을 때만 쓴다([`wide_devices`]) — 꺼져 있으면 허용 표는 배정의 사본이라 [`pool_on_assigned_device`] 와 같다.
macro_rules! pool_on_run_device {
    ($agent:literal) => {
        concat!(
            "(",
            pool_on_assigned_device!($agent),
            " or exists (select 1 from agent_operator_allow alw where alw.agent_id = ",
            $agent,
            " and alw.operator_id = c.operator_id))"
        )
    };
}

/// X6a — [`pool_on_assigned_device`] 의 단계 고르기 판: 그 풀이 **있는**(`credential_presence`) 기기 가운데 하나가 그 에이전트의
/// 배정 기기인가. 줄의 `operator_id`(첫 기기)는 안 읽는다.
macro_rules! pool_on_assigned_device_tier {
    ($agent:literal) => {
        concat!(
            "exists (select 1 from credential_presence pq join agent_assignment asg on asg.operator_id = pq.operator_id \
              where pq.credential_id = c.id and asg.agent_id = ",
            $agent,
            ")"
        )
    };
}

/// X6a — [`pool_on_run_device`] 의 단계 고르기 판: 있는 기기 가운데 하나가 배정 ∪ 더한 기기인가.
macro_rules! pool_on_run_device_tier {
    ($agent:literal) => {
        concat!(
            "(",
            pool_on_assigned_device_tier!($agent),
            " or exists (select 1 from credential_presence pq join agent_operator_allow alw on alw.operator_id = pq.operator_id \
              where pq.credential_id = c.id and alw.agent_id = ",
            $agent,
            "))"
        )
    };
}

/// 도는 기기를 줄에서 정할 때([`super::run_device::on`])의 넣기 조건: 폐기되지 않은 **줄 주인의** 기기 가운데 하나에 있는가. 넣으면
/// 그 기기에서 돌게 되므로 배정·허용은 묻지 않는다. 이름이 `default` 인 codex 풀은 기기마다 계정이 다를 수 있어 배정 기기에 있을 때만이다.
macro_rules! pool_on_owner_device {
    ($agent:literal) => {
        concat!(
            "(case when c.pool_harness = 'codex' and c.pool_name = 'default' then ",
            pool_on_assigned_device_tier!($agent),
            " else exists (select 1 from credential_presence pq join operator po on po.id = pq.operator_id \
              where pq.credential_id = c.id and po.revoked_at is null and po.owner_account_id = c.owner_account_id) end)"
        )
    };
}

/// 풀 줄의 기기를 「배정 ∪ 더한 기기」로 볼까 — 기기 더하기·빼기가 켜져 있을 때만(`HARKROOM_MULTI_DEVICE`, 허용 표 읽기 권한 포함).
pub fn wide_devices() -> bool {
    super::device_allow::manage_on()
}

/// 한 에이전트의 허용 목록 — 자격 줄 내용과 `isDefault`·`position`(0 이 맨 앞)·연결의 모델. `$3` = 에이전트. 배정 안 된 기기의 풀 줄은
/// `usable: false` 다. 줄은 목록 순서로 나온다([`ALLOW_ORDER`]).
macro_rules! allow_list {
    ($device:expr) => {
        allow_list!($device, credential_json!())
    };
    ($device:expr, $json:expr) => {
        concat!(
            "select coalesce(json_agg((",
            $json,
            ")::jsonb || jsonb_build_object('isDefault', a.is_default, 'position', a.position, 'model', a.model, 'effort', a.effort, 'modelSetBy', a.model_set_by, \
              'needsModel', a.needs_model and a.model is null) \
              || case when c.kind = 'pool' and not ",
            $device,
            " then jsonb_build_object('usable', false) else '{}'::jsonb end \
                order by a.position, a.is_default desc, a.added_at, a.credential_id), '[]'::json)::text \
           from agent_exec_credential a join",
            credential_from!(),
            "on c.id = a.credential_id where a.agent_id = $3::uuid"
        )
    };
}
pub const ALLOW_LIST_SQL: &str = allow_list!(pool_on_assigned_device!("a.agent_id"));

/// AG4 — [`ALLOW_LIST_SQL`] 에서 풀 줄의 기기를 「배정 ∪ 더한 기기」로 본 것. 바인드 순서는 같다.
pub const ALLOW_LIST_WIDE_SQL: &str = allow_list!(pool_on_run_device!("a.agent_id"));

/// X6a — 단계 고르기 판(바인드 같음): 풀 줄의 기기는 「있음」 줄로 보고, 줄 JSON 은 [`credential_json_tier`].
pub const ALLOW_LIST_TIER_SQL: &str = allow_list!(
    pool_on_assigned_device_tier!("a.agent_id"),
    credential_json_tier!()
);

/// X6a — [`ALLOW_LIST_TIER_SQL`] 의 「배정 ∪ 더한 기기」 꼴.
pub const ALLOW_LIST_TIER_WIDE_SQL: &str = allow_list!(
    pool_on_run_device_tier!("a.agent_id"),
    credential_json_tier!()
);

/// 도는 기기를 줄에서 정할 때의 목록 — 풀 줄은 그 줄로 돌 근거가 있는 기기가 하나도 없을 때만 `usable: false` 다. 바인드 같음.
pub const ALLOW_LIST_LINES_SQL: &str = allow_list!(
    concat!(
        "exists (",
        super::run_device::run_device_ctes!("a.id = $3::uuid"),
        " select 1 from basis b where b.cred_id = c.id)"
    ),
    credential_json_tier!()
);

/// 지금 쓸 목록 문장 — `tier` = 단계 고르기 `on`([`tier_on`]). 도는 기기를 줄에서 정하면 둘 다 보지 않는다.
pub fn allow_list_sql(wide: bool, tier: bool) -> &'static str {
    if super::run_device::on() {
        return ALLOW_LIST_LINES_SQL;
    }
    match (tier, wide) {
        (true, true) => ALLOW_LIST_TIER_WIDE_SQL,
        (true, false) => ALLOW_LIST_TIER_SQL,
        (false, true) => ALLOW_LIST_WIDE_SQL,
        (false, false) => ALLOW_LIST_SQL,
    }
}

/// H7 — 줄 하네스 판인가(하네스 고르기 켜짐: `CRED_TIER=on` ∧ [`super::cred_tier::HARNESS_PICK_PRIVILEGES`]).
/// 켜지면 허용 목록 답의 줄마다 `harness`(그 줄로 돌 하네스)를 싣고, 키 넣기가 기본 하네스 밖 하네스를 받는다.
pub fn line_harness_on() -> bool {
    super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    )
}

/// H7 — 허용 목록 문장에 줄 하네스(`agent_exec_credential.harness`)를 더한 판. 바인드 같음.
fn with_line_harness(base: &str) -> String {
    let at = "jsonb_build_object('isDefault', a.is_default, 'position', a.position,";
    assert!(base.contains(at), "allow_list isDefault");
    base.replacen(
        at,
        "jsonb_build_object('isDefault', a.is_default, 'position', a.position, 'harness', a.harness,",
        1,
    )
}

/// H7 — [`allow_list_sql`] 의 줄 하네스 판(단계 고르기 판에만 있다 — 줄 하네스 판은 `on` 에서만 켜진다).
pub fn allow_list_line_sql(wide: bool) -> &'static str {
    static W: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static N: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static L: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if super::run_device::on() {
        L.get_or_init(|| with_line_harness(ALLOW_LIST_LINES_SQL))
    } else if wide {
        W.get_or_init(|| with_line_harness(ALLOW_LIST_TIER_WIDE_SQL))
    } else {
        N.get_or_init(|| with_line_harness(ALLOW_LIST_TIER_SQL))
    }
}

/// 「설정함」 표지가 있나.
pub const ALLOW_MARKED_SQL: &str =
    "select exists (select 1 from agent_exec_credential_set where agent_id = $1::uuid)";

/// 「설정함」 표지를 세운다(있으면 그대로). 허용 줄을 넣는 문장과 **같은 tx** 다 — 줄만 들어가고 표지가 빠지는 틈이 없다.
pub const ALLOW_MARK_SQL: &str = concat!(
    "insert into agent_exec_credential_set (agent_id, set_by) \
         select $2::uuid, $1::uuid where ",
    owns_agent!(),
    " on conflict (agent_id) do nothing"
);

/// 꺼짐 판의 줄 주인 조건: 줄의 기기(`c.operator_id`)의 주인.
macro_rules! first_device_owner {
    () => {
        "exists (select 1 from operator o where o.id = c.operator_id and o.owner_account_id = $1::uuid)"
    };
}

/// 풀 줄은 **그 오퍼레이터의 주인만**, **그 에이전트가 배정된 기기의 것만** 넣는다 — 풀 줄은 오퍼레이터가 올린 이름으로도
/// 서므로(`operator_pools`), 줄이 있다는 것만으로는 기기 주인이 그 풀을 남의 에이전트에 내놓았다는 뜻이 아니다. 배정 안 된
/// 기기의 풀은 넣어도 턴마다 막힌다. 키·옛 Local 줄은 에이전트 주인이면 넣는다. 기기 로그인 줄(C4, `local` + 기기)은 풀처럼
/// **그 기기 주인만** 넣는다 — 남이 넣은 줄은 판정(`allowed`)에서 이미 거짓이라 쓰이지 않지만, 목록에 남의 기기 줄이 서지 않게 넣기에서 막는다.
macro_rules! allow_add {
    ($device:expr, $extra:expr) => {
        allow_add!($device, $extra, first_device_owner!())
    };
    ($device:expr, $extra:expr, $owner:expr) => {
        concat!(
            "insert into agent_exec_credential (agent_id, credential_id, added_by, position) \
         select $2::uuid, c.id, $1::uuid, \
                coalesce((select max(p.position) + 1 from agent_exec_credential p where p.agent_id = $2::uuid), 0) \
           from exec_credential c where c.id = $3::uuid \
            and (c.kind <> 'pool' or (",
            $owner,
            " and ",
            $device,
            ")) and (c.kind <> 'local' or c.operator_id is null or ",
            $owner,
            ") and ",
            $extra,
            owns_agent!(),
            " on conflict (agent_id, credential_id) do update set added_at = agent_exec_credential.added_at \
         returning 1"
        )
    };
}
pub const ALLOW_ADD_SQL: &str = allow_add!(pool_on_assigned_device!("$2::uuid"), "");

/// AG4 — [`ALLOW_ADD_SQL`] 에서 풀 줄의 기기를 「배정 ∪ 더한 기기」로 본 것. **그 오퍼레이터의 주인만** 넣는 조건은 그대로다.
pub const ALLOW_ADD_WIDE_SQL: &str = allow_add!(pool_on_run_device!("$2::uuid"), "");

/// K3 — [`ALLOW_ADD_SQL`] 에 「키 넣기」 줄은 **그 비밀의 주인만** 넣는다는 조건을 더한 것. `exec_key_guard` 가 켜져 있을 때
/// 쓴다([`allow_add_sql`]). 남의 「키 넣기」 줄을 내 목록에 넣으면 그 줄의 주인이 빼도 키가 지워지지 않는다.
pub const ALLOW_ADD_GUARDED_SQL: &str = allow_add!(
    pool_on_assigned_device!("$2::uuid"),
    concat!(super::exec_key_guard::add_owner_only!(), " and ")
);

/// [`ALLOW_ADD_GUARDED_SQL`] 의 「배정 ∪ 더한 기기」 꼴.
pub const ALLOW_ADD_GUARDED_WIDE_SQL: &str = allow_add!(
    pool_on_run_device!("$2::uuid"),
    concat!(super::exec_key_guard::add_owner_only!(), " and ")
);

/// X6a — 단계 고르기 판의 풀 줄 주인 조건: **줄의 주인**(`c.owner_account_id`).
macro_rules! tier_pool_owner {
    () => {
        "c.owner_account_id = $1::uuid"
    };
}

/// X6a — 넣기 문장의 단계 고르기 판 넷(주인 = 줄의 주인 · 기기 = 「있음」 줄). 바인드 같음.
pub const ALLOW_ADD_TIER_SQL: &str = allow_add!(
    pool_on_assigned_device_tier!("$2::uuid"),
    "",
    tier_pool_owner!()
);
pub const ALLOW_ADD_TIER_WIDE_SQL: &str =
    allow_add!(pool_on_run_device_tier!("$2::uuid"), "", tier_pool_owner!());
pub const ALLOW_ADD_TIER_GUARDED_SQL: &str = allow_add!(
    pool_on_assigned_device_tier!("$2::uuid"),
    concat!(super::exec_key_guard::add_owner_only!(), " and "),
    tier_pool_owner!()
);
pub const ALLOW_ADD_TIER_GUARDED_WIDE_SQL: &str = allow_add!(
    pool_on_run_device_tier!("$2::uuid"),
    concat!(super::exec_key_guard::add_owner_only!(), " and "),
    tier_pool_owner!()
);

/// 도는 기기를 줄에서 정할 때의 넣기 — 풀의 기기 조건만 [`pool_on_owner_device`] 이고, 에이전트 주인·줄 주인 조건은 그대로다.
pub const ALLOW_ADD_LINES_SQL: &str =
    allow_add!(pool_on_owner_device!("$2::uuid"), "", tier_pool_owner!());
pub const ALLOW_ADD_LINES_GUARDED_SQL: &str = allow_add!(
    pool_on_owner_device!("$2::uuid"),
    concat!(super::exec_key_guard::add_owner_only!(), " and "),
    tier_pool_owner!()
);

/// 지금 쓸 넣기 문장 — 바인드 순서는 열이 같다. `wide` = 풀 줄의 기기를 「배정 ∪ 더한 기기」로 본다 · `tier` = 단계 고르기 `on`.
/// 도는 기기를 줄에서 정하면 둘 다 보지 않는다(그 스위치는 둘이 켜져 있어야 켜진다).
pub fn allow_add_sql(wide: bool, tier: bool) -> &'static str {
    if super::run_device::on() {
        return if super::exec_key_guard::enabled() {
            ALLOW_ADD_LINES_GUARDED_SQL
        } else {
            ALLOW_ADD_LINES_SQL
        };
    }
    if tier {
        return match (super::exec_key_guard::enabled(), wide) {
            (true, true) => ALLOW_ADD_TIER_GUARDED_WIDE_SQL,
            (true, false) => ALLOW_ADD_TIER_GUARDED_SQL,
            (false, true) => ALLOW_ADD_TIER_WIDE_SQL,
            (false, false) => ALLOW_ADD_TIER_SQL,
        };
    }
    match (super::exec_key_guard::enabled(), wide) {
        (true, true) => ALLOW_ADD_GUARDED_WIDE_SQL,
        (true, false) => ALLOW_ADD_GUARDED_SQL,
        (false, true) => ALLOW_ADD_WIDE_SQL,
        (false, false) => ALLOW_ADD_SQL,
    }
}

/// 넣기가 거절된 까닭(글자 하나). 넣기 문장([`allow_add`])과 **같은 조각**으로 같은 순서로 묻고, 바인드도 같다.
/// 앞 조건이 먼저다: 에이전트 주인 → 줄 있음 → 줄 주인 → 풀의 기기. 그래서 `pool_not_on_device` 는 에이전트와 풀이 **둘 다**
/// 부른 사람 것일 때만 나온다. `other` = 이 넷이 아님(「키 넣기」 줄 주인 조건, 또는 그 사이 상태가 바뀜).
macro_rules! allow_add_refusal {
    ($device:expr, $owner:expr) => {
        concat!(
            "select case when not ",
            owns_agent!(),
            " then 'not_agent_owner' when c.id is null then 'no_credential' \
              when (c.kind = 'pool' or (c.kind = 'local' and c.operator_id is not null)) and not coalesce(",
            $owner,
            ", false) then 'not_credential_owner' \
              when c.kind = 'pool' and not ",
            $device,
            " then 'pool_not_on_device' else 'other' end \
           from (select $3::uuid as id) w left join exec_credential c on c.id = w.id"
        )
    };
}

/// 거절 까닭 문장 — [`allow_add_sql`] 과 같은 `wide`·`tier` 를 준다.
pub fn allow_add_refusal_sql(wide: bool, tier: bool) -> &'static str {
    if super::run_device::on() {
        return allow_add_refusal!(pool_on_owner_device!("$2::uuid"), tier_pool_owner!());
    }
    match (tier, wide) {
        (true, true) => {
            allow_add_refusal!(pool_on_run_device_tier!("$2::uuid"), tier_pool_owner!())
        }
        (true, false) => {
            allow_add_refusal!(
                pool_on_assigned_device_tier!("$2::uuid"),
                tier_pool_owner!()
            )
        }
        (false, true) => {
            allow_add_refusal!(pool_on_run_device!("$2::uuid"), first_device_owner!())
        }
        (false, false) => {
            allow_add_refusal!(pool_on_assigned_device!("$2::uuid"), first_device_owner!())
        }
    }
}

/// 거절된 넣기의 까닭을 읽어 서버 로그에 남기고 답할 오류를 고른다. 로그에는 까닭과 id 셋만 싣는다(이름·풀 이름·기기 없음).
/// 까닭을 못 읽으면 `Forbidden` 이다. 거절된 tx 안에서 부른다 — 부른 쪽이 그 tx 를 버린다.
pub(super) async fn allow_add_refused(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    wide: bool,
) -> ComboError {
    let reason = match sqlx::query_scalar::<_, String>(allow_add_refusal_sql(wide, tier_on()))
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_one(&mut *tx)
        .await
    {
        Ok(r) => r,
        Err(e) => format!("unknown({})", crate::db_trace::kind(&e)),
    };
    eprintln!(
        "exec credential: allow add refused reason={reason} agent={agent_id} credential={credential_id} actor={actor}"
    );
    if reason == "pool_not_on_device" {
        ComboError::PoolNotOnDevice
    } else {
        ComboError::Forbidden
    }
}

/// 넣기 앞 ① — 그 에이전트의 허용 목록 쓰기를 줄 세운다(tx 끝까지). 첫 넣기 둘이 겹쳐 기본 줄이 둘 서려는 틈을 막는다.
pub const ALLOW_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('exec-allow:' || $1::uuid::text, 0))";

/// 넣기 앞 ② — **한 번도 설정하지 않은** 에이전트(표지 없음·목록 빔)의 첫 넣기에는 로컬 줄을 맨 앞(0)에 먼저 넣는다.
/// 그때까지 로컬로 돌던 에이전트다 — 새 줄만 들어가면 로컬에 고정된 스레드가 `combo_not_allowed` 로 막힌다.
/// 넣으려는 줄이 거절되면 같은 tx 라 이 줄도 남지 않는다.
pub const ALLOW_SEED_LOCAL_SQL: &str = concat!(
    "insert into agent_exec_credential (agent_id, credential_id, added_by, position) \
         select $2::uuid, c.id, $1::uuid, 0 from exec_credential c \
          where c.kind = 'local' and c.operator_id is null \
            and not exists (select 1 from agent_exec_credential_set s where s.agent_id = $2::uuid) \
            and not exists (select 1 from agent_exec_credential p where p.agent_id = $2::uuid) and ",
    owns_agent!(),
    " on conflict (agent_id, credential_id) do nothing"
);

/// 넣기·빼기 뒤 — 기본 줄이 없으면 **맨 앞 줄**을 기본으로 세운다(있으면 아무것도 안 한다). 고르기는 기본 표지를 읽는다 —
/// 표지 없이 줄만 들어가면 「설정함」인데 기본이 없어 새 스레드가 전부 막힌다. 순서는 [`ALLOW_LIST_SQL`] 과 같다.
pub const ALLOW_PROMOTE_SQL: &str = concat!(
    "update agent_exec_credential a set is_default = true \
      where a.agent_id = $2::uuid \
        and a.credential_id = (select f.credential_id from agent_exec_credential f \
                                where f.agent_id = $2::uuid \
                                order by f.position, f.added_at, f.credential_id limit 1) \
        and not exists (select 1 from agent_exec_credential d where d.agent_id = $2::uuid and d.is_default) and ",
    owns_agent!()
);

/// AG2 — **새로 만든 에이전트**에 로컬 줄(맨 앞·기본)과 「설정함」 표지를 같이 넣는다. 「미설정 = 로컬로 돈다」를 목록에
/// 적은 것이라 동작은 같다(migration 235 가 있던 에이전트를 같은 꼴로 옮긴다). `$1` 에이전트 · `$2` 만든 사람(= 소유자).
/// 로컬 줄이 없는 DB 에서는 한 줄도 안 들어간다 — 줄 없이 표지만 서면 막힘이 되므로 표지는 줄이 들어갔을 때만 선다.
pub const CREATE_SEED_SQL: &str = "with put as ( \
         insert into agent_exec_credential (agent_id, credential_id, is_default, added_by, position) \
         select $1::uuid, c.id, true, $2::uuid, 0 from exec_credential c where c.kind = 'local' and c.operator_id is null \
         on conflict do nothing returning agent_id \
       ) \
       insert into agent_exec_credential_set (agent_id, set_by) \
       select p.agent_id, $2::uuid from put p on conflict (agent_id) do nothing";

static CREATE_SEED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 만들 때 심기를 켠다 — `main.rs` 가 [`EXEC_CREDENTIAL_PRIVILEGES`] 를 다 본 뒤 부른다. 안 켜면 새 에이전트는 미설정으로 남는다
/// (그 갈래는 로컬로 돈다 — 같은 동작).
pub fn enable_create_seed() {
    CREATE_SEED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn create_seed_on() -> bool {
    CREATE_SEED.load(std::sync::atomic::Ordering::Relaxed)
}

/// 새 에이전트에 로컬 줄 + 표지를 **만드는 tx 안에서** 넣는다([`CREATE_SEED_SQL`]). 꺼져 있으면 아무것도 안 한다.
pub async fn seed_created(
    tx: &mut sqlx::PgConnection,
    agent_id: &str,
    owner_id: &str,
) -> Result<(), sqlx::Error> {
    if !create_seed_on() {
        return Ok(());
    }
    seed_created_in(tx, agent_id, owner_id).await
}

/// [`seed_created`] 의 문장만 — 스위치를 보지 않는다(시험이 쓴다).
pub async fn seed_created_in(
    tx: &mut sqlx::PgConnection,
    agent_id: &str,
    owner_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(CREATE_SEED_SQL)
        .bind(agent_id)
        .bind(owner_id)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

pub const ALLOW_REMOVE_SQL: &str = concat!(
    "delete from agent_exec_credential where agent_id = $2::uuid and credential_id = $3::uuid and ",
    owns_agent!()
);

/// 그 자격 줄(`$1`)이 기본인 에이전트 — id 순(잠금 순서).
pub(super) const DEFAULT_OF_SQL: &str = "select agent_id::text from agent_exec_credential \
      where credential_id = $1::uuid and is_default order by agent_id::text";

/// 기본 정하기 ① — 지금 기본을 내린다. 새 기본(`$3`)이 허용 목록에 있을 때만.
pub const DEFAULT_CLEAR_SQL: &str = concat!(
    "update agent_exec_credential set is_default = false \
          where agent_id = $2::uuid and is_default and credential_id <> $3::uuid and ",
    owns_agent!(),
    " and exists (select 1 from agent_exec_credential t \
                   where t.agent_id = $2::uuid and t.credential_id = $3::uuid)"
);

/// 기본 정하기 ② — 허용 목록에 있는 줄만 기본이 된다.
pub const DEFAULT_SET_SQL: &str = concat!(
    "update agent_exec_credential set is_default = true \
          where agent_id = $2::uuid and credential_id = $3::uuid and ",
    owns_agent!()
);

/// 기본 정하기 ③ — 새 기본 줄(`$3`)을 목록 맨 앞으로 옮기고 나머지는 지금 순서 그대로 0 부터 다시 매긴다.
/// 맨 앞 줄이 기본 자격이라는 약속을 두 칸(`is_default`·`position`)이 같이 지킨다.
pub const DEFAULT_FRONT_SQL: &str = concat!(
    "update agent_exec_credential a set position = r.n \
       from (select credential_id, (row_number() over (order by (credential_id = $3::uuid) desc, \
                    position, is_default desc, added_at, credential_id) - 1)::integer as n \
               from agent_exec_credential where agent_id = $2::uuid) r \
      where a.agent_id = $2::uuid and a.credential_id = r.credential_id and ",
    owns_agent!()
);

/// 순서 바꾸기 ① — 그 에이전트의 허용 줄을 잠그고 id 를 읽는다. 소유자가 아니면 한 줄도 안 나온다.
pub const ORDER_LOCK_SQL: &str = concat!(
    "select a.credential_id::text from agent_exec_credential a where a.agent_id = $2::uuid and ",
    owns_agent!(),
    " order by a.credential_id for update"
);

/// 순서 바꾸기 ② — 맨 앞이 아닌 줄의 기본 표시를 먼저 내린다(에이전트당 기본은 많아야 하나라, 한 문장으로 바꾸면
/// 줄을 고치는 순서에 따라 유일 색인에 걸린다). `$3` = 새 순서의 id 배열.
pub const ORDER_CLEAR_SQL: &str = concat!(
    "update agent_exec_credential set is_default = false \
      where agent_id = $2::uuid and is_default and credential_id <> ($3::text[])[1]::uuid and ",
    owns_agent!()
);

/// 순서 바꾸기 ③ — 배열 자리대로 `position` 을 0 부터 적고 맨 앞 줄을 기본으로 한다.
pub const ORDER_SET_SQL: &str = concat!(
    "update agent_exec_credential a set position = (o.ord - 1)::integer, is_default = (o.ord = 1) \
       from unnest($3::text[]) with ordinality as o(id, ord) \
      where a.agent_id = $2::uuid and a.credential_id = o.id::uuid and ",
    owns_agent!()
);

/// 한 번에 순서를 바꿀 수 있는 줄 수 — 허용 목록이 이보다 길면 순서 바꾸기는 거절된다.
pub const ORDER_MAX: usize = 64;

/// 순서 바꾸기 본문 `{ "credentialIds": [uuid, …] }` — 1~[`ORDER_MAX`]개, 겹침 없음. 다른 칸은 받지 않는다.
pub fn parse_order(body: &Value) -> Result<Vec<String>, ComboError> {
    const F: &str = "credentialIds";
    let obj = body.as_object().ok_or(ComboError::Invalid(F))?;
    if obj.keys().any(|k| k != F) {
        return Err(ComboError::Invalid("body"));
    }
    let arr = obj
        .get(F)
        .and_then(Value::as_array)
        .ok_or(ComboError::Invalid(F))?;
    if arr.is_empty() || arr.len() > ORDER_MAX {
        return Err(ComboError::Invalid(F));
    }
    let mut ids: Vec<String> = Vec::with_capacity(arr.len());
    for v in arr {
        let id = v.as_str().ok_or(ComboError::Invalid(F))?;
        uuid(id, F)?;
        let id = id.to_ascii_lowercase();
        if ids.contains(&id) {
            return Err(ComboError::Invalid(F));
        }
        ids.push(id);
    }
    Ok(ids)
}

// ---------------------------------------------------------------------------------------------
// 읽기·쓰기
// ---------------------------------------------------------------------------------------------

fn rows(text: &str) -> Vec<Value> {
    serde_json::from_str(text).unwrap_or_default()
}

/// 자격 줄 목록 — 사람이면 누구나 읽는다(허용 목록을 고르려면 봐야 한다). 풀 이름은 볼 수 있는 사람에게만 실린다.
pub async fn list_credentials(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
) -> Result<Vec<Value>, ComboError> {
    let viewer = human(account, auth)?;
    let text: String = sqlx::query_scalar(credential_list_sql(tier_on()))
        .bind(viewer)
        .bind(can_manage(account, auth))
        .fetch_one(pool)
        .await?;
    Ok(rows(&text))
}

/// 자격 줄 만들기. 가리키는 키 연결·오퍼레이터가 쓰는 사람 것이 아니면(또는 없으면) `Forbidden` — 둘을 구분해 알려 주지 않는다.
pub async fn create_credential(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    input: &CredentialInput,
) -> Result<String, ComboError> {
    let actor = human(account, auth)?;
    let q = match input {
        CredentialInput::Key {
            name,
            key_link_id,
            harnesses,
        } => {
            if !can_manage(account, auth) {
                return Err(ComboError::Forbidden);
            }
            sqlx::query_scalar::<_, String>(KEY_INSERT_SQL)
                .bind(actor)
                .bind(name)
                .bind(key_link_id)
                .bind(harnesses)
        }
        CredentialInput::Pool {
            name,
            operator_id,
            harness,
            pool_name,
        } => sqlx::query_scalar::<_, String>(POOL_INSERT_SQL)
            .bind(actor)
            .bind(name)
            .bind(operator_id)
            .bind(harness)
            .bind(pool_name),
    };
    q.fetch_optional(pool).await?.ok_or(ComboError::Forbidden)
}

/// 자격 줄 지우기. 줄이 없으면 `NotFound`, 있는데 못 지우면(남의 것·`local`) `Forbidden`.
pub async fn delete_credential(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    id: &str,
) -> Result<(), ComboError> {
    let actor = human(account, auth)?;
    uuid(id, "id")?;
    let mut tx = pool.begin().await?;
    // 줄이 지워지면 허용 줄도 같이 지워진다(cascade) — 이 줄이 기본이던 에이전트는 남은 맨 앞 줄을 기본으로 세운다.
    let agents: Vec<String> = sqlx::query_scalar(DEFAULT_OF_SQL)
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    for a in &agents {
        sqlx::query(ALLOW_LOCK_SQL)
            .bind(a)
            .execute(&mut *tx)
            .await?;
    }
    let n = sqlx::query(if tier_on() {
        CREDENTIAL_DELETE_TIER_SQL
    } else {
        CREDENTIAL_DELETE_SQL
    })
    .bind(actor)
    .bind(id)
    .bind(can_manage(account, auth))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n > 0 {
        for a in &agents {
            sqlx::query(super::device_allow::REMOVE_PROMOTE_SQL)
                .bind(a)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        return Ok(());
    }
    tx.rollback().await?;
    let exists: bool = sqlx::query_scalar(CREDENTIAL_EXISTS_SQL)
        .bind(id)
        .fetch_one(pool)
        .await?;
    Err(if exists {
        ComboError::Forbidden
    } else {
        ComboError::NotFound
    })
}

/// 이름 바꾸기 본문 `{ "name": … }` — 만들 때와 같은 이름 규칙(64자, 제어 문자 없음). 다른 칸은 받지 않는다.
pub fn parse_rename(body: &Value) -> Result<String, ComboError> {
    let obj = body.as_object().ok_or(ComboError::Invalid("name"))?;
    if let Some(k) = obj.keys().find(|k| k.as_str() != "name") {
        return Err(ComboError::Invalid(if k == "poolName" {
            "poolName"
        } else {
            "body"
        }));
    }
    obj.get("name")
        .and_then(Value::as_str)
        .and_then(|n| label(n, 64))
        .ok_or(ComboError::Invalid("name"))
}

/// 풀 줄 이름 바꾸기. 줄이 없으면 `NotFound`, 있는데 못 바꾸면(남의 기기·키·로컬 줄) `Forbidden`, 이름이 겹치면 `Conflict`.
pub async fn rename_credential(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    id: &str,
    name: &str,
) -> Result<(), ComboError> {
    let actor = human(account, auth)?;
    uuid(id, "id")?;
    let done: Option<String> = sqlx::query_scalar(if tier_on() {
        CREDENTIAL_RENAME_TIER_SQL
    } else {
        CREDENTIAL_RENAME_SQL
    })
    .bind(actor)
    .bind(id)
    .bind(name)
    .fetch_optional(pool)
    .await?;
    if done.is_some() {
        return Ok(());
    }
    let exists: bool = sqlx::query_scalar(CREDENTIAL_EXISTS_SQL)
        .bind(id)
        .fetch_one(pool)
        .await?;
    Err(if exists {
        ComboError::Forbidden
    } else {
        ComboError::NotFound
    })
}

/// 한 에이전트의 허용 목록과 「설정함」 표지 — 사람만.
pub async fn list_allowed(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
) -> Result<(bool, Vec<Value>), ComboError> {
    let viewer = human(account, auth)?;
    uuid(agent_id, "agentId")?;
    let configured: bool = sqlx::query_scalar(ALLOW_MARKED_SQL)
        .bind(agent_id)
        .fetch_one(pool)
        .await?;
    let sql = if line_harness_on() {
        allow_list_line_sql(wide_devices())
    } else {
        allow_list_sql(wide_devices(), tier_on())
    };
    let text: String = sqlx::query_scalar(sql)
        .bind(viewer)
        .bind(can_manage(account, auth))
        .bind(agent_id)
        .fetch_one(pool)
        .await?;
    Ok((configured, rows(&text)))
}

fn allow_ids(agent_id: &str, credential_id: &str) -> Result<(), ComboError> {
    uuid(agent_id, "agentId")?;
    uuid(credential_id, "credentialId")
}

/// 허용 목록에 넣기(있으면 그대로) + 「설정함」 표지. 에이전트 소유자가 아니거나 자격 줄이 없거나, 풀 줄인데 그 오퍼레이터의
/// 주인이 아니면 `Forbidden` — 그때는 표지도 서지 않는다. 에이전트도 풀도 내 것인데 풀이 그 에이전트의 기기에 없을 때만
/// `PoolNotOnDevice` 다. 거절의 까닭은 서버 로그에 남는다([`allow_add_refused`]).
///
/// 「키 넣기」로 만든 줄이 목록에 새로 들면 그 비밀의 부여도 같은 tx 에서 세운다([`allow_add_in_harness`]).
///
/// 넣은 뒤에는 언제나 기본 줄이 하나 있다: 한 번도 설정하지 않은 에이전트의 첫 넣기는 로컬 줄을 맨 앞에 같이 넣고
/// ([`ALLOW_SEED_LOCAL_SQL`]), 기본이 없으면 맨 앞 줄이 기본이 된다([`ALLOW_PROMOTE_SQL`]). 네 문장은 한 tx 다.
pub async fn allow_add(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
) -> Result<(), ComboError> {
    allow_add_wide(pool, account, auth, agent_id, credential_id, wide_devices()).await
}

/// [`allow_add`] — `wide` 를 직접 준다(시험·기기 더하기가 쓴다).
pub async fn allow_add_wide(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
    wide: bool,
) -> Result<(), ComboError> {
    allow_add_wide_harness(pool, account, auth, agent_id, credential_id, wide)
        .await
        .map(|_| ())
}

/// H1 — [`allow_add`] 와 같고, 그 줄의 하네스가 에이전트 하네스 집합에 **새로** 들어갔으면 그 이름을 돌려준다(D3).
/// 그때 migration 247 트리거가 같은 tx 에서 집합에 넣고 비밀 부여를 정지했다 — 부른 쪽은 감사를 남긴다. 키 부여를 세웠는지도 돌려준다.
pub async fn allow_add_harness(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
) -> Result<Added, ComboError> {
    allow_add_wide_harness(pool, account, auth, agent_id, credential_id, wide_devices()).await
}

async fn allow_add_wide_harness(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
    wide: bool,
) -> Result<Added, ComboError> {
    let actor = human(account, auth)?;
    allow_ids(agent_id, credential_id)?;
    let mut tx = pool.begin().await?;
    let grant = super::exec_key_central::key_grant(account, auth);
    let by = (
        actor,
        super::shared_instructions::human_session(account, auth),
    );
    match allow_add_in_harness(&mut tx, actor, agent_id, credential_id, wide, grant, by).await? {
        Ok(added) => {
            tx.commit().await?;
            Ok(added)
        }
        Err(AddRefused::Line) => {
            Err(allow_add_refused(&mut tx, actor, agent_id, credential_id, wide).await)
        }
        Err(AddRefused::KeyDenied) => Err(ComboError::Forbidden),
        Err(AddRefused::KeyGateOff) => Err(ComboError::DeviceGateOff),
        Err(AddRefused::GrantSuspended) => Err(ComboError::GrantSuspended),
    }
}

/// 넣은 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// 새로 집합에 든 하네스.
    pub new_harness: Option<String>,
    /// 새 하네스인지 읽지 못했다 — 정지는 트리거가 했을 수 있으니 기록은 남긴다([`suspended_detail`]).
    pub harness_unknown: bool,
    /// 「키 넣기」 줄이 새로 들어 그 비밀의 부여도 세웠다.
    pub key_granted: bool,
    /// 기기를 더하며 그 기기를 키 줄의 쓸 기기에도 새로 적었다([`super::device_allow`] 만 채운다).
    pub key_device_added: bool,
    /// 새 하네스가 들어 트리거가 멈춘 비밀 허락의 id(정지 알림이 켜져 있을 때만).
    pub stopped: Vec<String>,
}

/// 넣기가 거절된 갈래 — 부른 쪽은 **tx 를 버려야 한다**(줄·심은 로컬 줄이 남지 않게).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddRefused {
    /// 넣기 문장의 조건(에이전트 주인·줄 있음·풀 줄 조건).
    Line,
    /// 「키 넣기」 줄인데 비밀 주인이 아니거나 로그인 세션이 아니다.
    KeyDenied,
    /// 「키 넣기」 줄인데 부여를 세울 수 없는 서버 상태다.
    KeyGateOff,
    /// 「키 넣기」 줄인데 그 비밀의 부여가 멈춰 있다 — 다시 승인이 먼저다.
    GrantSuspended,
}

/// H1 — 넣으려는 줄의 하네스가 집합에 없으면 그 이름(migration 247 `agent_exec_line_new_harness`). 세이브포인트 안에서 묻는다 —
/// 함수가 없거나(247 앞) 실행 권한이 없어 답을 못 들어도 넣기는 그대로 갈 수 있다(집합 맞춤·정지는 트리거가 한다). 그때는 `Err` 다 —
/// 「새 하네스 아님」과 가려, 멈춤을 정하는 쪽이 새 하네스로 볼 수 있게 한다.
pub const LINE_NEW_HARNESS_SQL: &str = "select agent_exec_line_new_harness($1::uuid, $2::uuid)";

pub(crate) async fn line_new_harness(
    tx: &mut sqlx::PgConnection,
    agent_id: &str,
    credential_id: &str,
) -> sqlx::Result<Option<String>> {
    use sqlx::Connection;
    let mut sp = tx.begin().await?;
    match sqlx::query_scalar::<_, Option<String>>(LINE_NEW_HARNESS_SQL)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_one(&mut *sp)
        .await
    {
        Ok(v) => {
            sp.commit().await?;
            Ok(v)
        }
        Err(e) => {
            let _ = sp.rollback().await;
            eprintln!("new harness check: {}", crate::db_trace::kind(&e));
            Err(e)
        }
    }
}

/// 줄을 넣은 뒤 남길 정지 기록(`secret.grant.suspended`)의 칸. 새 하네스가 없으면 `None` 이다. 읽지 못했으면(`unknown`) 「새 하네스인지
/// 모름」으로 남긴다 — 다시 승인은 이 기록으로 본 뒤에 바뀌었는지를 본다.
pub(crate) fn suspended_detail(
    new_harness: Option<&str>,
    unknown: bool,
    credential_id: &str,
) -> Option<serde_json::Value> {
    let mut detail = serde_json::json!({ "reason": super::agent_harness::SUSPEND_REASON,
        "fields": ["harnesses"], "credentialId": credential_id });
    match new_harness {
        Some(h) => detail["added"] = serde_json::json!([h]),
        None if unknown => detail["harnessUnknown"] = true.into(),
        None => return None,
    }
    Some(detail)
}

/// 넣기의 문장들을 **부른 쪽 tx 안에서** 돈다 — 목록 잠금 → 정의 잠금 → 줄 잠금 → 로컬 심기 → 넣기 → 기본 세우기 → 표지.
/// `false` 면 넣기가 거절된 것이다([`AddRefused`]) — 부른 쪽은 **tx 를 버려야 한다**. 키 부여는 세우지 않는다(「키 넣기」 줄은 거절).
/// `actor` 가 사람이 직접 선 요청인지는 부른 쪽이 본다.
pub async fn allow_add_in(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    wide: bool,
) -> Result<bool, sqlx::Error> {
    let grant = super::exec_key_central::KeyGrant::Denied;
    Ok(allow_add_in_harness(
        tx,
        actor,
        agent_id,
        credential_id,
        wide,
        grant,
        (actor, false),
    )
    .await?
    .is_ok())
}

/// [`allow_add_in`] 과 같고, 「키 넣기」로 만든 줄이 **새로** 들면 그 비밀의 부여를 같은 tx 에서 세운다. 부여를 세울 수 없으면
/// (`grant`, 비밀 주인이 아님, 멈춰 있던 부여) 줄도 거절한다 — 부여 없는 줄은 목록에만 있고 쓰이지 못한다. 이미 목록에 있던 줄은 부여를 건드리지
/// 않는다(거두었거나 멈춘 부여를 되살리지 않는다).
///
/// 새 하네스가 들면 정의가 바뀐 것과 같다 — 켠 MCP 도구를 [`halt`](super::mcp_login_hand::halt) 에 맡긴다. 새 하네스인지 모르면 든 것으로 본다. `by` 는 바꾸는 이와
/// 그 요청이 사람의 로그인 세션인지다.
pub async fn allow_add_in_harness(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    agent_id: &str,
    credential_id: &str,
    wide: bool,
    grant: super::exec_key_central::KeyGrant,
    by: (&str, bool),
) -> Result<Result<Added, AddRefused>, sqlx::Error> {
    use super::exec_key_central::{ENTERED_LINE_SQL, KeyGrant, grant_in};
    use super::grant_keep;
    sqlx::query(ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    grant_keep::lock(&mut *tx, agent_id).await?;
    sqlx::query(super::exec_key_remove::CREDENTIAL_LOCK_SQL)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?;
    // 새로 들 「키 넣기」 줄만 — (비밀 id, 내 비밀인가).
    let key: Option<(String, bool)> = sqlx::query_as::<_, (String, bool, bool)>(ENTERED_LINE_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .and_then(|(secret, mine, listed)| (!listed).then_some((secret, mine)));
    // 줄을 넣기 앞에 본다 — 새 하네스가 들면 트리거가 산 부여까지 멈춘다.
    let paused = match &key {
        Some((secret, true)) if grant == KeyGrant::Allowed => {
            grant_keep::paused(&mut *tx, secret, agent_id).await?
        }
        _ => false,
    };
    sqlx::query(ALLOW_SEED_LOCAL_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let asked = line_new_harness(&mut *tx, agent_id, credential_id).await;
    let halts = !matches!(asked, Ok(None));
    let harness_unknown = asked.is_err();
    let new_harness = asked.ok().flatten();
    let hit = sqlx::query_scalar::<_, i32>(allow_add_sql(wide, tier_on()))
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .fetch_optional(&mut *tx)
        .await?;
    if hit.is_none() {
        return Ok(Err(AddRefused::Line));
    }
    if let Some((secret_id, mine)) = &key {
        match grant {
            _ if !mine => return Ok(Err(AddRefused::KeyDenied)),
            KeyGrant::Denied => return Ok(Err(AddRefused::KeyDenied)),
            KeyGrant::GateOff => return Ok(Err(AddRefused::KeyGateOff)),
            KeyGrant::Allowed => {
                if paused || !grant_in(&mut *tx, actor, agent_id, secret_id).await? {
                    return Ok(Err(AddRefused::GrantSuspended));
                }
            }
        }
    }
    sqlx::query(ALLOW_PROMOTE_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(ALLOW_MARK_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    if halts {
        super::mcp_login_hand::halt(&mut *tx, agent_id, by.0, by.1).await?;
    }
    let reason = super::agent_harness::SUSPEND_REASON;
    let stopped = super::grant_pause::stopped_in(&mut *tx, agent_id, reason).await;
    Ok(Ok(Added {
        new_harness,
        harness_unknown,
        key_granted: key.is_some(),
        key_device_added: false,
        stopped,
    }))
}

/// 허용 목록에서 빼기. 없던 줄이거나 소유자가 아니면 `Forbidden`. 표지는 건드리지 않는다 — 다 빼면 막힌 상태가 된다.
/// 기본 줄을 뺐으면 남은 맨 앞 줄이 기본이 된다([`ALLOW_PROMOTE_SQL`]).
/// 「키 넣기」로 만든 줄이 어느 목록에도 안 남으면 줄·연결·비밀을 같이 지운다([`allow_remove_drop`]).
pub async fn allow_remove(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
) -> Result<(), ComboError> {
    allow_remove_drop(pool, account, auth, agent_id, credential_id)
        .await
        .map(|_| ())
}

/// [`allow_remove`] 와 같고, 그 줄의 키(비밀)까지 지웠으면 `true` 를 돌려준다.
pub async fn allow_remove_drop(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
) -> Result<bool, ComboError> {
    allow_remove_full(pool, account, auth, agent_id, credential_id)
        .await
        .map(|r| r.key_deleted)
}

/// 뺀 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removed {
    /// 어느 목록에도 안 남아 키(비밀)까지 지웠다.
    pub key_deleted: bool,
    /// 그 에이전트가 받은 그 키의 부여를 거두었다.
    pub grant_revoked: bool,
}

/// 허용 목록에서 빼기의 본체 — 목록 잠금 → 줄 잠금 → 빼기 → 기본 세우기 → 그 에이전트의 부여 거두기 → 지우기가 한 tx 다.
pub async fn allow_remove_full(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
) -> Result<Removed, ComboError> {
    let actor = human(account, auth)?;
    allow_ids(agent_id, credential_id)?;
    let mut tx = pool.begin().await?;
    // 비밀이나 그 부여까지 지울 수 있을 때만 — 에이전트 지우기와 같은 순서(허용 잠금 → 목록 잠금)로 잡는다.
    if super::exec_key_remove::enabled() || super::exec_key_central::enabled() {
        super::use_grant_revoke::lock(&mut tx).await?;
    }
    sqlx::query(ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(super::exec_key_remove::CREDENTIAL_LOCK_SQL)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?;
    let n = sqlx::query(ALLOW_REMOVE_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ComboError::Forbidden);
    }
    sqlx::query(ALLOW_PROMOTE_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let grant_revoked =
        super::exec_key_central::revoke_unlisted(&mut tx, actor, agent_id, credential_id).await?;
    let key_deleted = super::exec_key_remove::drop_if_orphan(&mut tx, actor, credential_id).await?;
    tx.commit().await?;
    Ok(Removed {
        key_deleted,
        grant_revoked,
    })
}

/// 기본 자격 정하기 — 허용 목록에 있는 줄만. 두 문장은 한 트랜잭션이다(에이전트당 기본은 많아야 하나).
pub async fn set_default(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    credential_id: &str,
) -> Result<(), ComboError> {
    let actor = human(account, auth)?;
    allow_ids(agent_id, credential_id)?;
    let mut tx = pool.begin().await?;
    sqlx::query(ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(DEFAULT_CLEAR_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?;
    let n = sqlx::query(DEFAULT_SET_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ComboError::Forbidden);
    }
    sqlx::query(DEFAULT_FRONT_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(credential_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// 허용 목록의 순서를 통째로 바꾼다 — 맨 앞 줄이 기본 자격이 된다. 에이전트 소유자인 사람만.
/// `ids` 는 **지금 허용 목록의 줄 전부**여야 한다(빠지거나 목록에 없는 줄이 있으면 `Invalid` — 그 사이 목록이 바뀐 것이다).
/// 소유자가 아니거나 목록이 비었으면 `Forbidden`. 줄을 더하거나 빼지 않는다.
pub async fn set_order(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    ids: &[String],
) -> Result<(), ComboError> {
    let actor = human(account, auth)?;
    uuid(agent_id, "agentId")?;
    let mut tx = pool.begin().await?;
    sqlx::query(ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let have: Vec<String> = sqlx::query_scalar(ORDER_LOCK_SQL)
        .bind(actor)
        .bind(agent_id)
        .fetch_all(&mut *tx)
        .await?;
    if have.is_empty() {
        return Err(ComboError::Forbidden);
    }
    let mut want = ids.to_vec();
    want.sort();
    if want != have {
        return Err(ComboError::Invalid("credentialIds"));
    }
    sqlx::query(ORDER_CLEAR_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(ids)
        .execute(&mut *tx)
        .await?;
    sqlx::query(ORDER_SET_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(ids)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// X7 — 단계(tier) 쓰기 (설계 최종판 harkroom://message/2974cf31-a1ec-4d62-8600-86c05c3a9fe2 X7 줄, security 지점 2)
// ---------------------------------------------------------------------------------------------
//
// 문은 허용 줄 쓰기와 같다: 사람 세션만 · 그 에이전트의 소유자(`owns_agent!`)만 — **관리자에게 열지 않는다** ·
// 목록 잠금(`ALLOW_LOCK_SQL`) 안에서 단계와 함께 `position`·`is_default` 를 다시 적는다(목록 순서 = 단계 순서, 맨 앞 = 기본).
// 그래서 스위치를 다시 끄더라도 옛 고르기(목록 순서·기본)가 사람이 정한 단계와 어긋나지 않는다. 감사는 길(route)이 남긴다.
// 단계 고르기(`HARKROOM_CRED_TIER=on`)가 켜졌을 때만 길이 받는다 — 꺼져 있으면 아무것도 쓰지 않는다(지금 그대로).

/// 단계 값의 범위 — 238 의 check(1~100)와 같다. 100 은 「단계를 모르는 옛 판이 넣은 줄」의 기본값(맨 뒤)이다.
pub const TIER_MIN: i16 = 1;
pub const TIER_MAX: i16 = 100;

/// 한 에이전트 허용 줄의 단계 — `[{credentialId, tier}]`. 그 에이전트의 소유자 또는 관리자(`$3` = can_manage)만 읽는다 —
/// `/lines` 의 `STATUS_SQL` 과 같은 문이다. 조건이 안 맞으면(에이전트가 없을 때도) NULL → 길이 403 으로 바꾼다.
pub const TIER_LIST_SQL: &str = "select case when exists (select 1 from agent_config g \
         where g.account_id = $1::uuid and ($3::boolean or g.owner_account_id = $2::uuid)) then \
       (select coalesce(json_agg(json_build_object('credentialId', a.credential_id::text, 'tier', a.tier) \
         order by a.tier, a.position, a.credential_id), '[]'::json)::text \
       from agent_exec_credential a where a.agent_id = $1::uuid) end";

/// 단계 쓰기 ① — 배열 자리끼리 짝지어 단계를 적는다. `$3` id 배열 · `$4` 단계 배열(같은 길이).
pub const TIER_SET_SQL: &str = concat!(
    "update agent_exec_credential a set tier = t.tier \
       from unnest($3::text[], $4::smallint[]) as t(id, tier) \
      where a.agent_id = $2::uuid and a.credential_id = t.id::uuid and ",
    owns_agent!()
);

/// 단계 쓰기 ② — 새 목록 순서: 단계 → 지금 순서 → 기본 먼저 → 넣은 때 → id. 이 순서로 [`ORDER_CLEAR_SQL`]·[`ORDER_SET_SQL`] 을
/// 다시 돌려 `position` 을 0 부터 적고 맨 앞 줄을 기본으로 한다(238 옮기기 D6 와 같은 정렬 키).
pub const TIER_ORDER_SQL: &str = concat!(
    "select coalesce(array_agg(a.credential_id::text \
              order by a.tier, a.position, a.is_default desc, a.added_at, a.credential_id), '{}') \
       from agent_exec_credential a where a.agent_id = $2::uuid and ",
    owns_agent!()
);

/// 단계 쓰기 본문 `{ "tiers": [{ "credentialId": uuid, "tier": 1~100 }, …] }` — 1~[`ORDER_MAX`]개, id 겹침 없음.
/// 다른 칸은 받지 않는다. 돌려주는 것은 (id 배열, 단계 배열) — 같은 자리끼리 짝이다.
pub fn parse_tiers(body: &Value) -> Result<(Vec<String>, Vec<i16>), ComboError> {
    const F: &str = "tiers";
    let obj = body.as_object().ok_or(ComboError::Invalid(F))?;
    if obj.keys().any(|k| k != F) {
        return Err(ComboError::Invalid("body"));
    }
    let arr = obj
        .get(F)
        .and_then(Value::as_array)
        .ok_or(ComboError::Invalid(F))?;
    if arr.is_empty() || arr.len() > ORDER_MAX {
        return Err(ComboError::Invalid(F));
    }
    let mut ids: Vec<String> = Vec::with_capacity(arr.len());
    let mut tiers: Vec<i16> = Vec::with_capacity(arr.len());
    for v in arr {
        let o = v.as_object().ok_or(ComboError::Invalid(F))?;
        if o.keys().any(|k| k != "credentialId" && k != "tier") {
            return Err(ComboError::Invalid(F));
        }
        let id = o
            .get("credentialId")
            .and_then(Value::as_str)
            .ok_or(ComboError::Invalid("credentialId"))?;
        uuid(id, "credentialId")?;
        let id = id.to_ascii_lowercase();
        if ids.contains(&id) {
            return Err(ComboError::Invalid("credentialId"));
        }
        let tier = o
            .get("tier")
            .and_then(Value::as_i64)
            .filter(|t| (i64::from(TIER_MIN)..=i64::from(TIER_MAX)).contains(t))
            .ok_or(ComboError::Invalid("tier"))?;
        ids.push(id);
        tiers.push(tier as i16);
    }
    Ok((ids, tiers))
}

// ---------------------------------------------------------------------------------------------
// P3(s46) — 단계 그룹 쓰기 (s43 계획 harkroom://message/2b653f0b-80eb-4bf0-bb38-611fe8790343 · v3 5deacf38, D1·D2·D7)
// ---------------------------------------------------------------------------------------------
//
// 화면(P4)은 단계를 **그룹**으로 다룬다 — 위에서부터 Tier 1, 2, … 이고 그룹 안에는 풀·키·로컬을 섞어 넣는다. 그룹 안 순서는
// 없다(D1: 같은 단계 안은 점수로 고른다). 빈 그룹은 화면에만 있고 저장하면 빠진다(D2) — 남은 그룹을 1..n 으로 다시 매긴다.
// 쓰기는 X7 [`set_tiers`] 를 그대로 탄다(문·잠금·`position`/`is_default` 다시 적기·감사가 같다).

/// 단계 그룹 본문 `{ "groups": [[uuid, …], …] }` — 그룹 순서가 단계 순서다. 빈 그룹은 빼고 1..n 으로 매긴다(D2).
/// 줄은 모두 합쳐 1~[`ORDER_MAX`]개, id 겹침 없음. 돌려주는 것은 [`parse_tiers`] 와 같은 (id 배열, 단계 배열).
pub fn parse_groups(body: &Value) -> Result<(Vec<String>, Vec<i16>), ComboError> {
    const F: &str = "groups";
    let obj = body.as_object().ok_or(ComboError::Invalid(F))?;
    if obj.keys().any(|k| k != F) {
        return Err(ComboError::Invalid("body"));
    }
    let groups = obj
        .get(F)
        .and_then(Value::as_array)
        .ok_or(ComboError::Invalid(F))?;
    if groups.len() > ORDER_MAX {
        return Err(ComboError::Invalid(F));
    }
    let mut ids: Vec<String> = Vec::new();
    let mut tiers: Vec<i16> = Vec::new();
    let mut tier: i16 = 0;
    for g in groups {
        let arr = g.as_array().ok_or(ComboError::Invalid(F))?;
        if arr.is_empty() {
            continue;
        }
        tier += 1;
        for v in arr {
            let id = v.as_str().ok_or(ComboError::Invalid("credentialId"))?;
            uuid(id, "credentialId")?;
            let id = id.to_ascii_lowercase();
            if ids.contains(&id) {
                return Err(ComboError::Invalid("credentialId"));
            }
            ids.push(id);
            tiers.push(tier);
            if ids.len() > ORDER_MAX {
                return Err(ComboError::Invalid(F));
            }
        }
    }
    if ids.is_empty() {
        return Err(ComboError::Invalid(F));
    }
    Ok((ids, tiers))
}

/// 단계 목록(`[{credentialId, tier}]`, 단계 순) → 그룹(`[[id, …], …]`). 값이 띄엄띄엄이어도(1·2·100) 그룹은 붙여 센다.
pub fn groups_of(rows: &[Value]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut last: Option<i64> = None;
    for r in rows {
        let (Some(id), Some(t)) = (
            r.get("credentialId").and_then(Value::as_str),
            r.get("tier").and_then(Value::as_i64),
        ) else {
            continue;
        };
        if last != Some(t) {
            out.push(Vec::new());
            last = Some(t);
        }
        if let Some(g) = out.last_mut() {
            g.push(id.to_owned());
        }
    }
    out
}

/// D7 옮기기 — 에이전트마다 (단계, 자리, 기본, 넣은 때, id) 순으로 세워 같은 단계를 한 그룹으로 1..n 다시 매긴다.
/// 읽기만 하는 전/후 표(`scripts/cred-tier-renumber/dry-run.sql`)와 적용(`apply.sql`)이 같은 정렬 키다 —
/// 적용은 마이그레이션이 아니다(소유자 확인 뒤 사람이 돌린다).
pub const TIER_RENUMBER_DRY_RUN_SQL: &str =
    include_str!("../../scripts/cred-tier-renumber/dry-run.sql");
pub const TIER_RENUMBER_APPLY_SQL: &str =
    include_str!("../../scripts/cred-tier-renumber/apply.sql");

/// 한 에이전트 허용 줄의 단계 읽기 — 그 에이전트의 소유자이거나 관리자인 사람만(줄 상태 읽기와 같은 문, P4).
/// 남의 에이전트 단계 배치는 읽지 못한다 — 에이전트가 없거나 볼 수 없으면 `Forbidden` 이다(둘을 가르지 않는다).
/// 단계 고르기가 켜졌을 때만 길이 부른다(꺼져 있으면 `tier` 칸 GRANT 가 없을 수 있다).
pub async fn list_tiers(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
) -> Result<Vec<Value>, ComboError> {
    let viewer = human(account, auth)?;
    uuid(agent_id, "agentId")?;
    let text: Option<String> = sqlx::query_scalar(TIER_LIST_SQL)
        .bind(agent_id)
        .bind(viewer)
        .bind(can_manage(account, auth))
        .fetch_one(pool)
        .await?;
    text.map(|t| rows(&t)).ok_or(ComboError::Forbidden)
}

/// 단계를 통째로 쓴다 — 그 에이전트의 소유자인 사람만(관리자 아님). `ids` 는 **지금 허용 목록의 줄 전부**여야 한다
/// (빠지거나 목록에 없는 줄이 있으면 `Invalid` — 그 사이 목록이 바뀐 것이다). 소유자가 아니거나 목록이 비었으면 `Forbidden`.
/// 목록 잠금 → 줄 잠금 → 단계 → 순서·기본 다시 적기가 한 tx 다. 돌려주는 것은 새 목록 순서(id).
pub async fn set_tiers(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    ids: &[String],
    tiers: &[i16],
) -> Result<Vec<String>, ComboError> {
    let actor = human(account, auth)?;
    uuid(agent_id, "agentId")?;
    if ids.is_empty() || ids.len() != tiers.len() {
        return Err(ComboError::Invalid("tiers"));
    }
    let mut tx = pool.begin().await?;
    sqlx::query(ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let have: Vec<String> = sqlx::query_scalar(ORDER_LOCK_SQL)
        .bind(actor)
        .bind(agent_id)
        .fetch_all(&mut *tx)
        .await?;
    if have.is_empty() {
        return Err(ComboError::Forbidden);
    }
    let mut want = ids.to_vec();
    want.sort();
    if want != have {
        return Err(ComboError::Invalid("tiers"));
    }
    sqlx::query(TIER_SET_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(ids)
        .bind(tiers)
        .execute(&mut *tx)
        .await?;
    let order: Vec<String> = sqlx::query_scalar(TIER_ORDER_SQL)
        .bind(actor)
        .bind(agent_id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(ORDER_CLEAR_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(&order)
        .execute(&mut *tx)
        .await?;
    sqlx::query(ORDER_SET_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(&order)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn groups_body_renumbers_and_drops_empty_groups() {
        const ID2: &str = "00000000-0000-4000-8000-000000000002";
        const ID3: &str = "00000000-0000-4000-8000-000000000003";
        // 빈 그룹(가운데·맨 끝)은 빠지고 1..n 으로 다시 매긴다(D2).
        assert_eq!(
            parse_groups(&json!({ "groups": [[ID2, ID], [], [ID3], []] })).unwrap(),
            (
                vec![ID2.to_owned(), ID.to_owned(), ID3.to_owned()],
                vec![1, 1, 2]
            )
        );
        for (bad, field) in [
            (json!([[ID]]), "groups"),
            (json!({}), "groups"),
            (json!({ "groups": [] }), "groups"),
            (json!({ "groups": [[]] }), "groups"),
            (json!({ "groups": [ID] }), "groups"),
            (json!({ "groups": [[ID], [ID]] }), "credentialId"),
            (json!({ "groups": [["x"]] }), "credentialId"),
            (json!({ "groups": [[1]] }), "credentialId"),
            (json!({ "groups": [[ID]], "tiers": [] }), "body"),
        ] {
            assert!(
                matches!(parse_groups(&bad), Err(ComboError::Invalid(f)) if f == field),
                "{bad}"
            );
        }
    }

    #[test]
    fn groups_of_joins_runs_of_the_same_tier() {
        let rows = vec![
            json!({ "credentialId": "a", "tier": 1 }),
            json!({ "credentialId": "b", "tier": 1 }),
            json!({ "credentialId": "c", "tier": 2 }),
            json!({ "credentialId": "d", "tier": 100 }),
        ];
        assert_eq!(
            groups_of(&rows),
            vec![
                vec!["a".to_owned(), "b".to_owned()],
                vec!["c".to_owned()],
                vec!["d".to_owned()]
            ]
        );
        assert!(groups_of(&[]).is_empty());
    }

    #[test]
    fn renumber_scripts_read_or_write_only_the_allow_table() {
        let dry = TIER_RENUMBER_DRY_RUN_SQL.to_ascii_lowercase();
        for w in ["update ", "insert ", "delete ", "alter ", "drop "] {
            assert!(!dry.contains(w), "dry-run 은 읽기만: {w}");
        }
        let apply = TIER_RENUMBER_APPLY_SQL.to_ascii_lowercase();
        assert!(apply.contains("update agent_exec_credential"));
        assert!(!apply.contains("delete "));
        // 같은 정렬 키
        for sql in [&dry, &apply] {
            assert!(sql.contains("dense_rank() over (partition by a.agent_id order by a.tier)"));
            assert!(sql.contains(
                "order by a.tier, a.position, a.is_default desc, a.added_at, a.credential_id"
            ));
        }
    }

    #[test]
    fn order_body_is_a_full_list_of_distinct_ids() {
        const ID2: &str = "00000000-0000-4000-8000-000000000002";
        assert_eq!(
            parse_order(&json!({ "credentialIds": [ID2, ID] })).unwrap(),
            vec![ID2.to_owned(), ID.to_owned()]
        );
        for (bad, field) in [
            (json!([ID]), "credentialIds"),
            (json!({}), "credentialIds"),
            (json!({ "credentialIds": [] }), "credentialIds"),
            (json!({ "credentialIds": [ID, ID] }), "credentialIds"),
            (json!({ "credentialIds": [ID, "x"] }), "credentialIds"),
            (json!({ "credentialIds": [ID, 1] }), "credentialIds"),
            (json!({ "credentialIds": [ID], "isDefault": true }), "body"),
        ] {
            assert!(
                matches!(parse_order(&bad), Err(ComboError::Invalid(f)) if f == field),
                "{bad}"
            );
        }
        let many: Vec<String> = (0..=ORDER_MAX)
            .map(|i| format!("00000000-0000-4000-8000-{i:012}"))
            .collect();
        assert!(parse_order(&json!({ "credentialIds": many[..ORDER_MAX] })).is_ok());
        assert!(parse_order(&json!({ "credentialIds": many })).is_err());
    }

    #[test]
    fn tier_body_pairs_ids_with_tiers_in_range() {
        const ID2: &str = "00000000-0000-4000-8000-000000000002";
        let (ids, tiers) = parse_tiers(&json!({ "tiers": [
            { "credentialId": ID2, "tier": 2 },
            { "credentialId": ID, "tier": 1 },
        ] }))
        .unwrap();
        assert_eq!(ids, vec![ID2.to_owned(), ID.to_owned()]);
        assert_eq!(tiers, vec![2, 1]);
        // 같은 단계에 여러 줄 — D1(같은 단계 안은 점수로 나눠 씀).
        assert!(
            parse_tiers(&json!({ "tiers": [
            { "credentialId": ID, "tier": 1 }, { "credentialId": ID2, "tier": 1 }
        ] }))
            .is_ok()
        );
        // 끝값 — 238 check(1~100)와 같다.
        for t in [1, 100] {
            assert!(parse_tiers(&json!({ "tiers": [{ "credentialId": ID, "tier": t }] })).is_ok());
        }
        for (bad, field) in [
            (json!([]), "tiers"),
            (json!({}), "tiers"),
            (json!({ "tiers": [] }), "tiers"),
            (json!({ "tiers": [ID] }), "tiers"),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": 0 }] }),
                "tier",
            ),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": 101 }] }),
                "tier",
            ),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": 1.5 }] }),
                "tier",
            ),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": "1" }] }),
                "tier",
            ),
            (json!({ "tiers": [{ "credentialId": ID }] }), "tier"),
            (json!({ "tiers": [{ "tier": 1 }] }), "credentialId"),
            (
                json!({ "tiers": [{ "credentialId": "x", "tier": 1 }] }),
                "credentialId",
            ),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": 1 }, { "credentialId": ID, "tier": 2 }] }),
                "credentialId",
            ),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": 1, "position": 0 }] }),
                "tiers",
            ),
            (
                json!({ "tiers": [{ "credentialId": ID, "tier": 1 }], "isDefault": true }),
                "body",
            ),
        ] {
            assert!(
                matches!(parse_tiers(&bad), Err(ComboError::Invalid(f)) if f == field),
                "{bad}"
            );
        }
        let many: Vec<Value> = (0..=ORDER_MAX)
            .map(|i| json!({ "credentialId": format!("00000000-0000-4000-8000-{i:012}"), "tier": 1 }))
            .collect();
        assert!(parse_tiers(&json!({ "tiers": many[..ORDER_MAX] })).is_ok());
        assert!(parse_tiers(&json!({ "tiers": many })).is_err());
    }

    #[test]
    fn tier_statements_touch_only_the_owners_agent() {
        // security 지점 2 — 단계를 쓰는 문장은 「그 에이전트의 소유자」 조건을 달고, 관리자 표지(`can_manage`)를 받지 않는다.
        for sql in [TIER_SET_SQL, TIER_ORDER_SQL] {
            assert!(sql.contains("g.owner_account_id = $1::uuid"), "{sql}");
            assert!(sql.contains("agent_id = $2::uuid"), "{sql}");
            assert!(!sql.contains("$5"), "{sql}");
        }
        // 새 순서는 단계가 먼저, 그다음 지금 순서다(238 D6 와 같은 키).
        assert!(TIER_ORDER_SQL.contains(
            "order by a.tier, a.position, a.is_default desc, a.added_at, a.credential_id"
        ));
    }

    #[test]
    fn order_statements_touch_only_the_owners_agent() {
        // 순서를 고치는 문장은 모두 「그 에이전트의 소유자」 조건을 단다.
        for sql in [
            DEFAULT_FRONT_SQL,
            ORDER_LOCK_SQL,
            ORDER_CLEAR_SQL,
            ORDER_SET_SQL,
        ] {
            assert!(sql.contains("g.owner_account_id = $1::uuid"), "{sql}");
            assert!(sql.contains("agent_id = $2::uuid"), "{sql}");
        }
        // 넣는 줄은 맨 뒤에 선다.
        assert!(ALLOW_ADD_SQL.contains("max(p.position) + 1"));
        // K3 — 지킴 문장은 조건 하나만 더한 같은 문장이다(바인드 순서 같음).
        let extra = concat!(crate::core::exec_key_guard::add_owner_only!(), " and ");
        assert_eq!(ALLOW_ADD_GUARDED_SQL.replace(extra, ""), ALLOW_ADD_SQL);
        assert!(ALLOW_ADD_GUARDED_SQL.contains(crate::core::exec_key_guard::ADD_OWNER_ONLY));
        // AG4 — 「배정 ∪ 더한 기기」 꼴은 풀 줄의 기기 조건만 넓힌다. 기기 주인 조건·에이전트 주인 조건은 그대로다.
        let wide = " or exists (select 1 from agent_operator_allow alw where alw.agent_id = $2::uuid \
                    and alw.operator_id = c.operator_id))";
        for (w, narrow) in [
            (ALLOW_ADD_WIDE_SQL, ALLOW_ADD_SQL),
            (ALLOW_ADD_GUARDED_WIDE_SQL, ALLOW_ADD_GUARDED_SQL),
        ] {
            assert!(w.contains(wide), "{w}");
            assert!(w.contains("o.id = c.operator_id and o.owner_account_id = $1::uuid"));
            assert!(!narrow.contains("agent_operator_allow"));
            let assigned = "exists (select 1 from agent_assignment asg where asg.agent_id = $2::uuid \
                            and asg.operator_id = c.operator_id)";
            assert_eq!(w.replace(&format!("({assigned}{wide}"), assigned), narrow);
        }
        assert!(
            ALLOW_LIST_WIDE_SQL
                .contains("agent_operator_allow alw where alw.agent_id = a.agent_id")
        );
        assert!(!ALLOW_LIST_SQL.contains("agent_operator_allow"));
        assert!(!wide_devices());
    }

    /// 넣은 뒤에는 기본 줄이 있다 — 미설정 에이전트의 첫 넣기만 로컬 줄을 같이 넣고, 기본은 없을 때만 맨 앞 줄에 세운다.
    #[test]
    fn first_add_leaves_a_default() {
        let seed = ALLOW_SEED_LOCAL_SQL;
        // C4 — 기기 로그인 줄(`operator_id` 있음)은 심지 않는다. 옛 Local 줄 하나만.
        assert!(seed.contains("c.kind = 'local' and c.operator_id is null"));
        assert!(seed.contains("not exists (select 1 from agent_exec_credential_set s"));
        assert!(seed.contains("not exists (select 1 from agent_exec_credential p"));
        assert!(seed.contains("on conflict (agent_id, credential_id) do nothing"));
        let promote = ALLOW_PROMOTE_SQL;
        assert!(promote.contains("set is_default = true"));
        assert!(promote.contains("order by f.position, f.added_at, f.credential_id limit 1"));
        // 이미 있는 기본은 건드리지 않는다.
        assert!(promote.contains(
            "not exists (select 1 from agent_exec_credential d where d.agent_id = $2::uuid and d.is_default)"
        ));
        assert!(!promote.contains("is_default = false"));
        for sql in [seed, promote] {
            assert!(sql.contains("agent_id = $2::uuid"), "{sql}");
        }
    }

    /// AG2 — 만들 때 심는 줄은 로컬 하나(맨 앞·기본)이고, 표지는 줄이 들어갔을 때만 선다.
    #[test]
    fn create_seed_is_local_first_default_and_marks_only_with_the_row() {
        let sql = CREATE_SEED_SQL;
        assert!(sql.contains(
            "select $1::uuid, c.id, true, $2::uuid, 0 from exec_credential c where c.kind = 'local' and c.operator_id is null"
        ));
        assert!(sql.contains("select p.agent_id, $2::uuid from put p"));
        assert!(sql.contains("on conflict (agent_id) do nothing"));
        assert!(!create_seed_on());
    }

    #[test]
    fn empty_list_is_local_only_when_never_configured() {
        assert_eq!(empty_list(false), EmptyList::Local);
        assert_eq!(empty_list(true), EmptyList::Blocked);
    }

    #[test]
    fn key_input_needs_link_and_known_harnesses() {
        let ok = CredentialInput::parse(&json!({
            "name": " team key ", "kind": "key", "keyLinkId": ID,
            "harnesses": ["codex", "claude-code", "codex"]
        }))
        .unwrap();
        assert_eq!(
            ok,
            CredentialInput::Key {
                name: "team key".into(),
                key_link_id: ID.into(),
                harnesses: vec!["claude-code".into(), "codex".into()],
            }
        );
        for (bad, field) in [
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": "x", "harnesses": ["codex"] }),
                "keyLinkId",
            ),
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": ID }),
                "harnesses",
            ),
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": ID, "harnesses": [] }),
                "harnesses",
            ),
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": ID, "harnesses": ["gemini"] }),
                "harnesses",
            ),
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": ID, "harnesses": [1] }),
                "harnesses",
            ),
            // 종류에 안 맞는 칸은 거절한다.
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": ID, "harnesses": ["codex"], "poolName": "main" }),
                "poolName",
            ),
            (
                json!({ "name": "k", "kind": "key", "keyLinkId": ID, "harnesses": ["codex"], "operatorId": ID }),
                "operatorId",
            ),
            (
                json!({ "name": "", "kind": "key", "keyLinkId": ID, "harnesses": ["codex"] }),
                "name",
            ),
        ] {
            match CredentialInput::parse(&bad) {
                Err(ComboError::Invalid(f)) => assert_eq!(f, field, "{bad}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

    /// 만들 수 있는 풀 하네스·목록의 `usable`·허용 넣기가 같은 기준을 본다.
    #[test]
    fn pool_rows_follow_the_answerable_harnesses_and_the_assigned_device() {
        use crate::core::agent_exec_credential::POOL_ANSWER_HARNESSES;
        assert_eq!(POOL_HARNESSES, POOL_ANSWER_HARNESSES);
        // `usable` 의 글자 목록은 상수와 같아야 한다 — 하네스를 더하면 여기서 깨져 문장도 같이 고치게 된다.
        let quoted: Vec<String> = POOL_HARNESSES.iter().map(|h| format!("'{h}'")).collect();
        let want = format!("c.pool_harness in ({})", quoted.join(", "));
        assert!(CREDENTIAL_LIST_SQL.contains(&want), "{want}");
        assert!(ALLOW_LIST_SQL.contains(&want), "{want}");
        // 허용 넣기: 기기 주인 조건과 배정 조건이 풀 줄에만, 한 괄호 안에서 걸린다.
        assert!(ALLOW_ADD_SQL.contains("(c.kind <> 'pool' or (exists (select 1 from operator o"));
        assert!(ALLOW_ADD_SQL.contains(
            "exists (select 1 from agent_assignment asg where asg.agent_id = $2::uuid and asg.operator_id = c.operator_id))) and "
        ));
        // C4 — 기기 로그인 줄은 그 기기 주인만 넣는다(여덟 판 모두, 주인 조건은 판마다 같은 글자).
        for sql in [
            ALLOW_ADD_SQL,
            ALLOW_ADD_WIDE_SQL,
            ALLOW_ADD_GUARDED_SQL,
            ALLOW_ADD_GUARDED_WIDE_SQL,
        ] {
            assert!(sql.contains(
                "(c.kind <> 'local' or c.operator_id is null or exists (select 1 from operator o where o.id = c.operator_id and o.owner_account_id = $1::uuid))"
            ), "{sql}");
        }
        for sql in [
            ALLOW_ADD_TIER_SQL,
            ALLOW_ADD_TIER_WIDE_SQL,
            ALLOW_ADD_TIER_GUARDED_SQL,
            ALLOW_ADD_TIER_GUARDED_WIDE_SQL,
        ] {
            assert!(
                sql.contains(
                    "(c.kind <> 'local' or c.operator_id is null or c.owner_account_id = $1::uuid)"
                ),
                "{sql}"
            );
        }
        // 허용 목록: 배정이 옮겨 간 뒤 남은 풀 줄은 못 쓰는 줄로 보인다.
        assert!(ALLOW_LIST_SQL.contains(
            "case when c.kind = 'pool' and not exists (select 1 from agent_assignment asg where asg.agent_id = a.agent_id and asg.operator_id = c.operator_id) then jsonb_build_object('usable', false)"
        ));
    }

    #[test]
    fn pool_input_is_operator_harness_name() {
        let ok = CredentialInput::parse(&json!({
            "name": "mac main", "kind": "pool", "operatorId": ID, "harness": "claude-code", "poolName": "main-2"
        }))
        .unwrap();
        assert_eq!(
            ok,
            CredentialInput::Pool {
                name: "mac main".into(),
                operator_id: ID.into(),
                harness: "claude-code".into(),
                pool_name: "main-2".into(),
            }
        );
        // codex 풀(C2) — 손으로도 만들 수 있다.
        assert!(matches!(
            CredentialInput::parse(&json!({
                "name": "cx", "kind": "pool", "operatorId": ID, "harness": "codex", "poolName": "team"
            })),
            Ok(CredentialInput::Pool { ref harness, .. }) if harness == "codex"
        ));
        // H11c-2 C — opencode·kilo·pi 풀도 만들 수 있다.
        for h in ["opencode", "kilo", "pi"] {
            assert!(
                matches!(
                    CredentialInput::parse(&json!({
                        "name": "x", "kind": "pool", "operatorId": ID, "harness": h, "poolName": "team"
                    })),
                    Ok(CredentialInput::Pool { ref harness, .. }) if harness == h
                ),
                "{h}"
            );
        }
        for (bad, field) in [
            // 오퍼레이터 없이 이름만으로는 못 만든다.
            (
                json!({ "name": "p", "kind": "pool", "harness": "claude-code", "poolName": "main" }),
                "operatorId",
            ),
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "poolName": "main" }),
                "harness",
            ),
            // 서버가 풀 답을 주지 못하는 하네스·풀이 없는 하네스 — 만들면 턴마다 막히는 줄이 된다(codex 는 C2, opencode·kilo·pi 는
            // H11c-2 C 부터 받는다 — omp 는 D 까지 못 받는다).
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "harness": "omp", "poolName": "main" }),
                "harness",
            ),
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "harness": "../codex", "poolName": "main" }),
                "harness",
            ),
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "harness": "claude-code", "poolName": "Main" }),
                "poolName",
            ),
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "harness": "claude-code", "poolName": "a/b" }),
                "poolName",
            ),
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "harness": "claude-code", "poolName": "" }),
                "poolName",
            ),
            (
                json!({ "name": "p", "kind": "pool", "operatorId": ID, "harness": "claude-code", "poolName": "main", "keyLinkId": ID }),
                "keyLinkId",
            ),
        ] {
            match CredentialInput::parse(&bad) {
                Err(ComboError::Invalid(f)) => assert_eq!(f, field, "{bad}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

    #[test]
    fn local_and_unknown_kinds_cannot_be_created() {
        for kind in ["local", "none", "", "KEY"] {
            assert!(matches!(
                CredentialInput::parse(&json!({ "name": "x", "kind": kind })),
                Err(ComboError::Invalid("kind"))
            ));
        }
    }

    #[test]
    fn pool_name_grammar() {
        for ok in ["main", "team-2", "a", &"a".repeat(32)] {
            assert!(pool_name_ok(ok), "{ok}");
        }
        for bad in ["", "Main", "a_b", "a b", "a/b", "..", &"a".repeat(33)] {
            assert!(!pool_name_ok(bad), "{bad}");
        }
    }

    /// 쓰는 문장마다 소유자 조건이 같은 문장에 있다 — 검사와 쓰기 사이에 틈이 없다.
    #[test]
    fn writes_carry_their_owner_checks() {
        assert!(KEY_INSERT_SQL.contains("s.owner_account_id = $1::uuid"));
        assert!(POOL_INSERT_SQL.contains("o.owner_account_id = $1::uuid"));
        assert!(POOL_INSERT_SQL.contains("o.revoked_at is null"));
        for sql in [
            ALLOW_ADD_SQL,
            ALLOW_SEED_LOCAL_SQL,
            ALLOW_PROMOTE_SQL,
            ALLOW_REMOVE_SQL,
            ALLOW_MARK_SQL,
            DEFAULT_CLEAR_SQL,
            DEFAULT_SET_SQL,
        ] {
            assert!(sql.contains("g.owner_account_id = $1::uuid"), "{sql}");
        }
        // `local` 은 지우는 문장의 어느 갈래에도 없다.
        assert!(!CREDENTIAL_DELETE_SQL.contains("'local'"));
    }

    /// 이름 바꾸기는 풀 줄·오퍼레이터 주인에게만 걸리고 `name` 칸만 고친다.
    #[test]
    fn rename_is_pool_only_owner_only_and_name_only() {
        let sql = CREDENTIAL_RENAME_SQL;
        assert!(sql.contains("set name = $3::text"));
        assert!(!sql.contains("pool_name ="));
        assert!(sql.contains("c.kind = 'pool'"));
        assert!(sql.contains("o.owner_account_id = $1::uuid"));
        // 관리자 갈래가 없다.
        assert!(!sql.contains("boolean"));
    }

    #[test]
    fn rename_body_takes_only_a_name() {
        assert_eq!(
            parse_rename(&json!({"name": "  회사 풀 "})).unwrap(),
            "회사 풀"
        );
        for bad in [
            json!({}),
            json!({"name": ""}),
            json!({"name": "   "}),
            json!({"name": "a\u{7}b"}),
            json!({"name": "x".repeat(65)}),
            json!({"name": 3}),
            json!({"name": "ok", "poolName": "team"}),
            json!({"name": "ok", "kind": "key"}),
            json!("ok"),
        ] {
            assert!(parse_rename(&bad).is_err(), "{bad}");
        }
        assert!(parse_rename(&json!({"name": "x".repeat(64)})).is_ok());
    }

    /// 표 권한 목록은 코드가 쓰는 문장과 맞는다 — 안 쓰는 권한(자격 줄 UPDATE·표지 DELETE)을 요구하지 않는다.
    #[test]
    fn privilege_list_matches_statements() {
        let has = |t: &str, p: &str| EXEC_CREDENTIAL_PRIVILEGES.contains(&(t, p));
        assert!(!has("exec_credential", "UPDATE"));
        // 이름 바꾸기는 `name` 칸만 따로 청한다(표 전체 UPDATE 가 아니다).
        assert_eq!(
            EXEC_CREDENTIAL_RENAME_PRIVILEGES,
            &[("exec_credential.name", "UPDATE")]
        );
        assert!(!has("agent_exec_credential_set", "DELETE"));
        assert!(!has("agent_exec_credential_set", "UPDATE"));
        assert!(has("agent_exec_credential", "UPDATE"));
        assert!(
            !EXEC_CREDENTIAL_LOOKUP_PRIVILEGES
                .iter()
                .any(|(t, _)| t.starts_with("operator.token") || *t == "operator")
        );
    }

    /// X6a — 단계 고르기 판은 풀 줄의 「첫 기기」(`c.operator_id`)로 주인·기기를 가르지 않는다. 꺼짐 판은 그대로 읽는다.
    #[test]
    fn tier_variants_judge_pools_by_owner_and_presence_not_first_device() {
        for sql in [
            CREDENTIAL_DELETE_TIER_SQL,
            CREDENTIAL_RENAME_TIER_SQL,
            ALLOW_ADD_TIER_SQL,
            ALLOW_ADD_TIER_WIDE_SQL,
            ALLOW_ADD_TIER_GUARDED_SQL,
            ALLOW_ADD_TIER_GUARDED_WIDE_SQL,
        ] {
            assert!(!sql.contains("o.id = c.operator_id"), "{sql}");
            assert!(!sql.contains("asg.operator_id = c.operator_id"), "{sql}");
            assert!(sql.contains("c.owner_account_id = $1::uuid"), "{sql}");
        }
        for sql in [
            ALLOW_LIST_TIER_SQL,
            ALLOW_LIST_TIER_WIDE_SQL,
            CREDENTIAL_LIST_TIER_SQL,
        ] {
            assert!(!sql.contains("asg.operator_id = c.operator_id"), "{sql}");
            assert!(!sql.contains("o.owner_account_id = $1::uuid"), "{sql}");
            assert!(sql.contains("credential_presence"), "{sql}");
            assert!(sql.contains("'presenceDevices'"), "{sql}");
            // 기기별 있음 목록도 같은 가림(주인·관리자만)으로 싣는다.
            assert!(
                sql.contains("'presence', case when c.kind = 'pool' and ($2::boolean or c.owner_account_id = $1::uuid)"),
                "{sql}"
            );
        }
        for sql in [ALLOW_ADD_TIER_WIDE_SQL, ALLOW_LIST_TIER_WIDE_SQL] {
            assert!(sql.contains("agent_operator_allow"), "{sql}");
        }
        // 꺼짐 판은 옛 칸 그대로 — `owner_account_id`(CRED_TIER 권한에만 있음)를 읽지 않는다.
        for sql in [
            CREDENTIAL_LIST_SQL,
            CREDENTIAL_DELETE_SQL,
            CREDENTIAL_RENAME_SQL,
            ALLOW_ADD_SQL,
            ALLOW_ADD_WIDE_SQL,
            ALLOW_LIST_SQL,
            ALLOW_LIST_WIDE_SQL,
        ] {
            assert!(!sql.contains("c.owner_account_id"), "{sql}");
            assert!(!sql.contains("credential_presence"), "{sql}");
        }
        assert_eq!(allow_list_sql(true, true), ALLOW_LIST_TIER_WIDE_SQL);
        assert_eq!(allow_list_sql(false, false), ALLOW_LIST_SQL);
        // H7 — 줄 하네스 판은 단계 판에 줄 하네스 칸 하나만 더한다.
        for wide in [false, true] {
            let line = allow_list_line_sql(wide);
            assert!(line.contains("'harness', a.harness"), "{line}");
            assert_eq!(
                line.replacen(", 'harness', a.harness", "", 1),
                allow_list_sql(wide, true)
            );
        }
        assert_eq!(credential_list_sql(true), CREDENTIAL_LIST_TIER_SQL);
    }
}
