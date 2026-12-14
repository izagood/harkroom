//! 스위치 시험 판정 루프(SW3) — 30초마다 열린 시험을 세고 닫는다([`crate::core::switch_trial::tick`]).
//!
//! 장치 스위치(`HARKROOM_SWITCH_TRIAL=on`)가 켜져 있고 권한
//! ([`crate::core::switch_trial::SWITCH_TRIAL_PRIVILEGES`] + 글 올리기)이 다 있을 때만 `main.rs` 가 띄운다.
//! 전체 범위 줄을 쓰는 것은 이 루프뿐이다.
use super::{GateResult, run_gated};
use crate::core::msg_post::PostState;
use crate::core::switch_trial::{LOOP_NAME, SPECS, TICK, tick};
use sqlx::PgPool;
use std::sync::Arc;

/// 루프를 띄운다. `gate` 는 문지기(잠금) 연결 전용 풀, `st` 는 판정·결과 줄이 쓰는 글 경로다.
pub fn spawn(gate: PgPool, st: Arc<PostState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(TICK);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        every.tick().await;
        loop {
            every.tick().await;
            let s = &st;
            match run_gated(&gate, LOOP_NAME, || async move {
                tick(s, SPECS).await.map(|_| ())
            })
            .await
            {
                // 실패는 다음 시각에 다시 한다 — 시험은 열린 채 남고 기한이 지나면 그때 닫힌다. 오류 갈래만 적는다.
                GateResult::Gate(e) => eprintln!(
                    "loop switch.trial: gate failed ({})",
                    e.as_database_error().map_or("io", |_| "db")
                ),
                GateResult::Sweep(e) => eprintln!(
                    "loop switch.trial: sweep failed ({})",
                    e.as_database_error().map_or("io", |_| "db")
                ),
                _ => {}
            }
        }
    })
}
