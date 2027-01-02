//! 전달 — 러너가 서버에 하던 말을 오퍼레이터가 대신 한다. TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/forward.ts` 이식(s21b-2).
//!
//! **인증만 바꾼다.** `authorization` 을 오퍼레이터 토큰으로, `x-harkroom-agent` 를 `expect` 장부의 에이전트 id 로.
//! 본문은 열지 않는다. 러너가 보낸 머리는 옮기지 않는다 — 머리는 전부 여기서 새로 짓는다.
//!
//! MCP 는 Streamable HTTP 라 요청 하나가 POST 하나다. 답은 JSON 한 개·SSE 스트림·202 빈 본문 셋 중 하나이고,
//! 셋을 전부 JSON-RPC 메시지 **목록**으로 편다.
//!
//! TS 와 다른 점: `http.forward` 는 **러너 코어 소켓(relay)** 에서 온 것만, **허용 목록**([`REST_ALLOW`])에 있는
//! (메서드, 경로) 만 넘긴다. 경로는 쿼리 앞까지 정확히 일치해야 한다. TS 는 「베이스 아래 경로」만 보아 오퍼레이터
//! 토큰으로 서버의 어떤 REST 든 부를 수 있었다(s21b-2 security 후속). 목록은 러너가 실제로 부르는 것뿐이고,
//! `tests` 의 회귀 시험이 러너 소스(`harkroom-runner` 의 `rest.rs`)에서 다시 뽑아 비교한다.

use std::time::Duration;

use base64::Engine;
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};

/// TS `CAUSE_HEADER`.
pub const CAUSE_HEADER: &str = "x-harkroom-cause";
/// TS `TURN_ID_HEADER`.
pub const TURN_ID_HEADER: &str = "x-harkroom-turn-id";
/// TS `COMMAND_FILES_HEADER`.
pub const COMMAND_FILES_HEADER: &str = "x-harkroom-command-files";
pub const AGENT_HEADER: &str = "x-harkroom-agent";

/// 러너 코어가 `http.forward` 로 부르는 (메서드, 경로) 중 **서버로 넘기는 것**. 출처: `crates/harkroom-runner/src/rest.rs` —
/// 러너가 부르는 것에서 [`LOCAL_ONLY`] 를 뺀 나머지다. 오퍼레이터 자체 전달(turnApi·turnCommand·turnPrStatus·turnPeek·
/// prWatchPoller)은 러너 링크를 거치지 않으므로 여기 없다.
pub const REST_ALLOW: &[(&str, &str)] = &[
    ("GET", "/agent/config"),
    ("GET", "/agent/thread-model"),
    ("GET", "/agent/api-grants"),
    ("GET", "/agent/secret-create"),
    ("GET", "/agent/merge-grants"),
    ("GET", "/agent/tool-allows"),
    ("GET", "/accounts"),
    ("GET", "/skills"),
    ("POST", "/agent/activity"),
    ("POST", "/skills/usage"),
    ("POST", "/agent/turn-leases"),
    ("POST", "/agent/model-rejects"),
    ("POST", "/agent/thread-claims"),
    ("POST", "/agent/thread-claims/release"),
];

/// 러너가 부르지만 **오퍼레이터가 가로채 답하는** 길(op-lane, security 67974 b). 러너 요청을 서버로 그대로 넘기지 않는다 —
/// 로컬 처리기가 비켜 가도(설정·배선 빠짐) [`rest_allowed`] 에서 `not_allowed` 로 닫힌다.
pub const LOCAL_ONLY: &[(&str, &str)] = &[
    ("POST", "/agent/cleanup-report"),
    ("POST", "/agent/turn-slots"),
    ("POST", crate::provider_lane_mount::MODEL_UNREACHABLE_PATH),
    ("POST", crate::provider_lane_mount::LOGIN_MISSING_PATH),
    ("POST", "/agent/turn-slots/release"),
    ("POST", "/agent/provider-lane/mount"),
    ("POST", "/agent/turn-mcp"),
    ("POST", crate::turn_leases::STATE_PATH),
    ("POST", "/agent/turn-keys"),
    ("POST", "/agent/turn-keys/end"),
    ("POST", "/agent/turn-pool"),
    ("POST", "/agent/exec-combo/credential/limit"),
];

/// 전달 대상. `agent_id` 는 `expect` 장부 값이다 — 러너의 주장이 아니다.
#[derive(Clone)]
pub struct ForwardTarget {
    pub base_url: String,
    pub token: String,
    pub agent_id: String,
}

impl std::fmt::Debug for ForwardTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForwardTarget")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .field("agent_id", &self.agent_id)
            .finish()
    }
}

/// HTTP 한 번의 답.
pub struct HttpReply {
    pub status: u16,
    pub content_type: String,
    pub body: String,
}

impl std::fmt::Debug for HttpReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpReply")
            .field("status", &self.status)
            .field("content_type", &self.content_type)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// HTTP 를 내는 쪽. 시험은 가짜를 준다. Err 는 연결 자체의 실패다(status 0).
pub trait Transport: Send + Sync {
    fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<HttpReply, String>;
}

/// 연결 하나의 입력·출력 버퍼 크기. ureq 기본값은 각각 128KB 인데, 롱폴(`inbox.poll`)이 러너마다 하나씩 걸려 있어
/// 연결 수만큼 그대로 상주한다. 본문은 이 크기와 상관없이 조각으로 오간다 — 버퍼에 통째로 들어가야 하는 것은 헤더뿐이다.
/// 입력은 ureq 의 응답 헤더 상한(64KB)에 맞춰 받는 헤더의 한도를 그대로 두고, 출력은 오퍼레이터가 짓는 요청 헤더
/// (토큰·세션 id 몇 줄)가 넉넉히 들어가는 크기로 둔다.
const FORWARD_INPUT_BUFFER_BYTES: usize = 64 * 1024;
const FORWARD_OUTPUT_BUFFER_BYTES: usize = 16 * 1024;

/// ureq 판. MCP 롱폴(`inbox.poll` 25초)을 넘기도록 넉넉히 둔다.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self {
            agent: ureq::Agent::new_with_config(
                ureq::Agent::config_builder()
                    .http_status_as_error(false)
                    .timeout_global(Some(Duration::from_secs(120)))
                    .input_buffer_size(FORWARD_INPUT_BUFFER_BYTES)
                    .output_buffer_size(FORWARD_OUTPUT_BUFFER_BYTES)
                    .build(),
            ),
        }
    }
}

impl UreqTransport {
    /// 다른 설정의 ureq 판(기본 판은 그대로다). 등록 claim 처럼 리다이렉트를 따라가면 안 되는 길이 쓴다.
    pub fn from_agent(agent: ureq::Agent) -> Self {
        Self { agent }
    }
}

impl Transport for UreqTransport {
    fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<HttpReply, String> {
        let m = ureq::http::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let mut b = ureq::http::Request::builder().method(m).uri(url);
        for (k, v) in headers {
            b = b.header(k.as_str(), v.as_str());
        }
        let req = b
            .body(body.unwrap_or_default())
            .map_err(|e| e.to_string())?;
        let mut res = self.agent.run(req).map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let content_type = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = res
            .body_mut()
            .with_config()
            .limit(crate::runner_link::RUNNER_LINK_MAX_LINE_BYTES as u64)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        Ok(HttpReply {
            status,
            content_type,
            body,
        })
    }
}

/// SSE 본문에서 `data:` 줄들을 JSON 으로 편다. 파싱 안 되는 이벤트는 버린다 — 지어내지 않는다(TS `parseSseMessages`).
pub fn parse_sse_messages(text: &str) -> Vec<Value> {
    let norm = text.replace("\r\n", "\n");
    let mut out = Vec::new();
    for block in norm.split("\n\n") {
        let data: Vec<&str> = block
            .split('\n')
            .filter_map(|l| l.strip_prefix("data:"))
            .map(str::trim_start)
            .collect();
        if data.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&data.join("\n")) {
            out.push(v);
        }
    }
    out
}

/// 경로(쿼리 앞)·메서드가 허용 목록에 있나. 상위 이동·절대 URL·`//` 은 목록에 있을 수 없으니 함께 막힌다.
pub fn rest_allowed(method: &str, path: &str) -> bool {
    let bare = path.split(['?', '#']).next().unwrap_or("");
    REST_ALLOW.iter().any(|(m, p)| *m == method && *p == bare)
        && !path.contains("..")
        && !path.contains('#')
}

/// 링크에서 들어온 요청의 「오퍼레이터만 채우는 칸」을 지운다(TS `turnCommand.stripLinkOnlyFields`).
/// `commandFiles` 는 오퍼레이터가 잰 값만 서버에 간다 — 브릿지가 어떤 처리보다 먼저 부르고, 재기는 `turn_command` 가 한다.
pub fn strip_link_only_fields(req: RunnerLinkRequest) -> RunnerLinkRequest {
    match req {
        RunnerLinkRequest::McpRequest {
            id,
            payload,
            cause,
            cwd,
            turn_id,
            ..
        } => RunnerLinkRequest::McpRequest {
            id,
            payload,
            cause,
            cwd,
            turn_id,
            command_files: None,
        },
        other => other,
    }
}

fn base_headers(t: &ForwardTarget) -> Vec<(String, String)> {
    vec![
        ("authorization".into(), format!("Bearer {}", t.token)),
        (AGENT_HEADER.into(), t.agent_id.clone()),
    ]
}

/// 머리값으로 못 쓰는 글자(제어 문자)가 있으면 그 머리는 싣지 않는다 — 머리 주입을 막는다.
fn header_safe(v: &str) -> bool {
    !v.is_empty() && v.len() <= 4096 && v.bytes().all(|b| b == b'\t' || (0x20..0x7f).contains(&b))
}

/// 요청 하나를 서버로. `kind` 는 그 요청이 들어온 소켓의 종류다 — `http.forward` 는 relay 에서 온 것만 넘긴다.
pub fn forward(
    tr: &dyn Transport,
    target: &ForwardTarget,
    req: RunnerLinkRequest,
    kind: RunnerLinkKind,
) -> RunnerLinkResponse {
    let base = target.base_url.trim_end_matches('/');
    match req {
        RunnerLinkRequest::McpRequest {
            id,
            payload,
            cause,
            turn_id,
            command_files,
            ..
        } => {
            let mut h = base_headers(target);
            for (name, v) in [
                (CAUSE_HEADER, cause),
                (TURN_ID_HEADER, turn_id),
                (COMMAND_FILES_HEADER, command_files),
            ] {
                if let Some(v) = v.filter(|v| header_safe(v)) {
                    h.push((name.into(), v));
                }
            }
            h.push(("content-type".into(), "application/json".into()));
            h.push((
                "accept".into(),
                "application/json, text/event-stream".into(),
            ));
            let body = serde_json::to_vec(&payload).unwrap_or_default();
            let res = match tr.send("POST", &format!("{base}/mcp"), &h, Some(body)) {
                Ok(r) => r,
                Err(message) => {
                    return RunnerLinkResponse::McpError {
                        id,
                        status: 0,
                        message,
                    };
                }
            };
            if !(200..300).contains(&res.status) {
                let message = if res.body.is_empty() {
                    format!("HTTP {}", res.status)
                } else {
                    res.body
                };
                return RunnerLinkResponse::McpError {
                    id,
                    status: res.status,
                    message,
                };
            }
            if res.status == 202 || res.status == 204 {
                return RunnerLinkResponse::McpResponse {
                    id,
                    messages: vec![],
                };
            }
            if res.content_type.contains("text/event-stream") {
                return RunnerLinkResponse::McpResponse {
                    id,
                    messages: parse_sse_messages(&res.body),
                };
            }
            if res.body.trim().is_empty() {
                return RunnerLinkResponse::McpResponse {
                    id,
                    messages: vec![],
                };
            }
            match serde_json::from_str::<Value>(&res.body) {
                Ok(Value::Array(a)) => RunnerLinkResponse::McpResponse { id, messages: a },
                Ok(v) => RunnerLinkResponse::McpResponse {
                    id,
                    messages: vec![v],
                },
                Err(_) => RunnerLinkResponse::McpError {
                    id,
                    status: res.status,
                    message: "MCP 응답을 JSON 으로 읽지 못했다".into(),
                },
            }
        }
        RunnerLinkRequest::HttpForward {
            id,
            method,
            path,
            body,
            body_base64,
            content_type,
        } => {
            if kind != RunnerLinkKind::Relay {
                return bad(
                    id,
                    403,
                    "not_allowed",
                    "REST 전달은 러너 코어 소켓에서만 받는다",
                );
            }
            if !rest_allowed(&method, &path) {
                return bad(id, 403, "not_allowed", "허용 목록에 없는 경로다");
            }
            let mut h = base_headers(target);
            if let Some(ct) = content_type.filter(|v| header_safe(v)) {
                h.push(("content-type".into(), ct));
            }
            let payload = match (body_base64, body) {
                (Some(b64), _) => match base64::engine::general_purpose::STANDARD.decode(b64) {
                    Ok(b) => Some(b),
                    Err(_) => return bad(id, 400, "bad_body", "bodyBase64 를 읽지 못했다"),
                },
                (None, Some(s)) => Some(s.into_bytes()),
                (None, None) => None,
            };
            match tr.send(&method, &format!("{base}{path}"), &h, payload) {
                Ok(r) => RunnerLinkResponse::HttpResponse {
                    id,
                    status: r.status,
                    body: r.body,
                },
                Err(e) => RunnerLinkResponse::HttpResponse {
                    id,
                    status: 0,
                    body: e,
                },
            }
        }
    }
}

fn bad(id: String, status: u16, code: &str, message: &str) -> RunnerLinkResponse {
    RunnerLinkResponse::HttpResponse {
        id,
        status,
        body: json!({ "error": { "code": code, "message": message } }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Call = (String, String, Vec<(String, String)>, Option<Vec<u8>>);
    type Canned = Result<(u16, String, String), String>;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<Call>>,
        reply: Mutex<Option<Canned>>,
    }

    impl Fake {
        fn replying(status: u16, ct: &str, body: &str) -> Self {
            let f = Fake::default();
            *f.reply.lock().unwrap() = Some(Ok((status, ct.into(), body.into())));
            f
        }
    }

    impl Transport for Fake {
        fn send(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            body: Option<Vec<u8>>,
        ) -> Result<HttpReply, String> {
            self.calls
                .lock()
                .unwrap()
                .push((method.into(), url.into(), headers.to_vec(), body));
            match self.reply.lock().unwrap().clone().expect("reply") {
                Ok((status, content_type, body)) => Ok(HttpReply {
                    status,
                    content_type,
                    body,
                }),
                Err(e) => Err(e),
            }
        }
    }

    fn target() -> ForwardTarget {
        ForwardTarget {
            base_url: "https://srv.example/api/".into(),
            token: "op-token".into(),
            agent_id: "agent-1".into(),
        }
    }

    fn mcp(cause: Option<&str>, files: Option<&str>) -> RunnerLinkRequest {
        RunnerLinkRequest::McpRequest {
            id: "r1".into(),
            payload: json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            cause: cause.map(str::to_string),
            cwd: Some("/w".into()),
            turn_id: Some("t1".into()),
            command_files: files.map(str::to_string),
        }
    }

    fn rest(method: &str, path: &str) -> RunnerLinkRequest {
        RunnerLinkRequest::HttpForward {
            id: "h1".into(),
            method: method.into(),
            path: path.into(),
            body: Some("{}".into()),
            body_base64: None,
            content_type: Some("application/json".into()),
        }
    }

    fn header<'a>(h: &'a [(String, String)], k: &str) -> Option<&'a str> {
        h.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn mcp_json_reply_becomes_one_message_with_rewritten_auth() {
        let f = Fake::replying(
            200,
            "application/json",
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        );
        let r = forward(&f, &target(), mcp(Some("c1"), None), RunnerLinkKind::Bridge);
        assert_eq!(
            r,
            RunnerLinkResponse::McpResponse {
                id: "r1".into(),
                messages: vec![json!({"jsonrpc":"2.0","id":1,"result":{}})]
            }
        );
        let calls = f.calls.lock().unwrap();
        let (m, url, h, _) = &calls[0];
        assert_eq!(
            (m.as_str(), url.as_str()),
            ("POST", "https://srv.example/api/mcp")
        );
        assert_eq!(header(h, "authorization"), Some("Bearer op-token"));
        assert_eq!(header(h, AGENT_HEADER), Some("agent-1"));
        assert_eq!(header(h, CAUSE_HEADER), Some("c1"));
        assert_eq!(header(h, TURN_ID_HEADER), Some("t1"));
        assert_eq!(header(h, COMMAND_FILES_HEADER), None);
    }

    #[test]
    fn mcp_sse_and_202_and_errors() {
        let sse = "event: message\ndata: {\"id\":1}\n\ndata: broken\n\r\ndata: {\"id\":2}\n\n";
        let f = Fake::replying(200, "text/event-stream", sse);
        let r = forward(&f, &target(), mcp(None, None), RunnerLinkKind::Relay);
        assert_eq!(
            r,
            RunnerLinkResponse::McpResponse {
                id: "r1".into(),
                messages: vec![json!({"id":1}), json!({"id":2})]
            }
        );
        let f = Fake::replying(202, "", "");
        assert_eq!(
            forward(&f, &target(), mcp(None, None), RunnerLinkKind::Relay),
            RunnerLinkResponse::McpResponse {
                id: "r1".into(),
                messages: vec![]
            }
        );
        let f = Fake::replying(401, "text/plain", "nope");
        assert_eq!(
            forward(&f, &target(), mcp(None, None), RunnerLinkKind::Relay),
            RunnerLinkResponse::McpError {
                id: "r1".into(),
                status: 401,
                message: "nope".into()
            }
        );
        let f = Fake::default();
        *f.reply.lock().unwrap() = Some(Err("refused".into()));
        assert_eq!(
            forward(&f, &target(), mcp(None, None), RunnerLinkKind::Relay),
            RunnerLinkResponse::McpError {
                id: "r1".into(),
                status: 0,
                message: "refused".into()
            }
        );
        let f = Fake::replying(200, "application/json", "[{\"a\":1},{\"b\":2}]");
        match forward(&f, &target(), mcp(None, None), RunnerLinkKind::Relay) {
            RunnerLinkResponse::McpResponse { messages, .. } => assert_eq!(messages.len(), 2),
            other => panic!("{other:?}"),
        }
        let f = Fake::replying(200, "application/json", "not json");
        assert!(matches!(
            forward(&f, &target(), mcp(None, None), RunnerLinkKind::Relay),
            RunnerLinkResponse::McpError { status: 200, .. }
        ));
    }

    #[test]
    fn header_injection_values_are_dropped() {
        let f = Fake::replying(202, "", "");
        forward(
            &f,
            &target(),
            mcp(Some("c\r\nx-evil: 1"), None),
            RunnerLinkKind::Relay,
        );
        let calls = f.calls.lock().unwrap();
        assert_eq!(header(&calls[0].2, CAUSE_HEADER), None);
    }

    #[test]
    fn strip_link_only_fields_clears_command_files() {
        let r = strip_link_only_fields(mcp(None, Some("sha")));
        let f = Fake::replying(202, "", "");
        forward(&f, &target(), r, RunnerLinkKind::Relay);
        assert_eq!(
            header(&f.calls.lock().unwrap()[0].2, COMMAND_FILES_HEADER),
            None
        );
    }

    #[test]
    fn rest_forward_only_allowlisted_from_relay() {
        let f = Fake::replying(200, "application/json", "{\"ok\":true}");
        let r = forward(
            &f,
            &target(),
            rest("GET", "/agent/tool-allows?channelId=c"),
            RunnerLinkKind::Relay,
        );
        assert_eq!(
            r,
            RunnerLinkResponse::HttpResponse {
                id: "h1".into(),
                status: 200,
                body: "{\"ok\":true}".into()
            }
        );
        {
            let calls = f.calls.lock().unwrap();
            assert_eq!(
                calls[0].1,
                "https://srv.example/api/agent/tool-allows?channelId=c"
            );
            assert_eq!(
                header(&calls[0].2, "authorization"),
                Some("Bearer op-token")
            );
            assert_eq!(
                header(&calls[0].2, "content-type"),
                Some("application/json")
            );
        }
        for (kind, m, p) in [
            (RunnerLinkKind::Bridge, "GET", "/agent/config"),
            (RunnerLinkKind::Hook, "GET", "/agent/config"),
            (RunnerLinkKind::Wrapper, "GET", "/agent/config"),
            (RunnerLinkKind::Relay, "POST", "/agent/config"),
            (RunnerLinkKind::Relay, "GET", "/agent/config/x"),
            (RunnerLinkKind::Relay, "GET", "/agent/../admin"),
            (RunnerLinkKind::Relay, "GET", "//evil.example/agent/config"),
            (
                RunnerLinkKind::Relay,
                "GET",
                "https://evil.example/agent/config",
            ),
            (RunnerLinkKind::Relay, "DELETE", "/accounts"),
            (RunnerLinkKind::Relay, "GET", "/agent/config#x"),
            (RunnerLinkKind::Relay, "GET", "/agent/api-checks"),
            (RunnerLinkKind::Relay, "get", "/agent/config"),
        ] {
            let before = f.calls.lock().unwrap().len();
            let r = forward(&f, &target(), rest(m, p), kind);
            assert!(
                matches!(r, RunnerLinkResponse::HttpResponse { status: 403, .. }),
                "{kind:?} {m} {p}"
            );
            assert_eq!(
                f.calls.lock().unwrap().len(),
                before,
                "{m} {p} 는 나가면 안 된다"
            );
        }
    }

    #[test]
    fn rest_body_base64() {
        let f = Fake::replying(200, "", "");
        let req = RunnerLinkRequest::HttpForward {
            id: "h".into(),
            method: "POST".into(),
            path: "/skills/usage".into(),
            body: Some("ignored".into()),
            body_base64: Some("aGk=".into()),
            content_type: None,
        };
        forward(&f, &target(), req, RunnerLinkKind::Relay);
        assert_eq!(f.calls.lock().unwrap()[0].3.as_deref(), Some(&b"hi"[..]));
    }

    /// 모델 목록을 알리는 길은 오퍼레이터만 부른다 — 러너가 가짜 목록을 올리지 못한다.
    #[test]
    fn the_model_list_report_is_not_open_to_runners() {
        for m in ["GET", "POST", "PUT"] {
            assert!(!rest_allowed(m, crate::key_models::REPORT_PATH));
            assert!(!rest_allowed(m, "/exec/keys/k1/models"));
        }
    }

    /// 로컬 전용 길은 처리기가 비켜 가도 서버로 넘어가지 않는다(security 67974 b).
    #[test]
    fn local_only_paths_never_forward() {
        let f = Fake::replying(200, "", "{}");
        for (m, p) in LOCAL_ONLY {
            assert!(!rest_allowed(m, p), "{m} {p}");
            let req = RunnerLinkRequest::HttpForward {
                id: "h".into(),
                method: (*m).into(),
                path: (*p).into(),
                body: Some("{}".into()),
                body_base64: None,
                content_type: None,
            };
            let r = forward(&f, &target(), req, RunnerLinkKind::Relay);
            assert!(
                matches!(r, RunnerLinkResponse::HttpResponse { status: 403, .. }),
                "{m} {p}"
            );
        }
        assert!(f.calls.lock().unwrap().is_empty());
    }

    /// 러너의 `rest.rs` 에서 시험을 뺀 본문.
    fn runner_rest_source() -> &'static str {
        include_str!("../../harkroom-runner/src/rest.rs")
            .split_once("\n#[cfg(test)]\nmod tests {")
            .expect("rest.rs 의 시험 모듈")
            .0
    }

    /// 첫 따옴표 글자열과 그 뒤.
    fn quoted(s: &str) -> Option<(&str, &str)> {
        s.trim_start().strip_prefix('"')?.split_once('"')
    }

    /// `at` 을 품은 함수의 머리부터 `at` 까지.
    fn enclosing_fn(src: &str, at: usize) -> &str {
        &src[src[..at].rfind(" fn ").expect("함수 안의 호출")..at]
    }

    /// `at` 에서 부르는 호출의 경로 인자가 가리키는 경로들(쿼리를 뗀 것). 경로를 인자로 받는 함수면 그 함수를 부르는 자리마다 하나다.
    /// 읽지 못하면 조용히 빼지 않고 실패한다.
    fn paths_of(src: &str, at: usize, arg: &str) -> Vec<String> {
        let near: String = arg.chars().take(80).collect();
        let arg = arg.trim_start();
        let path = if let Some((p, _)) = quoted(arg) {
            Some(p)
        } else if let Some(f) = arg.strip_prefix("&format!(") {
            quoted(f).map(|(p, _)| p)
        } else {
            let name: String = arg
                .trim_start_matches('&')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let scope = enclosing_fn(src, at);
            // 경로를 첫 인자로 받는 함수 — 부르는 자리에서 읽는다.
            if let Some((head, _)) = scope.split_once(&format!("(&self, {name}: &str")) {
                let call = format!(".{}(", head.trim_start_matches(" fn "));
                let found: Vec<String> = src
                    .match_indices(&call)
                    .flat_map(|(i, _)| paths_of(src, i, &src[i + call.len()..]))
                    .collect();
                assert!(!found.is_empty(), "부르는 자리를 찾지 못했다: {call}");
                return found;
            }
            // 상수, 또는 같은 함수에서 `format!` 으로 지은 변수.
            src.split_once(&format!("const {name}: &str = "))
                .and_then(|(_, v)| quoted(v))
                .or_else(|| {
                    scope
                        .rsplit_once(&format!("let {name} = format!("))
                        .and_then(|(_, v)| quoted(v))
                })
                .map(|(p, _)| p)
        }
        .unwrap_or_else(|| panic!("경로를 읽지 못했다: {near}"));
        let bare = path.split(['?', '{']).next().unwrap_or("");
        assert!(bare.starts_with('/'), "경로가 아니다: {near}");
        vec![bare.to_string()]
    }

    /// 러너가 `rest(…)`·`forward(…)` 로 부르는 (메서드, 쿼리를 뗀 경로).
    fn runner_rest_calls(src: &str) -> std::collections::BTreeSet<(String, String)> {
        let mut found = std::collections::BTreeSet::new();
        for call in [".rest(", ".forward("] {
            for (at, _) in src.match_indices(call) {
                let args = src[at + call.len()..].trim_start();
                // `rest` 가 받은 인자를 `forward` 로 그대로 넘기는 한 줄.
                if args.starts_with("method, path, body)") {
                    continue;
                }
                let near: String = args.chars().take(80).collect();
                let (method, rest) =
                    quoted(args).unwrap_or_else(|| panic!("메서드를 읽지 못했다: {near}"));
                let arg = rest.trim_start().trim_start_matches(',');
                for path in paths_of(src, at, arg) {
                    found.insert((method.to_string(), path));
                }
            }
        }
        found
    }

    /// 러너 소스에서 `http.forward` 경로를 다시 뽑아 [`REST_ALLOW`]·[`LOCAL_ONLY`] 와 같은지 본다.
    /// 러너가 새 REST 를 부르기 시작하면 여기서 깨진다 — 어느 목록에 더할지 security 와 정한다.
    #[test]
    fn allowlist_matches_runner_sources() {
        let want: std::collections::BTreeSet<(String, String)> = REST_ALLOW
            .iter()
            .chain(LOCAL_ONLY)
            .map(|(m, p)| (m.to_string(), p.to_string()))
            .collect();
        assert_eq!(
            runner_rest_calls(runner_rest_source()),
            want,
            "러너가 부르는 REST 와 허용 목록 + 로컬 전용 목록이 다르다"
        );
        // 두 목록은 겹치지 않는다 — 로컬 전용 길이 허용 목록에 다시 들어가면 서버로 새는 길이 열린다.
        assert!(REST_ALLOW.iter().all(|e| !LOCAL_ONLY.contains(e)));
    }

    /// 러너가 REST 요청을 짓는 자리는 `rest.rs` 하나다 — 다른 파일이 직접 지으면 위 시험이 그 경로를 보지 못한다.
    #[test]
    fn runner_builds_rest_requests_only_in_rest_rs() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if p.is_dir() {
                    walk(&p, out);
                } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                    let src = std::fs::read_to_string(&p).unwrap();
                    let body = src
                        .split_once("\n#[cfg(test)]\nmod tests {")
                        .map_or(src.as_str(), |(b, _)| b);
                    if body.contains("LinkRequest::Http {") || body.contains(".forward(") {
                        out.push(name);
                    }
                }
            }
        }
        let mut files = vec![];
        walk(
            std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../harkroom-runner/src"
            )),
            &mut files,
        );
        files.sort();
        // `link.rs` 는 받은 요청을 선로에 싣는 자리다.
        assert_eq!(files, ["link.rs", "rest.rs"]);
    }
}
