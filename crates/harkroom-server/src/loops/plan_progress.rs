//! 계획 진행 루프 — 최근 계획판(`thread_plan`)을 60초마다 훑는 tick. 지금 얹힌 일은 단계 처분 판정(`loops::plan_dispose`) 하나다:
//! 그림자 기록(`measure_event`)·스냅숏(`thread_plan.dispose`, 화면의 「손볼 곳」)·훑기 깨움(HD3′).
//! 옛 멈춤 시계(`HARKROOM_PLAN_STALL`·`thread_plan.stall`)는 걷었다 — 그 표시는 처분 스냅숏이 대신한다.
//! 루프 이름(`plan.progress`)은 옛 것을 그대로 쓴다.
//!
//! - 상한: 한 번에 [`MAX_PLANS`] 장(최근에 고친 순, [`PLAN_WINDOW_DAYS`] 일 안), 문서 총량 [`MAX_PLAN_BYTES`].
//! - 권한: 계획 읽기([`PLAN_PROGRESS_PRIVILEGES`]) — 없으면 `main.rs` 가 루프를 띄우지 않는다. 처분 훑기의 권한은 그 모듈에 있다.
use super::{GateResult, run_gated};
use crate::core::measure;
use sqlx::PgPool;
use std::time::Duration;

/// sweep 주기.
pub const PLAN_PROGRESS_INTERVAL: Duration = Duration::from_secs(60);
/// 한 sweep 이 보는 최대 계획 수. [`PLANS_SQL`] 의 `limit` 과 같아야 한다(시험이 본다).
pub const MAX_PLANS: i64 = 50;
/// 이 일수 안에 고쳐진 계획만 본다. [`PLANS_SQL`] 의 수와 같아야 한다(시험이 본다).
pub const PLAN_WINDOW_DAYS: i64 = 14;

/// 한 sweep 이 읽는 문서의 총량 상한(바이트, `thread_plan.doc_bytes` 합). [`PLANS_SQL`] 의 수와 같아야 한다(시험이 본다).
/// 최근 순으로 이 총량에 드는 계획까지만 문서를 읽는다 — 맨 앞 한 장은 크기와 상관없이 읽는다.
pub const MAX_PLAN_BYTES: i64 = 16 * 1024 * 1024;

/// 최근에 고친 계획 — 검사에 걸린 판(`flag_reason`)은 뺀다. 후보([`MAX_PLANS`] 장)는 문서를 풀지 않고 크기 칸으로 고르고,
/// 총량([`MAX_PLAN_BYTES`])에 드는 것만 문서를 읽는다. 넷째 칸은 후보 수다(읽은 수보다 크면 총량에 밀린 계획이 있다).
pub const PLANS_SQL: &str = "select p.root_id::text, p.channel_id::text, p.doc::text, b.candidates::int8 \
      from (select c.root_id, c.updated_at, c.doc_bytes, count(*) over () as candidates, \
                   sum(c.doc_bytes::int8) over (order by c.updated_at desc, c.root_id) as run \
              from (select root_id, updated_at, doc_bytes from thread_plan \
                     where flag_reason is null and updated_at > now() - make_interval(days => 14) \
                     order by updated_at desc, root_id limit 50) c) b \
      join thread_plan p on p.root_id = b.root_id \
     where b.run <= 16777216 or b.run = b.doc_bytes \
     order by b.updated_at desc, b.root_id";

/// 카드 글의 `meta.ask` — 지워진 글·권한 카드는 뺀다.
pub const CARDS_SQL: &str = "select id::text, (meta->'ask')::text from message \
      where id = any($1::uuid[]) and deleted_at is null and meta ? 'ask' and not (meta ? 'permissionRequest')";

/// 담당 중 에이전트 계정.
pub const AGENTS_SQL: &str =
    "select id::text from account where id = any($1::uuid[]) and kind = 'agent'";

/// 이 루프가 쓰는 권한(표, 권한) — 읽기뿐이다. 없으면 `main.rs` 가 루프를 띄우지 않는다. 기록은 `core::measure` 몫이다.
pub const PLAN_PROGRESS_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
];

/// 살아 있는 턴 임대 — (스레드, 담당).
pub const LEASES_SQL: &str = "select thread_root_id::text, agent_id::text from secret_turn_lease \
      where ended_at is null and expires_at > now() and agent_id = any($2::uuid[]) and thread_root_id = any($1::uuid[])";

/// 루프를 띄운다 — 60초마다. 주인이 `rust` 일 때만 실제로 돈다. `gate` 는 문지기(잠금) 연결 전용 풀, `pool` 은 sweep 풀이다.
/// 측정 기록이 꺼져 있어도 스냅숏이 켜져 있으면 돈다(화면 표시는 기록과 상관없다) — 둘 다 없으면 읽지도 않는다.
pub fn spawn(
    gate: PgPool,
    pool: PgPool,
    mut dispose: super::plan_dispose::DisposeState,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PLAN_PROGRESS_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let record = measure::pool();
            if record.is_none() && !dispose.snap {
                continue;
            }
            let (p, ds) = (&pool, &mut dispose);
            match run_gated(&gate, "plan.progress", || async move {
                for e in super::plan_dispose::sweep(p, ds).await? {
                    if let Some(record) = record {
                        measure::record_with(record, e).await;
                    }
                }
                // HD3′ — 훑기 깨움(스위치 `on`). 실패는 한 건씩 삼킨다.
                for w in super::plan_dispose::take_wakes(ds) {
                    crate::core::objective_loop::sweep_recall(&w.root, &w.manager, &w.steps).await;
                }
                Ok::<(), sqlx::Error>(())
            })
            .await
            {
                // 실패는 다음 시각에 다시 한다 — 늦어도 해가 없다. 오류 문구만(행 내용 없음).
                GateResult::Gate(e) => eprintln!("loop plan.progress: gate failed: {e}"),
                GateResult::Sweep(e) => eprintln!("loop plan.progress: sweep failed: {e}"),
                _ => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_matches_constants_and_only_reads() {
        assert!(PLANS_SQL.contains(&format!("limit {MAX_PLANS}) c")));
        // 문서는 크기 칸으로 고른 뒤에만 읽고, 총량 상한이 문장에 그대로 있다.
        assert!(PLANS_SQL.contains(&format!("b.run <= {MAX_PLAN_BYTES} or b.run = b.doc_bytes")));
        assert_eq!(PLANS_SQL.matches("doc::text").count(), 1);
        assert!(PLANS_SQL.contains(&format!("make_interval(days => {PLAN_WINDOW_DAYS})")));
        assert!(PLANS_SQL.contains("flag_reason is null"));
        for sql in [PLANS_SQL, CARDS_SQL, AGENTS_SQL, LEASES_SQL] {
            assert!(sql.starts_with("select "));
            for w in ["insert ", "update ", "delete "] {
                assert!(!sql.contains(w), "{sql}");
            }
        }
        assert!(CARDS_SQL.contains("deleted_at is null"));
        assert!(CARDS_SQL.contains("not (meta ? 'permissionRequest')"));
        assert!(AGENTS_SQL.contains("kind = 'agent'"));
        // 살아 있는 임대만, 토큰 칸은 읽지 않는다.
        assert!(LEASES_SQL.contains("ended_at is null and expires_at > now()"));
        assert!(!LEASES_SQL.contains("token"));
    }

    #[test]
    fn privileges_are_select_only() {
        assert!(PLAN_PROGRESS_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        let tables: Vec<&str> = PLAN_PROGRESS_PRIVILEGES.iter().map(|(t, _)| *t).collect();
        assert_eq!(tables, ["thread_plan", "message", "account"]);
    }

    #[test]
    fn loop_name_is_registered() {
        assert!(super::super::LOOP_NAMES.contains(&"plan.progress"));
    }
}
