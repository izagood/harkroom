//! MCP `switch.change` — 스위치를 바꾸는 사람 카드를 청한다([`crate::core::switch_card`]). 이 도구는 아무 값도 바꾸지 않는다.
//!
//! 장치 env `HARKROOM_SWITCH_CARD` 가 켜졌을 때만 목록에 실린다. 턴은 오퍼레이터가 붙인 원인 글과 기기로만 안다.
use super::tools::err;
use crate::auth::Account;
use crate::core::msg_post::{PostState, now_ms};
use crate::core::switch_card::{
    self as card, Caller, MAX_CANARY_ACCOUNTS, MAX_CANARY_HOURS, MAX_REASON,
};
use crate::core::switch_order::Op;
use crate::lists::is_zod_uuid;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

pub const NAME: &str = "switch.change";

fn tool() -> String {
    json!({
        "name": NAME,
        "description": "서버 스위치를 바꾸는 카드를 사람에게 세운다. 사람이 누르기 전에는 아무것도 바뀌지 않는다. canary 는 정한 에이전트에만 정한 시간 동안, on 은 전체에 켜기, off 는 전체에서 끄기다. 앞 스위치가 켜져 있어야 뒤 스위치를 켤 수 있다. 기대는 스위치가 켜져 있으면 off 에 withDependents: true 를 주어 함께 끈다. 카드는 이 스레드에 서고 답이 오면 너를 깨운다 — 다시 부르지 않는다",
        "inputSchema": {
            "type": "object",
            "properties": {
                "op": { "type": "string", "enum": ["canary", "on", "off"] },
                "key": { "type": "string", "maxLength": 90, "description": "스위치 이름" },
                "value": { "type": "string", "maxLength": 64, "description": "canary·on 에서 켤 값" },
                "accountIds": { "type": "array", "minItems": 1, "maxItems": MAX_CANARY_ACCOUNTS, "items": { "type": "string", "format": "uuid" }, "description": "canary 의 에이전트" },
                "hours": { "type": "integer", "minimum": 1, "maximum": MAX_CANARY_HOURS, "description": "canary 가 이어질 시간. 카드를 세운 때부터 센다" },
                "withDependents": { "type": "boolean", "description": "off 에서 이 스위치에 기대는 스위치도 함께 끈다" },
                "reason": { "type": "string", "maxLength": MAX_REASON, "description": "카드에 실을 까닭 한 줄. 링크·부름·꾸밈 글자는 못 쓴다" },
            },
            "required": ["op", "key"], "additionalProperties": false,
        },
        "execution": { "taskSupport": "forbidden" },
    })
    .to_string()
}

/// `tools/list` 의 글자 — 장치가 켜져 있으면 이 도구를 더한 것, 꺼져 있으면 받은 그대로.
pub fn tools_list(list: Option<&'static str>) -> Option<&'static str> {
    if !card::device_on() {
        return list;
    }
    static MADE: Made = Mutex::new(None);
    with_tool(list, &MADE, tool)
}

/// 도구 하나를 더한 목록들 — 받은 목록마다 하나.
pub(super) type Made = Mutex<Option<HashMap<usize, &'static str>>>;

/// 목록 글자의 맨 앞에 도구 하나를 더한다. 받는 목록은 프로세스에 몇 벌뿐이다 — 한 벌에 한 번만 짓는다.
pub(super) fn with_tool(
    list: Option<&'static str>,
    made: &Made,
    tool: fn() -> String,
) -> Option<&'static str> {
    let list = list?;
    let mut made = made.lock().unwrap_or_else(|p| p.into_inner());
    Some(
        made.get_or_insert_default()
            .entry(list.as_ptr() as usize)
            .or_insert_with(|| match list.split_once("\"tools\":[") {
                Some((head, tail)) => {
                    Box::leak(format!("{head}\"tools\":[{},{tail}", tool()).into_boxed_str())
                }
                None => list,
            }),
    )
}

fn parse(args: &Value, now: i64) -> Result<(Op, String), String> {
    let o = args.as_object().ok_or("arguments must be an object")?;
    let text = |k: &str| match o.get(k) {
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 90 => Ok(s.trim().to_owned()),
        _ => Err(format!("{k} must be non-empty text")),
    };
    let op = text("op")?;
    let allowed: &[&str] = match op.as_str() {
        "canary" => &["op", "key", "reason", "value", "accountIds", "hours"],
        "on" => &["op", "key", "reason", "value"],
        "off" => &["op", "key", "reason", "withDependents"],
        _ => return Err("op must be canary, on or off".into()),
    };
    if o.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("{op} takes only {}", allowed.join(", ")));
    }
    let key = text("key")?;
    let reason = match o.get("reason") {
        None => String::new(),
        Some(Value::String(s)) => card::clean_reason(s)?,
        Some(_) => return Err("reason must be text".into()),
    };
    let op = match op.as_str() {
        "canary" => {
            let ids = o.get("accountIds").and_then(Value::as_array);
            let mut accounts = Vec::new();
            for v in ids.into_iter().flatten() {
                let id = v.as_str().filter(|s| is_zod_uuid(s));
                let id = id.ok_or("accountIds must be ids")?.to_ascii_lowercase();
                if !accounts.contains(&id) {
                    accounts.push(id);
                }
            }
            accounts.sort_unstable();
            if accounts.is_empty() || accounts.len() > MAX_CANARY_ACCOUNTS {
                return Err(format!("accountIds takes 1 to {MAX_CANARY_ACCOUNTS} ids"));
            }
            let hours = o.get("hours").and_then(Value::as_i64);
            let hours = hours
                .filter(|h| (1..=MAX_CANARY_HOURS).contains(h))
                .ok_or(format!("hours must be 1 to {MAX_CANARY_HOURS}"))?;
            Op::Canary {
                key,
                value: text("value")?,
                accounts,
                until: now + hours * 3_600_000,
            }
        }
        "on" => Op::All {
            key,
            value: text("value")?,
        },
        _ => Op::Off {
            key,
            dependents: match o.get("withDependents") {
                None => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("withDependents must be true or false".into()),
            },
        },
    };
    Ok((op, reason))
}

fn message(code: &str) -> &'static str {
    match code {
        "switch_card_off" => "changing switches by card is off on this server",
        "switch_card_not_ready" => "this server cannot change switches by card yet",
        "no_live_turn" => "call this from a running turn",
        "not_opener" => "this account may not ask to change switches on this server",
        "no_owner_to_ask" => {
            "the owner of this agent is not a workspace owner, so nobody can approve the card"
        }
        "unknown_switch" => "that key is not in the switch registry",
        "not_listed" => "this switch cannot be changed by card: it has no line in the order table",
        "bad_value" => "that switch does not take this value (use off to go back to the default)",
        "canary_not_supported" => {
            "this switch is not read per agent, so it can only be changed for everyone"
        }
        "weaker_than_all" => "a canary cannot be weaker than the value for everyone",
        "already_set" => "there is nothing to change",
        "needs_earlier_switch" => {
            "an earlier switch must be on first, and a canary cannot outlast the canary it depends on"
        }
        "dependents_on" => {
            "switches that depend on this one are on; ask for off with withDependents: true"
        }
        "trial_open" => "a trial of this switch or a related one is open",
        "not_agent" => "every canary account must be a live agent",
        "denied" => "the person denied this same change less than an hour ago",
        "too_many_cards" => "too many switch cards are already waiting",
        "try_again" => "a switch changed while the card was being posted; call again",
        _ => "no card was posted",
    }
}

/// `operator`·`cause` 는 오퍼레이터를 거친 요청의 것만 넘긴다. `None` 은 DB 오류다.
pub async fn handle(
    st: &PostState,
    me: &Account,
    args: &Value,
    operator: Option<&str>,
    cause: Option<&str>,
) -> Option<String> {
    let refused = |code: &str| Some(err(code, message(code)));
    if !card::device_on() {
        return refused("switch_card_off");
    }
    let (Some(operator), Some(cause), "agent") = (operator, cause, me.kind.as_str()) else {
        return refused("no_live_turn");
    };
    let (op, reason) = match parse(args, now_ms()) {
        Ok(p) => p,
        Err(m) => return Some(err("bad_request", &m)),
    };
    let who = Caller {
        agent: &me.id,
        operator,
        cause,
    };
    match card::ask(st, who, &op, &reason).await {
        Ok(Ok(r)) => Some(super::respond::text_result(
            &json!({ "ok": true, "changed": false, "cardMessageId": r.card, "alreadyWaiting": r.already })
                .to_string(),
        )),
        Ok(Err(code)) => refused(code),
        Err(e) => {
            eprintln!("core: {NAME} failed ({})", crate::db_trace::kind(&e));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked_per_op() {
        let id = "11111111-1111-4111-8111-11111111aaaa";
        let p = |v: Value| parse(&v, 1000);
        let (op, _) = p(json!({ "op": "canary", "key": "K", "value": "on", "accountIds": [id.to_uppercase(), id], "hours": 2 })).unwrap();
        let want = Op::Canary {
            key: "K".into(),
            value: "on".into(),
            accounts: vec![id.into()],
            until: 1000 + 7_200_000,
        };
        assert_eq!(op, want);
        for bad in [
            json!({ "op": "canary", "key": "K", "value": "on", "accountIds": [], "hours": 2 }),
            json!({ "op": "canary", "key": "K", "value": "on", "accountIds": [id], "hours": 337 }),
            json!({ "op": "canary", "key": "K", "value": "on", "accountIds": [id] }),
            json!({ "op": "on", "key": "K" }),
            json!({ "op": "on", "key": "K", "value": "on", "until": 9 }),
            json!({ "op": "off", "key": "K", "value": "off" }),
            json!({ "op": "off", "key": "K", "withDependents": "yes" }),
            json!({ "op": "off", "key": "K", "reason": "see https://x.example" }),
            json!({ "op": "drop", "key": "K" }),
        ] {
            assert!(p(bad.clone()).is_err(), "{bad}");
        }
    }
}
