//! 직접 정한 주소의 API 키가 주는 모델 이름 목록 — 표 `exec_key_models`(326). **고르기용이다**: 턴을 막거나 권한을 정하는 데 쓰지 않는다.
//!
//! | 길 | 누가 | 하는 일 |
//! |---|---|---|
//! | `POST /agent/exec-combo/credential/models` | 오퍼레이터를 거친 에이전트 + 살아 있는 임대 | 청한 목록(또는 못 받은 까닭)을 적는다 |
//! | `GET /exec/keys/{credentialId}/models` | 그 키의 주인인 사람의 로그인 세션 | 지금 목록 |
//! | `PUT /exec/keys/{credentialId}/models` | 같음 | `{ baseUrl, models }` — 주인의 앱이 방금 넣은 키로 받은 목록을 적는다 |
//!
//! - 서버는 그 주소를 부르지 않는다. 오퍼레이터가 턴에 받은 키로 부른다. 그 때는 서버가 정한다: 자격 답에 [`ASK_FIELD`] 를 실은 턴뿐이다.
//! - 청하기([`claim`])는 **한 문장으로 먼저 적는다** — 키마다 하루(KST) 한 번이고, 못 받거나 답이 없어도 한 번이다. 겹친 턴은 하나만 청함을 받는다.
//! - 청할 때 임대·자격 줄·주소·키 판을 함께 적는다. 답은 그 기록으로 자리를 찾는다 — 임대의 자격 칸은 턴 도중 바뀌므로 읽지 않는다.
//!   한 번만 받고, 그 사이 주소나 키 판이 바뀌었으면 버린다.
//! - 받은 이름은 여기서 다시 본다([`parse_models`]). 까닭은 정해진 글자만 받는다. 주소·키·응답 본문은 로그·오류·감사에 싣지 않는다.
//! - 답 길은 러너의 전달 목록(오퍼레이터 `forward::REST_ALLOW`)에 없다 — 오퍼레이터가 직접 부른다.
use super::agent_combo_credential::{parse_body, through_operator_json};
use super::agent_secret_reveal::{AgentSecretRevealState, no_store, read_lease};
use super::exec_combo::{ComboError, base_url_ok, human, uuid};
use super::exec_key_central as kc;
use super::exec_key_enter::{KeyEnterState, PROVIDERS};
use crate::auth::{Account, Auth, RequireAccount};
use crate::directory::{internal, json_err, json_ok};
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use harkroom_proto::exec_key_models::{FAIL_CODES, LIST_MAX, list_name_ok};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 오퍼레이터가 목록을 알리는 길.
pub const REPORT_PATH: &str = "/agent/exec-combo/credential/models";
/// 턴 답 물음의 칸 — 이 오퍼레이터는 목록을 받아 올 수 있다. 없으면 청하지 않는다(옛 오퍼레이터에 그날 몫을 쓰지 않는다).
pub const READY_FIELD: &str = "modelsReady";
/// 턴 답의 칸 — 값은 이번 청함의 id 다.
pub const ASK_FIELD: &str = "modelsAsk";

pub const PRIVILEGES: &[(&str, &str)] = &[
    ("exec_key_models", "SELECT"),
    ("exec_key_models", "INSERT"),
    ("exec_key_models", "UPDATE"),
];

static ON: AtomicBool = AtomicBool::new(false);

/// `main.rs` 가 [`PRIVILEGES`] 를 본 뒤 켠다. 꺼져 있으면 청하지 않고 길도 붙지 않는다.
pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// 자격 줄(`c`)의 지금 키 판.
macro_rules! live_version {
    () => {
        "(select max(v.version) from secret_version v \
           where v.secret_id = s.id and v.revoked_at is null and v.sealed is not null)"
    };
}

/// 청하기 — `$1` 자격 줄 · `$2` 임대 · `$3` 내준 주소 · `$4` 내준 키 판 · `$5` 공급자 주소들. 오늘 이미 청했거나, 주소·판이 내준 것과
/// 다르거나, 넣은 키가 아니거나, 공급자 주소면 0줄.
const CLAIM_SQL: &str = concat!(
    "insert into exec_key_models as m (credential_id, asked_day, ask_id, ask_lease_id, ask_base_url, ask_version) \
     select c.id, (now() at time zone 'Asia/Seoul')::date, gen_random_uuid(), $2::uuid, k.base_url, $4 \
       from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
      where c.id = $1::uuid and c.kind = 'key' and s.exec_entered and k.base_url = $3 and k.base_url <> all($5) \
        and $4 = ",
    live_version!(),
    " on conflict (credential_id) do update set asked_day = excluded.asked_day, ask_id = excluded.ask_id, \
        ask_lease_id = excluded.ask_lease_id, ask_base_url = excluded.ask_base_url, ask_version = excluded.ask_version \
       where m.asked_day is null or m.asked_day < excluded.asked_day \
     returning m.ask_id::text"
);

/// 이 턴에 목록을 청할까. 청하면 그 id. 키 값을 내주기로 정한 뒤에만 부른다.
pub async fn claim(
    pool: &PgPool,
    credential_id: &str,
    lease_id: &str,
    base_url: &str,
    version: i32,
) -> sqlx::Result<Option<String>> {
    let official: Vec<&str> = PROVIDERS.iter().map(|p| p.base_url).collect();
    sqlx::query_scalar(CLAIM_SQL)
        .bind(credential_id)
        .bind(lease_id)
        .bind(base_url)
        .bind(version)
        .bind(official)
        .fetch_optional(pool)
        .await
}

/// 물음이 [`READY_FIELD`] 를 실었나.
pub fn ready(body: &Value) -> bool {
    body.get(READY_FIELD) == Some(&Value::Bool(true))
}

/// 자격 답(객체 글) 맨 앞에 청함을 끼운다.
pub fn mark(ask: Option<&str>, body: String) -> String {
    match ask {
        Some(id) => format!("{{\"{ASK_FIELD}\":\"{id}\",{}", &body[1..]),
        None => body,
    }
}

/// 답 적기 — `$1` 청함 · `$2` 임대 · `$3` 이름들(JSON, 못 받았으면 null) · `$4` 까닭. 청함은 어느 쪽이든 닫힌다. 주소·판이 그대로일 때만
/// 적고(참), 아니면 버린다(거짓). 못 받았으면 앞서 받은 목록은 둔다.
const REPORT_SQL: &str = concat!(
    "with cur as (select x.credential_id, x.ask_base_url as url, exists (select 1 from exec_credential c \
          join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
         where c.id = x.credential_id and k.base_url = x.ask_base_url and x.ask_version = ",
    live_version!(),
    ") as same from exec_key_models x where x.ask_id = $1::uuid and x.ask_lease_id = $2::uuid for update of x) \
     update exec_key_models m set ask_id = null, ask_lease_id = null, ask_base_url = null, ask_version = null, \
        base_url = case when cur.same and $3::text is not null then cur.url else m.base_url end, \
        models = case when cur.same and $3::text is not null then $3::jsonb else m.models end, \
        fetched_at = case when cur.same and $3::text is not null then now() else m.fetched_at end, \
        failed_code = case when cur.same then $4 else m.failed_code end, \
        failed_at = case when not cur.same then m.failed_at when $4::text is null then null else now() end \
       from cur where m.credential_id = cur.credential_id and m.ask_id = $1::uuid returning cur.same"
);

/// 알림 하나 — 이름들 또는 까닭.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    Models(Vec<String>),
    Failed(&'static str),
}

/// 이름 배열 — 1~[`LIST_MAX`] 개, 이름마다 [`list_name_ok`]. 하나라도 어긋나면 전부 거절한다(오퍼레이터가 이미 걸렀다).
pub fn parse_models(v: &Value) -> Option<Vec<String>> {
    let a = v.as_array()?;
    if a.is_empty() || a.len() > LIST_MAX {
        return None;
    }
    a.iter()
        .map(|m| m.as_str().filter(|m| list_name_ok(m)).map(str::to_owned))
        .collect()
}

/// `{askId, models | failed}` — 둘 중 하나만.
pub fn parse_report(v: &Value) -> Option<(String, Got)> {
    let ask = v.get("askId")?.as_str()?;
    if !crate::lists::is_zod_uuid(ask) {
        return None;
    }
    let got = match (v.get("models"), v.get("failed")) {
        (Some(m), None) => Got::Models(parse_models(m)?),
        (None, Some(f)) => {
            let f = f.as_str()?;
            Got::Failed(FAIL_CODES.iter().find(|c| **c == f)?)
        }
        _ => return None,
    };
    Some((ask.to_owned(), got))
}

/// 적었으면 참, 청한 적 없거나 이미 받았거나 그 사이 키가 바뀌었으면 거짓.
pub async fn report(pool: &PgPool, lease_id: &str, ask: &str, got: &Got) -> sqlx::Result<bool> {
    let (models, failed) = match got {
        Got::Models(m) => (Some(json!(m).to_string()), None),
        Got::Failed(c) => (None, Some(*c)),
    };
    Ok(sqlx::query_scalar::<_, bool>(REPORT_SQL)
        .bind(ask)
        .bind(lease_id)
        .bind(models)
        .bind(failed)
        .fetch_optional(pool)
        .await?
        .unwrap_or(false))
}

/// `POST /agent/exec-combo/credential/models` `{leaseId, token, askId, models | failed}` → `{ok: true, saved}`. 어느 키인지는 받지 않는다.
pub async fn receive(State(st): State<Arc<AgentSecretRevealState>>, req: Request) -> Response {
    let (me, op, json) = match through_operator_json(req).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if !enabled() {
        return json_err(StatusCode::NOT_FOUND, "not_found", "model lists are off");
    }
    let (Some((lease_id, token)), Some((ask, got))) = (parse_body(&json), parse_report(&json))
    else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "leaseId, token, askId and exactly one of models or failed are required",
        );
    };
    let now = super::msg_post::iso_ms(super::msg_post::now_ms());
    let lease = match read_lease(&st, &me, &op, &lease_id, &token, &now).await {
        Err(e) => return internal(e),
        Ok(None) => {
            return no_store(json_err(
                StatusCode::FORBIDDEN,
                "lease_invalid",
                "model list not saved: lease_invalid",
            ));
        }
        Ok(Some(l)) => l,
    };
    match report(&st.write, &lease.id, &ask, &got).await {
        Err(e) => internal(e),
        Ok(saved) => no_store(json_ok(json!({"ok": true, "saved": saved}).to_string())),
    }
}

// ---------------------------------------------------------------------------------------------
// 키 주인의 길
// ---------------------------------------------------------------------------------------------

/// 내가 넣은 키 줄의 (주소, 목록 JSON, 받은 때, 못 받은 까닭, 그때). 목록은 지금 주소가 준 것일 때만 온다.
const READ_SQL: &str = "select k.base_url, \
        case when m.base_url = k.base_url then m.models::text end, \
        case when m.base_url = k.base_url then to_char(m.fetched_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') end, \
        m.failed_code, to_char(m.failed_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
       from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
       left join exec_key_models m on m.credential_id = c.id \
      where c.id = $2::uuid and c.kind = 'key' and s.exec_entered and s.kind = 'text' and s.owner_account_id = $1::uuid";

type Row = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 주인이 적기 — `$3` 목록을 준 주소가 저장된 주소와 같고 공급자 주소가 아닐 때만. 오늘 몫도 쓴 것으로 적고 열린 청함은 닫는다.
const SAVE_SQL: &str = "insert into exec_key_models (credential_id, asked_day, base_url, models, fetched_at) \
     select c.id, (now() at time zone 'Asia/Seoul')::date, k.base_url, $4::jsonb, now() \
       from exec_credential c join exec_key_link k on k.id = c.key_link_id join secret s on s.id = k.secret_id \
      where c.id = $2::uuid and c.kind = 'key' and s.exec_entered and s.kind = 'text' and s.owner_account_id = $1::uuid \
        and k.base_url = $3 and k.base_url <> all($5) \
     on conflict (credential_id) do update set asked_day = excluded.asked_day, base_url = excluded.base_url, \
        models = excluded.models, fetched_at = excluded.fetched_at, failed_code = null, failed_at = null, \
        ask_id = null, ask_lease_id = null, ask_base_url = null, ask_version = null \
     returning credential_id::text";

fn actor<'a>(account: &'a Account, auth: &Auth) -> Result<&'a str, ComboError> {
    if !kc::may_enter(account, auth) {
        return Err(ComboError::Forbidden);
    }
    human(account, auth)
}

/// 지금 목록 — `{ custom, models, fetchedAt, failed, failedAt }`. 없는 키·남의 키는 `Forbidden`.
pub async fn read(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
) -> Result<Value, ComboError> {
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let (base_url, models, fetched, failed, failed_at): Row = sqlx::query_as(READ_SQL)
        .bind(actor)
        .bind(credential_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ComboError::Forbidden)?;
    let models: Value = models
        .and_then(|m| serde_json::from_str(&m).ok())
        .unwrap_or_else(|| json!([]));
    Ok(json!({
        "custom": kc::provider_of(&base_url) == "custom", "models": models,
        "fetchedAt": fetched, "failed": failed, "failedAt": failed_at,
    }))
}

/// 주인이 적는다. 주소가 저장된 것과 다르면 `Invalid("baseUrl")`.
pub async fn save(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    credential_id: &str,
    body: &Value,
) -> Result<(), ComboError> {
    let actor = actor(account, auth)?;
    uuid(credential_id, "credentialId")?;
    let url = body
        .get("baseUrl")
        .and_then(Value::as_str)
        .and_then(base_url_ok)
        .ok_or(ComboError::Invalid("baseUrl"))?;
    let models = body
        .get("models")
        .and_then(parse_models)
        .ok_or(ComboError::Invalid("models"))?;
    let official: Vec<&str> = PROVIDERS.iter().map(|p| p.base_url).collect();
    let saved: Option<String> = sqlx::query_scalar(SAVE_SQL)
        .bind(actor)
        .bind(credential_id)
        .bind(url)
        .bind(json!(models).to_string())
        .bind(official)
        .fetch_optional(pool)
        .await?;
    match saved {
        Some(_) => Ok(()),
        // 남의 키면 `Forbidden`, 내 키면 주소가 어긋난 것이다.
        None => {
            read(pool, account, auth, credential_id).await?;
            Err(ComboError::Invalid("baseUrl"))
        }
    }
}

type St = State<Arc<KeyEnterState>>;

pub async fn read_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
) -> Response {
    match read(&st.write, &me, &auth, &credential_id).await {
        Ok(v) => no_store(super::exec_combo_routes::json_ok(StatusCode::OK, v)),
        Err(e) => super::exec_combo_routes::fail(e),
    }
}

pub async fn save_route(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(credential_id): Path<String>,
    raw: Bytes,
) -> Response {
    use super::exec_combo_routes::{body_json, fail, json_ok};
    if !kc::may_enter(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let verdict = st.limiter.hit(
        &format!("exec-key-models:{}", me.id),
        super::exec_key_replace::RATE,
    );
    if !verdict.allowed {
        return crate::rate_limit::too_many(verdict, false);
    }
    let body = match body_json(&raw) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    match save(&st.write, &me, &auth, &credential_id, &body).await {
        Ok(()) => json_ok(StatusCode::OK, json!({ "id": credential_id })),
        Err(e) => fail(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASK: &str = "11111111-1111-4111-8111-111111111111";

    #[test]
    fn a_report_is_names_or_a_known_code() {
        assert_eq!(
            parse_report(&json!({"askId": ASK, "models": ["m-1", "org/m"], "credentialId": "x"})),
            Some((ASK.into(), Got::Models(vec!["m-1".into(), "org/m".into()])))
        );
        assert_eq!(
            parse_report(&json!({"askId": ASK, "failed": "timeout"})),
            Some((ASK.into(), Got::Failed("timeout")))
        );
        for bad in [
            json!({"models": ["m"]}),
            json!({"askId": "x", "models": ["m"]}),
            json!({"askId": ASK}),
            json!({"askId": ASK, "models": ["m"], "failed": "timeout"}),
            json!({"askId": ASK, "failed": "connect https://gw.example.com"}),
            json!({"askId": ASK, "models": []}),
            json!({"askId": ASK, "models": ["m", "-p"]}),
            json!({"askId": ASK, "models": ["a\u{200b}b"]}),
            json!({"askId": ASK, "models": [1]}),
            json!({"askId": ASK, "models": vec!["m"; LIST_MAX + 1]}),
        ] {
            assert_eq!(parse_report(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_ask_goes_first_and_only_when_claimed() {
        assert_eq!(mark(None, "{\"a\":1}".into()), "{\"a\":1}");
        let v: Value = serde_json::from_str(&mark(Some(ASK), "{\"a\":1}".into())).unwrap();
        assert_eq!(v, json!({"modelsAsk": ASK, "a": 1}));
        assert!(ready(&json!({"modelsReady": true})));
        assert!(!ready(&json!({"modelsReady": "true"})) && !ready(&json!({})));
    }

    #[test]
    fn the_owner_statements_check_the_owner() {
        for sql in [READ_SQL, SAVE_SQL] {
            assert!(
                sql.contains("s.owner_account_id = $1::uuid") && sql.contains("s.exec_entered")
            );
        }
    }
}
