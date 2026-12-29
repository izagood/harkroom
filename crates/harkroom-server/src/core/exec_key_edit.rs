//! 넣은 키의 설정 고치기 — 키를 지우고 다시 넣지 않고 주소·모델·추가 env·값을 고친다. 줄·연결·부여·목록 순서는 그대로다
//! (줄 id 가 바뀌지 않는다). 에이전트마다 넣은 키도 같은 길로 고친다.
//!
//! | 줄 | 하는 일 |
//! |---|---|
//! | `GET /exec/keys/{credentialId}/settings` | 지금 설정 — `{ provider, custom, baseUrl, model, envNames }` |
//! | `PUT /exec/keys/{credentialId}/settings` | `{ baseUrl?, model?, env?, value? }` → 200 `{ id }` |
//!
//! - 누가: **그 비밀의 주인인 사람의 로그인 세션**만. 커스텀 설정은 넣을 때와 같이 관리자이기도 해야 한다. 없는 것·남의 것은
//!   가르지 않고 `Forbidden` 이다.
//! - 공급자 표의 키는 고칠 설정이 없다(값만 바꾼다). 공급자와 커스텀을 서로 바꾸지 않는다 — 줄이 도는 하네스가 달라져 쓰던 에이전트의
//!   연결이 깨진다.
//! - 빠진 칸은 그대로 둔다. `model: null`·빈 글은 비운다. `env` 는 통째로 바꾸되, 값이 `null` 인 이름은 저장된 값을 그대로 쓴다 —
//!   읽기는 이름만 준다.
//! - 주소가 바뀌면 `value` 도 있어야 한다([`EditError::ValueRequired`]).
//! - 턴은 임대마다 이 줄을 새로 읽는다 — 고친 값은 다음 턴부터 쓰이고 도는 턴은 그대로다.
//! - 값과 env 값은 답·감사·오류·로그 어디에도 싣지 않는다.
use super::exec_combo::{ComboError, base_url_ok, can_manage, human, uuid};
use super::exec_key_central::{self as kc, provider_of};
use super::exec_key_enter::{self as ke, KeyEnterState};
use super::exec_key_replace as rp;
use crate::auth::{Account, Auth, RequireAccount};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::sync::Arc;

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

/// 내 키 줄과 그 연결 — (비밀, 연결, 주소, 모델, env).
macro_rules! settings {
    ($tail:literal) => {
        concat!(
            "select s.id::text, k.id::text, k.base_url, k.model, k.env::text from exec_credential c \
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

pub const LINK_UPDATE_SQL: &str = "update exec_key_link set base_url = $2, model = $3, env = $4::jsonb, updated_at = now() \
     where id = $1::uuid";

/// 서버가 지은 이름일 때만 새 주소의 이름으로 바꾼다 — 사람이 지은 이름은 덮지 않는다.
pub const LINE_NAME_SQL: &str =
    "update exec_credential set name = $3 where id = $1::uuid and name = $2";

type Settings = (String, String, String, Option<String>, String);

#[derive(Debug)]
pub enum EditError {
    Combo(ComboError),
    /// 주소가 바뀌는데 키 값이 없다.
    ValueRequired,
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edit {
    pub base_url: Option<String>,
    /// `Some(None)` = 비운다.
    pub model: Option<Option<String>>,
    /// 이름 → 새 값, `None` = 저장된 값 그대로.
    pub env: Option<Vec<(String, Option<String>)>>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// 본문의 설정 칸을 푼다. `value` 는 부른 쪽이 먼저 꺼낸다. 꼴이 어긋나면 그 칸 이름을 준다.
pub fn parse(body: &Value) -> Result<Edit, ComboError> {
    let o = body.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.keys()
        .any(|k| !matches!(k.as_str(), "baseUrl" | "model" | "env" | "value"))
    {
        return Err(ComboError::Invalid("body"));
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
        Some(Value::String(m)) if harkroom_proto::exec_key_env::model_ok(m.trim()) => {
            Some(Some(m.trim().to_owned()))
        }
        Some(_) => return Err(ComboError::Invalid("model")),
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
        Some(_) => return Err(ComboError::Invalid("env")),
    };
    Ok(Edit {
        base_url,
        model,
        env,
    })
}

/// 저장된 env 위에 고친 env 를 얹는다. 합친 결과를 넣을 때와 같은 규칙으로 본다. 저장된 적 없는 이름에 `None` 이 오면 거절한다.
fn merge_env(stored: &Value, edit: &[(String, Option<String>)]) -> Result<Value, ComboError> {
    const BAD: ComboError = ComboError::Invalid("env");
    let mut out = Map::new();
    for (k, v) in edit {
        let v = match v {
            Some(v) => Value::String(v.clone()),
            None => stored.get(k).cloned().ok_or(BAD)?,
        };
        out.insert(k.clone(), v);
    }
    let out = Value::Object(out);
    harkroom_proto::exec_key_env::parse_env(&out).ok_or(BAD)?;
    Ok(out)
}

/// 커스텀 줄인가 — 주소가 공급자 표에 없거나, 커스텀만 가질 수 있는 설정이 있다.
fn is_custom(base_url: &str, model: Option<&str>, env: &Value) -> bool {
    provider_of(base_url) == "custom"
        || model.is_some()
        || env.as_object().is_some_and(|e| !e.is_empty())
}

fn actor<'a>(account: &'a Account, auth: &Auth) -> Result<&'a str, ComboError> {
    if !kc::may_enter(account, auth) {
        return Err(ComboError::Forbidden);
    }
    human(account, auth)
}

/// 지금 설정. env 는 이름만 준다.
pub async fn read(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
) -> Result<Value, ComboError> {
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let (_, _, base_url, model, env): Settings = sqlx::query_as(SETTINGS_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let env: Value = serde_json::from_str(&env).unwrap_or_else(|_| json!({}));
    let names: Vec<&String> = env
        .as_object()
        .map(|e| e.keys().collect())
        .unwrap_or_default();
    Ok(json!({
        "provider": provider_of(&base_url),
        "custom": is_custom(&base_url, model.as_deref(), &env),
        "baseUrl": base_url, "model": model, "envNames": names,
    }))
}

/// 무엇이 바뀌었나 — 감사에는 이 이름들과 새 판 번호만 싣는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub fields: Vec<&'static str>,
    pub version: Option<i32>,
}

/// 한 tx 로 고친다. `seal` 이 있으면 값도 새 판으로 바꾼다. 어디서든 실패하면 아무것도 바뀌지 않는다.
pub async fn edit<F>(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
    edit: &Edit,
    seal: Option<F>,
) -> Result<Edited, EditError>
where
    F: FnOnce(&str, i32) -> rp::SealedVersion + Send,
{
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let mut tx = pool.begin().await?;
    let (secret_id, link_id, base_url, model, env): Settings =
        sqlx::query_as(SETTINGS_FOR_UPDATE_SQL)
            .bind(actor)
            .bind(credential_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ComboError::Forbidden)?;
    let env: Value = serde_json::from_str(&env).unwrap_or_else(|_| json!({}));
    let mut fields = Vec::new();
    if !edit.is_empty() {
        if !is_custom(&base_url, model.as_deref(), &env) {
            return Err(ComboError::Invalid("provider").into());
        }
        if !can_manage(account, auth) {
            return Err(ComboError::Forbidden.into());
        }
        let new_url = edit.base_url.as_ref().unwrap_or(&base_url);
        let new_model = edit.model.as_ref().unwrap_or(&model);
        let new_env = match &edit.env {
            Some(e) => merge_env(&env, e)?,
            None => env.clone(),
        };
        if *new_url != base_url {
            if provider_of(new_url) != "custom" {
                return Err(ComboError::Invalid("baseUrl").into());
            }
            if seal.is_none() {
                return Err(EditError::ValueRequired);
            }
            fields.push("baseUrl");
        }
        if *new_model != model {
            fields.push("model");
        }
        if new_env != env {
            fields.push("env");
        }
        if !fields.is_empty() {
            sqlx::query(LINK_UPDATE_SQL)
                .bind(&link_id)
                .bind(new_url)
                .bind(new_model.as_deref())
                .bind(new_env.to_string())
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
    let version = match seal {
        Some(seal) => {
            fields.push("value");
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
            "changing the address needs the key again",
        ),
    }
}

pub async fn read_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
) -> Response {
    match read(&st.write, &me, &auth, &credential_id).await {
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
        Err(e) => return fail(e.into()),
    };
    let seal = value
        .as_ref()
        .map(|v| |secret_id: &str, version: i32| rp::seal_text(&st.keyring, v, secret_id, version));
    match edit(&st.write, &me, &auth, &credential_id, &input, seal).await {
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
                matches!(parse(&b), Err(ComboError::Invalid(f)) if f == field),
                "{b}"
            );
        }
    }

    #[test]
    fn a_null_env_value_keeps_what_is_stored() {
        let stored = json!({"MAX_THINKING_TOKENS": "1", "DISABLE_TELEMETRY": "1"});
        let keep = |n: &str| (n.to_owned(), None);
        let got = merge_env(
            &stored,
            &[
                keep("MAX_THINKING_TOKENS"),
                ("ANTHROPIC_MODEL".into(), Some("m".into())),
            ],
        )
        .unwrap();
        assert_eq!(
            got,
            json!({"MAX_THINKING_TOKENS": "1", "ANTHROPIC_MODEL": "m"})
        );
        assert!(merge_env(&stored, &[keep("ANTHROPIC_MODEL")]).is_err());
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
