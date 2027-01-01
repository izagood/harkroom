//! API 키 사용량 모으기(`core::key_usage`) — 30초마다 새 토큰 기록을 접어 넣고, 한 시간마다 90일이 지난 것을 지운다.
//!
//! 처음 켜지면 90일 전부터 여섯 시간씩 채운다. 한 번에 [`WINDOWS_PER_TICK`] 구간까지만 돌아 DB 를 오래 쓰지 않는다.
//! **늘 지운다** — `HARKROOM_RETENTION_DELETE` 와 무관하다.
use super::{GateResult, run_gated};
use crate::core::key_usage::{fold, prune};
use sqlx::PgPool;
use std::time::{Duration, Instant};

pub const FOLD_INTERVAL: Duration = Duration::from_secs(30);
pub const PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const WINDOWS_PER_TICK: usize = 20;

pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(FOLD_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut pruned: Option<Instant> = None;
        loop {
            every.tick().await;
            let p = &pool;
            let due = pruned.is_none_or(|t| t.elapsed() >= PRUNE_INTERVAL);
            let r = run_gated(&gate, "key.usage", || async move {
                // 지우기가 먼저다 — 접기가 계속 실패해도 보관 기한은 지킨다.
                if due {
                    prune(p).await?;
                }
                for _ in 0..WINDOWS_PER_TICK {
                    if !fold(p).await? {
                        break;
                    }
                }
                Ok(())
            })
            .await;
            match r {
                GateResult::Ran if due => pruned = Some(Instant::now()),
                // 종류만 — DB 오류 글에는 줄 내용이 섞일 수 있다.
                GateResult::Gate(e) | GateResult::Sweep(e) => {
                    eprintln!("loop key.usage: failed ({})", crate::db_trace::kind(&e));
                }
                _ => {}
            }
        }
    })
}
