//! 자동화 시작 조건 「같은 실패가 되풀이되면」(`{kind:'failure', channelIds:[…]}`) — 저장할 때의 판정만 둔다.
//!
//! - 스위치 `HARKROOM_FAILURE_REPEAT`([`super::switches::FAILURE_REPEAT`])가 `off` 면 새로 저장하지 못한다 — 세는 쪽이 없는데
//!   켜진 것처럼 서면 안 된다. 이미 저장된 줄을 끄거나 지우는 것은 막지 않는다.
//! - 실패를 셀 채널은 **적은 것만**이고, 자동화 주인이 지금 볼 수 있는 채널이어야 한다. DM 은 받지 않는다.
//!   채널에서 나가는 일은 저장한 뒤에도 생기므로, 세는 쪽([`super::failure_repeat`])이 그때의 권한을 다시 본다.
//! - 에이전트는 MCP `automation.propose` 로 **제안만** 한다. 채널은 에이전트가 아니라 승인할 사람(주인)의 눈으로 보고, 승인할 때
//!   ([`super::automation_approve`]) 다시 본다 — 제안과 승인 사이에 스위치나 권한이 바뀔 수 있다. 승인 전에는 세지도 부르지도 않는다.
use crate::core::mcp::automation_propose::zod_trigger_order;
use crate::core::msg_read::is_uuid;
use crate::directory::{internal, json_err};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value};
use sqlx::{PgConnection, PgPool};

/// 자동화 하나가 볼 수 있는 채널 수.
pub const CHANNELS_MAX: usize = 20;

pub(crate) fn is_failure(trigger: &Value) -> bool {
    trigger.get("kind").and_then(Value::as_str) == Some("failure")
}

/// 지금 새로 저장할 수 있나 — 스위치가 `off` 가 아니면.
pub fn available() -> bool {
    super::switches::read(&super::switches::FAILURE_REPEAT) != "off"
}

/// 되풀이되면 실제로 부르나 — `on` 이고 부를 권한이 있을 때만. `shadow` 는 세기만 한다(앱은 그렇게 적는다).
pub fn calls() -> bool {
    super::failure_call::on()
}

/// 목록 응답에 싣는 두 칸.
pub(crate) fn list_fields() -> String {
    format!(
        "\"failureTrigger\":{},\"failureTriggerCalls\":{}",
        available(),
        calls()
    )
}

/// `{kind:'failure', channelIds}` — 1~20개, 겹친 것은 한 번만. 못 읽으면 `None`.
pub(crate) fn parse(o: &Map<String, Value>) -> Option<Value> {
    let list = o.get("channelIds")?.as_array()?;
    if list.is_empty() || list.len() > CHANNELS_MAX {
        return None;
    }
    let mut ids: Vec<String> = Vec::with_capacity(list.len());
    for v in list {
        let id = v.as_str().filter(|s| is_uuid(s))?.to_lowercase();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    debug_assert!(zod_trigger_order("kind", "channelIds").is_lt());
    Some(serde_json::json!({ "kind": "failure", "channelIds": ids }))
}

/// 저장하지 못하는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 스위치가 `off` 다.
    Off,
    /// 없거나, DM 이거나, 주인이 지금 못 보는 채널이 있다 — 셋을 가르지 않는다.
    Hidden,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Off => "failure_trigger_off",
            Self::Hidden => "watch_channel_hidden",
        }
    }
}

/// 저장·제안·승인 앞의 판정 — 통과면 `None`. 이 조건이 아닌 트리거는 늘 통과다.
pub async fn check(
    read: &PgPool,
    owner: &str,
    trigger: &Value,
) -> Result<Option<Refusal>, sqlx::Error> {
    if !is_failure(trigger) {
        return Ok(None);
    }
    check_in(&mut *read.acquire().await?, owner, trigger).await
}

/// [`check`] 를 부르는 쪽의 연결에서.
pub(crate) async fn check_in(
    conn: &mut PgConnection,
    owner: &str,
    trigger: &Value,
) -> Result<Option<Refusal>, sqlx::Error> {
    if !is_failure(trigger) {
        return Ok(None);
    }
    if !available() {
        return Ok(Some(Refusal::Off));
    }
    let ids = trigger.get("channelIds").and_then(Value::as_array);
    for id in ids.into_iter().flatten().filter_map(Value::as_str) {
        if !sees_channel_in(conn, owner, id).await? {
            return Ok(Some(Refusal::Hidden));
        }
    }
    Ok(None)
}

/// [`check`] 의 REST 답.
pub async fn refuse(read: &PgPool, owner: &str, trigger: &Value) -> Option<Response> {
    let (status, message) = match check(read, owner, trigger).await {
        Ok(None) => return None,
        Ok(Some(r @ Refusal::Off)) => (
            (StatusCode::CONFLICT, r.code()),
            "this server does not watch for repeated failures",
        ),
        Ok(Some(r @ Refusal::Hidden)) => (
            (StatusCode::FORBIDDEN, r.code()),
            "a watched channel is not visible to you",
        ),
        Err(e) => return Some(internal(e)),
    };
    Some(json_err(status.0, status.1, message))
}

/// 그 사람이 지금 그 채널(DM 아님)을 볼 수 있나.
pub(crate) async fn sees_channel(
    read: &PgPool,
    owner: &str,
    id: &str,
) -> Result<bool, sqlx::Error> {
    sees_channel_in(&mut *read.acquire().await?, owner, id).await
}

async fn sees_channel_in(
    conn: &mut PgConnection,
    owner: &str,
    id: &str,
) -> Result<bool, sqlx::Error> {
    let standard: Option<bool> =
        sqlx::query_scalar("select kind <> 'dm' from channel where id = $1::uuid")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    if standard != Some(true) {
        return Ok(false);
    }
    let gate: Option<(bool, bool)> = sqlx::query_as(crate::core::msg_post::gate_sql())
        .bind(id)
        .bind(owner)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(gate.is_some_and(|(visible, _)| visible))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "11111111-1111-4111-8111-11111111111a";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    fn p(v: Value) -> Option<Value> {
        parse(v.as_object().unwrap())
    }

    #[test]
    fn keeps_only_the_listed_channels_once() {
        let got =
            p(json!({"kind":"failure","channelIds":[A, B, A.to_uppercase()],"agent":"x"})).unwrap();
        assert_eq!(got, json!({"kind":"failure","channelIds":[A, B]}));
        assert!(is_failure(&got));
    }

    #[test]
    fn refuses_empty_too_many_and_non_ids() {
        assert_eq!(p(json!({"kind":"failure"})), None);
        assert_eq!(p(json!({"kind":"failure","channelIds":[]})), None);
        assert_eq!(p(json!({"kind":"failure","channelIds":["task"]})), None);
        assert_eq!(p(json!({"kind":"failure","channelIds":[A, null]})), None);
        assert_eq!(p(json!({"kind":"failure","channelIds":vec![A; 21]})), None);
    }
}
