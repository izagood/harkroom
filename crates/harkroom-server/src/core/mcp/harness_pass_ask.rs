//! MCP `harness.pass` — 하네스 통과 기록을 적는 사람 카드를 청한다([`crate::core::harness_pass`]). 이 도구는 아무것도 적지 않는다.
//!
//! 장치 env `HARKROOM_HARNESS_PASS` 가 켜졌을 때만 목록에 실린다. 턴은 오퍼레이터가 붙인 원인 글과 기기로만 안다.
use super::switch_change::{Made, with_tool};
use super::tools::err;
use crate::auth::Account;
use crate::core::harness_pass as pass;
use crate::core::harness_pass_rule::{ITEMS, Line, MAX_BLOCKED, MAX_TESTED, OSES};
use crate::core::msg_post::PostState;
use crate::core::switch_card::Caller;
use serde_json::{Value, json};
use std::sync::Mutex;

pub const NAME: &str = "harness.pass";

fn tool() -> String {
    let versions = |max: usize, min: usize, what: &str| json!({ "type": "array", "minItems": min, "maxItems": max, "items": { "type": "string", "maxLength": 32 }, "description": what });
    json!({
        "name": NAME,
        "description": "하네스가 시험을 통과했다고 적는 카드를 사람에게 세운다. 사람이 누르기 전에는 아무것도 적히지 않는다. 같은 하네스·OS·항목·연결 판의 기록이 있으면 새 것으로 바뀐다. 카드는 이 스레드에 서고 답이 오면 너를 깨운다 — 다시 부르지 않는다",
        "inputSchema": {
            "type": "object",
            "properties": {
                "harness": { "type": "string", "maxLength": 32, "description": "하네스 id (claude-code, codex …)" },
                "os": { "type": "string", "enum": OSES },
                "item": { "type": "string", "enum": ITEMS, "description": "bridge=명령 전에 판정에 묻는 연결, stage1=1단계(조사), stage2=2단계(작업)" },
                "adapter": { "type": "integer", "minimum": 1, "description": "시험한 하크룸 연결 판" },
                "minVersion": { "type": "string", "maxLength": 32, "description": "이 판부터 통과. claude-code 만 쓴다. 시험한 판 가운데 가장 낮은 판이어야 한다" },
                "tested": versions(MAX_TESTED, 1, "시험한 판. minVersion 이 없으면 이 판만 통과한다"),
                "blocked": versions(MAX_BLOCKED, 0, "통과시키지 않을 판. 가장 먼저 본다"),
                "testMessageId": { "type": "string", "format": "uuid", "description": "시험 결과를 적은 글(이 채널)" },
                "reviewMessageId": { "type": "string", "format": "uuid", "description": "검토 판정을 적은 글(이 채널, 시험 결과와 다른 글)" },
            },
            "required": ["harness", "os", "item", "adapter", "tested", "testMessageId", "reviewMessageId"],
            "additionalProperties": false,
        },
        "execution": { "taskSupport": "forbidden" },
    })
    .to_string()
}

/// `tools/list` 의 글자 — 장치가 켜져 있으면 이 도구를 더한 것, 꺼져 있으면 받은 그대로.
pub fn tools_list(list: Option<&'static str>) -> Option<&'static str> {
    if !pass::device_on() {
        return list;
    }
    static MADE: Made = Mutex::new(None);
    with_tool(list, &MADE, tool)
}

fn message(code: &str) -> &'static str {
    match code {
        "harness_pass_off" => "recording harness passes by card is off on this server",
        "harness_pass_not_ready" => "this server cannot record harness passes yet",
        "no_live_turn" => "call this from a running turn",
        "not_opener" => "this account may not ask to record harness passes on this server",
        "no_owner_to_ask" => {
            "the owner of this agent is not a workspace owner, so nobody can approve the card"
        }
        "links_not_found" => {
            "testMessageId and reviewMessageId must be two different messages in this channel"
        }
        "already_set" => "the same record is already there",
        "denied" => "the person denied this same record less than an hour ago",
        "too_many_cards" => "too many of these cards are already waiting",
        "try_again" => "a record changed while the card was being posted; call again",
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
    if !pass::device_on() {
        return refused("harness_pass_off");
    }
    let (Some(operator), Some(cause), "agent") = (operator, cause, me.kind.as_str()) else {
        return refused("no_live_turn");
    };
    let line = match Line::parse(args) {
        Ok(l) => l,
        Err(m) => return Some(err("bad_request", &m)),
    };
    let who = Caller {
        agent: &me.id,
        operator,
        cause,
    };
    match pass::ask(st, who, &line).await {
        Ok(Ok(r)) => Some(super::respond::text_result(
            &json!({ "ok": true, "recorded": false, "cardMessageId": r.card, "alreadyWaiting": r.already })
                .to_string(),
        )),
        Ok(Err(code)) => refused(code),
        Err(e) => {
            eprintln!("core: {NAME} failed ({})", crate::db_trace::kind(&e));
            None
        }
    }
}
