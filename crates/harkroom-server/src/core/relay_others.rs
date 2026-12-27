//! 소유자 아닌 사람이 시킨 턴의 API 키 줄을 모델 중계로만 보내기 — 스위치 `HARKROOM_RELAY_OTHERS`
//! ([`super::switches::RELAY_OTHERS`], 기본 꺼짐).
//!
//! 턴 답(`POST /agent/exec-combo/credential`)은 API 키 연결로 뜬 턴이 값을 받기 전에 늘 지나는 길이다. 켜면 여기서 임대의 시킨
//! 사람을 본다.
//!
//! - 소유자가 시킨 턴이면 아무것도 달라지지 않는다.
//! - 그 밖(시킨 사람을 모르는 턴 포함)이면 답에 [`ASK_FIELD`] 를 싣는다 — 오퍼레이터는 그 임대의 키를 중계의 임시 열쇠로 바꾼다.
//!   물음에 [`READY_FIELD`] 가 없는 오퍼레이터는 그렇게 못 하므로 자격을 고르기 전에 [`CODE`] 로 거절한다.
//! - 그 밖의 턴에서 고른 줄이 로컬이면 [`DEVICE_KEY_CODE`] 로 거절한다([`device_key_refused`]) — 기기 로컬 설정의 키는 소유자가
//!   시킨 턴만 쓴다. 풀·서버 키 줄의 답은 그대로다.
//! - 구독(풀)·기기 로그인으로 도는 턴은 이 길로 값을 받지 않는다 — 그대로다.
use super::agent_exec_credential::Chosen;
use serde_json::Value;
use sqlx::PgPool;

/// 답의 칸 — `{"who": <시킨 사람 id> | null}`. 하루 상한이 걸린 키의 답이면 `left`(오늘 남은 가중 토큰)도 싣는다.
pub const ASK_FIELD: &str = "relay";
/// 물음의 칸 — 이 오퍼레이터는 [`ASK_FIELD`] 를 따른다.
pub const READY_FIELD: &str = "relayReady";
/// 거절 코드. 중계를 쓸 수 없을 때 오퍼레이터가 내는 것과 같다.
pub const CODE: &str = "relay_unavailable";

/// 거절 코드 — 기기 로컬 설정의 키를 소유자가 시키지 않은 턴이 쓰려 했다.
pub const DEVICE_KEY_CODE: &str = "device_key_owner_only";

/// 이 에이전트에게 켜져 있는가. `agent` 는 인증된 계정이다.
pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::RELAY_OTHERS, Some(agent)) == "on"
}

/// 이 임대를 어떻게 할 것인가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// 지금 그대로.
    Plain,
    /// 중계로만 — 답에 시킨 사람을 싣는다(모르면 `None`).
    Ask(Option<String>),
    /// 이 오퍼레이터에게는 자격을 주지 않는다.
    Refuse,
}

/// 판정(순수).
pub fn judge(principal: Option<&str>, owner: Option<&str>, ready: bool) -> Gate {
    match principal {
        Some(p) if Some(p) == owner => Gate::Plain,
        _ if !ready => Gate::Refuse,
        p => Gate::Ask(p.map(str::to_owned)),
    }
}

/// 고른 줄이 로컬인데 소유자가 시킨 턴이 아닌가(순수). 이 길은 API 키 방식으로 뜬 턴만 지나므로 로컬은 기기 설정의 키다.
pub fn device_key_refused(gate: &Gate, chosen: &Chosen) -> bool {
    matches!((gate, chosen), (Gate::Ask(_), Chosen::Local { .. }))
}

const WHO_SQL: &str = "select l.principal_account_id::text, c.owner_account_id::text \
       from secret_turn_lease l left join agent_config c on c.account_id = l.agent_id \
      where l.id = $1::uuid and l.agent_id = $2::uuid and l.operator_id = $3::uuid";

/// 임대를 읽어 판정한다. 그 에이전트·오퍼레이터의 임대가 아니면 `Plain` — 뒤의 임대 확인이 `lease_invalid` 로 닫는다.
/// 읽지 못하면 오류다(부르는 쪽은 자격을 주지 않는다). 스위치는 부르는 쪽이 본다.
pub async fn gate(
    pool: &PgPool,
    agent: &str,
    operator: &str,
    lease_id: &str,
    body: &Value,
) -> sqlx::Result<Gate> {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(WHO_SQL)
        .bind(lease_id)
        .bind(agent)
        .bind(operator)
        .fetch_optional(pool)
        .await?;
    let ready = body.get(READY_FIELD) == Some(&Value::Bool(true));
    Ok(row.map_or(Gate::Plain, |(p, o)| {
        judge(p.as_deref(), o.as_deref(), ready)
    }))
}

/// 자격 답(객체 글) 맨 앞에 [`ASK_FIELD`] 를 끼운다. 청하지 않으면 그대로다. `left` 는 그 키의 오늘 남은 양(상한이 없으면 `None`).
pub fn mark(gate: &Gate, left: Option<i64>, body: String) -> String {
    let Gate::Ask(who) = gate else { return body };
    let who = who
        .as_ref()
        .map_or(Value::Null, |w| Value::String(w.clone()));
    let left = left.map_or_else(String::new, |n| format!(",\"left\":{n}"));
    format!("{{\"{ASK_FIELD}\":{{\"who\":{who}{left}}},{}", &body[1..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_keeps_the_plain_answer() {
        for ready in [true, false] {
            assert_eq!(judge(Some("a"), Some("a"), ready), Gate::Plain);
        }
        assert_eq!(
            judge(Some("b"), Some("a"), true),
            Gate::Ask(Some("b".into()))
        );
        // 모르는 사람은 소유자로 보지 않는다. 둘 다 비어도 같다.
        assert_eq!(judge(None, Some("a"), true), Gate::Ask(None));
        assert_eq!(judge(None, None, true), Gate::Ask(None));
        for p in [Some("b"), None] {
            assert_eq!(judge(p, Some("a"), false), Gate::Refuse);
        }
    }

    #[test]
    fn only_a_local_line_is_refused_and_only_for_others() {
        let local = [
            Chosen::Local { id: None },
            Chosen::Local {
                id: Some("l".into()),
            },
        ];
        let pool = Chosen::Pool {
            id: "p".into(),
            name: "main".into(),
        };
        for gate in [Gate::Ask(None), Gate::Ask(Some("b".into()))] {
            assert!(local.iter().all(|c| device_key_refused(&gate, c)));
            assert!(!device_key_refused(&gate, &pool));
        }
        assert!(!local.iter().any(|c| device_key_refused(&Gate::Plain, c)));
    }

    #[test]
    fn the_mark_goes_on_every_kind_of_answer() {
        let body = r#"{"comboId":null,"kind":"none"}"#.to_string();
        assert_eq!(mark(&Gate::Plain, Some(1), body.clone()), body);
        assert_eq!(
            mark(&Gate::Ask(None), None, body.clone()),
            r#"{"relay":{"who":null},"comboId":null,"kind":"none"}"#
        );
        assert_eq!(
            mark(&Gate::Ask(Some("b".into())), Some(7), body),
            r#"{"relay":{"who":"b","left":7},"comboId":null,"kind":"none"}"#
        );
    }
}
