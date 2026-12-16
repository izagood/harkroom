//! 턴 MCP 브릿지에서 감추는 도구(R3) — 하네스가 보는 도구 목록에서 빼고, 불러도 서버로 나가기 전에 거절한다.
//!
//! `inbox.poll` 은 러너 코어의 폴(relay 링크)이 쓰는 도구다. 턴 안의 에이전트가 부르면 남의 턴 몫인 인박스 항목을
//! 가져가 같은 일이 두 번 돈다. 서버의 도구 표는 그대로 둔다(러너 폴이 같은 이름을 부른다) — 가르는 것은 링크 종류다:
//! 하네스의 MCP 는 `bridge` 링크로만 오고, 러너 코어는 `relay` 로 온다. 하네스 종류와 무관하게 이 한 자리를 지난다.
//! 부름의 거절은 `relay` 밖의 모든 링크에 건다(턴 셸이 여는 `wrapper`·`hook` 도 턴 안이다). 목록 거르기는 목록을 읽는 `bridge` 에만 건다.

use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};

/// 거절 코드.
pub const CODE: &str = "tool_not_in_turn";

/// 턴 브릿지에서 감추는 도구(서버 이름).
pub const HIDDEN_TOOLS: [&str; 1] = ["inbox.poll"];

fn method_of(req: &RunnerLinkRequest) -> Option<&str> {
    let RunnerLinkRequest::McpRequest { payload, .. } = req else {
        return None;
    };
    payload.get("method").and_then(Value::as_str)
}

/// 브릿지 링크의 `tools/list` 요청인가 — 답을 거를지 정하려고 요청을 넘기기 전에 본다.
pub fn is_bridge_list(req: &RunnerLinkRequest, kind: RunnerLinkKind) -> bool {
    kind == RunnerLinkKind::Bridge && method_of(req) == Some("tools/list")
}

/// relay(러너 코어) 밖의 링크에서 감춘 도구를 부르면 거절 답, 아니면 None. 턴 안에서 여는 링크는 bridge 만이 아니다
/// (wrapper·hook) — 러너 코어의 것만 지나가게 한다.
pub fn maybe_refuse(
    req: &RunnerLinkRequest,
    kind: RunnerLinkKind,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if kind == RunnerLinkKind::Relay || method_of(req) != Some("tools/call") {
        return None;
    }
    let RunnerLinkRequest::McpRequest { id, payload, .. } = req else {
        return None;
    };
    let name = payload.pointer("/params/name").and_then(Value::as_str)?;
    if !HIDDEN_TOOLS.contains(&name) {
        return None;
    }
    log(&format!("{name}: 거절 {CODE} (턴 안 링크)"));
    let err = json!({"error": {"code": CODE, "message": format!("{name} is not available inside a turn")}});
    Some(RunnerLinkResponse::McpResponse {
        id: id.clone(),
        messages: vec![json!({
            "jsonrpc": "2.0",
            "id": payload.get("id").cloned().unwrap_or(Value::Null),
            "result": {"content": [{"type": "text", "text": err.to_string()}], "isError": true},
        })],
    })
}

/// `tools/list` 답에서 감춘 도구를 뺀다. 꼴이 다른 답(오류 등)은 그대로 둔다.
pub fn strip_list(resp: RunnerLinkResponse) -> RunnerLinkResponse {
    let RunnerLinkResponse::McpResponse { id, mut messages } = resp else {
        return resp;
    };
    for m in &mut messages {
        if let Some(tools) = m.pointer_mut("/result/tools").and_then(Value::as_array_mut) {
            tools.retain(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_none_or(|n| !HIDDEN_TOOLS.contains(&n))
            });
        }
    }
    RunnerLinkResponse::McpResponse { id, messages }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, name: Option<&str>) -> RunnerLinkRequest {
        let mut payload = json!({"jsonrpc": "2.0", "id": 3, "method": method});
        if let Some(n) = name {
            payload["params"] = json!({"name": n, "arguments": {}});
        }
        serde_json::from_value(json!({
            "type": "mcp.request", "id": "r1", "cause": "c1", "payload": payload,
        }))
        .unwrap()
    }

    #[test]
    fn bridge_call_of_hidden_tool_is_refused() {
        let r = maybe_refuse(
            &req("tools/call", Some("inbox.poll")),
            RunnerLinkKind::Bridge,
            &|_| {},
        );
        let Some(RunnerLinkResponse::McpResponse { messages, .. }) = r else {
            panic!("{r:?}");
        };
        assert_eq!(messages[0]["id"], 3);
        assert_eq!(messages[0]["result"]["isError"], true);
        let t = messages[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let v: Value = serde_json::from_str(t).unwrap();
        assert_eq!(v["error"]["code"], CODE);
    }

    #[test]
    fn relay_poll_and_other_tools_pass() {
        // 러너 코어의 폴(relay)은 그대로 지난다.
        assert!(
            maybe_refuse(
                &req("tools/call", Some("inbox.poll")),
                RunnerLinkKind::Relay,
                &|_| {}
            )
            .is_none()
        );
        // 턴 안에서 여는 다른 링크(hook·wrapper)로도 못 부른다.
        for kind in [RunnerLinkKind::Hook, RunnerLinkKind::Wrapper] {
            assert!(
                maybe_refuse(&req("tools/call", Some("inbox.poll")), kind, &|_| {}).is_some(),
                "{kind:?}"
            );
        }
        for name in ["inbox.read", "message.post", "inbox.poll2"] {
            assert!(
                maybe_refuse(
                    &req("tools/call", Some(name)),
                    RunnerLinkKind::Bridge,
                    &|_| {}
                )
                .is_none(),
                "{name}"
            );
        }
        assert!(maybe_refuse(&req("tools/list", None), RunnerLinkKind::Bridge, &|_| {}).is_none());
    }

    #[test]
    fn list_is_stripped_only_for_bridge_list() {
        assert!(is_bridge_list(
            &req("tools/list", None),
            RunnerLinkKind::Bridge
        ));
        assert!(!is_bridge_list(
            &req("tools/list", None),
            RunnerLinkKind::Relay
        ));
        assert!(!is_bridge_list(
            &req("tools/call", Some("inbox.poll")),
            RunnerLinkKind::Bridge
        ));
        let resp = RunnerLinkResponse::McpResponse {
            id: "r1".into(),
            messages: vec![json!({"jsonrpc": "2.0", "id": 3, "result": {"tools": [
                {"name": "inbox.poll"}, {"name": "inbox.read"}, {"name": "message.post"},
            ]}})],
        };
        let RunnerLinkResponse::McpResponse { messages, .. } = strip_list(resp) else {
            panic!();
        };
        let names: Vec<&str> = messages[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["inbox.read", "message.post"]);
    }

    #[test]
    fn error_answers_pass_through() {
        let e = RunnerLinkResponse::McpError {
            id: "r1".into(),
            status: 502,
            message: "x".into(),
        };
        assert_eq!(strip_list(e.clone()), e);
    }
}
