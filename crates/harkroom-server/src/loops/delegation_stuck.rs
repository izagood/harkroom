//! 막힘 훑기 — 1분마다 [`crate::core::delegation_stuck::sweep`]. 문지기 이름 `delegation.stuck`. 스위치 `HARKROOM_DELEGATION_STUCK` 가 꺼져 있으면
//! 잠금도 잡지 않는다. 이어서 같은 잠금 안에서 카드 훑기([`crate::core::stuck_card::sweep`])와 끝 글·조용할 때 한 줄
//! ([`crate::core::report_post::sweep`])을 돈다 — 셋을 세우는 곳은 여기 하나다.
use super::{GateResult, run_gated};
use crate::core::{delegation_stuck, report_post, stuck_card};
use sqlx::PgPool;
use std::time::Duration;

/// 훑는 간격 — PR 을 읽는 간격과 같다.
pub const DELEGATION_STUCK_INTERVAL: Duration = Duration::from_secs(60);

pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(DELEGATION_STUCK_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            if !delegation_stuck::on() && !report_post::on() {
                continue;
            }
            let ran = run_gated(&gate, "delegation.stuck", || async {
                delegation_stuck::sweep(&pool).await?;
                stuck_card::sweep(&pool).await?;
                report_post::sweep(&pool).await
            })
            .await;
            if let GateResult::Gate(e) | GateResult::Sweep(e) = ran {
                eprintln!(
                    "loop delegation.stuck: skipped ({})",
                    crate::db_trace::kind(&e)
                );
            }
        }
    })
}
