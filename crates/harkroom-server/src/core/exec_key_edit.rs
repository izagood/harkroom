//! 넣은 키의 설정 고치기 — 키를 지우고 다시 넣지 않고 주소·모델·추가 env·값을 고친다. 줄·연결·부여·목록 순서는 그대로다
//! (줄 id 가 바뀌지 않는다). 에이전트마다 넣은 키도 같은 길로 고친다.
//!
//! | 줄 | 하는 일 |
//! |---|---|
//! | `GET /exec/keys/{credentialId}/settings` | 지금 설정 — `{ provider, custom, baseUrl, model, envNames, lineModels, command, keyIsolation, commandRules }` |
//! | `PUT /exec/keys/{credentialId}/settings` | `{ baseUrl?, model?, env?, command?, value? }` → 200 `{ id }` |
//!
//! - 누가: **그 비밀의 주인인 사람의 로그인 세션**만. 커스텀 설정은 넣을 때와 같이 관리자이기도 해야 한다. 없는 것·남의 것은
//!   가르지 않고 `Forbidden` 이다.
//! - `command` 는 그 키로 도는 claude-code 턴의 권한 모드·추가 인자다(규칙 `harkroom_proto::exec_key_command`). `null` 이면 기본값으로
//!   되돌린다. 키를 다시 넣지 않아도 되고, 공급자 표의 `anthropic` 키도 고칠 수 있다. 거절은 `error.code`·`error.name` 으로 까닭을 댄다.
//! - 공급자 표의 키는 그 밖에 고칠 설정이 없다(값만 바꾼다). 공급자와 커스텀을 서로 바꾸지 않는다 — 줄이 도는 하네스가 달라져 쓰던 에이전트의
//!   연결이 깨진다.
//! - 빠진 칸은 그대로 둔다. `model: null`·빈 글은 비운다. `env` 는 통째로 바꾸되, 값이 `null` 인 이름은 저장된 값을 그대로 쓴다 —
//!   읽기는 이름만 준다.
//! - 주소를 바꾸거나 [`KEYLESS_ENV`] 밖의 env 를 더하고 바꿀 때는 `value` 도 있어야 한다([`EditError::ValueRequired`]). 지우기는 없어도 된다.
//! - 주소를 바꿀 때 [`KEYLESS_ENV`] 밖의 저장된 값은 이어 쓰지 않는다 — 다시 넣거나 지운다([`EditError::EnvValueRequired`]).
//! - env 는 봉인해 저장한다(`exec_key_enter::StoredEnv`). 여기서도 이름만 내준다.
//! - 턴은 임대마다 이 줄을 새로 읽는다 — 고친 값은 다음 턴부터 쓰이고 도는 턴은 그대로다.
//! - 값과 env 값은 답·감사·오류·로그 어디에도 싣지 않는다.
use super::exec_combo::{ComboError, base_url_ok, can_manage, human, uuid};
use super::exec_key_central::{self as kc, provider_of};
use super::exec_key_enter::{self as ke, KeyEnterState, StoredEnv};
use super::exec_key_replace as rp;
use crate::auth::{Account, Auth, RequireAccount};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::Response;
use harkroom_proto::exec_key_command::{self as kcmd, CommandError, KeyCommand};
use harkroom_proto::exec_key_env::{ExtraEnv, parse_env};
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// 키를 다시 넣지 않고 더하거나 바꿀 수 있는 env 이름 — 모델과 동작만 정한다. 그 밖의 이름은 무엇을 하는지 모르므로 키를 다시 받는다.
/// 데스크톱 `lib/execKeyEnv.ts` 의 같은 목록과 맞춘다.
pub const KEYLESS_ENV: &[&str] = &[
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "CLAUDE_CODE_AUTO_MODE_MODEL",
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    "CLAUDE_CODE_AUTO_MODE_SERVER",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "MAX_THINKING_TOKENS",
    "DISABLE_TELEMETRY",
    "DISABLE_ERROR_REPORTING",
    "DISABLE_AUTOUPDATER",
    "DISABLE_PROMPT_CACHING",
];

fn keyless(name: &str) -> bool {
    KEYLESS_ENV.contains(&name)
}

/// 한곳에서 다루는 길의 권한에 더해 쓰는 것. 키 연결 고치기·줄 이름 바꾸기 길이 이미 쓰는 권한이다(새 GRANT 없음).
pub const EDIT_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_key_link", "UPDATE"),
    ("exec_credential.name", "UPDATE"),
];

pub fn privileges() -> Vec<(&'static str, &'static str)> {
    let mut out = kc::privileges();
    for p in EDIT_PRIVILEGES {
        if !out.contains(p) {
            out.push(*p);
        }
    }
    out
}

/// 내 키 줄과 그 연결 — (비밀, 연결, 주소, 모델, env, 명령).
macro_rules! settings {
    ($tail:literal) => {
        concat!(
            "select s.id::text, k.id::text, k.base_url, k.model, k.env::text, k.command::text from exec_credential c \
               join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
              where c.id = $2::uuid and c.kind = 'key' and s.exec_entered and s.kind = 'text' \
                and s.owner_account_id = $1::uuid",
            $tail
        )
    };
}
pub const SETTINGS_SQL: &str = settings!("");
/// 고치기용 — 비밀과 연결을 같이 잠근다(값 바꾸기·지우기·다른 고치기와 줄 선다).
pub const SETTINGS_FOR_UPDATE_SQL: &str = settings!(" for update of s, k");

pub const LINK_UPDATE_SQL: &str = "update exec_key_link set base_url = $2, model = $3, env = $4::jsonb, command = $5::jsonb, updated_at = now() \
     where id = $1::uuid";

/// 이 키를 모델 없이 쓰는 claude-code 연결이 있는가 — 모델을 고르기 전이라 아직 안 도는 줄은 세지 않는다.
pub const LINE_WITHOUT_MODEL_SQL: &str = "select exists (select 1 from agent_exec_credential \
      where credential_id = $1::uuid and coalesce(model, '') = '' and not needs_model \
        and coalesce(harness, 'claude-code') = 'claude-code')";

/// 서버가 지은 이름일 때만 새 주소의 이름으로 바꾼다 — 사람이 지은 이름은 덮지 않는다.
pub const LINE_NAME_SQL: &str =
    "update exec_credential set name = $3 where id = $1::uuid and name = $2";

/// 모델 목록(`exec_key_models`)을 못 받은 까닭은 옛 주소의 것이다 — 주소가 바뀌면 지운다. 목록은 주소를 함께 적어 두어 저절로 가려진다.
pub const FAILED_CLEAR_SQL: &str = "update exec_key_models set failed_code = null, failed_at = null where credential_id = $1::uuid";

type Settings = (
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
);

#[derive(Debug)]
pub enum EditError {
    Combo(ComboError),
    /// 키 값을 같이 넣어야 하는 고치기인데 없다.
    ValueRequired,
    /// 주소가 바뀌는데 이어 쓰지 않는 env 값이 비었다.
    EnvValueRequired,
    /// 명령(또는 명령과 추가 env 의 짝)을 받지 않는다.
    Command(CommandError),
}

impl From<CommandError> for EditError {
    fn from(e: CommandError) -> Self {
        Self::Command(e)
    }
}
impl From<ComboError> for EditError {
    fn from(e: ComboError) -> Self {
        Self::Combo(e)
    }
}
impl From<sqlx::Error> for EditError {
    fn from(e: sqlx::Error) -> Self {
        Self::Combo(e.into())
    }
}

/// 받은 고치기. 키 값은 싣지 않는다(따로 `Zeroizing` 으로 든다).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Edit {
    pub base_url: Option<String>,
    /// `Some(None)` = 비운다.
    pub model: Option<Option<String>>,
    /// 이름 → 새 값, `None` = 저장된 값 그대로.
    pub env: Option<Vec<(String, Option<String>)>>,
    /// 기본값(`is_default`)이면 되돌린다.
    pub command: Option<KeyCommand>,
}

/// env 값은 싣지 않는다.
impl std::fmt::Debug for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Option<Vec<&String>> = self
            .env
            .as_ref()
            .map(|e| e.iter().map(|(k, _)| k).collect());
        f.debug_struct("Edit")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("env", &env)
            .field("command", &self.command)
            .finish()
    }
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// 주소·모델·추가 env 를 고치는가 — 커스텀 줄만 된다.
    fn touches_custom(&self) -> bool {
        self.base_url.is_some() || self.model.is_some() || self.env.is_some()
    }
}

/// 본문의 설정 칸을 푼다. `value` 는 부른 쪽이 먼저 꺼낸다. 꼴이 어긋나면 그 칸 이름을 준다.
pub fn parse(body: &Value) -> Result<Edit, EditError> {
    let o = body.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.keys().any(|k| {
        !matches!(
            k.as_str(),
            "baseUrl" | "model" | "env" | "command" | "value"
        )
    }) {
        return Err(ComboError::Invalid("body").into());
    }
    let base_url = match o.get("baseUrl") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(base_url_ok)
                .ok_or(ComboError::Invalid("baseUrl"))?,
        ),
    };
    let model = match o.get("model") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(m)) if m.trim().is_empty() => Some(None),
        Some(Value::String(m)) if super::line_model::custom_model_ok(m.trim()) => {
            Some(Some(m.trim().to_owned()))
        }
        Some(_) => return Err(ComboError::Invalid("model").into()),
    };
    let env = match o.get("env") {
        None => None,
        Some(Value::Object(e)) => Some(
            e.iter()
                .map(|(k, v)| match v {
                    Value::Null => Ok((k.clone(), None)),
                    Value::String(s) => Ok((k.clone(), Some(s.clone()))),
                    _ => Err(ComboError::Invalid("env")),
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err(ComboError::Invalid("env").into()),
    };
    Ok(Edit {
        base_url,
        model,
        env,
        command: o.get("command").map(kcmd::parse).transpose()?,
    })
}

/// 저장된 env 위에 고친 env 를 얹는다. 합친 결과를 넣을 때와 같은 규칙으로 본다. 저장된 적 없는 이름에 `None` 이 오면 거절한다.
fn merge_env(stored: &ExtraEnv, edit: &[(String, Option<String>)]) -> Result<ExtraEnv, ComboError> {
    const BAD: ComboError = ComboError::Invalid("env");
    let mut out = Map::new();
    for (k, v) in edit {
        let v = match v {
            Some(v) => v.clone(),
            None => stored
                .iter()
                .find_map(|(n, v)| (n == k).then(|| v.clone()))
                .ok_or(BAD)?,
        };
        out.insert(k.clone(), Value::String(v));
    }
    parse_env(&Value::Object(out)).ok_or(BAD)
}

/// 키를 다시 받아야 하는 고치기인가, 이어 쓰면 안 되는 env 를 이어 쓰려 하나. 적은 값이 저장된 값과 같은지는 말하지 않는다.
fn check_key(
    stored: &ExtraEnv,
    edit: &Edit,
    url_changed: bool,
    has_value: bool,
) -> Result<(), EditError> {
    let sets_env = edit
        .env
        .iter()
        .flatten()
        .any(|(k, v)| v.is_some() && !keyless(k));
    if (url_changed || sets_env) && !has_value {
        return Err(EditError::ValueRequired);
    }
    let keeps_env = match &edit.env {
        Some(e) => e.iter().any(|(k, v)| v.is_none() && !keyless(k)),
        None => stored.iter().any(|(k, _)| !keyless(k)),
    };
    if url_changed && keeps_env {
        return Err(EditError::EnvValueRequired);
    }
    Ok(())
}

/// 커스텀 줄인가 — 주소가 공급자 표에 없거나, 커스텀만 가질 수 있는 설정이 있다.
fn is_custom(base_url: &str, model: Option<&str>, env: &ExtraEnv) -> bool {
    provider_of(base_url) == "custom" || model.is_some() || !env.is_empty()
}

/// claude-code 로 도는 줄인가 — 명령은 이 줄만 고친다.
fn runs_claude(base_url: &str) -> bool {
    matches!(provider_of(base_url), "custom" | "anthropic")
}

/// 저장된 env 를 연다. 못 열면 그 칸을 이름으로 댄다.
fn open_env(st: &KeyEnterState, secret_id: &str, text: &str) -> Result<ExtraEnv, ComboError> {
    StoredEnv::read(Some(text))
        .and_then(|e| e.open(Some(&st.keyring), secret_id))
        .ok_or(ComboError::Invalid("env"))
}

fn actor<'a>(account: &'a Account, auth: &Auth) -> Result<&'a str, ComboError> {
    if !kc::may_enter(account, auth) {
        return Err(ComboError::Forbidden);
    }
    human(account, auth)
}

/// 지금 설정. env 는 이름만 준다.
pub async fn read(
    st: &KeyEnterState,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
) -> Result<Value, ComboError> {
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let (secret_id, _, base_url, model, env, command): Settings = sqlx::query_as(SETTINGS_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(&st.write)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let env = open_env(st, &secret_id, &env)?;
    let names: Vec<&String> = env.iter().map(|(k, _)| k).collect();
    let isolated = env
        .iter()
        .find(|(k, _)| k == kcmd::ISOLATION_ENV)
        .is_none_or(|(_, v)| kcmd::is_on(v));
    // 저장된 명령이 지금 규칙에 어긋나면 턴은 뜨지 않는다 — 까닭을 보이고 되돌릴 수 있게 한다.
    let (command, problem) = match kcmd::read(command.as_deref()) {
        Ok(c) => (c, None),
        Err(e) => (KeyCommand::default(), Some(e)),
    };
    let problem = problem.or_else(|| kcmd::check(&command, &env, true).err());
    Ok(json!({
        "command": (!command.is_default()).then(|| command.to_json()),
        "commandProblem": problem.map(|e| json!({ "code": e.code(), "name": e.name() })),
        "keyIsolation": isolated && !command.auto,
        "commandRules": runs_claude(&base_url).then(|| json!({
            "permissionModes": ["auto"],
            "args": kcmd::ARGS.iter().map(|(n, v)| json!({ "name": n, "value": v })).collect::<Vec<_>>(),
            "lockedArgs": kcmd::LOCKED_ARGS,
        })),
        "provider": provider_of(&base_url),
        "custom": is_custom(&base_url, model.as_deref(), &env),
        "baseUrl": base_url, "model": model, "envNames": names, "lineModels": true,
    }))
}

/// 무엇이 바뀌었나 — 감사에는 이 이름들과 새 판 번호만 싣는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub fields: Vec<&'static str>,
    pub version: Option<i32>,
}

/// 한 tx 로 고친다. `value` 가 있으면 키도 새 판으로 바꾼다. 어디서든 실패하면 아무것도 바뀌지 않는다.
pub async fn edit(
    st: &KeyEnterState,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
    edit: &Edit,
    value: Option<&[u8]>,
) -> Result<Edited, EditError> {
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let mut tx = st.write.begin().await?;
    let (secret_id, link_id, base_url, model, env_text, command_text): Settings =
        sqlx::query_as(SETTINGS_FOR_UPDATE_SQL)
            .bind(actor)
            .bind(credential_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ComboError::Forbidden)?;
    let mut fields = Vec::new();
    if !edit.is_empty() {
        let env = open_env(st, &secret_id, &env_text)?;
        let custom = is_custom(&base_url, model.as_deref(), &env);
        if edit.touches_custom() && !custom || edit.command.is_some() && !runs_claude(&base_url) {
            return Err(ComboError::Invalid("provider").into());
        }
        if !can_manage(account, auth) {
            return Err(ComboError::Forbidden.into());
        }
        let new_url = edit.base_url.as_ref().unwrap_or(&base_url);
        let new_model = edit.model.as_ref().unwrap_or(&model);
        let url_changed = *new_url != base_url;
        if url_changed {
            if provider_of(new_url) != "custom" {
                return Err(ComboError::Invalid("baseUrl").into());
            }
            fields.push("baseUrl");
        }
        check_key(&env, edit, url_changed, value.is_some())?;
        if *new_model != model {
            fields.push("model");
        }
        let new_env = match &edit.env {
            Some(e) => Some(merge_env(&env, e)?).filter(|e| *e != env),
            None => None,
        };
        // 저장된 명령이 어긋나 있어도 되돌리기는 된다 — 명령을 보내지 않았을 때만 저장된 것을 읽는다.
        let new_command = match &edit.command {
            Some(c) => c.clone(),
            None => kcmd::read(command_text.as_deref())?,
        };
        let command_json = (!new_command.is_default()).then(|| new_command.to_json().to_string());
        if edit.command.is_some()
            && (command_text.is_some() != command_json.is_some()
                || kcmd::read(command_text.as_deref()).ok().as_ref() != Some(&new_command))
        {
            fields.push("command");
        }
        // 판정 모델은 아래에서 연결 줄의 모델까지 고친 뒤에 본다.
        if edit.env.is_some() || edit.command.is_some() {
            kcmd::check(&new_command, new_env.as_ref().unwrap_or(&env), true)?;
        }
        let env_text = match &new_env {
            Some(e) => {
                fields.push("env");
                ke::env_column(e, ke::seal_env(&st.keyring, &secret_id, e).as_deref())?
            }
            None => env_text,
        };
        if !fields.is_empty() {
            sqlx::query(LINK_UPDATE_SQL)
                .bind(&link_id)
                .bind(new_url)
                .bind(new_model.as_deref())
                .bind(env_text)
                .bind(command_json)
                .execute(&mut *tx)
                .await?;
            if *new_model != model {
                sqlx::query(super::line_model::FOLLOW_KEY_SQL)
                    .bind(credential_id)
                    .bind(model.as_deref())
                    .bind(new_model.as_deref())
                    .bind(actor)
                    .execute(&mut *tx)
                    .await?;
            }
            // 공급자의 주소는 판정 모델을 스스로 안다. 직접 정한 주소는 모델이 정해져 있어야 명령이 막히지 않는다.
            if new_command.auto && provider_of(new_url) == "custom" {
                let missing: bool = sqlx::query_scalar(LINE_WITHOUT_MODEL_SQL)
                    .bind(credential_id)
                    .fetch_one(&mut *tx)
                    .await?;
                kcmd::check(&new_command, new_env.as_ref().unwrap_or(&env), !missing)?;
            }
        }
        // 목록이 꺼져 있으면 그 표의 권한을 확인하지 않은 것이다 — 건드리지 않는다.
        if url_changed && super::exec_key_models::enabled() {
            sqlx::query(FAILED_CLEAR_SQL)
                .bind(credential_id)
                .execute(&mut *tx)
                .await?;
        }
        let (old, new) = (ke::host_label(&base_url), ke::host_label(new_url));
        if old != new {
            sqlx::query(LINE_NAME_SQL)
                .bind(credential_id)
                .bind(ke::names(&secret_id, &old).2)
                .bind(ke::names(&secret_id, &new).2)
                .execute(&mut *tx)
                .await?;
        }
    }
    let version = match value {
        Some(v) => {
            fields.push("value");
            let seal = |id: &str, version: i32| rp::seal_text(&st.keyring, v, id, version);
            Some(rp::bump(&mut tx, actor, &secret_id, seal).await?.version)
        }
        None => None,
    };
    tx.commit().await?;
    Ok(Edited { fields, version })
}

// ---------------------------------------------------------------------------------------------
// HTTP 길
// ---------------------------------------------------------------------------------------------

type St = State<Arc<KeyEnterState>>;

fn fail(e: EditError) -> Response {
    match e {
        EditError::Combo(e) => super::exec_combo_routes::fail(e),
        EditError::ValueRequired => crate::directory::json_err(
            StatusCode::BAD_REQUEST,
            "key_required",
            "this change needs the key again",
        ),
        EditError::Command(e) => super::exec_combo_routes::json_ok(
            StatusCode::BAD_REQUEST,
            json!({ "error": {
                "code": e.code(),
                "message": "this command cannot be used for the key",
                "name": e.name(),
            } }),
        ),
        EditError::EnvValueRequired => crate::directory::json_err(
            StatusCode::BAD_REQUEST,
            "env_required",
            "changing the address needs the extra settings again",
        ),
    }
}

pub async fn read_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
) -> Response {
    match read(&st, &me, &auth, &credential_id).await {
        Ok(v) => super::exec_combo_routes::json_ok(StatusCode::OK, v),
        Err(e) => fail(e.into()),
    }
}

/// 순서: 로그인 세션 → 속도 제한 → 값 꼴(보냈을 때만) → 설정 꼴 → 한 tx.
pub async fn edit_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !kc::may_enter(&me, &auth) {
        return fail(ComboError::Forbidden.into());
    }
    // 값 바꾸기와 한 통으로 센다.
    let key = format!("exec-key-replace:{}", me.id);
    let verdict = st.limiter.hit(&key, rp::RATE);
    if !verdict.allowed {
        return crate::rate_limit::too_many(verdict, false);
    }
    let body = match super::exec_combo_routes::body_json(&raw) {
        Ok(v) => v,
        Err(e) => return fail(e.into()),
    };
    let value = match body.get("value") {
        None => None,
        Some(_) => match ke::key_value(&body) {
            Some(v) => Some(v),
            None => return fail(ComboError::Invalid("value").into()),
        },
    };
    let input = match parse(&body) {
        Ok(v) if v.is_empty() && value.is_none() => {
            return fail(ComboError::Invalid("body").into());
        }
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 고치기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
    let value = value.as_ref().map(|v| -> &[u8] { v });
    match edit(&st, &me, &auth, &credential_id, &input, value).await {
        Ok(done) => {
            let ip = crate::writes_settings::ip_of(&parts, &st.trust);
            crate::write::record_audit(
                &st.write,
                crate::write::AuditEntry {
                    action: "exec.key.edited",
                    actor_id: Some(&me.id),
                    actor_handle: Some(&me.handle),
                    target: Some(&credential_id),
                    ip: ip.as_deref(),
                    detail: json!({ "credentialId": credential_id, "fields": done.fields, "version": done.version }),
                },
            )
            .await;
            super::exec_combo_routes::json_ok(StatusCode::OK, json!({ "id": credential_id }))
        }
        Err(e) => fail(e),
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
    use crate::route_table::Table;
    let t = Table::<Arc<KeyEnterState>>::new()
        .get("/exec/keys/{credentialId}/settings", read_route)
        .put("/exec/keys/{credentialId}/settings", edit_route)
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

    #[test]
    fn missing_fields_stay_and_empty_model_clears() {
        let e = parse(&json!({})).unwrap();
        assert!(e.is_empty());
        for m in [json!(null), json!("  ")] {
            assert_eq!(parse(&json!({ "model": m })).unwrap().model, Some(None));
        }
        let e = parse(&json!({"model": " m-1 "})).unwrap();
        assert_eq!(e.model, Some(Some("m-1".into())));
        assert!(e.base_url.is_none() && e.env.is_none());
    }

    #[test]
    fn a_bad_field_is_named() {
        for (b, field) in [
            (json!({"baseUrl": "http://gw.example.com"}), "baseUrl"),
            (json!({"baseUrl": null}), "baseUrl"),
            (json!({"model": "a b"}), "model"),
            (json!({"env": {"A": 1}}), "env"),
            (json!({"env": []}), "env"),
            (json!({"provider": "openai"}), "body"),
        ] {
            assert!(
                matches!(parse(&b), Err(EditError::Combo(ComboError::Invalid(f))) if f == field),
                "{b}"
            );
        }
    }

    fn env(v: Value) -> ExtraEnv {
        parse_env(&v).unwrap()
    }

    #[test]
    fn a_null_env_value_keeps_what_is_stored() {
        let stored = env(json!({"MAX_THINKING_TOKENS": "1", "DISABLE_TELEMETRY": "1"}));
        let keep = |n: &str| (n.to_owned(), None);
        let got = merge_env(
            &stored,
            &[
                keep("MAX_THINKING_TOKENS"),
                ("ANTHROPIC_MODEL".into(), Some("m".into())),
            ],
        );
        let want = env(json!({"MAX_THINKING_TOKENS": "1", "ANTHROPIC_MODEL": "m"}));
        assert_eq!(got.unwrap(), want);
        assert!(merge_env(&stored, &[keep("ANTHROPIC_MODEL")]).is_err());
    }

    #[test]
    fn unknown_env_names_need_the_key_and_do_not_follow_a_new_address() {
        let stored = env(json!({"MAX_THINKING_TOKENS": "1", "MY_SETTING": "a"}));
        let verdict = |e: Value, url_changed, has_value| match check_key(
            &stored,
            &parse(&json!({ "env": e })).unwrap(),
            url_changed,
            has_value,
        ) {
            Ok(()) => "ok",
            Err(EditError::ValueRequired) => "key",
            Err(EditError::EnvValueRequired) => "env",
            Err(EditError::Combo(_) | EditError::Command(_)) => "other",
        };
        // 그대로 두기·지우기·아는 이름 바꾸기는 키 없이 된다.
        for e in [
            json!({"MAX_THINKING_TOKENS": null, "MY_SETTING": null}),
            json!({"MAX_THINKING_TOKENS": "2"}),
        ] {
            assert_eq!(verdict(e, false, false), "ok");
        }
        // 모르는 이름을 더하거나 값을 적으면(같은 값이어도) 키를 받는다.
        for e in [json!({"MY_SETTING": "a"}), json!({"OTHER": ""})] {
            assert_eq!(verdict(e.clone(), false, false), "key");
            assert_eq!(verdict(e, false, true), "ok");
        }
        // 주소를 바꿀 때는 모르는 이름의 옛 값을 잇지 않는다.
        assert_eq!(verdict(json!({"MY_SETTING": null}), true, true), "env");
        assert_eq!(verdict(json!({"MY_SETTING": "a"}), true, true), "ok");
        assert_eq!(
            verdict(json!({"MAX_THINKING_TOKENS": null}), true, true),
            "ok"
        );
        assert_eq!(verdict(json!({}), true, false), "key");
        let url_only = Edit::default();
        assert!(matches!(
            check_key(&stored, &url_only, true, true),
            Err(EditError::EnvValueRequired)
        ));
    }

    #[test]
    fn debug_shows_env_names_only() {
        let e = parse(&json!({"env": {"MY_SETTING": "hidden-value"}})).unwrap();
        let shown = format!("{e:?}");
        assert!(shown.contains("MY_SETTING") && !shown.contains("hidden-value"));
    }

    #[test]
    fn every_statement_checks_the_owner() {
        for sql in [SETTINGS_SQL, SETTINGS_FOR_UPDATE_SQL] {
            assert!(
                sql.contains("s.owner_account_id = $1::uuid") && sql.contains("s.exec_entered")
            );
        }
    }
}
