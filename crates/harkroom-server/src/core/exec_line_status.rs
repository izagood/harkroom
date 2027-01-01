//! AG1 — 실행 줄 **상태 읽기**. 한 에이전트의 허용 줄마다 「어느 기기에서 쓸 수 있나」와 까닭을 서버가 판정해 답한다.
//!
//! - **읽기만 한다.** 고르기([`super::agent_exec_credential`])·값 꺼내기 사슬([`super::agent_secret_reveal`])·기기 판정
//!   ([`super::secret_device`])은 한 줄도 고치지 않는다 — 여기는 그 판정들과 **같은 조건**을 화면용으로 한 번에 읽는다.
//! - 판정은 [`usable_on`] 한 함수다(순수). 기기 더하기 조건·고르기 규칙을 이 함수로 모으는 것은 뒤 PR 몫이다.
//! - 키 줄의 기기 판정은 [`super::secret_device::bound_ok`]·[`super::secret_device::unbound_ok`] 를 **그대로** 부른다.
//!   기기 판정이 켜져 있지 않으면(`device_gate = false`) 꺼내기 사슬이 기기를 보지 않으므로 여기서도 보지 않는다.
//! - 답에는 비밀 이름·주소·풀 이름·값이 없다. 부여는 「있나·정지됐나·까닭」만 싣는다.
//! - 한도 표지(R5c): 줄에 살아 있는 한도 표지(`exec_credential_limit`)가 있으면 까닭과 풀리는 때를 `limit` 으로 싣는다.
//!   **표시뿐이다** — `usable`·`newThread` 판정은 표지를 보지 않는다(한도인 줄을 건너뛰는 것은 단계 고르기 [`super::cred_tier`] 가 따로 한다).
//!   그 표를 읽는 권한([`LINE_LIMIT_PRIVILEGES`])은 따로 본다 — 없어도 줄 상태 읽기는 그대로 돌고 표지만 빠진다.
use super::agent_exec_credential::POOL_ANSWER_HARNESSES;
use super::exec_credential::pool_name_ok;
use super::secret_device::{Device, bound_ok, unbound_ok};
use serde::Deserialize;
use serde_json::{Value, json};

/// 이 읽기가 쓰는 권한(전부 SELECT) — homelab GRANT 와 같아야 한다. 없으면 이 길만 붙지 않는다.
pub const LINE_STATUS_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential", "SELECT"),
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential_set", "SELECT"),
    ("exec_key_link.id", "SELECT"),
    ("exec_key_link.base_url", "SELECT"),
    ("exec_key_link.secret_id", "SELECT"),
    ("operator.id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_config.credential_scope", "SELECT"),
    ("agent_assignment.agent_id", "SELECT"),
    ("agent_assignment.operator_id", "SELECT"),
    ("agent_operator_allow.agent_id", "SELECT"),
    ("agent_operator_allow.operator_id", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret.expires_at", "SELECT"),
    ("account.id", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
    ("secret_version.secret_id", "SELECT"),
    ("secret_version.sealed", "SELECT"),
    ("secret_version.revoked_at", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.channel_id", "SELECT"),
    ("secret_grant.operator_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspend_reason", "SELECT"),
    ("thread_agent_credential.agent_id", "SELECT"),
    ("thread_agent_credential.credential_id", "SELECT"),
    ("thread_agent_credential.set_by_kind", "SELECT"),
    // 풀 줄의 기기 판정을 고르기(cred_tier `here`)와 같은 「있음」 표로 본다.
    ("credential_presence", "SELECT"),
];

/// 한도 표지 읽기가 더 쓰는 권한(SELECT). 없으면 답에 표지만 싣지 않는다(`limits: false`).
pub const LINE_LIMIT_PRIVILEGES: &[(&str, &str)] = &[("exec_credential_limit", "SELECT")];

/// 한 에이전트(`$1`)의 허용 줄에 선 **살아 있는** 한도 표지 — 줄 id · 까닭 · 풀리는 때(ms). 지난 표지는 읽지 않는다
/// (단계 고르기의 읽기 [`super::cred_tier::TIER_SQL`] 와 같은 조건 `until > now()`, 옛 서버가 남긴 `key_cap` 은 뺀다). 허용 목록 밖 줄의 표지는 안 나온다.
/// 보는 사람 조건은 여기 없다 — [`read`] 가 [`material`] 로 먼저 가린 뒤에만 부른다.
pub const LIMITS_SQL: &str = "select lm.credential_id::text, lm.reason, \
          (extract(epoch from lm.until) * 1000)::bigint, lm.operator_id::text \
     from exec_credential_limit lm \
    where lm.until > now() and lm.reason <> 'key_cap' \
      and exists (select 1 from agent_exec_credential a \
                   where a.agent_id = $1::uuid and a.credential_id = lm.credential_id)";

/// 살아 있는 한도 표지 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitRow {
    pub credential_id: String,
    /// `exec_credential_limit.reason` 글자 그대로(`quota` | `unreachable`).
    pub reason: String,
    pub until_ms: i64,
    /// 표지에 적힌 기기(`exec_credential_limit.operator_id`). 어느 기기에 걸리는지는 [`limit_hits`] 가 정한다.
    pub operator_id: Option<String>,
}

/// 한도가 기기에 안 묶인 줄 — **키뿐**이다(키 한도는 키에 붙는다). SQL 쪽 같은 조건은 [`UNBOUND_SQL`].
/// 기기 없는 로컬(옛 로컬 줄)은 묶인 쪽이다(H12-A): 그 줄 하나를 여러 기기·에이전트가 같이 쓰지만 실제로 도는 것은
/// **기기마다 다른 로그인**이라, 한 기기의 한도가 다른 기기의 로컬을 막으면 안 된다. `_line_operator` 는 부르는 쪽 모양을 지킨다.
pub fn line_unbound(kind: &str, _line_operator: Option<&str>) -> bool {
    kind == "key"
}

/// SQL 에서 「한도가 기기에 안 묶인 줄」(`c` = exec_credential). [`line_unbound`] 와 같은 조건이다.
pub const UNBOUND_SQL: &str = "(c.kind = 'key')";

/// 한도 표지 규칙 L1(D11 뒤, 그림자·X3 단계 고르기가 모두 이것을 쓴다) — 살아 있는 표지가 (줄, 기기)에 걸리는가.
/// - 표지에 기기가 없으면 → 모든 기기에 걸린다.
/// - 키 줄이면 → 표지의 기기와 상관없이 모든 기기에 걸린다(키 한도는 키에 붙는다).
/// - 그 밖(풀·기기 로그인·기기 없는 로컬)이면 → 표지의 기기 = 그 기기일 때만 걸린다(H12-A — 기기 없는 로컬도 (줄, 기기)).
pub fn limit_hits(
    kind: &str,
    line_operator: Option<&str>,
    mark_operator: Option<&str>,
    device: &str,
) -> bool {
    mark_operator.is_none() || line_unbound(kind, line_operator) || mark_operator == Some(device)
}

/// [`limit_hits`] 에 까닭까지 본 판 — `unreachable`(그 기기에서 모델 서버에 닿지 못함)은 키 줄이라도 그 기기에만 걸린다.
pub fn mark_hits(kind: &str, reason: &str, mark_operator: Option<&str>, device: &str) -> bool {
    if reason == super::cred_limit::Limit::Unreachable.tag() {
        return mark_operator == Some(device);
    }
    limit_hits(kind, None, mark_operator, device)
}

static LIMITS: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 한도 표지 읽기를 켠다(프로세스에 한 번) — `main.rs` 가 [`LINE_LIMIT_PRIVILEGES`] 를 본 뒤 부른다.
pub fn enable_limits() {
    let _ = LIMITS.set(());
}

pub fn limits_on() -> bool {
    LIMITS.get().is_some()
}

/// 한 에이전트(`$1`)의 판정 재료 — JSON 한 덩이. 보는 사람 조건(`$2` 사람 · `$3` 관리자인가)이 안 맞으면 0줄.
/// - `devices`: 배정 기기 ∪ 더한 기기(`agent_operator_allow`). `usable` 은 [`super::secret_device::DEVICE_SQL`] 과 같은 식.
/// - `lines`: 허용 줄(목록 순서). 풀 줄의 `ownerAdded` 는 고르기([`super::agent_exec_credential::RESOLVE_SQL`])의 `allowed` 와
///   같은 조건(그 기기 주인이 넣은 줄). 키 줄의 `grants` 는 이 에이전트에게 걸린 그 비밀의 부여 전부.
///   `secretExpired`·`ownerInactive`·`hasValue` 는 값 꺼내기 사슬의 비밀 읽기·지금 판 읽기와 같은 식이다.
pub const STATUS_SQL: &str = "select json_build_object(\
     'harness', coalesce(g.harness, 'claude-code'), \
     'configured', exists (select 1 from agent_exec_credential_set s where s.agent_id = g.account_id), \
     'agentOwner', g.owner_account_id, \
     'devices', coalesce((select json_agg(json_build_object(\
          'id', o.id, 'owner', o.owner_account_id, \
          'usable', (o.revoked_at is null and (coalesce(g.credential_scope, 'none') <> 'personal' \
                     or g.owner_account_id = o.owner_account_id)), \
          'assigned', exists (select 1 from agent_assignment s where s.agent_id = g.account_id and s.operator_id = o.id), \
          'allowed', exists (select 1 from agent_operator_allow al where al.agent_id = g.account_id and al.operator_id = o.id)) \
          order by o.id) \
        from operator o \
       where exists (select 1 from agent_assignment s where s.agent_id = g.account_id and s.operator_id = o.id) \
          or exists (select 1 from agent_operator_allow al where al.agent_id = g.account_id and al.operator_id = o.id)), '[]'::json), \
     'lines', coalesce((select json_agg(json_build_object(\
          'id', c.id, 'kind', c.kind, 'position', a.position, 'isDefault', a.is_default, \
          'harnessOk', (cardinality(c.harnesses) = 0 or coalesce(g.harness, 'claude-code') = any (c.harnesses)), \
          'operatorId', c.operator_id, \
          'operatorLive', coalesce((select w.revoked_at is null from operator w where w.id = c.operator_id), false), \
          'ownerAdded', exists (select 1 from operator w where w.id = c.operator_id and w.owner_account_id = a.added_by), \
          'poolHarness', c.pool_harness, 'poolName', c.pool_name, \
          'keyDevices', case when c.kind = 'key' then to_json(exec_key_devices(a.agent_id, c.id)) end, \
          'baseUrl', l.base_url, 'secretId', l.secret_id, \
          'secretOwner', (select x.owner_account_id from secret x where x.id = l.secret_id), \
          'secretExpired', coalesce((select x.expires_at <= now() from secret x where x.id = l.secret_id), false), \
          'ownerInactive', coalesce((select (o.deleted_at is not null or o.disabled_at is not null) \
             from secret x join account o on o.id = x.owner_account_id where x.id = l.secret_id), false), \
          'hasValue', exists (select 1 from secret_version v \
             where v.secret_id = l.secret_id and v.revoked_at is null and v.sealed is not null), \
          'grants', coalesce((select json_agg(json_build_object(\
               'anyChannel', sg.channel_id is null, 'operatorId', sg.operator_id, \
               'suspended', sg.suspended_at is not null, 'reason', sg.suspend_reason)) \
             from secret_grant sg where sg.secret_id = l.secret_id and sg.agent_id = g.account_id), '[]'::json), \
          'humanPins', (select count(*) from thread_agent_credential p \
                         where p.agent_id = g.account_id and p.credential_id = c.id and p.set_by_kind = 'human')) \
          order by a.position, a.is_default desc, a.added_at, a.credential_id) \
        from agent_exec_credential a join exec_credential c on c.id = a.credential_id \
        left join exec_key_link l on l.id = c.key_link_id \
       where a.agent_id = g.account_id), '[]'::json))::text \
   from agent_config g \
  where g.account_id = $1::uuid and ($3::boolean or g.owner_account_id = $2::uuid)";

/// [`STATUS_SQL`] 의 기기 한 줄.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRow {
    pub id: String,
    pub owner: Option<String>,
    pub usable: bool,
    pub assigned: bool,
    pub allowed: bool,
    /// 줄 판([`lines_sql`])만 — 「쓰는 차례」의 줄로 셈해 이 기기에서 돌 수 있나. 있으면 `assigned`·`allowed` 대신 이것으로 판정한다.
    #[serde(default)]
    pub runs: Option<bool>,
    /// H7 — 그 기기가 hello 로 「깔림」이라 보고한 하네스(줄 하네스 판만). `None` = 하네스 보고가 없는 옛 기기(기본 하네스만 있다고 본다).
    #[serde(default)]
    pub installed: Option<Vec<String>>,
}

/// 부여 한 줄.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GrantRow {
    pub any_channel: bool,
    pub operator_id: Option<String>,
    pub suspended: bool,
    pub reason: Option<String>,
}

/// 허용 줄 한 줄.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LineRow {
    pub id: String,
    pub kind: String,
    pub position: i32,
    pub is_default: bool,
    pub harness_ok: bool,
    /// H7 — 그 줄로 돌 하네스(줄 하네스 판 [`status_sql`] 만 싣는다). 없으면 에이전트 기본 하네스(`Material::harness`)로 본다.
    #[serde(default)]
    pub line_harness: Option<String>,
    pub operator_id: Option<String>,
    pub operator_live: bool,
    pub owner_added: bool,
    pub pool_harness: Option<String>,
    pub pool_name: Option<String>,
    pub base_url: Option<String>,
    pub secret_id: Option<String>,
    pub secret_owner: Option<String>,
    pub secret_expired: bool,
    pub owner_inactive: bool,
    pub has_value: bool,
    #[serde(default)]
    pub grants: Vec<GrantRow>,
    pub human_pins: i64,
    /// 키 줄을 쓸 기기로 고른 것(`exec_key_devices`). `None` = 아직 안 고른 옛 줄 — 고를 때까지 전처럼 돈다.
    #[serde(default)]
    pub key_devices: Option<Vec<String>>,
    /// 줄 판([`lines_sql`])만 — 에이전트 책임자가 넣은 줄인가. 도는 기기 셈은 책임자가 넣은 줄만 근거로 삼는다.
    #[serde(default)]
    pub by_owner: Option<bool>,
    /// 있음 판([`presence_sql`])만 — 줄의 주인(`exec_credential.owner_account_id`).
    #[serde(default)]
    pub cred_owner: Option<String>,
    /// 있음 판만 — 이 에이전트에 그 줄을 넣은 사람 = 줄 주인(고르기 `cred_tier` 의 `allowed` 와 같은 동의 조건).
    #[serde(default)]
    pub cred_owner_added: bool,
    /// 있음 판만 — 그 줄이 「있다」고 보고한, 폐기 안 된 기기들(`credential_presence`). 있음 판이 아니면 `None`.
    #[serde(default)]
    pub presence: Option<Vec<PresenceRow>>,
}

/// 있음 한 줄 — (그 줄, 그 기기). `usable` = 그 기기에서 쓸 수 있는 계정 수(보고 전이면 `None`, 0 이면 로그아웃) ·
/// `capacity` = 전체 계정 수. 기기는 계정이 0개인 풀을 보고하지 않으므로 `capacity` 0 은 보고에서 빠졌다는 표지다
/// ([`super::operator_pools::PRESENCE_ABSENT_SQL`]) — 로그아웃이 아니라 그 기기에 없는 것이다.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PresenceRow {
    pub operator_id: String,
    pub usable: Option<i32>,
    #[serde(default)]
    pub capacity: Option<i32>,
}

/// [`STATUS_SQL`] 한 덩이.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Material {
    pub harness: String,
    /// H7 — 줄 하네스 판([`status_sql`])으로 읽었나. 참이면 줄마다 `line_harness` 로, 기기마다 `installed` 로 판정한다.
    #[serde(default)]
    pub multi: bool,
    /// 있음 판([`presence_sql`])으로 읽었나. 참이면 풀 줄의 기기 판정을 첫 기기(`operator_id`)가 아니라 `presence` 로 한다.
    #[serde(default)]
    pub presence: bool,
    pub configured: bool,
    pub agent_owner: Option<String>,
    pub devices: Vec<DeviceRow>,
    pub lines: Vec<LineRow>,
    /// 줄 판([`lines_sql`])만 — 책임자가 볼 때 그 책임자의 폐기 안 된 기기 전부. 풀이 이 가운데 하나에 있으면 넣어진다.
    #[serde(default)]
    pub own_devices: Option<Vec<String>>,
}

/// 그 줄을 그 기기에서 못 쓰는 까닭. 화면이 문구를 고르는 코드다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// 그 기기가 회수됐거나, 개인 자격증명 에이전트인데 남의 기기다.
    DeviceUnusable,
    /// 줄의 하네스가 에이전트의 지금 하네스와 안 맞는다(줄 하네스 판: 줄 하네스가 에이전트 하네스 집합 밖이다).
    HarnessMismatch,
    /// H7 — 줄 하네스 판: 그 기기에 줄의 하네스가 깔려 있지 않다.
    HarnessNotInstalled,
    /// 풀 줄 — 다른 기기의 줄이다.
    OtherDevice,
    /// 풀 줄 — 그 기기 주인이 넣은 줄이 아니다.
    NotOwnerAdded,
    /// 줄의 내용을 쓸 수 없다(풀 이름 꼴·오퍼레이터가 못 읽는 하네스·모르는 종류).
    Unusable,
    /// 키 줄 — 키(비밀)가 없거나 주소가 틀렸다.
    NoKey,
    /// 키 줄 — 비밀이 만료됐다.
    SecretExpired,
    /// 키 줄 — 비밀 주인 계정이 지워졌거나 꺼졌다.
    OwnerInactive,
    /// 키 줄 — 쓸 수 있는 값(판)이 없다.
    NoValue,
    /// 키 줄 — 비밀이 이 에이전트 주인의 것이 아니다.
    NotOwnAgent,
    /// 키 줄 — 이 에이전트에게 주어지지 않았다.
    NotGranted,
    /// 키 줄 — 부여가 다른 기기에 묶여 있다.
    GrantOtherDevice,
    /// 키 줄 — 부여가 정지됐다.
    GrantSuspended,
    /// 키 줄 — 부여는 살아 있으나 이 기기에서는 열리지 않는다(기기 판정).
    DeviceNotAllowed,
    /// 키 줄 — 그 키를 쓸 기기로 고르지 않았다.
    KeyDeviceOff,
    /// 풀 줄(있음 판) — 그 기기가 그 풀이 있다고 보고하지 않았다.
    NoPool,
    /// 풀 줄(있음 판) — 그 기기에 풀은 있으나 쓸 수 있는 계정이 0 이다(로그아웃).
    LoggedOut,
}

impl Why {
    pub fn code(self) -> &'static str {
        match self {
            Why::DeviceUnusable => "device_unusable",
            Why::HarnessMismatch => "harness_mismatch",
            Why::HarnessNotInstalled => "harness_not_installed",
            Why::OtherDevice => "other_device",
            Why::NotOwnerAdded => "not_owner_added",
            Why::Unusable => "unusable",
            Why::NoKey => "no_key",
            Why::SecretExpired => "secret_expired",
            Why::OwnerInactive => "owner_inactive",
            Why::NoValue => "no_value",
            Why::NotOwnAgent => "not_own_agent",
            Why::NotGranted => "not_granted",
            Why::GrantOtherDevice => "grant_other_device",
            Why::GrantSuspended => "grant_suspended",
            Why::DeviceNotAllowed => "device_not_allowed",
            Why::KeyDeviceOff => "key_device_off",
            Why::NoPool => "no_pool",
            Why::LoggedOut => "logged_out",
        }
    }
}

/// H7 — 그 기기에 하네스 `h` 가 깔렸나. 하네스 보고가 없는 옛 기기는 기본 하네스만 있다고 본다(고르기 [`super::cred_tier::TIER_SQL_MULTI`] 와 같음).
fn installed_on(m: &Material, d: &DeviceRow, h: &str) -> bool {
    match &d.installed {
        Some(list) => list.iter().any(|x| x == h),
        None => h == m.harness,
    }
}

/// H7 — 지금 쓸 줄 상태 문장. 하네스 고르기(`CRED_TIER=on` ∧ [`super::cred_tier::HARNESS_PICK_PRIVILEGES`])가 켜졌으면
/// 줄 하네스 판([`status_line_sql`]), 아니면 [`STATUS_SQL`] 그대로. 단계 고르기가 `on` 이면 그 위에 있음 판([`presence_sql`]).
/// 바인드는 같다.
pub fn status_sql() -> &'static str {
    let multi = super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    );
    let presence = super::exec_credential::tier_on();
    let base = status_sql_of(multi, presence);
    if !super::run_device::on() {
        return base;
    }
    static LINES: [std::sync::OnceLock<String>; 4] = [const { std::sync::OnceLock::new() }; 4];
    LINES[usize::from(multi) * 2 + usize::from(presence)].get_or_init(|| lines_sql(base))
}

/// 도는 기기를 줄에서 정할 때([`super::run_device::on`])의 판(순수) — 기기 목록에 줄로 돌 근거가 있는 기기를 더하고 `runs` 를 싣는다.
/// 배정·허용 기기도 그대로 나온다 — 거기서 왜 안 도는지 보여야 한다. 바인드 같음.
pub fn lines_sql(base: &str) -> String {
    let device = "'assigned', exists (select 1 from agent_assignment s where s.agent_id = g.account_id and s.operator_id = o.id), ";
    let tail = "or exists (select 1 from agent_operator_allow al where al.agent_id = g.account_id and al.operator_id = o.id)), '[]'::json), ";
    let key = "'keyDevices', case ";
    assert!(
        base.starts_with("select ")
            && base.contains(device)
            && base.contains(tail)
            && base.contains(key)
    );
    let owner = "'agentOwner', g.owner_account_id, ";
    assert!(base.contains(owner));
    format!(
        "{} {}",
        super::run_device::run_device_ctes!("a.id = $1::uuid"),
        base.replacen(
            device,
            &format!(
                "{device}'runs', exists (select 1 from basis b where b.awake and b.operator_id = o.id), "
            ),
            1,
        )
        .replacen(
            tail,
            &format!("or exists (select 1 from basis b where b.operator_id = o.id) {tail}"),
            1,
        )
        .replacen(
            key,
            &format!("'byOwner', coalesce(a.added_by = g.owner_account_id, false), {key}"),
            1,
        )
        .replacen(
            owner,
            &format!(
                "{owner}'ownDevices', case when g.owner_account_id = $2::uuid then \
                 (select coalesce(json_agg(po.id order by po.id), '[]'::json) from operator po \
                   where po.owner_account_id = g.owner_account_id and po.revoked_at is null) end, "
            ),
            1,
        )
    )
}

/// [`status_sql`] 을 스위치 둘로 고른다(시험이 판마다 실제 스키마에서 돌린다).
pub fn status_sql_of(multi: bool, presence: bool) -> &'static str {
    static PLAIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static LINE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    match (multi, presence) {
        (false, false) => STATUS_SQL,
        (true, false) => status_line_sql(),
        (false, true) => PLAIN.get_or_init(|| presence_sql(STATUS_SQL)),
        (true, true) => LINE.get_or_init(|| presence_sql(status_line_sql())),
    }
}

/// 있음 판 — 줄마다 `credOwner`(줄 주인)와 `presence`(그 줄이 있다고 보고한 폐기 안 된 기기·쓸 수 있는 계정 수)를 더한다.
/// 고르기(단계 고르기 `here`)가 읽는 것과 같은 표·조건이다. 단계 고르기가 `on` 일 때만 쓴다 — 그때는 이 표 읽기 권한이
/// [`super::cred_tier::CRED_TIER_PRIVILEGES`] 로 이미 확인돼 있다.
pub fn presence_sql(base: &str) -> String {
    let head = "'harness', coalesce(g.harness, 'claude-code'), ";
    assert!(base.contains(head), "status sql head");
    let op = "'operatorId', c.operator_id, ";
    assert!(base.contains(op), "status sql operatorId");
    base.replacen(head, &format!("{head}'presence', true, "), 1)
        .replacen(
            op,
            &format!(
                "{op}'credOwner', c.owner_account_id, \
          'credOwnerAdded', coalesce(c.owner_account_id is not null and a.added_by = c.owner_account_id, false), \
          'presence', case when c.kind = 'pool' then coalesce((select json_agg(json_build_object(\
               'operatorId', p.operator_id, 'usable', p.usable, 'capacity', p.capacity) order by p.operator_id) \
             from credential_presence p join operator po on po.id = p.operator_id and po.revoked_at is null \
            where p.credential_id = c.id), '[]'::json) end, "
            ),
            1,
        )
}

/// H7 — [`STATUS_SQL`] 의 **줄 하네스** 판. 고르기([`super::agent_exec_credential::resolve_id_line_sql`])와 같은 조건이다:
/// - 줄마다 `lineHarness` = 줄 하네스(비면 기본 하네스) · `harnessOk` = 줄이 그 하네스를 허용하고 그 하네스가 에이전트 집합 안
///   (집합이 비면 기본 하네스 하나).
/// - 기기마다 `installed` = hello 의 `harnesses[h].installed` 가 참인 하네스(보고가 없으면 null = 옛 기기).
/// - 더 읽는 표(`agent_harness`·`operator_capability`)는 하네스 고르기 권한에 들어 있다 — 그 권한이 없으면 이 판을 쓰지 않는다.
pub fn status_line_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let ok = "'harnessOk', (cardinality(c.harnesses) = 0 or coalesce(g.harness, 'claude-code') = any (c.harnesses)), ";
        assert!(STATUS_SQL.contains(ok), "STATUS_SQL harnessOk");
        let dev = "'allowed', exists (select 1 from agent_operator_allow al where al.agent_id = g.account_id and al.operator_id = o.id)) ";
        assert!(STATUS_SQL.contains(dev), "STATUS_SQL devices");
        let head = "select json_build_object(\
     'harness', coalesce(g.harness, 'claude-code'), ";
        assert!(STATUS_SQL.contains(head), "STATUS_SQL head");
        let lh = "coalesce(a.harness, g.harness, 'claude-code')";
        STATUS_SQL
            .replacen(head, &format!("{head}'multi', true, "), 1)
            .replacen(
                ok,
                &format!(
                    "'lineHarness', {lh}, \
                     'harnessOk', ((cardinality(c.harnesses) = 0 or {lh} = any (c.harnesses)) \
                       and (a.harness is null \
                         or exists (select 1 from agent_harness ah where ah.agent_id = a.agent_id and ah.harness = a.harness) \
                         or (not exists (select 1 from agent_harness ah where ah.agent_id = a.agent_id) \
                             and a.harness = coalesce(g.harness, 'claude-code')))), "
                ),
                1,
            )
            .replacen(
                dev,
                "'allowed', exists (select 1 from agent_operator_allow al where al.agent_id = g.account_id and al.operator_id = o.id), \
          'installed', (select case when oc.body -> 'harnesses' is null then null \
               when jsonb_typeof(oc.body -> 'harnesses') = 'object' \
               then coalesce((select json_agg(e.key order by e.key) from jsonb_each(oc.body -> 'harnesses') e \
                               where e.value ->> 'installed' = 'true'), '[]'::json) \
               else '[]'::json end \
             from operator_capability oc where oc.operator_id = o.id)) ",
                1,
            )
    })
}

/// 그 줄을 그 기기에서 쓸 수 있나(순수) — 고르기 [`super::agent_exec_credential::judge`] 와 값 사슬
/// [`super::agent_secret_reveal::judge_grants`]·기기 판정을 같은 순서로 본다. 채널에 묶인 부여만 있는 키 줄은 「그 채널에서는
/// 열린다」이므로 여기서는 쓸 수 있는 줄로 친다(채널 범위는 [`grant_scope`] 가 따로 말한다).
pub fn usable_on(
    m: &Material,
    line: &LineRow,
    d: &DeviceRow,
    device_gate: bool,
) -> Result<(), Why> {
    if !d.usable {
        return Err(Why::DeviceUnusable);
    }
    if !line.harness_ok {
        return Err(Why::HarnessMismatch);
    }
    // H7 — 줄 하네스 판이면 그 줄의 하네스로, 아니면 에이전트 기본 하네스로 본다.
    let want = match (m.multi, line.line_harness.as_deref()) {
        (true, Some(h)) => h,
        _ => m.harness.as_str(),
    };
    if m.multi && !installed_on(m, d, want) {
        return Err(Why::HarnessNotInstalled);
    }
    match line.kind.as_str() {
        // 기기 없는 옛 로컬 줄은 어느 기기에서나 그 기기의 로그인으로 돈다.
        "local" if line.operator_id.is_none() => Ok(()),
        // 기기 로그인 줄 — 풀 줄과 같은 조건(그 기기 · 그 기기 주인이 넣음). 하네스는 위 `harness_ok` 가 봤다.
        "local" => {
            if line.operator_id.as_deref() != Some(d.id.as_str()) || !line.operator_live {
                return Err(Why::OtherDevice);
            }
            if !line.owner_added {
                return Err(Why::NotOwnerAdded);
            }
            Ok(())
        }
        // 있음 판 — 고르기(단계 고르기 `here`)와 같은 조건: 그 기기가 「있음」 보고 ∧ 기기 주인 = 줄 주인 ∧ 쓸 수 있는 계정 ≠ 0.
        "pool" if m.presence => {
            let Some(p) = line
                .presence
                .as_deref()
                .and_then(|ps| ps.iter().find(|p| p.operator_id == d.id))
                .filter(|p| p.capacity != Some(0))
            else {
                return Err(Why::NoPool);
            };
            // 동의 — 줄 주인이 이 에이전트에 넣은 줄이어야 하고(고르기의 `allowed`), 그 기기도 줄 주인 것이어야 한다.
            if !line.cred_owner_added || line.cred_owner.is_none() || d.owner != line.cred_owner {
                return Err(Why::NotOwnerAdded);
            }
            if p.usable == Some(0) {
                return Err(Why::LoggedOut);
            }
            pool_content_ok(line, want)
        }
        "pool" => {
            if line.operator_id.as_deref() != Some(d.id.as_str()) || !line.operator_live {
                return Err(Why::OtherDevice);
            }
            if !line.owner_added {
                return Err(Why::NotOwnerAdded);
            }
            pool_content_ok(line, want)
        }
        "key" => {
            let url_ok = line
                .base_url
                .as_deref()
                .and_then(super::exec_combo::base_url_ok)
                .is_some();
            if !url_ok || line.secret_id.is_none() {
                return Err(Why::NoKey);
            }
            if super::exec_line_device::enforced()
                && super::exec_line_device::off_here(
                    line.key_devices.as_deref(),
                    &d.id,
                    d.runs.is_some(),
                )
            {
                return Err(Why::KeyDeviceOff);
            }
            // 값 꺼내기 사슬과 같은 순서: 만료 → 주인 비활성 → 부여 → 기기 → 지금 판.
            if line.secret_expired {
                return Err(Why::SecretExpired);
            }
            if line.owner_inactive {
                return Err(Why::OwnerInactive);
            }
            if line.grants.is_empty() {
                return Err(Why::NotGranted);
            }
            if line.secret_owner.is_none() || line.secret_owner != m.agent_owner {
                return Err(Why::NotOwnAgent);
            }
            let here: Vec<&GrantRow> = line
                .grants
                .iter()
                .filter(|g| g.operator_id.as_deref().is_none_or(|o| o == d.id))
                .collect();
            if here.is_empty() {
                return Err(Why::GrantOtherDevice);
            }
            let live: Vec<&&GrantRow> = here.iter().filter(|g| !g.suspended).collect();
            if live.is_empty() {
                return Err(Why::GrantSuspended);
            }
            if device_gate {
                let dev = Device {
                    usable: d.usable,
                    assigned: d.runs.is_none() && d.assigned,
                    allowed: d.runs.unwrap_or(d.allowed),
                    own_device: d.owner.is_some() && d.owner == line.secret_owner,
                };
                let bound = live.iter().any(|g| g.operator_id.is_some());
                let unbound = live.iter().any(|g| g.operator_id.is_none());
                if !((bound && bound_ok(dev)) || (unbound && unbound_ok(dev))) {
                    return Err(Why::DeviceNotAllowed);
                }
            }
            if !line.has_value {
                return Err(Why::NoValue);
            }
            Ok(())
        }
        _ => Err(Why::Unusable),
    }
}

/// 풀 줄의 내용 판정 — 풀 하네스가 지금 하네스와 같고, 오퍼레이터가 읽는 하네스이고, 풀 이름 꼴이 맞나.
fn pool_content_ok(line: &LineRow, want: &str) -> Result<(), Why> {
    let Some(h) = line.pool_harness.as_deref() else {
        return Err(Why::Unusable);
    };
    if h != want {
        return Err(Why::HarnessMismatch);
    }
    if !POOL_ANSWER_HARNESSES.contains(&h) {
        return Err(Why::Unusable);
    }
    match line.pool_name.as_deref() {
        Some(n) if pool_name_ok(n) => Ok(()),
        _ => Err(Why::Unusable),
    }
}

/// 화면 칩 상태(순수) — `present`(쓸 수 있음) · `absent`(그 기기에 그 줄이 없음) · `loggedOut`(있으나 로그아웃) ·
/// `error`(그 밖 — 기기 회수·하네스·꼴·부여 등, 까닭은 `why`).
pub fn state_of(r: Result<(), Why>) -> &'static str {
    match r {
        Ok(()) => "present",
        Err(Why::NoPool | Why::OtherDevice | Why::KeyDeviceOff) => "absent",
        Err(Why::LoggedOut) => "loggedOut",
        Err(_) => "error",
    }
}

/// 키 줄의 부여 요약(순수) — `none` · `suspended`(전부 정지, 까닭 하나) · `channels`(채널에 묶인 것만 살아 있다) ·
/// `all`(채널을 안 고른 살아 있는 부여가 있다). 키 줄이 아니면 None.
pub fn grant_scope(line: &LineRow) -> Option<(&'static str, Option<&str>)> {
    if line.kind != "key" {
        return None;
    }
    if line.grants.is_empty() {
        return Some(("none", None));
    }
    let live: Vec<&GrantRow> = line.grants.iter().filter(|g| !g.suspended).collect();
    if live.is_empty() {
        let reason = line.grants.iter().find_map(|g| g.reason.as_deref());
        return Some(("suspended", reason));
    }
    if live.iter().any(|g| g.any_channel) {
        Some(("all", None))
    } else {
        Some(("channels", None))
    }
}

/// 그 기기에서 **새 스레드가 쓸 줄**(순수) — 지금 고르기 규칙 그대로다: 설정한 에이전트는 기본 줄 하나, 한 번도 설정하지 않은
/// 에이전트는 로컬. 기본 줄이 그 기기에서 막히면 다음 줄로 넘어가지 않는다(한도인 줄을 건너뛰는 것은 단계 고르기 [`super::cred_tier`] 가 따로 한다).
/// 단계 고르기가 `on` 이면(있음 판, `m.presence`) 기본 표시를 보지 않고 목록 전체에서 고른다 — 그 기기에서 쓸 수 있는 줄이
/// **하나도 없을 때만** 막힘이고, 까닭은 맨 앞 줄의 것이다. 답의 줄은 목록 순서로 처음 쓸 수 있는 줄이다(점수·한도·앞 단계가
/// 다른 기기에 살아 있는지는 임대 때 정해진다).
/// `Ok(Some(id))` 그 줄 · `Ok(None)` 미설정 로컬 · `Err(code)` 막힘.
pub fn new_thread_line(
    m: &Material,
    d: &DeviceRow,
    device_gate: bool,
) -> Result<Option<String>, &'static str> {
    if !m.configured {
        return if d.usable {
            Ok(None)
        } else {
            Err(Why::DeviceUnusable.code())
        };
    }
    if m.presence && !m.lines.is_empty() {
        let mut first = None;
        for l in &m.lines {
            match usable_on(m, l, d, device_gate) {
                Ok(()) => return Ok(Some(l.id.clone())),
                Err(w) => first = first.or(Some(w.code())),
            }
        }
        return Err(first.unwrap_or("no_default"));
    }
    let Some(line) = m.lines.iter().find(|l| l.is_default) else {
        return Err("no_default");
    };
    usable_on(m, line, d, device_gate)
        .map(|()| Some(line.id.clone()))
        .map_err(Why::code)
}

/// 답(순수). 줄마다 기기별 판정, 기기마다 새 스레드가 쓸 줄.
pub fn answer(m: &Material, device_gate: bool) -> Value {
    let lines: Vec<Value> = m
        .lines
        .iter()
        .map(|l| {
            let devices: Vec<Value> = m
                .devices
                .iter()
                .map(|d| {
                    let r = usable_on(m, l, d, device_gate);
                    let state = state_of(r);
                    match r {
                        Ok(()) => json!({ "operatorId": d.id, "usable": true, "state": state }),
                        Err(w) => json!({
                            "operatorId": d.id, "usable": false, "why": w.code(), "state": state,
                        }),
                    }
                })
                .collect();
            let mut v = json!({
                "id": l.id, "kind": l.kind, "position": l.position, "isDefault": l.is_default,
                "devices": devices, "humanPins": l.human_pins,
            });
            if let Some((scope, reason)) = grant_scope(l) {
                v["grant"] = json!({ "scope": scope, "suspendReason": reason });
                // 고른 기기. `null` 이면 「기기를 골라 주세요」다 — 「모든 기기」로 읽지 않는다.
                v["keyDevices"] = json!(l.key_devices);
                // 거짓이면 아직 막지 않는다 — 화면은 「고른 기기에서만 씀」이라고 쓰지 않는다.
                v["keyDevicesEnforced"] = json!(super::exec_line_device::enforced());
                // 도는 기기를 줄에서 정할 때만 싣는다. 참이면 책임자의 기기를 고르는 것만으로 거기서 돈다.
                if let Some(by_owner) = l.by_owner {
                    v["keyDevicesRun"] = json!(by_owner);
                }
            }
            v
        })
        .collect();
    let devices: Vec<Value> = m
        .devices
        .iter()
        .map(|d| {
            let mut v = json!({
                "operatorId": d.id, "assigned": d.assigned, "usable": d.usable,
            });
            match new_thread_line(m, d, device_gate) {
                Ok(id) => v["newThread"] = json!({ "credentialId": id, "local": id.is_none() }),
                Err(code) => v["newThread"] = json!({ "blocked": code }),
            }
            v
        })
        .collect();
    json!({
        "configured": m.configured, "harness": m.harness, "deviceGate": device_gate,
        "lines": lines, "devices": devices,
    })
}

/// 답의 기기마다 `runner`(그 기기에서 러너가 어떤가 — [`super::operator_hub::OperatorHub::runner_on`])를 얹는다(순수).
/// 판정 칸(`usable`·`newThread`)은 건드리지 않는다.
pub fn with_runners(mut answer: Value, runner_on: impl Fn(&str) -> Value) -> Value {
    if let Some(devices) = answer["devices"].as_array_mut() {
        for d in devices {
            if let Some(id) = d["operatorId"].as_str() {
                d["runner"] = runner_on(id);
            }
        }
    }
    answer
}

/// 계정 풀을 목록에 넣을 때 서버가 견주는 기기 id — 풀이 이 가운데 하나에 있어야 넣어진다(`exec_credential` 의 넣기 조건과 같다).
/// 도는 기기를 줄에서 정하면 책임자의 기기 전부다. 그 밖에는 `wide`(기기 더하기 켜짐)면 배정 ∪ 더한 기기, 아니면 배정 기기만.
/// 화면이 [추가]를 미리 끄는 데 쓴다 — 최종 판정은 넣기다.
pub fn pool_devices(m: &Material, wide: bool) -> Value {
    if let Some(own) = &m.own_devices {
        return json!(own);
    }
    m.devices
        .iter()
        .filter(|d| d.assigned || (wide && d.allowed))
        .map(|d| d.id.as_str())
        .collect()
}

/// 답의 한 줄에 그 표지를 실을까(순수). 키 줄은 언제나 싣는다(키 한도는 키에 붙는다). 그 밖의 줄은 이 답에서 쓸 수 있다고
/// 판정된 기기 가운데 하나에 걸리는([`limit_hits`]) 표지만 싣는다.
fn mark_shows(line: &Value, mark: &LimitRow) -> bool {
    let kind = line["kind"].as_str().unwrap_or_default();
    (line_unbound(kind, None) && mark.reason != super::cred_limit::Limit::Unreachable.tag())
        || line["devices"].as_array().is_some_and(|ds| {
            ds.iter()
                .filter(|d| d["usable"] == true)
                .filter_map(|d| d["operatorId"].as_str())
                .any(|d| mark_hits(kind, &mark.reason, mark.operator_id.as_deref(), d))
        })
}

/// 답에 한도 표지를 얹는다(순수). `limits` 가 `None` 이면 표지를 읽지 않은 것이다 — `limits: false` 만 적는다(「한도 없음」과
/// 가른다). 읽었으면 `limits: true` 와, 표지가 선 줄마다 `limit: { reason, until }`(until 은 UTC ISO). 모르는 까닭·답에 없는
/// 줄의 표지는 싣지 않는다. 로컬·풀 줄은 쓸 수 있는 기기에 걸리는 표지만 싣는다([`mark_shows`]) — 쓸 수 있는 기기가 하나도
/// 없으면 싣지 않는다. 판정 칸(`devices[].usable`·`newThread`)은 건드리지 않는다.
pub fn with_limits(mut answer: Value, limits: Option<&[LimitRow]>) -> Value {
    answer["limits"] = Value::Bool(limits.is_some());
    let Some(limits) = limits else {
        return answer;
    };
    if let Some(lines) = answer["lines"].as_array_mut() {
        for l in lines {
            let hit = limits.iter().find(|r| {
                l["id"].as_str() == Some(r.credential_id.as_str())
                    && super::cred_limit::Limit::from_tag(&r.reason).is_some()
                    && mark_shows(l, r)
            });
            if let Some(r) = hit {
                l["limit"] = json!({
                    "reason": r.reason,
                    "until": super::msg_post::iso_ms(r.until_ms),
                });
            }
        }
    }
    answer
}

/// [`LIMITS_SQL`] 을 읽는다.
pub async fn limits(pool: &sqlx::PgPool, agent_id: &str) -> Result<Vec<LimitRow>, sqlx::Error> {
    let rows: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(LIMITS_SQL)
        .bind(agent_id)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(credential_id, reason, until_ms, operator_id)| LimitRow {
            credential_id,
            reason,
            until_ms,
            operator_id,
        })
        .collect())
}

/// [`STATUS_SQL`] 을 읽는다. 에이전트가 없거나 보는 사람 조건이 안 맞으면 `None`(둘을 가르지 않는다).
pub async fn material(
    pool: &sqlx::PgPool,
    agent_id: &str,
    viewer: &str,
    manage: bool,
) -> Result<Option<Material>, sqlx::Error> {
    let text: Option<String> = sqlx::query_scalar(status_sql())
        .bind(agent_id)
        .bind(viewer)
        .bind(manage)
        .fetch_optional(pool)
        .await?;
    match text {
        None => Ok(None),
        Some(t) => serde_json::from_str(&t)
            .map(Some)
            .map_err(|e| sqlx::Error::Decode(Box::new(e))),
    }
}

/// `GET /exec/agents/{agentId}/lines` 의 답. 사람만 — 그 에이전트의 주인이거나 관리자가 아니면 `Forbidden`
/// (에이전트가 없는 것과 가르지 않는다).
pub async fn read(
    pool: &sqlx::PgPool,
    account: &crate::auth::Account,
    auth: &crate::auth::Auth,
    agent_id: &str,
    device_gate: bool,
) -> Result<Value, super::exec_combo::ComboError> {
    use super::exec_combo::{ComboError, can_manage, human, uuid};
    let viewer = human(account, auth)?;
    uuid(agent_id, "agentId")?;
    let Some(m) = material(pool, agent_id, viewer, can_manage(account, auth)).await? else {
        return Err(ComboError::Forbidden);
    };
    // 한도 표지는 표시뿐이다 — 못 읽어도 줄 상태 답은 나간다(표지 없이, `limits: false`).
    let marks = if limits_on() {
        match limits(pool, agent_id).await {
            Ok(rows) => Some(rows),
            Err(e) => {
                eprintln!(
                    "exec line status: limit marks read failed ({})",
                    crate::db_trace::kind(&e)
                );
                None
            }
        }
    } else {
        None
    };
    let mut v = with_limits(answer(&m, device_gate), marks.as_deref());
    v["poolDevices"] = pool_devices(&m, super::exec_credential::wide_devices());
    if let Some(hub) = super::operator_hub::process_hub() {
        v = with_runners(v, |op| hub.runner_on(op, agent_id));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    const D1: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const D2: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

    fn dev(id: &str, owner: &str, assigned: bool) -> DeviceRow {
        DeviceRow {
            runs: None,
            id: id.into(),
            owner: Some(owner.into()),
            usable: true,
            assigned,
            allowed: !assigned,
            installed: None,
        }
    }

    fn line(kind: &str) -> LineRow {
        LineRow {
            id: format!("line-{kind}"),
            kind: kind.into(),
            position: 0,
            is_default: true,
            harness_ok: true,
            line_harness: None,
            operator_id: None,
            operator_live: false,
            owner_added: false,
            pool_harness: None,
            pool_name: None,
            base_url: None,
            secret_id: None,
            secret_owner: None,
            secret_expired: false,
            owner_inactive: false,
            has_value: false,
            grants: vec![],
            human_pins: 0,
            key_devices: None,
            by_owner: None,
            cred_owner: None,
            cred_owner_added: false,
            presence: None,
        }
    }

    fn key(grants: Vec<GrantRow>) -> LineRow {
        LineRow {
            base_url: Some("https://api.example.com".into()),
            secret_id: Some("s".into()),
            secret_owner: Some(OWNER.into()),
            has_value: true,
            grants,
            ..line("key")
        }
    }

    fn grant(op: Option<&str>, suspended: bool) -> GrantRow {
        GrantRow {
            any_channel: true,
            operator_id: op.map(Into::into),
            suspended,
            reason: suspended.then(|| "definition_changed".into()),
        }
    }

    fn mat(lines: Vec<LineRow>) -> Material {
        Material {
            harness: "claude-code".into(),
            multi: false,
            presence: false,
            configured: true,
            agent_owner: Some(OWNER.into()),
            devices: vec![dev(D1, OWNER, true), dev(D2, OTHER, false)],
            lines,
            own_devices: None,
        }
    }

    /// [추가] 를 미리 끄는 근거 — 기기 더하기가 꺼져 있으면 허용 표에 남은 기기는 세지 않는다(넣기도 안 센다).
    #[test]
    fn pool_devices_follow_the_add_condition() {
        let mut m: Material = serde_json::from_value(json!({
            "harness": "claude-code", "configured": true, "agentOwner": OWNER, "devices": [], "lines": []
        }))
        .unwrap();
        assert_eq!(pool_devices(&m, true), json!([]));
        m.devices = vec![dev(D1, OWNER, true), dev(D2, OWNER, false)];
        assert_eq!(pool_devices(&m, false), json!([D1]));
        assert_eq!(pool_devices(&m, true), json!([D1, D2]));
        // 도는 기기를 줄에서 정하면 책임자의 기기 전부 — 배정·허용은 세지 않는다.
        m.own_devices = Some(vec![D2.into()]);
        assert_eq!(pool_devices(&m, false), json!([D2]));
    }

    #[test]
    fn line_harness_pool_judged_by_its_own_harness_and_installed() {
        // H7 — 줄 하네스 판: claude-code 에이전트의 codex 풀 줄은 줄 하네스(codex)로 본다.
        let pool = LineRow {
            line_harness: Some("codex".into()),
            operator_id: Some(D1.into()),
            operator_live: true,
            owner_added: true,
            pool_harness: Some("codex".into()),
            pool_name: Some("team".into()),
            ..line("pool")
        };
        let mut m = mat(vec![pool.clone()]);
        // 옛 판(multi 거짓)은 지금처럼 기본 하네스와 견준다.
        assert_eq!(
            usable_on(&m, &pool, &m.devices[0].clone(), false),
            Err(Why::HarnessMismatch)
        );
        m.multi = true;
        let mut d = m.devices[0].clone();
        // 하네스 보고가 없는 옛 기기는 기본 하네스만 있다 → codex 없음.
        assert_eq!(
            usable_on(&m, &pool, &d, false),
            Err(Why::HarnessNotInstalled)
        );
        d.installed = Some(vec!["claude-code".into()]);
        assert_eq!(
            usable_on(&m, &pool, &d, false),
            Err(Why::HarnessNotInstalled)
        );
        d.installed = Some(vec!["claude-code".into(), "codex".into()]);
        assert_eq!(usable_on(&m, &pool, &d, false), Ok(()));
        // 집합 밖 줄(harnessOk 거짓)은 여전히 막힌다.
        let out = LineRow {
            harness_ok: false,
            ..pool.clone()
        };
        assert_eq!(usable_on(&m, &out, &d, false), Err(Why::HarnessMismatch));
    }

    #[test]
    fn status_line_sql_adds_only_line_harness_material() {
        let sql = status_line_sql();
        assert!(sql.contains("'multi', true"));
        assert!(sql.contains("'lineHarness', coalesce(a.harness, g.harness, 'claude-code')"));
        assert!(sql.contains("agent_harness ah"));
        // security n1(#3050) — 보고 키가 없을 때만 null(옛 기기 = 기본 하네스), 객체가 아니면 아무것도 안 깔림(고르기 `i.hs is null` 과 같다).
        assert!(
            sql.contains("'installed', (select case when oc.body -> 'harnesses' is null then null")
        );
        assert!(sql.contains("else '[]'::json end"));
        // 보는 사람 조건은 그대로다.
        assert!(sql.contains("$3::boolean or g.owner_account_id = $2::uuid"));
        assert!(!STATUS_SQL.contains("lineHarness"));
    }

    #[test]
    fn local_runs_on_any_usable_device() {
        let m = mat(vec![line("local")]);
        assert_eq!(usable_on(&m, &m.lines[0], &m.devices[0], true), Ok(()));
        assert_eq!(usable_on(&m, &m.lines[0], &m.devices[1], true), Ok(()));
        let mut gone = m.devices[1].clone();
        gone.usable = false;
        assert_eq!(
            usable_on(&m, &m.lines[0], &gone, true),
            Err(Why::DeviceUnusable)
        );
    }

    /// 기기 로그인 줄 — 풀 줄과 같은 조건(그 기기 · 그 기기 주인이 넣음).
    #[test]
    fn device_local_only_on_its_own_device_and_owner_added() {
        let mut l = line("local");
        l.operator_id = Some(D1.into());
        l.operator_live = true;
        l.owner_added = true;
        let m = mat(vec![l.clone()]);
        assert_eq!(usable_on(&m, &l, &m.devices[0], true), Ok(()));
        assert_eq!(
            usable_on(&m, &l, &m.devices[1], true),
            Err(Why::OtherDevice)
        );
        let mut foreign = l.clone();
        foreign.owner_added = false;
        assert_eq!(
            usable_on(&m, &foreign, &m.devices[0], true),
            Err(Why::NotOwnerAdded)
        );
        let mut revoked = l;
        revoked.operator_live = false;
        assert_eq!(
            usable_on(&m, &revoked, &m.devices[0], true),
            Err(Why::OtherDevice)
        );
    }

    #[test]
    fn pool_only_on_its_own_device_and_owner_added() {
        let mut p = line("pool");
        p.operator_id = Some(D1.into());
        p.operator_live = true;
        p.owner_added = true;
        p.pool_harness = Some("claude-code".into());
        p.pool_name = Some("main".into());
        let m = mat(vec![p.clone()]);
        assert_eq!(usable_on(&m, &p, &m.devices[0], true), Ok(()));
        assert_eq!(
            usable_on(&m, &p, &m.devices[1], true),
            Err(Why::OtherDevice)
        );
        p.owner_added = false;
        assert_eq!(
            usable_on(&m, &p, &m.devices[0], true),
            Err(Why::NotOwnerAdded)
        );
    }

    /// 있음 판 — 풀 줄은 첫 기기가 아니라 「있음」 보고로 기기마다 판정한다(고르기 `here` 와 같은 조건).
    #[test]
    fn presence_pool_is_judged_per_reporting_device() {
        let p = LineRow {
            // 첫 기기는 D2 다 — 옛 판이면 D1 은 other_device 였다.
            operator_id: Some(D2.into()),
            operator_live: true,
            owner_added: false,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("main".into()),
            cred_owner: Some(OWNER.into()),
            cred_owner_added: true,
            presence: Some(vec![PresenceRow {
                operator_id: D1.into(),
                usable: Some(2),
                capacity: None,
            }]),
            ..line("pool")
        };
        let mut m = mat(vec![p.clone()]);
        m.presence = true;
        let mine = dev(D1, OWNER, true);
        let mine2 = dev(D2, OWNER, false);
        assert_eq!(usable_on(&m, &p, &mine, true), Ok(()));
        assert_eq!(state_of(usable_on(&m, &p, &mine, true)), "present");
        // 보고 없는 기기 = 없음(첫 기기라도).
        assert_eq!(usable_on(&m, &p, &mine2, true), Err(Why::NoPool));
        assert_eq!(state_of(usable_on(&m, &p, &mine2, true)), "absent");
        // 보고 전(usable 모름)은 고르기처럼 있음으로 친다 · 0 이면 로그아웃.
        let mut unknown = p.clone();
        unknown.presence = Some(vec![PresenceRow {
            operator_id: D1.into(),
            usable: None,
            capacity: None,
        }]);
        assert_eq!(usable_on(&m, &unknown, &mine, true), Ok(()));
        let mut out = p.clone();
        out.presence = Some(vec![PresenceRow {
            operator_id: D1.into(),
            usable: Some(0),
            capacity: None,
        }]);
        assert_eq!(usable_on(&m, &out, &mine, true), Err(Why::LoggedOut));
        assert_eq!(state_of(usable_on(&m, &out, &mine, true)), "loggedOut");
        // 보고에서 빠진 풀(계정 0개)은 로그아웃이 아니라 없음이다.
        let mut away = p.clone();
        away.presence = Some(vec![PresenceRow {
            operator_id: D1.into(),
            usable: Some(0),
            capacity: Some(0),
        }]);
        assert_eq!(usable_on(&m, &away, &mine, true), Err(Why::NoPool));
        assert_eq!(state_of(usable_on(&m, &away, &mine, true)), "absent");
        // 기기 주인 ≠ 줄 주인이면 있음 보고가 있어도 못 쓴다.
        let foreign = DeviceRow {
            owner: Some(OTHER.into()),
            ..mine.clone()
        };
        assert_eq!(usable_on(&m, &p, &foreign, true), Err(Why::NotOwnerAdded));
        assert_eq!(state_of(usable_on(&m, &p, &foreign, true)), "error");
        // 줄 주인이 아닌 사람이 이 에이전트에 넣은 줄은 있음 보고가 있어도 못 쓴다(고르기의 `allowed`).
        let not_added = LineRow {
            cred_owner_added: false,
            ..p.clone()
        };
        assert_eq!(
            usable_on(&m, &not_added, &mine, true),
            Err(Why::NotOwnerAdded)
        );
        assert_eq!(state_of(usable_on(&m, &not_added, &mine, true)), "error");
        // 회수된 기기는 오류.
        let gone = DeviceRow {
            usable: false,
            ..mine.clone()
        };
        assert_eq!(state_of(usable_on(&m, &p, &gone, true)), "error");
        // 내용 판정(하네스·이름 꼴)은 옛 판과 같다.
        let bad = LineRow {
            pool_name: Some("Bad/Name".into()),
            ..p.clone()
        };
        assert_eq!(usable_on(&m, &bad, &mine, true), Err(Why::Unusable));
        // 있음 판이 아니면 지금 판정 그대로(첫 기기).
        m.presence = false;
        assert_eq!(usable_on(&m, &p, &mine, true), Err(Why::OtherDevice));
    }

    #[test]
    fn answer_carries_state_per_device() {
        let p = LineRow {
            pool_harness: Some("claude-code".into()),
            pool_name: Some("main".into()),
            cred_owner: Some(OWNER.into()),
            cred_owner_added: true,
            presence: Some(vec![PresenceRow {
                operator_id: D1.into(),
                usable: Some(1),
                capacity: None,
            }]),
            ..line("pool")
        };
        let mut m = mat(vec![p]);
        m.presence = true;
        let v = answer(&m, true);
        let ds = v["lines"][0]["devices"].as_array().unwrap();
        assert_eq!(ds[0]["state"], "present");
        assert_eq!(ds[0]["usable"], true);
        assert_eq!(ds[1]["state"], "absent");
        assert_eq!(ds[1]["why"], "no_pool");
        assert_eq!(Why::LoggedOut.code(), "logged_out");
    }

    #[test]
    fn lines_sql_adds_the_running_devices_to_every_variant() {
        for multi in [false, true] {
            for presence in [false, true] {
                let base = status_sql_of(multi, presence);
                let t = lines_sql(base);
                assert!(t.starts_with("with ag as ("), "{t}");
                assert_eq!(t.matches("'runs', exists").count(), 1);
                assert_eq!(t.matches("'byOwner', ").count(), 1);
                assert!(!base.contains("'byOwner'"));
                assert_eq!(t.matches("'ownDevices', case").count(), 1);
                assert_eq!(t.matches("from basis b where").count(), 2);
                assert!(t.contains("$3::boolean or g.owner_account_id = $2::uuid"));
            }
        }
    }

    #[test]
    fn key_devices_run_is_there_only_when_lines_decide() {
        for (by_owner, want) in [
            (None, None),
            (Some(true), Some(true)),
            (Some(false), Some(false)),
        ] {
            let k = LineRow {
                by_owner,
                ..key(vec![grant(None, false)])
            };
            let v = answer(&mat(vec![k]), true);
            assert_eq!(
                v["lines"][0].get("keyDevicesRun"),
                want.map(Value::from).as_ref()
            );
        }
    }

    #[test]
    fn a_key_line_follows_runs_when_it_is_there() {
        let k = LineRow {
            key_devices: Some(vec![D1.into()]),
            ..key(vec![grant(None, false)])
        };
        let mut m = mat(vec![k.clone()]);
        let at = |m: &Material| usable_on(m, &k, &m.devices[0], true);
        assert_eq!(at(&m), Ok(()));
        // 배정 기기라도 돌지 않으면 열리지 않는다.
        m.devices[0].runs = Some(false);
        assert_eq!(at(&m), Err(Why::DeviceNotAllowed));
        m.devices[0].runs = Some(true);
        assert_eq!(at(&m), Ok(()));
    }

    #[test]
    fn presence_sql_adds_owner_and_live_presence_only() {
        for (multi, sql) in [
            (false, status_sql_of(false, true)),
            (true, status_sql_of(true, true)),
        ] {
            assert!(sql.contains("'presence', true"), "{sql}");
            assert!(sql.contains("'credOwner', c.owner_account_id"));
            assert!(sql.contains("a.added_by = c.owner_account_id"), "{sql}");
            assert!(sql.contains("from credential_presence p join operator po on po.id = p.operator_id and po.revoked_at is null"));
            assert_eq!(sql.contains("'multi', true"), multi);
            // 보는 사람 조건은 그대로다.
            assert!(sql.contains("$3::boolean or g.owner_account_id = $2::uuid"));
        }
        assert_eq!(status_sql_of(false, false), STATUS_SQL);
        assert_eq!(status_sql_of(true, false), status_line_sql());
        assert!(!STATUS_SQL.contains("credential_presence"));
        assert!(LINE_STATUS_PRIVILEGES.contains(&("credential_presence", "SELECT")));
    }

    #[test]
    fn key_follows_the_reveal_chain_order() {
        let m = mat(vec![]);
        let d1 = &m.devices[0];
        let mut k = key(vec![]);
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::NotGranted));
        k.grants = vec![grant(None, true)];
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::GrantSuspended));
        k.grants = vec![grant(Some(D2), false)];
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::GrantOtherDevice));
        k.grants = vec![grant(None, false)];
        assert_eq!(usable_on(&m, &k, d1, true), Ok(()));
        k.secret_owner = Some(OTHER.into());
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::NotOwnAgent));
        let mut nokey = key(vec![grant(None, false)]);
        nokey.secret_id = None;
        assert_eq!(usable_on(&m, &nokey, d1, true), Err(Why::NoKey));
    }

    #[test]
    fn key_with_expired_secret_inactive_owner_or_no_value_is_not_usable() {
        let m = mat(vec![]);
        let (d1, d2) = (&m.devices[0], &m.devices[1]);
        // 지금 판이 없으면 부여·기기가 다 맞아도 못 쓴다 — 기기 판정이 꺼져 있어도 같다.
        let mut k = key(vec![grant(None, false)]);
        k.has_value = false;
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::NoValue));
        assert_eq!(usable_on(&m, &k, d1, false), Err(Why::NoValue));
        // 사슬 순서: 기기 판정이 판 읽기보다 먼저다.
        assert_eq!(usable_on(&m, &k, d2, true), Err(Why::DeviceNotAllowed));
        // 주인 비활성은 부여보다 먼저, 만료는 그보다 먼저.
        let mut k = key(vec![]);
        k.owner_inactive = true;
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::OwnerInactive));
        k.secret_expired = true;
        assert_eq!(usable_on(&m, &k, d1, true), Err(Why::SecretExpired));
    }

    #[test]
    fn unbound_grant_opens_only_on_own_devices_when_gate_is_on() {
        let m = mat(vec![]);
        let k = key(vec![grant(None, false)]);
        // 더한 기기가 남의 것이면 안 열린다(unbound_ok). 기기 판정이 꺼져 있으면 사슬이 기기를 보지 않는다.
        assert_eq!(
            usable_on(&m, &k, &m.devices[1], true),
            Err(Why::DeviceNotAllowed)
        );
        assert_eq!(usable_on(&m, &k, &m.devices[1], false), Ok(()));
        let mine = dev(D2, OWNER, false);
        assert_eq!(usable_on(&m, &k, &mine, true), Ok(()));
        // 그 기기에 묶인 부여는 더한 기기면 열린다(bound_ok).
        let bound = key(vec![grant(Some(D2), false)]);
        assert_eq!(usable_on(&m, &bound, &m.devices[1], true), Ok(()));
    }

    #[test]
    fn grant_scope_summarises() {
        assert_eq!(grant_scope(&line("local")), None);
        assert_eq!(grant_scope(&key(vec![])), Some(("none", None)));
        assert_eq!(
            grant_scope(&key(vec![grant(None, true)])),
            Some(("suspended", Some("definition_changed")))
        );
        assert_eq!(
            grant_scope(&key(vec![grant(None, false)])),
            Some(("all", None))
        );
        let mut g = grant(None, false);
        g.any_channel = false;
        assert_eq!(grant_scope(&key(vec![g])), Some(("channels", None)));
    }

    #[test]
    fn new_thread_line_is_todays_rule() {
        let mut m = mat(vec![line("local")]);
        assert_eq!(
            new_thread_line(&m, &m.devices[0], true),
            Ok(Some("line-local".into()))
        );
        m.lines[0].is_default = false;
        assert_eq!(new_thread_line(&m, &m.devices[0], true), Err("no_default"));
        m.configured = false;
        assert_eq!(new_thread_line(&m, &m.devices[0], true), Ok(None));
    }

    /// 단계 고르기 판 — 맨 앞 줄이 그 기기에 없어도 뒤 풀 줄을 쓸 수 있으면 막힘이 아니다(풀 줄 칩의 판정과 같다).
    #[test]
    fn new_thread_line_with_tiers_looks_at_every_line() {
        let pool = |id: &str, on: &[&str]| LineRow {
            id: id.into(),
            is_default: false,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("main".into()),
            cred_owner: Some(OWNER.into()),
            cred_owner_added: true,
            presence: Some(
                on.iter()
                    .map(|d| PresenceRow {
                        operator_id: (*d).into(),
                        usable: Some(1),
                        capacity: None,
                    })
                    .collect(),
            ),
            ..line("pool")
        };
        let mut first = pool("p1", &[]);
        first.is_default = true;
        let mut m = mat(vec![first, pool("p2", &[D1])]);
        m.presence = true;
        let at = |m: &Material, id: &str| {
            new_thread_line(m, m.devices.iter().find(|d| d.id == id).unwrap(), true)
        };
        assert_eq!(at(&m, D1), Ok(Some("p2".into())));
        assert_eq!(at(&m, D2), Err("no_pool"));
        // 단계 고르기가 꺼져 있으면 지금 규칙(기본 줄 하나) 그대로다.
        m.presence = false;
        assert!(at(&m, D1).is_err());
        m.presence = true;
        m.lines.clear();
        assert_eq!(at(&m, D1), Err("no_default"));
    }

    #[test]
    fn runners_are_added_per_device_without_touching_verdicts() {
        let plain = answer(&mat(vec![line("local")]), true);
        let v = with_runners(plain.clone(), |op| json!({ "state": op }));
        for (a, b) in v["devices"]
            .as_array()
            .unwrap()
            .iter()
            .zip(plain["devices"].as_array().unwrap())
        {
            assert_eq!(a["runner"]["state"], a["operatorId"]);
            assert_eq!(a["newThread"], b["newThread"]);
        }
        assert_eq!(v["lines"], plain["lines"]);
    }

    #[test]
    fn answer_has_no_names_or_addresses() {
        let mut p = line("pool");
        p.pool_name = Some("secret-pool".into());
        let m = mat(vec![p, key(vec![grant(None, false)])]);
        let text = answer(&m, true).to_string();
        assert!(!text.contains("secret-pool"));
        assert!(!text.contains("api.example.com"));
        assert!(text.contains("\"newThread\""));
    }

    #[test]
    fn limit_rule_l1_is_one_rule_for_shadow_and_tier_pick() {
        // 키·기기 없는 로컬: 표지의 기기와 상관없이 모든 기기에 걸린다(D11 — 키 줄 기기 표지를 예전 고르기가 못 읽던 것).
        assert!(limit_hits("key", None, Some("op-1"), "op-2"));
        assert!(limit_hits("key", None, None, "op-2"));
        // 닿지 못함은 키라도 그 기기에만 걸린다.
        assert!(mark_hits("key", "unreachable", Some("op-1"), "op-1"));
        assert!(!mark_hits("key", "unreachable", Some("op-1"), "op-2"));
        assert!(mark_hits("key", "key_cap", Some("op-1"), "op-2"));
        // 기기 없는 로컬(H12-A): 그 기기 표지만 걸린다 — 공유 줄이라 다른 기기의 로컬을 막지 않는다.
        assert!(!limit_hits("local", None, Some("op-1"), "op-2"));
        assert!(limit_hits("local", None, Some("op-2"), "op-2"));
        assert!(limit_hits("local", None, None, "op-2"));
        // 풀·기기 로그인: 기기 없는 표지 또는 그 기기 표지만.
        assert!(limit_hits("pool", Some("op-1"), None, "op-2"));
        assert!(limit_hits("pool", Some("op-1"), Some("op-2"), "op-2"));
        assert!(!limit_hits("pool", Some("op-1"), Some("op-1"), "op-2"));
        assert!(!limit_hits("local", Some("op-1"), Some("op-1"), "op-2"));
        // 단계 고르기의 SQL 이 같은 「안 묶인 줄」 조건을 쓴다. 그림자는 이 함수를 쓴다.
        assert!(super::super::cred_tier::TIER_SQL.contains(UNBOUND_SQL));
        assert!(LIMITS_SQL.contains("lm.operator_id::text"));
    }

    #[test]
    fn limit_marks_ride_on_the_answer_without_touching_the_verdict() {
        let mut second = line("pool");
        second.id = "line-b".into();
        second.is_default = false;
        let m = mat(vec![line("local"), second]);
        let plain = answer(&m, true);
        let mark = |id: &str, reason: &str| LimitRow {
            credential_id: id.into(),
            reason: reason.into(),
            until_ms: 1_796_396_400_000,
            operator_id: None,
        };
        // 안 읽었으면 표지 칸이 없고 `limits: false` — 「한도 없음」과 가른다.
        let off = with_limits(plain.clone(), None);
        assert_eq!(off["limits"], false);
        assert!(off["lines"][0].get("limit").is_none());
        // 읽었는데 표지가 없으면 `limits: true` 만.
        let none = with_limits(plain.clone(), Some(&[]));
        assert_eq!(none["limits"], true);
        assert!(none["lines"][0].get("limit").is_none());
        // 표지가 선 줄만 싣는다. 답에 없는 줄·모르는 까닭은 안 싣는다.
        let rows = [
            mark("line-local", "quota"),
            mark("line-b", "mystery"),
            mark("not-in-answer", "quota"),
            mark("line-b", "key_cap"),
        ];
        let v = with_limits(plain.clone(), Some(&rows));
        assert_eq!(v["lines"][0]["limit"]["reason"], "quota");
        assert_eq!(
            v["lines"][0]["limit"]["until"],
            crate::core::msg_post::iso_ms(1_796_396_400_000)
        );
        assert!(v["lines"][1].get("limit").is_none());
        assert!(!v.to_string().contains("not-in-answer"));
        // 판정 칸은 그대로다 — 표지는 표시뿐이다.
        for i in 0..2 {
            assert_eq!(v["lines"][i]["devices"], plain["lines"][i]["devices"]);
        }
        assert_eq!(v["devices"], plain["devices"]);
    }

    #[test]
    fn limit_mark_of_a_pool_no_device_can_use_is_not_sent() {
        let named = |kind: &str, id: &str| {
            let mut l = line(kind);
            l.id = id.into();
            l
        };
        let mark = |id: &str| LimitRow {
            credential_id: id.into(),
            reason: "quota".into(),
            until_ms: 1_796_396_400_000,
            operator_id: None,
        };
        let rows = [mark("line-pool"), mark("line-key")];
        let marked = |m: &Material| {
            let plain = answer(m, true);
            let v = with_limits(plain.clone(), Some(&rows));
            assert_eq!(v["limits"], true);
            for i in 0..2 {
                assert_eq!(v["lines"][i]["devices"], plain["lines"][i]["devices"]);
            }
            let usable = |i: usize| {
                let ds = v["lines"][i]["devices"].as_array().unwrap();
                ds.iter().any(|d| d["usable"] == true)
            };
            let has = |i: usize| v["lines"][i].get("limit").is_some();
            ((usable(0), has(0)), (usable(1), has(1)))
        };
        // 부여 없는 키 줄은 어느 기기에서도 못 쓰지만 표지는 그대로 싣는다 — 키 한도는 키에 붙는다.
        let mut pool = named("pool", "line-pool");
        pool.operator_id = Some(D1.into());
        pool.operator_live = true;
        pool.owner_added = true;
        pool.pool_harness = Some("claude-code".into());
        pool.pool_name = Some("main".into());
        let m = mat(vec![pool, named("key", "line-key")]);
        assert_eq!(marked(&m), ((true, true), (false, true)));
        // 쓸 수 있는 기기가 하나도 없는 풀 줄은 까닭도 풀리는 때도 싣지 않는다.
        let mut off = m;
        for d in &mut off.devices {
            d.usable = false;
        }
        assert_eq!(marked(&off), ((false, false), (false, true)));
        // 기기가 아예 없어도 같다.
        off.devices.clear();
        assert_eq!(marked(&off), ((false, false), (false, true)));
    }

    #[test]
    fn device_bound_lines_carry_only_marks_that_hit_a_usable_device() {
        const D3: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let mut pool = line("pool");
        pool.operator_id = Some(D1.into());
        pool.operator_live = true;
        pool.owner_added = true;
        pool.pool_harness = Some("claude-code".into());
        pool.pool_name = Some("main".into());
        // 로컬은 D1 만, 풀도 D1 만 쓸 수 있다. 키는 아무 데서도 못 쓴다.
        let mut m = mat(vec![line("local"), pool, line("key")]);
        m.devices[1].usable = false;
        let plain = answer(&m, true);
        let mark = |id: &str, op: Option<&str>, until_ms: i64| LimitRow {
            credential_id: id.into(),
            reason: "quota".into(),
            until_ms,
            operator_id: op.map(Into::into),
        };
        let (early, late) = (1_796_396_400_000, 1_796_400_000_000);
        let until = |rows: &[LimitRow]| -> Vec<Value> {
            let v = with_limits(plain.clone(), Some(rows));
            assert_eq!(v["devices"], plain["devices"]);
            (0..3)
                .map(|i| v["lines"][i]["limit"]["until"].clone())
                .collect()
        };
        let iso = |ms: i64| Value::from(crate::core::msg_post::iso_ms(ms));
        let ids = ["line-local", "line-pool", "line-key"];
        // 목록에 없는 기기(D3)·목록에 있지만 못 쓰는 기기(D2)의 표지는 로컬·풀 줄에 안 실린다. 키 줄은 기기를 안 가린다.
        for op in [D2, D3] {
            let rows = ids.map(|id| mark(id, Some(op), early));
            assert_eq!(until(&rows), [Value::Null, Value::Null, iso(early)]);
        }
        // 쓸 수 있는 기기의 표지는 실린다 — 다른 기기의 표지가 앞에 있어도 그 표지가 아니라 이것이다.
        let rows = [
            mark("line-local", Some(D3), early),
            mark("line-pool", Some(D2), early),
            mark("line-local", Some(D1), late),
            mark("line-pool", Some(D1), late),
        ];
        assert_eq!(until(&rows), [iso(late), iso(late), Value::Null]);
        // 기기가 안 적힌 표지는 모든 기기에 걸린다.
        let rows = ids.map(|id| mark(id, None, early));
        assert_eq!(until(&rows), [iso(early), iso(early), iso(early)]);
    }

    #[test]
    fn limit_read_is_select_only_live_marks_of_the_agents_list() {
        assert_eq!(
            LINE_LIMIT_PRIVILEGES,
            &[("exec_credential_limit", "SELECT")]
        );
        assert!(LIMITS_SQL.contains("lm.until > now()"));
        assert!(
            LIMITS_SQL.contains("a.agent_id = $1::uuid and a.credential_id = lm.credential_id")
        );
        // 줄 상태 권한에는 넣지 않는다 — 그 표 권한이 없다고 줄 상태 읽기(와 AG4)가 꺼지면 안 된다.
        assert!(
            LINE_STATUS_PRIVILEGES
                .iter()
                .all(|(t, _)| !t.starts_with("exec_credential_limit"))
        );
    }

    #[test]
    fn privileges_are_read_only_and_sql_filters_by_viewer() {
        assert!(LINE_STATUS_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        assert!(STATUS_SQL.contains("$3::boolean or g.owner_account_id = $2::uuid"));
        assert!(!STATUS_SQL.contains("secret_name"));
        assert!(!STATUS_SQL.contains("x.name"));
    }
}
