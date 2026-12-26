//! 서버가 청한 임대(R1b)의 요청에 붙는 규칙 — 옮기는 머리·물음·본문. 전부 순수 함수다.
//!
//! - 머리는 [`HEADERS`]·[`HEADER_PREFIXES`] 에 있는 것만 옮긴다(자격 머리는 중계가 따로 붙인다).
//! - 본문은 JSON 객체 하나여야 하고, 그 요청 안의 글만으로 답하는 호출만 넘긴다: 공급자 쪽에 저장된 것을 가리키는 칸과
//!   공급자 쪽에서 도는 도구는 받지 않는다. 넘기는 것은 받은 글자가 아니라 **살핀 값을 다시 적은 글**이다.
use serde_json::Value;

/// 본문 크기 상한.
pub const BODY_MAX: usize = 16 * 1024 * 1024;

/// 옮기는 머리(소문자).
const HEADERS: [&str; 13] = [
    "accept",
    "content-type",
    "user-agent",
    "anthropic-version",
    "anthropic-beta",
    "anthropic-dangerous-direct-browser-access",
    "openai-beta",
    "x-app",
    "originator",
    "version",
    "session_id",
    "conversation_id",
    "x-client-request-id",
];
/// 이 글자로 시작하는 머리도 옮긴다(클라이언트가 붙이는 판·재시도·세션 표지).
const HEADER_PREFIXES: [&str; 3] = ["x-stainless-", "x-claude-code-", "x-codex-"];
/// `anthropic-beta` 에서 빼는 기능(앞부분).
const BETA_DROP: [&str; 8] = [
    "files-api-",
    "mcp-client-",
    "mcp-servers-",
    "code-execution-",
    "skills-",
    "web-fetch-",
    "message-batches-",
    "managed-agents-",
];

/// 본문 맨 위에서 받지 않는 칸 — 값이 `null` 이면 없는 것으로 본다.
const TOP_DENY: [&str; 6] = [
    "previous_response_id",
    "conversation",
    "prompt",
    "container",
    "mcp_servers",
    "background",
];
/// 받는 도구 종류. `type` 이 없는 도구(Anthropic 의 이름 + 꼴)도 받는다.
const TOOLS: [&str; 6] = [
    "custom",
    "function",
    "namespace",
    "local_shell",
    "shell",
    "apply_patch",
];
/// 이 글자로 시작하는 도구 종류도 받는다(부르는 쪽에서 도는 도구, 그리고 웹 찾기).
const TOOL_PREFIXES: [&str; 5] = [
    "bash_",
    "text_editor_",
    "memory_",
    "computer_",
    "web_search",
];

const BAD: &str = "relay_body_not_json";
const DENIED: &str = "relay_body_not_allowed";

/// 옮길 머리의 값 — 옮기지 않으면 `None`.
pub fn header(name: &str, value: &str) -> Option<String> {
    if !HEADERS.contains(&name) && !HEADER_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return None;
    }
    if name != "anthropic-beta" {
        return Some(value.to_string());
    }
    let kept: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|b| !b.is_empty() && !BETA_DROP.iter().any(|d| b.starts_with(d)))
        .collect();
    (!kept.is_empty()).then(|| kept.join(","))
}

/// 옮기는 물음은 `beta=true` 하나다.
pub fn query_ok(q: &str) -> bool {
    q == "beta=true"
}

/// 본문을 살피고 넘길 글을 돌려준다. 안 되면 거절 코드.
pub fn body(raw: &[u8], encoding: Option<&str>) -> Result<Vec<u8>, &'static str> {
    if encoding.is_some_and(|e| !e.eq_ignore_ascii_case("identity")) {
        return Err(BAD);
    }
    let v: Value = serde_json::from_slice(raw).map_err(|_| BAD)?;
    let o = v.as_object().ok_or(BAD)?;
    if TOP_DENY
        .iter()
        .any(|k| o.get(*k).is_some_and(|v| !v.is_null()))
    {
        return Err(DENIED);
    }
    match o.get("tools") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) if a.iter().all(tool_ok) => {}
        Some(_) => return Err(DENIED),
    }
    for k in ["messages", "input", "system", "instructions"] {
        if o.get(k).is_some_and(points_outside) {
            return Err(DENIED);
        }
    }
    serde_json::to_vec(&v).map_err(|_| BAD)
}

fn tool_ok(t: &Value) -> bool {
    let Some(o) = t.as_object() else {
        return false;
    };
    let kind = match o.get("type") {
        None | Some(Value::Null) => return true,
        Some(Value::String(s)) => s.as_str(),
        Some(_) => return false,
    };
    // 묶음이면 안의 도구도 같은 규칙이다.
    if kind == "namespace" {
        return o
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().all(tool_ok));
    }
    TOOLS.contains(&kind) || TOOL_PREFIXES.iter().any(|p| kind.starts_with(p))
}

/// 대화 글이 이 요청 밖의 저장된 것을 가리키는가. 모델이 낸 도구 인자(`input`·`arguments`)는 그냥 글이라 들여다보지 않는다.
fn points_outside(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(points_outside),
        Value::Object(o) => {
            let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(kind, "item_reference" | "container_upload")
                || o.get("file_id").is_some_and(|f| !f.is_null())
            {
                return true;
            }
            let args = matches!(
                kind,
                "tool_use" | "server_tool_use" | "function_call" | "custom_tool_call"
            );
            o.iter()
                .any(|(k, v)| !(args && (k == "input" || k == "arguments")) && points_outside(v))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(v: Value) -> Result<Vec<u8>, &'static str> {
        body(v.to_string().as_bytes(), None)
    }

    #[test]
    fn only_listed_headers_pass() {
        for k in [
            "anthropic-version",
            "x-stainless-lang",
            "x-codex-turn-state",
        ] {
            assert_eq!(header(k, "v").as_deref(), Some("v"), "{k}");
        }
        for k in [
            "openai-organization",
            "openai-project",
            "cookie",
            "x-forwarded-for",
            "x-goog-api-key",
            "api-key",
        ] {
            assert_eq!(header(k, "v"), None, "{k}");
        }
        assert_eq!(
            header(
                "anthropic-beta",
                "claude-code-20250219, files-api-2025-04-14"
            )
            .as_deref(),
            Some("claude-code-20250219")
        );
        assert_eq!(header("anthropic-beta", "files-api-2025-04-14"), None);
        assert!(query_ok("beta=true") && !query_ok("beta=true&x=1"));
    }

    #[test]
    fn ordinary_turns_of_both_shapes_pass_unchanged() {
        let a = json!({"model":"m","stream":true,"system":[{"type":"text","text":"s"}],
            "messages":[{"role":"assistant","content":[{"type":"tool_use","id":"t","name":"n","input":{"file_id":"x"}}]},
                {"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AA"}}]}],
            "tools":[{"name":"Read","input_schema":{"type":"object","properties":{"file_id":{"type":"string"}}}},
                {"type":"web_search_20250305","name":"web_search"}]});
        let o = json!({"model":"m","store":false,"previous_response_id":null,
            "input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]},
                {"type":"function_call","name":"n","arguments":"{\"file_id\":\"x\"}"}],
            "tools":[{"type":"function","name":"f"},{"type":"custom","name":"c"},
                {"type":"namespace","name":"n","tools":[{"type":"function","name":"g"}]}]});
        for v in [a, o] {
            assert_eq!(run(v.clone()).unwrap(), v.to_string().into_bytes());
        }
    }

    #[test]
    fn stored_things_and_provider_side_tools_are_refused() {
        for k in TOP_DENY {
            assert_eq!(run(json!({"model":"m", k: "x"})), Err(DENIED), "{k}");
        }
        for t in [
            "mcp",
            "mcp_toolset",
            "file_search",
            "code_interpreter",
            "code_execution_20250825",
            "web_fetch_20250910",
            "image_generation",
        ] {
            assert_eq!(run(json!({"tools":[{"type":t}]})), Err(DENIED), "{t}");
            let inner = json!({"tools":[{"type":"namespace","tools":[{"type":t}]}]});
            assert_eq!(run(inner), Err(DENIED), "{t}");
        }
        for part in [
            json!({"type":"document","source":{"type":"file","file_id":"f"}}),
            json!({"type":"input_file","file_id":"f"}),
            json!({"type":"container_upload"}),
            json!({"type":"item_reference","id":"i"}),
            json!({"type":"tool_result","content":[{"type":"image","source":{"type":"file","file_id":"f"}}]}),
        ] {
            let m = json!([{"role":"user","content":[part.clone()]}]);
            assert_eq!(run(json!({"messages": m.clone()})), Err(DENIED), "{part}");
            assert_eq!(run(json!({"input": m})), Err(DENIED), "{part}");
        }
    }

    #[test]
    fn what_is_judged_is_what_is_sent() {
        assert_eq!(body(b"[]", None), Err(BAD));
        assert_eq!(body(b"{", None), Err(BAD));
        assert_eq!(body(b"{}", Some("zstd")), Err(BAD));
        // 같은 이름이 두 번이면 살핀 쪽 하나만 간다.
        let twice = br#"{"background":true,"background":null}"#;
        assert_eq!(body(twice, None).unwrap(), br#"{"background":null}"#);
    }
}
