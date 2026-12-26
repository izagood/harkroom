//! `harkroom-operator direct <register|status|test|forget> <baseUrl> [--minutes n] [--home <dir>] [--app-data <dir>]` — 서버와
//! 바로 이어지는 길(iroh)의 **시험판**. 사람이 터미널에서 칠 때만 돈다. 상주 오퍼레이터·앱의 요청은 지금처럼 https 로 간다.
//!
//! - **기기 키 등록은 `register` 를 칠 때만 한다.** `test` 는 등록하지 않는다 — 사람이 서버에서 키를 폐기했으면 다시 `register` 를
//!   치기 전에는 붙지 못한다(폐기가 저절로 되돌려지지 않는다).
//! - 비밀 키는 이 커뮤니티의 `operator/secrets/direct-key.<hash16>`(0600). 오퍼레이터 토큰에서 만들어 내지 않는다.
//! - 서버 공개키·릴레이 주소는 붙을 때마다 https 로 새로 받는다. 공용 안내소·공유기 포트 열기·0-RTT 는 쓰지 않는다.
//! - **요청은 고른 경로가 직접(IP)일 때만 보낸다.** 릴레이로 바뀌면 바로 닫는다.
//! - 이 기기에 듣는 포트를 열지 않는다. 출력에 토큰·키·IP 를 싣지 않는다.
use crate::forward::Transport;
use crate::local_agents::LocalAgents;
use crate::register_cli::{check_url, default_app_data, register_root};
use harkroom_roots::{community_root_hash, community_root_key};
use iroh::endpoint::{Connection, ConnectionError, PortmapperConfig, QuicTransportConfig, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr};
use ring::rand::SecureRandom;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const USAGE: &str = "사용법: harkroom-operator direct <register|status|test|forget> <baseUrl> [--minutes <1~120>] [--home <dir>] [--app-data <dir>]";
/// 서버 `direct::ALPN` 과 같다.
const ALPN: &[u8] = b"harkroom/http/1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const DIRECT_WAIT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const SAMPLE_EVERY: Duration = Duration::from_secs(5);
/// 경로를 들여다보는 간격 — 릴레이로 바뀐 것을 이만큼 안에 닫는다.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// 고른 길이 닫힌 뒤 다음 길이 정해질 때까지. 서버 `direct::CHOOSE_WAIT` 와 같다.
const CHOOSE_WAIT: Duration = Duration::from_secs(1);
const RETRY_AFTER: Duration = Duration::from_secs(5);
const REPLY_MAX: usize = 64 * 1024;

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

fn key_file(root: &str, base_url: &str) -> PathBuf {
    Path::new(root)
        .join("operator")
        .join("secrets")
        .join(format!("direct-key.{}", community_root_hash(base_url, 16)))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 소문자 hex 64자. 파일이 없으면 `None`, 있는데 읽지 못하거나 틀리면 오류(조용히 새 키로 갈지 않는다).
fn read_key(file: &Path) -> Result<Option<SecretKey>, String> {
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

fn create_key(file: &Path) -> Result<SecretKey, String> {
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

struct Api<'a> {
    t: &'a dyn Transport,
    base: &'a str,
    token: &'a str,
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

    fn device_key(&self) -> Result<Value, String> {
        self.call("GET", "/operators/self/device-key", None)
    }
}

fn register(api: &Api<'_>, key: &SecretKey) -> Result<(), String> {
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
    api.call(
        "PUT",
        "/operators/self/device-key",
        Some(json!({ "publicKey": public, "nonce": nonce, "signature": hex(&sig.to_bytes()) })),
    )
    .map(|_| ())
}

/// 붙는 데 필요한 값. 서버가 직접 연결을 켰고 이 기기의 키가 지금 유효할 때만 나온다.
fn target(view: &Value, mine: &str) -> Result<(EndpointId, RelayUrl), String> {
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
    let relay = get("relayUrl")
        .parse()
        .map_err(|_| "릴레이 주소의 꼴이 틀렸다")?;
    Ok((id, relay))
}

// ── 직접 연결 ─────────────────────────────────────────────────────────

/// 지금 나가는 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Direct,
    /// 고른 길이 없다. 고른 길이 닫히면 iroh 가 다음 길을 고르기 전까지 잠깐 이렇다.
    Choosing,
    NotDirect,
}

fn route(c: &Connection) -> Route {
    match c.paths().iter().find(|p| p.is_selected()) {
        Some(p) if matches!(p.remote_addr(), TransportAddr::Ip(_)) => Route::Direct,
        Some(_) => Route::NotDirect,
        None => Route::Choosing,
    }
}

fn is_direct(c: &Connection) -> bool {
    route(c) == Route::Direct
}

/// 고른 길이 없으면 정해질 때까지 [`CHOOSE_WAIT`] 만 기다린다. 직접 길이 섰는지 돌려준다.
async fn settled(look: impl Fn() -> Route) -> bool {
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
fn cut_reason(e: &ConnectionError) -> &'static str {
    match e {
        ConnectionError::TimedOut => "timed_out",
        ConnectionError::ApplicationClosed(a) => match a.error_code.into_inner() {
            1 => "server_revoked",
            2 => "server_saw_relay",
            3 => "server_replaced",
            4 => "server_saw_no_direct",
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

async fn endpoint(key: SecretKey, relay: RelayUrl) -> Result<Endpoint, String> {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .keep_alive_interval(Duration::from_secs(5))
        .build();
    Endpoint::builder(presets::Minimal)
        .portmapper_config(PortmapperConfig::Disabled)
        .relay_mode(RelayMode::custom([relay]))
        .secret_key(key)
        .transport_config(transport)
        .bind()
        .await
        .map_err(|_| "직접 연결을 준비하지 못했다".into())
}

/// 붙고 직접 경로가 설 때까지 기다린다. 서지 않으면 닫는다.
async fn dial(ep: &Endpoint, id: EndpointId, relay: RelayUrl) -> Result<Connection, &'static str> {
    let to = EndpointAddr::new(id).with_relay_url(relay);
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
    relay: RelayUrl,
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
    while Instant::now() < end {
        let at = Instant::now();
        let c = match dial(ep, p.id, p.relay.clone()).await {
            Ok(c) => c,
            Err(why) => {
                n.failed_dials += 1;
                emit(json!({ "event": "connect_failed", "t": t(), "reason": why }));
                tokio::time::sleep(RETRY_AFTER).await;
                continue;
            }
        };
        emit(json!({ "event": "direct", "t": t(), "tookMs": at.elapsed().as_millis() as u64 }));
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
            register(&api, &key)?;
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
            let (id, relay) = target(&api.device_key()?, &key.public().to_string())?;
            let plan = Plan {
                base: a.base_url.trim_end_matches('/').to_owned(),
                minutes: a.minutes,
                id,
                relay: relay.clone(),
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| format!("런타임을 띄우지 못했다: {}", e.kind()))?;
            let sum = rt.block_on(async {
                let ep = endpoint(key, relay).await?;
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
mod tests {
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
        assert_eq!(target(&ok, &mine).unwrap().0.to_string(), server);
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
    async fn bridge(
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
            relay,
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
}
