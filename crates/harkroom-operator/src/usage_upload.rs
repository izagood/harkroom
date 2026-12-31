//! 이 기기의 Claude 구독 사용량을 연결된 커뮤니티의 서버로 올린다(`usage.report`). 재는 일은 [`crate::claude_usage_poller`] 가 한다.
//!
//! 언제 올리나
//! - 서버가 이 연결에서 `usage.upload` 로 **켜짐을 알린 뒤에만** 올린다. 꺼짐이 오면 그 자리에서 멈춘다. 모르는 옛 서버는 그
//!   프레임을 보내지 않으므로 값이 나가지 않는다. 연결이 끊기면 들은 것을 잊고 다음 연결에서 다시 듣는다.
//! - 이 기기에서 직접 끌 수도 있다 — 이 커뮤니티의 `operator.json` 최상위에 `"usageUpload": false`. 그러면 값을 올리지 않고
//!   「꺼짐」을 **붙을 때마다** 다시 보낸다(서버가 앞의 것을 처리하기 전에 다시 떴을 수 있다). 파일은 매번 다시 읽는다. 있는데
//!   읽지 못하면 켜짐인지 꺼짐인지 모르므로 아무것도 보내지 않는다.
//! - 두 스위치 모두 커뮤니티마다 따로다(오퍼레이터 프로세스 하나가 커뮤니티 하나를 맡는다).
//!
//! 새로고침(`usage.refresh`)
//! - 주인이 누르면 번호 하나가 온다. 두 스위치가 모두 켜져 있을 때만 다시 재고([`ClaudeUsagePoller::refresh`]), 값이 앞과 같아도
//!   그 번호를 실어 한 번 올린다. 기기에서 껐으면 재지 않고 「꺼짐」으로 답한다. 연결이 바뀌면 앞 연결의 번호에는 답하지 않는다.
//!
//! 무엇을 올리나
//! - 풀 안의 계정만. 토큰·원래 계정 id·경로·실패 원문은 싣지 않는다. 이름과 메일은 이 프레임에만 있고 로그에 적지 않는다.
//! - 초기화 시각을 모르면 빈 채로 올린다.
//! - 언제나 그때의 전체 모습이고, 앞서 보낸 것과 같으면 보내지 않는다.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use harkroom_proto::p2::{
    OperatorToServerFrame, UsageReportAccount, UsageReportModel, UsageReportPool, UsageReportWindow,
};
use serde_json::{Map, Value};

use crate::claude_usage_poller::{AccountUsage, ClaudeUsagePoller, PoolUsage};
use crate::local_agents::LocalAgents;
use crate::provider_usage::UsageWindow;
use crate::server_link::ServerLink;

/// `operator.json` 최상위의 이 기기 스위치. 없으면 켜짐, `true` 가 아닌 값은 모두 꺼짐이다.
pub const USAGE_UPLOAD_KEY: &str = "usageUpload";
/// 바뀐 것이 있는지 보는 주기. 서버는 한 기기의 보고를 10초에 하나만 처리한다 — 그보다 길게 잡는다.
const BEAT_EVERY: Duration = Duration::from_secs(15);

/// 다른 새로고침 때문에 기다려 주는 가장 긴 시간. 서버는 90초까지 기다린다 — 재는 시간을 남긴다.
const REFRESH_PATIENCE: Duration = Duration::from_secs(35);

/// 서버의 상한과 같다(`harkroom-server` `core/provider_usage.rs`).
const MAX_FRAME_BYTES: usize = 64 * 1024;
const MAX_POOLS: usize = 16;
const MAX_ACCOUNTS: usize = 32;
const MAX_MODELS: usize = 8;
const MAX_LABEL_CHARS: usize = 120;

/// 이 기기의 스위치.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSwitch {
    On,
    Off,
    /// 설정 파일을 읽지 못했다.
    Unknown,
}

pub fn device_switch<E>(config: Result<Map<String, Value>, E>) -> DeviceSwitch {
    match config {
        Err(_) => DeviceSwitch::Unknown,
        Ok(c) => match c.get(USAGE_UPLOAD_KEY) {
            None | Some(Value::Bool(true)) => DeviceSwitch::On,
            Some(_) => DeviceSwitch::Off,
        },
    }
}

/// 실패 까닭을 정해진 낱말로 — 원문은 싣지 않는다.
fn failure_word(raw: &str) -> &'static str {
    match raw {
        "unauthorized" | "no-credentials" => "signed_out",
        "http-429" => "rate_limited",
        "timeout" => "timeout",
        "network" => "network",
        _ => "other",
    }
}

fn window(w: &UsageWindow) -> Option<UsageReportWindow> {
    Some(UsageReportWindow {
        used_percent: serde_json::Number::from_f64(w.used_percent)?,
        resets_at_ms: w.resets_at_ms.map(|t| t as i64),
    })
}

fn account(a: &AccountUsage) -> UsageReportAccount {
    let e = &a.entry;
    let models: Vec<UsageReportModel> = e
        .model_weekly
        .iter()
        .filter_map(|(label, w)| {
            Some(UsageReportModel {
                label: label.clone(),
                window: window(w)?,
            })
        })
        .take(MAX_MODELS)
        .collect();
    UsageReportAccount {
        account: e.account.clone(),
        label: a
            .label
            .as_ref()
            .map(|l| l.chars().take(MAX_LABEL_CHARS).collect()),
        same_as: e.sign_in.clone(),
        read_at_ms: e.read_at_ms.map(|t| t as i64),
        session: e.session.as_ref().and_then(window),
        weekly: e.weekly.as_ref().and_then(window),
        model_weekly: (!models.is_empty()).then_some(models),
        error: e.error.as_deref().map(|r| failure_word(r).to_owned()),
    }
}

/// 잰 값 → 프레임. 풀 이름이 없는 평평한 구조의 계정은 서버에 풀로 알려지지 않으므로 뺀다.
pub fn report(usage: &[PoolUsage]) -> OperatorToServerFrame {
    let mut pools: Vec<UsageReportPool> = usage
        .iter()
        .filter(|p| !p.pool.is_empty())
        .take(MAX_POOLS)
        .map(|p| UsageReportPool {
            harness: "claude-code".into(),
            pool: p.pool.clone(),
            // 잘라 보낸 목록에서 빠진 계정은 없어진 것이 아니다.
            complete: p.complete && p.accounts.len() <= MAX_ACCOUNTS,
            accounts: p.accounts.iter().take(MAX_ACCOUNTS).map(account).collect(),
        })
        .collect();
    // 서버는 큰 프레임을 통째로 버린다. 보고에 없는 풀은 서버가 건드리지 않으므로 뒤의 풀부터 뺀다.
    loop {
        let frame = OperatorToServerFrame::UsageReport {
            enabled: true,
            pools: pools.clone(),
            refreshed: None,
        };
        let fits = serde_json::to_string(&frame).is_ok_and(|s| s.len() <= MAX_FRAME_BYTES);
        if fits || pools.pop().is_none() {
            return frame;
        }
    }
}

fn off() -> OperatorToServerFrame {
    OperatorToServerFrame::UsageReport {
        enabled: false,
        pools: vec![],
        refreshed: None,
    }
}

fn with_number(mut frame: OperatorToServerFrame, n: Option<i64>) -> OperatorToServerFrame {
    if let OperatorToServerFrame::UsageReport { refreshed, .. } = &mut frame {
        *refreshed = n;
    }
    frame
}

/// 바깥과 닿는 자리.
pub trait Ports {
    fn device_switch(&self) -> DeviceSwitch;
    /// 아직 한 번도 재지 않았으면 `None`.
    fn usage(&self) -> Option<Vec<PoolUsage>>;
    fn send(&self, frame: &OperatorToServerFrame) -> bool;
    /// 다시 잰다. 지금은 차례가 아니면 기다릴 시간.
    fn refresh(&self) -> Result<(), Duration>;
}

#[derive(Default)]
struct State {
    up: bool,
    /// 서버가 이 연결에서 켜짐을 알렸다.
    server_on: bool,
    /// 이 연결에서 마지막으로 보낸 것.
    sent: Option<OperatorToServerFrame>,
    /// 다 쟀고 아직 답하지 않은 새로고침 번호.
    answer: Option<i64>,
}

/// 받은 새로고침 하나 — 어느 연결에서 왔는지 함께 든다.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Asked {
    epoch: u64,
    n: i64,
}

/// 연결 하나의 올리기 상태. 보내기와 스위치 바꾸기가 한 잠금을 쓴다 — 꺼짐을 받은 뒤에 나가는 값이 없다.
#[derive(Default)]
pub struct Uploader(Mutex<State>, std::sync::atomic::AtomicU64);

impl Uploader {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn epoch(&self) -> u64 {
        self.1.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 번호를 받았다. 서버가 켜짐을 알리지 않은 연결이면 듣지 않는다.
    pub fn asked(&self, n: i64) -> Option<Asked> {
        let s = self.state();
        (s.up && s.server_on).then(|| Asked {
            epoch: self.epoch(),
            n,
        })
    }

    /// 다시 재고 답할 준비를 한다. 답할 것이 생겼으면 참 — 보내는 것은 [`Uploader::beat`] 다. 재는 동안 상태 잠금을 쥐지 않는다.
    pub fn refresh(&self, asked: Asked, ports: &dyn Ports, sleep: &dyn Fn(Duration)) -> bool {
        let mut patience = REFRESH_PATIENCE;
        loop {
            {
                let s = self.state();
                if !s.up || !s.server_on || self.epoch() != asked.epoch {
                    return false;
                }
            }
            match ports.device_switch() {
                DeviceSwitch::Unknown => return false,
                DeviceSwitch::Off => break,
                DeviceSwitch::On => match ports.refresh() {
                    Ok(()) => break,
                    Err(w) if w <= patience => {
                        patience -= w;
                        sleep(w);
                    }
                    Err(_) => return false,
                },
            }
        }
        let mut s = self.state();
        if self.epoch() != asked.epoch {
            return false;
        }
        s.answer = Some(asked.n);
        true
    }

    pub fn opened(&self) {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.state() = State {
            up: true,
            ..State::default()
        };
    }

    pub fn closed(&self) {
        *self.state() = State::default();
    }

    pub fn switched(&self, enabled: bool) {
        let mut s = self.state();
        s.server_on = enabled;
        s.sent = None;
    }

    /// 보낼 것이 있으면 보낸다.
    pub fn beat(&self, ports: &dyn Ports) {
        let mut s = self.state();
        if !s.up {
            return;
        }
        let frame = match ports.device_switch() {
            DeviceSwitch::Unknown => return,
            DeviceSwitch::Off => off(),
            DeviceSwitch::On if !s.server_on => return,
            DeviceSwitch::On => match ports.usage() {
                Some(u) => report(&u),
                None => return,
            },
        };
        if s.answer.is_none() && s.sent.as_ref() == Some(&frame) {
            return;
        }
        if ports.send(&with_number(frame.clone(), s.answer)) {
            s.sent = Some(frame);
            s.answer = None;
        }
    }
}

/// 링크가 부르는 손잡이 — 상태를 바꾸고 올리는 스레드를 깨운다.
#[derive(Clone)]
pub struct Handle {
    up: Arc<Uploader>,
    kick: Sender<()>,
    ask: Sender<Asked>,
}

impl Handle {
    /// 새로고침을 맡긴다 — 재는 일은 따로 도는 스레드가 한다. 그동안에도 꺼짐은 곧바로 듣는다.
    pub fn refresh(&self, n: i64) {
        if let Some(a) = self.up.asked(n) {
            let _ = self.ask.send(a);
        }
    }
    pub fn opened(&self) {
        self.up.opened();
        let _ = self.kick.send(());
    }
    pub fn closed(&self) {
        self.up.closed();
    }
    pub fn switched(&self, enabled: bool) {
        self.up.switched(enabled);
        let _ = self.kick.send(());
    }
}

struct Wired {
    link: ServerLink,
    config: LocalAgents,
    poller: Option<ClaudeUsagePoller>,
}

impl Ports for Wired {
    fn device_switch(&self) -> DeviceSwitch {
        device_switch(self.config.read_config_strict())
    }
    fn usage(&self) -> Option<Vec<PoolUsage>> {
        self.poller.as_ref()?.published()
    }
    fn send(&self, frame: &OperatorToServerFrame) -> bool {
        self.link.send(frame)
    }
    fn refresh(&self) -> Result<(), Duration> {
        self.poller.as_ref().map_or(Ok(()), |p| p.refresh())
    }
}

/// 올리는 스레드를 띄운다. 손잡이가 모두 사라지면 끝난다.
pub fn spawn(link: ServerLink, config: LocalAgents, poller: Option<ClaudeUsagePoller>) -> Handle {
    let up = Arc::new(Uploader::default());
    let (kick, rx): (Sender<()>, Receiver<()>) = channel();
    let ports = Arc::new(Wired {
        link,
        config,
        poller,
    });
    let (ask, asks) = channel::<Asked>();
    let (r_up, r_ports, r_kick) = (Arc::clone(&up), Arc::clone(&ports), kick.clone());
    let _ = std::thread::Builder::new()
        .name("usage-refresh".into())
        .spawn(move || {
            while let Ok(mut a) = asks.recv() {
                // 재는 사이 쌓인 것은 마지막 하나만 — 서버도 마지막 번호만 기다린다.
                while let Ok(next) = asks.try_recv() {
                    a = next;
                }
                if r_up.refresh(a, &*r_ports, &std::thread::sleep) {
                    let _ = r_kick.send(());
                }
            }
        });
    let worker = Arc::clone(&up);
    let _ = std::thread::Builder::new()
        .name("usage-upload".into())
        .spawn(move || {
            while let Ok(()) | Err(RecvTimeoutError::Timeout) = rx.recv_timeout(BEAT_EVERY) {
                worker.beat(&*ports);
            }
        });
    Handle { up, kick, ask }
}

#[cfg(test)]
mod tests;
