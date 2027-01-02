//! 서버 루프 문지기(S5.3 C5, Rust 전환) — 옛 TS `loopGate.ts` 와 같은 잠금을 쓴다(TS 백엔드는 지웠다, 11-21).
//!
//! 서버가 여러 벌 떠도 한 루프의 tick 이 동시에 두 번 돌지 않게 한다(같은 wake 를 두 번 깨우지 않게). tick 마다:
//! 1. 풀에서 연결 하나를 빌려 `pg_try_advisory_lock(LOOP_LOCK_CLASS, hashtext(name))` — 못 잡으면 이 tick 은 건너뛴다.
//! 2. 잡았으면 sweep 을 돌리고, 끝나면(실패해도) 같은 연결에서 잠금을 푼다.
//!
//! 옛 주인 표 `server_loop`(TS·Rust 중 누가 돌지)는 TS 가 없어져 더 읽지 않는다. 표 자체(170)는 옛 판이 롤링 중에 읽으므로
//! 남겨 두고, drop 은 다음 릴리스의 별도 마이그레이션으로 한다.
//! 옮긴 루프: [`wake`](C5b) · [`retention`](C5c) · [`mandate_idle`](C5c-2a) · [`permission_expire`](C5c-2b) · [`outbox_prune`](C5c-4) · [`delegation_deadline`](S5.4 L1) · [`projection`](decision 4).
pub mod automation;
pub mod bg;
pub mod bg_produce;
pub mod delegation_deadline;
pub mod delegation_stuck;
pub mod external_delivery;
pub mod failure_repeat;
pub mod key_usage;
pub mod mandate_idle;
pub mod memory_daily;
pub mod memory_embed;
pub mod message_search;
pub mod outbox_prune;
pub mod permission_expire;
pub mod plan_dispose;
pub mod plan_progress;
pub mod projection;
pub mod provider_usage;
pub mod push;
pub mod retention;
pub mod scheduled;
pub mod stale;
pub mod stalled_work;
pub mod switch_trial;
pub mod thread_plan;
pub mod thread_plan_auto;
pub mod thread_status;
pub mod wake;

use sqlx::PgPool;
use std::future::Future;

/// advisory lock 의 class — 'LOOP'. 옛 TS `LOOP_LOCK_CLASS` 와 같은 값이다(0.5.1 TS 이미지로 되돌려도 겹치지 않게).
pub const LOOP_LOCK_CLASS: i32 = 0x4c4f_4f50;

/// 루프 이름 — advisory lock 의 키(`hashtext(name)`).
pub const LOOP_NAMES: [&str; 21] = [
    "wake",
    "delegation.deadline",
    "automation",
    "scheduled",
    "push",
    "permission.expire",
    "mandate.idle",
    "bg",
    "retention",
    "stale",
    "bg.produce",
    "outbox.prune",
    // 이벤트로 도는 감시(P5).
    "thread.status",
    "thread.plan",
    // avcs 투영(decision 4, `loops::projection`).
    "projection",
    // 계획 진행 루프(`loops::plan_progress`) — 단계 처분 판정(그림자·스냅숏·훑기 깨움). 스위치가 꺼져 있으면 뜨지 않는다.
    "plan.progress",
    // 기억 조각 채우기(기억 벡터 V3, `loops::memory_embed`) — 임베딩 설정과 조각 표가 있을 때만 뜬다.
    "memory.embed",
    // 스위치 시험 판정(SW3, `loops::switch_trial`) — 장치 스위치가 켜져 있을 때만 뜬다.
    "switch.trial",
    // API 키 사용량 모으기와 90일 보관(`loops::key_usage`).
    "key.usage",
    // 구독 사용량의 7일 보관(`loops::provider_usage`).
    "provider.usage",
    // 외부 실행 에이전트 전달 줄의 7일 보관(`loops::external_delivery`).
    "external.prune",
];

#[derive(Debug)]
pub enum GateResult<E> {
    Ran,
    Locked,
    /// 문지기 쿼리(연결·잠금) 실패.
    Gate(sqlx::Error),
    /// sweep 이 낸 실패 — 잠금은 이미 풀었다.
    Sweep(E),
}

/// `name` 루프의 tick 하나를 문지기 아래서 돌린다. 잠금을 잡았을 때만 `sweep` 을 부른다.
pub async fn run_gated<F, Fut, E>(pool: &PgPool, name: &str, sweep: F) -> GateResult<E>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<(), E>>,
{
    crate::db_trace::scope(format!("loop {name}"), gated(pool, name, sweep)).await
}

async fn gated<F, Fut, E>(pool: &PgPool, name: &str, sweep: F) -> GateResult<E>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<(), E>>,
{
    let mut conn = match pool.acquire().await {
        Ok(c) => c,
        Err(e) => return GateResult::Gate(e),
    };
    let locked: bool = match sqlx::query_scalar("select pg_try_advisory_lock($1, hashtext($2))")
        .bind(LOOP_LOCK_CLASS)
        .bind(name)
        .fetch_one(&mut *conn)
        .await
    {
        Ok(v) => v,
        Err(e) => return GateResult::Gate(e),
    };
    if !locked {
        return GateResult::Locked;
    }
    let result = match sweep().await {
        Ok(()) => GateResult::Ran,
        Err(e) => GateResult::Sweep(e),
    };
    let unlocked = sqlx::query("select pg_advisory_unlock($1, hashtext($2))")
        .bind(LOOP_LOCK_CLASS)
        .bind(name)
        .execute(&mut *conn)
        .await;
    if unlocked.is_err() {
        // 풀지 못한 연결을 풀로 돌려보내면 잠금이 그 연결에 남는다 — 연결째 버려 서버가 풀게 한다.
        drop(conn.detach());
    }
    result
}
