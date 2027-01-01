//! 오퍼레이터 직접 연결 입구(iroh). https 입구 옆에 선 **두 번째 입구**이고, 같은 라우터를 부른다.
//!
//! - **기본은 꺼짐.** [`ENV_RELAY`] 가 비어 있으면 아무것도 열지 않는다. 주소가 있는데 비밀 키 파일이 없거나 열려 있으면 기동을 거절한다.
//! - 등록된 기기([`super::core::operator_device_key::ALLOWED_SQL`], 폰은 [`super::core::session_device_key::ALLOWED_SQL`])만 받는다. 중계로 온 시도는 악수 전에 공개키로 거르고,
//!   IP 로 온 시도는 주소를 확인(retry)한 뒤 악수 끝에서 거른다.
//! - **데이터는 직접 경로로만 오간다.** 고른 경로가 IP 가 아니면 요청을 받지 않고, 직접이던 연결이 중계로 바뀌면 끊는다.
//! - 기기 키는 로그인을 대신하지 않는다. 요청마다 지금과 같은 토큰을 본다. 로그인·가입·비밀번호 재설정은 이 입구로 받지 않는다.
//! - 폰의 연결은 그 키를 등록한 로그인 세션의 요청만 나른다([`carries`]).
//! - 요청에는 [`DirectPeer`] 가 실린다. 클라이언트 주소·감사·요청 수 제한이 이것을 먼저 본다. 들어온 `X-Forwarded-For` 는 지운다.
use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderName, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_core::Stream;
use harkroom_proto::direct_net::{Candidates, NetSeen};
use iroh::endpoint::{
    AfterHandshakeOutcome, Connection, EndpointHooks, Incoming, IncomingAddr, PathEvent,
    PortmapperConfig, QuicTransportConfig, RecvStream, SendStream, presets,
};
use iroh::unstable_net_report::{NetReport, Probe};
use iroh::{Endpoint, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr, Watcher};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, broadcast, watch};

/// 중계 주소. 비어 있으면 이 입구가 없다.
pub const ENV_RELAY: &str = "HARKROOM_DIRECT_RELAY_URL";
/// 더 쓸 중계 주소들(쉼표로 나눈다). [`ENV_RELAY`] 가 비어 있으면 이것도 보지 않는다. 따로 둔 까닭: 옛 서버로 되돌려도 [`ENV_RELAY`]
/// 하나로 그대로 뜬다.
pub const ENV_EXTRA: &str = "HARKROOM_DIRECT_EXTRA_RELAY_URLS";
/// iroh 는 바깥 주소를 앞 다섯 중계에만 묻는다.
const RELAYS_MAX: usize = 5;
/// 서버 비밀 키 파일(소문자 hex 64자).
pub const ENV_KEY_FILE: &str = "HARKROOM_DIRECT_KEY_FILE";
/// 한 스트림 = HTTP/1.1 연결 하나.
pub const ALPN: &[u8] = b"harkroom/http/1";

/// 악수가 끝나지 않은 연결의 상한(iroh 기본 65,536).
const PENDING_MAX: usize = 64;
/// 기기 하나의 연결 수. 넘으면 가장 오래된 것을 끊는다 — 망이 바뀐 기기의 새 연결을 막지 않게.
const CONNS_PER_DEVICE: usize = 2;
/// 오퍼레이터의 긴 폴(`inbox.poll` 25초)이 러너마다 하나씩 걸린다. 차면 오퍼레이터가 https 로 간다.
const STREAMS_PER_CONN: u32 = 128;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// 답 머리가 나올 때까지. 가장 긴 MCP 긴 폴(25초)보다 길다.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
/// 고른 길이 닫힌 뒤 다음 길이 정해질 때까지. 넘으면 직접이 아닌 것으로 보고 끊는다.
const CHOOSE_WAIT: Duration = Duration::from_secs(1);
/// 열린 길이 하나도 없을 때 직접 길이 돌아오기를 기다리는 한계. 기기가 옛 길을 닫았다는 소식이 새 길의 확인보다 먼저 오면
/// 이렇게 된다 — 빠진 패킷을 다시 보내면 곧 돌아온다. 길이 없는 동안은 아무것도 나가지 않는다. QUIC 도 이때 3초쯤 뒤 연결을 닫는다.
const EMPTY_WAIT: Duration = Duration::from_secs(3);
/// 직접 길에서 이만큼 아무것도 못 받으면 끊는다. iroh 는 15초에 길을 버리고 보내던 답을 중계로 다시 보내므로 그보다 먼저 닫는다.
/// 오퍼레이터 `direct_link::CUT_AFTER` 와 같다.
const CUT_AFTER: Duration = Duration::from_secs(10);
/// 길마다 살아 있음을 묻는 간격. 오퍼레이터 `direct_link::PATH_KEEP_ALIVE` 와 같다. 옛 오퍼레이터는 5초마다 묻지만 이쪽이 물은 것에 답한다.
const PATH_KEEP_ALIVE: Duration = Duration::from_secs(2);
/// iroh 기본값과 같고, 이보다 길게는 둘 수 없다.
const PATH_IDLE: Duration = Duration::from_secs(15);
/// 침묵을 재는 간격.
const LISTEN_EVERY: Duration = Duration::from_millis(500);
/// 허용 목록을 이만큼 못 읽으면 비우고 모두 끊는다.
const STALE_MAX: Duration = Duration::from_secs(180);

const LOAD_TIMEOUT: Duration = Duration::from_secs(10);

/// 시험이 줄여 넣을 수 있는 시한. 운영은 [`Timing::default`] 만 쓴다(env 로 바꾸는 길은 없다).
#[derive(Debug, Clone)]
pub struct Timing {
    /// 허용 목록을 다시 읽는 주기.
    pub recheck: Duration,
    /// 이 안에 직접 경로가 서지 않으면 끊는다.
    pub direct_wait: Duration,
    /// 연결의 유휴 한계와 살아 있음 신호 간격.
    pub idle: Duration,
    pub keep_alive: Duration,
    /// 경로 하나의 (유휴 한계, 살아 있음 신호 간격).
    pub path: (Duration, Duration),
    /// 직접 길의 침묵이 이만큼이면 끊는다.
    pub cut_after: Duration,
    /// 묶을 주소 하나. 비우면 iroh 기본(IPv4·IPv6 모든 주소)이다. 시험이 기기와 닿는 길을 하나로 묶을 때만 준다.
    pub bind: Option<SocketAddr>,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            recheck: Duration::from_secs(60),
            direct_wait: Duration::from_secs(30),
            idle: Duration::from_secs(15),
            keep_alive: Duration::from_secs(5),
            path: (PATH_IDLE, PATH_KEEP_ALIVE),
            cut_after: CUT_AFTER,
            bind: None,
        }
    }
}

/// 끊는 까닭(QUIC 닫기 코드).
pub const CLOSE_REVOKED: u32 = 1;
pub const CLOSE_RELAYED: u32 = 2;
pub const CLOSE_REPLACED: u32 = 3;
pub const CLOSE_NO_DIRECT: u32 = 4;
pub const CLOSE_SILENT: u32 = 5;

/// 붙은 기기. 둘은 폐기·감사·요청 수 제한의 단위가 다르므로 타입으로 가른다.
#[derive(Clone, PartialEq, Eq)]
pub enum Device {
    /// `operator` 행의 id.
    Operator(String),
    /// 폰. `id` 는 `session_device_key` 행의 id, `session` 은 그 키를 등록한 로그인 세션의 해시다.
    Phone { id: String, session: String },
}

impl Device {
    fn id(&self) -> &str {
        match self {
            Self::Operator(id) | Self::Phone { id, .. } => id,
        }
    }

    /// 요청 수 제한의 키.
    pub fn rate_key(&self) -> String {
        match self {
            Self::Operator(id) => format!("device:{id}"),
            Self::Phone { id, .. } => format!("phone:{id}"),
        }
    }

    fn actions(&self) -> (&'static str, &'static str) {
        match self {
            Self::Operator(_) => ("operator.direct.connected", "operator.direct.disconnected"),
            Self::Phone { .. } => ("phone.direct.connected", "phone.direct.disconnected"),
        }
    }
}

/// 세션 해시는 찍지 않는다.
impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Operator(id) => write!(f, "Operator({id})"),
            Self::Phone { id, .. } => write!(f, "Phone({id})"),
        }
    }
}

/// 이 입구로 온 요청의 상대. `ip` 는 직접 경로의 실제 주소이고, 모르면 비운다(가짜 값을 넣지 않는다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectPeer {
    pub device: Device,
    pub ip: Option<String>,
}

tokio::task_local! {
    static PEER: DirectPeer;
}

/// 지금 도는 요청이 이 입구로 왔으면 그 상대.
pub fn current_peer() -> Option<DirectPeer> {
    PEER.try_with(Clone::clone).ok()
}

/// 이 자격증명을 지금 길로 써도 되나. 폰의 연결은 **키를 등록한 그 세션**만 나른다 — 다른 세션·PAT·오퍼레이터 토큰은 안 된다.
/// 1회용 티켓은 `Authorization` 없이 오므로 티켓을 쓰는 곳(`/ws`·`/agent-attach`)이 따로 부른다.
pub fn carries(credential_hash: &str) -> bool {
    match current_peer().map(|p| p.device) {
        Some(Device::Phone { session, .. }) => session == credential_hash,
        _ => true,
    }
}

/// 폰의 연결로 온 요청이 다른 자격증명을 실었나. 싣지 않은 요청(`/healthz` 등)은 통과한다.
fn foreign_credential(device: &Device, headers: &axum::http::HeaderMap) -> bool {
    let Device::Phone { session, .. } = device else {
        return false;
    };
    headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .any(|v| {
            v.to_str()
                .ok()
                .and_then(|v| v.strip_prefix("Bearer "))
                .is_none_or(|t| crate::auth::hash_token(t) != *session)
        })
}

/// 요청이 시킨 일을 다른 task 로 띄울 때 상대를 옮긴다 — 감싸지 않으면 그 일이 적는 감사에서 기기·경로가 빠진다.
pub fn carry<F>(job: F) -> Pin<Box<dyn Future<Output = F::Output> + Send>>
where
    F: Future + Send + 'static,
{
    match current_peer() {
        Some(p) => Box::pin(PEER.scope(p, job)),
        None => Box::pin(job),
    }
}

/// 웹소켓으로 올라간 뒤의 일은 요청과 다른 task 에서 돈다 — 요청 안에서 `on_upgrade` 에 넘길 일을 이것으로 감싸 상대를 옮긴다.
pub fn carry_socket<S, F>(
    run: impl FnOnce(S) -> F + Send + 'static,
) -> impl FnOnce(S) -> Pin<Box<dyn Future<Output = F::Output> + Send>> + Send + 'static
where
    F: Future + Send + 'static,
{
    let peer = current_peer();
    move |socket| match peer {
        Some(p) => Box::pin(PEER.scope(p, run(socket))),
        None => Box::pin(run(socket)),
    }
}

/// 감사 `detail` 에 기기와 경로를 더한다. 객체가 아닌 값은 그대로 둔다. `audit_log` 에 직접 적는 곳도 모두 이것을 거친다.
///
/// 승인·위임장 기록은 이미 다른 뜻의 `via`(어느 입구로 승인했나)를 쓴다 — 그 값은 덮지 않고 경로를 `connectionVia` 에 적는다.
pub fn audit_detail(mut detail: Value) -> Value {
    if let (Some(p), Some(o)) = (current_peer(), detail.as_object_mut()) {
        let slot = if o.contains_key("via") {
            "connectionVia"
        } else {
            "via"
        };
        o.insert(slot.into(), json!("iroh"));
        let (key, id) = match &p.device {
            Device::Operator(id) => ("deviceOperatorId", id),
            Device::Phone { id, .. } => ("devicePhoneId", id),
        };
        o.insert(key.into(), json!(id));
    }
    detail
}

// ── 설정 ──────────────────────────────────────────────────────────────

pub struct Config {
    /// 비지 않는다. 첫째가 [`ENV_RELAY`] 다.
    relays: Vec<RelayUrl>,
    key: SecretKey,
}

fn parse_relay(name: &str, raw: &str) -> Result<RelayUrl, String> {
    // 쉼표가 든 호스트도 URL 로는 맞다 — 없는 중계를 조용히 기다리지 않게 여기서 막는다.
    if raw.contains(',') {
        return Err(format!("{name} takes one URL; put more in {ENV_EXTRA}"));
    }
    let u = url::Url::parse(raw).map_err(|_| format!("{name} is not a URL"))?;
    let local = u.host_str() == Some("127.0.0.1");
    if !(u.scheme() == "https" || (u.scheme() == "http" && local)) {
        return Err(format!("{name} must be https"));
    }
    // 중계 토큰·키를 주소에 싣지 않는다.
    if !u.username().is_empty() || u.password().is_some() || u.query().is_some() {
        return Err(format!("{name} must not carry credentials or a query"));
    }
    Ok(RelayUrl::from(u))
}

/// 소문자 hex 64자(끝 줄바꿈 하나 허용), 다른 사용자가 읽을 수 없는 파일. 오류 글에 내용을 싣지 않는다.
fn read_key(path: &str) -> Result<SecretKey, String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("{ENV_KEY_FILE}: {}", e.kind()))?;
    if !meta.is_file() || meta.permissions().mode() & 0o007 != 0 {
        return Err(format!(
            "{ENV_KEY_FILE} must be a file that other users cannot access"
        ));
    }
    let mut raw = zeroize::Zeroizing::new(
        std::fs::read_to_string(path).map_err(|e| format!("{ENV_KEY_FILE}: {}", e.kind()))?,
    );
    if raw.ends_with('\n') {
        raw.pop();
    }
    let mut key = zeroize::Zeroizing::new([0u8; 32]);
    let lower = raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !lower || hex::decode_to_slice(raw.as_str(), key.as_mut()).is_err() {
        return Err(format!("{ENV_KEY_FILE} must hold 64 lowercase hex digits"));
    }
    Ok(SecretKey::from_bytes(&key))
}

impl Config {
    /// 중계 주소가 비면 `Ok(None)` — 키 파일은 열어 보지도 않는다.
    pub fn parse(
        relay: Option<&str>,
        extra: Option<&str>,
        key_file: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let Some(relay) = relay.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        let mut relays = vec![parse_relay(ENV_RELAY, relay)?];
        let extra = extra.unwrap_or_default().split(',').map(str::trim);
        for raw in extra.filter(|v| !v.is_empty()) {
            let r = parse_relay(ENV_EXTRA, raw)?;
            if !relays.contains(&r) {
                relays.push(r);
            }
        }
        if relays.len() > RELAYS_MAX {
            return Err(format!(
                "{ENV_RELAY} and {ENV_EXTRA} take {RELAYS_MAX} relays at most"
            ));
        }
        let path = key_file
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("{ENV_RELAY} is set but {ENV_KEY_FILE} is not"))?;
        Ok(Some(Self {
            relays,
            key: read_key(path)?,
        }))
    }

    pub fn from_env() -> Result<Option<Self>, String> {
        let get = |k: &str| std::env::var(k).ok();
        Self::parse(
            get(ENV_RELAY).as_deref(),
            get(ENV_EXTRA).as_deref(),
            get(ENV_KEY_FILE).as_deref(),
        )
    }
}

// ── 이 프로세스의 입구 정보(오퍼레이터에게만 준다) ────────────────────

/// 오퍼레이터가 붙는 데 필요한 값 — 서버 공개키와 중계 주소.
#[derive(Debug, Clone)]
pub struct Info {
    pub public_key: String,
    relays: Vec<RelayUrl>,
    endpoint: Endpoint,
}

impl Info {
    /// 서버가 지금 붙어 있는 중계가 맨 앞이다. **서버는 중계 하나에만 붙어 있고 스스로 고르므로**, `relayUrl` 하나만 읽는 옛
    /// 오퍼레이터에게는 그것을 줘야 만난다. 새 오퍼레이터는 `relayUrls` 를 모두 쓴다.
    pub fn view(&self) -> Value {
        let mut relays = self.relays.clone();
        let home = self.endpoint.home_relay_status().get();
        if let Some(at) = home
            .iter()
            .find(|s| s.is_connected())
            .and_then(|s| relays.iter().position(|r| r == s.url()))
        {
            relays[..=at].rotate_right(1);
        }
        let relays: Vec<String> = relays.iter().map(ToString::to_string).collect();
        // `requests`: 이 서버는 침묵을 먼저 보고 끊고 모든 감사에 기기를 적는다 — 상주 오퍼레이터는 이것을 보고서야 요청을 옮긴다.
        json!({ "serverPublicKey": self.public_key, "relayUrl": relays[0], "relayUrls": relays, "requests": true })
    }
}

static PROCESS_INFO: OnceLock<Info> = OnceLock::new();

pub fn set_process_info(i: Info) {
    let _ = PROCESS_INFO.set(i);
}

pub fn process_info() -> Option<&'static Info> {
    PROCESS_INFO.get()
}

// ── 망 진단 ───────────────────────────────────────────────────────────

/// 이 서버가 바깥 주소를 알아냈는지와 내놓은 주소 후보의 개수. IP 값은 싣지 않는다.
struct Net {
    endpoint: Endpoint,
    seen: watch::Receiver<NetSeen>,
}

impl Net {
    fn view(&self) -> Value {
        self.seen.borrow().to_json(own_candidates(&self.endpoint))
    }
}

fn own_candidates(ep: &Endpoint) -> Candidates {
    Candidates::of(ep.addr().ip_addrs().map(SocketAddr::ip))
}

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

/// iroh 의 망 점검을 따라가고, 알아낸 것이 바뀔 때만 서버 로그에 한 줄 남긴다.
async fn follow_net(ep: Endpoint, relays: Vec<RelayUrl>, tx: watch::Sender<NetSeen>) {
    let mut reports = ep.net_report();
    let mut now = reports.get();
    loop {
        if let Some(r) = &now {
            let changed = tx.send_if_modified(|s| {
                let was = s.clone();
                note_report(s, &relays, r);
                *s != was
            });
            if changed {
                eprintln!("direct: net {}", tx.borrow().to_json(own_candidates(&ep)));
            }
        }
        tokio::select! {
            _ = ep.closed() => return,
            r = reports.updated() => match r {
                Ok(r) => now = r,
                Err(_) => return,
            },
        }
    }
}

// ── 받지 않는 길 ──────────────────────────────────────────────────────

/// 로그인·가입·첫 주인·비밀번호 재설정·오퍼레이터 등록 코드는 이 입구로 받지 않는다. 라우터는 경로 글자를 그대로 견주므로(`%` 를 풀지 않는다)
/// 여기서도 그대로 견준다. 코드 발급·폐기 길은 `{id}` 자리에 무엇이 와도 막는다.
pub fn refused(method: &Method, path: &str) -> bool {
    let _ = method; // 메서드와 상관없이 닫는다.
    const EXACT: [&str; 6] = [
        "/auth/login",
        "/auth/register",
        "/bootstrap",
        "/claim",
        "/auth/password-reset",
        "/operators/claim",
    ];
    EXACT.contains(&path)
        || (path.starts_with("/accounts/") && path.ends_with("/password-reset-code"))
}

/// 앞단 프록시가 붙이는 머리 — 이 입구에는 프록시가 없으니 들어온 것은 모두 상대가 지어낸 값이다.
const FORWARDED: [HeaderName; 5] = [
    HeaderName::from_static("x-forwarded-for"),
    HeaderName::from_static("x-forwarded-host"),
    HeaderName::from_static("x-forwarded-proto"),
    HeaderName::from_static("x-real-ip"),
    HeaderName::from_static("forwarded"),
];

/// 요청 하나를 라우터로 넘긴다. `addr` 은 직접 경로의 실제 주소다.
pub async fn dispatch(
    app: Router,
    mut req: Request<Body>,
    device: &Device,
    addr: SocketAddr,
) -> Response {
    if refused(req.method(), req.uri().path()) {
        return crate::directory::json_err(
            StatusCode::FORBIDDEN,
            "direct_not_allowed",
            "this route is not served on a direct connection",
        );
    }
    // 401 이 아니라 403 이다 — 앱이 로그아웃으로 읽지 않고 https 로 돌아가게.
    if foreign_credential(device, req.headers()) {
        return crate::directory::json_err(
            StatusCode::FORBIDDEN,
            "direct_session_mismatch",
            "this direct connection belongs to another sign-in",
        );
    }
    for h in &FORWARDED {
        req.headers_mut().remove(h);
    }
    let peer = DirectPeer {
        device: device.clone(),
        ip: Some(addr.ip().to_canonical().to_string()),
    };
    req.extensions_mut().insert(ConnectInfo(addr));
    req.extensions_mut().insert(peer.clone());
    let call = tower_service::Service::call(&mut app.into_service::<Body>(), req);
    match tokio::time::timeout(RESPONSE_TIMEOUT, PEER.scope(peer, call)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => match e {},
        Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
    }
}

// ── 허용 목록 ─────────────────────────────────────────────────────────

type Allowed = Arc<RwLock<HashMap<EndpointId, Device>>>;

/// DB 가 답 없이 멈춰도 [`STALE_MAX`] 판정이 돌도록 시한을 둔다.
async fn load(pool: &PgPool) -> Result<HashMap<EndpointId, Device>, sqlx::Error> {
    let read = async {
        let ops: Vec<(String, String)> =
            sqlx::query_as(crate::core::operator_device_key::ALLOWED_SQL)
                .fetch_all(pool)
                .await?;
        Ok::<_, sqlx::Error>((ops, load_phones(pool).await?))
    };
    let (ops, phones) = tokio::time::timeout(LOAD_TIMEOUT, read)
        .await
        .map_err(|_| sqlx::Error::PoolTimedOut)??;
    // 등록이 막지만, 같은 키가 양쪽에 있으면 오퍼레이터로 본다.
    Ok(phones
        .into_iter()
        .map(|(k, id, session)| (k, Device::Phone { id, session }))
        .chain(ops.into_iter().map(|(k, op)| (k, Device::Operator(op))))
        .filter_map(|(k, d)| {
            let mut b = [0u8; 32];
            hex::decode_to_slice(k, &mut b).ok()?;
            Some((EndpointId::from_bytes(&b).ok()?, d))
        })
        .collect())
}

/// 폰 표가 아직 없거나 읽을 권한이 없으면 폰만 받지 않는다 — 오퍼레이터까지 끊지 않게.
async fn load_phones(pool: &PgPool) -> Result<Vec<(String, String, String)>, sqlx::Error> {
    match sqlx::query_as(crate::core::session_device_key::ALLOWED_SQL)
        .fetch_all(pool)
        .await
    {
        Err(sqlx::Error::Database(e)) if matches!(e.code().as_deref(), Some("42P01" | "42501")) => {
            if !PHONES_UNREADABLE.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "direct: phones are not accepted, the read role cannot read session_device_key ({})",
                    e.code().unwrap_or_default()
                );
            }
            Ok(Vec::new())
        }
        Ok(rows) => {
            if PHONES_UNREADABLE.swap(false, Ordering::Relaxed) {
                eprintln!("direct: phones are accepted again");
            }
            Ok(rows)
        }
        r => r,
    }
}

/// 폰 표를 못 읽는 중인가 — 확인할 때마다가 아니라 바뀔 때만 로그에 남긴다.
static PHONES_UNREADABLE: AtomicBool = AtomicBool::new(false);

fn read<T>(l: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

fn lock<T>(l: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    l.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug)]
struct Gate(Allowed);

impl EndpointHooks for Gate {
    async fn after_handshake<'a>(&'a self, conn: &'a Connection) -> AfterHandshakeOutcome {
        if read(&self.0).contains_key(&conn.remote_id()) {
            AfterHandshakeOutcome::accept()
        } else {
            AfterHandshakeOutcome::Reject {
                error_code: CLOSE_REVOKED.into(),
                reason: b"unknown device".to_vec(),
            }
        }
    }
}

/// 거절은 줄마다 적지 않고 까닭별로 세어 1분에 한 줄로 묶는다.
#[derive(Default)]
struct Rejects(Mutex<BTreeMap<&'static str, u64>>);

impl Rejects {
    fn add(&self, why: &'static str) {
        *lock(&self.0).entry(why).or_default() += 1;
    }
    fn flush(&self) {
        let m = std::mem::take(&mut *lock(&self.0));
        if !m.is_empty() {
            eprintln!("direct: refused in the last period {m:?}");
        }
    }
}

struct Live {
    seq: u64,
    device: Device,
    conn: Connection,
}

struct Shared {
    app: Router,
    pool: PgPool,
    write: PgPool,
    allowed: Allowed,
    live: Mutex<HashMap<EndpointId, Vec<Live>>>,
    seq: AtomicU64,
    pending: Arc<Semaphore>,
    rejects: Rejects,
    direct_wait: Duration,
    cut_after: Duration,
    net: Net,
}

impl Shared {
    /// 목록에서 빠졌거나 주인이 바뀐 기기의 연결을 끊는다.
    fn drop_unlisted(&self) {
        let allowed = read(&self.allowed);
        for (id, conns) in lock(&self.live).iter() {
            for l in conns {
                if allowed.get(id) != Some(&l.device) {
                    l.conn.close(CLOSE_REVOKED.into(), b"device revoked");
                }
            }
        }
    }

    fn replace(&self, next: HashMap<EndpointId, Device>) {
        *self.allowed.write().unwrap_or_else(|e| e.into_inner()) = next;
        self.drop_unlisted();
    }
}

// ── 기동 ──────────────────────────────────────────────────────────────

pub struct Entrance {
    pub endpoint: Endpoint,
    pub info: Info,
}

impl Entrance {
    /// 연결을 정리하고 닫는다. 새 서버가 같은 키로 이미 떠 있을 수 있어 오래 붙잡지 않는다.
    pub async fn close(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(3), self.endpoint.close()).await;
    }
}

fn transport(t: &Timing) -> QuicTransportConfig {
    let (path_idle, path_keep_alive) = t.path;
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(STREAMS_PER_CONN.into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .keep_alive_interval(t.keep_alive)
        .max_idle_timeout(t.idle.try_into().ok())
        .default_path_max_idle_timeout(path_idle)
        .default_path_keep_alive_interval(path_keep_alive)
        .build()
}

/// `app` 은 https 입구가 쓰는 것과 같은 라우터다. `events` 로 폐기·역할 내림을 바로 따른다([`moves_allow_list`]).
pub async fn start(
    cfg: Config,
    app: Router,
    pool: PgPool,
    write: PgPool,
    events: broadcast::Receiver<Arc<Value>>,
    timing: Timing,
) -> Result<Entrance, String> {
    let allowed: Allowed = Arc::default();
    match load(&pool).await {
        Ok(m) => *allowed.write().unwrap_or_else(|e| e.into_inner()) = m,
        // 표가 아직 없거나 DB 가 늦으면 아무도 받지 않은 채 시작하고 다음 확인에서 채운다.
        Err(e) => eprintln!(
            "direct: allow list not loaded ({})",
            crate::db_trace::kind(&e)
        ),
    }
    let public_key = cfg.key.public().to_string();
    let mut builder = Endpoint::builder(presets::Minimal)
        .portmapper_config(PortmapperConfig::Disabled)
        .relay_mode(RelayMode::custom(cfg.relays.clone()))
        .secret_key(cfg.key)
        .alpns(vec![ALPN.to_vec()])
        .transport_config(transport(&timing))
        .hooks(Gate(allowed.clone()));
    if let Some(a) = timing.bind {
        builder = builder
            .clear_ip_transports()
            .bind_addr(a)
            .map_err(|e| format!("direct: bad bind address: {e}"))?;
    }
    let endpoint = builder
        .bind()
        .await
        .map_err(|e| format!("direct: endpoint did not start: {e}"))?;
    let info = Info {
        public_key,
        relays: cfg.relays.clone(),
        endpoint: endpoint.clone(),
    };
    let hosts = cfg.relays.iter().map(|u| u.domain());
    let (tx, seen) = watch::channel(NetSeen::new(hosts));
    tokio::spawn(follow_net(endpoint.clone(), cfg.relays, tx));
    let shared = Arc::new(Shared {
        app,
        pool,
        write,
        allowed,
        live: Mutex::default(),
        seq: AtomicU64::new(0),
        pending: Arc::new(Semaphore::new(PENDING_MAX)),
        rejects: Rejects::default(),
        direct_wait: timing.direct_wait,
        cut_after: timing.cut_after,
        net: Net {
            endpoint: endpoint.clone(),
            seen,
        },
    });
    tokio::spawn(follow(
        shared.clone(),
        events,
        timing.recheck,
        endpoint.clone(),
    ));
    let ep = endpoint.clone();
    tokio::spawn(async move {
        while let Some(incoming) = ep.accept().await {
            admit(&shared, incoming);
        }
    });
    Ok(Entrance { endpoint, info })
}

/// 허용 목록이 바뀌었을 수 있는 이벤트. 키·오퍼레이터 폐기는 `operator.changed`, 소유자의 역할 내림은 `grant.changed`,
/// 로그아웃처럼 세션이 끝나거나 폰 키가 바뀐 것은 `session.ended` 만 낸다.
fn moves_allow_list(e: &Value) -> bool {
    matches!(
        e.get("type").and_then(Value::as_str),
        Some("operator.changed" | "grant.changed" | "session.ended")
    )
}

/// 허용 목록을 따라간다 — [`moves_allow_list`] 가 오면 바로, 아니어도 주기마다.
async fn follow(
    sh: Arc<Shared>,
    mut events: broadcast::Receiver<Arc<Value>>,
    recheck: Duration,
    ep: Endpoint,
) {
    let mut tick = tokio::time::interval(recheck);
    let mut good = Instant::now();
    let mut open = true;
    loop {
        tokio::select! {
            _ = ep.closed() => return,
            _ = tick.tick() => sh.rejects.flush(),
            e = events.recv(), if open => match e {
                Ok(e) if moves_allow_list(&e) => {}
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => { open = false; continue }
            },
        }
        match load(&sh.pool).await {
            Ok(m) => {
                good = Instant::now();
                sh.replace(m);
            }
            Err(e) => {
                eprintln!(
                    "direct: allow list not refreshed ({})",
                    crate::db_trace::kind(&e)
                );
                if good.elapsed() > STALE_MAX {
                    sh.replace(HashMap::new());
                }
            }
        }
    }
}

/// 악수 전에 거른다. 여기서 기다리지 않는다 — 들어온 시도는 곧바로 받거나 버려서 쌓이지 않는다.
fn admit(sh: &Arc<Shared>, incoming: Incoming) {
    match incoming.remote_addr() {
        IncomingAddr::Relay { endpoint_id, .. } => {
            if !read(&sh.allowed).contains_key(&endpoint_id) {
                sh.rejects.add("unknown_device");
                return incoming.ignore();
            }
        }
        IncomingAddr::Ip(_) => {
            if !incoming.remote_addr_validated() {
                let _ = incoming.retry();
                return;
            }
        }
        _ => return incoming.ignore(),
    }
    let Ok(slot) = sh.pending.clone().try_acquire_owned() else {
        sh.rejects.add("too_many_pending");
        return incoming.ignore();
    };
    let sh = sh.clone();
    tokio::spawn(async move {
        // `Accepting` 을 끝까지 기다린다 — 0-RTT 로 넘어가지 않는다.
        let conn = match incoming.accept() {
            Ok(a) => tokio::time::timeout(HANDSHAKE_TIMEOUT, a).await,
            Err(_) => return sh.rejects.add("handshake"),
        };
        drop(slot);
        match conn {
            Ok(Ok(c)) => serve(sh, c).await,
            _ => sh.rejects.add("handshake"),
        }
    });
}

// ── 연결 하나 ─────────────────────────────────────────────────────────

/// 지금 고른 경로가 직접(IP)이면 그 주소.
pub fn direct_addr(c: &Connection) -> Option<SocketAddr> {
    c.paths()
        .iter()
        .find(|p| p.is_selected())
        .and_then(|p| match p.remote_addr() {
            TransportAddr::Ip(a) => Some(*a),
            _ => None,
        })
}

/// 지금 나가는 길.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Direct(SocketAddr),
    /// 열린 IP 길은 있으나 아직 고르지 않았다. 고른 길이 닫히면 iroh 가 다음 길을 고르기 전까지 잠깐 이렇다.
    Choosing,
    /// 열린 길이 하나도 없다.
    Empty,
    /// 중계를 골랐거나, 열린 길이 중계뿐이다.
    NotDirect,
}

impl Route {
    fn of(c: &Connection) -> Self {
        let paths = c.paths();
        if let Some(p) = paths.iter().find(|p| p.is_selected()) {
            return Self::to(p.remote_addr());
        }
        Self::unselected(paths.iter().map(|p| p.is_ip()))
    }
    /// 고른 길이 없을 때. `open` 은 열린 길마다 IP 길인지다.
    fn unselected(open: impl Iterator<Item = bool>) -> Self {
        open.fold(Self::Empty, |r, ip| match (r, ip) {
            (Self::Choosing, _) | (_, true) => Self::Choosing,
            _ => Self::NotDirect,
        })
    }
    fn to(a: &TransportAddr) -> Self {
        match a {
            TransportAddr::Ip(a) => Self::Direct(*a),
            _ => Self::NotDirect,
        }
    }
    fn addr(self) -> Option<SocketAddr> {
        match self {
            Self::Direct(a) => Some(a),
            _ => None,
        }
    }
}

/// [`settled`] 의 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Settled {
    /// 마지막으로 본 길.
    route: Route,
    /// 기다리는 사이 열린 길이 하나도 없던 때가 있었다.
    was_empty: bool,
}

/// 다음 길이 정해질 때까지 [`CHOOSE_WAIT`], 열린 길이 하나도 없었으면 [`EMPTY_WAIT`] 까지 기다린다(둘 다 처음부터 잰다).
/// 중계뿐이면 기다리지 않는다 — 기다리는 사이 답이 중계로 나가지 않게.
async fn settled(path: &mut watch::Receiver<Route>) -> Settled {
    let start = tokio::time::Instant::now();
    let mut was_empty = false;
    loop {
        let route = *path.borrow_and_update();
        was_empty |= route == Route::Empty;
        let now = Settled { route, was_empty };
        if matches!(route, Route::Direct(_) | Route::NotDirect) {
            return now;
        }
        let limit = if was_empty { EMPTY_WAIT } else { CHOOSE_WAIT };
        match tokio::time::timeout_at(start + limit, path.changed()).await {
            Ok(Ok(())) => {}
            _ => return now,
        }
    }
}

/// 직접 길에서 `limit` 동안 아무것도 못 받으면 끝난다. 중계로 받은 것은 세지 않는다. 오퍼레이터 `direct_link::Heard` 와 같은 규칙이다.
async fn silent(c: &Connection, limit: Duration) {
    let mut seen: HashMap<String, u64> = HashMap::new();
    let mut at = Instant::now();
    while at.elapsed() < limit {
        let now: HashMap<String, u64> = c
            .paths()
            .iter()
            .filter(|p| p.is_ip())
            .map(|p| (p.id().to_string(), p.stats().udp_rx.datagrams))
            .collect();
        if now
            .iter()
            .any(|(k, n)| *n > seen.get(k).copied().unwrap_or(0))
        {
            at = Instant::now();
        }
        seen = now;
        tokio::time::sleep(LISTEN_EVERY).await;
    }
}

/// 경로 종류별로 오간 바이트.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Bytes {
    pub direct: u64,
    pub relay: u64,
}

async fn next<S: Stream + Unpin>(s: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|cx| Pin::new(&mut *s).poll_next(cx)).await
}

/// 경로가 바뀔 때마다 `tx` 에 지금 주소를 넣고, 끝나면 경로별 바이트를 돌려준다.
async fn follow_paths(c: Connection, tx: watch::Sender<Route>) -> Bytes {
    let mut events = c.path_events();
    tx.send_replace(Route::of(&c));
    let weak = c.weak_handle();
    drop(c);
    let mut n = Bytes::default();
    while let Some(e) = next(&mut events).await {
        match e {
            PathEvent::Closed {
                remote_addr,
                last_stats,
                ..
            } => {
                let b = last_stats.udp_tx.bytes + last_stats.udp_rx.bytes;
                match remote_addr {
                    TransportAddr::Relay(_) => n.relay += b,
                    _ => n.direct += b,
                }
            }
            PathEvent::Selected { remote_addr, .. } => {
                tx.send_replace(Route::to(&remote_addr));
                continue;
            }
            _ => {}
        }
        if let Some(c) = weak.upgrade() {
            tx.send_replace(Route::of(&c));
        }
    }
    n
}

async fn audit(sh: &Shared, action: &str, device: &Device, ip: Option<String>, detail: Value) {
    crate::write::record_audit(
        &sh.write,
        crate::write::AuditEntry {
            action,
            actor_id: None,
            actor_handle: None,
            target: Some(device.id()),
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
}

async fn serve(sh: Arc<Shared>, conn: Connection) {
    let id = conn.remote_id();
    let Some(device) = read(&sh.allowed).get(&id).cloned() else {
        sh.rejects.add("unknown_device");
        return conn.close(CLOSE_REVOKED.into(), b"unknown device");
    };
    let seq = sh.seq.fetch_add(1, Ordering::Relaxed);
    {
        let mut live = lock(&sh.live);
        let mine = live.entry(id).or_default();
        while mine.len() >= CONNS_PER_DEVICE {
            mine.remove(0)
                .conn
                .close(CLOSE_REPLACED.into(), b"replaced by a newer connection");
        }
        mine.push(Live {
            seq,
            device: device.clone(),
            conn: conn.clone(),
        });
    }
    // 목록에 올린 뒤 한 번 더 본다 — 그 사이에 폐기가 지나갔을 수 있다.
    sh.drop_unlisted();
    let (connected, disconnected) = device.actions();
    let started = Instant::now();
    let (tx, mut path) = watch::channel(Route::Choosing);
    let paths = tokio::spawn(follow_paths(conn.clone(), tx));

    let first = tokio::time::timeout(sh.direct_wait, path.wait_for(|r| r.addr().is_some())).await;
    let addr = first.ok().and_then(Result::ok).and_then(|r| r.addr());
    let ip = addr.map(|a| a.ip().to_canonical().to_string());
    let end = if addr.is_some() {
        audit(
            &sh,
            connected,
            &device,
            ip.clone(),
            json!({ "path": "direct", "net": sh.net.view() }),
        )
        .await;
        serve_streams(&sh, &conn, &device, &mut path).await
    } else {
        conn.close(CLOSE_NO_DIRECT.into(), b"no direct path");
        End::of("no_direct_path")
    };

    {
        let mut live = lock(&sh.live);
        if let Some(mine) = live.get_mut(&id) {
            mine.retain(|l| l.seq != seq);
            if mine.is_empty() {
                live.remove(&id);
            }
        }
    }
    drop(conn);
    let bytes = tokio::time::timeout(Duration::from_secs(10), paths)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let mut detail = json!({
        "reason": end.reason,
        "seconds": started.elapsed().as_secs(),
        "directBytes": bytes.direct,
        "relayBytes": bytes.relay,
        "emptyPathRecovered": end.recovered,
        "net": sh.net.view(),
    });
    if let Some(left) = end.left {
        detail["leftTo"] = json!(left);
    }
    audit(&sh, disconnected, &device, ip, detail).await;
}

/// 연결이 끝난 까닭과, 감사에 함께 남길 것.
struct End {
    reason: &'static str,
    /// `left_direct_path` 일 때 무엇이 남아 있었나([`left_to`]).
    left: Option<&'static str>,
    /// 열린 길이 하나도 없다가 직접 길이 돌아와 끊지 않은 횟수.
    recovered: u32,
}

impl End {
    fn of(reason: &'static str) -> Self {
        Self {
            reason,
            left: None,
            recovered: 0,
        }
    }
}

/// 직접 길을 떠난 순간 무엇이 남아 있었나 — `none` 은 열린 길이 없음, `relay` 는 중계뿐, `undecided` 는 IP 길이 있으나 고르지 못함.
fn left_to(r: Route) -> &'static str {
    match r {
        Route::Empty => "none",
        Route::NotDirect => "relay",
        Route::Choosing | Route::Direct(_) => "undecided",
    }
}

fn close_reason(c: &Connection) -> &'static str {
    use iroh::endpoint::ConnectionError as E;
    match c.close_reason() {
        Some(E::LocallyClosed) => "closed_by_server",
        Some(E::ApplicationClosed(_)) => "closed_by_device",
        Some(E::TimedOut) => "timed_out",
        _ => "lost",
    }
}

async fn serve_streams(
    sh: &Arc<Shared>,
    conn: &Connection,
    device: &Device,
    path: &mut watch::Receiver<Route>,
) -> End {
    let seen = path.clone();
    let quiet = silent(conn, sh.cut_after);
    tokio::pin!(quiet);
    let mut recovered = 0;
    let end = |reason, recovered| End {
        recovered,
        ..End::of(reason)
    };
    loop {
        tokio::select! {
            biased;
            () = &mut quiet => {
                conn.close(CLOSE_SILENT.into(), b"nothing heard on the direct path");
                return end("silent", recovered);
            }
            left = async { path.wait_for(|r| r.addr().is_none()).await.is_ok() } => {
                if !left || conn.close_reason().is_some() {
                    return end(close_reason(conn), recovered);
                }
                let next = settled(path).await;
                // 길이 없는 채 QUIC 의 한계가 먼저 닿아 닫힌 것(`lost`)도 직접 길을 떠난 것으로 적는다.
                let closed = conn.close_reason().is_some().then(|| close_reason(conn));
                if let Some(why) = closed
                    && (why, next.route) != ("lost", Route::Empty)
                {
                    return end(why, recovered);
                }
                if next.route.addr().is_some() {
                    recovered += u32::from(next.was_empty);
                    continue;
                }
                conn.close(CLOSE_RELAYED.into(), b"path is no longer direct");
                return End {
                    left: Some(left_to(next.route)),
                    ..end("left_direct_path", recovered)
                };
            }
            s = conn.accept_bi() => match s {
                Ok((send, recv)) => {
                    let (sh, device, path) = (sh.clone(), device.clone(), seen.clone());
                    tokio::spawn(async move { http(sh, device, path, send, recv).await });
                }
                Err(_) => return end(close_reason(conn), recovered),
            },
        }
    }
}

/// 스트림 하나를 HTTP/1.1 로 받는다(웹소켓 올리기 포함).
async fn http(
    sh: Arc<Shared>,
    device: Device,
    path: watch::Receiver<Route>,
    send: SendStream,
    recv: RecvStream,
) {
    let service = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
        let (app, device, mut path) = (sh.app.clone(), device.clone(), path.clone());
        async move {
            let r = match settled(&mut path).await.route.addr() {
                Some(a) => dispatch(app, req.map(Body::new), &device, a).await,
                None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
            };
            Ok::<_, std::convert::Infallible>(r)
        }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(HEAD_TIMEOUT)
        .serve_connection(
            hyper_util::rt::TokioIo::new(tokio::io::join(recv, send)),
            service,
        )
        .with_upgrades()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust_proxy::{parse, rate_key, request_ip};
    use std::os::unix::fs::PermissionsExt;

    fn ip_route() -> Route {
        Route::Direct(([192, 0, 2, 1], 7).into())
    }

    /// `steps` 를 (처음부터 잰 ms, 길) 대로 흘리고, 판단과 걸린 시간을 돌려준다.
    async fn settle(first: Route, steps: &[(u64, Route)]) -> (Settled, Duration) {
        let (tx, mut rx) = watch::channel(first);
        let start = tokio::time::Instant::now();
        let feed = async {
            for (at, r) in steps {
                tokio::time::sleep_until(start + Duration::from_millis(*at)).await;
                tx.send_replace(*r);
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = feed => unreachable!(),
            s = settled(&mut rx) => (s, start.elapsed()),
        }
    }

    fn near(took: Duration, ms: u64) {
        let ms = Duration::from_millis(ms);
        assert!(
            took >= ms && took < ms + Duration::from_millis(700),
            "{took:?}"
        );
    }

    #[test]
    fn an_unselected_route_is_named_by_what_is_open() {
        let of = |open: &[bool]| Route::unselected(open.iter().copied());
        assert_eq!(of(&[]), Route::Empty);
        assert_eq!(of(&[false]), Route::NotDirect);
        for open in [&[true][..], &[true, false], &[false, true]] {
            assert_eq!(of(open), Route::Choosing);
        }
    }

    /// 1초를 넘겨 돌아온 직접 길도 살린다. 새 길이 열리고 골라지는 사이(`Choosing`)에 한계가 1초로 줄지 않는다.
    #[tokio::test]
    async fn an_empty_path_list_waits_for_a_direct_path_to_come_back() {
        let steps = [(1500, Route::Choosing), (1600, ip_route())];
        let (s, took) = settle(Route::Empty, &steps).await;
        assert_eq!((s.route, s.was_empty), (ip_route(), true));
        near(took, 1600);
    }

    #[tokio::test]
    async fn an_empty_path_list_gives_up_after_three_seconds() {
        let (s, took) = settle(Route::Empty, &[]).await;
        assert_eq!(left_to(s.route), "none");
        near(took, 3000);
        // 길이 열렸다 닫히기를 되풀이해도 한계는 처음부터 잰다.
        let flap = [
            (800, Route::Choosing),
            (900, Route::Empty),
            (2000, Route::Choosing),
            (2100, Route::Empty),
        ];
        let (s, took) = settle(Route::Empty, &flap).await;
        assert_eq!(left_to(s.route), "none");
        near(took, 3000);
    }

    #[tokio::test]
    async fn a_relay_ends_the_wait_at_once() {
        let (s, took) = settle(Route::NotDirect, &[]).await;
        assert_eq!((left_to(s.route), s.was_empty), ("relay", false));
        near(took, 0);
        // 기다리던 중에 와도, 뒤이어 직접 길이 와도 바로 끝낸다.
        let steps = [(500, Route::NotDirect), (900, ip_route())];
        let (s, took) = settle(Route::Empty, &steps).await;
        assert_eq!(left_to(s.route), "relay");
        near(took, 500);
    }

    /// IP 길이 열려 있는데 고르지 못하는 때의 한계는 그대로 1초다.
    #[tokio::test]
    async fn an_open_but_unselected_direct_path_still_waits_one_second() {
        let (s, took) = settle(Route::Choosing, &[]).await;
        assert_eq!((left_to(s.route), s.was_empty), ("undecided", false));
        near(took, 1000);
    }

    fn key_file(name: &str, text: &str, mode: u32) -> String {
        let p = std::env::temp_dir().join(format!("hk-direct-{}-{name}", std::process::id()));
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p.to_str().unwrap().to_owned()
    }

    /// 승인·위임장 기록의 `via` 는 판정(`turn_end_judge`)이 읽는다 — 경로 표시가 덮으면 안 된다.
    #[tokio::test]
    async fn audit_mark_is_added_without_replacing_an_existing_via() {
        let peer = DirectPeer {
            device: Device::Operator("op-1".into()),
            ip: None,
        };
        let (plain, taken) = (json!({ "a": 1 }), json!({ "via": "requester" }));
        assert_eq!(audit_detail(plain.clone()), plain);
        let (x, y) = PEER
            .scope(peer, async { (audit_detail(plain), audit_detail(taken)) })
            .await;
        assert_eq!(
            x,
            json!({ "a": 1, "via": "iroh", "deviceOperatorId": "op-1" })
        );
        assert_eq!(
            y,
            json!({ "via": "requester", "connectionVia": "iroh", "deviceOperatorId": "op-1" })
        );
    }

    /// `audit_log` 에 적는 곳은 모두 [`audit_detail`] 을 거친다 — 새로 더한 곳이 빠지면 여기서 드러난다.
    #[test]
    fn every_audit_insert_carries_the_device_mark() {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push((
                        p.display().to_string(),
                        std::fs::read_to_string(&p).unwrap(),
                    ));
                }
            }
        }
        let mut files = vec![];
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let insert = concat!("insert into ", "audit_log");
        // 문장을 상수로 둔 것의 이름과, 그 자리에 바로 쓴 것.
        let mut names = vec![];
        let mut inserts = 0;
        for (_, s) in &files {
            for (at, _) in s.match_indices(insert) {
                inserts += 1;
                let line = &s[s[..at].rfind('\n').map_or(0, |i| i + 1)..at];
                if let Some((_, rest)) = line.split_once("const ") {
                    names.push(rest.split(':').next().unwrap().to_owned());
                }
            }
        }
        assert!(inserts >= 14 && names.len() >= 11, "{inserts} {names:?}");
        let mut seen = 0;
        for (f, s) in &files {
            for (at, _) in s.match_indices("sqlx::query(") {
                let call = &s[at..at + s[at..].find(".execute(").unwrap_or(0)];
                let arg = call.split(')').next().unwrap_or("");
                let named = arg
                    .rsplit(['(', ':', ' ', '\n'])
                    .find(|w| !w.is_empty())
                    .is_some_and(|w| names.iter().any(|n| n == w));
                if named || arg.contains(insert) {
                    seen += 1;
                    assert!(call.contains("audit_detail("), "{f}: {call}");
                }
            }
        }
        assert!(seen >= 24, "{seen}");
    }

    #[test]
    fn no_relay_means_no_entrance() {
        for relay in [None, Some(""), Some("  ")] {
            assert!(Config::parse(relay, None, None).unwrap().is_none());
            // 키 파일이 틀려도 열어 보지 않는다.
            assert!(
                Config::parse(relay, None, Some("/nonexistent"))
                    .unwrap()
                    .is_none()
            );
        }
        assert!(process_info().is_none());
    }

    #[test]
    fn relay_needs_a_closed_key_file() {
        let relay = Some("https://relay.example.com");
        let good = "ab".repeat(32);
        assert!(Config::parse(relay, None, None).is_err());
        assert!(Config::parse(relay, None, Some("/nonexistent")).is_err());
        let ok = key_file("ok", &format!("{good}\n"), 0o440);
        assert!(Config::parse(relay, None, Some(&ok)).unwrap().is_some());
        let open = key_file("open", &good, 0o644);
        assert!(Config::parse(relay, None, Some(&open)).is_err());
        for (n, t) in [
            ("short", "abcd"),
            ("upper", &good.to_uppercase()),
            ("empty", ""),
        ] {
            let e = Config::parse(relay, None, Some(&key_file(n, t, 0o400)))
                .err()
                .unwrap();
            assert!(t.is_empty() || !e.contains(t), "오류 글에 값이 실렸다");
        }
        for bad in [
            "http://relay.example.com",
            "https://user:pw@relay.example.com",
            "https://relay.example.com/?token=x",
            "relay",
        ] {
            assert!(Config::parse(Some(bad), None, Some(&ok)).is_err(), "{bad}");
            assert!(Config::parse(relay, Some(bad), Some(&ok)).is_err(), "{bad}");
        }
    }

    #[test]
    fn more_relays_are_added_after_the_first() {
        let ok = key_file("more", &"ab".repeat(32), 0o400);
        let relays = |first: &str, extra: Option<&str>| {
            Config::parse(Some(first), extra, Some(&ok)).map(|c| {
                let relays = c.unwrap().relays;
                relays
                    .iter()
                    .map(|r| r.domain().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
        };
        let one = "https://a.example.com";
        for none in [None, Some(""), Some(" , ")] {
            assert_eq!(relays(one, none).unwrap(), ["a.example.com"]);
        }
        let extra = Some(" https://b.example.com, https://a.example.com/ ,https://c.example.com,");
        assert_eq!(
            relays(one, extra).unwrap(),
            ["a.example.com", "b.example.com", "c.example.com"]
        );
        // 첫 칸에 여럿을 적으면 없는 중계 하나로 읽지 않고 거절한다.
        assert!(relays("https://a.example.com,https://b.example.com", None).is_err());
        let many: Vec<_> = (0..5)
            .map(|i| format!("https://r{i}.example.com"))
            .collect();
        assert!(relays(one, Some(&many[..4].join(","))).is_ok());
        assert!(relays(one, Some(&many.join(","))).is_err());
        // 첫 칸이 비면 더한 중계가 있어도 꺼져 있다.
        assert!(Config::parse(None, extra, Some(&ok)).unwrap().is_none());
    }

    #[test]
    fn account_opening_routes_are_refused() {
        for p in [
            "/auth/login",
            "/auth/register",
            "/bootstrap",
            "/claim",
            "/auth/password-reset",
            "/operators/claim",
            "/accounts/x/password-reset-code",
        ] {
            assert!(refused(&Method::POST, p), "{p}");
        }
        assert!(!refused(&Method::GET, "/channels"));
        // 막는 목록이 라우트 표와 어긋나지 않는다: 가입·로그인 제한 줄은 전부 막혀 있어야 한다.
        for (_, path, rule, _) in crate::rate_limit::LIMITED_ROUTES {
            assert_eq!(
                refused(&Method::POST, path),
                matches!(*rule, "login" | "signup" | "passwordReset"),
                "{path}"
            );
        }
    }

    /// 지어낸 `X-Forwarded-For` 는 `TRUST_PROXY` 가 무엇이든 통하지 않는다.
    #[tokio::test]
    async fn forged_forwarded_for_never_wins() {
        for trust in ["1", "3", "127.0.0.0/8,198.51.100.0/24"] {
            let tp = Arc::new(parse(Some(trust)).unwrap());
            let app = Router::new().route(
                "/ip",
                axum::routing::get(move |req: Request<Body>| {
                    let tp = tp.clone();
                    async move {
                        let (parts, _) = req.into_parts();
                        assert!(FORWARDED.iter().all(|h| !parts.headers.contains_key(h)));
                        let peer = current_peer().unwrap();
                        let d = audit_detail(json!({ "a": 1 }));
                        assert_eq!(d["deviceOperatorId"], json!(peer.device.id()));
                        assert_eq!(d["via"], json!("iroh"));
                        assert_eq!(rate_key(&parts, &tp), request_ip(&parts, &tp).unwrap());
                        request_ip(&parts, &tp).unwrap()
                    }
                }),
            );
            let mut req = Request::get("/ip").body(Body::empty()).unwrap();
            for h in &FORWARDED {
                req.headers_mut().insert(h, "203.0.113.9".parse().unwrap());
            }
            let r = dispatch(
                app,
                req,
                &Device::Operator("op-1".into()),
                "198.51.100.7:4000".parse().unwrap(),
            )
            .await;
            let b = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
            assert_eq!(&b[..], b"198.51.100.7", "{trust}");
        }
    }

    /// 웹소켓처럼 다른 task 로 넘어간 일에도 상대가 남는다. 감싸지 않으면 사라진다.
    #[tokio::test]
    async fn peer_is_carried_into_a_spawned_task() {
        let peer = DirectPeer {
            device: Device::Operator("op-1".into()),
            ip: None,
        };
        let (bare, carried) = PEER
            .scope(peer.clone(), async {
                (
                    tokio::spawn(async { current_peer() }),
                    tokio::spawn(carry_socket(|()| async { current_peer() })(())),
                )
            })
            .await;
        assert_eq!(bare.await.unwrap(), None);
        assert_eq!(carried.await.unwrap(), Some(peer));
        assert_eq!(carry_socket(|()| async { current_peer() })(()).await, None);
    }

    #[test]
    fn unknown_ip_stays_empty_and_is_counted_by_device() {
        let (mut parts, _) = Request::get("/").body(()).unwrap().into_parts();
        parts
            .headers
            .insert("x-forwarded-for", "203.0.113.9".parse().unwrap());
        parts.extensions.insert(DirectPeer {
            device: Device::Operator("op-1".into()),
            ip: None,
        });
        let tp = parse(Some("1")).unwrap();
        assert_eq!(request_ip(&parts, &tp), None);
        assert_eq!(rate_key(&parts, &tp), "device:op-1");
        // 이 입구가 아니면 감사 칸은 그대로다.
        assert_eq!(audit_detail(json!({ "a": 1 })), json!({ "a": 1 }));
    }
}
