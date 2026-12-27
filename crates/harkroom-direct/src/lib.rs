//! 서버와의 직접 연결(iroh) 가운데 맥 오퍼레이터와 폰 앱이 같이 쓰는 것 — 붙기, 지켜보기, 앱 입구([`entry`]).
//!
//! - **데이터는 직접(IP) 길로만 보낸다.** 릴레이만 남으면 닫는다.
//! - **침묵을 먼저 본다.** QUIC 은 직접 길을 버린 뒤에(15초) 보내던 것을 릴레이로 다시 보낸다. 그 전에 [`CUT_AFTER`] 에서 닫는다.
//! - 등록·키 보관·https 로 돌아가기는 쓰는 쪽의 몫이다.
use iroh::endpoint::{Connection, ConnectionError, PortmapperConfig, QuicTransportConfig, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub mod entry;
#[cfg(feature = "testkit")]
pub mod testkit;

/// 서버 `direct::ALPN` 과 같다.
pub const ALPN: &[u8] = b"harkroom/http/1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const DIRECT_WAIT: Duration = Duration::from_secs(30);
/// 경로를 들여다보는 간격 — 릴레이로 바뀐 것을 이만큼 안에 닫는다.
pub const LOOK_EVERY: Duration = Duration::from_millis(100);
/// 고른 길이 닫힌 뒤 다음 길이 정해질 때까지. 서버 `direct::CHOOSE_WAIT` 와 같다.
pub const CHOOSE_WAIT: Duration = Duration::from_secs(1);
/// 서버 `direct::RELAYS_MAX` 와 같다.
pub const RELAYS_MAX: usize = 5;

/// 길마다 살아 있음을 묻는 간격. 서버 `direct::PATH_KEEP_ALIVE` 와 같다.
pub const PATH_KEEP_ALIVE: Duration = Duration::from_secs(2);
/// 직접 길에서 이만큼 아무것도 못 받으면 새 요청을 싣지 않고, 기다리던 읽기는 https 로 다시 한다.
pub const DOUBT_AFTER: Duration = Duration::from_secs(5);
/// 이만큼이면 닫는다. 서버 `direct::CUT_AFTER` 와 같다. iroh 가 길을 버리는 15초보다 짧아야 한다.
pub const CUT_AFTER: Duration = Duration::from_secs(10);
/// 빈 스트림을 기다리는 시한. 서버가 받는 수가 찼으면 줄 서지 않고 https 로 간다.
pub const OPEN_WAIT: Duration = Duration::from_millis(250);
pub const HEAD_MAX: usize = 64 * 1024;

/// 서버가 준 릴레이 주소. https 만, 계정·쿼리·조각이 없는 것만 받는다 — 서버 `direct::parse_relay` 와 같은 규칙이고, 서버를 믿고 건너뛰지
/// 않는다. 오류 글에 주소를 싣지 않는다.
pub fn relay_url(raw: &str) -> Result<RelayUrl, String> {
    let u: RelayUrl = raw.parse().map_err(|_| "릴레이 주소의 꼴이 틀렸다")?;
    let plain = u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none();
    if u.scheme() != "https" || u.host_str().is_none() || raw.contains([',', '@']) || !plain {
        return Err("릴레이 주소는 계정·쿼리 없는 https 여야 한다".into());
    }
    Ok(u)
}

/// 지금 나가는 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Direct,
    /// 고른 길이 없다. 고른 길이 닫히면 iroh 가 다음 길을 고르기 전까지 잠깐 이렇다.
    Choosing,
    NotDirect,
}

pub fn route(c: &Connection) -> Route {
    match c.paths().iter().find(|p| p.is_selected()) {
        Some(p) if matches!(p.remote_addr(), TransportAddr::Ip(_)) => Route::Direct,
        Some(_) => Route::NotDirect,
        None => Route::Choosing,
    }
}

pub fn is_direct(c: &Connection) -> bool {
    route(c) == Route::Direct
}

/// 고른 길이 없으면 정해질 때까지 [`CHOOSE_WAIT`] 만 기다린다. 직접 길이 섰는지 돌려준다.
pub async fn settled(look: impl Fn() -> Route) -> bool {
    let until = Instant::now() + CHOOSE_WAIT;
    loop {
        match look() {
            Route::Direct => return true,
            Route::NotDirect => return false,
            Route::Choosing if Instant::now() >= until => return false,
            Route::Choosing => tokio::time::sleep(LOOK_EVERY).await,
        }
    }
}

/// 서버 `direct::CLOSE_*` 와 같은 코드.
pub fn cut_reason(e: &ConnectionError) -> &'static str {
    match e {
        ConnectionError::TimedOut => "timed_out",
        ConnectionError::ApplicationClosed(a) => match a.error_code.into_inner() {
            1 => "server_revoked",
            2 => "server_saw_relay",
            3 => "server_replaced",
            4 => "server_saw_no_direct",
            5 => "server_heard_nothing",
            _ => "server_closed",
        },
        _ => "closed",
    }
}

pub fn builder(key: SecretKey, relays: RelayMode) -> iroh::endpoint::Builder {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .keep_alive_interval(Duration::from_secs(5))
        .default_path_keep_alive_interval(PATH_KEEP_ALIVE)
        .build();
    Endpoint::builder(presets::Minimal)
        .portmapper_config(PortmapperConfig::Disabled)
        .relay_mode(relays)
        .secret_key(key)
        .transport_config(transport)
}

/// 붙고 직접 경로가 설 때까지 기다린다. 서지 않으면 닫는다. 서버는 릴레이 하나에만 붙어 있고 그것이 바뀔 수 있어 모두로 부른다.
pub async fn dial(
    ep: &Endpoint,
    id: EndpointId,
    relays: &[RelayUrl],
) -> Result<Connection, &'static str> {
    let relays = relays.iter().cloned().map(TransportAddr::Relay);
    let to = EndpointAddr::from_parts(id, relays);
    let c = tokio::time::timeout(CONNECT_TIMEOUT, ep.connect(to, ALPN))
        .await
        .map_err(|_| "no_answer")?
        .map_err(|_| "refused")?;
    let until = Instant::now() + DIRECT_WAIT;
    while !is_direct(&c) {
        if c.close_reason().is_some() || Instant::now() > until {
            c.close(0u32.into(), b"no direct path");
            return Err("no_direct_path");
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    Ok(c)
}

#[derive(Debug, Clone, Default)]
pub enum State {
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
pub async fn hold(c: &Connection, tx: &watch::Sender<State>) -> &'static str {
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

pub fn is_read(method: &str) -> bool {
    matches!(method, "GET" | "HEAD")
}

/// 이 연결을 더 믿을 수 없을 때까지 기다린다. 읽기는 조용해지기만 해도 https 로 다시 할 수 있어 먼저 놓는다.
pub async fn lost(mut state: watch::Receiver<State>, c: &Connection, read: bool) {
    let id = c.stable_id();
    let gone = |s: &State| match s {
        State::Off => true,
        State::Doubt(c) => read || c.stable_id() != id,
        State::Up(c) => c.stable_id() != id,
    };
    let _ = state.wait_for(gone).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_counted_from_the_last_packet_on_any_direct_path() {
        let m = |v: &[(&str, u64)]| -> HashMap<String, u64> {
            v.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect()
        };
        let mut h = Heard::new();
        let old = Instant::now().checked_sub(Duration::from_secs(7)).unwrap();
        h.seen = m(&[("0", 5)]);
        h.at = old;
        assert!(h.note(m(&[("0", 5)])) >= Duration::from_secs(7));
        // 길이 닫혀 사라진 것은 들은 것이 아니다.
        assert!(h.note(m(&[])) >= Duration::from_secs(7));
        assert!(h.note(m(&[("1", 1)])) < Duration::from_secs(1));
    }
}
