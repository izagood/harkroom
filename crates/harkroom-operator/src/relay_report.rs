//! 모델 중계가 센 사용량을 서버에 알린다 — `POST /agent/model-relay/usage`.
//!
//! - 보내는 것은 셈 번호마다의 누적값이다. 못 보냈거나 답을 못 읽었으면 다음에 다시 보낸다(서버는 큰 값만 남긴다).
//! - 답의 `left` 는 그 키의 오늘 남은 양이다 — 중계는 그 뒤로 쓴 양을 스스로 빼다가 다 쓰면 거절한다.
//! - 서버가 자격을 줄 때 「중계로만」이라 한 임대만 알린다.
//! - 장부는 메모리에만 있다. 오퍼레이터가 끝나면 마지막 알림 뒤에 쓴 양은 서버가 모른다.
use crate::model_relay::ModelRelay;
use serde_json::{Value, json};
use std::time::Duration;

/// 서버의 받는 길.
pub const PATH: &str = "/agent/model-relay/usage";
/// 바뀐 것을 알리는 간격.
pub const EVERY: Duration = Duration::from_secs(60);
/// 끝난 임대가 있는지 보는 간격.
pub const TICK: Duration = Duration::from_secs(5);
/// 한 번에 보내는 줄 수(서버의 상한과 같다).
const ROWS_MAX: usize = 200;

/// 보내는 길 — (에이전트, 본문) → (상태, 답).
pub type Send<'a> = &'a dyn Fn(&str, String) -> Result<(u16, String), String>;

/// `server` 로 갈 사용량을 보낸다. `all` 이 거짓이면 끝난 임대의 줄만. 못 보낸 것이 있으면 거짓.
pub fn send(relay: &ModelRelay, server: &str, all: bool, post: Send<'_>) -> bool {
    let mut ok = true;
    for (agent, mut rows) in relay.usage_pending(server) {
        rows.retain(|r| all || r.closed);
        for part in rows.chunks(ROWS_MAX) {
            let body: Vec<Value> = part
                .iter()
                .map(|c| {
                    json!({
                        "leaseId": c.lease_id, "secretId": c.secret_id, "counterId": c.counter_id,
                        "requests": c.usage.requests, "estimated": c.usage.estimated,
                        "input": c.usage.input_tokens, "output": c.usage.output_tokens,
                        "cacheRead": c.usage.cache_read_tokens, "cacheWrite": c.usage.cache_write_tokens,
                    })
                })
                .collect();
            let answer = post(&agent, json!({ "rows": body }).to_string());
            let status = answer.as_ref().map_or(0, |a| a.0);
            let Some(got) = answer.ok().and_then(|a| read(a.0, &a.1, part.len())) else {
                eprintln!("model-relay: 사용량을 알리지 못했다(상태 {status}) — 다시 보낸다");
                ok = false;
                break;
            };
            for (c, (received, left)) in part.iter().zip(got) {
                relay.usage_received(c, received, left);
            }
        }
    }
    ok
}

/// 답 `{received: [..], left: [..]}` — 보낸 줄 수와 맞지 않으면 `None`. `left` 가 없으면(옛 서버) 상한을 모르는 것이다.
fn read(status: u16, text: &str, n: usize) -> Option<Vec<(bool, Option<u64>)>> {
    if status != 200 {
        return None;
    }
    let v: Value = serde_json::from_str(text).ok()?;
    let received = v.get("received")?.as_array().filter(|a| a.len() == n)?;
    received
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let left = v.get("left").and_then(|l| l.get(i));
            Some((r.as_bool()?, left.and_then(Value::as_u64)))
        })
        .collect()
}

#[cfg(test)]
#[path = "relay_report_tests.rs"]
mod tests;
