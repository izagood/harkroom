//! 러너가 내려간 풀 에이전트의 터미널을 열 때 러너를 먼저 띄운다.
//!
//! 풀 에이전트의 러너는 할 일이 없으면 스스로 물러난다. 터미널 열기는 붙어 있는 러너에게만 갈 수 있으므로, 없으면 그 에이전트를
//! 띄울 수 있다고 알린 기기 하나에 `wake` 프레임을 보내고 러너가 붙기를 기다린다. 새로 뜬 러너는 첫 폴을 기다리는 동안 열기를
//! 받고, 터미널이 열려 있는 동안은 물러나지 않으며, 닫히면 평소처럼 물러난다.
//!
//! - **권한은 부르는 쪽이 먼저 본다.** 이 모듈은 판정하지 않는다 — 터미널을 열 수 있는 사람인지 확인하기 전에 부르지 않는다.
//! - **여러 번 눌러도 러너는 하나다.** 같은 에이전트의 띄우기는 한 줄로 선다([`gate`]). 뒤에 선 것은 앞의 것이 띄운 러너를 쓴다.
//!   기다림의 시한은 줄 서는 시간까지 합쳐 하나다.
//! - 깨움 행은 쓰지 않는다: 이 프레임의 `wakeId` 는 어느 행의 것도 아니어서 `wake.ack` 가 바꾸는 행이 없고, 일을 시키지도 않는다.
//! - 칸이 다 찬 기기에는 보내지 않는다 — 보내면 사람이 떠난 뒤에 칸이 나서 러너만 뜬다.
use super::operator_hub::OperatorHub;
use super::relay::RelayHub;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use tokio::time::Instant;

/// 러너가 붙어 터미널을 열 수 있게 되기까지 기다리는 시한.
pub const BOOT_TIMEOUT: Duration = Duration::from_secs(20);
/// 붙었는지 다시 보는 간격.
const LOOK_EVERY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boot {
    /// 터미널을 열 수 있는 러너가 붙어 있다.
    Ready,
    /// 띄울 기기가 없다 — 꺼져 있거나, 풀로 돌지 않거나, 깨움을 모르는 옛 오퍼레이터다.
    NoDevice,
    /// 띄울 기기가 모두 동시 턴 상한까지 찼다.
    Full,
    /// 그 기기가 이 에이전트의 시작을 거절했다.
    Refused,
    /// 보냈는데 시한 안에 붙지 않았다.
    Timeout,
}

type Gates = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

/// 그 에이전트의 줄. 아무도 쥐지 않은 줄은 여기서 치운다.
fn gate(agent: &str) -> Arc<tokio::sync::Mutex<()>> {
    static GATES: OnceLock<Gates> = OnceLock::new();
    let mut g = GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    g.retain(|_, l| Arc::strong_count(l) > 1);
    g.entry(agent.to_owned()).or_default().clone()
}

/// 보낼 기기를 고른다 — `devices` 는 그 에이전트가 돌 수 있는 기기다(서버의 배정·허용에서 읽은 것이지 기기가 스스로 말한 것이 아니다).
fn pick(ops: &OperatorHub, agent: &str, devices: &[String]) -> Result<String, Boot> {
    let mut able: Vec<&String> = devices
        .iter()
        .filter(|d| ops.wakes_pool_agent(d, agent))
        .collect();
    able.sort();
    if able.is_empty() {
        return Err(Boot::NoDevice);
    }
    able.iter()
        .find(|d| !ops.turns_full(d))
        .map(|d| (*d).clone())
        .ok_or(Boot::Full)
}

/// 터미널을 열 러너가 붙을 때까지 — 없으면 띄우고 기다린다. 이미 붙어 있으면 아무것도 보내지 않고 바로 돌아온다.
pub async fn ensure(
    relay: &RelayHub,
    ops: &OperatorHub,
    agent: &str,
    channel: &str,
    thread: &str,
    devices: &[String],
    limit: Duration,
) -> Boot {
    let until = Instant::now() + limit;
    let gate = gate(agent);
    let Ok(_held) = tokio::time::timeout_at(until, gate.lock()).await else {
        return Boot::Timeout;
    };
    // 붙었지만 아직 announce 하지 않은 러너는 띄우지 않고 기다린다.
    while relay.has_runner(agent) {
        if relay.interactive_known(agent) || Instant::now() >= until {
            return Boot::Ready;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    let device = match pick(ops, agent, devices) {
        Ok(d) => d,
        Err(b) => return b,
    };
    let Ok(wake_id) = super::attachment_store::uuid_v4() else {
        return Boot::Timeout;
    };
    let refused_before = ops.refusal_of(Some(&device), agent);
    let frame = super::wake_deliver::wake_frame(
        &wake_id,
        agent,
        thread,
        channel,
        thread,
        None,
        "interactive",
    );
    if !ops.send_wake(&device, &frame) {
        return Boot::NoDevice;
    }
    loop {
        if relay.interactive_known(agent) {
            return Boot::Ready;
        }
        if !ops.is_online(&device) {
            return Boot::NoDevice;
        }
        let refused = ops.refusal_of(Some(&device), agent);
        if refused.is_some() && refused != refused_before {
            return Boot::Refused;
        }
        if Instant::now() >= until {
            // 붙기는 했는데 announce 가 없는 러너면 열기가 그 까닭으로 답한다.
            return if relay.has_runner(agent) {
                Boot::Ready
            } else {
                Boot::Timeout
            };
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::operator_hub::{OpOut, Registration};
    use crate::core::relay::RunnerReg;
    use serde_json::{Value, json};
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    type Device = (Registration, UnboundedReceiver<OpOut>);

    fn device(ops: &OperatorHub, id: &str, pool: &[&str]) -> Device {
        let (tx, rx) = unbounded_channel();
        let reg = ops.add_operator(id, tx);
        ops.on_operator_message(
            &reg,
            &json!({ "type": "hello", "protocol": 1, "capabilities": {}, "runners": [], "sessions": [],
                "wakeFrames": true, "poolAgents": pool })
            .to_string(),
        );
        (reg, rx)
    }

    fn wakes(rx: &mut UnboundedReceiver<OpOut>) -> Vec<Value> {
        let mut v = vec![];
        while let Ok(o) = rx.try_recv() {
            if let OpOut::Text(t) = o {
                let f: Value = serde_json::from_str(&t).unwrap();
                if f["type"] == "wake" {
                    v.push(f);
                }
            }
        }
        v
    }

    fn attach(relay: &RelayHub, agent: &str) -> RunnerReg {
        let reg = relay.add_runner(agent, Arc::new(|_: &Value| true));
        let f = json!({ "type": "announce", "sessions": [], "caps": ["interactive"] });
        relay.on_runner_frame(agent, f.as_object().unwrap());
        reg
    }

    async fn boot(relay: &RelayHub, ops: &OperatorHub, agent: &str, ms: u64) -> Boot {
        let d = ["op".to_string(), "op2".to_string()];
        ensure(relay, ops, agent, "c", "t", &d, Duration::from_millis(ms)).await
    }

    #[tokio::test]
    async fn many_presses_send_one_wake_and_share_the_runner() {
        let (relay, ops) = (RelayHub::new(None), OperatorHub::new());
        let (_r, mut rx) = device(&ops, "op", &["b1"]);
        let (_r2, mut rx2) = device(&ops, "op2", &["b1"]);
        let presses: Vec<_> = (0..5)
            .map(|_| {
                let (relay, ops) = (relay.clone(), ops.clone());
                tokio::spawn(async move { boot(&relay, &ops, "b1", 5_000).await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _runner = attach(&relay, "b1");
        for p in presses {
            assert_eq!(p.await.unwrap(), Boot::Ready);
        }
        let sent = wakes(&mut rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["reason"], "interactive");
        assert!(super::super::wake_deliver::is_uuid_shaped(
            sent[0]["wakeId"].as_str().unwrap()
        ));
        assert!(wakes(&mut rx2).is_empty());
        // 붙어 있으면 아무것도 보내지 않는다.
        assert_eq!(boot(&relay, &ops, "b1", 100).await, Boot::Ready);
        assert!(wakes(&mut rx).is_empty());
    }

    #[tokio::test]
    async fn no_device_full_and_late_runners_end_with_their_reason() {
        let (relay, ops) = (RelayHub::new(None), OperatorHub::new());
        assert_eq!(boot(&relay, &ops, "b2", 200).await, Boot::NoDevice);
        // 풀로 알리지 않은 기기·이 에이전트가 돌 수 없는 기기에는 보내지 않는다.
        let (reg, mut rx) = device(&ops, "op", &["other"]);
        let (_r3, mut rx3) = device(&ops, "stranger", &["b2"]);
        assert_eq!(boot(&relay, &ops, "b2", 200).await, Boot::NoDevice);
        ops.on_operator_message(&reg, r#"{"type":"runner.parked","agentId":"b2"}"#);
        assert_eq!(boot(&relay, &ops, "b2", 200).await, Boot::Timeout);
        assert_eq!(wakes(&mut rx).len(), 1);
        // 칸이 찼으면 보내지 않고 바로 끝난다.
        ops.on_operator_message(
            &reg,
            r#"{"type":"status","status":{"turns":{"running":2,"max":2}}}"#,
        );
        assert!(ops.turns_full("op"));
        assert_eq!(boot(&relay, &ops, "b2", 200).await, Boot::Full);
        assert!(wakes(&mut rx).is_empty() && wakes(&mut rx3).is_empty());
    }

    #[tokio::test]
    async fn a_runner_that_has_not_announced_is_waited_for_not_booted() {
        let (relay, ops) = (RelayHub::new(None), OperatorHub::new());
        let (_r, mut rx) = device(&ops, "op", &["b4"]);
        let _runner = relay.add_runner("b4", Arc::new(|_: &Value| true));
        assert!(relay.has_runner("b4") && !relay.interactive_known("b4"));
        let (relay2, ops2) = (relay.clone(), ops.clone());
        let t = tokio::spawn(async move { boot(&relay2, &ops2, "b4", 5_000).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!t.is_finished());
        // 터미널을 모르는 러너라도 announce 를 마쳤으면 더 기다리지 않는다 — 열기가 그 까닭으로 답한다.
        let f = json!({ "type": "announce", "sessions": [], "caps": [] });
        relay.on_runner_frame("b4", f.as_object().unwrap());
        let end = tokio::time::timeout(Duration::from_secs(1), t).await;
        assert_eq!(end.unwrap().unwrap(), Boot::Ready);
        assert!(wakes(&mut rx).is_empty());
    }

    #[tokio::test]
    async fn a_device_that_drops_ends_the_wait() {
        let (relay, ops) = (RelayHub::new(None), OperatorHub::new());
        let (reg, _rx) = device(&ops, "op", &["b3"]);
        let (relay2, ops2) = (relay.clone(), ops.clone());
        let t = tokio::spawn(async move { boot(&relay2, &ops2, "b3", 10_000).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        ops.detach(&reg);
        let end = tokio::time::timeout(Duration::from_secs(2), t).await;
        assert_eq!(end.unwrap().unwrap(), Boot::NoDevice);
    }
}
