//! MCP `device.list` — 에이전트가 돌 수 있는 기기 읽기, 그리고 `agent.call`·`turn.wake` 에 더하는 `devices` 칸([`crate::core::device_pick`]).
//!
//! - 인자: `agentId`(없으면 나) · `threadRootId`(있으면 그 스레드의 기기도 싣는다).
//! - 이 턴을 시킨 사람이 그 에이전트의 주인일 때만 답한다 — 기기 이름은 주인에게만 보인다.
//! - 스위치 `HARKROOM_DEVICE_PICK` 이 `on` 일 때만 목록에 실린다. 꺼져 있을 때 부르면 `device_pick_off` 다.
//! - 「명령 허락 방식」은 알려 주기만 한다 — 이것으로 기기를 거르거나 차례를 바꾸지 않는다.
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::device_pick::{self, Mode, Refusal};
use serde_json::{Value, json};
use sqlx::PgPool;

pub const NAME: &str = "device.list";

/// 명령 허락 방식(새 방식·옛 방식·모름) — 기기가 알려 오기 전에는 모두 모름이다.
const APPROVAL_UNKNOWN: &str = "모름";

fn schema() -> String {
    let id = |d: &str| json!({ "type": "string", "format": "uuid", "description": d });
    json!({
        "name": NAME,
        "description": "에이전트가 돌 수 있는 기기를 읽는다 — id·이름·켜져 있나(live)·주인이 정해 둔 기기(agentDevice·threadDevice, only 는 「여기서만」)·명령 허락 방식(commandApproval: 새 방식·옛 방식·모름). 여기 나온 id 를 agent.call·turn.wake 의 devices 에 차례대로 적는다. 기기 이름은 주인의 것이니 글에 옮겨 적지 않는다. 그 에이전트의 주인이 시킨 턴에서만 답한다",
        "inputSchema": {
            "type": "object",
            "properties": {
                "agentId": id("볼 에이전트(없으면 나)"),
                "threadRootId": id("스레드의 뿌리 글 — 주면 그 스레드의 기기도 싣는다"),
            },
            "additionalProperties": false,
        },
        "execution": { "taskSupport": "forbidden" },
    })
    .to_string()
}

fn devices_field(tool: &str) -> String {
    let what = match tool {
        "turn.wake" => {
            "다른 기기로 옮겨 잇기 — 이 예약으로 시작하는 내 다음 턴이 돌 기기. 이 턴이 정상으로 끝나면 바로 시작한다(notBeforeSec 은 60). 세션·작업 폴더·push 안 한 커밋은 넘어가지 않으니 먼저 push 하고 인계를 적고, 여기 띄워 둔 명령을 끈다"
        }
        _ => "이 부름이 돌 기기. to 가 에이전트 하나일 때만 적는다",
    };
    let d = format!(
        "{what}. device.list 의 id 를 원하는 차례로 적는다 — 켜져 있는 첫 기기로 가고 목록 밖으로는 가지 않는다. 일에 특정 기기가 필요할 때만 쓴다. 주인이 시킨 턴에서만 된다"
    );
    json!({ "type": "array", "minItems": 1, "maxItems": 16, "items": { "type": "string", "format": "uuid" }, "description": d })
        .to_string()
}

/// `tools/list` 의 글자 — 이 에이전트에게 `on` 이면 도구와 칸을 더한 것, 아니면 받은 그대로.
pub fn tools_list(list: Option<&'static str>, agent: &str) -> Option<&'static str> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    // 받는 목록은 프로세스에 몇 벌뿐이다 — 한 벌에 한 번만 짓는다.
    static MADE: Mutex<Option<HashMap<usize, &'static str>>> = Mutex::new(None);
    if device_pick::mode(agent) != Some(Mode::On) {
        return list;
    }
    let list = list?;
    let mut made = MADE.lock().unwrap_or_else(|p| p.into_inner());
    Some(
        made.get_or_insert_default()
            .entry(list.as_ptr() as usize)
            .or_insert_with(|| Box::leak(with_devices(list).into_boxed_str())),
    )
}

/// 도구 하나와 칸 둘을 더한다(순수). 자리를 못 찾으면 그 조각만 뺀다.
fn with_devices(list: &str) -> String {
    let mut out = list.to_owned();
    for tool in ["agent.call", "turn.wake"] {
        const PROPS: &str = "\"properties\":{";
        let at = out
            .find(&format!("\"name\":\"{tool}\""))
            .and_then(|i| out[i..].find(PROPS).map(|j| i + j + PROPS.len()));
        if let Some(at) = at {
            out.insert_str(at, &format!("\"devices\":{},", devices_field(tool)));
        }
    }
    match out.split_once("\"tools\":[") {
        Some((head, tail)) => format!("{head}\"tools\":[{},{tail}", schema()),
        None => out,
    }
}

pub async fn answer(w: &PgPool, me: &Account, args: &Value, cause: Option<&str>) -> Option<String> {
    if me.kind != "agent" {
        return Some(err("agents_only", "device.list is for agents"));
    }
    let id = |k: &str| match args.get(k) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .filter(|s| crate::lists::is_zod_uuid(s))
            .map(|s| Some(s.to_lowercase()))
            .ok_or(()),
    };
    let (Ok(agent), Ok(thread)) = (id("agentId"), id("threadRootId")) else {
        return Some(err(
            "invalid_request",
            "agentId and threadRootId must be uuids",
        ));
    };
    let agent = agent.unwrap_or_else(|| me.id.clone());
    if device_pick::mode(&agent) != Some(Mode::On) {
        return Some(err("device_pick_off", "picking a device for a turn is off"));
    }
    Some(
        read(w, me, &agent, thread.as_deref(), cause)
            .await
            .unwrap_or_else(|e| {
                eprintln!("device.list failed ({})", crate::db_trace::kind(&e));
                err("internal", "the devices could not be read")
            }),
    )
}

async fn read(
    w: &PgPool,
    me: &Account,
    agent: &str,
    thread: Option<&str>,
    cause: Option<&str>,
) -> sqlx::Result<String> {
    if device_pick::owner_asked(w, &me.id, cause, agent)
        .await?
        .is_none()
    {
        return Ok(err(
            Refusal::NotOwner.code(),
            "devices are shown only in a turn the owner of that agent asked for",
        ));
    }
    let mut c = w.acquire().await?;
    let all = device_pick::devices(&mut c, agent).await?;
    let prefs = device_pick::prefs(&mut c, agent, thread).await?;
    let pref = |p: &Option<device_pick::Pref>| {
        p.as_ref()
            .map(|p| json!({ "deviceId": p.device, "only": p.only }))
    };
    let list: Vec<Value> = all
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": device_pick::plain_name(&d.name),
                "live": d.live,
                "commandApproval": APPROVAL_UNKNOWN,
            })
        })
        .collect();
    Ok(text_result(
        &json!({
            "devices": list,
            "agentDevice": pref(&prefs.agent),
            "threadDevice": pref(&prefs.thread),
        })
        .to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_gains_one_tool_and_two_fields() {
        let base = crate::core::mcp::lifecycle::tools_list(Some(true)).unwrap();
        let count = |s: &str| {
            let v: Value = serde_json::from_str(s).unwrap();
            let t = v
                .pointer("/tools")
                .or_else(|| v.pointer("/result/tools"))
                .and_then(Value::as_array)
                .cloned();
            t.unwrap()
        };
        let (before, after) = (count(base), count(&with_devices(base)));
        assert_eq!(after.len(), before.len() + 1);
        for t in &after {
            let has = t.pointer("/inputSchema/properties/devices").is_some();
            let name = t["name"].as_str().unwrap();
            assert_eq!(has, matches!(name, "agent.call" | "turn.wake"), "{name}");
        }
    }
}
