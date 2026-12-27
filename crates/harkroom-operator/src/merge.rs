//! `harkroom-operator merge <owner/name> <PR 번호> --head <40자 sha>` — 하네스 셸에서 도는 클라이언트.
//! 인자를 재고, 브릿지와 같은 소켓·같은 자격으로 `tools/call repo.merge` 한 줄을 보낸 뒤 답 한 줄을 받아 JSON 한 줄로 찍는다.
//! 판정·gh 실행은 전부 오퍼레이터 쪽이다 — 이 프로세스는 토큰도 임대도 모른다.
use crate::runner_link::REJECT_TOO_MANY_SOCKETS;
use harkroom_proto::p1::{RUNNER_LINK_PROTOCOL_VERSION, RunnerLinkKind};
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

pub const MERGE_TOOL: &str = "repo.merge";
/// 링크 env(`RUNNER_LINK_ENV`·`RUNNER_TURN_KEY_ENV.shell`·`RUNNER_TURN_CAUSE_ENV`).
pub const ENV_SOCKET: &str = "HARKROOM_OPERATOR_SOCKET";
pub const ENV_RUNNER_ID: &str = "HARKROOM_RUNNER_ID";
pub const ENV_SECRET: &str = "HARKROOM_RUNNER_SECRET";
pub const ENV_TURN_KEY: &str = "HARKROOM_TURN_GRANT";
pub const ENV_CAUSE: &str = "HARKROOM_TURN_CAUSE";
/// 오퍼레이터가 답하지 않을 때 기다리는 상한 — TS `DEFAULT_REQUEST_TIMEOUT_MS`(90초)와 같다.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
/// 링크가 이만큼 안 붙으면 포기한다 — TS `DEFAULT_LINK_DOWN_GRACE_MS`.
pub const LINK_DOWN_GRACE: Duration = Duration::from_secs(15);
/// 아래 문구들은 TS 브릿지(`mcpBridge.ts`)가 같은 경우에 내는 글과 글자까지 같다.
pub const LINK_DOWN_MESSAGE: &str = "오퍼레이터 링크가 없다 — 재접속 중이다. 잠시 뒤 다시 불러라";
pub const LINK_CLOSED_MESSAGE: &str = "오퍼레이터 링크가 끊겼다(오퍼레이터 교체·재시작) — 이 요청이 처리됐는지는 알 수 없다. 결과를 확인한 뒤에 다시 불러라. 링크는 곧 스스로 다시 붙는다";
/// 오퍼레이터의 소켓 상한에 걸렸다. 요청을 읽기 전에 거절하므로 「처리되지 않았다」고 말할 수 있다.
pub const LINK_BUSY_CODE: &str = "too_many_sockets";
pub const LINK_BUSY_MESSAGE: &str = "이 기기의 오퍼레이터에 열린 연결이 너무 많아 받지 않았다 — 이 요청은 처리되지 않았다. 잠시 뒤 다시 불러라";
/// 상한 거절을 다시 시도하는 시간. hook 은 하네스를 붙잡으므로 짧다(전체 시한 `HOOK_TIMEOUT_MS` 는 10초).
pub const LINK_BUSY_GRACE: Duration = Duration::from_secs(10);
pub const LINK_BUSY_GRACE_HOOK: Duration = Duration::from_secs(2);
fn timeout_message(t: Duration) -> String {
    format!(
        "harkroom 오퍼레이터가 {}ms 안에 답하지 않았다 — 이 요청이 처리됐는지는 알 수 없다. 결과를 확인한 뒤에 다시 불러라",
        t.as_millis()
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeArgs {
    pub repo: String,
    pub number: u64,
    pub head_sha: String,
}

pub fn is_repo(s: &str) -> bool {
    // /^[a-z0-9][a-z0-9._-]{0,99}\/[a-z0-9._-]{1,100}$/i
    let Some((owner, name)) = s.split_once('/') else {
        return false;
    };
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let mut oc = owner.chars();
    matches!(oc.next(), Some(c) if c.is_ascii_alphanumeric())
        && owner.chars().count() <= 100
        && oc.all(ok)
        && (1..=100).contains(&name.chars().count())
        && name.chars().all(ok)
}

fn is_pr_number(s: &str) -> bool {
    // /^[1-9][0-9]{0,8}$/
    let b = s.as_bytes();
    (1..=9).contains(&b.len()) && (b'1'..=b'9').contains(&b[0]) && b.iter().all(u8::is_ascii_digit)
}

fn is_sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// `parseMergeArgs` — 오류 문구도 TS 와 글자까지 같다(출력 JSON 의 `error.message` 로 나간다).
pub fn parse_merge_args(argv: &[String]) -> Result<MergeArgs, String> {
    let (Some(repo), Some(num)) = (argv.first(), argv.get(1)) else {
        return Err(
            "사용법: harkroom-operator merge <owner/name> <PR 번호> --head <40자 sha>".into(),
        );
    };
    if repo.is_empty() || num.is_empty() {
        return Err(
            "사용법: harkroom-operator merge <owner/name> <PR 번호> --head <40자 sha>".into(),
        );
    }
    if !is_repo(repo) {
        return Err(format!("저장소 이름이 아니다: {repo}"));
    }
    if !is_pr_number(num) {
        return Err(format!("PR 번호는 양의 정수 하나다: {num}"));
    }
    let rest = &argv[2..];
    let mut head: Option<&String> = None;
    let mut i = 0;
    while i < rest.len() {
        let flag = &rest[i];
        let value = rest.get(i + 1);
        if flag == "--head" && value.is_some() && head.is_none() {
            head = value;
            i += 2;
            continue;
        }
        return Err(format!(
            "받지 않는 인자: {flag} — 래퍼는 --head 만 받는다(--admin·--auto·-R·--approval 없음)"
        ));
    }
    match head {
        Some(h) if is_sha(h) => Ok(MergeArgs {
            repo: repo.to_lowercase(),
            number: num.parse().expect("숫자를 쟀다"),
            head_sha: h.clone(),
        }),
        _ => Err("--head <40자 hex sha> 가 필요하다".into()),
    }
}

/// 링크 자격 — env 에서 읽는다(`callOperatorTool`).
#[derive(Debug, Clone)]
pub struct LinkEnv {
    pub socket_path: String,
    pub runner_id: String,
    pub secret: Option<String>,
    pub turn_key: Option<String>,
    pub cause: Option<String>,
    pub cwd: Option<String>,
}

impl LinkEnv {
    /// 빈 값은 없는 것으로 친다(TS 의 `|| null`). 턴 밖이면 `None`.
    pub fn from_env(get: impl Fn(&str) -> Option<String>, cwd: Option<String>) -> Option<LinkEnv> {
        let nonempty = |k: &str| get(k).filter(|v| !v.is_empty());
        let socket_path = nonempty(ENV_SOCKET)?;
        let runner_id = nonempty(ENV_RUNNER_ID)?;
        let secret = nonempty(ENV_SECRET);
        let turn_key = nonempty(ENV_TURN_KEY);
        let cause = nonempty(ENV_CAUSE);
        if turn_key.is_none() && (secret.is_none() || cause.is_none()) {
            return None;
        }
        Some(LinkEnv {
            socket_path,
            runner_id,
            secret,
            turn_key,
            cause,
            cwd,
        })
    }
}

/// `{ ok, text }` — 오퍼레이터가 돌려준 도구 결과의 첫 글(`content[0].text`)과 `isError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolReply {
    pub ok: bool,
    pub text: String,
}

fn error_reply(code: &str, message: &str) -> ToolReply {
    ToolReply {
        ok: false,
        text: json!({ "error": { "code": code, "message": message } }).to_string(),
    }
}

fn link_error(message: &str) -> ToolReply {
    error_reply("link_error", message)
}

/// 브릿지와 같은 꼴로 `tools/call` 한 줄을 보내고 답 한 줄을 받는다.
pub fn call_operator_tool(link: &LinkEnv, name: &str, args: Value, timeout: Duration) -> ToolReply {
    let kind = if link.turn_key.is_some() {
        RunnerLinkKind::Wrapper
    } else {
        RunnerLinkKind::Bridge
    };
    call_operator_tool_as(link, name, args, timeout, kind)
}

/// `kind` 를 고르는 꼴 — hook 은 턴 열쇠가 있든 없든 `hook` 으로 붙는다(TS `callOperatorTool(…, 'hook')`).
pub fn call_operator_tool_as(
    link: &LinkEnv,
    name: &str,
    args: Value,
    timeout: Duration,
    kind: RunnerLinkKind,
) -> ToolReply {
    let busy_grace = if kind == RunnerLinkKind::Hook {
        LINK_BUSY_GRACE_HOOK
    } else {
        LINK_BUSY_GRACE
    };
    call_with_busy_grace(link, name, args, timeout, kind, busy_grace)
}

fn call_with_busy_grace(
    link: &LinkEnv,
    name: &str,
    args: Value,
    timeout: Duration,
    kind: RunnerLinkKind,
    busy_grace: Duration,
) -> ToolReply {
    let mut hello = Map::new();
    hello.insert("type".into(), json!("hello"));
    hello.insert("version".into(), json!(RUNNER_LINK_PROTOCOL_VERSION));
    hello.insert("role".into(), json!("runner"));
    hello.insert("runnerId".into(), json!(link.runner_id));
    match &link.turn_key {
        Some(k) => hello.insert("turnKey".into(), json!(k)),
        None => hello.insert(
            "secret".into(),
            json!(link.secret.clone().unwrap_or_default()),
        ),
    };
    hello.insert("kind".into(), serde_json::to_value(kind).expect("직렬화"));
    let payload = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
    let mut req = Map::new();
    req.insert("type".into(), json!("mcp.request"));
    req.insert("id".into(), json!("w1"));
    req.insert("payload".into(), payload);
    if let Some(c) = &link.cause {
        req.insert("cause".into(), json!(c));
    }
    if let Some(c) = &link.cwd {
        req.insert("cwd".into(), json!(c));
    }

    let line = format!("{}\n{}\n", Value::Object(hello), Value::Object(req));

    // 상한 거절만 다시 시도한다 — 오퍼레이터가 요청을 읽기 전에 거절했다는 확답이라 두 번 처리되지 않는다.
    // 끊김·시한 초과는 처리됐는지 모르므로 다시 보내지 않는다.
    let started = std::time::Instant::now();
    let mut delay = Duration::from_millis(200);
    loop {
        if let Some(reply) = send_once(link, &line, timeout) {
            return reply;
        }
        if started.elapsed() + delay > busy_grace {
            return error_reply(LINK_BUSY_CODE, LINK_BUSY_MESSAGE);
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(2));
    }
}

/// 한 번 붙어 보내고 답을 받는다. `None` 은 소켓 상한 거절 하나뿐이다(요청은 처리되지 않았다).
fn send_once(link: &LinkEnv, line: &str, timeout: Duration) -> Option<ToolReply> {
    // TS 브릿지처럼 200ms 부터 두 배씩(상한 5초) 다시 붙되, 유예(15초)를 넘기면 LINK_DOWN 으로 답한다.
    // link.rejected 도 TS 에서는 재접속 → 유예 만료로 같은 답이 된다.
    let started = std::time::Instant::now();
    let mut delay = Duration::from_millis(200);
    let mut sock = loop {
        if let Ok(s) = harkroom_os::ipc::connect_operator(&link.socket_path) {
            break s;
        }
        if started.elapsed() + delay > LINK_DOWN_GRACE {
            return Some(link_error(LINK_DOWN_MESSAGE));
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(5));
    };
    let _ = sock.set_read_timeout(Some(timeout));
    if sock.write_all(line.as_bytes()).is_err() {
        return Some(link_error(LINK_CLOSED_MESSAGE));
    }
    let mut reader = BufReader::new(sock);
    let mut buf = String::new();
    let mut first = true;
    loop {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) => return Some(link_error(LINK_CLOSED_MESSAGE)),
            Ok(_) => {}
            Err(_) => return Some(link_error(&timeout_message(timeout))),
        }
        let Ok(frame) = serde_json::from_str::<Value>(buf.trim_end()) else {
            continue;
        };
        let was_first = std::mem::replace(&mut first, false);
        match frame["type"].as_str() {
            Some("link.rejected") if was_first && frame["reason"] == REJECT_TOO_MANY_SOCKETS => {
                return None;
            }
            Some("link.rejected") => return Some(link_error(LINK_DOWN_MESSAGE)),
            Some("mcp.error") if frame["id"] == "w1" => {
                // TS 템플릿 문자열처럼: 문자열은 따옴표 없이, 그 밖은 JSON 그대로.
                let status = match &frame["status"] {
                    Value::String(s) => s.clone(),
                    v => v.to_string(),
                };
                let msg = format!(
                    "harkroom 서버가 거절했다 ({status}): {}",
                    frame["message"].as_str().unwrap_or("undefined")
                );
                return Some(link_error(&msg));
            }
            Some("mcp.response") if frame["id"] == "w1" => {
                let Some(msg) = frame["messages"]
                    .as_array()
                    .and_then(|m| m.iter().find(|m| m["id"] == 1))
                else {
                    return Some(error_reply("bad_reply", "unparseable reply from operator"));
                };
                if let Some(err) = msg.get("error") {
                    return Some(link_error(err["message"].as_str().unwrap_or("link error")));
                }
                let result = &msg["result"];
                let ok = result["isError"] != json!(true);
                let text = result["content"][0]["text"]
                    .as_str()
                    .unwrap_or("{}")
                    .to_string();
                return Some(ToolReply { ok, text });
            }
            _ => continue,
        }
    }
}

/// 한 줄 출력과 종료 코드. TS: `{ ...out, merged: out.merged === true, exit }`(키 순서까지 같다).
pub fn render(reply: &ToolReply) -> (String, i32) {
    let mut out: Map<String, Value> = match serde_json::from_str::<Value>(&reply.text) {
        Ok(Value::Object(m)) => m,
        // JS 의 `typeof [] === 'object'` 라 배열도 펼쳐진다: `{...[a,b]}` → `{"0":a,"1":b}`.
        Ok(Value::Array(a)) => a
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        Ok(_) => Map::new(),
        Err(_) => {
            let mut m = Map::new();
            m.insert("raw".into(), json!(reply.text));
            m
        }
    };
    let merged = out.get("merged") == Some(&json!(true));
    let exit = if reply.ok { 0 } else { 1 };
    out.insert("merged".into(), json!(merged));
    out.insert("exit".into(), json!(exit));
    (Value::Object(out).to_string(), exit)
}

/// `mergeMain` 전체: (출력 한 줄, 종료 코드).
pub fn merge_main(argv: &[String], link: Option<LinkEnv>, timeout: Duration) -> (String, i32) {
    let parsed = match parse_merge_args(argv) {
        Ok(p) => p,
        Err(message) => {
            return (json!({ "error": { "code": "bad_request", "message": message }, "merged": false, "exit": 2 }).to_string(), 2);
        }
    };
    let Some(link) = link else {
        let message = format!(
            "{ENV_SOCKET}·{ENV_RUNNER_ID}·{ENV_SECRET}·{ENV_CAUSE} are required — the wrapper only runs inside a runner-launched mention turn"
        );
        return (json!({ "error": { "code": "not_in_turn", "message": message }, "merged": false, "exit": 2 }).to_string(), 2);
    };
    let args = json!({ "repo": parsed.repo, "number": parsed.number, "headSha": parsed.head_sha });
    render(&call_operator_tool(&link, MERGE_TOOL, args, timeout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    const SHA: &str = "53e53ae5d9f3b6fb2712d6281f0ec31e66f572f1";

    #[test]
    fn parses_good_args_and_lowercases_repo() {
        let a = parse_merge_args(&v(&["IzaGood/HarkRoom", "1842", "--head", SHA])).unwrap();
        assert_eq!(
            a,
            MergeArgs {
                repo: "izagood/harkroom".into(),
                number: 1842,
                head_sha: SHA.into()
            }
        );
    }

    #[test]
    fn rejects_like_ts() {
        let usage = "사용법: harkroom-operator merge <owner/name> <PR 번호> --head <40자 sha>";
        assert_eq!(parse_merge_args(&v(&["a/b"])).unwrap_err(), usage);
        assert_eq!(
            parse_merge_args(&v(&["ab", "1"])).unwrap_err(),
            "저장소 이름이 아니다: ab"
        );
        assert_eq!(
            parse_merge_args(&v(&["a/b", "01"])).unwrap_err(),
            "PR 번호는 양의 정수 하나다: 01"
        );
        assert_eq!(
            parse_merge_args(&v(&["a/b", "1", "--admin"])).unwrap_err(),
            "받지 않는 인자: --admin — 래퍼는 --head 만 받는다(--admin·--auto·-R·--approval 없음)"
        );
        assert_eq!(
            parse_merge_args(&v(&["a/b", "1", "--head", SHA, "--head", SHA])).unwrap_err(),
            "받지 않는 인자: --head — 래퍼는 --head 만 받는다(--admin·--auto·-R·--approval 없음)"
        );
        assert_eq!(
            parse_merge_args(&v(&["a/b", "1", "--head", "ABC"])).unwrap_err(),
            "--head <40자 hex sha> 가 필요하다"
        );
        assert_eq!(
            parse_merge_args(&v(&["a/b", "1"])).unwrap_err(),
            "--head <40자 hex sha> 가 필요하다"
        );
    }

    #[test]
    fn render_matches_ts_spread() {
        let r = |ok, t: &str| render(&ToolReply { ok, text: t.into() });
        assert_eq!(
            r(true, r#"{"merged":true,"exit":9,"pr":1}"#),
            (r#"{"merged":true,"exit":0,"pr":1}"#.into(), 0)
        );
        assert_eq!(
            r(false, r#"{"error":{"code":"not_granted"}}"#),
            (
                r#"{"error":{"code":"not_granted"},"merged":false,"exit":1}"#.into(),
                1
            )
        );
        assert_eq!(
            r(true, "not json"),
            (r#"{"raw":"not json","merged":false,"exit":0}"#.into(), 0)
        );
        assert_eq!(r(true, "null"), (r#"{"merged":false,"exit":0}"#.into(), 0));
        assert_eq!(
            r(true, r#"["a",1]"#),
            (r#"{"0":"a","1":1,"merged":false,"exit":0}"#.into(), 0)
        );
        assert_eq!(
            r(true, r#"{"merged":"yes"}"#),
            (r#"{"merged":false,"exit":0}"#.into(), 0)
        );
    }

    #[test]
    fn link_env_needs_turn_key_or_secret_and_cause() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(a, _)| *a == k)
                    .map(|(_, b)| b.to_string())
            }
        };
        assert!(
            LinkEnv::from_env(env(&[(ENV_SOCKET, "/s"), (ENV_RUNNER_ID, "r")]), None).is_none()
        );
        assert!(
            LinkEnv::from_env(
                env(&[(ENV_SOCKET, "/s"), (ENV_RUNNER_ID, "r"), (ENV_SECRET, "x")]),
                None
            )
            .is_none()
        );
        assert!(
            LinkEnv::from_env(
                env(&[
                    (ENV_SOCKET, "/s"),
                    (ENV_RUNNER_ID, "r"),
                    (ENV_SECRET, "x"),
                    (ENV_CAUSE, "c")
                ]),
                None
            )
            .is_some()
        );
        assert!(
            LinkEnv::from_env(
                env(&[(ENV_SOCKET, "/s"), (ENV_RUNNER_ID, "r"), (ENV_TURN_KEY, "")]),
                None
            )
            .is_none()
        );
        assert!(
            LinkEnv::from_env(
                env(&[
                    (ENV_SOCKET, "/s"),
                    (ENV_RUNNER_ID, "r"),
                    (ENV_TURN_KEY, "k")
                ]),
                None
            )
            .is_some()
        );
    }

    /// 진짜 링크 서버와 진짜 소켓 — 러너 하나에 턴 여럿이 도는 기기.
    #[cfg(unix)]
    mod busy_operator {
        use super::*;
        use crate::runner_link::{
            BRIDGE_SOCKETS_PER_TURN, RunnerLinkHandler, RunnerLinkServer, SHORT_SOCKETS_PER_TURN,
        };
        use crate::socket::{Decoded, NdjsonDecoder};
        use crate::turn_keys::{TURN_KEYS_PATH, TurnKeyLedger};
        use harkroom_os::ipc::{Listener, Stream, connect_operator};
        use harkroom_proto::p1::{RunnerLinkRequest, RunnerLinkResponse};
        use std::io::Read;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct Operator {
            calls: AtomicUsize,
        }
        impl RunnerLinkHandler for Operator {
            fn on_frame(&self, _: &str, _: &str, _: Value) {}
            fn on_request(
                &self,
                _: &str,
                _: &str,
                req: RunnerLinkRequest,
                _: RunnerLinkKind,
            ) -> Option<RunnerLinkResponse> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let RunnerLinkRequest::McpRequest { id, .. } = req else {
                    return None;
                };
                Some(
                    serde_json::from_value(json!({ "type": "mcp.response", "id": id, "messages": [
                        { "jsonrpc": "2.0", "id": 1, "result": { "content": [{ "type": "text", "text": "{\"ok\":true}" }] } }
                    ] }))
                    .unwrap(),
                )
            }
            fn log(&self, _: &str) {}
        }

        struct Device {
            operator: Arc<Operator>,
            path: String,
        }

        fn key(scope: char, turn: usize) -> String {
            format!("{scope}{turn:063x}")
        }

        /// 러너 `r1` 하나에 턴 `turns` 개를 맡긴 오퍼레이터.
        fn device(name: &str, turns: usize) -> Device {
            let path = std::env::temp_dir().join(format!("hk-busy-{}-{name}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let ledger = Arc::new(Mutex::new(TurnKeyLedger::new(|| 0, |_| {})));
            for t in 0..turns {
                let req = RunnerLinkRequest::HttpForward {
                    id: "d".into(),
                    method: "POST".into(),
                    path: TURN_KEYS_PATH.into(),
                    body: Some(
                        json!({ "turnId": format!("t{t}"), "keys": { "bridge": key('b', t), "shell": key('c', t) } })
                            .to_string(),
                    ),
                    body_base64: None,
                    content_type: None,
                };
                ledger
                    .lock()
                    .unwrap()
                    .maybe_handle("r1", &req, RunnerLinkKind::Relay);
            }
            let operator = Arc::new(Operator::default());
            let srv = RunnerLinkServer::new(
                Arc::clone(&operator) as Arc<dyn RunnerLinkHandler>,
                Some(ledger),
            );
            srv.expect("r1", "a1", "sec");
            let listener = Listener::bind(&path).unwrap();
            std::thread::spawn(move || {
                for conn in listener.incoming() {
                    let mut conn = conn.unwrap();
                    let srv = Arc::clone(&srv);
                    std::thread::spawn(move || {
                        let mut d = NdjsonDecoder::default();
                        let mut buf = [0u8; 4096];
                        let mut lines: Vec<Value> = Vec::new();
                        while lines.is_empty() {
                            let n = conn.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            lines = d
                                .push(&buf[..n])
                                .into_iter()
                                .filter_map(|l| match l {
                                    Decoded::Ok(v) => Some(v),
                                    Decoded::Err(_) => None,
                                })
                                .collect();
                        }
                        let hello = lines.remove(0);
                        srv.serve(conn, &hello, lines, d.take_buffered(), || {});
                    });
                }
            });
            Device {
                operator,
                path: path.to_string_lossy().into_owned(),
            }
        }

        impl Device {
            fn link(&self, turn: usize) -> LinkEnv {
                LinkEnv {
                    socket_path: self.path.clone(),
                    runner_id: "r1".into(),
                    secret: None,
                    turn_key: Some(key('c', turn)),
                    cause: None,
                    cwd: None,
                }
            }

            /// 붙어서 계속 쥐는 소켓. 요청 하나의 답까지 받아 자리를 잡은 것을 확인한다.
            fn hold(&self, kind: &str, auth: (&str, String)) -> Stream {
                let mut s = connect_operator(&self.path).unwrap();
                let mut hello = json!({ "type": "hello", "version": RUNNER_LINK_PROTOCOL_VERSION, "role": "runner", "runnerId": "r1", "kind": kind });
                hello[auth.0] = json!(auth.1);
                let req = json!({ "type": "mcp.request", "id": "h", "payload": {} });
                writeln!(s, "{hello}\n{req}").unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                assert!(line.contains("mcp.response"), "{kind}: {line}");
                s
            }

            fn fill_short(&self, turn: usize) -> Vec<Stream> {
                (0..SHORT_SOCKETS_PER_TURN)
                    .map(|_| self.hold("hook", ("turnKey", key('c', turn))))
                    .collect()
            }

            fn push(&self, turn: usize, busy_grace: Duration) -> ToolReply {
                call_with_busy_grace(
                    &self.link(turn),
                    "git.credential",
                    json!({}),
                    Duration::from_secs(5),
                    RunnerLinkKind::Wrapper,
                    busy_grace,
                )
            }

            fn calls(&self) -> usize {
                self.operator.calls.load(Ordering::SeqCst)
            }
        }

        #[test]
        fn push_gets_through_while_one_runner_runs_many_turns() {
            let d = device("many", 12);
            let _relay = d.hold("relay", ("secret", "sec".into()));
            let _bridges: Vec<_> = (0..12)
                .map(|t| d.hold("bridge", ("turnKey", key('b', t))))
                .collect();
            for t in 0..12 {
                let r = d.push(t, Duration::ZERO);
                assert!(r.ok, "턴 {t}: {}", r.text);
            }
            // 한 턴의 하네스 연결이 다 차도 그 턴의 push 는 된다.
            let _more: Vec<_> = (1..BRIDGE_SOCKETS_PER_TURN)
                .map(|_| d.hold("bridge", ("turnKey", key('b', 0))))
                .collect();
            assert!(d.push(0, Duration::ZERO).ok);
        }

        #[test]
        fn a_full_operator_says_so_and_never_runs_the_request() {
            let d = device("full", 2);
            let _held = d.fill_short(0);
            let before = d.calls();
            let r = d.push(0, Duration::from_millis(500));
            assert!(!r.ok);
            let body: Value = serde_json::from_str(&r.text).unwrap();
            assert_eq!(
                body,
                json!({ "error": { "code": "too_many_sockets", "message": LINK_BUSY_MESSAGE } })
            );
            assert_eq!(d.calls(), before, "거절된 요청은 처리되지 않는다");
            assert!(d.push(1, Duration::ZERO).ok, "다른 턴은 된다");
        }

        #[test]
        fn a_refused_push_is_retried_and_runs_once_when_a_socket_frees_up() {
            let d = device("retry", 1);
            let mut held = d.fill_short(0);
            let before = d.calls();
            let one = held.pop().unwrap();
            let free = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                let _ = one.shutdown(std::net::Shutdown::Both);
            });
            let r = d.push(0, Duration::from_secs(10));
            free.join().unwrap();
            assert!(r.ok, "{}", r.text);
            assert_eq!(d.calls(), before + 1);
        }

        /// 요청이 넘어간 뒤의 끊김은 처리됐는지 모른다 — 다시 보내지 않는다.
        #[test]
        fn a_link_cut_after_sending_is_not_retried() {
            let path = std::env::temp_dir().join(format!("hk-busy-{}-cut", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let listener = Listener::bind(&path).unwrap();
            let seen = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&seen);
            std::thread::spawn(move || {
                for conn in listener.incoming() {
                    count.fetch_add(1, Ordering::SeqCst);
                    let mut r = BufReader::new(conn.unwrap());
                    let mut line = String::new();
                    let _ = r.read_line(&mut line);
                    let _ = r.read_line(&mut line);
                }
            });
            let d = Device {
                operator: Arc::default(),
                path: path.to_string_lossy().into_owned(),
            };
            let r = d.push(0, Duration::from_secs(2));
            assert!(r.text.contains("link_error") && r.text.contains(LINK_CLOSED_MESSAGE));
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(seen.load(Ordering::SeqCst), 1);
        }
    }
}
