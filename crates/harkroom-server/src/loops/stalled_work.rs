//! 멈춘 일 훑기 — 2분마다 [`crate::core::stalled_work::sweep`]. 문지기 이름 `stalled.work`. 스위치 `HARKROOM_STALLED_WORK` 가 꺼져 있으면 잠금도
//! 잡지 않는다. 시간 상한에 걸리면 다음 훑기까지 쉬는 시간을 두 배씩 늘린다([`rest`]).
use super::{GateResult, run_gated};
use crate::core::stalled_work::{self, Swept};
use sqlx::PgPool;
use std::time::Duration;

/// 훑는 간격.
pub const STALLED_WORK_INTERVAL: Duration = Duration::from_secs(120);

/// 잇따라 `cuts` 번 상한에 걸렸을 때 건너뛸 회차 수 — 1, 3, 7, 15(30분)까지.
fn rest(cuts: u32) -> u32 {
    (1 << cuts.min(4)) - 1
}

pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(STALLED_WORK_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (mut cuts, mut skip) = (0u32, 0u32);
        loop {
            every.tick().await;
            if !stalled_work::on() {
                continue;
            }
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let mut cut = false;
            let ran = run_gated(&gate, "stalled.work", || async {
                cut = stalled_work::sweep(&pool).await? == Swept::Cut;
                Ok::<(), sqlx::Error>(())
            })
            .await;
            cuts = if cut { cuts + 1 } else { 0 };
            skip = rest(cuts);
            if let GateResult::Gate(e) | GateResult::Sweep(e) = ran {
                eprintln!("loop stalled.work: skipped ({})", crate::db_trace::kind(&e));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn rest_grows_up_to_half_an_hour() {
        assert_eq!([0, 1, 2, 3, 4, 9].map(super::rest), [0, 1, 3, 7, 15, 15]);
    }
}
