//! 서버 링크(S2 s21a) — `/operator` WS 클라이언트. 옮겨 온 원본은 옛 Node 오퍼레이터(P3 에서 지움)의 `src/serverLink.ts`.
//!
//! TS 와 같은 것: 재접속 backoff(1초에서 두 배, 30초 천장), **서버 ping 침묵으로 서버 죽음 판정**(기본 75초),
//! 연결마다 새로 만드는 hello, 모르는 서버 프레임은 버림, 닫힘 한 줄(`describe_close`).
//!
//! TS 와 다른 것(구조): 오퍼레이터가 std::thread 구조라 링크는 스레드 하나가 소켓을 쥔다. 읽기는 짧은 read timeout 으로
//! 돌고, 그 사이에 보낼 줄(`send` 가 큐에 넣은 것)을 비운다. `send` 는 TS 처럼 「붙어 있어 큐에 넣었는가」까지다.
//!
//! 전송은 `Dialer`·`Conn` 으로 주입한다 — 시험이 소켓 없이 backoff·침묵·hello 순서를 잰다.
use harkroom_proto::p2::{OperatorToServerFrame, ServerToOperatorFrame};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const BACKOFF_CEILING_MS: u64 = 30_000;

/// 한 번 읽기의 결과.
#[derive(Debug, PartialEq)]
pub enum ReadEvent {
    Text(String),
    Ping,
    /// read timeout — 아무것도 안 왔다.
    Idle,
    /// 이 연결의 끝(닫힘 사유 한 줄).
    Closed(String),
}

pub trait Conn: Send {
    fn read(&mut self) -> ReadEvent;
    fn send(&mut self, text: &str) -> Result<(), String>;
    fn close(&mut self);
}

pub trait Dialer: Send {
    fn dial(&mut self, url: &str, token: &str) -> Result<Box<dyn Conn>, String>;
}

pub trait Clock: Send {
    fn now_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
    /// 재접속 대기 — `wake` 가 참이 되면 일찍 깬다([지금 다시 시도], 안 A). 기본은 그냥 잔다(시험 시계).
    fn sleep_interruptible(&self, ms: u64, wake: &dyn Fn() -> bool) {
        let _ = wake;
        self.sleep_ms(ms);
    }
}

pub struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    fn sleep_interruptible(&self, ms: u64, wake: &dyn Fn() -> bool) {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        loop {
            if wake() {
                return;
            }
            let now = std::time::Instant::now();
            if now >= end {
                return;
            }
            std::thread::sleep((end - now).min(Duration::from_millis(200)));
        }
    }
}

/// TS `operatorUrl` — 끝 `/` 를 떼고 `http` → `ws` 로.
pub fn operator_url(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    let ws = match trimmed.strip_prefix("http") {
        Some(rest) => format!("ws{rest}"),
        None => trimmed.to_string(),
    };
    format!("{ws}/operator")
}

/// 줄을 깨지 않게 공백을 하나로 접고 앞뒤를 자른 뒤 120자(UTF-16 이 아니라 글자 단위)로 자른다.
fn one_line(s: &str, max: usize) -> String {
    let folded = s.split_whitespace().collect::<Vec<_>>().join(" ");
    folded.chars().take(max).collect()
}

/// TS `describeClose`.
pub fn describe_close(
    code: u16,
    reason: &str,
    since_last_ping_ms: Option<u64>,
    error: Option<&str>,
) -> String {
    let mut parts = vec![format!("close {code}")];
    let r = one_line(reason, 120);
    if !r.is_empty() {
        parts.push(r);
    }
    if let Some(e) = error {
        parts.push(format!("오류 {}", one_line(e, 120)));
    }
    parts.push(match since_last_ping_ms {
        None => "서버 ping 받은 적 없음".to_string(),
        Some(ms) => format!(
            "마지막 서버 ping {}초 전",
            (ms as f64 / 1000.0).round() as u64
        ),
    });
    parts.join(", ")
}

pub type CloseHook = Box<dyn Fn(&str) + Send>;

pub struct ServerLinkOptions {
    pub base_url: String,
    /// 접속할 때마다 읽는다 — 다시 등록이 바꾼 값으로 다음 접속이 간다(s9b).
    pub token: crate::op_token::SharedToken,
    pub hello: Box<dyn Fn() -> OperatorToServerFrame + Send>,
    pub on_frame: Box<dyn Fn(ServerToOperatorFrame) + Send>,
    pub on_open: Option<Box<dyn Fn() + Send>>,
    pub on_close: Option<CloseHook>,
    /// 다음 접속 시도까지 잘 ms(안 A — 앱의 「30초마다 다시 시도」).
    pub on_wait: Option<Box<dyn Fn(u64) + Send>>,
    pub initial_backoff_ms: u64,
    pub silence_ms: u64,
}

impl ServerLinkOptions {
    pub fn new(
        base_url: impl Into<String>,
        token: impl Into<crate::op_token::SharedToken>,
        hello: Box<dyn Fn() -> OperatorToServerFrame + Send>,
        on_frame: Box<dyn Fn(ServerToOperatorFrame) + Send>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            token: token.into(),
            hello,
            on_frame,
            on_open: None,
            on_close: None,
            on_wait: None,
            initial_backoff_ms: 1_000,
            silence_ms: 75_000,
        }
    }
}

impl std::fmt::Debug for ServerLinkOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerLinkOptions")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .field("initial_backoff_ms", &self.initial_backoff_ms)
            .field("silence_ms", &self.silence_ms)
            .finish()
    }
}

/// 링크 손잡이. `run` 은 링크 스레드에서 돈다(멈출 때까지 돌아오지 않는다).
#[derive(Clone)]
pub struct ServerLink {
    connected: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    /// 지금 연결을 내리고 다시 붙으라(s9b 다시 등록). 기다리는 중이면 대기에서 깬다. 접속 직전에 지운다 — 새 연결을 잘못 끊지 않게.
    kick: Arc<AtomicBool>,
    /// 재접속 대기를 건너뛰고 지금 붙어 보라(안 A [지금 다시 시도]). 접속 직전에 지운다.
    retry_now: Arc<AtomicBool>,
    outbox: Arc<Mutex<Option<Sender<String>>>>,
}

impl Default for ServerLink {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerLink {
    pub fn new() -> Self {
        Self {
            connected: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            kick: Arc::new(AtomicBool::new(false)),
            retry_now: Arc::new(AtomicBool::new(false)),
            outbox: Arc::new(Mutex::new(None)),
        }
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// 지금 연결을 닫거나 대기에서 깨워 다시 붙게 한다(멈추지 않는다). 다음 접속은 옵션의 토큰 칸에서 **그때의** 값을 읽는다.
    pub fn reconnect(&self) {
        self.kick.store(true, Ordering::SeqCst);
    }

    /// 끊겨 기다리는 중이면 대기를 건너뛰고 곧바로 다시 붙어 본다. 붙어 있으면 아무것도 안 한다(false).
    pub fn retry_now(&self) -> bool {
        if self.connected() {
            return false;
        }
        self.retry_now.store(true, Ordering::SeqCst);
        true
    }

    /// 보냈는가(큐에 넣었는가)까지다 — 안 붙어 있으면 false.
    pub fn send(&self, frame: &OperatorToServerFrame) -> bool {
        if !self.connected() {
            return false;
        }
        let Ok(text) = serde_json::to_string(frame) else {
            return false;
        };
        let guard = self.outbox.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(tx) => tx.send(text).is_ok(),
            None => false,
        }
    }

    /// 접속·재접속 고리. `stop` 뒤 현재 연결을 닫고 돌아온다.
    pub fn run(&self, opts: &ServerLinkOptions, dialer: &mut dyn Dialer, clock: &dyn Clock) {
        let url = operator_url(&opts.base_url);
        let mut backoff = opts.initial_backoff_ms;
        let tick_ms = (opts.silence_ms / 3).min(10_000);
        while !self.stopped.load(Ordering::SeqCst) {
            // 이 접속은 이미 지금 토큰을 읽는다 — 앞서 온 다시 붙기 요청은 다 이뤄졌다.
            self.kick.store(false, Ordering::SeqCst);
            self.retry_now.store(false, Ordering::SeqCst);
            let reason = match dialer.dial(&url, &opts.token.get()) {
                Err(e) => e,
                Ok(mut conn) => {
                    backoff = opts.initial_backoff_ms;
                    self.serve_conn(opts, conn.as_mut(), clock, tick_ms)
                }
            };
            self.connected.store(false, Ordering::SeqCst);
            *self.outbox.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if let Some(cb) = &opts.on_close {
                cb(&reason);
            }
            if self.stopped.load(Ordering::SeqCst) {
                break;
            }
            // 다음 값을 먼저 정한다(TS 와 같은 순서).
            let delay = backoff;
            backoff = (backoff * 2).min(BACKOFF_CEILING_MS);
            if let Some(cb) = &opts.on_wait {
                cb(delay);
            }
            let (retry, kick, stopped) = (&self.retry_now, &self.kick, &self.stopped);
            clock.sleep_interruptible(delay, &|| {
                [retry, kick, stopped]
                    .iter()
                    .any(|f| f.load(Ordering::SeqCst))
            });
            // 새 토큰이다 — 옛 토큰이 거절되며 늘어난 간격을 잇지 않는다.
            if kick.load(Ordering::SeqCst) {
                backoff = opts.initial_backoff_ms;
            }
        }
    }

    fn serve_conn(
        &self,
        opts: &ServerLinkOptions,
        conn: &mut dyn Conn,
        clock: &dyn Clock,
        tick_ms: u64,
    ) -> String {
        let hello = match serde_json::to_string(&(opts.hello)()) {
            Ok(h) => h,
            Err(e) => {
                conn.close();
                return format!("hello 직렬화 실패: {e}");
            }
        };
        if let Err(e) = conn.send(&hello) {
            conn.close();
            return e;
        }
        let (tx, rx): (Sender<String>, Receiver<String>) = channel();
        *self.outbox.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        self.connected.store(true, Ordering::SeqCst);
        if let Some(cb) = &opts.on_open {
            cb();
        }
        let mut last_ping = clock.now_ms();
        let mut next_tick = last_ping + tick_ms;
        loop {
            if self.stopped.load(Ordering::SeqCst) {
                conn.close();
                return "stopped".to_string();
            }
            if self.kick.swap(false, Ordering::SeqCst) {
                conn.close();
                return "다시 등록 — 새 토큰으로 다시 붙는다".to_string();
            }
            while let Ok(text) = rx.try_recv() {
                if let Err(e) = conn.send(&text) {
                    conn.close();
                    return e;
                }
            }
            match conn.read() {
                ReadEvent::Text(raw) => {
                    if let Ok(frame) = serde_json::from_str::<ServerToOperatorFrame>(&raw) {
                        (opts.on_frame)(frame);
                    }
                }
                ReadEvent::Ping => last_ping = clock.now_ms(),
                ReadEvent::Idle => {}
                ReadEvent::Closed(reason) => return reason,
            }
            let now = clock.now_ms();
            if now >= next_tick {
                if now.saturating_sub(last_ping) > opts.silence_ms {
                    conn.close();
                    return describe_close(1006, "", Some(now - last_ping), Some("서버 ping 침묵"));
                }
                next_tick = now + tick_ms;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harkroom_proto::p2::ProtocolOne;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn url_and_close_line() {
        assert_eq!(
            operator_url("https://h.example/"),
            "wss://h.example/operator"
        );
        assert_eq!(
            operator_url("http://127.0.0.1:3000//"),
            "ws://127.0.0.1:3000/operator"
        );
        assert_eq!(
            describe_close(1006, "  a\n b ", Some(31_400), Some("x\ty")),
            "close 1006, a b, 오류 x y, 마지막 서버 ping 31초 전"
        );
        assert_eq!(
            describe_close(1001, "", None, None),
            "close 1001, 서버 ping 받은 적 없음"
        );
    }

    #[derive(Clone)]
    struct FakeClock(Arc<AtomicU64>, Arc<Mutex<Vec<u64>>>);
    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
        fn sleep_ms(&self, ms: u64) {
            self.1.lock().unwrap().push(ms);
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    struct ScriptConn {
        events: VecDeque<ReadEvent>,
        sent: Arc<Mutex<Vec<String>>>,
        clock: FakeClock,
        step_ms: u64,
    }
    impl Conn for ScriptConn {
        fn read(&mut self) -> ReadEvent {
            self.clock.0.fetch_add(self.step_ms, Ordering::SeqCst);
            self.events.pop_front().unwrap_or(ReadEvent::Idle)
        }
        fn send(&mut self, text: &str) -> Result<(), String> {
            self.sent.lock().unwrap().push(text.to_string());
            Ok(())
        }
        fn close(&mut self) {}
    }

    /// 다이얼 n 번: 앞의 실패 수만큼 실패, 그 뒤 스크립트 연결 하나, 그 뒤 link 를 멈춘다.
    struct ScriptDialer {
        fails: usize,
        conns: VecDeque<ScriptConn>,
        link: ServerLink,
        dials: Arc<Mutex<Vec<String>>>,
    }
    impl Dialer for ScriptDialer {
        fn dial(&mut self, url: &str, _token: &str) -> Result<Box<dyn Conn>, String> {
            self.dials.lock().unwrap().push(url.to_string());
            if self.fails > 0 {
                self.fails -= 1;
                return Err("refused".into());
            }
            match self.conns.pop_front() {
                Some(c) => Ok(Box::new(c)),
                None => {
                    self.link.stop();
                    Err("done".into())
                }
            }
        }
    }

    fn hello() -> OperatorToServerFrame {
        OperatorToServerFrame::Hello {
            protocol: ProtocolOne,
            capabilities: json!({}),
            runners: vec![],
            sessions: vec![],
            version: None,
            platform: None,
            arch: None,
            install_kind: None,
            update_channel: None,
            wake_frames: None,
            work_claim: None,
            work_nudge: None,
            usage_report: None,
            usage_refresh: None,
            pool_agents: None,
            account_pools: None,
            account_pool_sizes: None,
            account_pools_complete: None,
            account_pools_removed: None,
            pool_harnesses: None,
        }
    }

    #[test]
    fn system_clock_sleep_wakes_on_retry_now() {
        let link = ServerLink::new();
        assert!(link.retry_now());
        let t = std::time::Instant::now();
        let flag = link.retry_now.clone();
        SystemClock.sleep_interruptible(30_000, &|| flag.load(Ordering::SeqCst));
        assert!(t.elapsed() < Duration::from_secs(2));
        link.connected.store(true, Ordering::SeqCst);
        link.retry_now.store(false, Ordering::SeqCst);
        assert!(!link.retry_now(), "붙어 있으면 다시 시도하지 않는다");
    }

    #[test]
    fn backoff_doubles_to_ceiling_and_resets_after_open() {
        let clock = FakeClock(Arc::new(AtomicU64::new(0)), Arc::new(Mutex::new(vec![])));
        let link = ServerLink::new();
        let sent = Arc::new(Mutex::new(vec![]));
        let conn = ScriptConn {
            events: VecDeque::from([ReadEvent::Closed("close 1001".into())]),
            sent: sent.clone(),
            clock: clock.clone(),
            step_ms: 1,
        };
        let mut dialer = ScriptDialer {
            fails: 7,
            conns: VecDeque::from([conn]),
            link: link.clone(),
            dials: Arc::new(Mutex::new(vec![])),
        };
        let opts =
            ServerLinkOptions::new("https://h.example", "t", Box::new(hello), Box::new(|_| {}));
        link.run(&opts, &mut dialer, &clock);
        let sleeps = clock.1.lock().unwrap().clone();
        // 실패 7번: 1,2,4,8,16,30,30 → 연결 뒤 끊김: 다시 1 → 마지막 dial 이 멈춤
        assert_eq!(
            sleeps,
            vec![1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000, 1_000]
        );
        assert_eq!(dialer.dials.lock().unwrap()[0], "wss://h.example/operator");
        let first = sent.lock().unwrap()[0].clone();
        assert!(first.contains("\"type\":\"hello\""), "{first}");
        assert!(!link.connected());
    }

    #[test]
    fn silence_closes_and_ping_keeps_alive_and_frames_parse() {
        let clock = FakeClock(Arc::new(AtomicU64::new(0)), Arc::new(Mutex::new(vec![])));
        let link = ServerLink::new();
        let sent = Arc::new(Mutex::new(vec![]));
        let mut events = VecDeque::new();
        events.push_back(ReadEvent::Text("not json".into()));
        events.push_back(ReadEvent::Text(json!({"type": "nope"}).to_string()));
        events.push_back(ReadEvent::Text(
            json!({"type": "runner.kill", "runnerId": "r1"}).to_string(),
        ));
        // 60초 동안 ping 이 매 20초 — 살아 있다. 그 뒤 침묵.
        for _ in 0..3 {
            events.push_back(ReadEvent::Ping);
        }
        let conn = ScriptConn {
            events,
            sent,
            clock: clock.clone(),
            step_ms: 20_000,
        };
        let mut dialer = ScriptDialer {
            fails: 0,
            conns: VecDeque::from([conn]),
            link: link.clone(),
            dials: Arc::new(Mutex::new(vec![])),
        };
        let frames = Arc::new(Mutex::new(vec![]));
        let f2 = frames.clone();
        let closes = Arc::new(Mutex::new(vec![]));
        let c2 = closes.clone();
        let mut opts = ServerLinkOptions::new(
            "http://127.0.0.1:1",
            "t",
            Box::new(hello),
            Box::new(move |f| f2.lock().unwrap().push(f)),
        );
        opts.on_close = Some(Box::new(move |r| c2.lock().unwrap().push(r.to_string())));
        link.run(&opts, &mut dialer, &clock);
        assert_eq!(
            *frames.lock().unwrap(),
            vec![ServerToOperatorFrame::RunnerKill {
                runner_id: "r1".into()
            }]
        );
        let first_close = closes.lock().unwrap()[0].clone();
        assert!(first_close.contains("서버 ping 침묵"), "{first_close}");
        // ping 마지막(120초) 뒤 75초를 넘긴 때 끊겼다 — 그 전에는 끊지 않았다.
        assert!(clock.now_ms() > 120_000 + 75_000);
    }

    #[test]
    fn send_only_while_connected_and_debug_hides_token() {
        let link = ServerLink::new();
        assert!(!link.send(&hello()));
        let opts =
            ServerLinkOptions::new("https://h", "sekret-xyz", Box::new(hello), Box::new(|_| {}));
        let d = format!("{opts:?}");
        assert!(!d.contains("sekret-xyz") && d.contains("<redacted>"), "{d}");
    }

    /// s9b: 다시 등록 — 토큰 칸을 바꾸고 `reconnect` 하면 지금 연결을 닫고 새 값으로 다시 붙는다.
    /// 접속 전에 남아 있던 다시 붙기 요청은 새 연결을 끊지 않는다.
    #[test]
    fn reconnect_redials_with_the_renewed_token() {
        struct KickConn {
            on_read: Option<Box<dyn FnOnce() + Send>>,
        }
        impl Conn for KickConn {
            fn read(&mut self) -> ReadEvent {
                if let Some(f) = self.on_read.take() {
                    f();
                }
                ReadEvent::Idle
            }
            fn send(&mut self, _text: &str) -> Result<(), String> {
                Ok(())
            }
            fn close(&mut self) {}
        }
        struct TokDialer {
            conns: VecDeque<KickConn>,
            link: ServerLink,
            tokens: Vec<String>,
        }
        impl Dialer for TokDialer {
            fn dial(&mut self, _url: &str, token: &str) -> Result<Box<dyn Conn>, String> {
                self.tokens.push(token.to_string());
                match self.conns.pop_front() {
                    Some(c) => Ok(Box::new(c)),
                    None => {
                        self.link.stop();
                        Err("done".into())
                    }
                }
            }
        }
        let clock = FakeClock(Arc::new(AtomicU64::new(0)), Arc::new(Mutex::new(vec![])));
        let link = ServerLink::new();
        let token = crate::op_token::SharedToken::new("old");
        let (l, t) = (link.clone(), token.clone());
        let mut dialer = TokDialer {
            conns: VecDeque::from([KickConn {
                on_read: Some(Box::new(move || {
                    t.set("new");
                    l.reconnect();
                })),
            }]),
            link: link.clone(),
            tokens: vec![],
        };
        let reasons = Arc::new(Mutex::new(vec![]));
        let r = reasons.clone();
        let mut opts = ServerLinkOptions::new(
            "https://h.example",
            token,
            Box::new(hello),
            Box::new(|_| {}),
        );
        opts.on_close = Some(Box::new(move |why: &str| {
            r.lock().unwrap().push(why.to_string())
        }));
        // 접속 전에 걸린 요청은 첫 연결을 끊지 않는다(접속 직전에 지운다).
        link.reconnect();
        link.run(&opts, &mut dialer, &clock);
        assert_eq!(dialer.tokens, vec!["old", "new"]);
        assert_eq!(
            reasons.lock().unwrap()[0],
            "다시 등록 — 새 토큰으로 다시 붙는다"
        );
    }

    /// 기다리는 중에 `at` 번째 대기에서 다시 등록이 온다. 깨우지 않으면 그 대기를 다 채운다.
    struct RenewClock {
        fake: FakeClock,
        link: ServerLink,
        at: usize,
        woken: Arc<Mutex<Vec<bool>>>,
    }
    impl Clock for RenewClock {
        fn now_ms(&self) -> u64 {
            self.fake.now_ms()
        }
        fn sleep_ms(&self, ms: u64) {
            self.fake.sleep_ms(ms);
        }
        fn sleep_interruptible(&self, ms: u64, wake: &dyn Fn() -> bool) {
            self.sleep_ms(ms);
            let n = self.fake.1.lock().unwrap().len();
            if n == self.at {
                self.link.reconnect();
            }
            self.woken.lock().unwrap().push(wake());
        }
    }

    /// 거절돼 기다리는 중에 새 등록을 받으면 대기에서 깨고, 그 뒤의 간격은 처음부터 다시 잰다.
    #[test]
    fn a_new_registration_wakes_the_wait_and_resets_the_backoff() {
        let fake = FakeClock(Arc::new(AtomicU64::new(0)), Arc::new(Mutex::new(vec![])));
        let link = ServerLink::new();
        let clock = RenewClock {
            fake: fake.clone(),
            link: link.clone(),
            at: 5,
            woken: Arc::new(Mutex::new(vec![])),
        };
        let mut dialer = ScriptDialer {
            fails: 7,
            conns: VecDeque::new(),
            link: link.clone(),
            dials: Arc::new(Mutex::new(vec![])),
        };
        let opts =
            ServerLinkOptions::new("https://h.example", "t", Box::new(hello), Box::new(|_| {}));
        link.run(&opts, &mut dialer, &clock);
        assert_eq!(
            *clock.woken.lock().unwrap(),
            [false, false, false, false, true, false, false]
        );
        assert_eq!(
            *fake.1.lock().unwrap(),
            [1_000, 2_000, 4_000, 8_000, 16_000, 1_000, 2_000]
        );
    }
}
