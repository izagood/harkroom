//! 구독 사용량(`provider_usage`)의 7일 보관 — 읽은 때부터 센다. 한 번도 못 읽은 줄은 처음 받은 때부터다.
//!
//! **늘 지운다.** 보존 정리([`super::retention`])는 `HARKROOM_RETENTION_DELETE=1` 이 없으면 세기만 하므로 거기에 넣지 않는다 —
//! 이 표에는 (암호문으로) 계정 이름과 메일이 있다. 화면 읽기도 같은 7일을 따로 거른다(`core::provider_usage::MINE_SQL`).
use super::{GateResult, run_gated};
use sqlx::PgPool;
use std::time::Duration;

pub const PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const PRUNE_PRIVILEGES: &[(&str, &str)] = &[
    ("provider_usage", "SELECT"),
    ("provider_usage", "UPDATE"),
    ("provider_usage", "DELETE"),
];

/// 못 읽은 줄은 기기가 더 올리지 않을 때(7일)만 줄째 지운다 — 올라오는 동안 지우면 다음 보고가 7일을 새로 시작한다.
pub const DELETE_SQL: &str = "delete from provider_usage \
     where read_at <= now() - interval '7 days' \
        or (read_at is null and first_seen_at <= now() - interval '7 days' and reported_at <= now() - interval '7 days')";
/// 그동안은 이름과 비교용 값만 비운다.
pub const BLANK_SQL: &str = "update provider_usage set label_sealed = null, same_key = null, failure = null, limits = '{}'::jsonb \
     where read_at is null and first_seen_at <= now() - interval '7 days' \
       and (label_sealed is not null or same_key is not null or failure is not null)";

/// 지우거나 비운 줄 수.
pub async fn prune(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut n = 0;
    for sql in [DELETE_SQL, BLANK_SQL] {
        n += sqlx::query(sql).execute(pool).await?.rows_affected();
    }
    Ok(n)
}

/// 루프를 띄운다 — 뜨자마자 한 번, 그 뒤 한 시간마다.
pub fn spawn(gate: PgPool, pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PRUNE_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let p = &pool;
            let r = run_gated(&gate, "provider.usage", || async move {
                prune(p).await.map(|_| ())
            })
            .await;
            // 종류만 — DB 오류 글에는 줄 내용이 섞일 수 있다.
            if let GateResult::Gate(e) | GateResult::Sweep(e) = r {
                eprintln!(
                    "loop provider.usage: failed ({})",
                    crate::db_trace::kind(&e)
                );
            }
        }
    })
}
