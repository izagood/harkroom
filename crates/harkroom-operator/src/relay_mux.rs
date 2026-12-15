//! 릴레이 다중화기(s21b-2) — TS `relayMux.ts`·`runnerLink.ts::wrapRunnerFrame/unwrapServerFrame` 의 이식.
//!
//! 러너 프레임에 `runnerId` 를 붙여 서버 채널에 싣고, 서버 프레임의 `runnerId` 로 러너를 골라 링크에 내려보낸다.
//! **해석하지 않는다** — 읽는 것은 세션 목록 하나다. 서버가 다시 붙으면 `resync` 가 러너별 `runner.announce` 를 다시 낸다
//! (서버는 소켓이 끊기면 러너의 세션을 버리고, 러너는 서버가 끊긴 것을 모른다).
//!
//! 러너 프레임은 꼴을 여기서 확인한다 — 필드가 빠졌거나 타입이 틀리면 서버로 보내지 않는다(TS 는 타입 검사에 맡겼다).
//! 러너는 오퍼레이터의 능력(`local-terminal`)을 주장하지 못한다(security n2) — announce 의 caps 에서 지운다.
//! 로컬 터미널 허브가 있으면 오퍼레이터가 `local-terminal` 을 덧붙인다(`with_extra_caps`, TS `extraCaps`).
use harkroom_proto::p2::{OperatorToServerFrame, ServerToOperatorFrame};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

/// 러너가 아니라 오퍼레이터만 가질 수 있는 능력.
const OPERATOR_CAPS: [&str; 1] = ["local-terminal"];

/// 다중화기가 쓰는 바깥. 시험은 가짜를 준다.
pub trait RelayMuxDeps: Send + Sync {
    /// 러너 링크로. 러너가 없으면 false.
    fn send_to_runner(&self, runner_id: &str, frame: &Value) -> bool;
    fn is_linked(&self, runner_id: &str) -> bool;
    /// 서버 채널로. 안 붙어 있으면 false — 그때의 손실은 `resync` 가 메운다(세션 목록에 한해).
    fn send_to_server(&self, frame: &OperatorToServerFrame) -> bool;
    fn log(&self, line: &str);
    /// 이 러너로 가는 터미널 열기를 거절할 까닭(TS `refuseInteractive`, C1 후속). 이 판의 Rust 오퍼레이터는 API 키 연결을 모르므로 늘 없다.
    fn refuse_interactive(&self, _runner_id: &str) -> Option<String> {
        None
    }
}

#[derive(Default)]
struct Known {
    /// 도착 순서를 지킨다(TS Map).
    sessions: Vec<(String, Value)>,
    caps: Option<Vec<Value>>,
}

pub struct RelayMux {
    deps: Box<dyn RelayMuxDeps>,
    known: Mutex<HashMap<String, Known>>,
    extra_caps: Vec<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn session_id_of(session: &Value) -> Option<String> {
    s(session, "sessionId")
}

/// 러너 프레임 → 서버 채널 프레임. 모르는 타입·틀린 꼴은 `None`(TS `wrapRunnerFrame`, `session.updated` 도 TS 처럼 넘기지 않는다).
pub fn wrap_runner_frame(runner_id: &str, f: &Value) -> Option<OperatorToServerFrame> {
    let runner_id = runner_id.to_string();
    let ty = f.get("type").and_then(Value::as_str)?;
    Some(match ty {
        "announce" => OperatorToServerFrame::RunnerAnnounce {
            runner_id,
            sessions: f.get("sessions")?.as_array()?.clone(),
            caps: match f.get("caps") {
                None => None,
                Some(c) => Some(c.as_array()?.clone()),
            },
        },
        "session.started" => {
            let session = f.get("session")?;
            session_id_of(session)?;
            OperatorToServerFrame::SessionStarted {
                runner_id,
                session: session.clone(),
            }
        }
        "session.ended" => OperatorToServerFrame::SessionEnded {
            runner_id,
            session_id: s(f, "sessionId")?,
        },
        "output" => OperatorToServerFrame::PtyOutput {
            runner_id,
            session_id: s(f, "sessionId")?,
            bytes: s(f, "data")?,
        },
        "replay" => OperatorToServerFrame::PtyReplay {
            runner_id,
            session_id: s(f, "sessionId")?,
            bytes: s(f, "data")?,
        },
        "interactive.opened" => OperatorToServerFrame::InteractiveOpened {
            runner_id,
            request_id: s(f, "requestId")?,
            session_id: s(f, "sessionId")?,
            created: f.get("created")?.as_bool()?,
        },
        "interactive.error" => OperatorToServerFrame::InteractiveError {
            runner_id,
            request_id: s(f, "requestId")?,
            message: s(f, "message")?,
        },
        "session.cancel.ack" => OperatorToServerFrame::SessionCancelAck {
            runner_id,
            session_id: s(f, "sessionId")?,
            reached: f.get("reached")?.as_bool()?,
        },
        "attention.required" => OperatorToServerFrame::AttentionRequired {
            runner_id,
            session_id: s(f, "sessionId")?,
            screen: s(f, "screen")?,
            // 계정 이름(`accountLabel`, 옛 러너)은 넘기지 않는다 — 순번만(칩 ③).
            claude_pool_rank: f
                .get("claudePoolRank")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok()),
            claude_account_rank: match f.get("claudeAccountRank") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => v.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some),
            },
        },
        "local.input" => OperatorToServerFrame::LocalInput {
            runner_id,
            session_id: s(f, "sessionId")?,
            r#gen: f.get("gen")?.as_i64()?,
            bytes: f.get("bytes")?.as_i64()?,
        },
        _ => return None,
    })
}

/// 러너의 `output`·`replay` 프레임을 **소유한 채로** 서버 채널 프레임으로 옮긴다 — `wrap_runner_frame` 의 두 갈래와
/// 같은 판정(`sessionId`·`data` 가 문자열이어야 한다)이고, 본문(`data`)을 복사하지 않는다.
fn wrap_pty_frame(runner_id: &str, f: Value, replay: bool) -> Option<OperatorToServerFrame> {
    let Value::Object(mut m) = f else {
        return None;
    };
    let (Some(Value::String(session_id)), Some(Value::String(bytes))) =
        (m.remove("sessionId"), m.remove("data"))
    else {
        return None;
    };
    let runner_id = runner_id.to_string();
    Some(if replay {
        OperatorToServerFrame::PtyReplay {
            runner_id,
            session_id,
            bytes,
        }
    } else {
        OperatorToServerFrame::PtyOutput {
            runner_id,
            session_id,
            bytes,
        }
    })
}

/// 서버 채널 프레임 → (runnerId, 러너 프레임). 오퍼레이터 자신의 말이면 `None`(TS `unwrapServerFrame`).
pub fn unwrap_server_frame(f: &ServerToOperatorFrame) -> Option<(String, Value)> {
    use ServerToOperatorFrame as S;
    Some(match f {
        S::PtyReplayRequest {
            runner_id,
            session_id,
        } => (
            runner_id.clone(),
            json!({"type": "replay.request", "sessionId": session_id}),
        ),
        S::PtyInput {
            runner_id,
            session_id,
            bytes,
        } => (
            runner_id.clone(),
            json!({"type": "input", "sessionId": session_id, "data": bytes}),
        ),
        S::PtyResize {
            runner_id,
            session_id,
            cols,
            rows,
        } => (
            runner_id.clone(),
            json!({"type": "resize", "sessionId": session_id, "cols": cols, "rows": rows}),
        ),
        S::ViewerCount {
            runner_id,
            session_id,
            count,
        } => (
            runner_id.clone(),
            json!({"type": "viewer.count", "sessionId": session_id, "count": count}),
        ),
        S::SessionCancel {
            runner_id,
            session_id,
            by_handle,
        } => (
            runner_id.clone(),
            json!({"type": "session.cancel", "sessionId": session_id, "byHandle": by_handle}),
        ),
        S::InteractiveOpen {
            runner_id,
            request_id,
            channel_id,
            thread_root_id,
            opened_by_handle,
            cols,
            rows,
        } => {
            let mut m = Map::new();
            m.insert("type".into(), json!("interactive.open"));
            m.insert("requestId".into(), json!(request_id));
            m.insert("channelId".into(), json!(channel_id));
            m.insert("threadRootId".into(), json!(thread_root_id));
            m.insert("openedByHandle".into(), json!(opened_by_handle));
            if let Some(c) = cols {
                m.insert("cols".into(), json!(c));
            }
            if let Some(r) = rows {
                m.insert("rows".into(), json!(r));
            }
            (runner_id.clone(), Value::Object(m))
        }
        _ => return None,
    })
}

impl RelayMux {
    pub fn new(deps: Box<dyn RelayMuxDeps>) -> Self {
        Self {
            deps,
            known: Mutex::new(HashMap::new()),
            extra_caps: Vec::new(),
        }
    }

    /// 오퍼레이터 자신의 통지를 그 러너에게(서버 프레임이 아니다 — 터미널 프레임 판정을 거치지 않는다). 러너가 없으면 false.
    pub fn notify_runner(&self, runner_id: &str, frame: &Value) -> bool {
        self.deps.send_to_runner(runner_id, frame)
    }

    /// 오퍼레이터가 announce 에 덧붙일 능력(TS `extraCaps`). 로컬 터미널 허브가 있을 때 `local-terminal`.
    pub fn with_extra_caps(mut self, caps: &[&str]) -> Self {
        self.extra_caps = caps.iter().map(|c| c.to_string()).collect();
        self
    }

    /// 러너가 주장한 caps 에서 오퍼레이터 능력을 지우고, 오퍼레이터 능력을 덧붙인다(TS `ownCaps`).
    fn own_caps(&self, announce: &Value) -> Value {
        let claimed: Option<Vec<Value>> = announce.get("caps").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter(|c| !c.as_str().is_some_and(|c| OPERATOR_CAPS.contains(&c)))
                .cloned()
                .collect()
        });
        if claimed.is_none() && self.extra_caps.is_empty() {
            return announce.clone();
        }
        let mut caps: Vec<Value> = Vec::new();
        for c in claimed
            .iter()
            .flatten()
            .cloned()
            .chain(self.extra_caps.iter().map(|c| json!(c)))
        {
            if !caps.contains(&c) {
                caps.push(c);
            }
        }
        let mut out = announce.clone();
        out["caps"] = Value::Array(caps);
        out
    }

    fn track(&self, runner_id: &str, frame: &Value) {
        let ty = frame.get("type").and_then(Value::as_str);
        // 세션 목록을 바꾸는 프레임만 잠근다 — 나머지(`interactive.*`·`attention.required`·`local.input`)는 볼 것이 없다.
        if !matches!(ty, Some("announce" | "session.started" | "session.ended")) {
            return;
        }
        let mut known = lock(&self.known);
        match ty {
            Some("announce") => {
                let sessions = frame
                    .get("sessions")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| session_id_of(s).map(|id| (id, s.clone())))
                            .collect()
                    })
                    .unwrap_or_default();
                let caps = frame.get("caps").and_then(Value::as_array).cloned();
                known.insert(runner_id.to_string(), Known { sessions, caps });
            }
            Some("session.started") => {
                let (Some(entry), Some(session)) = (known.get_mut(runner_id), frame.get("session"))
                else {
                    return;
                };
                let Some(id) = session_id_of(session) else {
                    return;
                };
                match entry.sessions.iter_mut().find(|(k, _)| *k == id) {
                    Some(slot) => slot.1 = session.clone(),
                    None => entry.sessions.push((id, session.clone())),
                }
            }
            Some("session.ended") => {
                let (Some(entry), Some(id)) = (known.get_mut(runner_id), s(frame, "sessionId"))
                else {
                    return;
                };
                entry.sessions.retain(|(k, _)| *k != id);
            }
            _ => {}
        }
    }

    pub fn on_runner_frame(&self, runner_id: &str, incoming: Value) {
        let ty = incoming.get("type").and_then(Value::as_str);
        // 터미널 출력·재생은 가장 잦고 가장 크다 — 본문을 복사하지 않고 옮겨 싣는다. 세션 목록과 무관하니 잠그지도 않는다.
        if let Some(replay) = match ty {
            Some("output") => Some(false),
            Some("replay") => Some(true),
            _ => None,
        } {
            if let Some(wrapped) = wrap_pty_frame(runner_id, incoming, replay) {
                self.deps.send_to_server(&wrapped);
            }
            return;
        }
        let frame = if ty == Some("announce") {
            self.own_caps(&incoming)
        } else {
            incoming
        };
        // 꼴이 틀린 프레임은 목록에도 넣지 않는다 — 서버가 못 받은 세션을 resync 로 내면 안 된다.
        let Some(wrapped) = wrap_runner_frame(runner_id, &frame) else {
            return;
        };
        if let OperatorToServerFrame::SessionCancelAck {
            session_id,
            reached,
            ..
        } = &wrapped
        {
            // F1: cancel 의 돌아오는 홉 — 러너가 닿았다/못 닿았다를 서버로 넘긴다.
            self.deps.log(&format!(
                "session.cancel.ack 러너 {runner_id} → 서버로 넘김: 세션 {session_id} reached={reached}"
            ));
        }
        self.track(runner_id, &frame);
        self.deps.send_to_server(&wrapped);
    }

    /// 러너에게 갔으면 true. 오퍼레이터의 말이거나 러너가 없으면 false.
    pub fn on_server_frame(&self, frame: &ServerToOperatorFrame) -> bool {
        self.route_server_frame(frame).unwrap_or(false)
    }

    /// `on_server_frame` 과 같은 일을 하되 「러너로 가는 말이 아니다」(`None`)와 「러너로 가는 말인데 못 보냈다」
    /// (`Some(false)`)를 가른다 — 부르는 쪽이 그것을 알려고 프레임을 미리 한 번 더 풀지 않게.
    pub fn route_server_frame(&self, frame: &ServerToOperatorFrame) -> Option<bool> {
        let (runner_id, inner) = unwrap_server_frame(frame)?;
        Some(self.deliver_to_runner(runner_id, inner))
    }

    fn deliver_to_runner(&self, runner_id: String, inner: Value) -> bool {
        if inner["type"] == "interactive.open"
            && let Some(why) = self.deps.refuse_interactive(&runner_id)
        {
            self.deps
                .send_to_server(&OperatorToServerFrame::InteractiveError {
                    runner_id,
                    request_id: s(&inner, "requestId").unwrap_or_default(),
                    message: why,
                });
            return true;
        }
        let cancel_sid =
            (inner["type"] == "session.cancel").then(|| s(&inner, "sessionId").unwrap_or_default());
        if let Some(sid) = &cancel_sid {
            // F1: cancel 의 가는 홉 — 서버에게서 받은 것을 남긴다(러너가 없으면 아래 「버린 서버 프레임」 줄이 뒤따른다).
            self.deps.log(&format!(
                "session.cancel 서버에게서 받음: 러너 {runner_id} 세션 {sid}"
            ));
        }
        if !self.deps.is_linked(&runner_id) {
            // 큐에 담지 않는다 — 입력은 안 보이는 화면에 친 것이고, 재생 요청은 뷰어가 다시 붙으며 다시 온다.
            self.deps.log(&format!(
                "러너가 없어 버린 서버 프레임: {} runnerId={runner_id}",
                inner["type"].as_str().unwrap_or_default()
            ));
            return false;
        }
        let sent = self.deps.send_to_runner(&runner_id, &inner);
        if let Some(sid) = cancel_sid {
            self.deps.log(&format!(
                "session.cancel 러너 {runner_id} 로 {}: 세션 {sid}",
                if sent { "넘김" } else { "못 넘김" }
            ));
        }
        sent
    }

    /// 서버 (재)접속 뒤 — 붙어 있는 러너들의 세션 목록을 다시 낸다.
    pub fn resync(&self) {
        let frames: Vec<OperatorToServerFrame> = lock(&self.known)
            .iter()
            .filter(|(r, _)| self.deps.is_linked(r))
            .map(|(r, e)| OperatorToServerFrame::RunnerAnnounce {
                runner_id: r.clone(),
                sessions: e.sessions.iter().map(|(_, s)| s.clone()).collect(),
                caps: e.caps.clone(),
            })
            .collect();
        for f in frames {
            self.deps.send_to_server(&f);
        }
    }

    /// `runner.started` 를 서버에 낸 **직후** 부른다 — 그 러너의 마지막 announce(세션·caps)를 한 번 더 낸다.
    ///
    /// 러너 링크(첫 announce)와 spawn 반환(`runner.started`)은 다른 스레드라 서버 채널에 들어가는 순서가 보장되지 않는다.
    /// 서버는 `runner.started` 전에 온 러너 프레임을 버리므로, announce 가 앞질렀으면 서버의 그 러너 caps 가 빈 채로 남아
    /// 모든 터미널이 읽기 전용(`runner-outdated`)으로 열렸다. announce 가 아직 안 왔으면 보낼 것이 없다 — 그때는 그 announce 가
    /// started 뒤에 간다(`track` 이 `send` 보다 먼저라, 앞질러 간 announce 는 여기서 반드시 보인다).
    /// 잠근 채 보낸다(보내기는 큐에 넣을 뿐이다) — 그 사이 끝난 세션을 낡은 목록으로 되살리지 않게.
    pub fn reannounce(&self, runner_id: &str) -> bool {
        let known = lock(&self.known);
        let Some(e) = known.get(runner_id) else {
            return false;
        };
        self.deps
            .send_to_server(&OperatorToServerFrame::RunnerAnnounce {
                runner_id: runner_id.to_string(),
                sessions: e.sessions.iter().map(|(_, s)| s.clone()).collect(),
                caps: e.caps.clone(),
            })
    }

    /// 러너가 죽었다 — 그 목록을 잊는다.
    pub fn forget(&self, runner_id: &str) {
        lock(&self.known).remove(runner_id);
    }

    /// hello 에 실을 세션 전부(붙어 있는 러너 것만).
    pub fn sessions(&self) -> Vec<Value> {
        lock(&self.known)
            .iter()
            .filter(|(r, _)| self.deps.is_linked(r))
            .flat_map(|(_, e)| e.sessions.iter().map(|(_, s)| s.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Arc;

    #[derive(Default)]
    struct Fake {
        linked: Mutex<HashSet<String>>,
        to_runner: Mutex<Vec<(String, Value)>>,
        to_server: Mutex<Vec<Value>>,
        logs: Mutex<Vec<String>>,
        refuse: Mutex<Option<String>>,
    }
    struct D(Arc<Fake>);
    impl RelayMuxDeps for D {
        fn send_to_runner(&self, r: &str, f: &Value) -> bool {
            lock(&self.0.to_runner).push((r.into(), f.clone()));
            true
        }
        fn is_linked(&self, r: &str) -> bool {
            lock(&self.0.linked).contains(r)
        }
        fn send_to_server(&self, f: &OperatorToServerFrame) -> bool {
            lock(&self.0.to_server).push(serde_json::to_value(f).unwrap());
            true
        }
        fn log(&self, l: &str) {
            lock(&self.0.logs).push(l.into());
        }
        fn refuse_interactive(&self, _r: &str) -> Option<String> {
            lock(&self.0.refuse).clone()
        }
    }

    fn mux() -> (Arc<Fake>, RelayMux) {
        let f = Arc::new(Fake::default());
        lock(&f.linked).insert("r1".into());
        (f.clone(), RelayMux::new(Box::new(D(f))))
    }

    fn sess(id: &str) -> Value {
        json!({"sessionId": id, "agentId": "a1"})
    }

    /// F1: cancel 의 가는 홉(서버 → 러너)과 돌아오는 홉(러너 ack → 서버)이 둘 다 로그 줄로 남고, ack 는 서버로 넘어간다.
    /// 러너가 없으면 「버린 서버 프레임」 줄이 남는다 — 그래야 다음 사건에서 어느 홉에서 사라졌는지 로컬 로그로 가른다.
    #[test]
    fn session_cancel_hops_are_logged_and_ack_is_forwarded() {
        let (f, m) = mux();
        let cancel = |r: &str| ServerToOperatorFrame::SessionCancel {
            runner_id: r.into(),
            session_id: "s9".into(),
            by_handle: "lead".into(),
        };
        assert!(m.on_server_frame(&cancel("r1")));
        assert!(!m.on_server_frame(&cancel("r-gone")));
        m.on_runner_frame(
            "r1",
            json!({"type":"session.cancel.ack","sessionId":"s9","reached":true}),
        );
        // 꼴이 틀린 ack(reached 없음)는 넘기지 않는다.
        m.on_runner_frame("r1", json!({"type":"session.cancel.ack","sessionId":"s9"}));
        assert_eq!(
            lock(&f.to_server).clone(),
            vec![
                json!({"type":"session.cancel.ack","runnerId":"r1","sessionId":"s9","reached":true})
            ]
        );
        let logs = lock(&f.logs).clone();
        let has = |a: &str, b: &str| logs.iter().any(|l| l.contains(a) && l.contains(b));
        assert!(has("session.cancel 서버에게서 받음", "r1"), "{logs:?}");
        assert!(has("session.cancel 러너 r1 로 넘김", "s9"), "{logs:?}");
        assert!(has("session.cancel 서버에게서 받음", "r-gone"), "{logs:?}");
        assert!(
            has("버린 서버 프레임: session.cancel", "r-gone"),
            "{logs:?}"
        );
        assert!(has("session.cancel.ack", "reached=true"), "{logs:?}");
    }

    #[test]
    fn runner_frames_are_wrapped_with_runner_id_and_tracked_for_resync() {
        let (f, m) = mux();
        m.on_runner_frame(
            "r1",
            json!({"type":"announce","sessions":[sess("s1")],"caps":["input","local-terminal"]}),
        );
        m.on_runner_frame("r1", json!({"type":"session.started","session":sess("s2")}));
        m.on_runner_frame(
            "r1",
            json!({"type":"output","sessionId":"s2","data":"aGk="}),
        );
        m.on_runner_frame("r1", json!({"type":"session.ended","sessionId":"s1"}));
        let out = lock(&f.to_server).clone();
        // 러너가 주장한 오퍼레이터 능력은 지워진다(security n2).
        assert_eq!(
            out[0],
            json!({"type":"runner.announce","runnerId":"r1","sessions":[sess("s1")],"caps":["input"]})
        );
        assert_eq!(
            out[2],
            json!({"type":"pty.output","runnerId":"r1","sessionId":"s2","bytes":"aGk="})
        );
        assert_eq!(out[3]["type"], "session.ended");
        assert_eq!(m.sessions(), vec![sess("s2")]);

        lock(&f.to_server).clear();
        m.resync();
        assert_eq!(
            lock(&f.to_server)[0],
            json!({"type":"runner.announce","runnerId":"r1","sessions":[sess("s2")],"caps":["input"]})
        );
        // 링크가 끊긴 러너는 다시 내지 않는다.
        lock(&f.linked).clear();
        lock(&f.to_server).clear();
        m.resync();
        assert!(lock(&f.to_server).is_empty());
        assert!(m.sessions().is_empty());
    }

    #[test]
    fn malformed_or_unknown_runner_frames_are_dropped() {
        let (f, m) = mux();
        m.on_runner_frame("r1", json!({"type":"output","sessionId":"s1"})); // data 없음
        m.on_runner_frame("r1", json!({"type":"output","sessionId":1,"data":"x"}));
        m.on_runner_frame("r1", json!({"type":"replay","sessionId":"s1","data":1}));
        m.on_runner_frame("r1", json!({"type":"replay","data":"x"}));
        m.on_runner_frame("r1", json!({"type":"announce","sessions":"no"}));
        m.on_runner_frame("r1", json!({"type":"session.updated","session":sess("s1")}));
        m.on_runner_frame("r1", json!({"type":"hello"}));
        m.on_runner_frame("r1", json!({"nope":1}));
        assert!(lock(&f.to_server).is_empty());
        assert!(m.sessions().is_empty());
    }

    /// 출력·재생의 빠른 길은 `wrap_runner_frame` 과 같은 프레임을 낸다(본문을 옮길 뿐이다).
    #[test]
    fn pty_frames_take_the_same_shape_as_wrap_runner_frame() {
        let (f, m) = mux();
        let frames = [
            json!({"type":"output","sessionId":"s1","data":"aGk="}),
            json!({"type":"replay","sessionId":"s1","data":"cmVwbGF5"}),
            json!({"type":"output","sessionId":"s1","data":"","extra":true}),
        ];
        for fr in &frames {
            m.on_runner_frame("r1", fr.clone());
        }
        let want: Vec<Value> = frames
            .iter()
            .map(|fr| serde_json::to_value(wrap_runner_frame("r1", fr).unwrap()).unwrap())
            .collect();
        assert_eq!(*lock(&f.to_server), want);
        assert_eq!(want[1]["type"], "pty.replay");
        // 세션 목록은 건드리지 않는다.
        assert!(m.sessions().is_empty());
    }

    /// 「러너로 가는 말이 아니다」와 「러너가 없어 버렸다」를 가른다.
    #[test]
    fn route_server_frame_tells_not_mine_from_no_runner() {
        let (f, m) = mux();
        let input = |r: &str| ServerToOperatorFrame::PtyInput {
            runner_id: r.into(),
            session_id: "s1".into(),
            bytes: "eA==".into(),
        };
        assert_eq!(m.route_server_frame(&input("r1")), Some(true));
        assert_eq!(m.route_server_frame(&input("r9")), Some(false));
        assert_eq!(
            m.route_server_frame(&ServerToOperatorFrame::RunnerKill {
                runner_id: "r1".into()
            }),
            None
        );
        // 한 번 풀고 한 번만 보낸다 · 없는 러너는 한 번만 기록한다.
        assert_eq!(lock(&f.to_runner).len(), 1);
        assert_eq!(lock(&f.logs).len(), 1);
    }

    #[test]
    fn server_frames_route_by_runner_id() {
        let (f, m) = mux();
        let input = ServerToOperatorFrame::PtyInput {
            runner_id: "r1".into(),
            session_id: "s1".into(),
            bytes: "eA==".into(),
        };
        assert!(m.on_server_frame(&input));
        assert_eq!(
            lock(&f.to_runner)[0],
            (
                "r1".to_string(),
                json!({"type":"input","sessionId":"s1","data":"eA=="})
            )
        );
        // 러너가 없으면 버리고 기록한다.
        let other = ServerToOperatorFrame::PtyInput {
            runner_id: "r9".into(),
            session_id: "s1".into(),
            bytes: "eA==".into(),
        };
        assert!(!m.on_server_frame(&other));
        assert!(lock(&f.logs)[0].contains("r9"));
        // 오퍼레이터의 말은 러너로 가지 않는다.
        assert!(!m.on_server_frame(&ServerToOperatorFrame::RunnerKill {
            runner_id: "r1".into()
        }));
        assert_eq!(lock(&f.to_runner).len(), 1);
    }

    #[test]
    fn interactive_open_drops_absent_size_and_can_be_refused() {
        let (f, m) = mux();
        let open = ServerToOperatorFrame::InteractiveOpen {
            runner_id: "r1".into(),
            request_id: "q1".into(),
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            opened_by_handle: "h".into(),
            cols: None,
            rows: Some(40),
        };
        assert!(m.on_server_frame(&open));
        let (_, sent) = lock(&f.to_runner)[0].clone();
        assert!(sent.get("cols").is_none());
        assert_eq!(sent["rows"], 40);

        *lock(&f.refuse) = Some("막힘".into());
        assert!(m.on_server_frame(&open));
        assert_eq!(lock(&f.to_runner).len(), 1);
        assert_eq!(
            lock(&f.to_server)[0],
            json!({"type":"interactive.error","runnerId":"r1","requestId":"q1","message":"막힘"})
        );
    }

    #[test]
    fn reannounce_after_started_restores_caps_when_announce_raced_ahead() {
        // 순서가 뒤집힌 경우: 러너 링크의 첫 announce 가 runner.started 보다 먼저 서버 채널에 들어갔다(서버는 그것을 버린다).
        let (f, m) = mux();
        m.on_runner_frame(
            "r1",
            json!({"type":"announce","sessions":[sess("s1")],"caps":["input"]}),
        );
        m.on_runner_frame("r1", json!({"type":"session.started","session":sess("s2")}));
        lock(&f.to_server).clear();
        // runner.started 를 낸 직후 — 마지막 announce 가 caps 째로 다시 나가야 한다.
        assert!(m.reannounce("r1"));
        let sent = lock(&f.to_server).clone();
        assert_eq!(
            sent,
            vec![
                json!({"type":"runner.announce","runnerId":"r1","sessions":[sess("s1"),sess("s2")],"caps":["input"]})
            ]
        );
    }

    #[test]
    fn reannounce_before_first_announce_sends_nothing() {
        // 바른 순서: runner.started 가 먼저 — announce 는 아직 안 왔고, 오면 그대로 started 뒤에 간다.
        let (f, m) = mux();
        assert!(!m.reannounce("r1"));
        assert!(lock(&f.to_server).is_empty());
        m.on_runner_frame(
            "r1",
            json!({"type":"announce","sessions":[],"caps":["input"]}),
        );
        assert_eq!(
            lock(&f.to_server).clone(),
            vec![json!({"type":"runner.announce","runnerId":"r1","sessions":[],"caps":["input"]})]
        );
    }

    #[test]
    fn forget_drops_tracked_sessions() {
        let (_f, m) = mux();
        m.on_runner_frame("r1", json!({"type":"announce","sessions":[sess("s1")]}));
        assert_eq!(m.sessions().len(), 1);
        m.forget("r1");
        assert!(m.sessions().is_empty());
    }
}
