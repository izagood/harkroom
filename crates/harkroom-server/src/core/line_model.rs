//! 연결 줄(에이전트 × 연결)의 모델 — migration 335.
//!
//! 도는 차례는 [`super::lease_model`] 이 정한다. 여기는 모델을 **적기 전의 판정**과 연결 줄에 적는 길이다. 이 스레드에서 이 연결용으로
//! 고르는 길([`super::thread_model_set`] 의 `credentialId`)도 같은 판정([`model_error`])을 쓴다.
//!
//! - 직접 정한 주소의 키: 그 주소가 무엇을 받는지 모르므로 이름의 꼴만 본다. 러너가 받는 꼴이어야 한다 — 아니면 러너가 버리고
//!   다른 모델로 돈다. 모델을 비울 수 없다 — 비우면 다른 연결용 모델 이름이 그 주소로 나간다.
//! - 그 밖의 연결: 그 줄이 도는 AI 도구가 이 기기들에서 밝힌 목록 안이어야 한다([`super::thread_model_set::check_offered_in`]).
use super::exec_combo::{ComboError, human, uuid};
use super::thread_model_set::{EFFORT_MAX, axis_valid, check_offered_in, clean_axis};
use crate::auth::{Account, Auth};
use harkroom_proto::exec_key_env::model_ok;
use serde_json::Value;
use sqlx::PgPool;

/// 모델을 적을 연결 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// 그 줄로 돌 하네스.
    pub harness: String,
    /// 직접 정한 주소의 키인가.
    pub custom: bool,
}

/// `$1` 에이전트 · `$2` 연결.
const LINE_SQL: &str = "select coalesce(g.harness, 'claude-code'), x.harness, k.base_url \
       from agent_exec_credential x join exec_credential c on c.id = x.credential_id \
       left join agent_config g on g.account_id = x.agent_id \
       left join exec_key_link k on k.id = c.key_link_id and c.kind = 'key' \
      where x.agent_id = $1::uuid and x.credential_id = $2::uuid";

/// 직접 정한 주소의 연결에 적을 수 있는 모델 이름인가 — 러너가 받는 꼴이다. 키 등록·고치기도 이것을 쓴다.
pub fn custom_model_ok(model: &str) -> bool {
    model_ok(model) && axis_valid(Some(model))
}

/// 허용 목록에 없으면 `None`.
pub async fn line(pool: &PgPool, agent: &str, credential: &str) -> sqlx::Result<Option<Line>> {
    let r: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(LINE_SQL)
        .bind(agent)
        .bind(credential)
        .fetch_optional(pool)
        .await?;
    Ok(r.map(|(primary, own, url)| Line {
        // 줄 하네스는 하네스 고르기가 켜졌을 때만 쓰인다 — 꺼졌으면 모든 줄이 기본 하네스로 돈다.
        harness: own
            .filter(|_| super::exec_credential::line_harness_on())
            .unwrap_or(primary),
        custom: url.is_some_and(|u| super::exec_key_central::provider_of(&u) == "custom"),
    }))
}

/// 그 줄에 적을 수 없는 모델이면 (코드, 문구).
pub async fn model_error(
    pool: &PgPool,
    agent: &str,
    line: &Line,
    model: Option<&str>,
    effort: Option<&str>,
) -> sqlx::Result<Option<(&'static str, String)>> {
    let bad = || {
        Some((
            "bad_model_value",
            "모델·effort 이름의 꼴이 틀렸다".to_owned(),
        ))
    };
    if !axis_valid(model) || !axis_valid(effort) {
        return Ok(bad());
    }
    if line.custom {
        return Ok(match model {
            None => Some((
                "model_required",
                "직접 정한 주소의 연결은 모델을 골라야 한다".to_owned(),
            )),
            Some(m) if !custom_model_ok(m) => bad(),
            Some(_) => None,
        });
    }
    Ok(
        check_offered_in(pool, agent, Some(&line.harness), model, effort)
            .await?
            .err(),
    )
}

/// 본문 `{ model, effort? }` — 다른 칸은 받지 않는다. `null`·빈 글자는 비우기다.
pub fn parse(body: &Value) -> Result<(Option<String>, Option<String>), ComboError> {
    let o = body.as_object().ok_or(ComboError::Invalid("body"))?;
    if o.keys().any(|k| k != "model" && k != "effort") || !o.contains_key("model") {
        return Err(ComboError::Invalid("body"));
    }
    let text = |k: &'static str, max: usize| match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.chars().count() <= max => Ok(clean_axis(Some(s), max)),
        _ => Err(ComboError::Invalid(k)),
    };
    Ok((
        text("model", harkroom_proto::exec_key_env::MODEL_MAX)?,
        text("effort", EFFORT_MAX)?,
    ))
}

/// 에이전트 주인만 적고, 고른 사람을 함께 남긴다. `$1` 사람 · `$2` 에이전트 · `$3` 연결 · `$4` 모델 · `$5` effort.
const SET_SQL: &str = "update agent_exec_credential x \
        set model = $4, effort = $5, model_set_by = $1::uuid, needs_model = x.needs_model and $4::text is null \
      where x.agent_id = $2::uuid and x.credential_id = $3::uuid \
        and exists (select 1 from agent_config g where g.account_id = x.agent_id and g.owner_account_id = $1::uuid)";
const OWNER_SQL: &str = "select exists (select 1 from agent_config \
      where account_id = $2::uuid and owner_account_id = $1::uuid)";

/// 연결 줄의 모델을 적는다. 바깥 `Err` 는 권한·꼴, 안쪽 `Err` 는 고를 수 없는 모델이다.
pub async fn set(
    pool: &PgPool,
    account: &Account,
    auth: &Auth,
    agent: &str,
    credential: &str,
    (model, effort): (Option<&str>, Option<&str>),
) -> Result<Result<(), (&'static str, String)>, ComboError> {
    let actor = human(account, auth)?;
    uuid(agent, "agentId")?;
    uuid(credential, "credentialId")?;
    // 주인이 아니면 모델 목록·연결의 종류가 답으로 새지 않게 먼저 막는다.
    let mine: bool = sqlx::query_scalar(OWNER_SQL)
        .bind(actor)
        .bind(agent)
        .fetch_one(pool)
        .await?;
    if !mine {
        return Err(ComboError::Forbidden);
    }
    let line = line(pool, agent, credential)
        .await?
        .ok_or(ComboError::Forbidden)?;
    if let Some(e) = model_error(pool, agent, &line, model, effort).await? {
        return Ok(Err(e));
    }
    let n = sqlx::query(SET_SQL)
        .bind(actor)
        .bind(agent)
        .bind(credential)
        .bind(model)
        .bind(effort)
        .execute(pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ComboError::Forbidden);
    }
    Ok(Ok(()))
}

/// 옛 앱이 키 설정에서 모델을 바꿨다 — 그 키의 옛 모델을 그대로 쓰던 줄만 따라 바꾼다. 따로 고른 줄은 그대로 둔다.
/// `$1` 연결 · `$2` 옛 모델 · `$3` 새 모델 · `$4` 바꾼 사람.
pub const FOLLOW_KEY_SQL: &str = "update agent_exec_credential \
        set model = $3, model_set_by = $4::uuid, needs_model = needs_model and $3::text is null \
      where credential_id = $1::uuid and model is not distinct from $2::text";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn body_needs_model_and_nothing_else() {
        let ok = |v: Value| parse(&v).ok();
        assert_eq!(
            ok(json!({ "model": " m ", "effort": "high" })),
            Some((Some("m".into()), Some("high".into())))
        );
        assert_eq!(ok(json!({ "model": null })), Some((None, None)));
        assert_eq!(ok(json!({ "model": "" })), Some((None, None)));
        for bad in [
            json!([]),
            json!({}),
            json!({ "effort": "high" }),
            json!({ "model": 1 }),
            json!({ "model": "m", "setBy": "x" }),
        ] {
            assert_eq!(ok(bad.clone()), None, "{bad}");
        }
    }

    #[test]
    fn a_custom_model_is_a_name_the_runner_takes() {
        for ok in ["glm-4.6", "vendor/model-2.7", "m[1m]"] {
            assert!(custom_model_ok(ok), "{ok}");
        }
        for bad in ["", "-m", "a b", "모델", "m@1", &"m".repeat(121)] {
            assert!(!custom_model_ok(bad), "{bad}");
        }
    }

    /// 넣기 트리거의 주소가 공급자 표와 같다 — 어긋나면 공식 주소의 키가 「모델을 골라야 함」으로 건너뛰어진다.
    #[test]
    fn trigger_knows_every_provider_address() {
        let sql = include_str!("../../migrations/351_line_model_xai.sql");
        for p in super::super::exec_key_enter::PROVIDERS {
            assert!(sql.contains(&format!("'{}'", p.base_url)), "{}", p.id);
        }
        assert_eq!(
            sql.split("k_url not in")
                .nth(1)
                .unwrap()
                .matches("'https://")
                .count(),
            super::super::exec_key_enter::PROVIDERS.len()
        );
    }
}
