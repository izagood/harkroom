//! 릴레이 허브(S5.3 C6c-3, TS `ws/relay.ts`) — 러너 PTY ↔ 서버 ↔ 데스크톱 xterm 바이트를 잇는 인메모리 레지스트리.
//!
//! **서버는 불투명 우체국이다.** 프레임의 봉투만 열어 `sessionId` 를 읽고, 바이트(`data`, base64)는 문자열 그대로 옮긴다 —
//! 디코드하면 청크 경계에서 잘린 UTF-8·ANSI 가 깨진다. 바이트 수는 `base64_byte_len` 의 길이 산술로만 센다.
//!
//! **PTY 바이트·키를 DB·로그·tracing 에 남기지 않는다**(security C6c ②③). 이 파일에는 로그 호출이 없다. 감사는 라우트가
//! detach 때 입력 바이트 합 하나만 남긴다.
//!
//! **이벤트 버스를 타지 않는다.** 버스는 워크스페이스 전체 브로드캐스트라, 세션 바이트를 흘리면 모든 소켓이 PTY 출력을 받는다.
//!
//! 이 허브는 소켓도 DB 도 모른다 — 뷰어는 `mpsc` 송신기, 러너는 `RunnerSink`(보냈는가를 돌려주는 함수)로만 본다. 그래서
//! 프레임 순서·writer 승계·키 회수 순서를 소켓 없이 시험한다. 상태 판정은 TS 와 한 줄씩 대응한다(같은 이름을 쓴다).
//!
//! **자리는 (에이전트, 러너 연결)마다 하나다.** 한 에이전트가 여러 기기에 배정되거나 한 기기에 러너가 잠깐 더 뜨면 러너
//! 연결이 여럿 붙는다. 세션의 주인은 그 세션을 알린 연결이고, 멈춤·터미널·입력은 그 연결로만 간다. 한 연결이 나가도 같은
//! 에이전트의 다른 연결 세션은 남는다(TS 판과 앞 판은 에이전트당 자리 하나여서 서로의 세션을 지웠다).
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// 러너에게 보낼 릴레이 프레임(옛 `RelayServerFrame` 모양 — `runnerId` 감싸기는 라우트가 한다). 보냈으면 true.
pub type RunnerSink = Arc<dyn Fn(&Value) -> bool + Send + Sync>;
/// 뷰어 소켓으로 나갈 텍스트 프레임. 닫힌 소켓에 보내도 허브는 멈추지 않는다(close 가 곧 정리한다).
pub type ViewerTx = mpsc::UnboundedSender<String>;

/// TS `ATTENTION_ORPHAN_GRACE_MS`.
pub const ATTENTION_ORPHAN_GRACE: Duration = Duration::from_secs(60);
/// TS `INTERACTIVE_OPEN_TIMEOUT_MS`.
pub const INTERACTIVE_OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// TS `base64ByteLength` — 디코드 없이 길이 산술로만.
pub fn base64_byte_len(data: &str) -> u64 {
    let padding = if data.ends_with("==") {
        2
    } else if data.ends_with('=') {
        1
    } else {
        0
    };
    ((data.len() as u64 * 3) / 4).saturating_sub(padding)
}

/// TS `isPtySize` — 1..=1000 정수.
fn pty_size(v: Option<&Value>) -> Option<u64> {
    v.and_then(Value::as_u64).filter(|n| (1..=1000).contains(n))
}

/// TS `newLocalKey` — 192bit 난수(base64url 32자).
fn new_local_key() -> String {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("os random");
    crate::inbox_today::b64url(&b)
}

fn random_request_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("os random");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// TS `isPoolRank`·`isAccountRank` — 0 이상 안전 정수.
fn rank(v: &Value) -> bool {
    v.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991)
}

pub type Session = Map<String, Value>;

/// 허브 밖으로 나가는 관문 알림(TS `RelayHubHooks`). 화면 바이트는 넘기지 않는다.
#[derive(Debug, Clone, PartialEq)]
pub enum Attention {
    Raised {
        session_id: String,
        channel_id: String,
        thread_root_id: Option<String>,
        agent_account_id: String,
        claude_pool_rank: Option<u64>,
        /// None = 안 실림, Some(None) = null.
        claude_account_rank: Option<Option<u64>>,
    },
    Cleared {
        session_id: String,
        channel_id: String,
        thread_root_id: Option<String>,
        agent_account_id: String,
    },
}
pub type AttentionHook = Arc<dyn Fn(Attention) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelOutcome {
    Ok,
    NotFound,
    NoRunner,
    RunnerOutdated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InteractiveOutcome {
    Opened { session_id: String, created: bool },
    NoRunner,
    RunnerOutdated,
    RunnerTimeout,
    RunnerRejected(Option<String>),
}

struct Viewer {
    id: u64,
    tx: ViewerTx,
    awaiting_replay: bool,
    queued: Vec<String>,
    input_bytes: u64,
    control: bool,
    view_key: Option<String>,
    writer_key: Option<String>,
    gen_: Option<u64>,
    gens: HashSet<u64>,
}

struct Runner {
    agent: String,
    /// 이 연결을 낸 러너의 이름표(링크는 `오퍼레이터 id/러너 id`). 같은 에이전트·같은 이름표로 다시 붙으면 앞 연결을 밀어낸다.
    origin: String,
    sink: RunnerSink,
    sessions: HashMap<String, Session>,
    caps: HashSet<String>,
    /// 첫 announce 를 받았는가 — 그 전에는 `caps` 가 빈 것이 「모른다」일 뿐이다.
    announced: bool,
}

struct Raised {
    agent: String,
    origin: String,
    channel: String,
    thread: Option<String>,
}

struct Pending {
    /// 요청을 보낸 러너 연결 — 답은 그 연결에서만 받는다.
    conn: u64,
    tx: oneshot::Sender<InteractiveOutcome>,
}

/// cancel 확인응답 칸이 사는 시간 — 그 뒤의 ack 는 버리고 칸도 지운다.
const CANCEL_ACK_TTL: Duration = Duration::from_secs(15 * 60);
/// cancel 확인응답 칸 상한 — 넘치면 가장 오래된 칸부터 지운다.
const CANCEL_ACK_CAP: usize = 1024;

/// 멈춤 신호를 보낸 턴 하나 — `message.fail` 의 `canceled` 를 맞춰 볼 근거([`super::stop_record`]).
struct Stop {
    agent: String,
    channel: String,
    thread: String,
    /// 그 턴을 띄운 글(세션의 `causeMessageId`). 옛 러너나 사람이 연 터미널이면 없다.
    cause: Option<String>,
    /// 보낸 때(epoch ms).
    at: i64,
}

/// `cancel_session` 이 연 확인응답 칸. 주인은 cancel 을 보낸 때의 것으로 묶는다(세션이 먼저 끝나도 그 러너의 늦은 ack 는 받는다).
struct CancelAckSlot {
    agent: String,
    /// cancel 을 받은 러너의 이름표 — 같은 에이전트의 다른 러너가 보낸 ack·announce 는 이 칸을 건드리지 못한다.
    origin: String,
    reached: Option<bool>,
    /// 그 주인 러너가 이 세션이 끝났다고 알렸다(`session.ended`·그 세션이 빠진 announce). 남의 러너 frame·러너 끊김으로는 서지 않는다.
    ended: bool,
    opened: Instant,
}

/// cancel 확인 판정 재료(F3). 칸이 없거나 만료됐으면 [`RelayHub::cancel_check`] 가 `None` 이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelCheck {
    /// 러너 확인응답(`None` = 아직 없음).
    pub ack: Option<bool>,
    /// cancel 시점 주인 러너가 끝을 알렸다.
    pub ended: bool,
}

#[derive(Default)]
struct State {
    /// 러너 연결 id → 러너. 한 에이전트에 러너 연결이 여럿일 수 있다(기기 여럿·빌려 띄운 러너).
    runners: HashMap<u64, Runner>,
    /// 에이전트 → 그 러너 연결들(붙은 순서, 끝이 가장 최근).
    conns_of: HashMap<String, Vec<u64>>,
    /// 세션 → 그 세션을 알린 러너 연결. 멈춤·터미널·입력은 이 연결로만 간다.
    owner_of: HashMap<String, u64>,
    /// 삽입 순서 = attach 순서. writer 승계가 끝을 읽는다.
    viewers: HashMap<String, Vec<Viewer>>,
    writer_of: HashMap<String, u64>,
    pty_size_of: HashMap<String, (u64, u64)>,
    attention_raised: HashMap<String, Raised>,
    pending_viewer_counts: HashSet<String>,
    pending_opens: HashMap<String, Pending>,
    /// 서버가 보낸 `session.cancel` 마다 하나씩 여는 확인응답 칸(F1). 칸이 있고 그 cancel 때의 주인 러너가 보낸
    /// `session.cancel.ack` 만 채운다 — 칸 없는 sid·남의 러너 ack 는 버린다. 만료([`CANCEL_ACK_TTL`])·상한([`CANCEL_ACK_CAP`])으로 줄어든다.
    cancel_acks: HashMap<String, CancelAckSlot>,
    /// 보낸 멈춤의 기억, 오래된 것부터. 확인응답 칸과 달리 판정이 끝나도 남는다. 만료([`super::stop_record::KEEP_MS`])·상한
    /// ([`CANCEL_ACK_CAP`])으로 줄어든다.
    stops: VecDeque<Stop>,
    /// 확인되지 않은 cancel 을 뒤에서 지켜보는 sid → 닫을 범위의 기준 시각(F3). sid 당 지켜보기 하나 — 다시 누르면 시각만 늦춘다.
    late_watch: HashMap<String, String>,
    /// 끊긴 러너(에이전트, 이름표)의 관문 정리 세대. 같은 러너가 다시 붙으면 바뀌어 앞 타이머를 무효로 만든다.
    /// 타이머가 제 세대를 보면 칸을 지운다(러너 id 는 계속 새로 생겨서 남겨 두면 쌓인다).
    orphan_epoch: HashMap<(String, String), u64>,
    next_gen: u64,
    next_id: u64,
}

/// 허브 — 프로세스에 하나. 복제는 같은 허브를 가리킨다.
#[derive(Clone)]
pub struct RelayHub {
    state: Arc<Mutex<State>>,
    hook: Option<AttentionHook>,
    grace: Duration,
}

/// 러너 등록 표. `detach` 로 지운다 — 이미 교체됐으면 아무 일도 없다(TS 의 `runners.get(id) !== runner`).
pub struct RunnerReg {
    agent: String,
    origin: String,
    conn: u64,
}

/// 뷰어 하나의 손잡이(TS `ViewerHandle`).
pub struct ViewerHandle {
    hub: RelayHub,
    session_id: String,
    id: u64,
}

fn send_to(v: &Viewer, frame: Value) {
    let _ = v.tx.send(frame.to_string());
}

impl State {
    fn hook_out(&mut self, out: &mut Vec<Attention>, session_id: &str) {
        if let Some(r) = self.attention_raised.remove(session_id) {
            out.push(Attention::Cleared {
                session_id: session_id.to_owned(),
                channel_id: r.channel,
                thread_root_id: r.thread,
                agent_account_id: r.agent,
            });
        }
    }

    /// 그 러너(에이전트, 이름표)가 올린 관문만 내린다 — 같은 에이전트의 다른 러너 것은 두고.
    fn clear_attention_of(
        &mut self,
        out: &mut Vec<Attention>,
        agent: &str,
        origin: &str,
        keep: &HashSet<String>,
    ) {
        let ids: Vec<String> = self
            .attention_raised
            .iter()
            .filter(|(sid, r)| r.agent == agent && r.origin == origin && !keep.contains(*sid))
            .map(|(sid, _)| sid.clone())
            .collect();
        for sid in ids {
            self.hook_out(out, &sid);
        }
    }

    fn forget_size_if_unseen(&mut self, sid: &str) {
        if !self.viewers.contains_key(sid) {
            self.pty_size_of.remove(sid);
        }
    }

    fn broadcast_status(&self, sid: &str, state: &str) {
        for v in self.viewers.get(sid).into_iter().flatten() {
            send_to(v, json!({ "type": "status", "state": state }));
        }
    }

    fn runner_for(&self, sid: &str) -> Option<&Runner> {
        self.owner_of.get(sid).and_then(|c| self.runners.get(c))
    }

    /// 그 에이전트의 그 이름표로 붙어 있는 러너 연결.
    fn conn_of(&self, agent: &str, origin: &str) -> Option<u64> {
        self.conns_of
            .get(agent)?
            .iter()
            .copied()
            .find(|c| self.runners.get(c).is_some_and(|r| r.origin == origin))
    }

    /// 러너 연결 하나를 걷는다 — 그 연결의 세션·열기 요청만 정리하고 같은 에이전트의 다른 연결은 그대로 둔다.
    fn remove_runner(&mut self, conn: u64) -> bool {
        self.drop_runner_sessions(conn);
        let Some(r) = self.runners.remove(&conn) else {
            return false;
        };
        let emptied = match self.conns_of.get_mut(&r.agent) {
            Some(list) => {
                list.retain(|c| *c != conn);
                list.is_empty()
            }
            None => false,
        };
        if emptied {
            self.conns_of.remove(&r.agent);
        }
        self.fail_pending_opens(conn, InteractiveOutcome::NoRunner);
        true
    }

    fn send_runner_of(&self, sid: &str, frame: Value) -> bool {
        self.runner_for(sid).is_some_and(|r| (r.sink)(&frame))
    }

    /// TS `inputDenial`.
    fn input_denial(&self, sid: &str) -> Option<&'static str> {
        let Some(runner) = self.runner_for(sid).filter(|r| r.caps.contains("input")) else {
            return Some("runner-outdated");
        };
        match runner.sessions.get(sid).and_then(|s| s.get("acceptsInput")) {
            Some(Value::Bool(true)) => None,
            Some(Value::Bool(false)) => Some("observe-only"),
            _ => Some("runner-outdated"),
        }
    }

    fn local_capable(&self, sid: &str) -> bool {
        self.runner_for(sid)
            .is_some_and(|r| r.caps.contains("local-terminal"))
    }

    fn viewer_mut(&mut self, sid: &str, id: u64) -> Option<&mut Viewer> {
        self.viewers.get_mut(sid)?.iter_mut().find(|v| v.id == id)
    }

    fn viewer(&self, sid: &str, id: u64) -> Option<&Viewer> {
        self.viewers.get(sid)?.iter().find(|v| v.id == id)
    }

    /// TS `grantLocal` — 못 보냈으면 세대를 주지 않는다.
    fn grant_local(&mut self, sid: &str, id: u64) -> Option<String> {
        if !self.viewer(sid, id)?.control || !self.local_capable(sid) {
            return None;
        }
        self.next_gen += 1;
        let gen_ = self.next_gen;
        let key = new_local_key();
        let frame =
            json!({ "type": "local.writer", "sessionId": sid, "writerKey": key, "gen": gen_ });
        if !self.send_runner_of(sid, frame) {
            return None;
        }
        let v = self.viewer_mut(sid, id)?;
        v.writer_key = Some(key.clone());
        v.gen_ = Some(gen_);
        v.gens.insert(gen_);
        Some(key)
    }

    /// TS `revokeLocal`.
    fn revoke_local(&mut self, sid: &str, id: u64) {
        let Some(v) = self.viewer_mut(sid, id) else {
            return;
        };
        let (Some(_), Some(gen_)) = (v.writer_key.take(), v.gen_.take()) else {
            return;
        };
        if self.local_capable(sid) {
            self.send_runner_of(
                sid,
                json!({ "type": "local.writer", "sessionId": sid, "writerKey": null, "gen": gen_ }),
            );
        }
    }

    /// TS `revokeView`.
    fn revoke_view(&mut self, sid: &str, id: u64) {
        let Some(key) = self.viewer_mut(sid, id).and_then(|v| v.view_key.take()) else {
            return;
        };
        if self.local_capable(sid) {
            self.send_runner_of(
                sid,
                json!({ "type": "local.view", "sessionId": sid, "viewKey": key, "granted": false }),
            );
        }
    }

    /// TS `reconcileLocalWriter` — 입력이 닫혔으면 키를 거둔다(security F1). 열려 있으면 true.
    fn reconcile_local_writer(&mut self, sid: &str) -> bool {
        let Some(&w) = self.writer_of.get(sid) else {
            return false;
        };
        if self
            .viewer(sid, w)
            .and_then(|v| v.writer_key.as_ref())
            .is_none()
        {
            return false;
        }
        if self.input_denial(sid).is_none() {
            return true;
        }
        self.revoke_local(sid, w);
        false
    }

    /// TS `setWriter` — 옛 차례의 로컬 키를 **먼저** 거두고, 강등을 알린 뒤 새 차례를 준다.
    fn set_writer(&mut self, sid: &str, next: Option<u64>) {
        let prev = self.writer_of.get(sid).copied();
        if prev == next {
            return;
        }
        if let Some(p) = prev {
            self.revoke_local(sid, p);
            if let Some(v) = self.viewer(sid, p) {
                send_to(
                    v,
                    json!({ "type": "writer", "writer": false, "resize": false, "reason": "other-writer" }),
                );
            }
        }
        match next {
            Some(n) => {
                self.writer_of.insert(sid.to_owned(), n);
                let denial = self.input_denial(sid);
                let key = if denial.is_none() {
                    self.grant_local(sid, n)
                } else {
                    None
                };
                if let Some(v) = self.viewer(sid, n) {
                    let mut f = json!({ "type": "writer", "writer": denial.is_none(), "resize": true, "reason": denial });
                    if let Some(k) = key {
                        f["writerKey"] = json!(k);
                    }
                    send_to(v, f);
                }
            }
            None => {
                self.writer_of.remove(sid);
            }
        }
    }

    fn notify_viewer_count(&mut self, sid: &str) {
        let count = self.viewers.get(sid).map_or(0, Vec::len);
        if self.send_runner_of(
            sid,
            json!({ "type": "viewer.count", "sessionId": sid, "count": count }),
        ) {
            self.pending_viewer_counts.remove(sid);
        } else {
            self.pending_viewer_counts.insert(sid.to_owned());
        }
    }

    fn register_session(&mut self, conn: u64, mut session: Session) {
        if !self.runners.contains_key(&conn) {
            return;
        }
        let Some(sid) = session
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        // 남의 세션 id 는 덮어쓰지 않는다 — 주인은 그 sid 를 처음 알린 러너 연결이다(security, F3 「끝남」 위조 막기).
        // 같은 에이전트의 다른 러너도 남이다.
        if self.owner_of.get(&sid).is_some_and(|c| *c != conn) {
            return;
        }
        // 계정·풀 **이름**은 받자마자 버린다(#1039) — 순번만 남긴다.
        session.remove("claudeAccount");
        session.remove("claudePool");
        if let Some(runner) = self.runners.get_mut(&conn) {
            runner.sessions.insert(sid.clone(), session);
        }
        self.owner_of.insert(sid, conn);
    }

    fn drop_session(&mut self, out: &mut Vec<Attention>, conn: u64, sid: &str) {
        let Some((agent, origin)) = self
            .runners
            .get(&conn)
            .map(|r| (r.agent.clone(), r.origin.clone()))
        else {
            return;
        };
        if let Some(r) = self.runners.get_mut(&conn) {
            r.sessions.remove(sid);
        }
        // 주인만 끝낼 수 있다(security, F3) — 남의 러너가 보낸 session.ended 는 소유·상태를 건드리지 않는다.
        if self.owner_of.get(sid) != Some(&conn) {
            return;
        }
        self.mark_cancel_ended(&agent, &origin, sid);
        // 소유를 먼저 본다(security n2).
        if self
            .attention_raised
            .get(sid)
            .is_some_and(|r| r.agent == agent)
        {
            self.hook_out(out, sid);
        }
        self.broadcast_status(sid, "ended");
        self.owner_of.remove(sid);
        self.forget_size_if_unseen(sid);
        self.pending_viewer_counts.remove(sid);
    }

    fn fail_pending_opens(&mut self, conn: u64, outcome: InteractiveOutcome) {
        let ids: Vec<String> = self
            .pending_opens
            .iter()
            .filter(|(_, p)| p.conn == conn)
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            if let Some(p) = self.pending_opens.remove(&id) {
                let _ = p.tx.send(outcome.clone());
            }
        }
    }

    fn drop_runner_sessions(&mut self, conn: u64) {
        let sids: Vec<String> = self
            .runners
            .get(&conn)
            .map(|r| r.sessions.keys().cloned().collect())
            .unwrap_or_default();
        for sid in sids {
            if self.owner_of.get(&sid) != Some(&conn) {
                continue;
            }
            self.broadcast_status(&sid, "runner-offline");
            self.owner_of.remove(&sid);
            self.forget_size_if_unseen(&sid);
        }
    }

    /// 주인 러너가 세션 끝을 알렸다 — 그 주인이 연 확인응답 칸에만 적는다(러너 끊김은 끝이 아니다).
    fn mark_cancel_ended(&mut self, agent: &str, origin: &str, sid: &str) {
        if let Some(slot) = self.cancel_acks.get_mut(sid)
            && slot.agent == agent
            && slot.origin == origin
        {
            slot.ended = true;
        }
    }

    /// cancel 을 보낼 때 확인응답 칸을 (다시) 연다. 앞 답은 지우고, 만료된 칸을 치우고, 상한을 넘으면 오래된 칸부터 지운다.
    fn open_cancel_ack(&mut self, sid: &str, agent: String, origin: String, now: Instant) {
        self.cancel_acks
            .retain(|_, slot| now.duration_since(slot.opened) < CANCEL_ACK_TTL);
        self.cancel_acks.remove(sid);
        while self.cancel_acks.len() >= CANCEL_ACK_CAP {
            let Some(oldest) = self
                .cancel_acks
                .iter()
                .min_by_key(|(_, slot)| slot.opened)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.cancel_acks.remove(&oldest);
        }
        self.cancel_acks.insert(
            sid.to_owned(),
            CancelAckSlot {
                agent,
                origin,
                reached: None,
                ended: false,
                opened: now,
            },
        );
    }

    /// 멈춤을 기억한다. 만료된 것을 치우고, 상한이면 가장 오래된 것을 지운다.
    fn remember_stop(&mut self, stop: Stop) {
        let oldest = stop.at - super::stop_record::KEEP_MS;
        self.stops.retain(|s| s.at >= oldest);
        while self.stops.len() >= CANCEL_ACK_CAP {
            self.stops.pop_front();
        }
        self.stops.push_back(stop);
    }
}

/// 이 프로세스의 릴레이 허브 — `operator_hub::set_process_hub` 와 같은 꼴. 라우터 밖(에이전트 사용 중지)에서 도는 세션을 멈출 때 쓴다.
static PROCESS_RELAY: std::sync::OnceLock<RelayHub> = std::sync::OnceLock::new();

/// 두 번째부터는 무시한다(허브는 프로세스에 하나다).
pub fn set_process_relay(hub: RelayHub) {
    let _ = PROCESS_RELAY.set(hub);
}

pub fn process_relay() -> Option<RelayHub> {
    PROCESS_RELAY.get().cloned()
}

impl RelayHub {
    pub fn new(hook: Option<AttentionHook>) -> Self {
        Self::with_grace(hook, ATTENTION_ORPHAN_GRACE)
    }

    pub fn with_grace(hook: Option<AttentionHook>, grace: Duration) -> Self {
        Self {
            state: Arc::default(),
            hook,
            grace,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 관문 알림은 잠금 밖에서 낸다 — 훅이 DB 를 부르는 일을 띄워도 허브를 잡고 있지 않게.
    fn emit(&self, out: Vec<Attention>) {
        if let Some(h) = &self.hook {
            for a in out {
                h(a);
            }
        }
    }

    /// 이름표 없는 러너 하나를 붙인다 — 같은 에이전트의 이름표 없는 앞 연결을 밀어낸다(시험·옛 부름).
    /// 실제 배선은 [`RelayHub::add_runner_as`] 로 러너마다 이름표를 준다.
    pub fn add_runner(&self, agent: &str, sink: RunnerSink) -> RunnerReg {
        self.add_runner_as(agent, "", sink)
    }

    /// 러너 연결 하나를 붙인다. **한 에이전트에 러너 연결이 여럿 붙을 수 있다**(기기 여럿·한 기기에 빌려 띄운 러너) —
    /// 서로의 세션을 지우지 않는다. 같은 에이전트·같은 `origin`(같은 러너가 다시 붙음)일 때만 앞 연결을 밀어낸다.
    pub fn add_runner_as(&self, agent: &str, origin: &str, sink: RunnerSink) -> RunnerReg {
        let mut s = self.lock();
        s.next_id += 1;
        let conn = s.next_id;
        let old = s.conn_of(agent, origin);
        if let Some(old) = old {
            s.remove_runner(old);
        }
        s.runners.insert(
            conn,
            Runner {
                agent: agent.to_owned(),
                origin: origin.to_owned(),
                sink,
                sessions: HashMap::new(),
                caps: HashSet::new(),
                announced: false,
            },
        );
        s.conns_of.entry(agent.to_owned()).or_default().push(conn);
        // 다시 붙었다 — 앞 정리 타이머를 무효로 한다.
        s.orphan_epoch
            .insert((agent.to_owned(), origin.to_owned()), conn);
        RunnerReg {
            agent: agent.to_owned(),
            origin: origin.to_owned(),
            conn,
        }
    }

    /// TS `addRunner` 가 돌려주는 detach. 이 연결의 세션만 걷는다 — 같은 에이전트의 다른 러너 세션은 남는다.
    pub fn detach_runner(&self, reg: &RunnerReg) {
        let key = (reg.agent.clone(), reg.origin.clone());
        let epoch = {
            let mut s = self.lock();
            if !s.remove_runner(reg.conn) {
                return;
            }
            s.next_id += 1;
            let e = s.next_id;
            s.orphan_epoch.insert(key.clone(), e);
            e
        };
        // 관문은 바로 내리지 않는다 — 유예 안에 그 러너가 안 돌아오면 그때 그 러너 것을 내린다(security n1).
        let hub = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(hub.grace).await;
            let mut out = Vec::new();
            {
                let mut s = hub.lock();
                if s.orphan_epoch.get(&key) == Some(&epoch) {
                    s.orphan_epoch.remove(&key);
                    if s.conn_of(&key.0, &key.1).is_none() {
                        s.clear_attention_of(&mut out, &key.0, &key.1, &HashSet::new());
                    }
                }
            }
            hub.emit(out);
        });
    }

    /// 에이전트 이름만으로 넣는 옛 입구(시험) — 그 에이전트에 가장 늦게 붙은 러너 연결의 프레임으로 본다.
    /// 실제 배선은 [`RelayHub::on_runner_frame_of`] 로 프레임을 보낸 연결을 밝힌다.
    pub fn on_runner_frame(&self, agent: &str, frame: &Map<String, Value>) {
        let conn = self
            .lock()
            .conns_of
            .get(agent)
            .and_then(|l| l.last().copied());
        if let Some(conn) = conn {
            self.frame_in(conn, frame);
        }
    }

    /// 그 러너 연결이 보낸 프레임. 이미 밀려났거나 걷힌 연결의 프레임은 버린다.
    pub fn on_runner_frame_of(&self, reg: &RunnerReg, frame: &Map<String, Value>) {
        self.frame_in(reg.conn, frame);
    }

    /// TS `onRunnerFrame` — 옛 릴레이 모양(`announce`·`output`…)으로 풀린 프레임.
    fn frame_in(&self, conn: u64, frame: &Map<String, Value>) {
        let mut out = Vec::new();
        {
            let mut s = self.lock();
            let s = &mut *s;
            let Some((agent_owned, origin_owned)) = s
                .runners
                .get(&conn)
                .map(|r| (r.agent.clone(), r.origin.clone()))
            else {
                return;
            };
            let (agent, origin) = (agent_owned.as_str(), origin_owned.as_str());
            let str_of = |k: &str| frame.get(k).and_then(Value::as_str).map(str::to_owned);
            match frame.get("type").and_then(Value::as_str).unwrap_or("") {
                "announce" => {
                    let Some(list) = frame.get("sessions").and_then(Value::as_array) else {
                        return;
                    };
                    let Some(runner) = s.runners.get_mut(&conn) else {
                        return;
                    };
                    // announce 는 **이 러너 연결의** 목록만 갈아 끼운다 — 같은 에이전트의 다른 러너 세션은 건드리지 않는다.
                    let old: Vec<String> = runner.sessions.drain().map(|(k, _)| k).collect();
                    for sid in old {
                        // 주인 것만 지운다(security, F3).
                        if s.owner_of.get(&sid) == Some(&conn) {
                            s.owner_of.remove(&sid);
                            s.forget_size_if_unseen(&sid);
                        }
                    }
                    for sess in list {
                        if let Value::Object(m) = sess {
                            s.register_session(conn, m.clone());
                        }
                    }
                    let keep: HashSet<String> = s
                        .runners
                        .get(&conn)
                        .map(|r| r.sessions.keys().cloned().collect())
                        .unwrap_or_default();
                    // 「끝남」은 이 러너가 **실어 보낸 목록 원본**으로 판정한다 — 등록 결과(`keep`)는 남의 등록에 밀려 빠질 수 있다(security, F3).
                    let announced: HashSet<&str> = list
                        .iter()
                        .filter_map(|v| v.get("sessionId").and_then(Value::as_str))
                        .collect();
                    // 이 러너가 cancel 시점 주인인 칸 가운데 새 목록에 없는 세션은 끝났다(다시 붙은 러너의 첫 announce 포함).
                    for slot in s.cancel_acks.iter_mut() {
                        if slot.1.agent == agent
                            && slot.1.origin == origin
                            && !announced.contains(slot.0.as_str())
                        {
                            slot.1.ended = true;
                        }
                    }
                    s.clear_attention_of(&mut out, agent, origin, &keep);
                    let caps: HashSet<String> = frame
                        .get("caps")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|c| c.as_str().map(str::to_owned))
                        .collect();
                    let local = caps.contains("local-terminal");
                    if let Some(r) = s.runners.get_mut(&conn) {
                        r.caps = caps;
                        r.announced = true;
                    }
                    // 뷰어 수 화해(TS `resyncViewerCounts`).
                    let mut sids: Vec<String> = keep.into_iter().collect();
                    sids.sort();
                    for sid in &sids {
                        s.notify_viewer_count(sid);
                    }
                    // 로컬 키 재발송 — 열람 키 먼저, writer 키 나중(security ③). 입력이 닫혔으면 거둔다.
                    if local {
                        for sid in &sids {
                            let views: Vec<String> = s
                                .viewers
                                .get(sid)
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v.view_key.clone())
                                .collect();
                            for k in views {
                                s.send_runner_of(sid, json!({ "type": "local.view", "sessionId": sid, "viewKey": k, "granted": true }));
                            }
                            if s.reconcile_local_writer(sid) {
                                let w = s.writer_of.get(sid).copied();
                                let wk = w
                                    .and_then(|w| s.viewer(sid, w))
                                    .and_then(|v| Some((v.writer_key.clone()?, v.gen_?)));
                                if let Some((k, g)) = wk {
                                    s.send_runner_of(sid, json!({ "type": "local.writer", "sessionId": sid, "writerKey": k, "gen": g }));
                                }
                            }
                        }
                    }
                }
                "session.started" => {
                    let Some(Value::Object(sess)) = frame.get("session") else {
                        return;
                    };
                    let Some(sid) = sess
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .filter(|x| !x.is_empty())
                        .map(str::to_owned)
                    else {
                        return;
                    };
                    s.register_session(conn, sess.clone());
                    if s.owner_of.get(&sid) != Some(&conn) {
                        return; // 남의 sid — 등록하지 않았다.
                    }
                    s.broadcast_status(&sid, "running");
                    s.notify_viewer_count(&sid);
                    s.reconcile_local_writer(&sid);
                }
                "session.ended" => {
                    if let Some(sid) = str_of("sessionId") {
                        s.drop_session(&mut out, conn, &sid);
                    }
                }
                ty @ ("interactive.opened" | "interactive.error") => {
                    let Some(rid) = str_of("requestId") else {
                        return;
                    };
                    // 응답은 요청을 보냈던 그 러너에서만 받는다.
                    if s.pending_opens.get(&rid).is_none_or(|p| p.conn != conn) {
                        return;
                    }
                    let p = s.pending_opens.remove(&rid).expect("checked");
                    let outcome = if ty == "interactive.opened" {
                        let Some(sid) = str_of("sessionId") else {
                            return;
                        };
                        InteractiveOutcome::Opened {
                            session_id: sid,
                            created: frame.get("created") == Some(&Value::Bool(true)),
                        }
                    } else {
                        InteractiveOutcome::RunnerRejected(str_of("message"))
                    };
                    let _ = p.tx.send(outcome);
                }
                "session.cancel.ack" => {
                    let (Some(sid), Some(reached)) = (
                        str_of("sessionId"),
                        frame.get("reached").and_then(Value::as_bool),
                    ) else {
                        return;
                    };
                    // 서버가 cancel 을 보내 연 칸이 있고, 그 cancel 때의 주인 러너가 보낸 답만 받는다 —
                    // 칸 없는 sid(보낸 적 없음·만료)·남의 러너 ack 는 버린다(확인 위조·메모리 증가 막기).
                    let now = Instant::now();
                    if let Some(slot) = s.cancel_acks.get_mut(&sid)
                        && slot.agent == agent
                        && slot.origin == origin
                        && now.duration_since(slot.opened) < CANCEL_ACK_TTL
                    {
                        slot.reached = Some(reached);
                    }
                }
                "attention.required" => {
                    let Some(sid) = str_of("sessionId") else {
                        return;
                    };
                    if s.owner_of.get(&sid) != Some(&conn) {
                        return;
                    }
                    let Some(sess) = s.runners.get(&conn).and_then(|r| r.sessions.get(&sid)) else {
                        return;
                    };
                    let channel = sess
                        .get("channelId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let thread = sess
                        .get("threadRootId")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    s.attention_raised.insert(
                        sid.clone(),
                        Raised {
                            agent: agent.to_owned(),
                            origin: origin.to_owned(),
                            channel: channel.clone(),
                            thread: thread.clone(),
                        },
                    );
                    out.push(Attention::Raised {
                        session_id: sid,
                        channel_id: channel,
                        thread_root_id: thread,
                        agent_account_id: agent.to_owned(),
                        claude_pool_rank: frame
                            .get("claudePoolRank")
                            .filter(|v| rank(v))
                            .and_then(Value::as_u64),
                        claude_account_rank: match frame.get("claudeAccountRank") {
                            Some(Value::Null) => Some(None),
                            Some(v) if rank(v) => Some(v.as_u64()),
                            _ => None,
                        },
                    });
                }
                "output" => {
                    let (Some(sid), Some(data)) = (str_of("sessionId"), str_of("data")) else {
                        return;
                    };
                    if s.owner_of.get(&sid) != Some(&conn) {
                        return;
                    }
                    for v in s.viewers.get_mut(&sid).into_iter().flatten() {
                        if v.control {
                            continue;
                        }
                        if v.awaiting_replay {
                            v.queued.push(data.clone());
                        } else {
                            send_to(v, json!({ "type": "output", "data": data }));
                        }
                    }
                }
                "replay" => {
                    let (Some(sid), Some(data)) = (str_of("sessionId"), str_of("data")) else {
                        return;
                    };
                    if s.owner_of.get(&sid) != Some(&conn) {
                        return;
                    }
                    for v in s.viewers.get_mut(&sid).into_iter().flatten() {
                        if !v.awaiting_replay {
                            continue;
                        }
                        send_to(v, json!({ "type": "output", "data": data }));
                        v.awaiting_replay = false;
                        for q in std::mem::take(&mut v.queued) {
                            send_to(v, json!({ "type": "output", "data": q }));
                        }
                    }
                }
                "local.input" => {
                    let Some(sid) = str_of("sessionId") else {
                        return;
                    };
                    if s.owner_of.get(&sid) != Some(&conn) {
                        return;
                    }
                    let safe = |v: Option<&Value>| {
                        v.and_then(Value::as_u64)
                            .filter(|n| *n <= 9_007_199_254_740_991)
                    };
                    let (Some(gen_), Some(bytes)) =
                        (safe(frame.get("gen")), safe(frame.get("bytes")))
                    else {
                        return;
                    };
                    if let Some(v) = s
                        .viewers
                        .get_mut(&sid)
                        .into_iter()
                        .flatten()
                        .find(|v| v.gens.contains(&gen_))
                    {
                        v.input_bytes += bytes;
                    }
                }
                _ => {}
            }
        }
        self.emit(out);
    }

    /// TS `listSessions` — `None` 이면 전체(admin).
    pub fn list_sessions(&self, agents: Option<&[String]>) -> Vec<Session> {
        let s = self.lock();
        let mut out: Vec<Session> = s
            .runners
            .values()
            .filter(|r| agents.is_none_or(|l| l.contains(&r.agent)))
            .flat_map(|r| r.sessions.values().cloned())
            .collect();
        out.sort_by(|a, b| {
            let k = |m: &Session| {
                m.get("startedAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            k(a).cmp(&k(b))
        });
        out
    }

    pub fn get_session(&self, sid: &str) -> Option<Session> {
        let s = self.lock();
        s.runner_for(sid)?.sessions.get(sid).cloned()
    }

    /// TS `addViewer`.
    pub fn add_viewer(&self, sid: &str, tx: ViewerTx, control: bool) -> ViewerHandle {
        let mut s = self.lock();
        s.next_id += 1;
        let id = s.next_id;
        let runner_caps = s.runner_for(sid).map(|r| r.caps.clone());
        let has_runner = runner_caps.is_some();
        let mut control = control
            && runner_caps
                .as_ref()
                .is_some_and(|c| c.contains("local-terminal"));
        let mut view_key = None;
        if control {
            let k = new_local_key();
            if s.send_runner_of(
                sid,
                json!({ "type": "local.view", "sessionId": sid, "viewKey": k, "granted": true }),
            ) {
                view_key = Some(k);
            } else {
                control = false;
            }
        }
        let viewer = Viewer {
            id,
            tx,
            awaiting_replay: has_runner && !control,
            queued: Vec::new(),
            input_bytes: 0,
            control,
            view_key: view_key.clone(),
            writer_key: None,
            gen_: None,
            gens: HashSet::new(),
        };
        if !has_runner {
            send_to(
                &viewer,
                json!({ "type": "status", "state": "runner-offline" }),
            );
        } else {
            send_to(&viewer, json!({ "type": "status", "state": "running" }));
            if let Some(k) = &view_key {
                send_to(&viewer, json!({ "type": "local", "viewKey": k }));
            }
        }
        s.viewers.entry(sid.to_owned()).or_default().push(viewer);
        if has_runner && !control {
            s.send_runner_of(sid, json!({ "type": "replay.request", "sessionId": sid }));
        }
        if runner_caps.as_ref().is_some_and(|c| c.contains("input")) {
            s.set_writer(sid, Some(id));
        } else if let Some(v) = s.viewer(sid, id) {
            send_to(
                v,
                json!({ "type": "writer", "writer": false, "resize": false, "reason": "runner-outdated" }),
            );
        }
        if let (Some(&(cols, rows)), Some(v)) = (s.pty_size_of.get(sid), s.viewer(sid, id)) {
            send_to(v, json!({ "type": "size", "cols": cols, "rows": rows }));
        }
        s.notify_viewer_count(sid);
        drop(s);
        ViewerHandle {
            hub: self.clone(),
            session_id: sid.to_owned(),
            id,
        }
    }

    /// 이 기기의 러너들이 알린 세션. 이름표는 `기기 id/러너` 다([`super::relay_link`]).
    pub fn sessions_on(&self, operator_id: &str) -> Vec<String> {
        let s = self.lock();
        s.runners
            .values()
            .filter(|r| {
                r.origin
                    .split_once('/')
                    .is_some_and(|(op, _)| op == operator_id)
            })
            .flat_map(|r| r.sessions.keys().cloned())
            .collect()
    }

    /// TS `cancelSession`.
    pub fn cancel_session(&self, sid: &str, by_handle: &str) -> CancelOutcome {
        let mut s = self.lock();
        // 멈춤은 그 세션을 알린 러너 연결로만 간다 — 같은 에이전트의 다른 러너는 그 세션을 모른다.
        let Some(runner) = s.owner_of.get(sid).map(|c| s.runners.get(c)) else {
            return CancelOutcome::NotFound;
        };
        let Some(runner) = runner else {
            return CancelOutcome::NoRunner;
        };
        if !runner.caps.contains("cancel") {
            return CancelOutcome::RunnerOutdated;
        }
        let sink = runner.sink.clone();
        let (agent, origin) = (runner.agent.clone(), runner.origin.clone());
        // 신호를 보내기 전에 적는다 — 러너의 「멈췄습니다」 글이 이 기억보다 먼저 올 수 없다.
        let place = |k: &str| {
            let v = runner.sessions.get(sid).and_then(|x| x.get(k));
            v.and_then(Value::as_str).unwrap_or("").to_owned()
        };
        let stop = Stop {
            agent: agent.clone(),
            channel: place("channelId"),
            thread: place("threadRootId"),
            cause: Some(place("causeMessageId")).filter(|c| !c.is_empty()),
            at: super::msg_post::now_ms(),
        };
        s.remember_stop(stop);
        s.open_cancel_ack(sid, agent, origin, Instant::now());
        (sink)(&json!({ "type": "session.cancel", "sessionId": sid, "byHandle": by_handle }));
        CancelOutcome::Ok
    }

    /// `cause` 로 뜬 그 에이전트의 그 스레드 턴에 멈춤 신호를 보냈는가. 양쪽 다 띄운 글을 알면 그 글로만 가른다 — 시각은 서버와 DB 의
    /// 시계가 어긋나 잇따른 두 턴을 못 가른다. 한쪽이라도 모르면 `since`(epoch ms) 뒤의 것을 그 턴의 것으로 본다.
    pub fn stopped_turn(
        &self,
        agent: &str,
        channel: &str,
        thread: &str,
        cause: Option<&str>,
        since: i64,
    ) -> bool {
        self.lock().stops.iter().any(|s| {
            s.agent == agent
                && s.channel == channel
                && s.thread == thread
                && match (s.cause.as_deref(), cause) {
                    (Some(stopped), Some(cause)) => stopped == cause,
                    _ => s.at >= since,
                }
        })
    }

    /// 그 세션에 마지막으로 보낸 cancel 에 러너가 답한 값(F1 `session.cancel.ack`). `None` = 아직 답이 없다(옛 러너 포함).
    /// 칸이 없거나 만료됐으면 `None`.
    pub fn cancel_ack(&self, sid: &str) -> Option<bool> {
        let s = self.lock();
        s.cancel_acks
            .get(sid)
            .filter(|slot| slot.opened.elapsed() < CANCEL_ACK_TTL)
            .and_then(|slot| slot.reached)
    }

    /// 확인응답 칸을 닫는다 — 읽은 쪽(F3 `turn.cancel`)이 판정을 끝내면 부른다.
    pub fn forget_cancel_ack(&self, sid: &str) {
        self.lock().cancel_acks.remove(sid);
    }

    /// 마지막 cancel 의 확인 재료 — 러너 ack 와 「cancel 시점 주인이 끝을 알렸나」. 칸이 없거나 만료됐으면 `None`(확인 못 함).
    pub fn cancel_check(&self, sid: &str) -> Option<CancelCheck> {
        let s = self.lock();
        s.cancel_acks
            .get(sid)
            .filter(|slot| slot.opened.elapsed() < CANCEL_ACK_TTL)
            .map(|slot| CancelCheck {
                ack: slot.reached,
                ended: slot.ended,
            })
    }

    /// 뒤에서 지켜볼 sid 를 건다. 새로 걸었으면 `true`(부른 쪽이 지켜보기를 띄운다). 이미 지켜보는 중이면 닫을 범위 시각만
    /// 새 것으로 늦추고 `false` — sid 당 지켜보기는 하나다.
    pub fn watch_late(&self, sid: &str, cutoff: &str) -> bool {
        let mut s = self.lock();
        let new = !s.late_watch.contains_key(sid);
        s.late_watch.insert(sid.to_owned(), cutoff.to_owned());
        new
    }

    /// 지켜보는 중이면 그 닫을 범위 시각.
    pub fn late_cutoff(&self, sid: &str) -> Option<String> {
        self.lock().late_watch.get(sid).cloned()
    }

    /// 지켜보기를 내린다 — 내려졌으면 그 닫을 범위 시각.
    pub fn unwatch_late(&self, sid: &str) -> Option<String> {
        self.lock().late_watch.remove(sid)
    }

    /// 이 세션을 가진 러너가 cancel 확인응답을 할 줄 아는가(caps `cancel_ack`). 세션·러너를 모르면 false.
    pub fn runner_acks_cancel(&self, sid: &str) -> bool {
        let s = self.lock();
        s.runner_for(sid)
            .is_some_and(|r| r.caps.contains("cancel_ack"))
    }

    /// 그 에이전트의 러너가 하나라도 붙어 있는가.
    pub fn has_runner(&self, agent: &str) -> bool {
        self.lock()
            .conns_of
            .get(agent)
            .is_some_and(|c| !c.is_empty())
    }

    /// 터미널 열기를 보내 답을 들을 수 있는가 — 열 줄 아는 러너가 있거나, 붙은 러너가 모두 첫 announce 를 마쳤다.
    /// 갓 붙어 아직 announce 하지 않은 러너뿐이면 아니다(무엇을 할 줄 아는지 아직 모른다).
    pub fn interactive_known(&self, agent: &str) -> bool {
        let s = self.lock();
        let of: Vec<&Runner> = s
            .conns_of
            .get(agent)
            .into_iter()
            .flatten()
            .filter_map(|c| s.runners.get(c))
            .collect();
        of.iter().any(|r| r.caps.contains("interactive"))
            || (!of.is_empty() && of.iter().all(|r| r.announced))
    }

    /// TS `openInteractive`.
    pub async fn open_interactive(
        &self,
        agent: &str,
        channel_id: &str,
        thread_root_id: &str,
        opened_by_handle: &str,
        size: Option<(u64, u64)>,
        timeout: Duration,
    ) -> InteractiveOutcome {
        let (request_id, rx) = {
            let mut s = self.lock();
            let conns: Vec<u64> = s.conns_of.get(agent).cloned().unwrap_or_default();
            if conns.is_empty() {
                return InteractiveOutcome::NoRunner;
            }
            // 터미널을 열 줄 아는 러너 가운데, 그 스레드의 세션을 이미 가진 러너가 먼저다(그 턴이 도는 기기에서 연다).
            // 없으면 가장 늦게 붙은 러너.
            let able: Vec<u64> = conns
                .iter()
                .rev()
                .copied()
                .filter(|c| {
                    s.runners
                        .get(c)
                        .is_some_and(|r| r.caps.contains("interactive"))
                })
                .collect();
            let mut picked = able.first().copied();
            for c in &able {
                let holds = s.runners.get(c).is_some_and(|r| {
                    r.sessions.values().any(|m| {
                        m.get("channelId").and_then(Value::as_str) == Some(channel_id)
                            && m.get("threadRootId").and_then(Value::as_str) == Some(thread_root_id)
                    })
                });
                if holds {
                    picked = Some(*c);
                    break;
                }
            }
            let Some(conn) = picked else {
                return InteractiveOutcome::RunnerOutdated;
            };
            let Some(sink) = s.runners.get(&conn).map(|r| r.sink.clone()) else {
                return InteractiveOutcome::NoRunner;
            };
            let request_id = random_request_id();
            let (tx, rx) = oneshot::channel();
            s.pending_opens
                .insert(request_id.clone(), Pending { conn, tx });
            let mut f = json!({
                "type": "interactive.open", "requestId": request_id, "channelId": channel_id,
                "threadRootId": thread_root_id, "openedByHandle": opened_by_handle,
            });
            if let Some((c, r)) = size {
                f["cols"] = json!(c);
                f["rows"] = json!(r);
            }
            sink(&f);
            (request_id, rx)
        };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(o)) => o,
            Ok(Err(_)) => InteractiveOutcome::NoRunner,
            Err(_) => {
                self.lock().pending_opens.remove(&request_id);
                InteractiveOutcome::RunnerTimeout
            }
        }
    }
}

impl ViewerHandle {
    /// TS `ViewerHandle.close` — writer 키를 먼저, 그다음 열람 키를 거두고, 승계는 그 뒤.
    pub fn close(&self) {
        let mut s = self.hub.lock();
        let sid = self.session_id.as_str();
        if s.viewer(sid, self.id).is_none() {
            return;
        }
        s.revoke_local(sid, self.id);
        s.revoke_view(sid, self.id);
        let list = s.viewers.get_mut(sid).expect("viewer exists");
        list.retain(|v| v.id != self.id);
        let last = list.last().map(|v| v.id);
        if list.is_empty() {
            s.viewers.remove(sid);
            if !s.owner_of.contains_key(sid) {
                s.pty_size_of.remove(sid);
            }
        }
        if s.writer_of.get(sid) == Some(&self.id) {
            // 떠나는 창은 목록에서 빠졌다 — 강등 통지는 갈 곳이 없으니 차례만 지우고 승계한다.
            s.writer_of.remove(sid);
            s.set_writer(sid, last);
        }
        s.notify_viewer_count(sid);
    }

    /// TS `handleMessage` — 러너로 포워딩했으면 true.
    pub fn handle_message(&self, raw: &str) -> bool {
        let Ok(Value::Object(frame)) = serde_json::from_str::<Value>(raw) else {
            return false;
        };
        let ty = frame.get("type").and_then(Value::as_str).unwrap_or("");
        if ty != "input" && ty != "resize" {
            return false;
        }
        let mut s = self.hub.lock();
        let sid = self.session_id.as_str();
        if s.writer_of.get(sid) != Some(&self.id) {
            return false;
        }
        if !s.runner_for(sid).is_some_and(|r| r.caps.contains("input")) {
            return false;
        }
        if ty == "input" && s.input_denial(sid).is_some() {
            return false;
        }
        if ty == "resize" {
            let (Some(cols), Some(rows)) =
                (pty_size(frame.get("cols")), pty_size(frame.get("rows")))
            else {
                return false;
            };
            s.send_runner_of(
                sid,
                json!({ "type": "resize", "sessionId": sid, "cols": cols, "rows": rows }),
            );
            if s.pty_size_of.get(sid) != Some(&(cols, rows)) {
                s.pty_size_of.insert(sid.to_owned(), (cols, rows));
                for v in s.viewers.get(sid).into_iter().flatten() {
                    send_to(v, json!({ "type": "size", "cols": cols, "rows": rows }));
                }
            }
            return true;
        }
        let Some(data) = frame.get("data").and_then(Value::as_str) else {
            return false;
        };
        s.send_runner_of(
            sid,
            json!({ "type": "input", "sessionId": sid, "data": data }),
        );
        if let Some(v) = s.viewer_mut(sid, self.id) {
            v.input_bytes += base64_byte_len(data);
        }
        true
    }

    /// 이 뷰어가 러너로 흘린 입력 바이트 누계(내용 없음).
    pub fn input_bytes(&self) -> u64 {
        self.hub
            .lock()
            .viewer(&self.session_id, self.id)
            .map_or(0, |v| v.input_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sent = Arc<Mutex<Vec<Value>>>;

    fn runner(hub: &RelayHub, agent: &str) -> (RunnerReg, Sent) {
        let sent: Sent = Arc::default();
        let s2 = sent.clone();
        let reg = hub.add_runner(
            agent,
            Arc::new(move |f: &Value| {
                s2.lock().unwrap().push(f.clone());
                true
            }),
        );
        (reg, sent)
    }

    fn runner_as(hub: &RelayHub, agent: &str, origin: &str) -> (RunnerReg, Sent) {
        let sent: Sent = Arc::default();
        let s2 = sent.clone();
        let reg = hub.add_runner_as(
            agent,
            origin,
            Arc::new(move |f: &Value| {
                s2.lock().unwrap().push(f.clone());
                true
            }),
        );
        (reg, sent)
    }

    /// 그 세션을 가진 러너의 에이전트.
    fn owner_agent(hub: &RelayHub, sid: &str) -> Option<String> {
        hub.lock().runner_for(sid).map(|r| r.agent.clone())
    }

    fn frame(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn sess(sid: &str, agent: &str, thread: &str) -> Value {
        json!({ "sessionId": sid, "agentAccountId": agent, "channelId": "c1", "threadRootId": thread,
                "harness": "claude", "startedAt": "2026-11-16T00:00:00Z", "acceptsInput": true })
    }

    fn announce_of(hub: &RelayHub, reg: &RunnerReg, caps: &[&str], sessions: Vec<Value>) {
        hub.on_runner_frame_of(
            reg,
            &frame(json!({ "type": "announce", "caps": caps, "sessions": sessions })),
        );
    }

    fn ids(list: Vec<Session>) -> Vec<String> {
        list.iter()
            .filter_map(|m| {
                m.get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    }

    fn got(sent: &Sent, ty: &str) -> usize {
        sent.lock()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == ty)
            .count()
    }

    /// 여러 기기: 같은 에이전트에 러너 둘이 붙었다가 하나만 나가도, 남은 러너의 세션은 목록·멈추기에서 그대로 찾힌다.
    /// (앞 판은 둘째 러너가 붙을 때 첫째 세션을 지우고, 둘째가 나갈 때 에이전트 자리를 통째로 지웠다.)
    #[tokio::test]
    async fn second_runner_leaving_keeps_the_other_runners_sessions() {
        let hub = RelayHub::new(None);
        let (r1, to1) = runner_as(&hub, "a1", "op1/r1");
        announce_of(
            &hub,
            &r1,
            &["cancel", "cancel_ack"],
            vec![sess("s1", "a1", "t1")],
        );
        // 둘째 기기의 러너가 붙어 빈 목록을 알린다 — 첫째 세션은 남는다.
        let (r2, to2) = runner_as(&hub, "a1", "op2/r9");
        assert!(hub.get_session("s1").is_some(), "붙기만 해도 지우지 않는다");
        announce_of(&hub, &r2, &["cancel", "cancel_ack"], vec![]);
        assert_eq!(ids(hub.list_sessions(Some(&["a1".to_owned()]))), ["s1"]);
        // 둘째가 나간다 — 첫째 세션은 목록에 남고 멈춤은 첫째 러너로 간다.
        hub.detach_runner(&r2);
        assert_eq!(ids(hub.list_sessions(Some(&["a1".to_owned()]))), ["s1"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert_eq!(got(&to1, "session.cancel"), 1);
        assert_eq!(got(&to2, "session.cancel"), 0);
        assert!(hub.runner_acks_cancel("s1"));
        // 둘째가 나간 뒤에 첫째가 새로 알린 세션도 등록된다(자리가 없어 버려지지 않는다).
        hub.on_runner_frame_of(
            &r1,
            &frame(json!({ "type": "session.started", "session": sess("s2", "a1", "t2") })),
        );
        assert_eq!(ids(hub.list_sessions(Some(&["a1".to_owned()]))).len(), 2);
        // 첫째가 나가면 그 세션만 사라진다.
        hub.detach_runner(&r1);
        assert!(hub.list_sessions(None).is_empty());
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::NotFound);
    }

    /// 두 러너가 각자 세션을 들고 있을 때 멈춤·끝·확인응답은 그 세션을 알린 러너 것만 통한다.
    #[tokio::test]
    async fn frames_are_scoped_to_the_runner_that_announced_the_session() {
        let hub = RelayHub::new(None);
        let (r1, to1) = runner_as(&hub, "a1", "op1/r1");
        let (r2, to2) = runner_as(&hub, "a1", "op2/r9");
        announce_of(
            &hub,
            &r1,
            &["cancel", "cancel_ack"],
            vec![sess("s1", "a1", "t1")],
        );
        announce_of(
            &hub,
            &r2,
            &["cancel", "cancel_ack"],
            vec![sess("s2", "a1", "t2")],
        );
        assert_eq!(hub.cancel_session("s2", "h"), CancelOutcome::Ok);
        assert_eq!(
            (got(&to1, "session.cancel"), got(&to2, "session.cancel")),
            (0, 1)
        );
        // 같은 에이전트의 다른 러너가 보낸 ack·session.ended·빈 announce 는 s2 를 건드리지 못한다.
        hub.on_runner_frame_of(
            &r1,
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s2", "reached": true })),
        );
        hub.on_runner_frame_of(
            &r1,
            &frame(json!({ "type": "session.ended", "sessionId": "s2" })),
        );
        announce_of(&hub, &r1, &["cancel", "cancel_ack"], vec![]);
        assert_eq!(
            hub.cancel_check("s2"),
            Some(CancelCheck {
                ack: None,
                ended: false
            })
        );
        assert_eq!(ids(hub.list_sessions(None)), ["s2"]);
        // 같은 sid 를 다른 러너가 가져가지 못한다.
        announce_of(&hub, &r1, &["cancel"], vec![sess("s2", "a1", "t2")]);
        assert_eq!(hub.cancel_session("s2", "h"), CancelOutcome::Ok);
        assert_eq!(got(&to1, "session.cancel"), 0);
        // 주인 러너의 ack 와 끝은 통한다.
        hub.on_runner_frame_of(
            &r2,
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s2", "reached": true })),
        );
        hub.on_runner_frame_of(
            &r2,
            &frame(json!({ "type": "session.ended", "sessionId": "s2" })),
        );
        assert_eq!(
            hub.cancel_check("s2"),
            Some(CancelCheck {
                ack: Some(true),
                ended: true
            })
        );
    }

    /// 같은 러너(같은 이름표)가 다시 붙으면 앞 연결을 밀어낸다 — 밀려난 연결의 프레임·detach 는 아무 일도 하지 않는다.
    #[tokio::test]
    async fn same_runner_reattaching_replaces_its_old_connection_only() {
        let hub = RelayHub::new(None);
        let (old, _) = runner_as(&hub, "a1", "op1/r1");
        let (other, _) = runner_as(&hub, "a1", "op2/r9");
        announce_of(&hub, &old, &["cancel"], vec![sess("s1", "a1", "t1")]);
        announce_of(&hub, &other, &["cancel"], vec![sess("s2", "a1", "t2")]);
        let (new, to_new) = runner_as(&hub, "a1", "op1/r1");
        assert_eq!(
            ids(hub.list_sessions(None)),
            ["s2"],
            "밀려난 연결의 세션만 빠진다"
        );
        announce_of(&hub, &old, &["cancel"], vec![sess("s1", "a1", "t1")]);
        assert_eq!(
            ids(hub.list_sessions(None)),
            ["s2"],
            "밀려난 연결의 프레임은 버린다"
        );
        announce_of(&hub, &new, &["cancel"], vec![sess("s1", "a1", "t1")]);
        hub.detach_runner(&old);
        assert_eq!(hub.list_sessions(None).len(), 2);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert_eq!(got(&to_new, "session.cancel"), 1);
    }

    /// 터미널 열기는 그 스레드의 세션을 가진 러너로 가고, 답은 요청을 받은 러너 연결에서만 받는다.
    #[tokio::test]
    async fn interactive_open_goes_to_the_runner_holding_that_thread() {
        let hub = RelayHub::new(None);
        let (r1, to1) = runner_as(&hub, "a1", "op1/r1");
        let (r2, to2) = runner_as(&hub, "a1", "op2/r9");
        announce_of(&hub, &r1, &["interactive"], vec![sess("s1", "a1", "t1")]);
        announce_of(&hub, &r2, &["interactive"], vec![]);
        let h2 = hub.clone();
        let task = tokio::spawn(async move {
            h2.open_interactive("a1", "c1", "t1", "me", None, Duration::from_secs(5))
                .await
        });
        let rid = loop {
            if let Some(f) = to1
                .lock()
                .unwrap()
                .iter()
                .find(|f| f["type"] == "interactive.open")
            {
                break f["requestId"].as_str().unwrap().to_owned();
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(got(&to2, "interactive.open"), 0);
        hub.on_runner_frame_of(
            &r2,
            &frame(json!({ "type": "interactive.opened", "requestId": rid, "sessionId": "evil" })),
        );
        // 다른 러너가 나가도 기다리는 요청은 살아 있다.
        hub.detach_runner(&r2);
        hub.on_runner_frame_of(
            &r1,
            &frame(json!({ "type": "interactive.opened", "requestId": rid, "sessionId": "s1" })),
        );
        assert_eq!(
            task.await.unwrap(),
            InteractiveOutcome::Opened {
                session_id: "s1".into(),
                created: false
            }
        );
    }

    /// 관문은 그것을 올린 러너의 것이다 — 같은 에이전트의 다른 러너가 빈 목록을 알리거나 나가도 내려가지 않는다.
    #[tokio::test]
    async fn attention_survives_another_runner_of_the_same_agent() {
        let seen: Arc<Mutex<Vec<Attention>>> = Arc::default();
        let g2 = seen.clone();
        let hub = RelayHub::with_grace(
            Some(Arc::new(move |a| g2.lock().unwrap().push(a))),
            Duration::from_millis(40),
        );
        let (r1, _) = runner_as(&hub, "a1", "op1/r1");
        announce_of(&hub, &r1, &[], vec![sess("s1", "a1", "t1")]);
        hub.on_runner_frame_of(
            &r1,
            &frame(json!({ "type": "attention.required", "sessionId": "s1" })),
        );
        let (r2, _) = runner_as(&hub, "a1", "op2/r9");
        announce_of(&hub, &r2, &[], vec![]);
        hub.detach_runner(&r2);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "올린 것 하나뿐 — 내려가지 않았다"
        );
        assert!(
            hub.lock().orphan_epoch.len() <= 1,
            "나간 러너의 세대 칸은 지운다"
        );
        // 올린 러너가 나가고 안 돌아오면 유예 뒤 내려간다.
        hub.detach_runner(&r1);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(matches!(
            seen.lock().unwrap().last(),
            Some(Attention::Cleared { .. })
        ));
        assert!(hub.lock().orphan_epoch.is_empty());
    }

    fn drain(rx: &mut mpsc::UnboundedReceiver<String>) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(s) = rx.try_recv() {
            out.push(serde_json::from_str(&s).unwrap());
        }
        out
    }

    fn announce(hub: &RelayHub, agent: &str, caps: &[&str]) {
        hub.on_runner_frame(agent, &frame(json!({
            "type": "announce", "caps": caps,
            "sessions": [{ "sessionId": "s1", "agentAccountId": agent, "channelId": "c1", "threadRootId": "t1",
                           "harness": "claude", "startedAt": "2026-11-16T00:00:00Z", "acceptsInput": true,
                           "claudeAccount": "Some Person", "claudePool": "pool-name" }],
        })));
    }

    #[test]
    fn base64_len_matches_ts() {
        assert_eq!(base64_byte_len(""), 0);
        assert_eq!(base64_byte_len("YQ=="), 1);
        assert_eq!(base64_byte_len("YWI="), 2);
        assert_eq!(base64_byte_len("YWJj"), 3);
    }

    #[test]
    fn announce_strips_names_and_replay_precedes_live() {
        let hub = RelayHub::new(None);
        let (_reg, sent) = runner(&hub, "a1");
        announce(&hub, "a1", &["input"]);
        let sess = hub.get_session("s1").unwrap();
        assert!(!sess.contains_key("claudeAccount") && !sess.contains_key("claudePool"));

        let (tx, mut rx) = mpsc::unbounded_channel();
        let _v = hub.add_viewer("s1", tx, false);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "output", "sessionId": "s1", "data": "TElWRQ==" })),
        );
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "replay", "sessionId": "s1", "data": "T0xE" })),
        );
        let outs: Vec<String> = drain(&mut rx)
            .into_iter()
            .filter(|f| f["type"] == "output")
            .map(|f| f["data"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(outs, ["T0xE", "TElWRQ=="]);
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|f| f["type"] == "replay.request")
        );
    }

    #[test]
    fn foreign_runner_cannot_push_bytes() {
        let hub = RelayHub::new(None);
        let (_r1, _) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        announce(&hub, "a1", &["input"]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _v = hub.add_viewer("s1", tx, false);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "replay", "sessionId": "s1", "data": "" })),
        );
        drain(&mut rx);
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "output", "sessionId": "s1", "data": "eA==" })),
        );
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn last_attach_is_writer_and_input_counts_bytes() {
        let hub = RelayHub::new(None);
        let (_reg, sent) = runner(&hub, "a1");
        announce(&hub, "a1", &["input"]);
        let (t1, mut r1) = mpsc::unbounded_channel();
        let v1 = hub.add_viewer("s1", t1, false);
        let (t2, _r2) = mpsc::unbounded_channel();
        let v2 = hub.add_viewer("s1", t2, false);
        assert!(drain(&mut r1).iter().any(|f| f["type"] == "writer"
            && f["writer"] == false
            && f["reason"] == "other-writer"));
        assert!(!v1.handle_message(r#"{"type":"input","data":"YQ=="}"#));
        assert!(v2.handle_message(r#"{"type":"input","data":"YWJj"}"#));
        assert!(!v2.handle_message(r#"{"type":"resize","cols":0,"rows":10}"#));
        assert_eq!(v2.input_bytes(), 3);
        v2.close();
        assert!(v1.handle_message(r#"{"type":"input","data":"YQ=="}"#));
        let counts: Vec<u64> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == "viewer.count")
            .map(|f| f["count"].as_u64().unwrap())
            .collect();
        assert_eq!(counts.last(), Some(&1));
    }

    #[test]
    fn writer_key_revoked_before_demotion_and_view_before_writer_on_reannounce() {
        let hub = RelayHub::new(None);
        let (_reg, sent) = runner(&hub, "a1");
        announce(&hub, "a1", &["input", "local-terminal"]);
        let (t1, _r1) = mpsc::unbounded_channel();
        let _v1 = hub.add_viewer("s1", t1, true);
        sent.lock().unwrap().clear();
        let (t2, _r2) = mpsc::unbounded_channel();
        let _v2 = hub.add_viewer("s1", t2, true);
        let kinds: Vec<(String, bool)> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == "local.writer")
            .map(|f| {
                (
                    f["type"].as_str().unwrap().to_owned(),
                    f["writerKey"].is_null(),
                )
            })
            .collect();
        // 옛 키 회수(null) 가 새 키 발급보다 먼저.
        assert_eq!(
            kinds,
            [
                ("local.writer".into(), true),
                ("local.writer".into(), false)
            ]
        );

        sent.lock().unwrap().clear();
        announce(&hub, "a1", &["input", "local-terminal"]);
        let order: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == "local.view" || f["type"] == "local.writer")
            .map(|f| f["type"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(order, ["local.view", "local.view", "local.writer"]);
    }

    #[test]
    fn input_closed_revokes_writer_key() {
        let hub = RelayHub::new(None);
        let (_reg, sent) = runner(&hub, "a1");
        announce(&hub, "a1", &["input", "local-terminal"]);
        let (t1, _r1) = mpsc::unbounded_channel();
        let _v1 = hub.add_viewer("s1", t1, true);
        sent.lock().unwrap().clear();
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.started", "session": {
            "sessionId": "s1", "agentAccountId": "a1", "channelId": "c1", "threadRootId": "t1",
            "harness": "claude", "startedAt": "2026-11-16T00:00:00Z", "acceptsInput": false } })),
        );
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|f| f["type"] == "local.writer" && f["writerKey"].is_null())
        );
    }

    #[test]
    fn cancel_outcomes() {
        let hub = RelayHub::new(None);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::NotFound);
        let (_reg, sent) = runner(&hub, "a1");
        announce(&hub, "a1", &["input"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::RunnerOutdated);
        announce(&hub, "a1", &["cancel"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|f| f["type"] == "session.cancel" && f["byHandle"] == "h")
        );
    }

    /// F1: 러너의 `session.cancel.ack` 를 그 세션 주인 러너에게서만 받아 적고, 새 cancel 을 보내면 앞 답을 지운다.
    /// `runner_acks_cancel` 은 caps `cancel_ack` 로 가른다(옛 러너 = 확인 불가).
    #[test]
    fn cancel_ack_is_owner_checked_and_reset_per_cancel() {
        let hub = RelayHub::new(None);
        let (_r1, _) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        announce(&hub, "a1", &["cancel"]);
        assert!(!hub.runner_acks_cancel("s1"));
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert!(hub.runner_acks_cancel("s1"));
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert_eq!(hub.cancel_ack("s1"), None);
        // 남의 러너가 보낸 ack 는 버린다.
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s1", "reached": true })),
        );
        assert_eq!(hub.cancel_ack("s1"), None);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s1", "reached": false })),
        );
        assert_eq!(hub.cancel_ack("s1"), Some(false));
        // 다시 보내면 앞 답은 지워진다.
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert_eq!(hub.cancel_ack("s1"), None);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s1", "reached": true })),
        );
        assert_eq!(hub.cancel_ack("s1"), Some(true));
        hub.forget_cancel_ack("s1");
        assert_eq!(hub.cancel_ack("s1"), None);
    }

    /// security #3085: 서버가 cancel 을 보낸 적 없는 sid 의 ack 는 칸을 만들지 않고 버린다(주인 러너가 보내도).
    #[test]
    fn cancel_ack_without_cancel_is_ignored() {
        let hub = RelayHub::new(None);
        let (_r1, _) = runner(&hub, "a1");
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        for sid in ["s1", "never-seen"] {
            hub.on_runner_frame(
                "a1",
                &frame(json!({ "type": "session.cancel.ack", "sessionId": sid, "reached": true })),
            );
            assert_eq!(hub.cancel_ack(sid), None);
        }
        assert!(hub.lock().cancel_acks.is_empty());
    }

    /// security #3085: 세션이 끝나 주인이 빠진 뒤에도 칸의 주인은 cancel 때의 러너로 묶인다 —
    /// 남의 러너 ack 는 버리고, 원래 주인의 늦은 ack 는 받는다.
    #[test]
    fn cancel_ack_after_session_end_only_from_cancel_time_owner() {
        let hub = RelayHub::new(None);
        let (_r1, _) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.ended", "sessionId": "s1" })),
        );
        assert!(!hub.lock().owner_of.contains_key("s1"));
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s1", "reached": true })),
        );
        assert_eq!(hub.cancel_ack("s1"), None);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.cancel.ack", "sessionId": "s1", "reached": true })),
        );
        assert_eq!(hub.cancel_ack("s1"), Some(true));
    }

    /// 남의 러너 frame 은 세션 소유를 지우거나 빼앗지 못하고 「끝남」을 세우지 못한다(F3).
    #[test]
    fn foreign_runner_cannot_end_or_take_over_session() {
        let hub = RelayHub::new(None);
        let (_r1, _) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        let live = |hub: &RelayHub| owner_agent(hub, "s1");
        // 남의 session.ended
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "session.ended", "sessionId": "s1" })),
        );
        // 남의 announce 가 같은 sid 를 싣고, 다음 announce 에서 빼기
        announce(&hub, "a2", &["cancel", "cancel_ack"]);
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "announce", "caps": [], "sessions": [] })),
        );
        // 남의 session.started
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "session.started", "session": { "sessionId": "s1", "agentAccountId": "a2" } })),
        );
        assert_eq!(live(&hub).as_deref(), Some("a1"));
        assert!(
            hub.list_sessions(Some(&["a2".to_owned()])).is_empty(),
            "a2 는 그 sid 를 등록하지 못했다"
        );
        assert_eq!(
            hub.cancel_check("s1"),
            Some(CancelCheck {
                ack: None,
                ended: false
            })
        );
        // 주인의 session.ended 만 끝을 세운다.
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.ended", "sessionId": "s1" })),
        );
        assert_eq!(live(&hub), None);
        assert_eq!(
            hub.cancel_check("s1"),
            Some(CancelCheck {
                ack: None,
                ended: true
            })
        );
    }

    /// 주인 러너가 끊긴 것은 끝이 아니다. 다시 붙어 그 세션 없이 announce 하면 끝이다(F3).
    #[tokio::test]
    async fn runner_drop_is_not_ended_but_reannounce_without_session_is() {
        let hub = RelayHub::new(None);
        let (r1, _) = runner(&hub, "a1");
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        hub.detach_runner(&r1);
        assert_eq!(hub.cancel_check("s1").map(|c| c.ended), Some(false));
        let (_r1b, _) = runner(&hub, "a1");
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "announce", "caps": ["cancel", "cancel_ack"], "sessions": [] })),
        );
        assert_eq!(hub.cancel_check("s1").map(|c| c.ended), Some(true));
        // 다시 cancel 하면 칸이 새로 열려 끝 표시도 지워진다(세션이 살아 있어야 cancel 이 간다).
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert_eq!(hub.cancel_check("s1").map(|c| c.ended), Some(false));
    }

    /// 주인이 끊긴 틈에 남이 같은 sid 를 등록해도, 주인이 그 sid 를 싣고 다시 announce 하면 끝이 아니다(F3).
    #[tokio::test]
    async fn reannounce_with_session_taken_meanwhile_is_not_ended() {
        let hub = RelayHub::new(None);
        let (r1, _) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        hub.detach_runner(&r1);
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "session.started", "session": { "sessionId": "s1", "agentAccountId": "a2" } })),
        );
        assert_eq!(owner_agent(&hub, "s1").as_deref(), Some("a2"));
        let (_r1b, _) = runner(&hub, "a1");
        announce(&hub, "a1", &["cancel", "cancel_ack"]);
        assert_eq!(hub.cancel_check("s1").map(|c| c.ended), Some(false));
    }

    /// 뒤에서 지켜보기는 sid 당 하나 — 다시 걸면 기준 시각만 바뀐다.
    #[test]
    fn late_watch_is_one_per_session() {
        let hub = RelayHub::new(None);
        assert!(hub.watch_late("s1", "t1"));
        assert!(!hub.watch_late("s1", "t2"));
        assert_eq!(hub.late_cutoff("s1").as_deref(), Some("t2"));
        assert_eq!(hub.unwatch_late("s1").as_deref(), Some("t2"));
        assert_eq!(hub.late_cutoff("s1"), None);
        assert!(hub.watch_late("s1", "t3"));
    }

    /// 보낸 멈춤은 확인응답 칸을 닫고 러너가 나가도 기억에 남는다. 못 보낸 멈춤과 다른 자리는 기억하지 않는다.
    #[tokio::test]
    async fn sent_stops_are_remembered_by_place() {
        let hub = RelayHub::new(None);
        let (r1, to1) = runner_as(&hub, "a1", "op1/r1");
        announce_of(&hub, &r1, &["cancel"], vec![sess("s1", "a1", "t1")]);
        assert_eq!(hub.cancel_session("nope", "h"), CancelOutcome::NotFound);
        assert!(!hub.stopped_turn("a1", "c1", "t1", None, 0));
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        assert_eq!(got(&to1, "session.cancel"), 1);
        hub.forget_cancel_ack("s1");
        hub.detach_runner(&r1);
        assert!(hub.stopped_turn("a1", "c1", "t1", None, 0));
        assert!(!hub.stopped_turn("a2", "c1", "t1", None, 0));
        assert!(!hub.stopped_turn("a1", "c2", "t1", None, 0));
        assert!(!hub.stopped_turn("a1", "c1", "t2", None, 0));
        assert!(!hub.stopped_turn("a1", "c1", "t1", None, i64::MAX));
    }

    /// 양쪽 다 띄운 글을 알면 시각과 상관없이 그 글로만 가른다. 부르는 쪽이 모르면 시각으로 본다.
    #[tokio::test]
    async fn a_stop_belongs_to_the_turn_its_message_started() {
        let hub = RelayHub::new(None);
        let (r1, _) = runner_as(&hub, "a1", "op1/r1");
        let mut s = sess("s1", "a1", "t1");
        s["causeMessageId"] = json!("m1");
        announce_of(&hub, &r1, &["cancel"], vec![s]);
        assert_eq!(hub.cancel_session("s1", "h"), CancelOutcome::Ok);
        for since in [0, i64::MAX] {
            assert!(hub.stopped_turn("a1", "c1", "t1", Some("m1"), since));
            assert!(!hub.stopped_turn("a1", "c1", "t1", Some("m2"), since));
        }
        assert!(hub.stopped_turn("a1", "c1", "t1", None, 0));
        assert!(!hub.stopped_turn("a1", "c1", "t1", None, i64::MAX));
    }

    /// 멈춤의 기억은 만료로 치워지고 상한을 넘지 않는다.
    #[test]
    fn remembered_stops_expire_and_are_capped() {
        let hub = RelayHub::new(None);
        let mut s = hub.lock();
        let stop = |thread: &str, at: i64| Stop {
            agent: "a1".into(),
            channel: "c1".into(),
            thread: thread.into(),
            cause: None,
            at,
        };
        s.remember_stop(stop("stale", 0));
        for i in 0..CANCEL_ACK_CAP + 10 {
            s.remember_stop(stop(
                &format!("t{i}"),
                super::super::stop_record::KEEP_MS + 1,
            ));
        }
        assert_eq!(s.stops.len(), CANCEL_ACK_CAP);
        assert_eq!(s.stops[0].thread, "t10");
    }

    /// 칸은 만료로 치워지고 상한을 넘지 않는다.
    #[test]
    fn cancel_ack_slots_expire_and_are_capped() {
        let hub = RelayHub::new(None);
        let t0 = Instant::now();
        let old = t0
            .checked_sub(CANCEL_ACK_TTL + Duration::from_secs(1))
            .unwrap_or(t0);
        {
            let mut s = hub.lock();
            s.open_cancel_ack("stale", "a1".into(), String::new(), old);
            for i in 0..CANCEL_ACK_CAP + 10 {
                s.open_cancel_ack(&format!("s{i}"), "a1".into(), String::new(), t0);
            }
            assert_eq!(s.cancel_acks.len(), CANCEL_ACK_CAP);
            assert!(!s.cancel_acks.contains_key("stale"));
        }
        // 만료된 칸에는 ack 가 붙지 않는다.
        if old < t0 {
            hub.lock()
                .open_cancel_ack("late", "a1".into(), String::new(), old);
            hub.on_runner_frame(
                "a1",
                &frame(
                    json!({ "type": "session.cancel.ack", "sessionId": "late", "reached": true }),
                ),
            );
            assert_eq!(hub.cancel_ack("late"), None);
        }
    }

    #[test]
    fn attention_is_owner_checked_and_cleared_on_end() {
        let got: Arc<Mutex<Vec<Attention>>> = Arc::default();
        let g2 = got.clone();
        let hub = RelayHub::new(Some(Arc::new(move |a| g2.lock().unwrap().push(a))));
        let (_r1, _) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        announce(&hub, "a1", &[]);
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "attention.required", "sessionId": "s1" })),
        );
        assert!(got.lock().unwrap().is_empty());
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "attention.required", "sessionId": "s1", "claudePoolRank": 1 })),
        );
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "session.ended", "sessionId": "s1" })),
        );
        assert_eq!(got.lock().unwrap().len(), 1);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "session.ended", "sessionId": "s1" })),
        );
        let g = got.lock().unwrap();
        assert!(matches!(&g[1], Attention::Cleared { session_id, .. } if session_id == "s1"));
    }

    #[tokio::test]
    async fn interactive_open_round_trip_and_spoof() {
        let hub = RelayHub::new(None);
        let (_r1, sent) = runner(&hub, "a1");
        let (_r2, _) = runner(&hub, "a2");
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "announce", "sessions": [], "caps": ["interactive"] })),
        );
        let h2 = hub.clone();
        let task = tokio::spawn(async move {
            h2.open_interactive("a1", "c1", "t1", "me", None, Duration::from_secs(5))
                .await
        });
        let rid = loop {
            if let Some(f) = sent
                .lock()
                .unwrap()
                .iter()
                .find(|f| f["type"] == "interactive.open")
            {
                break f["requestId"].as_str().unwrap().to_owned();
            }
            tokio::task::yield_now().await;
        };
        hub.on_runner_frame(
            "a2",
            &frame(json!({ "type": "interactive.opened", "requestId": rid, "sessionId": "evil" })),
        );
        hub.on_runner_frame("a1", &frame(json!({ "type": "interactive.opened", "requestId": rid, "sessionId": "s9", "created": true })));
        assert_eq!(
            task.await.unwrap(),
            InteractiveOutcome::Opened {
                session_id: "s9".into(),
                created: true
            }
        );
        assert_eq!(
            hub.open_interactive("a3", "c", "t", "me", None, Duration::from_millis(10))
                .await,
            InteractiveOutcome::NoRunner
        );
    }

    #[tokio::test]
    async fn orphan_attention_cleared_after_grace_unless_runner_returns() {
        let got: Arc<Mutex<Vec<Attention>>> = Arc::default();
        let g2 = got.clone();
        let hub = RelayHub::with_grace(
            Some(Arc::new(move |a| g2.lock().unwrap().push(a))),
            Duration::from_millis(80),
        );
        let (reg, _) = runner(&hub, "a1");
        announce(&hub, "a1", &[]);
        hub.on_runner_frame(
            "a1",
            &frame(json!({ "type": "attention.required", "sessionId": "s1" })),
        );
        hub.detach_runner(&reg);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (reg2, _) = runner(&hub, "a1");
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            got.lock().unwrap().len(),
            1,
            "runner came back — gate stays"
        );
        // 다시 떠나고 아무도 안 돌아오면 유예 뒤 내린다.
        hub.on_runner_frame("a1", &frame(json!({ "type": "announce", "caps": [], "sessions": [
            { "sessionId": "s1", "agentAccountId": "a1", "channelId": "c1", "threadRootId": "t1", "startedAt": "x" }] })));
        hub.detach_runner(&reg2);
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert!(matches!(
            got.lock().unwrap().last(),
            Some(Attention::Cleared { .. })
        ));
    }
}
