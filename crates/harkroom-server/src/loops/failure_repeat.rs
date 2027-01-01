//! 되풀이 실패 훑기 — 1분마다 [`crate::core::failure_repeat::sweep`]. 문지기 이름 `failure.repeat`. 스위치 `HARKROOM_FAILURE_REPEAT` 가 꺼져 있으면
//! 잠금도 잡지 않는다.
use super::{GateResult, run_gated};
use crate::core::failure_repeat;
use sqlx::PgPool;
use std::time::Duration;

pub const FAILURE_REPEAT_INTERVAL: Duration = Duration::from_secs(60);

pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(FAILURE_REPEAT_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            if !failure_repeat::on() {
                continue;
            }
            let ran = run_gated(&gate, "failure.repeat", || failure_repeat::sweep(&pool)).await;
            if let GateResult::Gate(e) | GateResult::Sweep(e) = ran {
                eprintln!(
                    "loop failure.repeat: skipped ({})",
                    crate::db_trace::kind(&e)
                );
            }
        }
    })
}
