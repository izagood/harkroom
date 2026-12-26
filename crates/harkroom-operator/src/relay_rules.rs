//! 서버가 청한 임대(R1b)의 요청에 붙는 규칙 — 옮기는 머리·물음·본문. 전부 순수 함수다.
//!
//! - 머리는 [`HEADERS`]·[`HEADER_PREFIXES`] 에 있는 것만 옮긴다(자격 머리는 중계가 따로 붙인다).
//! - 본문은 JSON 객체 하나여야 하고, 그 요청 안의 글만으로 답하는 호출만 넘긴다: 공급자 쪽에 저장된 것을 가리키는 칸과
//!   공급자 쪽에서 도는 도구는 받지 않는다. 그림·파일은 본문에 담긴 것(`data:`)만 받는다. 넘기는 것은 받은 글자가 아니라
//!   **살핀 값을 다시 적은 글**이다 — 처리 등급을 고르는 칸은 빼고, 답은 공급자 쪽에 저장하지 않게 적는다.
use serde_json::Value;

/// 본문 크기 상한.
pub const BODY_MAX: usize = 16 * 1024 * 1024;

/// 본문에 든 값의 개수 상한 — 풀기 전에 글자로 센다([`values_over`]).
const VALUES_MAX: usize = 1_000_000;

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
/// 본문 맨 위에서 빼고 넘기는 칸 — 처리 등급.
const TOP_DROP: [&str; 2] = ["service_tier", "speed"];
/// 받는 도구 종류. `type` 이 없는 도구(Anthropic 의 이름 + 꼴)도 받는다. `shell` 은 [`tool_ok`] 가 따로 본다.
const TOOLS: [&str; 5] = [
    "custom",
    "function",
    "namespace",
    "local_shell",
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
const TOO_MANY: &str = "relay_body_too_many_values";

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

/// JSON 글에 든 값이 `max` 개를 넘는가 — 글자 밖의 여는 괄호와 쉼표를 센다(값 하나마다 적어도 하나). 풀지 않으니 메모리를 쓰지 않는다.
fn values_over(raw: &[u8], max: usize) -> bool {
    let (mut n, mut text, mut escaped) = (1usize, false, false);
    for b in raw {
        if text {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => text = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => text = true,
            b'[' | b'{' | b',' => n += 1,
            _ => {}
        }
    }
    n > max
}

/// `path`(물음을 뗀 요청 길)로 온 본문을 살피고 넘길 글을 돌려준다. 안 되면 거절 코드.
pub fn body(raw: &[u8], encoding: Option<&str>, path: &str) -> Result<Vec<u8>, &'static str> {
    if encoding.is_some_and(|e| !e.eq_ignore_ascii_case("identity")) {
        return Err(BAD);
    }
    if values_over(raw, VALUES_MAX) {
        return Err(TOO_MANY);
    }
    let mut v: Value = serde_json::from_slice(raw).map_err(|_| BAD)?;
    let o = v.as_object_mut().ok_or(BAD)?;
    if TOP_DENY
        .iter()
        .any(|k| o.get(*k).is_some_and(|v| !v.is_null()))
    {
        return Err(DENIED);
    }
    // 요청 하나에 답 하나.
    if o.get("n")
        .is_some_and(|n| !n.is_null() && n.as_f64() != Some(1.0))
    {
        return Err(DENIED);
    }
    if !tools_ok(o.get("tools")) {
        return Err(DENIED);
    }
    for k in ["messages", "input", "system", "instructions"] {
        if o.get(k).is_some_and(points_outside) {
            return Err(DENIED);
        }
    }
    // `input` 은 글이거나, 종류나 말한 이를 밝힌 항목들의 배열이다.
    let input_ok = match o.get("input") {
        None | Some(Value::Null | Value::String(_)) => true,
        Some(Value::Array(items)) => items
            .iter()
            .all(|i| i.is_object() && (i["type"].is_string() || i["role"].is_string())),
        Some(_) => false,
    };
    if !input_ok {
        return Err(DENIED);
    }
    // 도구를 싣는 `input` 항목에도 맨 위 `tools` 와 같은 규칙을 쓴다.
    if let Some(Value::Array(items)) = o.get("input")
        && !items.iter().all(|i| tools_ok(i.get("tools")))
    {
        return Err(DENIED);
    }
    // `messages` 항목에는 도구를 싣는 칸이 없다.
    if let Some(Value::Array(items)) = o.get("messages")
        && items
            .iter()
            .any(|i| i.get("tools").is_some_and(|t| !t.is_null()))
    {
        return Err(DENIED);
    }
    // 도구는 항목에만 싣는다 — 그 안의 글 조각과 도구가 낸 값에는 없다.
    for k in ["messages", "input"] {
        if let Some(Value::Array(items)) = o.get(k)
            && items
                .iter()
                .flat_map(|i| [i.get("content"), i.get("output")])
                .flatten()
                .any(has_tools)
        {
            return Err(DENIED);
        }
    }
    // 생각 항목의 id 는 내용(`encrypted_content`)이 함께 올 때만 넘긴다.
    if let Some(Value::Array(items)) = o.get_mut("input") {
        for i in items.iter_mut().filter_map(Value::as_object_mut) {
            let empty = i
                .get("encrypted_content")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty);
            if empty && i.get("type").and_then(Value::as_str) == Some("reasoning") {
                i.remove("id");
            }
        }
    }
    for k in TOP_DROP {
        o.remove(k);
    }
    // 흘려 받는 `/chat/completions` 의 답에는 늘 사용량을 싣게 한다. 다른 길의 답에는 청하지 않아도 있다.
    let streams = o
        .get("stream")
        .is_some_and(|s| !matches!(s, Value::Null | Value::Bool(false)));
    if streams && path.ends_with("/chat/completions") {
        let opts = o.entry("stream_options").or_insert(Value::Null);
        if !opts.is_object() {
            *opts = serde_json::json!({});
        }
        opts["include_usage"] = Value::Bool(true);
    }
    // 저장 칸이 있는 두 길에는 저장하지 않는다고 적고, 다른 길에서는 칸을 뺀다.
    if path.ends_with("/responses") || path.ends_with("/chat/completions") {
        o.insert("store".into(), Value::Bool(false));
    } else {
        o.remove("store");
    }
    serde_json::to_vec(&v).map_err(|_| BAD)
}

/// 글 조각(과 그 안의 조각)에 `tools` 칸이 있는가.
fn has_tools(content: &Value) -> bool {
    match content {
        Value::Array(a) => a.iter().any(has_tools),
        Value::Object(o) => {
            o.get("tools").is_some_and(|t| !t.is_null()) || o.get("content").is_some_and(has_tools)
        }
        _ => false,
    }
}

/// `tools` 칸 — 없거나, 모두 받는 도구인 배열이어야 한다.
fn tools_ok(tools: Option<&Value>) -> bool {
    match tools {
        None | Some(Value::Null) => true,
        Some(Value::Array(a)) => a.iter().all(tool_ok),
        Some(_) => false,
    }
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
    if kind == "shell" {
        return o
            .get("environment")
            .and_then(|e| e.get("type"))
            .and_then(Value::as_str)
            == Some("local");
    }
    TOOLS.contains(&kind) || TOOL_PREFIXES.iter().any(|p| kind.starts_with(p))
}

/// 이 칸이 주소인가.
fn is_url_key(k: &str) -> bool {
    k == "url" || k.ends_with("_url")
}

/// 대화 글이 이 요청 밖의 것(저장된 것·주소)을 가리키는가. 모델이 낸 도구 인자(`input`·`arguments`)와 웹 찾기의 자취(찾은 곳·인용)는
/// 그냥 글이라 들여다보지 않는다.
fn points_outside(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(points_outside),
        Value::Object(o) => {
            let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(kind, "item_reference" | "container_upload")
                || o.get("file_id").is_some_and(|f| !f.is_null())
                || o.get("audio")
                    .and_then(|a| a.get("id"))
                    .is_some_and(|i| !i.is_null())
                // 만든 그림은 내용이 함께 와야 한다.
                || (kind == "image_generation_call"
                    && o.get("result").and_then(Value::as_str).is_none_or(str::is_empty))
            {
                return true;
            }
            let cited = matches!(
                kind,
                "web_search_result" | "web_search_result_location" | "url_citation"
            );
            if !cited
                && o.iter().any(|(k, v)| {
                    is_url_key(k) && v.as_str().is_some_and(|u| !u.starts_with("data:"))
                })
            {
                return true;
            }
            let args = matches!(
                kind,
                "tool_use" | "server_tool_use" | "function_call" | "custom_tool_call"
            );
            o.iter().any(|(k, v)| {
                let text = (args && (k == "input" || k == "arguments"))
                    || (kind == "web_search_call" && k == "action")
                    || (kind == "url_citation" && k == "url_citation");
                !text && points_outside(v)
            })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(v: Value) -> Result<Vec<u8>, &'static str> {
        body(v.to_string().as_bytes(), None, "/v1/messages")
    }

    fn responses(v: Value) -> Result<Value, &'static str> {
        body(v.to_string().as_bytes(), None, "/v1/responses")
            .map(|b| serde_json::from_slice(&b).unwrap())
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
        assert_eq!(run(a.clone()).unwrap(), a.to_string().into_bytes());
        assert_eq!(responses(o.clone()), Ok(o));
    }

    #[test]
    fn tier_and_storage_are_not_the_callers_choice() {
        let v = json!({"model":"m","service_tier":"priority","speed":"fast","store":true});
        assert_eq!(run(v.clone()), Ok(br#"{"model":"m"}"#.to_vec()));
        assert_eq!(responses(v), Ok(json!({"model":"m","store":false})));
        assert_eq!(
            responses(json!({"model":"m"})),
            Ok(json!({"model":"m","store":false}))
        );
        for path in ["/v1/chat/completions", "/chat/completions"] {
            for sent in [r#"{"model":"m"}"#, r#"{"model":"m","store":true}"#] {
                let got: Value =
                    serde_json::from_slice(&body(sent.as_bytes(), None, path).unwrap()).unwrap();
                assert_eq!(got, json!({"model":"m","store":false}), "{path}");
            }
        }
    }

    #[test]
    fn a_streamed_chat_answer_always_carries_its_usage() {
        let chat = |v: Value| -> Value {
            let b = body(v.to_string().as_bytes(), None, "/v1/chat/completions").unwrap();
            serde_json::from_slice(&b).unwrap()
        };
        for opts in [
            Value::Null,
            json!("x"),
            json!({}),
            json!({"include_usage":false}),
        ] {
            let got = chat(json!({"stream":true,"stream_options":opts}));
            assert_eq!(got["stream_options"], json!({"include_usage":true}));
        }
        let got = chat(json!({"stream":true,"stream_options":{"a":1}}));
        assert_eq!(got["stream_options"], json!({"a":1,"include_usage":true}));
        assert_eq!(
            chat(json!({"stream":true}))["stream_options"],
            json!({"include_usage":true})
        );
        for v in [json!({}), json!({"stream":false}), json!({"stream":null})] {
            assert!(chat(v).get("stream_options").is_none());
        }
        // 다른 길에는 이 칸이 없다.
        assert_eq!(
            responses(json!({"stream":true})),
            Ok(json!({"stream":true,"store":false}))
        );
    }

    #[test]
    fn one_request_asks_for_one_answer() {
        let chat = |n: Value| {
            let v = json!({"model":"m","n":n}).to_string();
            body(v.as_bytes(), None, "/v1/chat/completions")
        };
        for n in [json!(2), json!(8), json!(1.5), json!("2"), json!([2])] {
            assert_eq!(chat(n.clone()), Err(DENIED), "{n}");
        }
        for n in [json!(1), Value::Null] {
            assert!(chat(n.clone()).is_ok(), "{n}");
        }
    }

    #[test]
    fn shell_runs_only_where_the_caller_is() {
        let shell = |env: Value| run(json!({"tools":[{"type":"shell","environment":env}]}));
        assert!(shell(json!({"type":"local"})).is_ok());
        for env in [
            Value::Null,
            json!({}),
            json!({"type":null}),
            json!({"type":"container_auto"}),
            json!({"type":"container_reference","container_id":"c"}),
        ] {
            assert_eq!(shell(env.clone()), Err(DENIED), "{env}");
        }
        assert_eq!(run(json!({"tools":[{"type":"shell"}]})), Err(DENIED));
    }

    #[test]
    fn input_items_say_what_they_are() {
        for item in [
            json!({"id":"msg_1"}),
            json!({"id":"msg_1","type":null}),
            json!({"id":"msg_1","role":null}),
        ] {
            assert_eq!(responses(json!({"input":[item]})), Err(DENIED));
        }
        for input in [
            json!("hi"),
            json!([{"role":"user","content":"hi"}]),
            json!([{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"e"}]),
        ] {
            assert!(responses(json!({"input":input.clone()})).is_ok(), "{input}");
        }
        let audio = |a: Value| run(json!({"messages":[{"role":"assistant","audio":a}]}));
        assert_eq!(audio(json!({"id":"audio_1"})), Err(DENIED));
        assert!(audio(Value::Null).is_ok());
    }

    #[test]
    fn tools_inside_input_items_follow_the_same_rule() {
        for kind in ["additional_tools", "tool_search_output"] {
            let item = |tools: Value| {
                responses(json!({"input":[{"type":kind,"role":"developer","tools":tools}]}))
            };
            for t in [
                json!([{"type":"function","name":"f"}]),
                json!([{"type":"namespace","name":"n","tools":[{"type":"function","name":"g"}]}]),
                json!([]),
                Value::Null,
            ] {
                assert!(item(t.clone()).is_ok(), "{kind} {t}");
            }
            for t in [
                json!([{"type":"code_interpreter"}]),
                json!([{"type":"mcp","connector_id":"c"}]),
                json!([{"type":"function","name":"f"},{"type":"mcp","connector_id":"c"}]),
                json!([{"type":"namespace","tools":[{"type":"code_interpreter"}]}]),
                json!({"type":"code_interpreter"}),
                json!("x"),
            ] {
                assert_eq!(item(t.clone()), Err(DENIED), "{kind} {t}");
            }
        }
    }

    #[test]
    fn input_is_text_or_a_list_of_items() {
        let msg = json!({"role":"user","content":"hi"});
        for input in [msg.clone(), json!([[msg.clone()]]), json!(["hi"]), json!(1)] {
            assert_eq!(
                responses(json!({"input":input.clone()})),
                Err(DENIED),
                "{input}"
            );
        }
        assert!(responses(json!({"input":null})).is_ok());
    }

    #[test]
    fn content_parts_do_not_carry_tools() {
        let tools = json!([{"type":"function","name":"f"}]);
        for content in [
            json!([{"type":"additional_tools","tools":tools}]),
            json!({"tools":tools}),
            json!([{"type":"tool_result","content":[{"type":"x","tools":tools}]}]),
        ] {
            for k in ["input", "messages"] {
                let v = json!({k:[{"role":"user","content":content}]});
                assert_eq!(responses(v.clone()), Err(DENIED), "{v}");
            }
        }
        let out = json!({"type":"function_call_output","output":[{"type":"x","tools":tools}]});
        assert_eq!(responses(json!({"input":[out]})), Err(DENIED));
        let out = json!({"type":"function_call_output","call_id":"c","output":"tools"});
        assert!(responses(json!({"input":[out]})).is_ok());
        let msg = json!({"role":"user","content":"hi","tools":tools});
        assert_eq!(run(json!({"messages":[msg]})), Err(DENIED));
        // 모델이 낸 도구 인자는 그냥 글이다.
        let args = json!([{"type":"tool_use","name":"n","input":{"tools":["a"]}}]);
        assert!(run(json!({"messages":[{"role":"assistant","content":args}]})).is_ok());
    }

    #[test]
    fn a_reasoning_id_goes_only_with_its_content() {
        let sent = |v: Value| responses(json!({"input":[v]})).unwrap()["input"][0].clone();
        let full = json!({"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"e"});
        assert_eq!(sent(full.clone()), full);
        for none in [Value::Null, json!("")] {
            let v = json!({"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":none});
            let want = json!({"type":"reasoning","summary":[],"encrypted_content":none});
            assert_eq!(sent(v), want);
        }
        let bare = json!({"type":"reasoning","id":"rs_1","summary":[]});
        assert_eq!(sent(bare), json!({"type":"reasoning","summary":[]}));
    }

    #[test]
    fn made_pictures_carry_their_content() {
        let call = |v: Value| responses(json!({"input":[v]}));
        for v in [
            json!({"type":"image_generation_call","id":"ig_1"}),
            json!({"type":"image_generation_call","id":"ig_1","result":null}),
            json!({"type":"image_generation_call","id":"ig_1","result":""}),
        ] {
            assert_eq!(call(v.clone()), Err(DENIED), "{v}");
        }
        assert!(call(json!({"type":"image_generation_call","id":"ig_1","result":"AA"})).is_ok());
    }

    #[test]
    fn pictures_and_files_come_inside_the_body() {
        let part = |p: &Value| run(json!({"messages":[{"role":"user","content":[p]}]}));
        for at in [
            "https://x.example/a",
            "http://10.0.0.1/",
            "file:///a",
            " data:,",
        ] {
            for p in [
                json!({"type":"image","source":{"type":"url","url":at}}),
                json!({"type":"image_url","image_url":{"url":at}}),
                json!({"type":"input_image","image_url":at}),
                json!({"type":"input_file","file_url":at}),
                json!({"type":"tool_result","content":[{"type":"image","source":{"type":"url","url":at}}]}),
            ] {
                assert_eq!(part(&p), Err(DENIED), "{p}");
            }
        }
        for p in [
            json!({"type":"image_url","image_url":{"url":"data:image/png;base64,AA"}}),
            json!({"type":"input_image","image_url":"data:image/png;base64,AA"}),
            json!({"type":"input_file","file_url":null,"file_data":"data:,a"}),
            // 웹 찾기의 자취는 주소가 있어도 글이다.
            json!({"type":"web_search_tool_result","content":[{"type":"web_search_result","url":"https://x.example"}]}),
            json!({"type":"text","text":"t","citations":[{"type":"web_search_result_location","url":"https://x.example"}]}),
            json!({"type":"output_text","text":"t","annotations":[{"type":"url_citation","url":"https://x.example"}]}),
            json!({"type":"text","annotations":[{"type":"url_citation","url_citation":{"url":"https://x.example"}}]}),
            json!({"type":"web_search_call","action":{"type":"open_page","url":"https://x.example"}}),
            json!({"type":"tool_use","name":"n","input":{"url":"https://x.example"}}),
        ] {
            assert!(part(&p).is_ok(), "{p}");
        }
    }

    #[test]
    fn values_are_counted_before_parsing() {
        assert!(!values_over(br#"{"a":"[,{\",[","b":[1,2]}"#, 5));
        assert!(values_over(br#"{"a":"[,{\",[","b":[1,2]}"#, 4));
        let many = format!("{{\"a\":[{}0]}}", "0,".repeat(VALUES_MAX));
        assert_eq!(body(many.as_bytes(), None, "/v1/messages"), Err(TOO_MANY));
        let long = json!({"a": ",".repeat(VALUES_MAX + 1)});
        assert!(run(long).is_ok());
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
        assert_eq!(body(b"[]", None, ""), Err(BAD));
        assert_eq!(body(b"{", None, ""), Err(BAD));
        assert_eq!(body(b"{}", Some("zstd"), ""), Err(BAD));
        // 같은 이름이 두 번이면 살핀 쪽 하나만 간다.
        let twice = br#"{"background":true,"background":null}"#;
        assert_eq!(body(twice, None, "").unwrap(), br#"{"background":null}"#);
    }
}
