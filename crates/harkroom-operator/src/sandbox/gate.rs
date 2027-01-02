//! 문지기 — 상자 밖에서 목적지마다 네트워크를 연다. 상자에는 밖으로 가는 길이 이것 하나다.
//!
//! 상자 안에서는 보통의 HTTP 프록시로 보인다(`CONNECT` 와 `http://` 주소). 새 연결마다 아래 차례를 모두 지난다.
//!
//! 1. 이름의 꼴을 본다([`Host::new`]). 내부 이름과 내부 주소는 여기서 끝난다.
//! 2. 판정을 묻는다([`Turn::new`] 에 준 함수). **이름을 풀기 전에** 묻는다 — 이름을 푸는 것도 밖으로 나가는 일이다.
//! 3. 이름을 한 번만 풀고, 이어도 되는 주소만 남긴다([`routes::open_only`]).
//! 4. 확인한 그 주소로 잇는다. 이름을 다시 풀지 않는다.
//!
//! 밖으로 보낸 양은 턴 전체로 센다([`Turn`]). 넘으면 연결을 끊고 상자도 끝낸다 — 연결만 끊으면 명령이 기다리며 남는다.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use harkroom_proto::judge::{DoorRefused, Host, Seen, SendCap};

use super::notice::Refusals;
use super::routes;

/// 상자 안에서 듣는 포트. 환경 변수를 상자보다 먼저 정하므로 고정이다. 상자의 네트워크는 비어 있어 겹치지 않는다.
pub(super) const PORT: u16 = 3128;
/// 한 턴이 밖으로 보낼 수 있는 양의 첫 값.
pub(super) const TURN_SENDS: SendCap = SendCap(NonZeroU64::new(1_000_000).unwrap());
/// 한 상자가 한꺼번에 여는 연결.
const CONNECTIONS: usize = 64;
const HEAD_MAX: usize = 16 * 1024;
const HEAD_WAIT: Duration = Duration::from_secs(10);
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// 정해 둔 패키지 저장소. 여기 있어도 판정과 양의 상한은 그대로다.
const REGISTRIES: &[&str] = &[
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "index.crates.io",
    "static.crates.io",
    "proxy.golang.org",
    "sum.golang.org",
];

/// 어떻게 아는 곳인가. 청한 쪽의 말은 쓰지 않는다.
fn seen(name: &str, port: u16) -> Seen {
    if port == 443 && REGISTRIES.iter().any(|r| r.eq_ignore_ascii_case(name)) {
        Seen::Registry
    } else {
        Seen::New
    }
}

/// 주소를 찾을 때 쓰는 이름. 끝까지 다 적은 꼴(`example.com.`)로 준다. 주소는 그대로다.
pub(super) fn full_name(name: &str) -> String {
    if name.parse::<IpAddr>().is_ok() {
        name.to_owned()
    } else {
        format!("{name}.")
    }
}

type Judge = Box<dyn Fn(&Host) -> bool + Send + Sync>;
type Find = Box<dyn Fn(&Host) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// 한 턴의 모든 상자가 함께 쓰는 것.
pub struct Turn {
    judge: Judge,
    find: Find,
    cap: SendCap,
    left: Mutex<u64>,
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turn")
            .field("left", &self.left)
            .finish_non_exhaustive()
    }
}

impl Turn {
    /// `judge` 는 새 연결마다 불린다. 답을 모르면 거짓을 돌려줘야 한다.
    pub fn new(judge: impl Fn(&Host) -> bool + Send + Sync + 'static) -> Self {
        Self {
            judge: Box::new(judge),
            find: Box::new(|h| {
                let at = (full_name(h.name()), h.port());
                routes::open_only(at.to_socket_addrs()?.collect())
            }),
            cap: TURN_SENDS,
            left: Mutex::new(TURN_SENDS.0.get()),
        }
    }

    /// 이름을 시험이 정한 주소로 푼다.
    #[cfg(test)]
    pub(super) fn finding(
        mut self,
        find: impl Fn(&Host) -> io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
    ) -> Self {
        self.find = Box::new(find);
        self
    }

    /// 보내기 전에 부른다. 남은 양이 모자라면 거짓이고, 그때는 보내지 않는다.
    fn spend(&self, n: usize) -> bool {
        let mut left = lock(&self.left);
        match left.checked_sub(n as u64) {
            Some(l) => {
                *left = l;
                true
            }
            None => false,
        }
    }
}

/// 상자에 넣는 환경 변수. 상자 안의 제 서버(`localhost`)에는 바로 잇는다.
pub(super) fn env() -> Vec<(&'static str, String)> {
    let at = format!("http://127.0.0.1:{PORT}");
    let direct = "localhost,127.0.0.1,::1";
    let mut all: Vec<_> = [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "http_proxy",
        "https_proxy",
        "npm_config_proxy",
        "npm_config_https_proxy",
        "CARGO_HTTP_PROXY",
        "PIP_PROXY",
    ]
    .map(|k| (k, at.clone()))
    .into();
    all.extend(["NO_PROXY", "no_proxy", "npm_config_noproxy"].map(|k| (k, direct.into())));
    all.push(("NODE_USE_ENV_PROXY", "1".into()));
    all
}

/// 상자 하나의 문지기. 놓으면 열린 연결을 모두 끊는다.
pub(super) struct Gate {
    shared: Arc<Shared>,
    listener: Arc<TcpListener>,
}

struct Shared {
    turn: Arc<Turn>,
    over: AtomicBool,
    open: Mutex<Open>,
    refused: Mutex<Refusals>,
}

#[derive(Default)]
struct Open {
    closed: bool,
    next: u64,
    streams: HashMap<u64, Vec<TcpStream>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 연결 하나의 자리. 놓으면 그 연결의 소켓을 모두 끊는다.
struct Seat {
    shared: Arc<Shared>,
    no: u64,
}

impl Seat {
    fn take(shared: &Arc<Shared>, s: &TcpStream) -> Option<Self> {
        let s = s.try_clone().ok()?;
        let mut open = lock(&shared.open);
        if open.closed || open.streams.len() >= CONNECTIONS {
            return None;
        }
        let no = open.next;
        open.next += 1;
        open.streams.insert(no, vec![s]);
        Some(Self {
            shared: shared.clone(),
            no,
        })
    }

    /// 밖으로 이은 소켓도 함께 끊기게 한다. 그사이 상자가 끝났으면 거짓.
    fn add(&self, s: &TcpStream) -> bool {
        let Ok(s) = s.try_clone() else { return false };
        let mut open = lock(&self.shared.open);
        match open.streams.get_mut(&self.no) {
            Some(all) => {
                all.push(s);
                true
            }
            None => false,
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let all = lock(&self.shared.open).streams.remove(&self.no);
        cut(all.into_iter().flatten());
    }
}

fn cut(all: impl Iterator<Item = TcpStream>) {
    for s in all {
        let _ = s.shutdown(Shutdown::Both);
    }
}

impl Shared {
    fn close(&self) {
        let all = {
            let mut open = lock(&self.open);
            open.closed = true;
            std::mem::take(&mut open.streams)
        };
        cut(all.into_values().flatten());
    }

    /// 양을 센다. 넘으면 모두 끊고, 상자를 지켜보는 쪽이 상자를 끝내게 표시한다.
    fn spend(&self, n: usize) -> bool {
        let ok = self.turn.spend(n);
        if !ok {
            self.over.store(true, Ordering::SeqCst);
            self.close();
        }
        ok
    }
}

impl Gate {
    pub(super) fn open(listener: TcpListener, turn: Arc<Turn>) -> Self {
        let shared = Arc::new(Shared {
            turn,
            over: AtomicBool::new(false),
            open: Mutex::default(),
            refused: Mutex::default(),
        });
        let listener = Arc::new(listener);
        {
            let (shared, listener) = (shared.clone(), listener.clone());
            std::thread::spawn(move || {
                for s in listener.incoming() {
                    if lock(&shared.open).closed {
                        return;
                    }
                    let Ok(s) = s else {
                        // 번호가 모자랄 때 쉬지 않고 도는 것을 막는다.
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    };
                    match Seat::take(&shared, &s) {
                        Some(seat) => {
                            std::thread::spawn(move || serve(&seat, s));
                        }
                        None => {
                            lock(&shared.refused).add("too_many", None);
                            refuse(&s, 503, "too_many");
                        }
                    }
                }
            });
        }
        Self { shared, listener }
    }

    /// 지금까지 잇지 않은 것.
    pub(super) fn refused(&self) -> Refusals {
        lock(&self.shared.refused).clone()
    }

    /// 보낼 수 있는 양을 넘었나.
    pub(super) fn over(&self) -> bool {
        self.shared.over.load(Ordering::SeqCst)
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.shared.close();
        // 기다리는 `accept` 를 깨운다.
        // SAFETY: 살아 있는 번호다.
        unsafe {
            libc::shutdown(
                std::os::fd::AsRawFd::as_raw_fd(&*self.listener),
                libc::SHUT_RD,
            )
        };
    }
}

/// 상자에 답하기 **전에** 적는다 — 답을 받은 명령이 바로 끝나도 빠지지 않는다.
fn note(seat: &Seat, why: &'static str, place: Option<(&str, u16)>) {
    lock(&seat.shared.refused).add(why, place);
}

fn refuse(mut s: &TcpStream, code: u16, why: &str) {
    let text = match code {
        400 => "Bad Request",
        403 => "Forbidden",
        502 => "Bad Gateway",
        _ => "Service Unavailable",
    };
    let body = format!("harkroom sandbox: {why}\n");
    let _ = s.set_write_timeout(Some(HEAD_WAIT));
    let _ = write!(
        s,
        "HTTP/1.1 {code} {text}\r\nX-Harkroom-Gate: {why}\r\nContent-Type: text/plain\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// 상자가 청한 것.
#[derive(Debug, PartialEq, Eq)]
struct Wanted {
    name: String,
    port: u16,
    /// 밖으로 먼저 보낼 것. `CONNECT` 면 비었다.
    first: Vec<u8>,
    tunnel: bool,
}

fn serve(seat: &Seat, s: TcpStream) {
    let _ = s.set_nodelay(true);
    // 이었다가 그냥 끊은 것일 수 있어 적지 않는다.
    let Some((head, rest)) = read_head(&s) else {
        return refuse(&s, 400, "bad_request");
    };
    let Some(mut w) = wanted(&head) else {
        note(seat, "bad_request", None);
        return refuse(&s, 400, "bad_request");
    };
    w.first.extend(rest);
    let out = match reach(seat, &w) {
        Ok(out) => out,
        Err((code, why)) => {
            note(seat, why, Some((&w.name, w.port)));
            return refuse(&s, code, why);
        }
    };
    let _ = s.set_read_timeout(None);
    if w.tunnel && (&s).write_all(b"HTTP/1.1 200 OK\r\n\r\n").is_err() {
        return;
    }
    if !w.first.is_empty()
        && !(seat.shared.spend(w.first.len()) && (&out).write_all(&w.first).is_ok())
    {
        return;
    }
    std::thread::scope(|t| {
        t.spawn(|| {
            pour(&s, &out, |n| seat.shared.spend(n));
            let _ = out.shutdown(Shutdown::Write);
        });
        pour(&out, &s, |_| true);
        let _ = s.shutdown(Shutdown::Both);
    });
}

fn pour(mut from: &TcpStream, mut to: &TcpStream, may: impl Fn(usize) -> bool) {
    let mut buf = vec![0u8; 32 * 1024];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 || !may(n) || to.write_all(&buf[..n]).is_err() {
            return;
        }
    }
}

/// 판정하고, 이름을 풀고, 잇는다.
fn reach(seat: &Seat, w: &Wanted) -> Result<TcpStream, (u16, &'static str)> {
    let turn = &seat.shared.turn;
    let host =
        Host::new(&w.name, w.port, turn.cap, seen(&w.name, w.port)).map_err(|e| match e {
            DoorRefused::ClosedHost => (403, "closed_host"),
            _ => (400, "bad_host"),
        })?;
    if !(turn.judge)(&host) {
        return Err((403, "not_opened"));
    }
    // 이름도 밖으로 나가는 글자다.
    if !seat.shared.spend(host.name().len()) {
        return Err((403, "over_sent"));
    }
    let found = (turn.find)(&host).map_err(|_| (502, "no_such_host"))?;
    if found.is_empty() {
        return Err((403, "closed_host"));
    }
    let end = Instant::now() + CONNECT_WAIT;
    for at in found {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        if let Ok(out) = TcpStream::connect_timeout(&at, left) {
            let _ = out.set_nodelay(true);
            return if seat.add(&out) {
                Ok(out)
            } else {
                Err((503, "stopping"))
            };
        }
    }
    Err((502, "unreachable"))
}

/// 머리와, 머리 뒤에 이미 읽은 것.
fn read_head(mut s: &TcpStream) -> Option<(Vec<u8>, Vec<u8>)> {
    let end = Instant::now() + HEAD_WAIT;
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let left = end.checked_duration_since(Instant::now())?;
        s.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        let n = s.read(&mut buf).ok().filter(|n| *n > 0)?;
        let from = got.len().saturating_sub(3);
        got.extend_from_slice(&buf[..n]);
        if let Some(i) = got[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = got.split_off(from + i + 4);
            return Some((got, rest));
        }
        if got.len() > HEAD_MAX {
            return None;
        }
    }
}

/// `이름:포트`. 포트가 없으면 `usual`.
fn authority(a: &str, usual: Option<u16>) -> Option<(String, u16)> {
    let (name, port) = match a.rsplit_once(':') {
        // `[::1]` 의 콜론은 포트가 아니다.
        Some((n, p)) if !p.ends_with(']') => (n, p.parse().ok()?),
        _ => (a, usual?),
    };
    // 괄호 없는 IPv6 는 포트와 가릴 수 없다.
    let plain = !name.contains(':') || (name.starts_with('[') && name.ends_with(']'));
    (!name.is_empty() && plain).then(|| (name.to_owned(), port))
}

fn wanted(head: &[u8]) -> Option<Wanted> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Request::new(&mut headers);
    if !r.parse(head).ok()?.is_complete() {
        return None;
    }
    let (method, path) = (r.method?, r.path?);
    if method == "CONNECT" {
        let (name, port) = authority(path, None)?;
        return Some(Wanted {
            name,
            port,
            first: Vec::new(),
            tunnel: true,
        });
    }
    let scheme = path.get(..7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let rest = &path[7..];
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (at, path) = rest.split_at(cut);
    let (name, port) = authority(at, Some(80))?;
    // 판정한 곳과 서버가 읽는 이름이 같게 `Host` 는 새로 쓴다. 한 연결에 요청 하나만 보내게 한다.
    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut first =
        format!("{method} {slash}{path} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n")
            .into_bytes();
    for h in r.headers.iter() {
        let drop = ["host", "connection", "keep-alive"]
            .iter()
            .any(|k| h.name.eq_ignore_ascii_case(k))
            || h.name.to_ascii_lowercase().starts_with("proxy-");
        if !drop {
            first.extend_from_slice(h.name.as_bytes());
            first.extend_from_slice(b": ");
            first.extend_from_slice(h.value);
            first.extend_from_slice(b"\r\n");
        }
    }
    first.extend_from_slice(b"\r\n");
    Some(Wanted {
        name,
        port,
        first,
        tunnel: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_names_one_place() {
        let w = wanted(b"CONNECT a.example.com:443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(
            (w.name.as_str(), w.port, w.tunnel),
            ("a.example.com", 443, true)
        );
        let w = wanted(b"CONNECT [2606::1]:443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(w.name, "[2606::1]");
        let w = wanted(
            b"GET http://a.example.com/x?y HTTP/1.1\r\nHost: b.example.com\r\nProxy-Authorization: z\r\nAccept: */*\r\n\r\n",
        )
        .unwrap();
        assert_eq!((w.name.as_str(), w.port), ("a.example.com", 80));
        assert_eq!(
            String::from_utf8(w.first).unwrap(),
            "GET /x?y HTTP/1.1\r\nHost: a.example.com\r\nConnection: close\r\nAccept: */*\r\n\r\n"
        );
        for bad in [
            "CONNECT a.example.com HTTP/1.1\r\n\r\n",
            "CONNECT ::1:443 HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: a.example.com\r\n\r\n",
            "GET ftp://a.example.com/ HTTP/1.1\r\n\r\n",
            "GET http:///x HTTP/1.1\r\n\r\n",
        ] {
            assert_eq!(wanted(bad.as_bytes()), None, "{bad}");
        }
        // 이름의 꼴은 `Host` 가 본다.
        let w = wanted(b"GET http://me@a.example.com/ HTTP/1.1\r\n\r\n").unwrap();
        assert!(Host::new(&w.name, w.port, TURN_SENDS, Seen::New).is_err());
    }

    #[test]
    fn only_listed_names_over_tls_are_registries() {
        assert_eq!(seen("registry.npmjs.org", 443), Seen::Registry);
        assert_eq!(seen("registry.npmjs.org", 80), Seen::New);
        assert_eq!(seen("registry.npmjs.org.example.com", 443), Seen::New);
    }
}
