//! 정리 회차 턴의 오퍼레이터 겹(R2b) — 서버가 임대를 정리 회차 임대로 판정해 발급 답에 `bgRound` 를 실었으면(러너가
//! `secret.lease` 통지로 옮긴다), 이 오퍼레이터가 답하는 자격·쓰기 도구를 **서버로 나가기 전에** 거절한다.
//!
//! 서버를 거치는 도구(비밀 꺼내기·만들기·머지·pr.status·review.record)는 서버가 이미 `bg_round_not_allowed` 로 거절한다(R2).
//! 이 겹은 서버를 거치지 않고 오퍼레이터가 바로 답하는 도구(`git.credential`)까지 같은 답으로 닫는 것이 목적이다.
//! 실행 조합 자격(`providerLane` 마운트)은 회차가 돌려면 필요하므로 막지 않는다.

use crate::merge::MERGE_TOOL;
use crate::turn_api::API_TOOL;
use crate::turn_git_credential::GIT_CREDENTIAL_TOOL;
use crate::turn_git_pushed::GIT_PUSHED_TOOL;
use crate::turn_pr_status::PR_STATUS_TOOL;
use crate::turn_review_record::REVIEW_RECORD_TOOL;
use crate::turn_secrets::{
    SECRET_GENERATE_TOOL, SECRET_IMPORT_TOOL, SECRET_MOUNT_TOOL, SECRET_ROTATE_TOOL,
};
use harkroom_proto::p1::{RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};

/// 서버 R2 와 같은 거절 코드.
pub const CODE: &str = "bg_round_not_allowed";

/// 회차 임대로 부르면 오퍼레이터가 먼저 거절하는 도구들.
pub const REFUSED_TOOLS: [&str; 10] = [
    GIT_CREDENTIAL_TOOL,
    GIT_PUSHED_TOOL,
    SECRET_MOUNT_TOOL,
    SECRET_GENERATE_TOOL,
    SECRET_IMPORT_TOOL,
    SECRET_ROTATE_TOOL,
    MERGE_TOOL,
    PR_STATUS_TOOL,
    REVIEW_RECORD_TOOL,
    API_TOOL,
];

fn refused_tool(req: &RunnerLinkRequest) -> Option<&str> {
    let RunnerLinkRequest::McpRequest { payload, .. } = req else {
        return None;
    };
    if payload.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let name = payload.pointer("/params/name").and_then(Value::as_str)?;
    REFUSED_TOOLS.contains(&name).then_some(name)
}

/// `bg_round` 는 `TurnLeases::bg_round_for(runner, agent, cause)` 결과. 회차 임대이고 막는 도구면 거절 답, 아니면 None.
pub fn maybe_refuse(
    req: &RunnerLinkRequest,
    bg_round: bool,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if !bg_round {
        return None;
    }
    let tool = refused_tool(req)?;
    log(&format!("{tool}: 거절 {CODE} (정리 회차 임대)"));
    let RunnerLinkRequest::McpRequest { id, payload, .. } = req else {
        return None;
    };
    let err = json!({"error": {"code": CODE, "message": format!("{tool} is not available in a background memory round")}});
    Some(RunnerLinkResponse::McpResponse {
        id: id.clone(),
        messages: vec![json!({
            "jsonrpc": "2.0",
            "id": payload.get("id").cloned().unwrap_or(Value::Null),
            "result": {"content": [{"type": "text", "text": err.to_string()}], "isError": true},
        })],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str) -> RunnerLinkRequest {
        serde_json::from_value(json!({
            "type": "mcp.request", "id": "r1", "cause": "c1",
            "payload": {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": {}}},
        }))
        .unwrap()
    }

    fn text_of(r: &RunnerLinkResponse) -> Value {
        let RunnerLinkResponse::McpResponse { messages, .. } = r else {
            panic!("not mcp response");
        };
        assert_eq!(messages[0]["result"]["isError"], json!(true));
        assert_eq!(messages[0]["id"], json!(3));
        serde_json::from_str(
            messages[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn round_lease_refuses_every_listed_tool() {
        for t in REFUSED_TOOLS {
            let r = maybe_refuse(&call(t), true, &|_| {}).unwrap_or_else(|| panic!("{t} passed"));
            assert_eq!(text_of(&r)["error"]["code"], json!(CODE), "{t}");
        }
    }

    #[test]
    fn plain_lease_passes_everything() {
        for t in REFUSED_TOOLS {
            assert!(maybe_refuse(&call(t), false, &|_| {}).is_none(), "{t}");
        }
    }

    #[test]
    fn round_lease_passes_other_tools() {
        for t in [
            "memory.set",
            "message.report",
            "message.post",
            "memory.audit",
            "thread.peek",
        ] {
            assert!(maybe_refuse(&call(t), true, &|_| {}).is_none(), "{t}");
        }
        // tools/call 이 아닌 MCP 요청(목록 등)도 지나간다.
        let list: RunnerLinkRequest = serde_json::from_value(json!({
            "type": "mcp.request", "id": "r1", "cause": "c1",
            "payload": {"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
        }))
        .unwrap();
        assert!(maybe_refuse(&list, true, &|_| {}).is_none());
    }
}
