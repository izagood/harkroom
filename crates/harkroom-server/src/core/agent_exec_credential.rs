//! CR2 — 그 턴이 쓸 **실행 자격 줄**을 서버가 고르는 순서와 스레드 고정.
//!
//! `agent_combo_credential` 의 두 길(`GET /agent/exec-combo` · `POST /agent/exec-combo/credential`)이 이 모듈로 자격을 고른다.
//! 길·몸의 꼴은 그대로다(`kind: "pool"|"key"|"none"`) — 오퍼레이터는 고치지 않아도 읽는다.
//!
//! 고르는 순서(한 문장으로 읽어 한 번에 판정한다 — [`RESOLVE_SQL`] · [`judge`]):
//! 1. 그 스레드에 고정된 자격(`thread_agent_credential`)이 있으면 **그것만** 본다. 자격 줄이 지워져 비었으면 막는다.
//! 2. 없으면 에이전트의 기본 자격(`agent_exec_credential.is_default`).
//! 3. 그것도 없으면: 한 번도 설정하지 않은 에이전트만 로컬(`kind: none`)이다. 설정한 적이 있으면(표지) 막는다.
//!
//! 고른 줄은 **하나**다. 그 줄이 막히면 그 턴을 막는다 — 허용 목록의 다음 줄이나 로컬로 넘어가지 않는다.
//! - 허용 목록에 없으면 `combo_not_allowed`. 하네스가 안 맞거나 줄이 쓸 수 없으면 `combo_unusable`.
//! - 풀 줄은 **이 턴의 오퍼레이터가 그 줄의 오퍼레이터이고**(폐기되지 않았고) 줄의 하네스가 에이전트 하네스와 같을 때만 고른다.
//!   같은 이름의 풀이 다른 기기에 있어도 그 기기의 구독으로 돌지 않는다.
//! - 오퍼레이터가 아직 읽지 못하는 종류(지금은 `claude-code` 가 아닌 하네스의 풀)는 막는다. `none` 으로 낮춰 보내지 않는다 —
//!   `none` 은 로컬로 해석된 것뿐이다.
//! - 키 줄은 여기서 주소·비밀 id 까지만 본다. 값은 `agent_secret_reveal` 의 거절 사슬을 그대로 지나야 열린다
//!   (`not_granted`·`wrong_channel` 로 막히면 그 턴은 막힌다).
//!
//! 고정(`thread_agent_credential`):
//! - 턴이 저절로 고정 줄을 적지 않는다 — 적는 것은 사람([`super::thread_credential`])뿐이다. 예전에 턴이 적은
//!   줄(`set_by_kind = 'turn'`)은 마이그레이션 262 가 지웠다. 앞 판으로 되돌린 사이 다시 생겼으면 위 1 의 고정 줄로 읽는다.
//! - 에이전트가 부르면서 고르던 길은 걷었다. 그 줄(`set_by_kind = 'agent'`)은 마이그레이션 270 이 지웠다.
use super::exec_credential::{EmptyList, empty_list, pool_name_ok};
use serde_json::Value;
use sqlx::PgPool;
use std::sync::OnceLock;

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 새 해석을 켠다(프로세스에 한 번) — `main.rs` 가 권한을 다 본 뒤 부른다. 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 켜졌을 때의 쓰기 풀. 안 켜졌으면 `None` — 그때 자격 고르기(`credentialId`)·자격 목록은 없는 것으로 답한다.
pub fn pool() -> Option<&'static PgPool> {
    POOL.get()
}

/// 쓰기 풀이 더 쓰는 권한(값 사슬의 칸은 `agent_secret_reveal::privileges`). homelab GRANT 와 같아야 한다.
pub const AGENT_EXEC_CREDENTIAL_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_agent_credential", "SELECT"),
    ("thread_agent_credential", "INSERT"),
    ("exec_credential", "SELECT"),
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential_set", "SELECT"),
    ("operator.id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
    // 풀 줄의 허용 줄은 그 기기 주인이 넣은 것만 센다.
    ("operator.owner_account_id", "SELECT"),
    ("exec_key_link.id", "SELECT"),
    ("exec_key_link.base_url", "SELECT"),
    ("exec_key_link.secret_id", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    // 이 연결용으로 고른 스레드 모델.
    ("thread_agent_model", "SELECT"),
    ("message.id", "SELECT"),
    ("message.channel_id", "SELECT"),
    // 기동 답의 고정 조건(뿌리 글 · 그 채널 멤버).
    ("message.thread_root_id", "SELECT"),
    ("message.deleted_at", "SELECT"),
    ("channel_member.channel_id", "SELECT"),
    ("channel_member.account_id", "SELECT"),
];

/// 오퍼레이터가 풀 답(`kind: "pool"` + 이름)을 읽을 줄 아는 하네스. 그 밖의 하네스의 풀 줄은 막는다(낮춰 보내지 않는다).
/// codex 는 C2 부터 — 러너가 codex 풀 계정을 턴마다 바꿔 돌린다(C1b). 그 줄의 「있음」은 hello `poolHarnesses` 에 codex 를 실은
/// 기기에만 선다([`super::operator_pools::turn_pool_harnesses`]). 옛 러너는 codex 턴에 풀이 정해져 오면 턴을 실패로 닫는다.
pub const POOL_ANSWER_HARNESSES: &[&str] =
    &["claude-code", "codex", "opencode", "kilo", "pi", "grok"];

/// 그 (에이전트, 스레드)의 자격 줄과 판정 재료를 한 문장으로 읽는다. **언제나 한 줄**이 나온다.
/// `$1` 에이전트 · `$2` 스레드 뿌리(없으면 null — 고정 줄을 보지 않는다) · `$3` 이 물음을 보낸 오퍼레이터.
/// 로컬 줄에는 두 꼴이 있다: 기기 없는 옛 줄(`operator_id` null — 「턴이 도는 기기의 로그인」)과 기기 로그인 줄
/// (`operator_id` = 그 기기). 기기 로그인 줄은 풀 줄과 같은 조건(그 기기 주인이 넣음 · 이 턴의 기기)으로만 고른다.
/// 한 번도 설정하지 않은 에이전트(`unset`)는 이 턴의 기기 줄 → 옛 줄 순으로만 고른다(다른 기기 줄은 고르지 않는다).
/// `allowed` — 허용 목록에 있는 줄. **풀 줄은 그 허용 줄을 그 기기의 주인이 넣었을 때만** 센다(허용 넣기와 같은 조건을 내줄 때
/// 한 번 더 본다 — 조건이 생기기 전에 들어간 줄·기기 주인이 바뀐 뒤 남은 줄이 풀리지 않게).
pub const RESOLVE_SQL: &str = "with a as ( \
         select coalesce((select g.harness from agent_config g where g.account_id = $1::uuid), 'claude-code') as harness, \
                exists (select 1 from agent_exec_credential_set s where s.agent_id = $1::uuid) as configured \
       ), pin as ( \
         select p.credential_id from thread_agent_credential p \
          where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid \
       ), pick as ( \
         select credential_id, 'pin' as src from pin \
         union all \
         select d.credential_id, 'default' from agent_exec_credential d, a \
          where d.agent_id = $1::uuid and d.is_default and a.configured and not exists (select 1 from pin) \
         union all \
         select u.id, 'unset' from a, lateral ( \
           select c.id from exec_credential c \
            where c.kind = 'local' and (c.operator_id is null or c.operator_id::text = $3::text) \
              and (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses)) \
            order by (c.operator_id is null), c.id limit 1) u \
          where not a.configured and not exists (select 1 from pin) \
       ) \
       select k.src, c.id::text, c.kind, a.harness, a.configured, \
              (c.id is not null and (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses))) as harness_ok, \
              (c.id is not null and ((c.kind = 'local' and not a.configured) or exists ( \
                 select 1 from agent_exec_credential x where x.agent_id = $1::uuid and x.credential_id = c.id \
                    and (c.kind not in ('pool', 'local') or (c.kind = 'local' and c.operator_id is null) \
                         or exists (select 1 from operator w \
                          where w.id = c.operator_id and w.owner_account_id = x.added_by))))) as allowed, \
              c.operator_id::text, \
              coalesce((select o.revoked_at is null from operator o where o.id = c.operator_id), false) as operator_live, \
              c.pool_harness, c.pool_name, l.base_url, l.secret_id::text, \
              (select m.channel_id::text from message m where m.id = $2::uuid) as channel, \
              coalesce((select t.model from thread_agent_model t where t.agent_id = $1::uuid and t.thread_root_id = $2::uuid \
                          and t.credential_id = c.id and t.harness = a.harness), \
                       (select x.model from agent_exec_credential x where x.agent_id = $1::uuid and x.credential_id = c.id)) as line_model, \
              coalesce((select x.needs_model from agent_exec_credential x where x.agent_id = $1::uuid and x.credential_id = c.id), false) as needs_model, \
              l.env::text as key_env, l.command::text as key_command, \
              (c.kind is distinct from 'key' or coalesce($3::text = any (exec_key_devices($1::uuid, c.id)::text[]), true)) as key_device \
         from a \
         left join pick k on true \
         left join exec_credential c on c.id = k.credential_id \
         left join exec_key_link l on l.id = c.key_link_id \
        limit 1";

/// 어디서 고른 줄인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 그 스레드에 고정된 줄.
    Pin,
    /// 에이전트의 기본 자격.
    Default,
    /// 한 번도 설정하지 않은 에이전트 — 로컬 줄.
    Unset,
    /// X3a — 임대 발급 때 고른 줄(임대 값을 읽기만 한다).
    Lease,
}

/// [`RESOLVE_SQL`] 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// 고른 줄이 없으면 None(기본 없음·빈 목록).
    pub source: Option<Source>,
    /// 자격 줄 id — 고정 줄의 자격이 지워졌으면 None.
    pub id: Option<String>,
    pub kind: Option<String>,
    /// 에이전트의 지금 하네스.
    pub harness: String,
    /// 「설정함」 표지.
    pub configured: bool,
    pub harness_ok: bool,
    pub allowed: bool,
    pub operator_id: Option<String>,
    pub operator_live: bool,
    pub pool_harness: Option<String>,
    pub pool_name: Option<String>,
    pub base_url: Option<String>,
    pub secret_id: Option<String>,
    /// 이 연결의 모델 — 이 스레드에서 이 연결용으로 고른 것, 없으면 연결 줄에 적힌 것(migration 335). 없으면 [`super::model_pair`] 가
    /// 나머지 차례를 본다.
    pub line_model: Option<String>,
    /// 직접 정한 주소의 키를 새로 준 줄이라 모델을 골라야 쓴다([`Row::lacks_model`]).
    pub needs_model: bool,
    /// 키 연결의 추가 env — jsonb 글 그대로(판정 때 다시 본다).
    pub key_env: Option<String>,
    /// 사람이 고친 claude 명령 — jsonb 글 그대로(판정 때 다시 본다). 고치지 않았으면 `None`.
    pub key_command: Option<String>,
    /// 키 줄이면 이 물음을 보낸 기기가 그 키를 쓸 기기인가(`exec_key_devices`, migration 327). 그 밖의 줄은 참.
    pub key_device: bool,
    /// 그 스레드 뿌리 글의 채널.
    pub channel: Option<String>,
}

impl Row {
    /// 모델을 고르기 전이라 아직 못 쓰는 줄인가.
    pub fn lacks_model(&self) -> bool {
        self.needs_model && self.line_model.as_deref().is_none_or(str::is_empty)
    }
}

/// 고른 자격.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    /// 이 기기 로컬 — 오퍼레이터에는 `kind: none`. `id` 는 로컬 줄(없으면 고정하지 못한다).
    Local { id: Option<String> },
    /// 구독 풀 — 이름만.
    Pool { id: String, name: String },
    /// 키 연결 — 주소와 서버가 고른 비밀 id(값은 아직 아니다).
    Key {
        id: String,
        base_url: String,
        secret_id: String,
        /// 커스텀 줄의 모델(없으면 `None`).
        model: Option<String>,
        /// 커스텀 줄의 추가 env — 봉인된 채다. 값 사슬을 지난 턴 답에서만 연다.
        env: super::exec_key_enter::StoredEnv,
        /// 사람이 고친 claude 명령.
        command: harkroom_proto::exec_key_command::KeyCommand,
    },
}

impl Chosen {
    pub fn id(&self) -> Option<&str> {
        match self {
            Chosen::Local { id } => id.as_deref(),
            Chosen::Pool { id, .. } | Chosen::Key { id, .. } => Some(id),
        }
    }
}

/// 고른 줄을 쓸 수 없다 — 그 턴을 세우지 않는다(다음 줄·로컬로 대신 돌리지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// 그 스레드가 임대의 채널에 있지 않다.
    ThreadMismatch,
    /// 설정한 적이 있는데 고를 줄이 없다(목록이 비었거나 기본이 없다).
    Blocked,
    /// 고정된 줄의 자격이 지워졌다.
    Gone,
    /// 에이전트의 허용 목록에 없다.
    NotAllowed,
    /// 그 줄을 이 에이전트의 하네스로 쓸 수 없다.
    HarnessMismatch,
    /// 풀 줄이 이 턴의 오퍼레이터 것이 아니다(또는 그 오퍼레이터가 폐기됐다).
    WrongOperator,
    /// 키 줄을 쓸 기기로 고르지 않은 기기다.
    KeyDevice,
    /// 오퍼레이터가 아직 읽지 못하는 종류다 — 낮춰 보내지 않고 막는다.
    Unsupported,
    /// 줄의 내용이 쓸 수 없다(비밀이 지워짐·주소 꼴·이름 꼴·모르는 종류).
    Unusable,
    /// 남은 줄이 모두 그 턴의 모델을 쓸 수 없다([`super::cred_tier::settle_exhausted`]). 옛 러너는 모르는 코드를 「꽉 참」으로 읽고
    /// 계속 다시 물으므로 아는 코드로 낸다 — 모델과 연결 이름은 실패 글을 세울 때 서버가 적는다.
    ModelMismatch,
    /// 「꼭 이 연결로」 지정한 줄을 쓸 수 없다([`super::run_pick`]). 까닭은 실패 글을 세울 때 서버가 적는다.
    TurnPick,
}

impl Denial {
    /// 그 줄은 이 기기의 것이 아니다 — 다른 기기의 구독이거나, 쓸 기기로 고르지 않은 키다.
    pub fn off_device(self) -> bool {
        matches!(self, Denial::WrongOperator | Denial::KeyDevice)
    }

    /// 오퍼레이터·러너에 나가는 코드. 러너가 사람에게 실패로 보이는 고정 목록의 코드만 쓴다
    /// (`harkroom-runner` 의 `SLOT_REFUSAL_CODES` · `harkroom-proto` 의 `PROVIDER_LANE_FAILURE_CODES`).
    /// 키 줄의 `not_granted`·`wrong_channel` 은 여기가 아니라 값 사슬(`RevealDenial`)이 그 코드 그대로 낸다.
    /// 어느 코드에도 주소·비밀 이름·자격 줄 이름은 실리지 않는다.
    pub fn code(self) -> &'static str {
        match self {
            Denial::ThreadMismatch => "combo_thread_mismatch",
            Denial::NotAllowed => "combo_not_allowed",
            // 설정한 자격이 비었거나 고정된 줄이 지워졌다 — 사람이 다시 골라야 풀린다.
            Denial::Blocked | Denial::Gone => "credential_blocked",
            Denial::HarnessMismatch
            | Denial::WrongOperator
            | Denial::KeyDevice
            | Denial::Unsupported
            | Denial::Unusable
            | Denial::ModelMismatch
            | Denial::TurnPick => "combo_unusable",
        }
    }

    /// 측정 줄(`startup_pick` 의 `reason`)에만 적는 세부 까닭 — [`Denial::code`] 가 한 코드로 합치는 것을 가른다.
    /// 오퍼레이터·러너에는 나가지 않는다. 고정 글자뿐이라 이름·주소·기기는 실리지 않는다.
    pub fn reason(self) -> &'static str {
        match self {
            Denial::ThreadMismatch => "thread_mismatch",
            Denial::Blocked => "no_default",
            Denial::Gone => "pin_gone",
            Denial::NotAllowed => "not_allowed",
            Denial::HarnessMismatch => "harness_mismatch",
            Denial::WrongOperator => "wrong_operator",
            Denial::KeyDevice => "key_device",
            Denial::Unsupported => "unsupported",
            Denial::Unusable => "unusable",
            Denial::ModelMismatch => "model_mismatch",
            Denial::TurnPick => "turn_pick",
        }
    }
}

/// 한 번의 판정. `lease_channel` 은 턴 답에서만 준다(기동 답에는 임대가 없다). `operator_id` 는 이 물음을 보낸 오퍼레이터다.
pub fn judge(row: &Row, operator_id: &str, lease_channel: Option<&str>) -> Result<Chosen, Denial> {
    if let Some(ch) = lease_channel
        && row.channel.as_deref() != Some(ch)
    {
        return Err(Denial::ThreadMismatch);
    }
    if row.source.is_none() {
        // 고른 줄이 없다 — 한 번도 설정하지 않았을 때만 로컬이다(로컬 줄 자체가 없는 DB 도 여기로 온다).
        return match empty_list(row.configured) {
            EmptyList::Local => Ok(Chosen::Local { id: None }),
            EmptyList::Blocked => Err(Denial::Blocked),
        };
    }
    let (Some(id), Some(kind)) = (row.id.clone(), row.kind.as_deref()) else {
        // 고정 줄은 남았는데 자격 줄이 지워졌다.
        return Err(Denial::Gone);
    };
    if !row.allowed {
        return Err(Denial::NotAllowed);
    }
    if !row.harness_ok {
        return Err(Denial::HarnessMismatch);
    }
    match kind {
        // 한 번도 설정하지 않은 에이전트의 로컬은 `allowed` 가 이미 봤다. 설정한 에이전트는 로컬을 명시로 넣어야 한다.
        // 기기 로그인 줄(`operator_id` 있음)은 그 기기의 턴에서만 — 다른 기기면 풀 줄처럼 `WrongOperator` 다
        // (`Local { id: None }` 으로 낮추지 않는다).
        "local" => {
            if row.operator_id.is_some()
                && (row.operator_id.as_deref() != Some(operator_id) || !row.operator_live)
            {
                return Err(Denial::WrongOperator);
            }
            Ok(Chosen::Local { id: Some(id) })
        }
        "pool" => {
            if row.operator_id.as_deref() != Some(operator_id) || !row.operator_live {
                return Err(Denial::WrongOperator);
            }
            let Some(h) = row.pool_harness.as_deref() else {
                return Err(Denial::Unusable);
            };
            if h != row.harness {
                return Err(Denial::HarnessMismatch);
            }
            if !POOL_ANSWER_HARNESSES.contains(&h) {
                return Err(Denial::Unsupported);
            }
            match row.pool_name.as_deref() {
                Some(n) if pool_name_ok(n) => Ok(Chosen::Pool {
                    id,
                    name: n.to_owned(),
                }),
                _ => Err(Denial::Unusable),
            }
        }
        "key" => {
            // 사람이 고른 기기에서만 — 발급 뒤에 목록에서 뺐으면 여기서 막힌다.
            if !row.key_device {
                return Err(Denial::KeyDevice);
            }
            // 모델을 고르기 전에는 쓰지 않는다. 고르기 전 줄은 단계 고르기가 이미 비켜 가고, 여기는 그 밖의 길이다.
            if row.lacks_model() {
                return Err(Denial::ModelMismatch);
            }
            // 주소는 저장할 때 본 규칙을 내줄 때 한 번 더 본다(DB 를 직접 고친 값이 나가지 않게).
            let url = row
                .base_url
                .as_deref()
                .and_then(super::exec_combo::base_url_ok);
            // 모델·추가 env 도 저장할 때 본 규칙을 다시 본다 — 어긋나면 그 줄을 쓰지 않는다(일부만 붙이지 않는다).
            let model = match row.line_model.as_deref() {
                None => Ok(None),
                Some(m) if harkroom_proto::exec_key_env::model_ok(m) => Ok(Some(m.to_owned())),
                Some(_) => Err(()),
            };
            let env = super::exec_key_enter::StoredEnv::read(row.key_env.as_deref()).ok_or(());
            let command = harkroom_proto::exec_key_command::read(row.key_command.as_deref());
            match (url, row.secret_id.clone(), model, env, command) {
                (Some(base_url), Some(secret_id), Ok(model), Ok(env), Ok(command)) => {
                    Ok(Chosen::Key {
                        id,
                        base_url,
                        secret_id,
                        model,
                        env,
                        command,
                    })
                }
                _ => Err(Denial::Unusable),
            }
        }
        _ => Err(Denial::Unusable),
    }
}

fn s(v: &str) -> String {
    Value::String(v.to_owned()).to_string()
}

/// 기동 답·로컬/풀의 턴 답. 키여도 주소·비밀 id 는 싣지 않는다. 로컬은 지금까지의 「조합 없음」과 글자까지 같다.
pub fn kind_body(c: &Chosen) -> String {
    match c {
        Chosen::Local { .. } => super::agent_combo_credential::NONE_BODY.to_owned(),
        Chosen::Pool { id, name } => format!(
            "{{\"comboId\":null,\"credentialId\":{},\"kind\":\"pool\",\"accountPool\":{}}}",
            s(id),
            s(name)
        ),
        Chosen::Key { id, .. } => format!(
            "{{\"comboId\":null,\"credentialId\":{},\"kind\":\"key\",\"accountPool\":null}}",
            s(id)
        ),
    }
}

/// [`kind_body`] 에 고른 줄의 하네스를 싣는다(H4, 서버 하네스 이름 — 오퍼레이터가 고정 표로만 옮긴다). 로컬·하네스 없음은
/// [`kind_body`] 그대로다(옛 오퍼레이터는 모르는 칸을 읽지 않는다).
pub fn kind_body_with_harness(c: &Chosen, harness: Option<&str>) -> String {
    let body = kind_body(c);
    match (c, harness) {
        (Chosen::Local { .. }, _) | (_, None) => body,
        (_, Some(h)) => format!("{},\"harness\":{}}}", &body[..body.len() - 1], s(h)),
    }
}

/// 키 줄의 턴 답 — `{"comboId":null,"credentialId","kind":"key","baseUrl",["model",]["env",]["command",]"secret":{…},"valueBase64"}`.
/// 모델·추가 env 는 커스텀 줄에 있을 때만 싣는다(공급자 표 줄의 답 모양은 그대로).
pub fn key_body(
    id: &str,
    base_url: &str,
    model: Option<&str>,
    env: &harkroom_proto::exec_key_env::ExtraEnv,
    command: &harkroom_proto::exec_key_command::KeyCommand,
    reveal: &str,
) -> zeroize::Zeroizing<String> {
    let mut extra = String::new();
    if let Some(m) = model {
        extra.push_str(&format!("\"model\":{},", s(m)));
    }
    if !env.is_empty() {
        extra.push_str(&format!("\"env\":{},", env.to_json()));
    }
    // 이 칸을 모르는 오퍼레이터는 읽지 않고 기본 명령으로 돈다 — 키 격리도 켜진 채다.
    if !command.is_default() {
        extra.push_str(&format!("\"command\":{},", command.to_json()));
    }
    // `reveal` 은 `{` 로 시작하는 객체다 — 앞 칸을 붙여 한 객체로 만든다.
    zeroize::Zeroizing::new(format!(
        "{{\"comboId\":null,\"credentialId\":{},\"kind\":\"key\",\"baseUrl\":{},{}{}",
        s(id),
        s(base_url),
        extra,
        &reveal[1..]
    ))
}

fn source_of(s: Option<&str>) -> Option<Source> {
    match s? {
        "pin" => Some(Source::Pin),
        "default" => Some(Source::Default),
        "unset" => Some(Source::Unset),
        "lease" => Some(Source::Lease),
        _ => None,
    }
}

/// 스위치(`HARKROOM_KEY_DEVICES`)가 막는 값이 아니면 고르지 않은 기기도 그대로 두고, `shadow` 면 막았을 것을 적는다.
fn on_device(mut row: Row, agent_id: &str, operator_id: &str) -> Row {
    if !row.key_device && !super::exec_line_device::enforced() {
        super::exec_line_device::note_would_deny(agent_id, operator_id, row.id.as_deref(), "turn");
        row.key_device = true;
    }
    row
}

const KEY_OPEN: &str = "::text[]), true)) as key_device";
const KEY_CHOSEN: &str = "::text[]), false)) as key_device";

/// 도는 기기를 줄에서 정하면([`super::run_device::on`]) 아직 기기를 안 고른 키 줄을 쓸 수 없는 것으로 읽는 판, 아니면 그대로.
fn on_lines(base: &'static str, cell: &'static OnceLock<String>) -> &'static str {
    if super::run_device::on() {
        cell.get_or_init(|| base.replace(KEY_OPEN, KEY_CHOSEN))
    } else {
        base
    }
}

/// [`RESOLVE_SQL`] 을 읽는다.
pub async fn resolve(
    pool: &PgPool,
    agent_id: &str,
    thread_root_id: Option<&str>,
    operator_id: &str,
) -> sqlx::Result<Row> {
    let mut c = pool.acquire().await?;
    resolve_on(&mut c, agent_id, thread_root_id, operator_id).await
}

/// [`resolve`] 를 주어진 연결(트랜잭션)에서 읽는다.
pub async fn resolve_on(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: Option<&str>,
    operator_id: &str,
) -> sqlx::Result<Row> {
    static LINES: OnceLock<String> = OnceLock::new();
    let r = sqlx::query(on_lines(RESOLVE_SQL, &LINES))
        .bind(agent_id)
        .bind(thread_root_id)
        .bind(operator_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(on_device(row_of(&r)?, agent_id, operator_id))
}

/// X3a — 임대에 적힌 자격 줄(`$4`) 하나를 [`RESOLVE_SQL`] 과 같은 판정 재료로 읽는다(고르지 않는다 — 읽기만).
/// 허용 목록·기기 주인·하네스·채널은 지금 값으로 다시 본다(발급 뒤 목록에서 빠졌거나 기기가 폐기됐으면 막힌다).
pub async fn resolve_id_on(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    thread_root_id: &str,
    operator_id: &str,
    credential_id: &str,
) -> sqlx::Result<Row> {
    // H2 — 줄 하네스 판(하네스 고르기 켜짐)이면 임대 줄을 **그 줄의 하네스**로 판정한다(codex 줄 임대가 기본 하네스로 막히지 않게).
    let multi = super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    );
    static LINE: OnceLock<String> = OnceLock::new();
    static PLAIN: OnceLock<String> = OnceLock::new();
    let sql = if multi {
        on_lines(resolve_id_line_sql(), &LINE)
    } else {
        on_lines(resolve_id_sql(), &PLAIN)
    };
    let r = sqlx::query(sql)
        .bind(agent_id)
        .bind(thread_root_id)
        .bind(operator_id)
        .bind(credential_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(on_device(row_of(&r)?, agent_id, operator_id))
}

/// 기본 하네스 식 — [`RESOLVE_SQL`]·[`PICK_ALLOWED_SQL`] 의 `a.harness`.
pub(crate) const DEFAULT_HARNESS_EXPR: &str =
    "coalesce((select g.harness from agent_config g where g.account_id = $1::uuid), 'claude-code')";

/// 그 허용 줄(`$1` 에이전트 · `{cred}` 자격)의 하네스(비면 기본 하네스)가 에이전트 하네스 집합 안인가(H2 security #3).
pub(crate) fn line_in_set_expr(cred: &str) -> String {
    format!(
        "(not exists (select 1 from agent_exec_credential lx where lx.agent_id = $1::uuid and lx.credential_id = {cred} and lx.harness is not null) \
           or exists (select 1 from agent_exec_credential lx join agent_harness ah on ah.agent_id = lx.agent_id and ah.harness = lx.harness \
                       where lx.agent_id = $1::uuid and lx.credential_id = {cred}) \
           or (not exists (select 1 from agent_harness ah where ah.agent_id = $1::uuid) \
               and exists (select 1 from agent_exec_credential lx where lx.agent_id = $1::uuid and lx.credential_id = {cred} \
                            and lx.harness = {DEFAULT_HARNESS_EXPR})))"
    )
}

/// 그 허용 줄의 하네스 식(비면 기본 하네스).
pub(crate) fn line_harness_expr(cred: &str) -> String {
    format!(
        "coalesce((select lx.harness from agent_exec_credential lx where lx.agent_id = $1::uuid and lx.credential_id = {cred}), \
                  {DEFAULT_HARNESS_EXPR})"
    )
}

/// H2 — [`resolve_id_sql`] 의 **줄 하네스** 판. `a.harness` = 임대 줄(`$4`)의 하네스, 줄 하네스가 집합 밖이면 `harness_ok` 거짓.
/// 하네스 고르기(`CRED_TIER=on` ∧ [`super::cred_tier::HARNESS_PICK_PRIVILEGES`])가 켜졌을 때만 쓴다.
pub fn resolve_id_line_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let base = resolve_id_sql();
        let head = format!("select {DEFAULT_HARNESS_EXPR} as harness,");
        assert!(base.contains(&head), "RESOLVE_SQL a.harness");
        let ok = "(c.id is not null and (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses))) as harness_ok";
        assert!(base.contains(ok), "RESOLVE_SQL harness_ok");
        base.replacen(
            &head,
            &format!(
                "select {} as harness, {} as in_set,",
                line_harness_expr("$4::uuid"),
                line_in_set_expr("$4::uuid")
            ),
            1,
        )
        .replacen(
            ok,
            "(c.id is not null and a.in_set and (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses))) as harness_ok",
            1,
        )
    })
}

/// 지금 쓸 허용 판정 문장 — 하네스 고르기가 켜졌으면 줄 하네스 판.
pub fn pick_allowed_sql() -> &'static str {
    if super::cred_tier::multi_of(
        super::cred_tier::mode(),
        super::cred_tier::harness_pick_enabled(),
    ) {
        pick_allowed_line_sql()
    } else {
        PICK_ALLOWED_SQL
    }
}

/// H2 — [`PICK_ALLOWED_SQL`] 의 줄 하네스 판: 그 줄의 하네스로 보고, 집합 밖이면 거짓.
pub fn pick_allowed_line_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select ((cardinality(c.harnesses) = 0 or {} = any (c.harnesses)) and {}) \
               from agent_exec_credential x join exec_credential c on c.id = x.credential_id \
              where x.agent_id = $1::uuid and x.credential_id = $2::uuid",
            line_harness_expr("$2::uuid"),
            line_in_set_expr("$2::uuid")
        )
    })
}

/// [`RESOLVE_SQL`] 의 `pick` 을 임대 값 하나(`$4`, 출처 `lease`)로 바꾼 문장 — 판정 칸은 글자 그대로 같다.
pub fn resolve_id_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let start = RESOLVE_SQL.find("), pick as (").expect("RESOLVE_SQL pick");
        let tail = RESOLVE_SQL
            .find("select k.src")
            .expect("RESOLVE_SQL select");
        format!(
            "{}), pick as (select $4::uuid as credential_id, 'lease' as src) {}",
            &RESOLVE_SQL[..start],
            &RESOLVE_SQL[tail..]
        )
    })
}

fn row_of(r: &sqlx::postgres::PgRow) -> sqlx::Result<Row> {
    use sqlx::Row as _;
    let src: Option<String> = r.try_get(0)?;
    Ok(Row {
        source: source_of(src.as_deref()),
        id: r.try_get(1)?,
        kind: r.try_get(2)?,
        harness: r.try_get(3)?,
        configured: r.try_get(4)?,
        harness_ok: r.try_get(5)?,
        allowed: r.try_get(6)?,
        operator_id: r.try_get(7)?,
        operator_live: r.try_get(8)?,
        pool_harness: r.try_get(9)?,
        pool_name: r.try_get(10)?,
        base_url: r.try_get(11)?,
        secret_id: r.try_get(12)?,
        line_model: r.try_get("line_model")?,
        needs_model: r.try_get("needs_model")?,
        key_env: r.try_get("key_env")?,
        key_command: r.try_get("key_command")?,
        key_device: r.try_get("key_device")?,
        channel: r.try_get(13)?,
    })
}

/// 한 번 읽고 판정한 결과.
pub struct Judged {
    pub source: Option<Source>,
    pub verdict: Result<Chosen, Denial>,
}

pub async fn resolve_and_judge(
    pool: &PgPool,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
) -> sqlx::Result<Judged> {
    let mut c = pool.acquire().await?;
    resolve_and_judge_on(&mut c, agent_id, operator_id, thread_root_id, lease_channel).await
}

/// [`resolve_and_judge`] 를 주어진 연결(트랜잭션)에서.
pub async fn resolve_and_judge_on(
    conn: &mut sqlx::PgConnection,
    agent_id: &str,
    operator_id: &str,
    thread_root_id: Option<&str>,
    lease_channel: Option<&str>,
) -> sqlx::Result<Judged> {
    let row = resolve_on(conn, agent_id, thread_root_id, operator_id).await?;
    Ok(Judged {
        source: row.source,
        verdict: judge(&row, operator_id, lease_channel),
    })
}

// ---------------------------------------------------------------------------------------------
// 사람이 스레드에 고를 수 있는 자격인가([`super::thread_credential`])
// ---------------------------------------------------------------------------------------------

/// 그 에이전트(`$1`)의 허용 목록에 그 자격 줄(`$2`)이 있고 지금 하네스로 쓸 수 있나. 목록에 없으면 줄이 없다.
/// 줄을 잠그지 않는다 — 같은 때 목록에서 빠져도 턴의 판정([`judge`])이 허용 목록을 다시 보고 막는다.
pub const PICK_ALLOWED_SQL: &str = "select (cardinality(c.harnesses) = 0 \
              or coalesce((select g.harness from agent_config g where g.account_id = x.agent_id), 'claude-code') = any (c.harnesses)) \
       from agent_exec_credential x join exec_credential c on c.id = x.credential_id \
      where x.agent_id = $1::uuid and x.credential_id = $2::uuid";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unchosen_key_default_is_rewritten_in_every_resolve() {
        for sql in [RESOLVE_SQL, resolve_id_sql(), resolve_id_line_sql()] {
            assert_eq!(sql.matches(KEY_OPEN).count(), 1, "{sql}");
        }
    }

    const OP: &str = "op-1";

    fn key() -> Row {
        Row {
            source: Some(Source::Default),
            id: Some("c".into()),
            kind: Some("key".into()),
            harness: "claude-code".into(),
            configured: true,
            harness_ok: true,
            allowed: true,
            operator_id: None,
            operator_live: false,
            pool_harness: None,
            pool_name: None,
            base_url: Some("https://llm.example.com/v1".into()),
            secret_id: Some("s".into()),
            line_model: None,
            needs_model: false,
            key_device: true,
            key_env: None,
            key_command: None,
            channel: Some("ch".into()),
        }
    }

    fn pool() -> Row {
        Row {
            kind: Some("pool".into()),
            operator_id: Some(OP.into()),
            operator_live: true,
            pool_harness: Some("claude-code".into()),
            pool_name: Some("main".into()),
            base_url: None,
            secret_id: None,
            line_model: None,
            needs_model: false,
            key_device: true,
            key_env: None,
            key_command: None,
            ..key()
        }
    }

    fn none(configured: bool) -> Row {
        Row {
            source: None,
            id: None,
            kind: None,
            configured,
            harness_ok: false,
            allowed: false,
            base_url: None,
            secret_id: None,
            line_model: None,
            needs_model: false,
            key_device: true,
            key_env: None,
            key_command: None,
            ..key()
        }
    }

    /// 바꿀 글자가 없으면 [`on_lines`] 는 조용히 옛 문장을 쓴다 — 세 문장 모두 정확히 한 번 있어야 한다.
    #[test]
    fn unchosen_key_lines_close_in_every_statement() {
        for sql in [RESOLVE_SQL, resolve_id_sql(), resolve_id_line_sql()] {
            assert_eq!(sql.matches(KEY_OPEN).count(), 1, "{sql}");
            assert!(!sql.contains(KEY_CHOSEN), "{sql}");
        }
    }

    /// 기기 로그인 줄(로컬 + 기기) — 그 기기의 턴에서만. 다른 기기·폐기된 기기면 `WrongOperator`(로컬로 낮추지 않는다).
    #[test]
    fn device_local_line_runs_only_on_its_own_device() {
        let dev = Row {
            kind: Some("local".into()),
            operator_id: Some(OP.into()),
            operator_live: true,
            base_url: None,
            secret_id: None,
            line_model: None,
            needs_model: false,
            key_device: true,
            key_env: None,
            key_command: None,
            ..key()
        };
        assert_eq!(
            judge(&dev, OP, None),
            Ok(Chosen::Local {
                id: Some("c".into())
            })
        );
        assert_eq!(judge(&dev, "op-2", None), Err(Denial::WrongOperator));
        let revoked = Row {
            operator_live: false,
            ..dev.clone()
        };
        assert_eq!(judge(&revoked, OP, None), Err(Denial::WrongOperator));
        // 그 기기 주인이 넣지 않았으면(`allowed` false) 기기가 맞아도 막는다.
        let foreign = Row {
            allowed: false,
            ..dev.clone()
        };
        assert_eq!(judge(&foreign, OP, None), Err(Denial::NotAllowed));
        // 기기 없는 옛 로컬 줄은 지금처럼 어느 기기에서나.
        let legacy = Row {
            operator_id: None,
            operator_live: false,
            ..dev
        };
        assert_eq!(
            judge(&legacy, "op-2", None),
            Ok(Chosen::Local {
                id: Some("c".into())
            })
        );
    }

    /// 고르기 문장의 기기 조건 — 로컬 줄도 풀 줄처럼 「그 기기 주인이 넣음」을 보고, 미설정 갈래는 이 턴의 기기 줄 → 옛 줄만.
    #[test]
    fn resolve_sql_scopes_device_local_lines() {
        assert!(RESOLVE_SQL.contains(
            "c.kind not in ('pool', 'local') or (c.kind = 'local' and c.operator_id is null)"
        ));
        assert!(RESOLVE_SQL.contains("(c.operator_id is null or c.operator_id::text = $3::text)"));
        assert!(RESOLVE_SQL.contains("order by (c.operator_id is null), c.id limit 1"));
        // C4 — 미설정 에이전트가 이 기기 로그인 줄을 고를 때 하네스가 맞는 줄만(기기에 claude·codex 줄이 같이 선다).
        assert!(RESOLVE_SQL.contains(
            "and (cardinality(c.harnesses) = 0 or a.harness = any (c.harnesses)) \
            order by (c.operator_id is null)"
        ));
    }

    #[test]
    fn never_configured_is_local_but_configured_and_empty_is_blocked() {
        assert_eq!(
            judge(&none(false), OP, None),
            Ok(Chosen::Local { id: None })
        );
        assert_eq!(judge(&none(true), OP, None), Err(Denial::Blocked));
        // 한 번도 설정하지 않은 에이전트의 로컬 줄 — 고정할 id 가 실린다.
        let unset = Row {
            source: Some(Source::Unset),
            id: Some("L".into()),
            kind: Some("local".into()),
            configured: false,
            ..none(false)
        };
        let unset = Row {
            harness_ok: true,
            allowed: true,
            ..unset
        };
        assert_eq!(
            judge(&unset, OP, Some("ch")),
            Ok(Chosen::Local {
                id: Some("L".into())
            })
        );
        // 설정한 에이전트가 로컬을 명시로 넣고 기본으로 둔 경우.
        let explicit = Row {
            source: Some(Source::Default),
            configured: true,
            ..unset.clone()
        };
        assert_eq!(
            judge(&explicit, OP, None),
            Ok(Chosen::Local {
                id: Some("L".into())
            })
        );
        // 로컬로 고정된 스레드인데 그 뒤 허용 목록에서 로컬이 빠졌다 — 로컬로 돌지 않는다.
        let dropped = Row {
            source: Some(Source::Pin),
            configured: true,
            allowed: false,
            ..unset
        };
        assert_eq!(judge(&dropped, OP, None), Err(Denial::NotAllowed));
    }

    #[test]
    fn judge_order_channel_then_gone_then_allow_then_harness() {
        assert!(
            matches!(judge(&key(), OP, Some("ch")), Ok(Chosen::Key { ref secret_id, .. }) if secret_id == "s")
        );
        assert_eq!(
            judge(&key(), OP, Some("other")),
            Err(Denial::ThreadMismatch)
        );
        let gone_root = Row {
            channel: None,
            ..key()
        };
        assert_eq!(
            judge(&gone_root, OP, Some("ch")),
            Err(Denial::ThreadMismatch)
        );
        // 기동 답에는 임대가 없다 — 채널을 보지 않는다.
        assert!(judge(&gone_root, OP, None).is_ok());
        let gone = Row {
            source: Some(Source::Pin),
            id: None,
            kind: None,
            ..key()
        };
        assert_eq!(judge(&gone, OP, None), Err(Denial::Gone));
        let both = Row {
            allowed: false,
            harness_ok: false,
            ..key()
        };
        assert_eq!(judge(&both, OP, None), Err(Denial::NotAllowed));
        let harness = Row {
            harness_ok: false,
            ..key()
        };
        assert_eq!(judge(&harness, OP, None), Err(Denial::HarnessMismatch));
    }

    #[test]
    fn key_needs_a_live_secret_and_a_clean_https_address() {
        let no_secret = Row {
            secret_id: None,
            line_model: None,
            needs_model: false,
            key_device: true,
            key_env: None,
            key_command: None,
            ..key()
        };
        assert_eq!(judge(&no_secret, OP, None), Err(Denial::Unusable));
        for bad in ["http://llm.example.com", "https://u:p@llm.example.com", ""] {
            let r = Row {
                base_url: Some(bad.into()),
                ..key()
            };
            assert_eq!(judge(&r, OP, None), Err(Denial::Unusable), "{bad}");
        }
        let odd = Row {
            kind: Some("mystery".into()),
            ..key()
        };
        assert_eq!(judge(&odd, OP, None), Err(Denial::Unusable));
    }

    #[test]
    fn pool_only_for_its_own_live_operator_and_matching_harness() {
        assert_eq!(
            judge(&pool(), OP, None),
            Ok(Chosen::Pool {
                id: "c".into(),
                name: "main".into()
            })
        );
        // 다른 기기의 같은 이름 풀 — 막는다.
        assert_eq!(judge(&pool(), "op-2", None), Err(Denial::WrongOperator));
        let revoked = Row {
            operator_live: false,
            ..pool()
        };
        assert_eq!(judge(&revoked, OP, None), Err(Denial::WrongOperator));
        let no_op = Row {
            operator_id: None,
            ..pool()
        };
        assert_eq!(judge(&no_op, OP, None), Err(Denial::WrongOperator));
        // 줄의 하네스가 에이전트 하네스와 다르다(목록 칸이 맞아 보여도 줄의 하네스 칸으로 한 번 더 본다).
        let other = Row {
            pool_harness: Some("codex".into()),
            ..pool()
        };
        assert_eq!(judge(&other, OP, None), Err(Denial::HarnessMismatch));
        // codex 풀(C2) — 풀 답을 낸다(러너가 codex 풀 계정으로 돈다).
        let codex = Row {
            harness: "codex".into(),
            pool_harness: Some("codex".into()),
            ..pool()
        };
        assert!(
            matches!(judge(&codex, OP, None), Ok(Chosen::Pool { ref name, .. }) if name == "main")
        );
        // H11c-2 C — opencode·kilo·pi 풀도 풀 답을 낸다(러너가 그 하네스 풀 계정으로 돈다).
        for h in ["opencode", "kilo", "pi"] {
            let r = Row {
                harness: h.into(),
                pool_harness: Some(h.into()),
                ..pool()
            };
            assert!(
                matches!(judge(&r, OP, None), Ok(Chosen::Pool { ref name, .. }) if name == "main"),
                "{h}"
            );
        }
        // 오퍼레이터가 읽지 못하는 하네스의 풀(omp — D 까지) — 로컬로 낮추지 않고 막는다.
        let omp = Row {
            harness: "omp".into(),
            pool_harness: Some("omp".into()),
            ..pool()
        };
        assert_eq!(judge(&omp, OP, None), Err(Denial::Unsupported));
        for bad in ["../x", "a b", "", "UPPER"] {
            let r = Row {
                pool_name: Some(bad.into()),
                ..pool()
            };
            assert_eq!(judge(&r, OP, None), Err(Denial::Unusable), "{bad}");
        }
    }

    #[test]
    fn a_denial_never_reads_as_local() {
        // 막힌 것은 전부 오퍼레이터가 실패로 읽는 코드다 — `none` 몸이 되는 길이 없다.
        for d in [
            Denial::ThreadMismatch,
            Denial::Blocked,
            Denial::Gone,
            Denial::NotAllowed,
            Denial::HarnessMismatch,
            Denial::WrongOperator,
            Denial::Unsupported,
            Denial::Unusable,
            Denial::ModelMismatch,
            Denial::TurnPick,
        ] {
            assert!(
                [
                    "combo_thread_mismatch",
                    "combo_not_allowed",
                    "combo_unusable",
                    "credential_blocked"
                ]
                .contains(&d.code()),
                "{d:?}"
            );
        }
    }

    #[test]
    fn bodies_keep_the_wire_shape_and_never_carry_address_or_secret_id() {
        assert_eq!(
            kind_body(&Chosen::Local {
                id: Some("L".into())
            }),
            r#"{"comboId":null,"kind":"none","accountPool":null}"#
        );
        assert_eq!(
            kind_body(&Chosen::Pool {
                id: "c".into(),
                name: "main".into()
            }),
            r#"{"comboId":null,"credentialId":"c","kind":"pool","accountPool":"main"}"#
        );
        let key = Chosen::Key {
            id: "c\"1".into(),
            base_url: "https://llm.example.com".into(),
            secret_id: "sid".into(),
            model: None,
            env: super::super::exec_key_enter::StoredEnv::Plain(Default::default()),
            command: Default::default(),
        };
        let b = kind_body(&key);
        assert_eq!(
            b,
            r#"{"comboId":null,"credentialId":"c\"1","kind":"key","accountPool":null}"#
        );
        assert!(!b.contains("llm.example.com") && !b.contains("sid"));
        // H4 — 고른 줄의 하네스를 싣는다(로컬·없음은 그대로).
        assert_eq!(
            kind_body_with_harness(
                &Chosen::Pool {
                    id: "c".into(),
                    name: "cx".into()
                },
                Some("codex")
            ),
            r#"{"comboId":null,"credentialId":"c","kind":"pool","accountPool":"cx","harness":"codex"}"#
        );
        assert_eq!(kind_body_with_harness(&key, None), b);
        assert_eq!(
            kind_body_with_harness(&Chosen::Local { id: None }, Some("codex")),
            r#"{"comboId":null,"kind":"none","accountPool":null}"#
        );
        let reveal =
            super::super::agent_secret_reveal::reveal_body("i", "k", "text", None, 3, b"hi");
        assert_eq!(
            key_body(
                "c",
                "https://llm.example.com",
                None,
                &Default::default(),
                &Default::default(),
                &reveal
            )
            .as_str(),
            r#"{"comboId":null,"credentialId":"c","kind":"key","baseUrl":"https://llm.example.com","secret":{"id":"i","name":"k","kind":"text","filename":null,"version":3},"valueBase64":"aGk="}"#
        );
        assert_eq!(
            key_body(
                "c",
                "https://llm.example.com",
                Some("vendor/m"),
                &harkroom_proto::exec_key_env::parse_env(
                    &serde_json::json!({"MAX_THINKING_TOKENS": "16000"})
                )
                .unwrap(),
                &harkroom_proto::exec_key_command::KeyCommand {
                    auto: true,
                    args: vec!["--verbose".into()],
                },
                &reveal
            )
            .as_str(),
            r#"{"comboId":null,"credentialId":"c","kind":"key","baseUrl":"https://llm.example.com","model":"vendor/m","env":{"MAX_THINKING_TOKENS":"16000"},"command":{"args":["--verbose"],"permissionMode":"auto"},"secret":{"id":"i","name":"k","kind":"text","filename":null,"version":3},"valueBase64":"aGk="}"#
        );
    }

    #[test]
    fn sql_reads_one_agent() {
        assert!(RESOLVE_SQL.contains("p.agent_id = $1::uuid"));
        assert!(RESOLVE_SQL.contains("l.secret_id"));
        assert!(!RESOLVE_SQL.contains("secret_name"));
        // X3a — 임대 값 읽기 문장은 고르는 칸만 바꾸고 판정 칸은 글자 그대로다(고정 줄·기본 줄을 보지 않는다).
        let id_sql = resolve_id_sql();
        assert!(id_sql.contains("pick as (select $4::uuid as credential_id, 'lease' as src)"));
        assert!(!id_sql.contains("from pin"));
        let tail = &RESOLVE_SQL[RESOLVE_SQL.find("select k.src").unwrap()..];
        assert!(id_sql.ends_with(tail));
        assert_eq!(source_of(Some("lease")), Some(Source::Lease));
        assert!(
            AGENT_EXEC_CREDENTIAL_PRIVILEGES
                .iter()
                .all(|(_, p)| ["SELECT", "INSERT"].contains(p))
        );
        assert_eq!(
            AGENT_EXEC_CREDENTIAL_PRIVILEGES
                .iter()
                .filter(|(_, p)| *p == "INSERT")
                .map(|(t, _)| *t)
                .collect::<Vec<_>>(),
            ["thread_agent_credential"]
        );
    }

    #[test]
    fn pick_allowed_reads_one_agent_and_line_harness() {
        assert!(PICK_ALLOWED_SQL.contains("x.agent_id = $1::uuid and x.credential_id = $2::uuid"));
        // H2 — 줄 하네스 판은 줄 하네스·집합을 본다.
        assert!(
            pick_allowed_line_sql().contains("lx.harness")
                && pick_allowed_line_sql().contains("agent_harness")
        );
        let line = resolve_id_line_sql();
        assert!(line.contains("as in_set") && line.contains("a.in_set and"));
        assert!(line.contains("lx.credential_id = $4::uuid"));
    }
}
