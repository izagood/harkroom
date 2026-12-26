//! 모델 중계(R1a) — API 키 연결 턴에 진짜 키 대신 **임시 열쇠**를 주고, 모델 호출을 이 기기 안의 포트로 받아 진짜 키를 붙여 넘긴다.
//!
//! - **기본은 꺼짐.** 오퍼레이터 환경 값 [`ENV_SWITCH`] 가 `1` 일 때만 [`start_process_if_enabled`] 가 포트를 연다. 꺼져 있으면
//!   [`process`] 는 [`RelayMode::Off`] 이고 마운트 길은 지금과 글자 하나 다르지 않다(포트도 없다). 켰는데 못 열었으면
//!   [`RelayMode::Failed`] 이고 API 키 줄의 마운트는 `relay_unavailable` 로 닫힌다.
//! - 듣는 곳은 `127.0.0.1` 의 임의 포트 하나. `POST` 의 모델 호출 주소([`ALLOWED`])만 넘기고 나머지는 거절한다.
//! - 진짜 키는 이 프로세스의 메모리에만 있다. 러너가 받는 것은 지금과 같은 꼴(주소 + 값 파일 경로)이고 파일에는 임시 열쇠가 든다.
//! - 임시 열쇠는 임대에 묶인다 — 임대가 끝나거나 만료돼 쓸려 나가면 [`ModelRelay::revoke_lease`] 로 죽고, 오퍼레이터가 다시
//!   뜨면 장부가 메모리뿐이라 전부 죽는다. 끊긴 뒤의 요청은 401 이다.
//! - 로그·오류 글에는 키도 임시 열쇠도 주소도 싣지 않는다(임대 id·상태·수만).
//! - 구독 로그인은 이 길을 지나지 않는다(API 키 줄만).
//! - **서버가 청한 턴만(R1b)**: 환경 값이 없으면 상태는 [`RelayMode::Asked`] 다. 서버 답에 [`ASK_FIELD`] 가 실린 임대만 중계를 지나고
//!   (그때 처음 포트를 연다), 그 밖의 임대는 꺼진 것과 같다. 그런 임대의 요청은 [`crate::relay_rules`] 의 머리·본문 규칙과 사람별
//!   연결 몫([`PERSON_CONN_MAX`])을 더 지난다. 중계를 못 띄우면 `relay_unavailable` 로 닫는다.
use crate::relay_rules;
pub use crate::relay_usage::{Counted, Usage};
use crate::relay_usage::{Ledger, Row, To, UsageScan, guess_input};
use base64::Engine;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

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
/// 그 키의 오늘 남은 양을 다 써서 거절하는 코드 — 러너가 하네스의 오류 글에서 이 글자를 찾는다(`turn_policy::RELAY_KEY_CAP`).
pub const KEY_CAP_CODE: &str = "relay_key_cap";
const HEAD_MAX: usize = 64 * 1024;
const BODY_MAX: usize = 32 * 1024 * 1024;
/// 열쇠를 확인한 연결의 자리. 넘으면 503.
const CONN_MAX: usize = 64;
/// 아직 열쇠를 확인하지 않은 연결의 자리 — 위와 따로 센다. 넘으면 가장 오래된 것을 끊고 새 연결을 받는다.
const WAIT_MAX: usize = 64;
/// 임대 하나가 동시에 쥘 수 있는 연결 수. 넘으면 429.
const LEASE_CONN_MAX: usize = 16;
/// 한 사람이 시킨 임대들이 함께 쥘 수 있는 연결 수(서버가 청한 임대만 센다). 넘으면 429.
/// 임대 하나의 몫을 다 쓰고도 다른 임대가 돌 만큼이고, 두 사람이 다 채워도 임대 하나 몫은 남는다.
const PERSON_CONN_MAX: usize = 24;
/// 서버의 자격 답에서 「이 임대는 중계로만」을 가리키는 칸 — `{"who": <시킨 사람 id> | null}`.
pub const ASK_FIELD: &str = "relay";
const IO_TIMEOUT: Duration = Duration::from_secs(60);
/// 거절한 뒤 남은 요청 글을 읽어 버리는 시간 — 받는 쪽이 거절 답을 읽을 수 있게.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// 받는 쪽이 먼저 끊은 한 덩이 답을 마저 읽는 한도 — 시간과 크기. 이미 만들어진 답이라 `usage` 를 보려고 읽는다.
const FINISH_TIMEOUT: Duration = Duration::from_secs(30);
const FINISH_MAX: usize = 32 * 1024 * 1024;

/// 요청 하나를 받는 시간 한도(읽기 한 번이 아니라 **전체**).
#[derive(Debug, Clone, Copy)]
struct Limits {
    head: Duration,
    body: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            head: Duration::from_secs(10),
            body: Duration::from_secs(60),
        }
    }
}

struct Entry {
    lease_id: String,
    /// 이 열쇠가 대신하는 비밀의 id(모르면 `None`).
    secret_id: Option<String>,
    /// 서버가 청한 임대면 그 일을 시킨 사람(모르는 사람은 한 묶음).
    person: Option<String>,
    /// 위쪽 주소(끝 `/` 없음)와 그 경로 부분.
    upstream: String,
    prefix: String,
    real: Vec<u8>,
    dead: AtomicBool,
    /// 사용량 장부의 줄 — 열쇠가 죽어도 장부에 남는다.
    usage: Arc<Row>,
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
    /// 열쇠를 확인한 연결 수.
    conns: AtomicUsize,
    /// 열쇠를 확인하기 전의 연결 — 받은 순서(번호)대로.
    waiting: Mutex<BTreeMap<u64, Arc<TcpStream>>>,
    wait_seq: AtomicU64,
    /// 임대 → 지금 쥔 연결 수.
    lease_conns: Mutex<HashMap<String, usize>>,
    /// 시킨 사람 → 지금 쥔 연결 수.
    person_conns: Mutex<HashMap<String, usize>>,
    /// 서버가 청한 임대 → 시킨 사람.
    asked: Mutex<HashMap<String, String>>,
    /// 본문 살피기는 한 번에 하나(푸는 동안의 메모리가 겹치지 않게).
    body_gate: Mutex<()>,
    /// 임대 → 그 임대의 줄에 쓰인 비밀의 id·이름.
    lane_secrets: Mutex<HashMap<String, HashSet<String>>>,
    /// (임대, 비밀)마다의 누적 사용량.
    ledger: Ledger,
    stopped: AtomicBool,
    limits: Limits,
    /// `https` 위쪽 — 환경의 프록시 설정을 따른다(CONNECT 터널).
    agent: ureq::Agent,
    /// `http` 위쪽(이 기기 안) — 프록시를 쓰지 않는다.
    direct: ureq::Agent,
}

/// 열쇠를 확인하기 전 연결의 자리 — 놓이면(끝남·스레드를 못 띄움·패닉) 장부에서 빠진다.
struct WaitSlot {
    relay: Arc<ModelRelay>,
    id: u64,
}

impl Drop for WaitSlot {
    fn drop(&mut self) {
        lock(&self.relay.waiting).remove(&self.id);
    }
}

/// 열쇠를 확인한 연결 하나의 자리 — 놓이면 수가 준다.
struct ConnSlot<'a>(&'a ModelRelay);

impl Drop for ConnSlot<'_> {
    fn drop(&mut self) {
        self.0.conns.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 이름(임대·사람) 하나가 쥔 연결 자리.
struct NamedSlot<'a> {
    counts: &'a Mutex<HashMap<String, usize>>,
    name: &'a str,
}

impl<'a> NamedSlot<'a> {
    /// 자리 하나 — `max` 에 닿았으면 `None`.
    fn take(counts: &'a Mutex<HashMap<String, usize>>, name: &'a str, max: usize) -> Option<Self> {
        let mut m = lock(counts);
        let n = m.entry(name.to_string()).or_insert(0);
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(Self { counts, name })
    }
}

impl Drop for NamedSlot<'_> {
    fn drop(&mut self) {
        let mut m = lock(self.counts);
        if let Some(n) = m.get_mut(self.name) {
            *n -= 1;
            if *n == 0 {
                m.remove(self.name);
            }
        }
    }
}

type Job = Box<dyn FnOnce() + Send>;

fn spawn_conn(job: Job) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("model-relay-conn".into())
        .spawn(job)
        .map(|_| ())
}

fn upstream_agent(proxy: Option<ureq::Proxy>) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(proxy)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(600)))
            .timeout_per_read(Some(Duration::from_secs(600)))
            .build(),
    )
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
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
        Self::start_with(Limits::default(), ureq::Proxy::try_from_env())
    }

    fn start_with(limits: Limits, proxy: Option<ureq::Proxy>) -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = listener.local_addr()?.port();
        let me = Arc::new(Self {
            port,
            keys: Mutex::new(HashMap::new()),
            conns: AtomicUsize::new(0),
            waiting: Mutex::new(BTreeMap::new()),
            wait_seq: AtomicU64::new(0),
            lease_conns: Mutex::new(HashMap::new()),
            person_conns: Mutex::new(HashMap::new()),
            asked: Mutex::new(HashMap::new()),
            body_gate: Mutex::new(()),
            lane_secrets: Mutex::new(HashMap::new()),
            ledger: Ledger::default(),
            stopped: AtomicBool::new(false),
            limits,
            agent: upstream_agent(proxy),
            direct: upstream_agent(None),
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
                    me.accept(conn, &spawn_conn);
                }
            })?;
        Ok(me)
    }

    /// 연결 하나를 받아 제 스레드로 넘긴다. 자리는 [`WaitSlot`] 이 놓는다 — 스레드를 못 띄워도 샌 자리가 없다.
    fn accept(self: &Arc<Self>, conn: TcpStream, spawn: &dyn Fn(Job) -> std::io::Result<()>) {
        // 장부와 스레드가 같은 소켓을 나눠 쥔다 — 연결 하나에 파일 핸들 하나.
        let conn = Arc::new(conn);
        let id = self.wait_seq.fetch_add(1, Ordering::SeqCst);
        {
            let mut waiting = lock(&self.waiting);
            if waiting.len() >= WAIT_MAX
                && let Some((_, oldest)) = waiting.pop_first()
            {
                let _ = oldest.shutdown(Shutdown::Both);
            }
            waiting.insert(id, Arc::clone(&conn));
        }
        let slot = WaitSlot {
            relay: Arc::clone(self),
            id,
        };
        let _ = spawn(Box::new(move || {
            let relay = Arc::clone(&slot.relay);
            relay.serve(&conn, slot);
        }));
    }

    /// 열쇠를 확인한 연결의 자리 하나 — 상한이면 `None`.
    fn conn_slot(&self) -> Option<ConnSlot<'_>> {
        let before = self.conns.fetch_add(1, Ordering::SeqCst);
        let slot = ConnSlot(self);
        (before < CONN_MAX).then_some(slot)
    }

    /// 서버가 이 임대는 중계로만 가라고 했다 — 이 뒤에 만드는 열쇠에 더 좁은 규칙이 붙는다.
    pub fn ask(&self, lease_id: &str, who: Option<&str>) {
        lock(&self.asked).insert(lease_id.to_string(), who.unwrap_or("").to_string());
    }

    /// 그 임대의 줄에 쓰인 비밀(id·이름)을 적는다. 임대의 열쇠를 지울 때 함께 잊는다.
    fn note_lane_secret(&self, lease_id: &str, answer: &Value) {
        let mut m = lock(&self.lane_secrets);
        let set = m.entry(lease_id.to_string()).or_default();
        for k in ["/secret/id", "/secret/name"] {
            if let Some(v) = answer.pointer(k).and_then(Value::as_str) {
                set.insert(v.to_string());
            }
        }
    }

    fn is_lane_secret(&self, lease_id: &str, id_or_name: &str) -> bool {
        lock(&self.lane_secrets)
            .get(lease_id)
            .is_some_and(|s| s.contains(id_or_name))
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
    pub fn issue(&self, lease_id: &str, upstream: &str, real: Vec<u8>) -> Option<Issued> {
        self.issue_for(lease_id, None, upstream, real)
    }

    /// [`ModelRelay::issue`] 에 그 값이 어느 비밀인지를 같이 준다. 같은 임대가 **다른** 비밀로 다시 받으면(하루 상한으로 다음 키로
    /// 넘어감) 앞 비밀에 묶인 열쇠는 죽는다 — 살아 있는 열쇠는 늘 서버가 마지막으로 고른 키다.
    pub fn issue_for(
        &self,
        lease_id: &str,
        secret_id: Option<&str>,
        upstream: &str,
        mut real: Vec<u8>,
    ) -> Option<Issued> {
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
            secret_id: secret_id.map(str::to_string),
            person: lock(&self.asked).get(lease_id).cloned(),
            upstream,
            prefix: prefix.clone(),
            real,
            dead: AtomicBool::new(false),
            usage: self.ledger.row(lease_id, secret_id),
        });
        let mut keys = lock(&self.keys);
        if secret_id.is_some() {
            keys.retain(|_, e| {
                let stale = e.lease_id == lease_id
                    && e.secret_id.is_some()
                    && e.secret_id.as_deref() != secret_id;
                if stale {
                    e.dead.store(true, Ordering::SeqCst);
                }
                !stale
            });
        }
        keys.insert(digest(key.as_bytes()), entry);
        drop(keys);
        Some(Issued {
            base_url: format!("http://127.0.0.1:{}{}", self.port, prefix),
            key,
        })
    }

    /// 그 임대의 임시 열쇠를 전부 죽인다. 도는 스트림도 다음 조각에서 끊긴다. 죽인 수를 돌려준다.
    pub fn revoke_lease(&self, lease_id: &str) -> usize {
        lock(&self.lane_secrets).remove(lease_id);
        lock(&self.asked).remove(lease_id);
        let mut gone = 0;
        lock(&self.keys).retain(|_, e| {
            let mine = e.lease_id == lease_id;
            if mine {
                e.dead.store(true, Ordering::SeqCst);
                gone += 1;
            }
            !mine
        });
        if gone > 0 {
            let u = self.ledger.of(lease_id);
            eprintln!(
                "model-relay: lease={lease_id} 임시 열쇠 {gone}개를 지웠다 — 요청 {}(어림 {}) · 입력 {} · 출력 {} · 캐시 읽기 {} · 캐시 쓰기 {}",
                u.requests,
                u.estimated,
                u.input_tokens,
                u.output_tokens,
                u.cache_read_tokens,
                u.cache_write_tokens
            );
        }
        self.ledger.close(lease_id);
        gone
    }

    pub fn revoke_all(&self) -> usize {
        lock(&self.lane_secrets).clear();
        lock(&self.asked).clear();
        let mut keys = lock(&self.keys);
        let n = keys.len();
        for e in keys.values() {
            e.dead.store(true, Ordering::SeqCst);
        }
        keys.clear();
        n
    }

    /// 그 임대의 사용량 합 — 이미 죽은 열쇠가 쓴 것까지.
    pub fn usage_of(&self, lease_id: &str) -> Usage {
        self.ledger.of(lease_id)
    }

    /// (임대, 비밀)마다의 누적 사용량 전부 — 끝난 임대의 줄도 [`ModelRelay::usage_received`] 까지 남는다.
    pub fn usage_counted(&self) -> Vec<Counted> {
        self.ledger.counted()
    }

    /// 그 서버에 보낼 누적값 — 에이전트마다.
    pub fn usage_pending(&self, server: &str) -> BTreeMap<String, Vec<Counted>> {
        self.ledger.pending(server)
    }

    /// 서버의 답 — 받았으면 `left` 는 그 값까지 셈한 그 키의 오늘 남은 양이다. 더 늘 수 없는 줄이면 지운다.
    pub fn usage_received(&self, got: &Counted, received: bool, left: Option<u64>) {
        self.ledger.settled(got, received, left);
    }

    /// 서버가 청한 임대에 키를 내줬다 — 사용량을 알릴 곳과 오늘 남은 양.
    pub fn granted(&self, lease_id: &str, g: &Grant, to: To) {
        self.ledger.granted(lease_id, &g.secret_id, to, g.left);
    }

    fn find(&self, key: &str) -> Option<Arc<Entry>> {
        if !key.starts_with(KEY_PREFIX) {
            return None;
        }
        lock(&self.keys).get(&digest(key.as_bytes())).cloned()
    }

    fn serve(&self, mut conn: &TcpStream, wait: WaitSlot) {
        let _ = conn.set_write_timeout(Some(IO_TIMEOUT));
        let _ = conn.set_nodelay(true);
        // 머리만 읽고 판정한 뒤에 본문을 읽는다.
        let Some((req, early)) = read_head(conn, Instant::now() + self.limits.head) else {
            refuse(conn, 400, "bad_request");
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
            refuse(conn, 401, "relay_key_invalid");
            return;
        };
        // 열쇠를 확인했다 — 여기부터는 확인한 연결의 자리를 쓴다.
        // 자리를 못 얻어 거절하는 동안은 확인 전 자리에 남는다(한 임대가 확인한 자리를 제 몫 넘게 쥐지 않는다).
        let Some(_lease_slot) = NamedSlot::take(&self.lease_conns, &entry.lease_id, LEASE_CONN_MAX)
        else {
            refuse(conn, 429, "relay_lease_busy");
            return;
        };
        let _person_slot = match entry.person.as_deref() {
            None => None,
            Some(p) => match NamedSlot::take(&self.person_conns, p, PERSON_CONN_MAX) {
                None => {
                    refuse(conn, 429, "relay_person_busy");
                    return;
                }
                slot => slot,
            },
        };
        let Some(_conn_slot) = self.conn_slot() else {
            refuse(conn, 503, "busy");
            return;
        };
        drop(wait);
        let (path, query) = match req.target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (req.target.as_str(), None),
        };
        let rest = path.strip_prefix(entry.prefix.as_str()).unwrap_or("");
        if !ALLOWED.contains(&rest) {
            refuse(conn, 404, "relay_path_not_allowed");
            return;
        }
        if req.method != "POST" {
            refuse(conn, 405, "relay_method_not_allowed");
            return;
        }
        let len = match req.body_len() {
            BodyLen::Is(n) if entry.person.is_some() && n > relay_rules::BODY_MAX => {
                refuse(conn, 413, "relay_body_too_large");
                return;
            }
            BodyLen::Is(n) => n,
            BodyLen::Missing => {
                refuse(conn, 411, "relay_length_required");
                return;
            }
            BodyLen::Bad => {
                refuse(conn, 400, "bad_request");
                return;
            }
        };
        let until = Instant::now() + self.limits.body;
        let Some(body) = read_body(conn, &req, early, len, until) else {
            refuse(conn, 400, "bad_request");
            return;
        };
        if entry.dead.load(Ordering::SeqCst) {
            // 본문을 받는 사이 열쇠가 죽었다.
            refuse(conn, 401, "relay_key_invalid");
            return;
        }
        let asked = entry.person.is_some();
        let body = if asked {
            let _one = lock(&self.body_gate);
            match relay_rules::body(&body, req.header("content-encoding"), rest) {
                Ok(b) => b,
                Err(code) => {
                    refuse(conn, 400, code);
                    return;
                }
            }
        } else {
            body
        };
        if entry.dead.load(Ordering::SeqCst) {
            // 본문을 살필 차례를 기다리는 사이 열쇠가 죽었다.
            refuse(conn, 401, "relay_key_invalid");
            return;
        }
        // 토큰만 세어 주는 길은 모델을 부르지 않는다.
        let counts = !rest.ends_with("/count_tokens");
        // 그 키의 오늘 남은 양을 다 썼다. 이미 나간 요청은 끊지 않는다. 하네스가 되풀이하지 않게 429 가 아니라 403 이다.
        if counts && entry.usage.spent() {
            refuse(conn, 403, KEY_CAP_CODE);
            return;
        }
        let mut url = format!("{}{}", entry.upstream, rest);
        if let Some(q) = query
            .filter(|q| q.bytes().all(|b| b.is_ascii_graphic()))
            .filter(|q| !asked || relay_rules::query_ok(q))
        {
            url.push('?');
            url.push_str(q);
        }
        let mut b = ureq::http::Request::builder().method("POST").uri(url);
        for (k, v) in &req.headers {
            if SKIP_REQ.contains(&k.as_str()) {
                continue;
            }
            if !asked {
                b = b.header(k.as_str(), v.as_str());
            } else if let Some(v) = relay_rules::header(k, v) {
                b = b.header(k.as_str(), v);
            }
        }
        let real = String::from_utf8_lossy(&entry.real);
        b = if bearer {
            b.header("authorization", format!("Bearer {real}"))
        } else {
            b.header("x-api-key", real.as_ref())
        };
        drop(real);
        entry.usage.add(Usage {
            requests: 1,
            ..Usage::default()
        });
        let sent = if counts { guess_input(&body) } else { 0 };
        let agent = if entry.upstream.starts_with("https://") {
            &self.agent
        } else {
            &self.direct
        };
        let began = Instant::now();
        let res = match b.body(body).map(|r| agent.run(r)) {
            Ok(Ok(res)) => res,
            failed => {
                // 보낸 뒤에 끊겼으면 위쪽은 받았을 수 있다.
                if counts && matches!(&failed, Ok(Err(e)) if !never_sent(e)) {
                    let u = UsageScan::default().finish(false, sent, began.elapsed());
                    entry.usage.add(u);
                }
                // 위쪽 오류 글에는 주소가 섞일 수 있다 — 싣지 않는다.
                let _ = reply(conn, 502, "relay_upstream_unreachable");
                return;
            }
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
        // 거절된 요청(2xx 아님)은 세지 않는다.
        let counts = counts && (200..300).contains(&status);
        let sse = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
        // 스트리밍은 받은 조각 그대로 넘긴다. 사용량은 지나가는 줄에서 읽는다.
        let mut scan = UsageScan::default();
        let mut reader = res.into_body().into_reader();
        let mut buf = [0u8; 16 * 1024];
        // 받는 쪽에 더 보낼 수 없게 된 때부터의 한도(때, 남은 글자). 흘러오는 답은 거기서 그만 읽고, 한 덩이 답은 이 안에서 마저 읽는다.
        let mut gone: Option<(Instant, usize)> = None;
        let left = || Some((Instant::now() + FINISH_TIMEOUT, FINISH_MAX));
        if conn.write_all(head.as_bytes()).is_err() {
            gone = left();
        }
        // 끝 조각은 위쪽이 제대로 끝났을 때만 보낸다 — 그 밖에는 그대로 끊어 받는 쪽이 잘린 응답으로 보게 한다.
        let complete = loop {
            if let Some((until, room)) = gone
                && (!counts
                    || scan.streams().unwrap_or(sse)
                    || room == 0
                    || Instant::now() >= until)
            {
                break false;
            }
            let n = match reader.read(&mut buf) {
                Ok(0) => break true,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break false,
            };
            scan.feed(&buf[..n]);
            if let Some((_, room)) = gone.as_mut() {
                *room = room.saturating_sub(n);
                continue;
            }
            if entry.dead.load(Ordering::SeqCst) {
                let _ = conn.shutdown(Shutdown::Both);
                gone = left();
                continue;
            }
            let ok = conn
                .write_all(format!("{n:x}\r\n").as_bytes())
                .and_then(|()| conn.write_all(&buf[..n]))
                .and_then(|()| conn.write_all(b"\r\n"))
                .and_then(|()| conn.flush());
            if ok.is_err() {
                gone = left();
            }
        };
        let took = began.elapsed();
        if complete && gone.is_none() {
            let _ = conn.write_all(b"0\r\n\r\n");
        }
        if counts {
            entry.usage.add(scan.finish(complete, sent, took));
        }
    }
}

/// 요청이 위쪽에 닿기 전에 난 오류인가(이름 찾기·연결).
fn never_sent(e: &ureq::Error) -> bool {
    use ureq::Timeout::{Connect, Resolve};
    matches!(
        e,
        ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed
            | ureq::Error::ConnectProxyFailed(_)
            | ureq::Error::Tls(_)
            | ureq::Error::Timeout(Connect | Resolve)
    ) || matches!(e, ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused)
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
}

/// 머리가 말하는 본문 길이. 조각 전송 요청은 받지 않는다(`Missing`).
enum BodyLen {
    Is(usize),
    Missing,
    Bad,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn body_len(&self) -> BodyLen {
        if self.header("transfer-encoding").is_some() {
            return BodyLen::Missing;
        }
        match self.header("content-length").map(str::parse::<usize>) {
            None => BodyLen::Missing,
            Some(Ok(n)) if n <= BODY_MAX => BodyLen::Is(n),
            Some(_) => BodyLen::Bad,
        }
    }
}

/// `until` 까지만 기다려 읽는다. 끊김·오류·시간 넘김은 `None`.
fn read_until(mut conn: &TcpStream, buf: &mut [u8], until: Instant) -> Option<usize> {
    loop {
        let left = until.checked_duration_since(Instant::now())?;
        conn.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match conn.read(buf) {
            Ok(0) => return None,
            Ok(n) => return Some(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// 요청 머리만 읽는다 — 함께 딸려 온 본문 앞부분을 같이 돌려준다.
fn read_head(conn: &TcpStream, until: Instant) -> Option<(Request, Vec<u8>)> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > HEAD_MAX {
            return None;
        }
        let n = read_until(conn, &mut chunk, until)?;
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
    let req = Request {
        method: method.to_string(),
        target: target.to_string(),
        headers,
    };
    Some((req, buf[end + 4..].to_vec()))
}

/// `len` 바이트 본문을 `until` 까지 읽는다. `body` 는 머리와 함께 온 앞부분.
fn read_body(
    mut conn: &TcpStream,
    req: &Request,
    mut body: Vec<u8>,
    len: usize,
    until: Instant,
) -> Option<Vec<u8>> {
    if body.len() > len {
        return None;
    }
    if req
        .header("expect")
        .is_some_and(|e| e.eq_ignore_ascii_case("100-continue"))
    {
        conn.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
    }
    let mut chunk = vec![0u8; 64 * 1024];
    while body.len() < len {
        let want = (len - body.len()).min(chunk.len());
        let n = read_until(conn, &mut chunk[..want], until)?;
        body.extend_from_slice(&chunk[..n]);
    }
    Some(body)
}

/// 거절하고, 남은 요청 글을 잠깐 읽어 버린 뒤 끊는다 — 안 읽고 끊으면 받는 쪽이 거절 답을 못 읽을 수 있다.
fn refuse(conn: &TcpStream, status: u16, code: &str) {
    if reply(conn, status, code).is_err() {
        return;
    }
    let _ = conn.shutdown(Shutdown::Write);
    let until = Instant::now() + DRAIN_TIMEOUT;
    let mut sink = [0u8; 16 * 1024];
    while read_until(conn, &mut sink, until).is_some() {}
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

/// 이 프로세스의 중계 상태. 「꺼짐」과 「켰는데 못 띄움」은 다르다 — 앞은 지금 길, 뒤는 닫힘.
#[derive(Clone)]
pub enum RelayMode {
    Off,
    On(Arc<ModelRelay>),
    Failed,
    /// 서버가 청한 임대만 지난다(R1b). 청한 임대가 없으면 포트도 없다. 쓰기 전에 [`RelayMode::for_lease`] 로 임대의 상태를 고른다.
    Asked(Arc<OnAsk>),
}

/// 서버의 자격 답에서 사용량에 드는 것 — 어느 비밀인가와 그 키의 오늘 남은 가중 토큰(상한이 없으면 `None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub secret_id: String,
    pub left: Option<u64>,
}

impl Grant {
    /// 답 본문에서 읽는다. 비밀이 없는 답은 `None`.
    pub fn read(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        Some(Self {
            secret_id: v.pointer("/secret/id")?.as_str()?.to_string(),
            left: v
                .get(ASK_FIELD)
                .and_then(|a| a.get("left"))
                .and_then(Value::as_u64),
        })
    }
}

type Start = Box<dyn Fn() -> std::io::Result<Arc<ModelRelay>> + Send + Sync>;

/// 서버가 청할 때 띄우는 중계와, 청한 임대의 장부.
pub struct OnAsk {
    start: Start,
    relay: Mutex<Option<Arc<ModelRelay>>>,
    leases: Mutex<HashSet<String>>,
}

impl OnAsk {
    pub fn new(start: Start) -> Arc<Self> {
        Arc::new(Self {
            start,
            relay: Mutex::new(None),
            leases: Mutex::new(HashSet::new()),
        })
    }

    /// 그 임대가 장부에 있나 — 중계 자물쇠를 잡지 않는다(시험이 띄우는 도중에 본다).
    #[cfg(test)]
    pub fn lists(&self, lease_id: &str) -> bool {
        lock(&self.leases).contains(lease_id)
    }

    /// 떠 있는 중계. 없으면 지금 띄운다 — 못 띄우면 `None`(다음 물음에서 다시 해 본다).
    fn ensure(&self) -> Option<Arc<ModelRelay>> {
        let mut r = lock(&self.relay);
        if r.is_none()
            && let RelayMode::On(m) = mode_from(true, || (self.start)())
        {
            *r = Some(m);
        }
        r.clone()
    }
}

impl RelayMode {
    pub fn relay(&self) -> Option<&Arc<ModelRelay>> {
        match self {
            Self::On(r) => Some(r),
            _ => None,
        }
    }

    /// 떠 있는 중계 — [`RelayMode::Asked`] 면 이미 띄운 것만(여기서 띄우지 않는다).
    pub fn running(&self) -> Option<Arc<ModelRelay>> {
        match self {
            Self::Asked(a) => lock(&a.relay).clone(),
            m => m.relay().cloned(),
        }
    }

    pub fn is_off(&self) -> bool {
        matches!(self, Self::Off)
    }

    /// 그 임대에게 지금 어느 상태인가 — [`RelayMode::Asked`] 면 청한 임대는 `On`(못 띄웠으면 `Failed`), 나머지는 `Off` 다.
    /// 임대를 모르면 청하지 않은 것이다.
    pub fn for_lease(&self, lease_id: Option<&str>) -> RelayMode {
        let Self::Asked(a) = self else {
            return self.clone();
        };
        if !lease_id.is_some_and(|l| lock(&a.leases).contains(l)) {
            return Self::Off;
        }
        match lock(&a.relay).clone() {
            Some(r) => Self::On(r),
            None => Self::Failed,
        }
    }

    /// 서버의 자격 답을 보고 그 임대가 중계로만 가야 하는지 적는다. 칸이 없으면 아무 일도 하지 않는다. 적었으면 참.
    pub fn note_ask(&self, lease_id: &str, status: u16, text: &str) -> bool {
        if status != 200 || !text.contains(ASK_FIELD) {
            return false;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return false;
        };
        let Some(ask) = v.get(ASK_FIELD) else {
            return false;
        };
        let who = ask.get("who").and_then(Value::as_str);
        let relay = match self {
            Self::Asked(a) => {
                lock(&a.leases).insert(lease_id.to_string());
                a.ensure()
            }
            m => m.relay().cloned(),
        };
        if let Some(r) = relay {
            r.ask(lease_id, who);
        }
        true
    }

    /// 자격 답을 적고([`Self::note_ask`]) 그 답을 다룰 상태를 고른다 — `(서버가 청했나, 상태)`. 청한 답에 「꺼짐」은 없다:
    /// 그 사이 장부에서 빠졌으면 [`RelayMode::Failed`] 다.
    pub fn for_answer(&self, lease_id: &str, status: u16, text: &str) -> (bool, RelayMode) {
        let asked = self.note_ask(lease_id, status, text);
        match self.for_lease(Some(lease_id)) {
            Self::Off if asked => (true, Self::Failed),
            mode => (asked, mode),
        }
    }

    /// 임대가 끝났거나 쓸려 나갔다 — 그 임시 열쇠를 지운다. 꺼져 있으면 아무 일도 없다. (거두기·「그만두기」도 이 함수를 부르면 된다.)
    pub fn revoke_leases(&self, lease_ids: &[String]) {
        let relay = match self {
            Self::Asked(a) => {
                let mut leases = lock(&a.leases);
                for id in lease_ids {
                    leases.remove(id);
                }
                drop(leases);
                lock(&a.relay).clone()
            }
            m => m.relay().cloned(),
        };
        if let Some(r) = relay {
            for id in lease_ids {
                r.revoke_lease(id);
            }
        }
    }
}

static PROCESS: OnceLock<RelayMode> = OnceLock::new();

fn enabled(v: Option<&str>) -> bool {
    v == Some("1")
}

fn env_enabled() -> bool {
    enabled(std::env::var(ENV_SWITCH).ok().as_deref())
}

fn mode_from(on: bool, start: impl FnOnce() -> std::io::Result<Arc<ModelRelay>>) -> RelayMode {
    if !on {
        return RelayMode::Off;
    }
    match start() {
        Ok(r) => {
            eprintln!("model-relay: 켜짐 — 127.0.0.1:{}", r.port());
            RelayMode::On(r)
        }
        Err(e) => {
            eprintln!(
                "model-relay: 포트를 열지 못했다({}) — API 키 연결 턴은 relay_unavailable 로 닫는다",
                e.kind()
            );
            RelayMode::Failed
        }
    }
}

/// 이 프로세스의 중계 상태. 아직 안 띄웠으면 환경 값이 켜짐일 때 [`RelayMode::Failed`](닫힘), 아니면 꺼짐.
pub fn process() -> RelayMode {
    match PROCESS.get() {
        Some(m) => m.clone(),
        None if env_enabled() => RelayMode::Failed,
        None => asked_process(),
    }
}

/// 환경 값으로 켜지 않은 프로세스의 상태 — 서버가 청할 때만 띄운다.
fn asked_process() -> RelayMode {
    static ASKED: OnceLock<Arc<OnAsk>> = OnceLock::new();
    RelayMode::Asked(Arc::clone(
        ASKED.get_or_init(|| OnAsk::new(Box::new(ModelRelay::start))),
    ))
}

/// 기동 때 한 번 — [`ENV_SWITCH`] 가 `1` 이면 포트를 연다.
pub fn start_process_if_enabled() {
    PROCESS.get_or_init(|| {
        if env_enabled() {
            mode_from(true, ModelRelay::start)
        } else {
            asked_process()
        }
    });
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
    let secret_id = v.pointer("/secret/id").and_then(Value::as_str);
    let issued = relay
        .issue_for(lease_id, secret_id, &upstream, real)
        .ok_or(SwapFailed)?;
    relay.note_lane_secret(lease_id, &v);
    v["valueBase64"] =
        Value::String(base64::engine::general_purpose::STANDARD.encode(issued.key.as_bytes()));
    Ok(Some(v.to_string()))
}

/// 바꾸지 못했을 때 감싸개가 대신 내는 답 — 마운트는 이 코드로 실패한다.
pub const SWAP_FAILED_BODY: &str = r#"{"error":{"code":"relay_unavailable"}}"#;

/// 임대가 이미 끝났을 때 대신 내는 답.
pub const LEASE_GONE_BODY: &str = r#"{"error":{"code":"lease_invalid"}}"#;

/// 서버 답 하나를 중계에 거친다 — 꺼져 있거나 값이 없는 답이면 그대로, 값이 있으면 임시 열쇠로 바꾼 답(`swapped` 를 켠다).
/// 바꾸지 못하면 진짜 값을 버리고 `relay_unavailable` 로 닫는다. 열쇠를 만든 **뒤** `alive` 로 임대를 다시 보고, 그 사이
/// 끝났으면 열쇠를 지우고 닫는다(임대 끝내기는 장부에서 뺀 다음 열쇠를 지우므로 어느 순서로 겹쳐도 열쇠가 남지 않는다).
pub fn relay_answer(
    mode: &RelayMode,
    swapped: &std::cell::Cell<bool>,
    lease_id: &str,
    r: (u16, String),
    upstream_of: &dyn Fn(&Value) -> Option<String>,
    alive: &dyn Fn() -> bool,
) -> (u16, String) {
    let closed = (502, SWAP_FAILED_BODY.to_string());
    let relay = match mode {
        RelayMode::Off => return r,
        RelayMode::On(relay) => relay,
        // `Asked` 는 임대로 고르기 전의 상태다 — 여기까지 그대로 오면 값을 흘리지 않고 닫는다.
        RelayMode::Failed | RelayMode::Asked(_) => {
            let has_value = serde_json::from_str::<Value>(&r.1)
                .is_ok_and(|v| v.get("valueBase64").is_some_and(|b| !b.is_null()));
            return if has_value { closed } else { r };
        }
    };
    match swap_answer(relay, lease_id, r.0, &r.1, upstream_of) {
        Ok(None) => r,
        Ok(Some(text)) => {
            if !alive() {
                relay.revoke_lease(lease_id);
                return (409, LEASE_GONE_BODY.to_string());
            }
            swapped.set(true);
            (200, text)
        }
        Err(SwapFailed) => closed,
    }
}

/// 비밀 도구가 서버에 보내는 길을 감싼다 — 중계가 켜진 동안 그 턴의 줄에 쓰는 비밀은 [`LANE_SECRET_BODY`] 로 거절한다.
/// 이름으로 먼저 보고(서버로 안 나감), 답의 비밀 id·이름으로 한 번 더 본다. 꺼져 있으면 그대로 지나간다.
pub fn guarded_reveal(
    mode: &RelayMode,
    lease_id: Option<&str>,
    lane_name: Option<&str>,
    path: &str,
    body: String,
    send: crate::turn_secrets::Post<'_>,
) -> Result<(u16, String), String> {
    if mode.is_off() || path != crate::turn_secrets::REVEAL_PATH {
        return send(path, body);
    }
    let held = |s: &str| {
        lane_name == Some(s)
            || matches!((mode.relay(), lease_id), (Some(r), Some(l)) if r.is_lane_secret(l, s))
    };
    let refused = || Ok((403, LANE_SECRET_BODY.to_string()));
    let hit = |text: &str, at: &[&str]| {
        serde_json::from_str::<Value>(text).is_ok_and(|v| {
            at.iter()
                .any(|p| v.pointer(p).and_then(Value::as_str).is_some_and(held))
        })
    };
    if hit(&body, &["/name"]) {
        return refused();
    }
    let r = send(path, body)?;
    if hit(&r.1, &["/secret/id", "/secret/name"]) {
        return refused();
    }
    Ok(r)
}

/// 줄에 쓰는 비밀을 이름으로 꺼내려 할 때의 답.
pub const LANE_SECRET_BODY: &str = r#"{"error":{"code":"lane_secret"}}"#;

#[cfg(test)]
#[path = "model_relay_tests.rs"]
mod tests;
