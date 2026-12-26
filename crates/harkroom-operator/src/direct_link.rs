//! 상주 오퍼레이터의 서버 요청을 직접 연결(iroh)로 보낸다. 직접 길이 없으면 지금처럼 https 로 간다 — 사람이 켜고 끌 것이 없다.
//!
//! - **켜지는 조건:** 이 기기의 키가 등록돼 있고 서버가 요청을 받겠다고 할 때(`direct.requests`)만. 아니면 끝점도 열지 않는다.
//! - **첫 등록:** 앱이 띄운 오퍼레이터는 서버가 허락할 때만(`autoRegister`) 스스로 등록한다. 서버는 키를 둔 적이 없는 owner·admin 의
//!   기기에만 허락한다 — 폐기되거나 지운 기기는 저절로 돌아오지 않는다. 이 값을 모르는 옛 서버면 등록하지 않는다.
//! - **새 요청은 고른 길이 직접(IP)일 때만 보낸다.** 릴레이만 남으면 닫고 https 로 돌아가며, 뒤에서 다시 직접 길을 찾는다.
//! - **침묵을 먼저 본다.** QUIC 은 직접 길을 버린 뒤에(15초) 보내던 것을 릴레이로 다시 보낸다. 그 전에 [`CUT_AFTER`] 에서 닫아
//!   요청·답이 릴레이로 나갈 틈을 주지 않는다. 서버 `direct.rs` 도 같은 값으로 닫는다.
//!   (큰 요청·답이 오가는 중에 끊은 시험: 지켜보지 않으면 약 138MB, 지켜보면 약 26KB. 아무 요청이 없어도 신호로 약 18KB 가 나간다.)
//! - **끊긴 요청:** 보내기 전이면 https 로 보낸다. 보낸 뒤면 읽기(GET·HEAD)만 https 로 다시 하고, 쓰기는 오류로 돌려준다(서버가
//!   받았는지 모른다 — 두 번 하지 않는다).
//!
//! 연결을 맡는 것([`DirectLink`])과 오퍼레이터 요청을 싣는 것([`DirectTransport`])을 나눠 둔다. 앱은 [`local_entry`] 로 같은 연결을 쓴다.
use crate::direct_cli::{
    Api, LOOK_EVERY, Route, builder, cut_reason, dial, is_direct, key_file, read_key, route,
    settled, target,
};
use crate::forward::{HttpReply, Transport};
use crate::op_token::SharedToken;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{Endpoint, EndpointId, RelayMode, RelayUrl, Watcher};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::watch;

#[path = "local_entry.rs"]
pub(crate) mod local_entry;

/// 길마다 살아 있음을 묻는 간격. 서버 `direct::PATH_KEEP_ALIVE` 와 같다.
pub(crate) const PATH_KEEP_ALIVE: Duration = Duration::from_secs(2);
/// 직접 길에서 이만큼 아무것도 못 받으면 새 요청을 싣지 않고, 기다리던 읽기는 https 로 다시 한다.
const DOUBT_AFTER: Duration = Duration::from_secs(5);
/// 이만큼이면 닫는다. 서버 `direct::CUT_AFTER` 와 같다. iroh 가 길을 버리는 15초보다 짧아야 한다.
const CUT_AFTER: Duration = Duration::from_secs(10);
/// 빈 스트림을 기다리는 시한. 서버가 받는 수가 찼으면 줄 서지 않고 https 로 간다.
const OPEN_WAIT: Duration = Duration::from_millis(250);
/// `UreqTransport` 의 전체 시한과 같다.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const HEAD_MAX: usize = 64 * 1024;

/// 기기 키 파일을 다시 보는 간격 — 등록하면 이 안에 붙기 시작한다.
const KEY_RECHECK: Duration = Duration::from_secs(60);
/// 서버가 받지 않는다고 했을 때(폐기·꺼짐·옛 서버) 다시 묻는 간격.
const REFUSED_RECHECK: Duration = Duration::from_secs(300);
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(300);
/// 이만큼 붙어 있었으면 잘 되던 길이다 — 기다림을 처음부터 다시 센다.
const HELD_WELL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub(crate) enum State {
    /// 직접 길이 없다.
    #[default]
    Off,
    Up(Connection),
    /// 붙어 있지만 [`DOUBT_AFTER`] 동안 조용하다.
    Doubt(Connection),
}

impl State {
    fn conn(&self) -> Option<&Connection> {
        match self {
            Self::Off => None,
            Self::Up(c) | Self::Doubt(c) => Some(c),
        }
    }
}

/// 직접 길에서 마지막으로 무엇을 받은 때. 릴레이로 받은 것은 세지 않는다.
struct Heard {
    seen: HashMap<String, u64>,
    at: Instant,
}

impl Heard {
    fn new() -> Self {
        Self {
            seen: HashMap::new(),
            at: Instant::now(),
        }
    }

    fn quiet(&mut self, c: &Connection) -> Duration {
        let now = c
            .paths()
            .iter()
            .filter(|p| p.is_ip())
            .map(|p| (p.id().to_string(), p.stats().udp_rx.datagrams))
            .collect();
        self.note(now)
    }

    fn note(&mut self, now: HashMap<String, u64>) -> Duration {
        if now
            .iter()
            .any(|(k, n)| *n > self.seen.get(k).copied().unwrap_or(0))
        {
            self.at = Instant::now();
        }
        self.seen = now;
        self.at.elapsed()
    }
}

/// 직접 길로 더 갈 수 있나. 열린 IP 길이 하나도 없으면 다음 길은 릴레이뿐이라 기다리지 않는다.
async fn still_direct(c: &Connection) -> bool {
    match route(c) {
        Route::Direct => true,
        Route::NotDirect => false,
        Route::Choosing => c.paths().iter().any(|p| p.is_ip()) && settled(|| route(c)).await,
    }
}

async fn next<S: futures_core::Stream + Unpin>(s: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|cx| std::pin::Pin::new(&mut *s).poll_next(cx)).await
}

/// 연결 하나를 지켜보다 직접이 아니게 되면 닫는다. 끝난 까닭을 돌려준다.
async fn hold(c: &Connection, tx: &watch::Sender<State>) -> &'static str {
    let mut events = c.path_events();
    let mut heard = Heard::new();
    let why = loop {
        if let Some(e) = c.close_reason() {
            break cut_reason(&e);
        }
        if !still_direct(c).await {
            break match c.close_reason() {
                Some(e) => cut_reason(&e),
                None => "left_direct_path",
            };
        }
        let quiet = heard.quiet(c);
        if quiet >= CUT_AFTER {
            break "silent";
        }
        let doubt = quiet >= DOUBT_AFTER;
        tx.send_if_modified(|s| {
            let same = matches!(s, State::Doubt(_)) == doubt && s.conn().is_some();
            if !same {
                *s = if doubt {
                    State::Doubt(c.clone())
                } else {
                    State::Up(c.clone())
                };
            }
            !same
        });
        // 길이 바뀐 사건이 오면 간격을 기다리지 않고 바로 다시 본다.
        let _ = tokio::time::timeout(LOOK_EVERY, next(&mut events)).await;
    };
    // 닫기가 먼저다 — 보내던 것이 다시 나가지 않게 한 뒤에 기다리던 요청을 깨운다.
    c.close(0u32.into(), b"path is no longer direct");
    tx.send_replace(State::Off);
    why
}

pub(crate) struct Settings {
    pub base_url: String,
    pub root: PathBuf,
    pub token: SharedToken,
    pub https: Arc<dyn Transport>,
    /// 앱 입구를 쓸 수 있는지 알릴 곳. 없으면 입구를 두지 않는다.
    pub announce: Option<local_entry::Announce>,
}

/// 서버와의 직접 연결 하나. 스레드 하나가 붙이고 지켜본다.
#[derive(Clone)]
pub struct DirectLink {
    state: watch::Receiver<State>,
    rt: Arc<OnceLock<Handle>>,
}

impl DirectLink {
    pub(crate) fn start(s: Settings) -> Self {
        let (tx, state) = watch::channel(State::Off);
        let rt = Arc::new(OnceLock::new());
        let slot = rt.clone();
        let _ = std::thread::Builder::new()
            .name("direct-link".into())
            .spawn(move || supervise(&s, &tx, &slot));
        Self { state, rt }
    }

    /// 지금 새 요청을 실어도 되는 연결.
    fn usable(&self) -> Option<(Handle, Connection)> {
        let c = match &*self.state.borrow() {
            State::Up(c) if is_direct(c) => c.clone(),
            _ => return None,
        };
        Some((self.rt.get()?.clone(), c))
    }
}

/// 등록된 키가 생길 때까지는 런타임도 띄우지 않는다.
fn supervise(s: &Settings, tx: &watch::Sender<State>, slot: &OnceLock<Handle>) {
    let file = key_file(&s.root.to_string_lossy(), &s.base_url);
    let mut asked: Option<Instant> = None;
    while !matches!(read_key(&file), Ok(Some(_))) {
        if tx.is_closed() {
            return;
        }
        // 파일이 깨진 것(`Err`)은 새로 만들지 않는다.
        if s.announce.is_some()
            && matches!(read_key(&file), Ok(None))
            && asked.is_none_or(|t| t.elapsed() >= REFUSED_RECHECK)
        {
            asked = Some(Instant::now());
            match first_key(s, &file) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => eprintln!("직접 연결: 첫 등록을 하지 못했다({e}) — https 로 간다"),
            }
        }
        std::thread::sleep(KEY_RECHECK);
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("direct-link")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!(
                "직접 연결: 런타임을 띄우지 못했다({}) — https 로만 간다",
                e.kind()
            );
            return;
        }
    };
    let _ = slot.set(rt.handle().clone());
    rt.block_on(async {
        if let Some(announce) = &s.announce {
            let host = host_of(&s.base_url).to_owned();
            let entry = local_entry::Entry::new(tx.subscribe(), host);
            tokio::spawn(local_entry::run(
                entry,
                local_entry::STEADY,
                announce.clone(),
            ));
        }
        tokio::select! {
            () = keep(s, &file, tx) => {}
            () = tx.closed() => {}
        }
    });
}

type Plan = (iroh::SecretKey, EndpointId, Vec<RelayUrl>);

/// 붙어도 되는지 서버에 묻는다. 물을 때마다 새로 받는다 — 폐기·키 교체·꺼짐이 여기서 드러난다.
fn ask(s: &Settings, file: &Path) -> Result<Plan, (String, Duration)> {
    let key = read_key(file)
        .and_then(|k| k.ok_or("기기 키가 없다".into()))
        .map_err(|e| (e, KEY_RECHECK))?;
    let token = s.token.get();
    let api = Api {
        t: s.https.as_ref(),
        base: &s.base_url,
        token: &token,
    };
    let mut view = api.device_key().map_err(|e| (e, RETRY_MAX))?;
    if s.announce.is_some() && may_register(&view) {
        crate::direct_cli::register(&api, &key, true).map_err(|e| (e, REFUSED_RECHECK))?;
        view = api.device_key().map_err(|e| (e, RETRY_MAX))?;
    }
    let (id, relays) = target(&view, &key.public().to_string())
        .and_then(|t| takes_requests(&view).map(|()| t))
        .map_err(|e| (e, REFUSED_RECHECK))?;
    Ok((key, id, relays))
}

/// 서버가 이 기기의 첫 등록을 허락하나.
fn may_register(view: &Value) -> bool {
    view.get("autoRegister") == Some(&Value::Bool(true))
}

/// 키가 없는 기기 — 서버가 허락하면 키를 만든다. 등록은 [`ask`] 가 한다.
fn first_key(s: &Settings, file: &Path) -> Result<bool, String> {
    let token = s.token.get();
    let api = Api {
        t: s.https.as_ref(),
        base: &s.base_url,
        token: &token,
    };
    if !may_register(&api.device_key()?) {
        return Ok(false);
    }
    crate::direct_cli::create_key(file).map(|_| true)
}

/// 옛 서버는 이 값을 주지 않는다 — 감사에 기기 표시가 빠지고 침묵도 보지 않으니 시험(`direct test`)만 받게 둔다.
fn takes_requests(view: &Value) -> Result<(), String> {
    match view.pointer("/direct/requests").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        _ => Err("서버가 아직 직접 연결로 요청을 받지 않는다(옛 서버)".into()),
    }
}

fn ip_set(ep: &Endpoint) -> BTreeSet<SocketAddr> {
    ep.addr().ip_addrs().copied().collect()
}

/// `wait` 만큼 쉬되, 이 기기의 주소가 바뀌면(망을 옮김) 일찍 깬다. 일찍 깼으면 참.
async fn rest(ep: &Endpoint, wait: Duration) -> bool {
    let until = tokio::time::Instant::now() + wait;
    tokio::time::sleep(wait.min(RETRY_FIRST)).await;
    let was = ip_set(ep);
    let mut addr = ep.watch_addr();
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return false,
            r = addr.updated() => match r {
                Ok(_) if ip_set(ep) != was => return true,
                Ok(_) => {}
                Err(_) => return false,
            },
        }
    }
}

/// 같은 말을 되풀이해 적지 않는다.
#[derive(Default)]
struct Log(String);

impl Log {
    fn say(&mut self, line: String) {
        if self.0 != line {
            eprintln!("직접 연결: {line}");
            self.0 = line;
        }
    }
}

async fn shut(ep: &mut Option<(Plan, Endpoint)>) {
    if let Some((_, e)) = ep.take() {
        let _ = tokio::time::timeout(Duration::from_secs(3), e.close()).await;
    }
}

fn same(a: &Plan, b: &Plan) -> bool {
    a.0.public() == b.0.public() && a.1 == b.1 && a.2 == b.2
}

async fn keep(s: &Settings, file: &Path, tx: &watch::Sender<State>) {
    let mut held: Option<(Plan, Endpoint)> = None;
    let mut wait = RETRY_FIRST;
    let mut log = Log::default();
    loop {
        // https 는 막는 호출이다.
        let plan = match tokio::task::block_in_place(|| ask(s, file)) {
            Ok(p) => p,
            Err((why, again)) => {
                shut(&mut held).await;
                log.say(format!("쓰지 않는다 — {why}"));
                tokio::time::sleep(again).await;
                continue;
            }
        };
        if held.as_ref().is_none_or(|(p, _)| !same(p, &plan)) {
            shut(&mut held).await;
            match builder(plan.0.clone(), RelayMode::custom(plan.2.iter().cloned()))
                .bind()
                .await
            {
                Ok(ep) => held = Some((plan, ep)),
                Err(_) => {
                    log.say("끝점을 열지 못했다 — https 로만 간다".into());
                    tokio::time::sleep(RETRY_MAX).await;
                    continue;
                }
            }
        }
        let Some(((_, id, relays), ep)) = &held else {
            continue;
        };
        match dial(ep, *id, relays).await {
            Ok(c) => {
                log.say("붙었다 — 서버 요청을 직접 보낸다".into());
                let up = Instant::now();
                let why = hold(&c, tx).await;
                let held_for = up.elapsed();
                log.say(format!(
                    "끊겼다({why}, {}초 동안 붙어 있었다) — https 로 돌아간다",
                    held_for.as_secs()
                ));
                if held_for >= HELD_WELL {
                    wait = RETRY_FIRST;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            }
            Err(why) => log.say(format!("직접 길을 찾지 못했다({why}) — https 로 간다")),
        }
        wait = if rest(ep, wait).await {
            RETRY_FIRST
        } else {
            (wait * 2).min(RETRY_MAX)
        };
    }
}

// ── 요청 ──────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum Fail {
    /// 아무것도 보내지 않았다 — 다른 길로 보내도 두 번이 아니다.
    NotSent,
    /// 보내기 시작한 뒤 끊겼다 — 서버가 받았는지 모른다.
    Broken(&'static str),
}

fn is_read(method: &str) -> bool {
    matches!(method, "GET" | "HEAD")
}

/// 요청 머리. 줄을 깰 수 있는 글자가 있으면 만들지 않는다.
fn request_head(
    method: &str,
    path: &str,
    host: &str,
    headers: &[(String, String)],
    body: usize,
) -> Option<Vec<u8>> {
    let clean = |s: &str| s.bytes().all(|b| b == b'\t' || (0x20..0x7f).contains(&b));
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| (0x21..0x7f).contains(&b));
    if !(word(method) && word(path) && word(host)) {
        return None;
    }
    let mut out = format!("{method} {path} HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n");
    for (k, v) in headers {
        if !word(k) || k.contains(':') || !clean(v) {
            return None;
        }
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if body > 0 || !is_read(method) {
        out.push_str(&format!("content-length: {body}\r\n"));
    }
    out.push_str("\r\n");
    Some(out.into_bytes())
}

/// chunked 본문을 편다. 끝 조각까지 다 오지 않았으면 `None` — 잘린 답을 온전한 답으로 넘기지 않는다.
fn unchunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(b.len());
    loop {
        let (at, size) = match httparse::parse_chunk_size(b).ok()? {
            httparse::Status::Complete(v) => v,
            httparse::Status::Partial => return None,
        };
        let size = usize::try_from(size).ok()?;
        b = &b[at..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(b.get(..size)?);
        b = b.get(size..)?.strip_prefix(b"\r\n")?;
    }
}

/// 스트림 하나에 실려 온 답 전체.
fn parse_reply(raw: &[u8], head_only: bool) -> Result<HttpReply, &'static str> {
    let mut slots = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut slots);
    let at = match r.parse(raw) {
        Ok(httparse::Status::Complete(at)) => at,
        _ => return Err("reply_head"),
    };
    let status = r.code.ok_or("reply_head")?;
    let get = |k: &str| {
        r.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(k))
            .and_then(|h| std::str::from_utf8(h.value).ok())
    };
    let rest = &raw[at..];
    let body = if head_only || status == 204 || status == 304 {
        Vec::new()
    } else if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        unchunk(rest).ok_or("reply_cut")?
    } else {
        // 길이를 모르는 답은 비어 있을 때만 받는다.
        let want = get("content-length").map_or(Ok(0), |v| v.trim().parse::<usize>());
        if want != Ok(rest.len()) {
            return Err("reply_cut");
        }
        rest.to_vec()
    };
    Ok(HttpReply {
        status,
        content_type: get("content-type").unwrap_or("").to_owned(),
        body: String::from_utf8(body).map_err(|_| "reply_text")?,
    })
}

/// 이 연결을 더 믿을 수 없을 때까지 기다린다. 읽기는 조용해지기만 해도 https 로 다시 할 수 있어 먼저 놓는다.
async fn lost(mut state: watch::Receiver<State>, c: &Connection, read: bool) {
    let id = c.stable_id();
    let gone = |s: &State| match s {
        State::Off => true,
        State::Doubt(c) => read || c.stable_id() != id,
        State::Up(c) => c.stable_id() != id,
    };
    let _ = state.wait_for(gone).await;
}

struct Request<'a> {
    method: &'a str,
    head: Vec<u8>,
    body: &'a [u8],
}

async fn exchange(
    send: &mut SendStream,
    recv: &mut RecvStream,
    r: &Request<'_>,
) -> Result<HttpReply, &'static str> {
    send.write_all(&r.head).await.map_err(|_| "send")?;
    send.write_all(r.body).await.map_err(|_| "send")?;
    // 답을 다 읽은 뒤에 닫는다 — 먼저 닫으면 서버의 HTTP/1.1 이 상대가 떠난 것으로 본다.
    let max = crate::runner_link::RUNNER_LINK_MAX_LINE_BYTES + HEAD_MAX;
    let raw = recv.read_to_end(max).await.map_err(|_| "read")?;
    parse_reply(&raw, r.method == "HEAD")
}

async fn request(
    state: watch::Receiver<State>,
    c: &Connection,
    r: Request<'_>,
) -> Result<HttpReply, Fail> {
    let Ok(Ok((mut send, mut recv))) = tokio::time::timeout(OPEN_WAIT, c.open_bi()).await else {
        return Err(Fail::NotSent);
    };
    // 스트림을 기다리는 사이 길이 바뀌었을 수 있다. 여는 것만으로는 아무것도 나가지 않는다.
    if !is_direct(c) {
        let _ = send.reset(0u32.into());
        return Err(Fail::NotSent);
    }
    let out = tokio::select! {
        biased;
        () = lost(state, c, is_read(r.method)) => Err("lost"),
        x = tokio::time::timeout(REQUEST_TIMEOUT, exchange(&mut send, &mut recv, &r)) => {
            x.unwrap_or(Err("timeout"))
        }
    };
    match out {
        Ok(v) => {
            let _ = send.finish();
            Ok(v)
        }
        Err(why) => {
            // 그냥 버리면 「다 보냈다」로 끝난다. 되돌려서 남은 것이 다시 나가지 않게 한다.
            let _ = send.reset(0u32.into());
            let _ = recv.stop(0u32.into());
            Err(Fail::Broken(why))
        }
    }
}

/// 커뮤니티 주소의 `host[:port]`.
fn host_of(base: &str) -> &str {
    let rest = base.split_once("://").map_or("", |(_, r)| r);
    rest.split('/').next().unwrap_or("")
}

/// 오퍼레이터의 서버 요청. 직접 길이 있으면 그리로, 없으면 https 로.
pub struct DirectTransport {
    link: DirectLink,
    https: Arc<dyn Transport>,
    /// 끝 `/` 를 뗀 커뮤니티 주소. 이 주소 아래 요청만 직접 보낸다.
    base: String,
    host: String,
}

impl DirectTransport {
    pub fn new(link: DirectLink, https: Arc<dyn Transport>, base_url: &str) -> Self {
        let base = base_url.trim_end_matches('/').to_owned();
        let host = host_of(&base).to_owned();
        Self {
            link,
            https,
            base,
            host,
        }
    }

    fn direct(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<HttpReply, Fail> {
        let path = url
            .strip_prefix(&self.base)
            .filter(|p| p.starts_with('/'))
            .ok_or(Fail::NotSent)?;
        let (rt, c) = self.link.usable().ok_or(Fail::NotSent)?;
        let head =
            request_head(method, path, &self.host, headers, body.len()).ok_or(Fail::NotSent)?;
        let r = Request { method, head, body };
        rt.block_on(request(self.link.state.clone(), &c, r))
    }
}

impl Transport for DirectTransport {
    fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<HttpReply, String> {
        match self.direct(method, url, headers, body.as_deref().unwrap_or_default()) {
            Ok(r) => Ok(r),
            Err(Fail::Broken(why)) if !is_read(method) => Err(format!(
                "직접 연결이 끊겼다({why}) — 서버가 받았는지 몰라 다시 보내지 않는다"
            )),
            Err(_) => self.https.send(method, url, headers, body),
        }
    }
}

#[cfg(test)]
#[path = "direct_link_tests.rs"]
pub(crate) mod tests;
