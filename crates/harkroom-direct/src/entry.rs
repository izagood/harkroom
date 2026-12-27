//! 앱이 직접 연결을 쓰는 입구. `127.0.0.1` 포트는 **앱(Rust)이 쥐고**, 받은 바이트를 오퍼레이터 소켓(0600·토큰)으로 넘겨준다. 여기서
//! 요청 하나를 검사해 직접 연결의 스트림 하나로 보낸다. 포트를 앱이 쥐므로 오퍼레이터가 죽어도 다른 프로그램이 그 번호를 잡지 못한다.
//!
//! - **앱의 요청만 받는다:** `Host` 가 앱의 포트, `Origin` 이 쓰는 쪽이 고른 규칙([`Origin`]), 경로 첫 칸이 앱이 만든 열쇠와 모두 맞아야 한다. 맞기 전에는 서버로
//!   한 바이트도 보내지 않고, 보낼 때는 열쇠 칸을 뗀다. 열쇠는 파일·로그·서버로 나가지 않는다.
//! - **오퍼레이터 토큰을 붙이지 않는다.** 로그인은 앱이 실은 머리 그대로다. 에이전트로 서는 머리와 프록시 머리는 뗀다.
//! - 직접 길이 [`STEADY`] 동안 이어졌을 때만 쓸 수 있다고 알리고, 끊기면 바로 거둔다.
//! - **보내지 않은 요청은 [`NOT_SENT`] 로 답한다** — 앱이 https 로 다시 보내도 두 번이 아니다. 보내기 시작한 뒤 끊기면 소켓을 통째로
//!   닫고, 답이 온전히 끝났으면 쓰는 쪽만 닫고 기다린다. 앱은 그 차이로 잘린 답을 가려 웹뷰 접속을 RST 로 끊는다.
use crate::{HEAD_MAX, OPEN_WAIT, State, is_direct, lost};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, watch};

/// 앱의 요청에 있어야 하는 `Origin`. **기본값을 두지 않는다** — 쓰는 쪽이 반드시 고른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// 웹뷰. `Origin` 이 정확히 이 값 하나여야 한다.
    Exactly(&'static str),
    /// 웹뷰가 아닌 앱. `Origin` 이 실려 있으면 거절한다.
    Absent,
}

impl Origin {
    fn admits(self, got: &[&[u8]]) -> bool {
        match self {
            Self::Exactly(o) => got == [o.as_bytes()],
            Self::Absent => got.is_empty(),
        }
    }

    fn cors(self) -> String {
        match self {
            Self::Exactly(o) => format!("access-control-allow-origin: {o}\r\nvary: origin\r\n"),
            Self::Absent => String::new(),
        }
    }
}

/// 서버로 아무것도 보내지 않았다는 답 머리. 데스크톱 `lib/api.ts`·`local_door.rs` 와 같다.
pub const NOT_SENT: &str = "x-harkroom-not-sent";
/// 직접 길이 이만큼 이어져야 앱에 알린다 — 붙자마자 끊기는 망에서 길이 오락가락하지 않게.
pub const STEADY: Duration = Duration::from_secs(10);
const HEAD_WAIT: Duration = Duration::from_secs(10);
const CONNS_MAX: usize = 64;

/// 직접 길을 쓸 수 있는지 알린다.
pub type Announce = Arc<dyn Fn(&Arc<Entry>, bool) + Send + Sync>;

/// 커뮤니티 하나의 입구.
pub struct Entry {
    state: watch::Receiver<State>,
    /// 커뮤니티 서버의 호스트.
    server: String,
    origin: Origin,
    rt: tokio::runtime::Handle,
    seats: Arc<Semaphore>,
}

struct Door {
    key: String,
    /// 앱 포트의 `Host` 값.
    here: String,
}

impl Entry {
    /// 직접 연결의 런타임 안에서 부른다.
    pub fn new(state: watch::Receiver<State>, server: String, origin: Origin) -> Arc<Self> {
        Arc::new(Self {
            state,
            server,
            origin,
            rt: tokio::runtime::Handle::current(),
            seats: Arc::new(Semaphore::new(CONNS_MAX)),
        })
    }

    /// 앱이 넘긴 접속 하나를 맡는다. `here`·`key` 는 앱이 연 포트와 열쇠다.
    #[cfg(unix)]
    pub fn serve(self: &Arc<Self>, stream: std::os::unix::net::UnixStream, here: &str, key: &str) {
        // 짧은 열쇠로는 열지 않는다.
        let Ok(seat) = self.seats.clone().try_acquire_owned() else {
            return;
        };
        if key.len() < 32 || stream.set_nonblocking(true).is_err() {
            return;
        }
        let (me, door) = (
            self.clone(),
            Door {
                key: key.to_owned(),
                here: here.to_owned(),
            },
        );
        self.rt.spawn(async move {
            if let Ok(s) = tokio::net::UnixStream::from_std(stream) {
                one(s, &me, &door).await;
            }
            drop(seat);
        });
    }
}

/// 직접 길을 따라 알리고 거둔다.
pub async fn run(entry: Arc<Entry>, steady: Duration, announce: Announce) {
    let mut state = entry.state.clone();
    loop {
        if state.wait_for(|s| matches!(s, State::Up(_))).await.is_err() {
            return;
        }
        let gone = async { state.wait_for(|s| matches!(s, State::Off)).await.is_err() };
        if let Ok(ended) = tokio::time::timeout(steady, gone).await {
            if ended {
                return;
            }
            continue;
        }
        announce(&entry, true);
        let ended = state.wait_for(|s| matches!(s, State::Off)).await.is_err();
        announce(&entry, false);
        if ended {
            return;
        }
    }
}

struct Asked {
    /// 서버로 보낼 머리.
    head: Vec<u8>,
    body: usize,
    read: bool,
    socket: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum No {
    /// 앱의 요청이 아니다. 까닭을 알리지 않는다.
    Stranger,
    Bad,
    /// 프리플라이트 — 여기서 답한다. 물은 머리 이름을 담는다.
    Preflight(String),
}

/// 넘기지 않는 머리. 연결에 묶인 것, 여기서 다시 쓰는 것, 앱이 실을 까닭이 없는 신원·프록시 머리.
fn dropped(name: &str) -> bool {
    const NAMES: [&str; 12] = [
        "host",
        "connection",
        "upgrade",
        "keep-alive",
        "te",
        "trailer",
        "content-length",
        "expect",
        "forwarded",
        "x-real-ip",
        "x-harkroom-agent",
        "proxy-connection",
    ];
    NAMES.iter().any(|n| name.eq_ignore_ascii_case(n))
        || name
            .get(..12)
            .is_some_and(|p| p.eq_ignore_ascii_case("x-forwarded-"))
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn judge(raw: &[u8], server: &str, origin: Origin, door: &Door) -> Result<Asked, No> {
    let mut slots = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Request::new(&mut slots);
    if !matches!(r.parse(raw), Ok(httparse::Status::Complete(_))) {
        return Err(No::Bad);
    }
    let all = |k: &str| -> Vec<&[u8]> {
        r.headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(k))
            .map(|h| h.value)
            .collect()
    };
    let path = r
        .path
        .and_then(|p| p.strip_prefix('/'))
        .and_then(|p| p.split_once('/'))
        .filter(|(key, _)| same(key.as_bytes(), door.key.as_bytes()))
        .map(|(_, rest)| rest);
    let (Some(path), true, true) = (
        path,
        all("host") == [door.here.as_bytes()],
        origin.admits(&all("origin")),
    ) else {
        return Err(No::Stranger);
    };
    let method = r.method.ok_or(No::Bad)?;
    if method == "OPTIONS" {
        let asked = all("access-control-request-headers");
        let names = std::str::from_utf8(asked.first().copied().unwrap_or(b"")).unwrap_or("");
        return Err(No::Preflight(names.to_owned()));
    }
    let body = match all("content-length").as_slice() {
        [] => 0,
        [one] => std::str::from_utf8(one)
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .ok_or(No::Bad)?,
        _ => return Err(No::Bad),
    };
    // 길이를 모르는 본문은 어디까지 옮길지 알 수 없다. 웹뷰는 늘 길이를 싣는다.
    if !all("transfer-encoding").is_empty() {
        return Err(No::Bad);
    }
    let socket = match all("upgrade").as_slice() {
        [] => false,
        [v] if v.eq_ignore_ascii_case(b"websocket") && method == "GET" && body == 0 => true,
        _ => return Err(No::Bad),
    };
    let mut head = format!("{method} /{path} HTTP/1.1\r\nhost: {server}\r\n").into_bytes();
    head.extend_from_slice(if socket {
        b"connection: Upgrade\r\nupgrade: websocket\r\n"
    } else {
        b"connection: close\r\n"
    });
    for h in r.headers.iter().filter(|h| !dropped(h.name)) {
        head.extend_from_slice(h.name.as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(h.value);
        head.extend_from_slice(b"\r\n");
    }
    let read = crate::is_read(method);
    if body > 0 || !read {
        head.extend_from_slice(format!("content-length: {body}\r\n").as_bytes());
    }
    head.extend_from_slice(b"\r\n");
    Ok(Asked {
        head,
        body,
        read,
        socket,
    })
}

/// 머리 끝까지 읽는다. (읽은 바이트, 머리 길이).
async fn read_head<S: AsyncRead + Unpin>(tcp: &mut S) -> Option<(Vec<u8>, usize)> {
    let mut buf = Vec::with_capacity(4096);
    loop {
        if tcp.read_buf(&mut buf).await.ok()? == 0 {
            return None;
        }
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return Some((buf, at + 4));
        }
        if buf.len() > HEAD_MAX {
            return None;
        }
    }
}

/// 답이 온전히 끝났다 — 쓰는 쪽만 닫고 앱이 닫을 때까지 잠깐 읽어 버린다.
async fn finish<S: AsyncRead + AsyncWrite + Unpin>(tcp: &mut S) {
    let _ = tcp.shutdown().await;
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::io::copy(tcp, &mut tokio::io::sink()),
    )
    .await;
}

async fn reply<S: AsyncRead + AsyncWrite + Unpin>(tcp: &mut S, status: &str, headers: &str) {
    let out =
        format!("HTTP/1.1 {status}\r\n{headers}content-length: 0\r\nconnection: close\r\n\r\n");
    let _ = tcp.write_all(out.as_bytes()).await;
    finish(tcp).await;
}

async fn one<S: AsyncRead + AsyncWrite + Unpin>(mut tcp: S, entry: &Entry, door: &Door) {
    let Ok(Some((buf, at))) = tokio::time::timeout(HEAD_WAIT, read_head(&mut tcp)).await else {
        return;
    };
    let cors = entry.origin.cors();
    let asked = match judge(&buf[..at], &entry.server, entry.origin, door) {
        Ok(a) => a,
        Err(No::Stranger) => return reply(&mut tcp, "403 Forbidden", "").await,
        Err(No::Bad) => return reply(&mut tcp, "400 Bad Request", "").await,
        Err(No::Preflight(names)) => {
            let allow = format!(
                "{cors}access-control-allow-methods: GET, HEAD, POST, PUT, PATCH, DELETE\r\n\
                 access-control-allow-headers: {names}\r\naccess-control-max-age: 600\r\n"
            );
            return reply(&mut tcp, "204 No Content", &allow).await;
        }
    };
    let up = match &*entry.state.borrow() {
        State::Up(c) if is_direct(c) => Some(c.clone()),
        _ => None,
    };
    let stream = match &up {
        Some(c) => match tokio::time::timeout(OPEN_WAIT, c.open_bi()).await {
            Ok(Ok(s)) => Some((c, s)),
            _ => None,
        },
        None => None,
    };
    let Some((c, (mut send, mut recv))) = stream.filter(|(c, _)| is_direct(c)) else {
        let h = format!("{cors}access-control-expose-headers: {NOT_SENT}\r\n{NOT_SENT}: 1\r\n");
        return reply(&mut tcp, "503 Service Unavailable", &h).await;
    };
    let done = tokio::select! {
        biased;
        () = lost(entry.state.clone(), c, asked.read && !asked.socket) => false,
        ok = pump(&mut tcp, &buf[at..], &asked, &mut send, &mut recv) => ok,
    };
    if done {
        let _ = send.finish();
        finish(&mut tcp).await;
    } else {
        let _ = send.reset(0u32.into());
        let _ = recv.stop(0u32.into());
    }
}

/// 요청을 보내면서 답을 옮긴다. 답이 끝까지 갔으면 참.
async fn pump<S: AsyncRead + AsyncWrite + Unpin>(
    tcp: &mut S,
    early: &[u8],
    asked: &Asked,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
) -> bool {
    let (mut from_app, mut to_app) = tokio::io::split(tcp);
    // 앱이 떠났을 때만 끝난다. 서버가 본문을 다 받지 않고 답할 수 있어(거절) 보내기 실패는 답 쪽이 판정한다.
    let up = async {
        let early = if asked.socket {
            early
        } else {
            &early[..early.len().min(asked.body)]
        };
        let left = (asked.body - early.len().min(asked.body)) as u64;
        let sent = async {
            send.write_all(&asked.head).await.ok()?;
            send.write_all(early).await.ok()?;
            if asked.socket {
                tokio::io::copy(&mut from_app, send).await.ok()
            } else {
                tokio::io::copy(&mut (&mut from_app).take(left), send)
                    .await
                    .ok()
            }
        }
        .await;
        match sent {
            None => std::future::pending().await,
            Some(n) if asked.socket || n < left => {}
            // 본문 뒤에는 올 것이 없다. 읽히면 앱이 요청을 거둔 것이다.
            Some(_) => {
                let _ = from_app.read(&mut [0u8; 1]).await;
            }
        }
    };
    tokio::select! {
        r = tokio::io::copy(recv, &mut to_app) => r.is_ok(),
        () = up => false,
    }
}

#[cfg(all(test, unix, feature = "testkit"))]
#[path = "entry_tests.rs"]
mod tests;
