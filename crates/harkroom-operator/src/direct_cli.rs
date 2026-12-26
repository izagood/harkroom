//! `harkroom-operator direct <register|status|test|forget> <baseUrl> [--minutes n] [--home <dir>] [--app-data <dir>]` — 서버와
//! 바로 이어지는 길(iroh)의 **시험판**. 사람이 터미널에서 칠 때만 돈다. 상주 오퍼레이터·앱의 요청은 지금처럼 https 로 간다.
//!
//! - 여기서 기기 키 등록은 `register` 를 칠 때만 한다. `test` 는 등록하지 않는다. 앱이 띄운 오퍼레이터는 처음 한 번 스스로 등록한다
//!   (`direct_link.rs`). 사람이 서버에서 폐기한 기기는 어느 쪽으로도 돌아오지 못하고, `forget` 으로 지운 것은 `register` 로 풀린다.
//! - 비밀 키는 이 커뮤니티의 `operator/secrets/direct-key.<hash16>`(0600). 오퍼레이터 토큰에서 만들어 내지 않는다.
//! - 서버 공개키·릴레이 주소는 붙을 때마다 https 로 새로 받는다. 공용 안내소·공유기 포트 열기·0-RTT 는 쓰지 않는다.
//! - **요청은 고른 경로가 직접(IP)일 때만 보낸다.** 릴레이로 바뀌면 바로 닫는다.
//! - 이 기기에 듣는 포트를 열지 않는다. 출력에 토큰·키·IP 를 싣지 않는다.
use crate::forward::Transport;
use crate::local_agents::LocalAgents;
use crate::register_cli::{check_url, default_app_data, register_root};
use harkroom_proto::direct_net::{Candidates, NetSeen};
use harkroom_roots::{community_root_hash, community_root_key};
use iroh::endpoint::{Connection, ConnectionError, PortmapperConfig, QuicTransportConfig, presets};
use iroh::unstable_net_report::{NetReport, Probe};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr, Watcher,
};
use ring::rand::SecureRandom;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub const USAGE: &str = "사용법: harkroom-operator direct <register|status|test|forget> <baseUrl> [--minutes <1~120>] [--home <dir>] [--app-data <dir>]";
/// 서버 `direct::ALPN` 과 같다.
const ALPN: &[u8] = b"harkroom/http/1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const DIRECT_WAIT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const SAMPLE_EVERY: Duration = Duration::from_secs(5);
/// 경로를 들여다보는 간격 — 릴레이로 바뀐 것을 이만큼 안에 닫는다.
pub(crate) const LOOK_EVERY: Duration = Duration::from_millis(100);
/// 고른 길이 닫힌 뒤 다음 길이 정해질 때까지. 서버 `direct::CHOOSE_WAIT` 와 같다.
const CHOOSE_WAIT: Duration = Duration::from_secs(1);
const RETRY_AFTER: Duration = Duration::from_secs(5);
const REPLY_MAX: usize = 64 * 1024;
/// 서버 `direct::RELAYS_MAX` 와 같다.
const RELAYS_MAX: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Register,
    Status,
    Test,
    Forget,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub verb: Verb,
    pub base_url: String,
    pub minutes: u64,
    pub home: Option<String>,
    pub app_data: Option<String>,
}

pub fn parse_args(argv: &[String]) -> Result<Args, String> {
    let verb = match argv.first().map(String::as_str) {
        Some("register") => Verb::Register,
        Some("status") => Verb::Status,
        Some("test") => Verb::Test,
        Some("forget") => Verb::Forget,
        _ => return Err(USAGE.to_string()),
    };
    let base = argv
        .get(1)
        .filter(|b| !b.is_empty() && !b.starts_with("--"))
        .ok_or_else(|| USAGE.to_string())?;
    check_url(base)?;
    let mut a = Args {
        verb,
        base_url: community_root_key(base).to_string(),
        minutes: 10,
        home: None,
        app_data: None,
    };
    let mut rest = argv[2..].iter();
    while let Some(name) = rest.next() {
        let v = rest
            .next()
            .cloned()
            .ok_or_else(|| format!("{name} 에 값이 없다"))?;
        match name.as_str() {
            "--minutes" => {
                a.minutes = v
                    .parse()
                    .ok()
                    .filter(|m| (1..=120).contains(m))
                    .ok_or("--minutes 는 1~120 이다")?;
            }
            "--home" => a.home = Some(v),
            "--app-data" => a.app_data = Some(v),
            _ => return Err(USAGE.to_string()),
        }
    }
    Ok(a)
}

// ── 기기 키 파일 ──────────────────────────────────────────────────────

pub(crate) fn key_file(root: &str, base_url: &str) -> PathBuf {
    Path::new(root)
        .join("operator")
        .join("secrets")
        .join(format!("direct-key.{}", community_root_hash(base_url, 16)))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 소문자 hex 64자. 파일이 없으면 `None`, 있는데 읽지 못하거나 틀리면 오류(조용히 새 키로 갈지 않는다).
pub(crate) fn read_key(file: &Path) -> Result<Option<SecretKey>, String> {
    let raw = match std::fs::read_to_string(file) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("기기 키를 읽지 못했다: {}", e.kind())),
    };
    let t = raw.trim_end();
    let mut b = [0u8; 32];
    let ok = t.len() == 64
        && t.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        && b.iter_mut().enumerate().all(|(i, x)| {
            u8::from_str_radix(&t[2 * i..2 * i + 2], 16)
                .map(|v| *x = v)
                .is_ok()
        });
    if !ok {
        return Err("기기 키 파일의 꼴이 틀렸다 — `direct forget` 뒤 다시 등록한다".into());
    }
    Ok(Some(SecretKey::from_bytes(&b)))
}

pub(crate) fn create_key(file: &Path) -> Result<SecretKey, String> {
    let mut b = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| "난수를 얻지 못했다")?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(file)
        .map_err(|e| format!("기기 키를 쓰지 못했다: {}", e.kind()))?;
    writeln!(f, "{}", hex(&b))
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("기기 키를 쓰지 못했다: {}", e.kind()))?;
    Ok(SecretKey::from_bytes(&b))
}

// ── 서버(https) ───────────────────────────────────────────────────────

/// 서버 `operator_device_key::signed_message` 와 같은 글.
fn signed_message(operator_id: &str, nonce: &str, public_key: &str) -> Vec<u8> {
    format!("harkroom-operator-device-key/v1\n{operator_id}\n{nonce}\n{public_key}").into_bytes()
}

pub(crate) struct Api<'a> {
    pub t: &'a dyn Transport,
    pub base: &'a str,
    pub token: &'a str,
}

impl Api<'_> {
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let url = format!("{}{path}", self.base.trim_end_matches('/'));
        let mut headers = vec![(
            "authorization".to_string(),
            format!("Bearer {}", self.token),
        )];
        if body.is_some() {
            headers.push(("content-type".into(), "application/json".into()));
        }
        let r = self
            .t
            .send(
                method,
                &url,
                &headers,
                body.map(|b| b.to_string().into_bytes()),
            )
            .map_err(|e| format!("서버에 닿지 않는다: {e}"))?;
        let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        if (200..300).contains(&r.status) {
            return Ok(v);
        }
        let code = v
            .pointer("/error/code")
            .or_else(|| v.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("-");
        Err(format!("서버가 거절했다({} {code})", r.status))
    }

    pub fn device_key(&self) -> Result<Value, String> {
        self.call("GET", "/operators/self/device-key", None)
    }
}

/// `auto` 는 앱이 띄운 오퍼레이터가 스스로 하는 등록이다. 서버가 한 번도 키를 둔 적 없는 기기만 받는다.
pub(crate) fn register(api: &Api<'_>, key: &SecretKey, auto: bool) -> Result<(), String> {
    let me = api.call("GET", "/operators/self", None)?;
    let op = me
        .get("id")
        .or_else(|| me.get("operatorId"))
        .and_then(Value::as_str)
        .ok_or("서버 답에 오퍼레이터 id 가 없다")?;
    let c = api.call("POST", "/operators/self/device-key/challenge", None)?;
    let nonce = c
        .get("nonce")
        .and_then(Value::as_str)
        .ok_or("서버 답에 1회용 값이 없다")?;
    let public = key.public().to_string();
    let sig = key.sign(&signed_message(op, nonce, &public));
    let mut body =
        json!({ "publicKey": public, "nonce": nonce, "signature": hex(&sig.to_bytes()) });
    if auto {
        body["auto"] = json!(true);
    }
    api.call("PUT", "/operators/self/device-key", Some(body))
        .map(|_| ())
}

/// 붙는 데 필요한 값. 서버가 직접 연결을 켰고 이 기기의 키가 지금 유효할 때만 나온다.
/// 릴레이는 하나 이상이다. 옛 서버는 `relayUrl` 하나만 준다.
pub(crate) fn target(view: &Value, mine: &str) -> Result<(EndpointId, Vec<RelayUrl>), String> {
    if view.get("publicKey").and_then(Value::as_str) != Some(mine) {
        return Err("이 기기 키가 서버에 등록돼 있지 않다(폐기됐거나 다른 키) — `direct register` 로 등록한다".into());
    }
    let d = view.get("direct").filter(|d| d.is_object()).ok_or(
        "서버가 직접 연결을 받지 않는다(서버 설정이 꺼졌거나 이 기기의 소유자가 관리자가 아니다)",
    )?;
    let get = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("");
    let id = get("serverPublicKey")
        .parse()
        .map_err(|_| "서버 공개키의 꼴이 틀렸다")?;
    let many = d.get("relayUrls").and_then(Value::as_array);
    let raw = match many.filter(|a| !a.is_empty()) {
        Some(a) => a.iter().map(|v| v.as_str().unwrap_or("")).collect(),
        None => vec![get("relayUrl")],
    };
    let relays = raw
        .into_iter()
        .take(RELAYS_MAX)
        .map(relay_url)
        .collect::<Result<_, _>>()?;
    Ok((id, relays))
}

/// 서버가 준 릴레이 주소. https 만, 계정·쿼리·조각이 없는 것만 받는다 — 서버 `direct::parse_relay` 와 같은 규칙이고, 서버를 믿고 건너뛰지
/// 않는다. 오류 글에 주소를 싣지 않는다.
fn relay_url(raw: &str) -> Result<RelayUrl, String> {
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

// ── 직접 연결 ─────────────────────────────────────────────────────────

/// 지금 나가는 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Direct,
    /// 고른 길이 없다. 고른 길이 닫히면 iroh 가 다음 길을 고르기 전까지 잠깐 이렇다.
    Choosing,
    NotDirect,
}

pub(crate) fn route(c: &Connection) -> Route {
    match c.paths().iter().find(|p| p.is_selected()) {
        Some(p) if matches!(p.remote_addr(), TransportAddr::Ip(_)) => Route::Direct,
        Some(_) => Route::NotDirect,
        None => Route::Choosing,
    }
}

pub(crate) fn is_direct(c: &Connection) -> bool {
    route(c) == Route::Direct
}

/// 고른 길이 없으면 정해질 때까지 [`CHOOSE_WAIT`] 만 기다린다. 직접 길이 섰는지 돌려준다.
pub(crate) async fn settled(look: impl Fn() -> Route) -> bool {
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
pub(crate) fn cut_reason(e: &ConnectionError) -> &'static str {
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

/// 지금 열린 경로 가운데 릴레이로 나간 바이트.
fn relay_sent(c: &Connection) -> u64 {
    c.paths()
        .iter()
        .filter(|p| p.is_relay())
        .map(|p| p.stats().udp_tx.bytes)
        .sum()
}

pub(crate) fn builder(key: SecretKey, relays: RelayMode) -> iroh::endpoint::Builder {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .keep_alive_interval(Duration::from_secs(5))
        .default_path_keep_alive_interval(crate::direct_link::PATH_KEEP_ALIVE)
        .build();
    Endpoint::builder(presets::Minimal)
        .portmapper_config(PortmapperConfig::Disabled)
        .relay_mode(relays)
        .secret_key(key)
        .transport_config(transport)
}

async fn endpoint(key: SecretKey, relays: &[RelayUrl]) -> Result<Endpoint, String> {
    builder(key, RelayMode::custom(relays.iter().cloned()))
        .bind()
        .await
        .map_err(|_| "직접 연결을 준비하지 못했다".into())
}

/// 붙고 직접 경로가 설 때까지 기다린다. 서지 않으면 닫는다. 서버는 릴레이 하나에만 붙어 있고 그것이 바뀔 수 있어 모두로 부른다.
pub(crate) async fn dial(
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

/// 직접 경로로 `GET <path>`. 직접이 아니거나 길이 정해지지 않았으면 보내지 않는다.
async fn get(c: &Connection, host: &str, path: &str) -> Result<(u16, Duration), &'static str> {
    if !settled(|| route(c)).await {
        return Err("not_direct");
    }
    let at = Instant::now();
    let work = async {
        let (mut send, mut recv) = c.open_bi().await.map_err(|_| "stream")?;
        // 스트림을 기다리는 사이 길이 바뀌었을 수 있다. 여는 것만으로는 아무것도 나가지 않는다.
        if !is_direct(c) {
            return Err("not_direct");
        }
        let req = format!("GET {path} HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\r\n");
        send.write_all(req.as_bytes()).await.map_err(|_| "send")?;
        // 답을 다 읽은 뒤에 닫는다 — 먼저 닫으면 서버의 HTTP/1.1 이 상대가 떠난 것으로 보고 답하지 않는다.
        let b = recv.read_to_end(REPLY_MAX).await.map_err(|_| "read")?;
        let _ = send.finish();
        std::str::from_utf8(b.get(9..12).unwrap_or_default())
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or("reply")
    };
    let status = tokio::time::timeout(REQUEST_TIMEOUT, work)
        .await
        .map_err(|_| "timeout")??;
    Ok((status, at.elapsed()))
}

fn median(v: &mut [u64]) -> Option<u64> {
    v.sort_unstable();
    v.get(v.len() / 2).copied()
}

#[derive(Default)]
struct Tally {
    direct_ms: Vec<u64>,
    https_ms: Vec<u64>,
    https_failed: u64,
    longest: u64,
    cuts: Vec<Value>,
    failed_dials: u64,
    relay_sent: u64,
}

impl Tally {
    fn summary(mut self, minutes: u64) -> Value {
        json!({
            "event": "summary",
            "plannedSeconds": minutes * 60,
            "longestDirectSeconds": self.longest,
            "directSamples": self.direct_ms.len(),
            "directMedianMs": median(&mut self.direct_ms),
            "httpsSamples": self.https_ms.len(),
            "httpsMedianMs": median(&mut self.https_ms),
            "httpsFailed": self.https_failed,
            "failedConnects": self.failed_dials,
            "cuts": self.cuts,
            "relaySentBytes": self.relay_sent,
        })
    }
}

struct Plan {
    base: String,
    minutes: u64,
    id: EndpointId,
    relays: Vec<RelayUrl>,
}

async fn measure(
    ep: &Endpoint,
    https: Arc<dyn Transport>,
    p: &Plan,
    emit: &mut dyn FnMut(Value),
) -> Value {
    let host = p
        .base
        .split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("harkroom")
        .to_owned();
    let start = Instant::now();
    let end = start + Duration::from_secs(p.minutes * 60);
    let t = || start.elapsed().as_secs();
    let mut n = Tally::default();
    let net = Net::follow(ep, &p.relays);
    while Instant::now() < end {
        forget_offered();
        let at = Instant::now();
        let c = match dial(ep, p.id, &p.relays).await {
            Ok(c) => c,
            Err(why) => {
                n.failed_dials += 1;
                emit(
                    json!({ "event": "connect_failed", "t": t(), "reason": why, "net": net.view(ep) }),
                );
                tokio::time::sleep(RETRY_AFTER).await;
                continue;
            }
        };
        emit(
            json!({ "event": "direct", "t": t(), "tookMs": at.elapsed().as_millis() as u64,
            "net": net.view(ep) }),
        );
        let up = Instant::now();
        let (why, last_ok, sent) = hold(&c, &https, p, &host, end, start, &mut n, emit).await;
        let held = up.elapsed().as_secs();
        n.longest = n.longest.max(held);
        n.relay_sent += sent;
        if why != "done" {
            let cut = json!({ "event": "cut", "t": t(), "reason": why, "heldSeconds": held,
                "sinceLastReplyMs": last_ok.elapsed().as_millis() as u64 });
            emit(cut.clone());
            n.cuts.push(cut);
        }
    }
    n.summary(p.minutes)
}

/// 연결 하나를 붙들고 잰다. 돌려주는 것은 (끝난 까닭, 마지막 직접 답을 받은 때, 릴레이로 나간 바이트).
#[allow(clippy::too_many_arguments)]
async fn hold(
    c: &Connection,
    https: &Arc<dyn Transport>,
    p: &Plan,
    host: &str,
    end: Instant,
    start: Instant,
    n: &mut Tally,
    emit: &mut dyn FnMut(Value),
) -> (&'static str, Instant, u64) {
    let mut last_ok = Instant::now();
    let mut sent = relay_sent(c);
    let mut every = tokio::time::interval(SAMPLE_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // 길을 지켜보는 쪽이 재는 쪽보다 먼저다 — 재는 중에 릴레이로 바뀌어도 바로 닫는다.
        let gone = async {
            loop {
                if let Some(e) = c.close_reason() {
                    return cut_reason(&e);
                }
                if !settled(|| route(c)).await {
                    return match c.close_reason() {
                        Some(e) => cut_reason(&e),
                        None => "left_direct_path",
                    };
                }
                tokio::time::sleep(LOOK_EVERY).await;
            }
        };
        let sample = async {
            every.tick().await;
            let (h, url) = (https.clone(), format!("{}/healthz", p.base));
            let slow = tokio::task::spawn_blocking(move || {
                let at = Instant::now();
                let ok = h
                    .send("GET", &url, &[], None)
                    .is_ok_and(|r| r.status == 200);
                ok.then(|| at.elapsed())
            });
            let (d, s) = tokio::join!(get(c, host, "/healthz"), slow);
            (d, s.ok().flatten())
        };
        let (d, s) = tokio::select! {
            biased;
            why = gone => {
                c.close(0u32.into(), b"path is no longer direct");
                return (why, last_ok, sent);
            }
            () = tokio::time::sleep_until(end.into()) => {
                sent = sent.max(relay_sent(c));
                c.close(0u32.into(), b"done");
                return ("done", last_ok, sent);
            }
            r = sample => r,
        };
        sent = sent.max(relay_sent(c));
        let ms = |d: Duration| d.as_millis() as u64;
        match s {
            Some(x) => n.https_ms.push(ms(x)),
            None => n.https_failed += 1,
        }
        let direct = match d {
            Ok((200, x)) => {
                last_ok = Instant::now();
                n.direct_ms.push(ms(x));
                json!(ms(x))
            }
            Ok((code, _)) => json!(format!("status {code}")),
            Err(e) => json!(e),
        };
        emit(
            json!({ "event": "sample", "t": start.elapsed().as_secs(), "directMs": direct,
            "httpsMs": s.map(ms), "relaySentBytes": sent }),
        );
    }
}

// ── 망 진단 ───────────────────────────────────────────────────────────

/// 서버가 알려 온 주소 후보의 종류별 개수. iroh 가 값으로 내주지 않아 직접 길을 뚫을 때 내는 사건에서 센다. 주소는 세고 버린다.
static OFFERED: Mutex<Option<Candidates>> = Mutex::new(None);

fn offered() -> std::sync::MutexGuard<'static, Option<Candidates>> {
    OFFERED.lock().unwrap_or_else(|e| e.into_inner())
}

/// 새로 붙을 때 앞 연결에서 센 것을 지운다.
fn forget_offered() {
    *offered() = None;
}

/// `{198.51.100.7:4000, [2001:db8::1]:4000}` 꼴의 글에서 종류별로 센다.
fn count_addrs(text: &str) -> Candidates {
    let parts = text.split(|c: char| c == '{' || c == '}' || c == ',' || c.is_whitespace());
    Candidates::of(
        parts
            .filter_map(|p| p.parse::<std::net::SocketAddr>().ok())
            .map(|a| a.ip()),
    )
}

/// iroh 의 그 사건 하나만 듣는 구독자. 다른 기록은 받지도 남기지도 않는다.
struct OfferedEvents;

const OFFERED_EVENT: &str = "iroh::_events::qnt::init";

impl tracing::field::Visit for OfferedEvents {
    fn record_debug(&mut self, f: &tracing::field::Field, v: &dyn std::fmt::Debug) {
        if f.name() == "remote_candidates" {
            *offered() = Some(count_addrs(&format!("{v:?}")));
        }
    }
}

impl tracing::Subscriber for OfferedEvents {
    fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
        m.is_event() && m.target() == OFFERED_EVENT
    }
    fn event(&self, e: &tracing::Event<'_>) {
        e.record(&mut OfferedEvents);
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// 이 기기가 바깥 주소를 알아냈는지. 서버 `direct::note_report` 와 같은 규칙이다.
fn note_report(seen: &mut NetSeen, relays: &[RelayUrl], r: &NetReport) {
    seen.checked = true;
    seen.public_v4 = r.global_v4.is_some();
    seen.public_v6 = r.global_v6.is_some();
    seen.v4_port_varies = r.mapping_varies_by_dest_ipv4;
    for (probe, url, _) in r.relay_latency.iter() {
        let Some(at) = relays.iter().position(|u| u == url) else {
            continue;
        };
        match probe {
            Probe::QadIpv4 => seen.relays[at].udp_v4 = true,
            Probe::QadIpv6 => seen.relays[at].udp_v6 = true,
            Probe::Https => seen.relays[at].https = true,
            _ => {}
        }
    }
}

struct Net(watch::Receiver<NetSeen>);

impl Net {
    /// iroh 의 망 점검을 따라간다. 이 값을 버리거나 끝점이 닫히면 멈춘다.
    fn follow(ep: &Endpoint, relays: &[RelayUrl]) -> Self {
        let (tx, rx) = watch::channel(NetSeen::new(relays.iter().map(|u| u.domain())));
        let (relays, closed, mut reports) = (relays.to_vec(), ep.closed(), ep.net_report());
        tokio::spawn(async move {
            tokio::pin!(closed);
            let mut now = reports.get();
            loop {
                if let Some(r) = &now {
                    tx.send_modify(|s| note_report(s, &relays, r));
                }
                tokio::select! {
                    _ = &mut closed => return,
                    () = tx.closed() => return,
                    r = reports.updated() => match r {
                        Ok(r) => now = r,
                        Err(_) => return,
                    },
                }
            }
        });
        Self(rx)
    }

    /// `candidates` 는 이 기기가 내놓은 후보, `received` 는 서버가 알려 온 후보(아직 못 받았으면 `null`)다. IP 값은 없다.
    fn view(&self, ep: &Endpoint) -> Value {
        let mine = Candidates::of(ep.addr().ip_addrs().map(|a| a.ip()));
        let mut v = self.0.borrow().to_json(mine);
        v["received"] = json!(offered().map(Candidates::to_json));
        v
    }
}

// ── 들머리 ────────────────────────────────────────────────────────────

pub fn direct_main(
    argv: &[String],
    env: &dyn Fn(&str) -> Option<String>,
    out: &mut dyn Write,
) -> i32 {
    let https: Arc<dyn Transport> = Arc::new(crate::local_register::claim_transport());
    match parse_args(argv).and_then(|a| run(&a, env, https, out)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("direct: {e}");
            1
        }
    }
}

pub fn run(
    a: &Args,
    env: &dyn Fn(&str) -> Option<String>,
    https: Arc<dyn Transport>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let home = a
        .home
        .clone()
        .or_else(|| env("HOME"))
        .filter(|h| !h.is_empty())
        .ok_or("HOME 이 없다")?;
    let app_data = a
        .app_data
        .clone()
        .unwrap_or_else(|| default_app_data(env, &home));
    let root = register_root(&home, &a.base_url, &app_data)?;
    let token = LocalAgents::new(&root, &a.base_url)
        .operator_token()
        .ok_or("이 기기에 이 커뮤니티의 오퍼레이터가 등록돼 있지 않다")?;
    let api = Api {
        t: https.as_ref(),
        base: &a.base_url,
        token: &token,
    };
    let file = key_file(&root, &a.base_url);
    let mut say = |v: Value| {
        let _ = writeln!(out, "{v}").and_then(|()| out.flush());
    };
    match a.verb {
        Verb::Register => {
            let key = match read_key(&file)? {
                Some(k) => k,
                None => create_key(&file)?,
            };
            register(&api, &key, false)?;
            say(json!({ "event": "registered" }));
        }
        Verb::Forget => {
            api.call("DELETE", "/operators/self/device-key", None)?;
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("기기 키 파일을 지우지 못했다: {}", e.kind()));
                }
                _ => {}
            }
            say(json!({ "event": "forgotten" }));
        }
        Verb::Status => {
            let mine = read_key(&file)?.map(|k| k.public().to_string());
            let v = api.device_key()?;
            let theirs = v.get("publicKey").and_then(Value::as_str);
            say(json!({
                "event": "status",
                "registered": mine.is_some() && mine.as_deref() == theirs,
                "serverAccepts": v.get("direct").is_some_and(Value::is_object),
            }));
        }
        Verb::Test => {
            let key = read_key(&file)?.ok_or("기기 키가 없다 — `direct register` 를 먼저 한다")?;
            let (id, relays) = target(&api.device_key()?, &key.public().to_string())?;
            let plan = Plan {
                base: a.base_url.trim_end_matches('/').to_owned(),
                minutes: a.minutes,
                id,
                relays,
            };
            // 이 프로세스는 이 명령만 돈다. 이미 듣는 곳이 있으면 「받은 후보」 칸만 빈다.
            let _ = tracing::subscriber::set_global_default(OfferedEvents);
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| format!("런타임을 띄우지 못했다: {}", e.kind()))?;
            let sum = rt.block_on(async {
                let ep = endpoint(key, &plan.relays).await?;
                let sum = measure(&ep, https.clone(), &plan, &mut say).await;
                let _ = tokio::time::timeout(Duration::from_secs(3), ep.close()).await;
                Ok::<_, String>(sum)
            })?;
            rt.shutdown_timeout(Duration::from_secs(1));
            say(sum);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn args(v: &[&str]) -> Result<Args, String> {
        parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn arguments() {
        let a = args(&["test", "https://a.example.com/", "--minutes", "3"]).unwrap();
        assert_eq!((a.verb, a.minutes), (Verb::Test, 3));
        assert_eq!(a.base_url, "https://a.example.com");
        for bad in [
            &["test"][..],
            &["go", "https://a.example.com"],
            &["test", "ftp://a.example.com"],
            &["test", "https://a.example.com", "--minutes", "0"],
            &["test", "https://a.example.com", "--minutes"],
            &["test", "https://a.example.com", "--what", "1"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn key_file_is_private_and_never_silently_replaced() {
        let dir = std::env::temp_dir().join(format!("hk-direct-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("k");
        let _ = std::fs::remove_file(&f);
        assert!(read_key(&f).unwrap().is_none());
        let k = create_key(&f).unwrap();
        assert_eq!(read_key(&f).unwrap().unwrap().public(), k.public());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(create_key(&f).is_err(), "있는 키를 덮었다");
        for bad in ["", "ab", &"AB".repeat(32), &"é".repeat(32)] {
            std::fs::write(&f, bad).unwrap();
            assert!(read_key(&f).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 폐기됐거나 서버가 꺼 둔 기기는 붙을 곳을 얻지 못한다.
    #[test]
    fn target_needs_my_key_and_an_open_server() {
        let mine = SecretKey::from_bytes(&[1; 32]).public().to_string();
        let server = SecretKey::from_bytes(&[2; 32]).public().to_string();
        let direct = json!({ "serverPublicKey": server, "relayUrl": "https://relay.example.com" });
        let ok = json!({ "publicKey": mine, "direct": direct });
        let (id, relays) = target(&ok, &mine).unwrap();
        assert_eq!(id.to_string(), server);
        // 옛 서버: `relayUrl` 하나.
        assert_eq!(relays, ["https://relay.example.com".parse().unwrap()]);
        // 새 서버: `relayUrls` 를 모두, 준 순서대로.
        let many = |urls: Value| {
            let mut v = ok.clone();
            v["direct"]["relayUrls"] = urls;
            target(&v, &mine)
        };
        let two = json!(["https://b.example.com", "https://a.example.com"]);
        let hosts: Vec<_> = many(two)
            .unwrap()
            .1
            .iter()
            .map(|r| r.domain().unwrap().to_owned())
            .collect();
        assert_eq!(hosts, ["b.example.com", "a.example.com"]);
        assert_eq!(many(json!([])).unwrap().1, relays);
        assert!(many(json!(["https://a.example.com", 1])).is_err());
        for bad in [
            "http://relay.example.com",
            "http://127.0.0.1:9",
            "wss://relay.example.com",
            "https://me@relay.example.com",
            "https://me:pw@relay.example.com",
            "https://@relay.example.com",
            "https://relay.example.com/?token=x",
            "https://relay.example.com/#x",
            "https://a.example.com,https://b.example.com",
        ] {
            let e = many(json!(["https://a.example.com", bad])).unwrap_err();
            assert!(!e.contains("relay.example"), "오류 글에 주소가 실렸다: {e}");
        }
        for bad in [
            json!({ "publicKey": null, "direct": null }),
            json!({ "publicKey": server, "direct": direct }),
            json!({ "publicKey": mine, "direct": null }),
            json!({ "publicKey": mine, "direct": { "serverPublicKey": "x", "relayUrl": "https://relay.example.com" } }),
        ] {
            assert!(target(&bad, &mine).is_err(), "{bad}");
        }
    }

    /// 서버(`operator_device_key.rs` 의 `signed_message`)와 같은 글이어야 한다.
    #[test]
    fn signed_text_matches_the_server() {
        let src = include_str!("../../harkroom-server/src/core/operator_device_key.rs");
        assert!(src.contains(
            r#"format!("harkroom-operator-device-key/v1\n{operator_id}\n{nonce}\n{public_key}")"#
        ));
        assert_eq!(
            signed_message("op", "n", "k"),
            b"harkroom-operator-device-key/v1\nop\nn\nk"
        );
        let entrance = include_str!("../../harkroom-server/src/direct.rs");
        assert!(entrance.contains(r#"ALPN: &[u8] = b"harkroom/http/1""#));
        for (name, code, reason) in [
            ("REVOKED", 1u32, "server_revoked"),
            ("RELAYED", 2, "server_saw_relay"),
            ("REPLACED", 3, "server_replaced"),
            ("NO_DIRECT", 4, "server_saw_no_direct"),
            ("SILENT", 5, "server_heard_nothing"),
        ] {
            assert!(entrance.contains(&format!("CLOSE_{name}: u32 = {code};")));
            let e = ConnectionError::ApplicationClosed(iroh::endpoint::ApplicationClose {
                error_code: code.into(),
                reason: Default::default(),
            });
            assert_eq!(cut_reason(&e), reason);
        }
    }

    #[test]
    fn median_of_samples() {
        assert_eq!(median(&mut []), None);
        assert_eq!(median(&mut [9, 1, 5]), Some(5));
    }

    struct NoHttps;
    impl Transport for NoHttps {
        fn send(
            &self,
            _: &str,
            _: &str,
            _: &[(String, String)],
            _: Option<Vec<u8>>,
        ) -> Result<crate::forward::HttpReply, String> {
            Err("off".into())
        }
    }

    /// 길이 잠깐 비는 것은 릴레이로 바뀐 것이 아니다. 다만 길이 정해지기 전에는 직접이라고 하지 않는다.
    #[tokio::test]
    async fn an_empty_choice_is_waited_for_but_a_relay_is_not() {
        let start = Instant::now();
        let after = |ms: u64, then: Route| {
            move || {
                if start.elapsed() < Duration::from_millis(ms) {
                    Route::Choosing
                } else {
                    then
                }
            }
        };
        assert!(settled(after(300, Route::Direct)).await);
        assert!(start.elapsed() >= Duration::from_millis(300));
        assert!(!settled(after(500, Route::NotDirect)).await);
        let at = Instant::now();
        assert!(!settled(|| Route::NotDirect).await);
        assert!(
            at.elapsed() < LOOK_EVERY,
            "릴레이를 고른 것은 기다리지 않는다"
        );
        assert!(!settled(|| Route::Choosing).await);
        assert!(at.elapsed() >= CHOOSE_WAIT);
    }

    /// 기기(`[::1]`)와 서버(`127.0.0.1`)를 잇는 UDP 다리. 멈추면 직접 길만 죽고 릴레이는 남는다.
    pub(crate) async fn bridge(
        to: std::net::SocketAddr,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let front = tokio::net::UdpSocket::bind("[::1]:0").await.unwrap();
        let back = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = front.local_addr().unwrap();
        let h = tokio::spawn(async move {
            let (mut a, mut b) = (vec![0u8; 65536], vec![0u8; 65536]);
            let mut client = None;
            loop {
                tokio::select! {
                    Ok((n, from)) = front.recv_from(&mut a) => {
                        client = Some(from);
                        let _ = back.send_to(&a[..n], to).await;
                    }
                    Ok((n, _)) = back.recv_from(&mut b) => {
                        if let Some(c) = client { let _ = front.send_to(&b[..n], c).await; }
                    }
                }
            }
        });
        (at, h)
    }

    /// 직접 길이 죽고 릴레이만 남으면 이 기기가 스스로 닫는다. 이 시험의 서버는 끊지 않는다 — 서버 쪽 판정에 기대지 않는지 본다.
    #[tokio::test(flavor = "multi_thread")]
    async fn closes_when_only_the_relay_is_left() {
        let mut cfg = iroh_relay::server::ServerConfig::default();
        cfg.relay = Some(iroh_relay::server::RelayConfig::new(([127, 0, 0, 1], 0)));
        let rs = iroh_relay::server::Server::spawn(cfg).await.unwrap();
        let relay: RelayUrl = format!("http://{}", rs.http_addr().unwrap())
            .parse()
            .unwrap();
        // 서버는 IPv4, 기기는 IPv6 에만 붙인다. iroh 는 붙은 뒤 서로의 진짜 주소를 알려 새 길을 뚫는데, 둘이 같은
        // 주소 체계면 다리를 거치지 않는 직접 길이 서서 다리를 멈춰도 연결이 직접으로 남는다.
        let loopback = |key: u8, at: &str| {
            Endpoint::builder(presets::Minimal)
                .portmapper_config(PortmapperConfig::Disabled)
                .relay_mode(RelayMode::custom([relay.clone()]))
                .secret_key(SecretKey::from_bytes(&[key; 32]))
                .clear_ip_transports()
                .bind_addr(at)
                .unwrap()
        };
        let server = loopback(61, "127.0.0.1:0")
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), server.online())
            .await
            .unwrap();
        let (at, wire) = bridge(server.bound_sockets()[0]).await;
        // 릴레이로 먼저 붙으면 기기는 서버가 알린 주소로만 직접 길을 뚫는다 — 다리 주소도 알려야 다리로 선다.
        server.add_external_addr(at).await;
        let served = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (sv, count) = (server.clone(), served.clone());
        tokio::spawn(async move {
            let c = sv.accept().await.unwrap().await.unwrap();
            while let Ok((mut tx, mut rx)) = c.accept_bi().await {
                let mut b = [0u8; 512];
                let _ = rx.read(&mut b).await;
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = tx.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
                let _ = tx.finish();
            }
        });
        let ep = loopback(62, "[::1]:0").bind().await.unwrap();
        let to = EndpointAddr::new(server.id())
            .with_relay_url(relay.clone())
            .with_ip_addr(at);
        let c = ep.connect(to, ALPN).await.unwrap();
        for _ in 0..100 {
            if is_direct(&c) {
                break;
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
        assert!(is_direct(&c), "직접 경로가 서지 않았다");
        for p in c.paths().iter() {
            if let TransportAddr::Ip(to) = p.remote_addr() {
                assert_eq!(*to, at, "다리를 거치지 않는 직접 길이 섰다");
            }
        }

        let plan = Plan {
            base: "https://a.example.com".into(),
            minutes: 1,
            id: server.id(),
            relays: vec![relay],
        };
        let start = Instant::now();
        let mut n = Tally::default();
        let cut = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            wire.abort();
        });
        let https: Arc<dyn Transport> = Arc::new(NoHttps);
        let end = start + Duration::from_secs(60);
        let (why, _, _) = hold(
            &c,
            &https,
            &plan,
            "a.example.com",
            end,
            start,
            &mut n,
            &mut |_| {},
        )
        .await;
        cut.await.unwrap();
        eprintln!(
            "cut noticed after {:?}",
            start.elapsed() - Duration::from_secs(1)
        );
        assert_eq!(why, "left_direct_path", "{:?}", start.elapsed());
        assert!(!n.direct_ms.is_empty());
        assert!(c.close_reason().is_some(), "연결을 닫지 않았다");
        let before = served.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            get(&c, "a.example.com", "/healthz").await.unwrap_err(),
            "not_direct"
        );
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), before);
    }

    #[test]
    fn offered_addresses_are_counted_then_dropped() {
        let n = count_addrs("{198.51.100.7:4000, 10.0.0.1:1, [2001:db8::1]:4000}");
        assert_eq!((n.v4_public, n.v4_private, n.v6_global), (1, 1, 1));
        assert_eq!(count_addrs("{}"), Candidates::default());
    }

    /// 주소를 묻는 UDP 포트. `Blocked` 는 받기만 하고 답하지 않는다(막힌 망과 같다).
    enum Udp {
        Open,
        Blocked,
    }

    struct Relay {
        config: iroh::RelayConfig,
        _server: iroh_relay::server::Server,
        _hole: std::net::UdpSocket,
    }

    /// 이 기계 안의 릴레이. https 로는 늘 붙는다.
    async fn relay(udp: Udp) -> Relay {
        use iroh_relay::server::{QuicConfig, Server, testing};
        let local = std::net::Ipv4Addr::LOCALHOST;
        let mut cfg = iroh_relay::server::ServerConfig::default();
        cfg.relay = Some(testing::relay_config());
        cfg.quic = matches!(udp, Udp::Open).then(|| QuicConfig::new((local, 0)));
        let server = Server::spawn(cfg).await.unwrap();
        let hole = std::net::UdpSocket::bind((local, 0)).unwrap();
        let port = match server.quic_addr() {
            Some(a) => a.port(),
            None => hole.local_addr().unwrap().port(),
        };
        let url = format!("https://{}", server.https_addr().unwrap());
        Relay {
            config: iroh::RelayConfig::new(
                url.parse().unwrap(),
                Some(iroh_relay::RelayQuicConfig::new(port)),
            ),
            _server: server,
            _hole: hole,
        }
    }

    async fn on(relays: &[&Relay], key: u8) -> Endpoint {
        let map: iroh::RelayMap = relays.iter().map(|r| r.config.clone()).collect();
        builder(SecretKey::from_bytes(&[key; 32]), RelayMode::Custom(map))
            .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap()
    }

    /// 첫 망 점검이 끝난 뒤 알아낸 것.
    async fn checked(ep: &Endpoint, relays: &[&Relay]) -> NetSeen {
        let urls: Vec<_> = relays.iter().map(|r| r.config.url.clone()).collect();
        let mut net = Net::follow(ep, &urls);
        let done = net.0.wait_for(|s| s.checked);
        tokio::time::timeout(Duration::from_secs(20), done)
            .await
            .expect("망 점검이 끝나지 않았다")
            .unwrap()
            .clone()
    }

    /// 막힌 릴레이만 쓰면 바깥 주소를 모르고, 되는 릴레이를 하나 더하면 알아내고 직접 붙는다.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_working_relay_is_enough_to_learn_the_address_and_go_direct() {
        let (blocked, open) = (relay(Udp::Blocked).await, relay(Udp::Open).await);

        let alone = on(&[&blocked], 71).await;
        let seen = checked(&alone, &[&blocked]).await;
        assert!(!seen.public_v4, "막힌 릴레이로 주소를 알아냈다: {seen:?}");
        assert!(seen.relays[0].https && !seen.relays[0].udp_v4, "{seen:?}");
        alone.close().await;

        let both = [&blocked, &open];
        let (server, device) = (on(&both, 72).await, on(&both, 73).await);
        for ep in [&server, &device] {
            let seen = checked(ep, &both).await;
            assert!(
                seen.public_v4,
                "되는 릴레이가 있는데 주소를 모른다: {seen:?}"
            );
            assert!(!seen.relays[0].udp_v4 && seen.relays[1].udp_v4, "{seen:?}");
        }
        tokio::time::timeout(Duration::from_secs(10), server.online())
            .await
            .unwrap();
        let sv = server.clone();
        let accepted = tokio::spawn(async move { sv.accept().await.unwrap().await.unwrap() });
        let _ = tracing::subscriber::set_global_default(OfferedEvents);
        let urls = both.map(|r| r.config.url.clone());
        let c = dial(&device, server.id(), &urls).await.unwrap();
        assert!(is_direct(&c));
        let got = offered().expect("서버의 주소 후보를 세지 못했다");
        assert!(got.v4_public + got.v4_private > 0, "{got:?}");

        let line = Net::follow(&device, &urls).view(&device).to_string();
        assert!(!line.contains("127.0.0.1"), "기록에 주소가 실렸다: {line}");
        drop(accepted.await.unwrap());
    }

    /// 붙지도 못하는 릴레이가 섞여 있어도 살아 있는 릴레이로 붙는다.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dead_relay_in_the_list_does_not_block_the_dial() {
        let open = relay(Udp::Open).await;
        let server = on(&[&open], 74).await;
        tokio::time::timeout(Duration::from_secs(10), server.online())
            .await
            .unwrap();
        let sv = server.clone();
        tokio::spawn(async move {
            let mut kept = vec![];
            while let Some(i) = sv.accept().await {
                kept.push(i.await);
            }
        });
        let dead: RelayUrl = "https://127.0.0.1:9".parse().unwrap();
        let map: iroh::RelayMap = [open.config.clone(), dead.clone().into()]
            .into_iter()
            .collect();
        for (i, urls) in [
            vec![open.config.url.clone()],
            vec![open.config.url.clone(), dead.clone()],
        ]
        .into_iter()
        .enumerate()
        {
            let ep = builder(
                SecretKey::from_bytes(&[75 + i as u8; 32]),
                RelayMode::Custom(map.clone()),
            )
            .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
            .bind()
            .await
            .unwrap();
            let at = Instant::now();
            let r = dial(&ep, server.id(), &urls).await;
            eprintln!(
                "dial {} relays: {:?} in {:?}",
                urls.len(),
                r.as_ref().map(|_| ()),
                at.elapsed()
            );
            assert!(r.is_ok());
        }
    }
}
