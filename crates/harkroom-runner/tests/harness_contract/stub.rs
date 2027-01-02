//! 모델 대신 답하는 서버 — 정해 둔 도구 부름을 차례로 시키고, 온 요청을 모두 적어 둔다. 진짜 모델도 로그인도 쓰지 않는다.
use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

/// 시험이 넣는 프롬프트의 표지. 이것이 든 대화에만 도구를 시킨다(제목 짓기 같은 곁가지 요청에는 글만 준다).
pub const GO: &str = "CONTRACT-GO";
/// 하위 에이전트에게 주는 프롬프트의 표지. 이름이 [`FOR_SUB`] 로 시작하는 도구는 그 대화에만 시킨다.
pub const SUB: &str = "CONTRACT-SUB";
pub const FOR_SUB: &str = "sub:";
/// 앞 걸음이 연 셸의 번호가 들어갈 자리.
pub const OPENED: &str = "opened";

#[derive(Default)]
pub struct Seen {
    /// 온 요청의 (경로, 몸통).
    pub requests: Vec<(String, Value)>,
    /// 시킨 도구의 답(글로 편 것).
    pub results: Vec<String>,
    /// 시킬 것을 다 시키고 마지막 말을 했다.
    pub finished: bool,
    answered: HashSet<String>,
    steps: VecDeque<(String, Value)>,
}

#[derive(Clone)]
pub struct Stub {
    pub seen: Arc<Mutex<Seen>>,
    pub url: String,
}

impl Stub {
    pub fn start(steps: Vec<(String, Value)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Seen {
            steps: steps.into(),
            ..Seen::default()
        }));
        let shared = seen.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let _ = serve(c, &shared);
                });
            }
        });
        Self { seen, url }
    }

    pub fn finished(&self) -> bool {
        self.seen.lock().unwrap().finished
    }

    pub fn results(&self) -> Vec<String> {
        self.seen.lock().unwrap().results.clone()
    }

    pub fn requests(&self) -> usize {
        self.seen.lock().unwrap().requests.len()
    }
}

fn serve(c: TcpStream, seen: &Mutex<Seen>) -> std::io::Result<()> {
    let mut out = c.try_clone()?;
    let mut r = BufReader::new(c);
    loop {
        let mut first = String::new();
        if r.read_line(&mut first)? == 0 {
            return Ok(());
        }
        let mut words = first.split_whitespace();
        let (method, path) = (
            words.next().unwrap_or("").to_owned(),
            words.next().unwrap_or("").to_owned(),
        );
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            if r.read_line(&mut h)? == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body)?;
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let (kind, text) = answer(&method, &path, &body, seen);
        let text = if method == "HEAD" {
            String::new()
        } else {
            text
        };
        write!(
            out,
            "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\r\n{text}",
            text.len()
        )?;
        out.flush()?;
        seen.lock().unwrap().requests.push((path, body));
    }
}

fn answer(method: &str, path: &str, body: &Value, seen: &Mutex<Seen>) -> (&'static str, String) {
    const JSON: &str = "application/json";
    if method != "POST" {
        return (JSON, json!({ "data": [] }).to_string());
    }
    if path.contains("count_tokens") {
        return (JSON, json!({ "input_tokens": 10 }).to_string());
    }
    if path.starts_with("/v1/responses") {
        return ("text/event-stream", responses_events(next(body, seen)));
    }
    if !path.starts_with("/v1/messages") {
        return (JSON, "{}".into());
    }
    let step = next(body, seen);
    if body["stream"] == true {
        ("text/event-stream", anthropic_events(step))
    } else {
        let (content, stop) = match step {
            Some((name, input)) => (
                json!([{ "type": "tool_use", "id": id(), "name": name, "input": input }]),
                "tool_use",
            ),
            None => (json!([{ "type": "text", "text": "done" }]), "end_turn"),
        };
        (JSON, json!({ "id": "msg_c", "type": "message", "role": "assistant", "model": "stub", "content": content, "stop_reason": stop, "stop_sequence": null, "usage": { "input_tokens": 1, "output_tokens": 1 } }).to_string())
    }
}

/// 다음에 시킬 도구. 도구의 답을 먼저 적는다.
fn next(body: &Value, seen: &Mutex<Seen>) -> Option<(String, Value)> {
    let tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
    let responses = body["input"].is_array();
    let list = if responses { "input" } else { "messages" };
    let messages = body[list].as_array()?;
    // 어느 대화인지는 첫 글로만 안다 — 부모의 대화에도 하위 에이전트에게 준 글이 실린다.
    let all = body[list].to_string();
    let sub = if responses {
        all.contains(SUB) && !all.contains(GO)
    } else {
        messages.first()?.to_string().contains(SUB)
    };
    if !tools || !(sub || all.contains(GO)) {
        return None;
    }
    let mut s = seen.lock().unwrap();
    // 도구의 답 뒤에 다른 글이 붙기도 한다 — 마지막 글만 보지 않는다.
    for part in messages
        .iter()
        .flat_map(|m| m["content"].as_array().into_iter().flatten())
    {
        if part["type"] == "tool_result"
            && let Some(id) = part["tool_use_id"].as_str()
            && s.answered.insert(id.to_owned())
        {
            s.results.push(part["content"].to_string());
        }
    }
    for part in messages {
        if part["type"]
            .as_str()
            .is_some_and(|t| t.ends_with("call_output"))
            && let Some(id) = part["call_id"].as_str()
            && s.answered.insert(id.to_owned())
        {
            s.results.push(part["output"].to_string());
        }
    }
    let mine = s
        .steps
        .iter()
        .position(|(name, _)| name.starts_with(FOR_SUB) == sub);
    let step = mine.and_then(|i| s.steps.remove(i));
    s.finished = step.is_none() && s.steps.is_empty();
    // 앞 걸음이 연 셸의 번호는 그 답에만 있다.
    let step = step.map(|(name, mut input)| {
        if input["session_id"] == OPENED {
            input["session_id"] = json!(opened(&s.results));
        }
        (name, input)
    });
    step.map(|(name, input)| (name.trim_start_matches(FOR_SUB).to_owned(), input))
}

fn opened(results: &[String]) -> u64 {
    results
        .last()
        .and_then(|r| r.split("session ID ").nth(1))
        .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!("toolu_contract{}", N.fetch_add(1, Ordering::Relaxed))
}

/// 글로만 받는 도구(`apply_patch`)는 입력이 문자열인 걸음이다. `a/b` 는 이름공간 `a` 의 도구 `b` 다.
fn responses_events(step: Option<(String, Value)>) -> String {
    let item = match step {
        Some((name, Value::String(text))) => {
            json!({ "type": "custom_tool_call", "call_id": id(), "name": name, "input": text })
        }
        Some((name, input)) => {
            let mut item =
                json!({ "type": "function_call", "call_id": id(), "arguments": input.to_string() });
            if let Some((space, name)) = name.split_once('/') {
                item["namespace"] = json!(space);
                item["name"] = json!(name);
            } else {
                item["name"] = json!(name);
            }
            item
        }
        None => json!({ "type": "message", "role": "assistant", "id": id(),
            "content": [{ "type": "output_text", "text": "done" }] }),
    };
    let usage = json!({ "input_tokens": 1, "input_tokens_details": null, "output_tokens": 1,
        "output_tokens_details": null, "total_tokens": 2 });
    [
        json!({ "type": "response.created", "response": { "id": "resp_c" } }),
        json!({ "type": "response.output_item.done", "output_index": 0, "item": item }),
        json!({ "type": "response.completed", "response": { "id": "resp_c", "usage": usage } }),
    ]
    .iter()
    .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap_or("")))
    .collect()
}

fn anthropic_events(step: Option<(String, Value)>) -> String {
    let (block, delta, stop) = match step {
        Some((name, input)) => (
            json!({ "type": "tool_use", "id": id(), "name": name, "input": {} }),
            json!({ "type": "input_json_delta", "partial_json": input.to_string() }),
            "tool_use",
        ),
        None => (
            json!({ "type": "text", "text": "" }),
            json!({ "type": "text_delta", "text": "done" }),
            "end_turn",
        ),
    };
    [
        json!({ "type": "message_start", "message": { "id": "msg_c", "type": "message", "role": "assistant", "model": "stub", "content": [], "stop_reason": null, "stop_sequence": null, "usage": { "input_tokens": 1, "output_tokens": 1 } } }),
        json!({ "type": "content_block_start", "index": 0, "content_block": block }),
        json!({ "type": "content_block_delta", "index": 0, "delta": delta }),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({ "type": "message_delta", "delta": { "stop_reason": stop, "stop_sequence": null }, "usage": { "output_tokens": 1 } }),
        json!({ "type": "message_stop" }),
    ]
    .iter()
    .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap_or("")))
    .collect()
}
