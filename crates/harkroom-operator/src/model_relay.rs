//! 모델 중계(R1a) — API 키 연결 턴에 진짜 키 대신 **임시 열쇠**를 주고, 모델 호출을 이 기기 안의 포트로 받아 진짜 키를 붙여 넘긴다.
//!
//! - **기본은 꺼짐.** 오퍼레이터 환경 값 [`ENV_SWITCH`] 가 `1` 일 때만 [`start_process_if_enabled`] 가 포트를 연다. 꺼져 있으면
//!   [`process`] 는 `None` 이고 마운트 길은 지금과 글자 하나 다르지 않다(포트도 없다).
//! - 듣는 곳은 `127.0.0.1` 의 임의 포트 하나. `POST` 의 모델 호출 주소([`ALLOWED`])만 넘기고 나머지는 거절한다.
//! - 진짜 키는 이 프로세스의 메모리에만 있다. 러너가 받는 것은 지금과 같은 꼴(주소 + 값 파일 경로)이고 파일에는 임시 열쇠가 든다.
//! - 임시 열쇠는 임대에 묶인다 — 임대가 끝나거나 만료돼 쓸려 나가면 [`ModelRelay::revoke_lease`] 로 죽고, 오퍼레이터가 다시
//!   뜨면 장부가 메모리뿐이라 전부 죽는다. 끊긴 뒤의 요청은 401 이다.
//! - 로그·오류 글에는 키도 임시 열쇠도 주소도 싣지 않는다(임대 id·상태·수만).
//! - 구독 로그인은 이 길을 지나지 않는다(API 키 줄만).
use base64::Engine;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// 켜는 환경 값 — 오퍼레이터 프로세스에 `HARKROOM_MODEL_RELAY=1`. 그 밖의 값·없음은 꺼짐.
pub const ENV_SWITCH: &str = "HARKROOM_MODEL_RELAY";
/// 임시 열쇠 머리 글자(진짜 키와 눈으로 구분된다).
pub const KEY_PREFIX: &str = "hkr_";
/// 넘기는 모델 호출 주소(위쪽 주소의 경로 뒤에 붙는 부분). 이 밖은 404.
pub const ALLOWED: [&str; 6] = [
    "/v1/messages",
    "/v1/messages/count_tokens",
    "/v1/responses",
    "/v1/chat/completions",
    "/responses",
    "/chat/completions",
];
const HEAD_MAX: usize = 64 * 1024;
const BODY_MAX: usize = 32 * 1024 * 1024;
const SCAN_LINE_MAX: usize = 1024 * 1024;
const CONN_MAX: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(60);

/// 중계가 센 사용량(임대 하나).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

struct Entry {
    lease_id: String,
    /// 위쪽 주소(끝 `/` 없음)와 그 경로 부분.
    upstream: String,
    prefix: String,
    real: Vec<u8>,
    dead: AtomicBool,
    usage: Mutex<Usage>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.real.fill(0);
    }
}

/// 러너에게 줄 값 — 주소와 임시 열쇠.
pub struct Issued {
    pub base_url: String,
    pub key: String,
}

pub struct ModelRelay {
    port: u16,
    /// sha256(임시 열쇠) → 임대. 열쇠 원문은 장부에 두지 않는다.
    keys: Mutex<HashMap<[u8; 32], Arc<Entry>>>,
    conns: AtomicUsize,
    stopped: AtomicBool,
    agent: ureq::Agent,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn digest(key: &[u8]) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, key);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

/// 주소의 경로 부분(`https://h/v1` → `/v1`, 없으면 빈 글자). 끝 `/` 는 뗀다.
fn path_of(base: &str) -> Option<(String, String)> {
    let base = base.trim_end_matches('/');
    let (_, rest) = base.split_once("://")?;
    let prefix = rest.find('/').map(|i| &rest[i..]).unwrap_or("");
    Some((base.to_string(), prefix.to_string()))
}

impl ModelRelay {
    /// 포트를 열고 받는 스레드를 띄운다.
    pub fn start() -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = listener.local_addr()?.port();
        let me = Arc::new(Self {
            port,
            keys: Mutex::new(HashMap::new()),
            conns: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            agent: ureq::Agent::new_with_config(
                ureq::Agent::config_builder()
                    .http_status_as_error(false)
                    .max_redirects(0)
                    .timeout_connect(Some(Duration::from_secs(15)))
                    .timeout_recv_response(Some(Duration::from_secs(600)))
                    .build(),
            ),
        });
        let weak = Arc::downgrade(&me);
        std::thread::Builder::new()
            .name("model-relay".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    let Some(me) = weak.upgrade() else { return };
                    if me.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(conn) = conn else { continue };
                    if me.conns.fetch_add(1, Ordering::SeqCst) >= CONN_MAX {
                        me.conns.fetch_sub(1, Ordering::SeqCst);
                        let _ = reply(&conn, 503, "busy");
                        continue;
                    }
                    let _ = std::thread::Builder::new()
                        .name("model-relay-conn".into())
                        .spawn(move || {
                            me.serve(conn);
                            me.conns.fetch_sub(1, Ordering::SeqCst);
                        });
                }
            })?;
        Ok(me)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 그만 받는다(시험·끝내기). 장부도 비운다.
    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.revoke_all();
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }

    /// 그 위쪽 주소에 대해 러너가 받을 이 기기 주소.
    pub fn local_base(&self, upstream: &str) -> Option<String> {
        let (_, prefix) = path_of(upstream)?;
        Some(format!("http://127.0.0.1:{}{}", self.port, prefix))
    }

    /// 임대에 묶인 임시 열쇠를 하나 만든다. 값이 한 줄이 아니면(빈 값·줄바꿈·NUL) `None` — 러너의 `bad_value` 와 같은 규칙.
    pub fn issue(&self, lease_id: &str, upstream: &str, mut real: Vec<u8>) -> Option<Issued> {
        if real.ends_with(b"\n") {
            real.pop();
            if real.ends_with(b"\r") {
                real.pop();
            }
        }
        let bad = real.is_empty()
            || lease_id.is_empty()
            || real.iter().any(|b| matches!(b, b'\r' | b'\n' | 0))
            || self.stopped.load(Ordering::SeqCst);
        let parts = path_of(upstream);
        let (Some((upstream, prefix)), false) = (parts, bad) else {
            real.fill(0);
            return None;
        };
        let Ok(rand) = crate::endpoint::random_hex(32) else {
            real.fill(0);
            return None;
        };
        let key = format!("{KEY_PREFIX}{rand}");
        let entry = Arc::new(Entry {
            lease_id: lease_id.to_string(),
            upstream,
            prefix: prefix.clone(),
            real,
            dead: AtomicBool::new(false),
            usage: Mutex::new(Usage::default()),
        });
        lock(&self.keys).insert(digest(key.as_bytes()), entry);
        Some(Issued {
            base_url: format!("http://127.0.0.1:{}{}", self.port, prefix),
            key,
        })
    }

    /// 그 임대의 임시 열쇠를 전부 죽인다. 도는 스트림도 다음 조각에서 끊긴다. 죽인 수를 돌려준다.
    pub fn revoke_lease(&self, lease_id: &str) -> usize {
        let mut gone = Vec::new();
        lock(&self.keys).retain(|_, e| {
            if e.lease_id == lease_id {
                e.dead.store(true, Ordering::SeqCst);
                gone.push(Arc::clone(e));
                false
            } else {
                true
            }
        });
        if !gone.is_empty() {
            let u = gone.iter().fold(Usage::default(), |mut a, e| {
                let u = *lock(&e.usage);
                a.requests += u.requests;
                a.input_tokens += u.input_tokens;
                a.output_tokens += u.output_tokens;
                a
            });
            eprintln!(
                "model-relay: lease={lease_id} 임시 열쇠 {}개를 지웠다 — 요청 {} · 입력 {} · 출력 {}",
                gone.len(),
                u.requests,
                u.input_tokens,
                u.output_tokens
            );
        }
        gone.len()
    }

    pub fn revoke_all(&self) -> usize {
        let mut keys = lock(&self.keys);
        let n = keys.len();
        for e in keys.values() {
            e.dead.store(true, Ordering::SeqCst);
        }
        keys.clear();
        n
    }

    /// 그 임대의 사용량 합(살아 있는 열쇠만).
    pub fn usage_of(&self, lease_id: &str) -> Usage {
        lock(&self.keys)
            .values()
            .filter(|e| e.lease_id == lease_id)
            .fold(Usage::default(), |mut a, e| {
                let u = *lock(&e.usage);
                a.requests += u.requests;
                a.input_tokens += u.input_tokens;
                a.output_tokens += u.output_tokens;
                a
            })
    }

    fn find(&self, key: &str) -> Option<Arc<Entry>> {
        if !key.starts_with(KEY_PREFIX) {
            return None;
        }
        lock(&self.keys).get(&digest(key.as_bytes())).cloned()
    }

    fn serve(&self, mut conn: TcpStream) {
        let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
        let _ = conn.set_write_timeout(Some(IO_TIMEOUT));
        let _ = conn.set_nodelay(true);
        let Some(req) = read_request(&mut conn) else {
            let _ = reply(&conn, 400, "bad_request");
            return;
        };
        // 이 포트로 온 것만(브라우저가 다른 이름으로 끌어온 요청을 받지 않는다).
        let host_ok = req.header("host").is_some_and(|h| {
            h == format!("127.0.0.1:{}", self.port) || h == format!("localhost:{}", self.port)
        });
        // 임시 열쇠부터 본다 — 모르는 열쇠에게는 길이 있는지도 알려 주지 않는다.
        let (key, bearer) = match (req.header("x-api-key"), req.header("authorization")) {
            (Some(k), _) => (Some(k.to_string()), false),
            (None, Some(a)) => (
                a.strip_prefix("Bearer ")
                    .or_else(|| a.strip_prefix("bearer "))
                    .map(|k| k.trim().to_string()),
                true,
            ),
            _ => (None, false),
        };
        let entry = key.as_deref().and_then(|k| self.find(k));
        let (Some(entry), true) = (entry, host_ok) else {
            let _ = reply(&conn, 401, "relay_key_invalid");
            return;
        };
        let (path, query) = match req.target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (req.target.as_str(), None),
        };
        let rest = path.strip_prefix(entry.prefix.as_str()).unwrap_or("");
        if !ALLOWED.contains(&rest) {
            let _ = reply(&conn, 404, "relay_path_not_allowed");
            return;
        }
        if req.method != "POST" {
            let _ = reply(&conn, 405, "relay_method_not_allowed");
            return;
        }
        let Some(body) = req.body else {
            let _ = reply(&conn, 411, "relay_length_required");
            return;
        };
        let mut url = format!("{}{}", entry.upstream, rest);
        if let Some(q) = query.filter(|q| q.bytes().all(|b| b.is_ascii_graphic())) {
            url.push('?');
            url.push_str(q);
        }
        let mut b = ureq::http::Request::builder().method("POST").uri(url);
        for (k, v) in &req.headers {
            if !SKIP_REQ.contains(&k.as_str()) {
                b = b.header(k.as_str(), v.as_str());
            }
        }
        let real = String::from_utf8_lossy(&entry.real);
        b = if bearer {
            b.header("authorization", format!("Bearer {real}"))
        } else {
            b.header("x-api-key", real.as_ref())
        };
        drop(real);
        lock(&entry.usage).requests += 1;
        let res = b.body(body).ok().and_then(|r| self.agent.run(r).ok());
        let Some(res) = res else {
            // 위쪽 오류 글에는 주소가 섞일 수 있다 — 싣지 않는다.
            let _ = reply(&conn, 502, "relay_upstream_unreachable");
            return;
        };
        let status = res.status().as_u16();
        let mut head = format!("HTTP/1.1 {status} Relay\r\n");
        for (k, v) in res.headers() {
            let k = k.as_str();
            if let (false, Ok(v)) = (SKIP_RES.contains(&k), v.to_str()) {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
        }
        head.push_str("transfer-encoding: chunked\r\nconnection: close\r\n\r\n");
        if conn.write_all(head.as_bytes()).is_err() {
            return;
        }
        // 스트리밍은 받은 조각 그대로 넘긴다. 사용량은 지나가는 줄에서 읽는다.
        let mut scan = UsageScan::default();
        let mut reader = res.into_body().into_reader();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            if entry.dead.load(Ordering::SeqCst) {
                // 열쇠가 죽었다 — 끝 조각 없이 끊는다(받는 쪽은 잘린 응답으로 본다).
                return;
            }
            scan.feed(&buf[..n]);
            let ok = conn
                .write_all(format!("{n:x}\r\n").as_bytes())
                .and_then(|()| conn.write_all(&buf[..n]))
                .and_then(|()| conn.write_all(b"\r\n"))
                .and_then(|()| conn.flush());
            if ok.is_err() {
                break;
            }
        }
        let _ = conn.write_all(b"0\r\n\r\n");
        let (i, o) = scan.finish();
        let mut u = lock(&entry.usage);
        u.input_tokens += i;
        u.output_tokens += o;
    }
}

/// 위쪽으로 옮기지 않는 요청 머리(자격·홉·길이 — 길이는 ureq 가 다시 단다. 압축은 사용량을 읽으려고 청하지 않는다).
const SKIP_REQ: [&str; 12] = [
    "host",
    "authorization",
    "x-api-key",
    "content-length",
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "transfer-encoding",
    "upgrade",
    "expect",
    "accept-encoding",
];
/// 아래로 옮기지 않는 응답 머리(본문은 조각으로 다시 싼다).
const SKIP_RES: [&str; 6] = [
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "set-cookie",
    "content-encoding",
];

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    /// `Content-Length` 로 온 본문. 조각 전송 요청은 받지 않는다(`None`).
    body: Option<Vec<u8>>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(conn: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > HEAD_MAX {
            return None;
        }
        let n = conn.read(&mut chunk).ok().filter(|n| *n > 0)?;
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, ver) = (first.next()?, first.next()?, first.next()?);
    if first.next().is_some() || !ver.starts_with("HTTP/1.") || !target.starts_with('/') {
        return None;
    }
    // 경로는 글자 그대로만 견준다 — 점·겹친 빗금·퍼센트·역빗금이 섞이면 받지 않는다.
    let path = target.split('?').next().unwrap_or("");
    if path.contains("..") || path.contains("//") || path.contains(['%', '\\']) {
        return None;
    }
    let mut headers = Vec::new();
    for l in lines {
        let (k, v) = l.split_once(':')?;
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let mut req = Request {
        method: method.to_string(),
        target: target.to_string(),
        headers,
        body: None,
    };
    if req.header("transfer-encoding").is_some() {
        return Some(req);
    }
    let len: usize = match req.header("content-length") {
        Some(l) => l.parse().ok().filter(|n| *n <= BODY_MAX)?,
        None => return Some(req),
    };
    if req
        .header("expect")
        .is_some_and(|e| e.eq_ignore_ascii_case("100-continue"))
    {
        conn.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
    }
    let mut body = buf[end + 4..].to_vec();
    if body.len() > len {
        return None;
    }
    let have = body.len();
    body.resize(len, 0);
    conn.read_exact(&mut body[have..]).ok()?;
    req.body = Some(body);
    Some(req)
}

/// 거절 답 — 코드 하나뿐이다(키·주소·위쪽 글 없음).
fn reply(mut conn: &TcpStream, status: u16, code: &str) -> std::io::Result<()> {
    let body = format!(
        r#"{{"type":"error","error":{{"type":"{code}","code":"{code}","message":"{code}"}}}}"#
    );
    conn.write_all(
        format!(
            "HTTP/1.1 {status} Relay\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
}

/// 지나가는 응답에서 사용량을 읽는다 — SSE 의 `data:` 줄이나 한 덩이 JSON 의 `usage`(Anthropic·OpenAI 꼴). 못 읽으면 0.
#[derive(Default)]
struct UsageScan {
    line: Vec<u8>,
    over: bool,
    input: u64,
    output: u64,
}

impl UsageScan {
    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.take_line();
            } else if self.line.len() < SCAN_LINE_MAX {
                self.line.push(b);
            } else {
                self.over = true;
            }
        }
    }

    fn take_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        if std::mem::take(&mut self.over) {
            return;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        let json = text.strip_prefix("data:").map(str::trim).unwrap_or(text);
        if !json.starts_with('{') {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(json) else {
            return;
        };
        for u in [
            v.get("usage"),
            v.pointer("/message/usage"),
            v.pointer("/response/usage"),
        ]
        .into_iter()
        .flatten()
        {
            let n = |a: &str, b: &str| {
                u.get(a)
                    .or_else(|| u.get(b))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            };
            self.input = self.input.max(n("input_tokens", "prompt_tokens"));
            self.output = self.output.max(n("output_tokens", "completion_tokens"));
        }
    }

    fn finish(mut self) -> (u64, u64) {
        self.take_line();
        (self.input, self.output)
    }
}

static PROCESS: OnceLock<Option<Arc<ModelRelay>>> = OnceLock::new();

fn enabled(v: Option<&str>) -> bool {
    v == Some("1")
}

/// 이 프로세스의 중계 — 꺼져 있거나 아직 안 띄웠으면 `None`.
pub fn process() -> Option<&'static Arc<ModelRelay>> {
    PROCESS.get().and_then(Option::as_ref)
}

/// 기동 때 한 번 — [`ENV_SWITCH`] 가 `1` 이면 포트를 연다. 못 열면 꺼진 것으로 두지 않고 그 사실을 로그에 남긴다(마운트는 지금 길).
pub fn start_process_if_enabled() {
    PROCESS.get_or_init(|| {
        if !enabled(std::env::var(ENV_SWITCH).ok().as_deref()) {
            return None;
        }
        match ModelRelay::start() {
            Ok(r) => {
                eprintln!("model-relay: 켜짐 — 127.0.0.1:{}", r.port());
                Some(r)
            }
            Err(e) => {
                eprintln!(
                    "model-relay: 포트를 열지 못했다({}) — 꺼진 채로 돈다",
                    e.kind()
                );
                None
            }
        }
    });
}

/// 임대가 끝났거나 쓸려 나갔다 — 그 임시 열쇠를 지운다. 꺼져 있으면 아무 일도 없다. (거두기·「그만두기」도 이 함수를 부르면 된다.)
pub fn revoke_leases(lease_ids: &[String]) {
    if let Some(r) = process() {
        for id in lease_ids {
            r.revoke_lease(id);
        }
    }
}

/// 값을 임시 열쇠로 바꾸지 못했다 — 부른 쪽은 실패로 닫는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapFailed;

/// 서버 답을 가로채 진짜 값을 임시 열쇠로 바꾸는 `post` 감싸개의 몫(순수) — 답 본문의 `valueBase64` 를 임시 열쇠로 바꾼
/// 본문을 돌려준다. 값이 없는 답(거절·조합 없음·풀 조합)은 그대로다(`Ok(None)`). 바꾸지 못하면 `Err` — 부른 쪽은 진짜
/// 값을 디스크로 흘리지 않고 실패로 닫는다. `upstream_of` 는 답에서 위쪽 주소를 고른다(로컬 설정 길은 답에 주소가 없다).
pub fn swap_answer(
    relay: &ModelRelay,
    lease_id: &str,
    status: u16,
    text: &str,
    upstream_of: &dyn Fn(&Value) -> Option<String>,
) -> Result<Option<String>, SwapFailed> {
    if status != 200 {
        return Ok(None);
    }
    let Ok(mut v) = serde_json::from_str::<Value>(text) else {
        return Ok(None);
    };
    let Some(b64) = v.get("valueBase64").and_then(Value::as_str) else {
        return Ok(None);
    };
    let real = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| SwapFailed)?;
    let upstream = upstream_of(&v).ok_or(SwapFailed)?;
    let issued = relay.issue(lease_id, &upstream, real).ok_or(SwapFailed)?;
    v["valueBase64"] =
        Value::String(base64::engine::general_purpose::STANDARD.encode(issued.key.as_bytes()));
    Ok(Some(v.to_string()))
}

/// 바꾸지 못했을 때 감싸개가 대신 내는 답 — 마운트는 이 코드로 실패한다.
pub const SWAP_FAILED_BODY: &str = r#"{"error":{"code":"relay_unavailable"}}"#;

#[cfg(test)]
#[path = "model_relay_tests.rs"]
mod tests;
