//! 키 넣기 한 동작(K1) — `POST /exec/agents/{agentId}/keys`. 값 하나와 공급자 하나를 받아 **한 tx** 로
//! 비밀 → 봉인 1판 → 키 연결 → 키 줄 → 부여 → 허용 목록 끝(첫 줄이면 기본)까지 세운다. 하나라도 실패하면 아무것도 남지 않는다.
//!
//! - 누가: **그 에이전트의 주인인 사람**만. 에이전트 계정·오퍼레이터 토큰은 거절이고, 주인이 아닌 것과 에이전트가 없는 것을
//!   가르지 않는다(둘 다 `Forbidden`). 관리자여도 남의 에이전트에는 못 넣는다 — 비밀 주인 = 에이전트 주인이어야 값이 꺼내진다.
//! - 주소: 서버가 가진 공급자 표([`PROVIDERS`])에서만 고른다. 직접 주소(`baseUrl`)는 관리자이면서 주인인 사람만.
//! - 커스텀(직접 주소) 줄만 `model`·`env`(추가 설정 env `{이름: 값}`)를 함께 받는다 — 규칙은 `harkroom_proto::exec_key_env`.
//!   공급자 표 줄은 하네스 공식 경로 그대로라 둘 다 받지 않는다.
//!   env 의 이름이 자유라 비밀이 들 수 있다 — 키 값처럼 봉인해 저장하고([`StoredEnv`]) 턴 답에서만 연다.
//! - 값: 답·감사·오류·로그 어디에도 싣지 않는다. 끝 글자도 저장하지 않는다(이름에도 넣지 않는다).
//! - 부여는 모든 채널·기기 안 고름(= 도는 기기 중 내 기기 전부, `secret_device::unbound_ok`).
//! - 기존 턴 길(자격 고르기·값 꺼내기 사슬)은 고치지 않는다 — 이 길이 세우는 줄은 옛 키 줄과 같은 모양이다.
use super::exec_combo::{ComboError, base_url_ok, can_manage};
use crate::auth::{Account, Auth};
use harkroom_proto::exec_key_env::{ExtraEnv, parse_env};
use serde_json::Value;
use sqlx::PgPool;

/// 키 값 상한(바이트). API 키는 한 줄 글이다.
pub const KEY_MAX_BYTES: usize = 4 * 1024;
/// 한 에이전트가 가질 수 있는 「키 넣기」 줄 수.
pub const KEYS_PER_AGENT_MAX: i64 = 8;

/// 공급자 한 줄 — 주소는 **뿌리**다(러너가 하네스마다 `/v1` 을 붙인다). `harnesses` 는 그 주소의 프로토콜로 도는 하네스다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub harnesses: &'static [&'static str],
}

/// 서버가 아는 공급자 — 러너 lane 이 쓰는 프로토콜에 맞춘다: claude-code·opencode·kilo 는 Anthropic 꼴,
/// codex(responses)·pi·omp(chat completions)는 OpenAI 꼴.
pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "anthropic",
        label: "Anthropic",
        base_url: "https://api.anthropic.com",
        harnesses: &["claude-code", "opencode", "kilo"],
    },
    Provider {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com",
        harnesses: &["codex", "pi", "omp"],
    },
    Provider {
        id: "xai",
        label: "xAI",
        base_url: "https://api.x.ai",
        harnesses: &["grok"],
    },
];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// 이 길이 쓰는 권한 전부 — homelab GRANT 와 같아야 한다. 코드가 실제로 쓰는 칸만 적는다. 새로 드는 것은
/// `secret.exec_entered`(INSERT·SELECT)와 `secret_grant` 다섯 칸 INSERT 이고, 나머지는 비밀 쓰기·키 연결·자격 줄 길이 이미 쓰는 칸이다.
/// 하나라도 없으면 `main.rs` 가 이 길만 붙이지 않는다(나머지 자격 길은 그대로 돈다).
pub const EXEC_KEY_ENTER_PRIVILEGES: &[(&str, &str)] = &[
    ("secret.id", "INSERT"),
    ("secret.name", "INSERT"),
    ("secret.kind", "INSERT"),
    ("secret.filename", "INSERT"),
    ("secret.description", "INSERT"),
    ("secret.owner_account_id", "INSERT"),
    ("secret.exec_entered", "INSERT"),
    ("secret.id", "SELECT"),
    ("secret.name", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret.exec_entered", "SELECT"),
    ("secret_version.secret_id", "INSERT"),
    ("secret_version.version", "INSERT"),
    ("secret_version.sealed", "INSERT"),
    ("secret_version.size_bytes", "INSERT"),
    ("secret_version.created_by", "INSERT"),
    ("exec_key_link", "SELECT"),
    ("exec_key_link", "INSERT"),
    ("secret_grant.secret_id", "INSERT"),
    ("secret_grant.agent_id", "INSERT"),
    ("secret_grant.channel_id", "INSERT"),
    ("secret_grant.operator_id", "INSERT"),
    ("secret_grant.granted_by", "INSERT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("audit_log", "INSERT"),
];

/// 켤 때 보는 권한 전부 — 위 표 + 기동 키 확인.
pub fn privileges() -> Vec<(&'static str, &'static str)> {
    EXEC_KEY_ENTER_PRIVILEGES
        .iter()
        .chain(crate::secrets::verify::SECRET_KEY_CHECK_PRIVILEGES)
        .copied()
        .collect()
}

/// 받은 입력 — 값은 여기 싣지 않는다(따로 `Zeroizing` 으로 든다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInput {
    /// 공급자 id, 직접 주소면 `None`.
    pub provider: Option<&'static str>,
    pub label: String,
    pub base_url: String,
    pub harnesses: Vec<String>,
    /// 커스텀 줄의 모델 이름.
    pub model: Option<String>,
    /// 커스텀 줄의 추가 env(이름 순).
    pub env: ExtraEnv,
    /// 이 키를 넣는 컴퓨터(오퍼레이터 id) — [`super::exec_line_device`].
    pub device: Option<String>,
}

/// `{ provider | baseUrl, value, harness }` 를 푼다. `harness` 는 그 에이전트의 하네스다(서버가 읽어 준다) —
/// 공급자가 그 하네스의 프로토콜과 맞지 않으면 거절한다. 직접 주소는 `can_manage` 일 때만 받는다.
pub fn parse(
    body: &Value,
    account: &Account,
    auth: &Auth,
    harness: &str,
) -> Result<KeyInput, ComboError> {
    parse_with(body, account, auth, harness, false)
}

/// H7 — [`parse`] 에 `harness`(그 키 줄로 돌 하네스) 칸을 더한 것. 없으면 에이전트 기본 하네스(`default_harness`)다.
/// 기본 하네스와 다른 하네스는 줄 하네스 판(`line_harness`, [`super::exec_credential::line_harness_on`])에서만 받는다 —
/// 꺼져 있으면 고르기가 기본 하네스로만 판정하므로 그 줄은 넣어도 쓰이지 않는다. 공급자는 고른 하네스의 프로토콜과 맞아야 한다.
pub fn parse_with(
    body: &Value,
    account: &Account,
    auth: &Auth,
    default_harness: &str,
    line_harness: bool,
) -> Result<KeyInput, ComboError> {
    let o = body.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.keys().any(|k| {
        !matches!(
            k.as_str(),
            "provider" | "baseUrl" | "value" | "model" | "env" | "harness" | "operatorId"
        )
    }) {
        return Err(ComboError::Invalid("body"));
    }
    let device = super::exec_line_device::device_of(o.get("operatorId"))?;
    let harness = match o.get("harness") {
        None | Some(Value::Null) => default_harness,
        Some(Value::String(h)) if h == default_harness => default_harness,
        Some(Value::String(h)) if line_harness => super::exec_credential::KEY_HARNESSES
            .iter()
            .copied()
            .find(|x| *x == h)
            .ok_or(ComboError::Invalid("harness"))?,
        Some(_) => return Err(ComboError::Invalid("harness")),
    };
    if !super::exec_credential::KEY_HARNESSES.contains(&harness) {
        return Err(ComboError::Invalid("harness"));
    }
    match (o.get("provider"), o.get("baseUrl")) {
        (Some(Value::String(id)), None) => {
            if o.contains_key("model") || o.contains_key("env") {
                return Err(ComboError::Invalid("provider"));
            }
            let p = provider(id).ok_or(ComboError::Invalid("provider"))?;
            if !p.harnesses.contains(&harness) {
                return Err(ComboError::Invalid("provider"));
            }
            Ok(KeyInput {
                provider: Some(p.id),
                label: p.label.to_owned(),
                base_url: p.base_url.to_owned(),
                harnesses: vec![harness.to_owned()],
                model: None,
                env: ExtraEnv::default(),
                device,
            })
        }
        (None, Some(Value::String(raw))) => {
            if !can_manage(account, auth) {
                return Err(ComboError::Forbidden);
            }
            let base_url = base_url_ok(raw).ok_or(ComboError::Invalid("baseUrl"))?;
            let model = match o.get("model") {
                None | Some(Value::Null) => None,
                Some(Value::String(m)) if m.trim().is_empty() => None,
                Some(Value::String(m)) if super::line_model::custom_model_ok(m.trim()) => {
                    Some(m.trim().to_owned())
                }
                Some(_) => return Err(ComboError::Invalid("model")),
            };
            let env = match o.get("env") {
                None | Some(Value::Null) => ExtraEnv::default(),
                // 권한 검사·설정의 경계를 바꾸는 이름은 받지 않는다.
                Some(v) => parse_env(v)
                    .filter(|e| harkroom_proto::exec_key_command::check_env(e).is_ok())
                    .ok_or(ComboError::Invalid("env"))?,
            };
            Ok(KeyInput {
                provider: None,
                label: host_label(&base_url),
                base_url,
                harnesses: vec![harness.to_owned()],
                model,
                env,
                device,
            })
        }
        _ => Err(ComboError::Invalid("provider")),
    }
}

/// 커스텀 줄 이름에 넣을 주소의 호스트 — 줄 이름(64자) 안에 들게 40자에서 자른다. 호스트를 못 읽으면 `custom`.
pub fn host_label(base_url: &str) -> String {
    let host = base_url
        .strip_prefix("https://")
        .and_then(|r| r.split(['/', ':']).next())
        .filter(|h| !h.is_empty());
    match host {
        Some(h) => h.chars().take(40).collect(),
        None => "custom".to_owned(),
    }
}

/// `exec_key_link.env` 에서 봉인 글이 드는 이름. 봉인 전에 넣은 줄은 `{이름: 값}` 그대로다. 봉인을 모르는 옛 서버는 이 이름을
/// 받지 않는 설정으로 읽어 그 줄을 쓰지 않는다 — 추가 env 가 빠진 채 도는 턴이 생기지 않는다.
const ENV_SEALED_FIELD: &str = "$sealed";

/// 저장된 추가 env. `Debug` 는 값도 봉인 글도 싣지 않는다.
#[derive(Clone, PartialEq, Eq)]
pub enum StoredEnv {
    /// 비었거나, 봉인하기 전에 넣은 줄.
    Plain(ExtraEnv),
    Sealed(String),
}

impl std::fmt::Debug for StoredEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plain(e) => f.debug_tuple("Plain").field(e).finish(),
            Self::Sealed(_) => f.write_str("Sealed(<가림>)"),
        }
    }
}

fn env_aad(secret_id: &str) -> crate::secrets::keyring::SecretAad<'_> {
    crate::secrets::keyring::SecretAad {
        secret_id,
        version: 1,
        kind: crate::secrets::keyring::SecretKind::ExecEnv,
    }
}

impl StoredEnv {
    /// jsonb 글을 읽는다. 꼴이 어긋나면 `None` — 그 줄을 쓰지 않는다.
    pub fn read(text: Option<&str>) -> Option<Self> {
        let Some(text) = text else {
            return Some(Self::Plain(ExtraEnv::default()));
        };
        let v: Value = serde_json::from_str(text).ok()?;
        match v.get(ENV_SEALED_FIELD) {
            Some(s) if v.as_object()?.len() == 1 => Some(Self::Sealed(s.as_str()?.to_owned())),
            Some(_) => None,
            None => parse_env(&v).map(Self::Plain),
        }
    }

    /// 턴에 내줄 때 연다. 키가 없거나 다른 비밀의 봉투면 `None`.
    pub(crate) fn open(
        self,
        keyring: Option<&crate::secrets::keyring::SecretKeyring>,
        secret_id: &str,
    ) -> Option<ExtraEnv> {
        match self {
            Self::Plain(e) => Some(e),
            Self::Sealed(s) => {
                let bytes = keyring?.open(&s, &env_aad(secret_id))?;
                parse_env(&serde_json::from_slice(bytes.as_bytes()).ok()?)
            }
        }
    }
}

/// 추가 env 를 봉인한다. 비었으면 `None`.
pub(crate) fn seal_env(
    keyring: &crate::secrets::keyring::SecretKeyring,
    secret_id: &str,
    env: &ExtraEnv,
) -> Option<String> {
    (!env.is_empty()).then(|| {
        let plain = zeroize::Zeroizing::new(env.to_json().to_string());
        keyring.seal(plain.as_bytes(), &env_aad(secret_id))
    })
}

/// `exec_key_link.env` 에 적을 글. 추가 env 가 있는데 봉인 글이 없으면 거절한다 — 값을 그대로 적지 않는다.
pub(crate) fn env_column(env: &ExtraEnv, sealed: Option<&str>) -> Result<String, ComboError> {
    match sealed {
        _ if env.is_empty() => Ok("{}".to_owned()),
        Some(s) => Ok(serde_json::json!({ ENV_SEALED_FIELD: s }).to_string()),
        None => Err(ComboError::Invalid("env")),
    }
}

/// 커스텀 키 연결 넣기 — `exec_combo::KEY_LINK_INSERT_SQL` 에 모델·추가 env 두 칸을 더한 것. `$5` 모델(null 가능) · `$6` env(jsonb 객체).
pub const KEY_LINK_INSERT_EXTRA_SQL: &str = "insert into exec_key_link (name, base_url, secret_id, secret_name, created_by, model, env) \
     select $2, $3, s.id, s.name, $1::uuid, $5, $6::jsonb \
       from secret s where s.id = $4::uuid and s.owner_account_id = $1::uuid \
     returning id::text";

/// 키 값 — 앞뒤 공백을 뗀 한 줄. 비었거나 [`KEY_MAX_BYTES`] 를 넘거나 공백·제어 문자가 섞였으면 `None`.
/// 오류에는 값을 싣지 않는다.
pub fn key_value(body: &Value) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    key_line(body.get("value")?.as_str()?)
}

/// [`key_value`] 의 글 판정 — 키 바꾸기(`exec_key_replace`)도 같은 규칙을 쓴다.
pub fn key_line(raw: &str) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let s = raw.trim();
    (!s.is_empty()
        && s.len() <= KEY_MAX_BYTES
        && !s.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| zeroize::Zeroizing::new(s.as_bytes().to_vec()))
}

/// 서버가 짓는 이름 셋 — 비밀 id(uuid)에서만 만든다. 값·끝 글자는 넣지 않는다.
/// 비밀 이름은 `^[a-z0-9][a-z0-9_-]{0,63}$`, 연결·줄 이름은 64자 안이고 표 전체에서 유일해야 한다.
pub fn names(secret_id: &str, label: &str) -> (String, String, String) {
    let hex: String = secret_id.chars().filter(|c| *c != '-').collect();
    let short: String = hex.chars().take(8).collect();
    (
        format!("exec-{hex}"),
        format!("exec:{hex}"),
        format!("API key · {label} · {short}"),
    )
}

/// 그 에이전트의 주인(`$1`)일 때만 하네스를 돌려준다 — 지워진 에이전트·남의 에이전트는 0줄.
pub const AGENT_HARNESS_SQL: &str = "select c.harness from agent_config c join account a on a.id = c.account_id \
      where c.account_id = $2::uuid and c.owner_account_id = $1::uuid \
        and a.kind = 'agent' and a.deleted_at is null";

/// 그 에이전트 목록에 든 「키 넣기」 줄 수 — 상한([`KEYS_PER_AGENT_MAX`]) 판정용. 허용 목록 잠금 뒤에 센다.
pub const ENTERED_COUNT_SQL: &str = "select count(*) from agent_exec_credential a \
       join exec_credential c on c.id = a.credential_id \
       join exec_key_link k on k.id = c.key_link_id \
       join secret s on s.id = k.secret_id \
      where a.agent_id = $1::uuid and s.exec_entered";

/// 비밀 줄 — 주인은 넣는 사람(`$3`), 표지를 세운다. 같은 tx 에서 주인을 다시 본다(`AGENT_HARNESS_SQL` 과 같은 조건).
pub const SECRET_INSERT_SQL: &str = "insert into secret (id, name, kind, filename, description, owner_account_id, exec_entered) \
     select $1::uuid, $2, 'text', null, '', $3::uuid, true \
       from agent_config c join account a on a.id = c.account_id \
      where c.account_id = $4::uuid and c.owner_account_id = $3::uuid \
        and a.kind = 'agent' and a.deleted_at is null \
     returning 1";

/// 부여 — 이 에이전트·모든 채널·기기 안 고름. 새 비밀이라 겹칠 줄이 없다.
pub const GRANT_INSERT_SQL: &str = "insert into secret_grant (secret_id, agent_id, channel_id, operator_id, granted_by) \
     values ($1::uuid, $2::uuid, null, null, $3::uuid)";

/// 봉인 1판 — 비밀 줄과 같은 tx 다.
pub const VERSION_INSERT_SQL: &str = "insert into secret_version (secret_id, version, sealed, size_bytes, created_by) \
     values ($1::uuid, 1, $2, $3, $4::uuid)";

/// 새 비밀 id — 봉인(AAD 에 id 가 든다)보다 먼저 정한다.
pub const NEW_ID_SQL: &str = "select gen_random_uuid()::text";

/// 계정마다 분당 10번 — 값 검사 응답을 돌려 가며 키를 맞춰 보는 것을 막는다.
pub const RATE: crate::rate_limit::Rule = crate::rate_limit::Rule {
    window_ms: 60_000,
    max: 10,
};

/// 이 길을 여는 조건 — 기기 판정이 **실제로 막을 때만**(`On`). 이 길의 부여는 기기를 안 고르므로(= 내 기기 전부),
/// 기기 판정이 꺼졌거나 기록만 하는 테넌트에서는 그 부여가 「도는 기기 어디서든」으로 읽힌다 — 그때는 넣지 않는다.
pub fn gate_open(mode: super::secret_device::Mode) -> bool {
    mode == super::secret_device::Mode::On
}

/// 이 길에 들어올 수 있나 — **사람의 로그인 세션만**. 사람 PAT 는 받지 않는다: 값을 넣는 길이라, PAT 를 쥔
/// 스크립트·에이전트가 키 줄을 세우지 못하게 한다(다른 실행 자격 길의 `is_human` 보다 좁다).
pub fn session_human(account: &Account, auth: &Auth) -> bool {
    super::exec_combo::is_human(account, auth) && auth.via == Some(crate::auth::Via::Session)
}

/// 이미 봉인한 값 — 봉인은 길(route)이 키링으로 한다. 이 모듈은 값을 보지 않는다.
#[derive(Debug, Clone, Copy)]
pub struct Sealed<'a> {
    pub secret_id: &'a str,
    pub sealed: &'a str,
    pub size_bytes: i32,
    /// 봉인한 추가 env([`seal_env`]) — 없으면 `None`.
    pub env: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entered {
    pub credential_id: String,
    /// 공급자 id, 직접 주소면 `None`.
    pub provider: Option<&'static str>,
    pub harness: String,
    /// H7 — 이 넣기로 에이전트 하네스 집합에 새로 든 하네스(있으면 비밀 부여가 정지됐다).
    pub new_harness: Option<String>,
    /// 그래서 멈춘 비밀 허락의 id(정지 알림이 켜져 있을 때만).
    pub stopped: Vec<String>,
    /// 이 줄에 적은 기기(오퍼레이터 id) — 안 보냈거나 기록이 꺼졌으면 `None`.
    pub device: Option<String>,
}

#[derive(Debug)]
pub enum EnterError {
    Combo(ComboError),
    /// 그 에이전트의 「키 넣기」 줄이 이미 [`KEYS_PER_AGENT_MAX`] 개다.
    TooMany,
}

impl From<ComboError> for EnterError {
    fn from(e: ComboError) -> Self {
        Self::Combo(e)
    }
}
impl From<sqlx::Error> for EnterError {
    fn from(e: sqlx::Error) -> Self {
        Self::Combo(e.into())
    }
}

/// 한 tx 로 세운다: 목록 잠금 → 정의 잠금 → 주인·하네스 다시 읽기 → 입력 풀기 → 줄 상한 → 비밀(주인 다시 봄) → 봉인 1판 → 키 연결 →
/// 키 줄 → 부여 → 허용 목록 끝(한 번도 설정 안 했으면 로컬 줄 먼저, 기본이 없으면 맨 앞이 기본) → 「설정함」 표지.
/// 어디서든 실패하면 아무것도 남지 않는다. 주인이 아닌 것·에이전트가 없는 것·지워진 것은 전부 `Forbidden` 이다.
pub async fn enter(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent_id: &str,
    body: &Value,
    s: Sealed<'_>,
) -> Result<Entered, EnterError> {
    use super::exec_credential as xc;
    if !session_human(account, auth) {
        return Err(ComboError::Forbidden.into());
    }
    let actor = super::exec_combo::human(account, auth)?;
    super::exec_combo::uuid(agent_id, "agentId")?;
    let mut tx = pool.begin().await?;
    sqlx::query(xc::ALLOW_LOCK_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    super::grant_keep::lock(&mut tx, agent_id).await?;
    let harness: String = sqlx::query_scalar(AGENT_HARNESS_SQL)
        .bind(actor)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let input = parse_with(body, account, auth, &harness, xc::line_harness_on())?;
    // 줄로 돌 하네스 — 넣기 감사에 싣는다(H7: 기본 하네스 밖일 수 있다).
    let harness = input.harnesses.first().cloned().unwrap_or(harness);
    let have: i64 = sqlx::query_scalar(ENTERED_COUNT_SQL)
        .bind(agent_id)
        .fetch_one(&mut *tx)
        .await?;
    if have >= KEYS_PER_AGENT_MAX {
        return Err(EnterError::TooMany);
    }
    let (secret_name, link_name, line_name) = names(s.secret_id, &input.label);
    sqlx::query_scalar::<_, i32>(SECRET_INSERT_SQL)
        .bind(s.secret_id)
        .bind(&secret_name)
        .bind(actor)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    sqlx::query(VERSION_INSERT_SQL)
        .bind(s.secret_id)
        .bind(s.sealed)
        .bind(s.size_bytes)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    let env_json = env_column(&input.env, s.env)?;
    let link_id = sqlx::query_scalar::<_, String>(KEY_LINK_INSERT_EXTRA_SQL)
        .bind(actor)
        .bind(&link_name)
        .bind(&input.base_url)
        .bind(s.secret_id)
        .bind(input.model.as_deref())
        .bind(env_json)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let credential_id = sqlx::query_scalar::<_, String>(xc::KEY_INSERT_SQL)
        .bind(actor)
        .bind(&line_name)
        .bind(&link_id)
        .bind(&input.harnesses)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    sqlx::query(xc::ALLOW_SEED_LOCAL_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    // H7 — 줄의 하네스가 집합에 새로 드나(247 트리거가 집합에 넣고 이 에이전트의 비밀 부여를 정지한다, X5b security ①).
    let new_harness = xc::line_new_harness(&mut tx, agent_id, &credential_id)
        .await
        .ok()
        .flatten();
    sqlx::query_scalar::<_, i32>(xc::ALLOW_ADD_SQL)
        .bind(actor)
        .bind(agent_id)
        .bind(&credential_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComboError::Forbidden)?;
    // 부여는 줄을 넣은 **뒤에** 건다 — 새 하네스로 집합이 바뀌면 그 앞의 부여는 정지되지만, 사람이 이 하네스로 돌 줄이라고 보고
    // 방금 넣은 키의 부여는 바뀐 정의 위에서 준 것이다. 하네스가 같으면 순서는 뜻이 없다.
    sqlx::query(GRANT_INSERT_SQL)
        .bind(s.secret_id)
        .bind(agent_id)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    let recorded = super::exec_line_device::record_in(
        &mut tx,
        actor,
        agent_id,
        &credential_id,
        input.device.as_deref(),
    )
    .await?;
    sqlx::query(xc::ALLOW_PROMOTE_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(xc::ALLOW_MARK_SQL)
        .bind(actor)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    let reason = super::agent_harness::SUSPEND_REASON;
    let stopped = super::grant_pause::stopped_in(&mut tx, agent_id, reason).await;
    tx.commit().await?;
    Ok(Entered {
        stopped,
        credential_id,
        provider: input.provider,
        harness,
        new_harness,
        device: input.device.filter(|_| recorded.on_line()),
    })
}

// ---------------------------------------------------------------------------------------------
// HTTP 길
// ---------------------------------------------------------------------------------------------

pub struct KeyEnterState {
    pub(super) write: PgPool,
    pub(super) trust: std::sync::Arc<crate::trust_proxy::TrustProxy>,
    pub(super) keyring: crate::secrets::keyring::SecretKeyring,
    pub(super) limiter: crate::rate_limit::RateLimiter,
}

/// 기동 한 번: 키를 읽어 확인값과 맞춘다. 보관소가 꺼졌거나 키가 맞지 않으면 `Ok(None)` — 이 길을 붙이지 않는다.
pub async fn load_state(
    write: PgPool,
    trust: std::sync::Arc<crate::trust_proxy::TrustProxy>,
) -> Result<Option<KeyEnterState>, String> {
    let v = crate::secrets::verify::load_verified_from_env(&write).await?;
    Ok(v.and_then(|v| v.keyring).map(|keyring| KeyEnterState {
        write,
        trust,
        keyring,
        limiter: crate::rate_limit::RateLimiter::default(),
    }))
}

/// `POST /exec/agents/{agentId}/keys` — `{ provider | baseUrl, value }` → 201 `{ id, deviceRecorded }`(자격 줄 id · 보낸 기기를 적었나).
/// 순서: 사람의 로그인 세션(PAT 아님) → 기기 판정 켜짐 → 속도 제한 → 값 꼴 → 한 tx. 감사에는 줄 id·공급자·하네스만 싣는다(값·주소 없음).
pub async fn enter_route(
    axum::extract::State(st): axum::extract::State<std::sync::Arc<KeyEnterState>>,
    crate::auth::RequireAccount(me, auth): crate::auth::RequireAccount,
    axum::extract::Path(agent_id): axum::extract::Path<String>,
    parts: axum::http::request::Parts,
    raw: axum::body::Bytes,
) -> axum::response::Response {
    use super::exec_combo_routes::{body_json, fail, json_ok};
    use crate::directory::json_err;
    use axum::http::StatusCode;
    if !session_human(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    if !gate_open(super::secret_device::mode()) {
        return json_err(
            StatusCode::CONFLICT,
            "device_gate_off",
            "key entry needs the device check to be on",
        );
    }
    let verdict = st.limiter.hit(&format!("exec-key:{}", me.id), RATE);
    if !verdict.allowed {
        return crate::rate_limit::too_many(verdict, false);
    }
    let body = match body_json(&raw) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let Some(value) = key_value(&body) else {
        return fail(ComboError::Invalid("value"));
    };
    let secret_id: String = match sqlx::query_scalar(NEW_ID_SQL).fetch_one(&st.write).await {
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
    // 꼴이 틀린 env 는 `enter` 의 입력 풀기가 거절한다.
    let env = body
        .get("env")
        .and_then(parse_env)
        .and_then(|e| seal_env(&st.keyring, &secret_id, &e));
    // 저장부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 기기에 보내기와 감사까지 간다.
    super::agent_disable::detached(async move {
        let s = Sealed {
            secret_id: &secret_id,
            sealed: &sealed,
            size_bytes: value.len() as i32,
            env: env.as_deref(),
        };
        match enter(&st.write, &me, &auth, &agent_id, &body, s).await {
            Ok(done) => {
                super::exec_credential_push::agents_changed(&st.write, vec![agent_id.clone()]);
                let ip = crate::writes_settings::ip_of(&parts, &st.trust);
                crate::write::record_audit(
                    &st.write,
                    crate::write::AuditEntry {
                        action: "exec.key.entered",
                        actor_id: Some(&me.id),
                        actor_handle: Some(&me.handle),
                        target: Some(&agent_id),
                        ip: ip.as_deref(),
                        detail: serde_json::json!({
                            "credentialId": done.credential_id,
                            "provider": done.provider.unwrap_or("custom"),
                            "harness": done.harness,
                            "operatorId": done.device,
                        }),
                    },
                )
                .await;
                // 「키 넣기」는 로그인 세션만 받는다.
                super::grant_pause::notify_line(&me, true, done.stopped.clone());
                if let Some(h) = &done.new_harness {
                    // H1(D3)·X5b 와 같은 감사 — 하네스 집합이 저절로 늘었고 부여가 정지됐다.
                    for (action, detail) in [
                        (
                            "agent.harnesses.auto",
                            serde_json::json!({ "credentialId": done.credential_id, "added": [h] }),
                        ),
                        (
                            "secret.grant.suspended",
                            serde_json::json!({ "reason": super::agent_harness::SUSPEND_REASON,
                                "fields": ["harnesses"], "added": [h], "credentialId": done.credential_id }),
                        ),
                    ] {
                        crate::write::record_audit(
                            &st.write,
                            crate::write::AuditEntry {
                                action,
                                actor_id: Some(&me.id),
                                actor_handle: Some(&me.handle),
                                target: Some(&agent_id),
                                ip: ip.as_deref(),
                                detail,
                            },
                        )
                        .await;
                    }
                }
                json_ok(
                    StatusCode::CREATED,
                    serde_json::json!({ "id": done.credential_id, "deviceRecorded": done.device.is_some() }),
                )
            }
            Err(EnterError::Combo(e)) => fail(e),
            Err(EnterError::TooMany) => json_err(
                StatusCode::CONFLICT,
                "too_many_keys",
                "this agent already has the maximum number of entered keys",
            ),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub fn routes(
    st: KeyEnterState,
    auth: crate::auth::AuthPools,
    cors: std::sync::Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<std::sync::Arc<KeyEnterState>>::new()
        .post("/exec/agents/{agentId}/keys", enter_route)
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
        router: t.router.with_state(std::sync::Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Via;
    use serde_json::json;

    fn account(kind: &str, role: &str) -> Account {
        Account {
            id: "00000000-0000-4000-8000-000000000001".into(),
            handle: "h".into(),
            display_name: "H".into(),
            kind: kind.into(),
            is_admin: matches!(role, "owner" | "admin"),
            role: role.into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }
    fn via() -> Auth {
        Auth {
            via: Some(Via::Session),
            ..Auth::default()
        }
    }

    #[test]
    fn provider_must_match_the_harness_protocol() {
        let m = account("human", "member");
        let ok = parse(
            &json!({"provider": "anthropic", "value": "k"}),
            &m,
            &via(),
            "claude-code",
        )
        .unwrap();
        assert_eq!(ok.base_url, "https://api.anthropic.com");
        assert_eq!(ok.harnesses, vec!["claude-code"]);
        assert!(matches!(
            parse(
                &json!({"provider": "openai", "value": "k"}),
                &m,
                &via(),
                "claude-code"
            ),
            Err(ComboError::Invalid("provider"))
        ));
        assert!(
            parse(
                &json!({"provider": "openai", "value": "k"}),
                &m,
                &via(),
                "codex"
            )
            .is_ok()
        );
        assert!(matches!(
            parse(
                &json!({"provider": "nope", "value": "k"}),
                &m,
                &via(),
                "codex"
            ),
            Err(ComboError::Invalid("provider"))
        ));
    }

    #[test]
    fn chosen_harness_only_on_line_harness() {
        let a = account("human", "member");
        let body = json!({"provider": "openai", "value": "k", "harness": "codex"});
        // 꺼짐: 기본 하네스 밖은 거절, 같으면 받는다.
        assert!(matches!(
            parse_with(&body, &a, &via(), "claude-code", false),
            Err(ComboError::Invalid("harness"))
        ));
        assert!(parse_with(&body, &a, &via(), "codex", false).is_ok());
        // 켜짐: 고른 하네스로 줄을 만들고, 공급자는 그 하네스와 맞아야 한다.
        let ok = parse_with(&body, &a, &via(), "claude-code", true).unwrap();
        assert_eq!(ok.harnesses, vec!["codex"]);
        assert_eq!(ok.provider, Some("openai"));
        let bad = json!({"provider": "anthropic", "value": "k", "harness": "codex"});
        assert!(matches!(
            parse_with(&bad, &a, &via(), "claude-code", true),
            Err(ComboError::Invalid("provider"))
        ));
        for h in [json!("gemini"), json!("../codex"), json!(1)] {
            let b = json!({"provider": "openai", "value": "k", "harness": h});
            assert!(matches!(
                parse_with(&b, &a, &via(), "claude-code", true),
                Err(ComboError::Invalid("harness"))
            ));
        }
    }

    #[test]
    fn every_key_harness_has_exactly_one_provider() {
        for h in super::super::exec_credential::KEY_HARNESSES {
            let n = PROVIDERS.iter().filter(|p| p.harnesses.contains(h)).count();
            assert_eq!(n, 1, "{h}");
        }
        for p in PROVIDERS {
            assert_eq!(base_url_ok(p.base_url).as_deref(), Some(p.base_url));
        }
    }

    #[test]
    fn custom_address_is_for_managers_only() {
        let body = json!({"baseUrl": "https://gw.example.com", "value": "k"});
        assert!(matches!(
            parse(&body, &account("human", "member"), &via(), "codex"),
            Err(ComboError::Forbidden)
        ));
        let ok = parse(&body, &account("human", "admin"), &via(), "codex").unwrap();
        assert_eq!(ok.provider, None);
        assert_eq!(ok.label, "gw.example.com");
        assert_eq!((ok.model.clone(), ok.env.len()), (None, 0));
        assert!(matches!(
            parse(
                &json!({"baseUrl": "http://gw.example.com", "value": "k"}),
                &account("human", "admin"),
                &via(),
                "codex"
            ),
            Err(ComboError::Invalid("baseUrl"))
        ));
        // 둘 다 주거나 둘 다 없으면 거절. 모르는 칸도 거절.
        for b in [
            json!({"value": "k"}),
            json!({"provider": "openai", "baseUrl": "https://gw.example.com", "value": "k"}),
            json!({"provider": "openai", "value": "k", "name": "x"}),
        ] {
            assert!(parse(&b, &account("human", "admin"), &via(), "codex").is_err());
        }
    }

    #[test]
    fn custom_lines_take_a_model_and_any_env_name() {
        let admin = account("human", "admin");
        let ok = parse(
            &json!({"baseUrl": "https://gw.example.com", "value": "k", "model": " vendor/m-1 ",
                    "env": {"API_TIMEOUT_MS": "600000", "https_proxy": "http://proxy.example.com", "MY_CUSTOM_KEY": "v"}}),
            &admin,
            &via(),
            "claude-code",
        )
        .unwrap();
        assert_eq!(ok.model.as_deref(), Some("vendor/m-1"));
        assert_eq!(ok.env.len(), 3);
        for (b, code) in [
            (
                json!({"baseUrl": "https://gw.example.com", "value": "k", "env": {"A=B": "/x"}}),
                "env",
            ),
            (
                json!({"baseUrl": "https://gw.example.com", "value": "k", "env": {"HARKROOM_TURN_ID": "x"}}),
                "env",
            ),
            (
                json!({"baseUrl": "https://gw.example.com", "value": "k", "model": "a b"}),
                "model",
            ),
            (
                json!({"baseUrl": "https://gw.example.com", "value": "k", "model": 3}),
                "model",
            ),
            // 공급자 표 줄은 하네스 공식 경로 그대로 — 모델·env 를 받지 않는다.
            (
                json!({"provider": "anthropic", "value": "k", "model": "m"}),
                "provider",
            ),
            (
                json!({"provider": "anthropic", "value": "k", "env": {}}),
                "provider",
            ),
        ] {
            assert!(
                matches!(parse(&b, &admin, &via(), "claude-code"), Err(ComboError::Invalid(c)) if c == code),
                "{b}"
            );
        }
    }

    /// 추가 env 는 봉인 글로만 저장되고, 같은 비밀 id 로만 열린다. 봉인 전에 넣은 줄도 읽힌다.
    #[test]
    fn extra_env_is_stored_sealed_and_opens_only_for_its_secret() {
        let ring = crate::secrets::keyring::test_ring();
        let env = parse_env(&json!({"MY_CUSTOM_KEY": "hidden-value"})).unwrap();
        let sealed = seal_env(&ring, "s1", &env).unwrap();
        let column = env_column(&env, Some(&sealed)).unwrap();
        assert!(!column.contains("hidden-value") && !column.contains("MY_CUSTOM_KEY"));
        let stored = StoredEnv::read(Some(&column)).unwrap();
        assert!(!format!("{stored:?}").contains(&sealed));
        assert_eq!(stored.clone().open(Some(&ring), "s1"), Some(env.clone()));
        assert_eq!(stored.clone().open(Some(&ring), "s2"), None);
        assert_eq!(stored.open(None, "s1"), None);
        // 키 값 봉투를 env 자리에 옮겨도 열리지 않는다.
        let key = ring.seal(
            b"{}",
            &crate::secrets::keyring::SecretAad {
                secret_id: "s1",
                version: 1,
                kind: crate::secrets::keyring::SecretKind::Text,
            },
        );
        assert_eq!(StoredEnv::Sealed(key).open(Some(&ring), "s1"), None);
        // 봉인 글 없이는 적지 않는다.
        assert!(matches!(
            env_column(&env, None),
            Err(ComboError::Invalid("env"))
        ));
        assert_eq!(env_column(&ExtraEnv::default(), None).unwrap(), "{}");
        let old = StoredEnv::read(Some(r#"{"MAX_THINKING_TOKENS":"16000"}"#)).unwrap();
        assert_eq!(old.open(None, "s1").unwrap().len(), 1);
        assert_eq!(StoredEnv::read(Some(r#"{"$sealed":"x","A":"1"}"#)), None);
    }

    #[test]
    fn host_label_fits_the_line_name() {
        assert_eq!(host_label("https://gw.example.com/v1"), "gw.example.com");
        assert_eq!(host_label("https://gw.example.com:8443"), "gw.example.com");
        let (_, _, line) = names(
            "0a1b2c3d-0000-4000-8000-000000000001",
            &host_label(&format!("https://{}.example.com", "a".repeat(80))),
        );
        assert!(line.chars().count() <= 64);
    }

    #[test]
    fn key_value_is_one_trimmed_line_within_the_cap() {
        assert_eq!(
            key_value(&json!({"value": "  sk-abc \n"}))
                .unwrap()
                .as_slice(),
            b"sk-abc"
        );
        for bad in [
            json!({}),
            json!({"value": ""}),
            json!({"value": "a b"}),
            json!({"value": 3}),
        ] {
            assert!(key_value(&bad).is_none());
        }
        assert!(key_value(&json!({"value": "a".repeat(KEY_MAX_BYTES)})).is_some());
        assert!(key_value(&json!({"value": "a".repeat(KEY_MAX_BYTES + 1)})).is_none());
    }

    #[test]
    fn names_come_from_the_secret_id_only() {
        let (secret, link, line) = names("0a1b2c3d-0000-4000-8000-000000000001", "Anthropic");
        assert_eq!(secret, "exec-0a1b2c3d000040008000000000000001");
        assert_eq!(link, "exec:0a1b2c3d000040008000000000000001");
        assert_eq!(line, "API key · Anthropic · 0a1b2c3d");
        assert!(secret.len() <= 64 && link.len() <= 64 && line.chars().count() <= 64);
    }

    #[test]
    fn writes_recheck_the_owner_in_the_same_statement() {
        for sql in [AGENT_HARNESS_SQL, SECRET_INSERT_SQL] {
            assert!(sql.contains("c.owner_account_id = $"));
            assert!(sql.contains("a.deleted_at is null"));
        }
        assert!(SECRET_INSERT_SQL.contains("exec_entered"));
        assert!(GRANT_INSERT_SQL.contains("null, null"));
    }

    #[test]
    fn only_a_login_session_of_a_person_gets_in() {
        let with = |via| Auth {
            via: Some(via),
            ..Auth::default()
        };
        let m = account("human", "member");
        assert!(session_human(&m, &with(Via::Session)));
        assert!(!session_human(&m, &with(Via::Pat)));
        assert!(!session_human(&m, &with(Via::Operator)));
        assert!(!session_human(&m, &Auth::default()));
        assert!(!session_human(
            &account("agent", "member"),
            &with(Via::Session)
        ));
        assert!(!session_human(&account("human", "owner"), &with(Via::Pat)));
    }

    #[test]
    fn the_path_opens_only_when_the_device_check_really_blocks() {
        use super::super::secret_device::Mode;
        assert!(gate_open(Mode::On));
        assert!(!gate_open(Mode::Off));
        assert!(!gate_open(Mode::Shadow));
        assert_eq!((RATE.window_ms, RATE.max), (60_000, 10));
    }
}
