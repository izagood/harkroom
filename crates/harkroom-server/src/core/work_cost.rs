//! 작업별 비용을 쓰는 때 합산한다(V9a) — `work_cost_turn`(임대마다 한 줄, 장부)·`work_cost`(작업마다 한 줄, 합계) 표(마이그레이션 264).
//!
//! - 읽기([`super::work::COST_SQL`])는 `work_cost` 만 읽는다. 예전처럼 `work_event`·`measure_event` 를 읽을 때마다 훑지 않는다.
//! - 두 쪽이 따로 온다: 턴 끝 판정([`judged`] — 임대 → 작업)과 토큰 줄([`tokens`] — 임대 → 토큰 수·스레드). 순서는 정해져 있지 않다.
//!   각 쪽은 **먼저 온 것 하나만** 장부에 적힌다([`JUDGED_SQL`]·[`TOKENS_SQL`] 의 `on conflict … where … is null`).
//! - 합계에 더하는 문장은 하나다([`SETTLE_SQL`]): 두 쪽이 다 찼고 작업의 스레드와 토큰 줄의 스레드가 같은 장부 줄의 `counted` 를
//!   세우면서 그 줄만 `work_cost` 에 더한다. 한 문장이라 「세웠는데 안 더함」이 없고, `counted` 가 선 줄은 다시 걸리지 않는다 —
//!   같은 줄이 다시 와도(재시도·따라잡기) 두 번 더해지지 않는다.
//! - 따라잡기([`catch_up`]): 기동 때 배경에서 한 번. 원본 표(`work_event` 의 `turn.judged`·`measure_event` 의 `turn.tokens`)에서
//!   장부에 없는 줄을 채우고 합계에 더한다. 장부가 비어 있으면 옛 줄 전부를 채운다(첫 기동의 되채움). 그 뒤로는 장부의 끝에서
//!   조금 겹쳐 읽는다([`JUDGED_OVERLAP`]·[`TOKENS_OVERLAP_SEC`]) — 권한이 없던 동안·적기에 실패한 줄을 메운다.
//! - 켜는 곳은 `main.rs` 한 군데([`enable`]) — 쓰기 풀에 [`WORK_COST_WRITE_PRIVILEGES`] 가 다 있을 때만. 안 켜졌으면 적는 함수는
//!   아무것도 하지 않는다. 적기에 실패해도 턴 끝 판정·측정 기록은 그대로다(로그 한 줄).
//! - **보여 주기만 한다** — 이 수로 멈추거나 거절하는 곳은 없다.
use serde_json::Value;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 쓰기 역할에 줄 권한 — 이 모듈의 문장이 닿는 표 전부. 원본 표 둘은 따라잡기가 읽는다.
pub const WORK_COST_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("work_cost_turn", "SELECT"),
    ("work_cost_turn", "INSERT"),
    ("work_cost_turn", "UPDATE"),
    ("work_cost", "SELECT"),
    ("work_cost", "INSERT"),
    ("work_cost", "UPDATE"),
    ("work", "SELECT"),
    ("work_event", "SELECT"),
    ("measure_event", "SELECT"),
];

/// 한 칸의 상한 — 넘는 수는 이 값으로 자른다(합이 `bigint` 를 넘지 않게). 음수는 0.
pub const FIELD_MAX: i64 = 1_000_000_000_000_000;

/// 턴 끝 판정 쪽 — `$1` 임대, `$2` 작업, `$3` 판정 사건 id. 그 임대에 작업이 이미 적혀 있으면 그대로 둔다(먼저 온 것 하나).
pub const JUDGED_SQL: &str = "insert into work_cost_turn (lease, work_id, judged_event_id) \
     values ($1, $2::uuid, $3) \
     on conflict (lease) do update set work_id = excluded.work_id, judged_event_id = excluded.judged_event_id \
      where work_cost_turn.work_id is null";

/// 토큰 줄 쪽 — `$1` 임대, `$2` 스레드, `$3`~`$7` input·output·cacheRead·cacheWrite·durationMs. 이미 적혀 있으면 그대로 둔다.
pub const TOKENS_SQL: &str = "insert into work_cost_turn \
       (lease, thread_root_id, input, output, cache_read, cache_write, duration_ms, tokens_at) \
     values ($1, $2::uuid, $3, $4, $5, $6, $7, now()) \
     on conflict (lease) do update set thread_root_id = excluded.thread_root_id, input = excluded.input, \
       output = excluded.output, cache_read = excluded.cache_read, cache_write = excluded.cache_write, \
       duration_ms = excluded.duration_ms, tokens_at = excluded.tokens_at \
      where work_cost_turn.tokens_at is null";

/// 합계에 더한다 — `$1` 임대(`null` 이면 아직 안 더한 줄 전부). 돌려주는 것은 더한 장부 줄 수.
/// 두 쪽이 다 찼고 작업의 스레드와 토큰 줄의 스레드가 같은 줄만 걸린다. `counted` 를 세우는 것과 더하는 것이 한 문장이다.
pub const SETTLE_SQL: &str = "with t as ( \
       update work_cost_turn c set counted = true \
         from work w \
        where not c.counted and c.work_id is not null and c.tokens_at is not null \
          and w.id = c.work_id and w.thread_root_id = c.thread_root_id \
          and ($1::text is null or c.lease = $1) \
       returning c.work_id, w.thread_root_id, c.input, c.output, c.cache_read, c.cache_write, c.duration_ms), \
     s as ( \
       select work_id, thread_root_id, count(*)::int8 as turns, sum(input)::int8 as input, sum(output)::int8 as output, \
              sum(cache_read)::int8 as cache_read, sum(cache_write)::int8 as cache_write, sum(duration_ms)::int8 as duration_ms \
         from t group by work_id, thread_root_id), \
     u as ( \
       insert into work_cost (work_id, thread_root_id, turns, input, output, cache_read, cache_write, duration_ms) \
       select work_id, thread_root_id, turns, input, output, cache_read, cache_write, duration_ms from s \
       on conflict (work_id) do update set turns = work_cost.turns + excluded.turns, \
         input = work_cost.input + excluded.input, output = work_cost.output + excluded.output, \
         cache_read = work_cost.cache_read + excluded.cache_read, cache_write = work_cost.cache_write + excluded.cache_write, \
         duration_ms = work_cost.duration_ms + excluded.duration_ms, updated_at = now() \
       returning 1) \
     select coalesce((select sum(turns) from s), 0)::int8";

/// 따라잡기가 장부의 마지막 판정 사건 id 에서 뒤로 겹쳐 읽는 폭(사건 수).
pub const JUDGED_OVERLAP: i64 = 20_000;
/// 따라잡기가 장부의 마지막 토큰 줄 시각에서 뒤로 겹쳐 읽는 폭(초).
pub const TOKENS_OVERLAP_SEC: i64 = 2 * 24 * 3600;

/// 따라잡기 ① — 판정 사건에서 장부에 없는 임대를 채운다. 임대 하나는 가장 먼저 적힌 사건의 작업에 붙는다.
/// 장부가 비어 있으면 처음부터, 아니면 장부의 마지막 사건 id 에서 [`JUDGED_OVERLAP`] 만큼 앞부터 읽는다(`$1`).
pub const CATCH_UP_JUDGED_SQL: &str = "insert into work_cost_turn (lease, work_id, judged_event_id) \
     select distinct on (e.payload->>'leaseId') e.payload->>'leaseId', e.work_id, e.id \
       from work_event e \
      where e.kind = 'turn.judged' and e.payload->>'leaseId' is not null \
        and length(e.payload->>'leaseId') between 1 and 64 \
        and e.id > coalesce((select max(judged_event_id) from work_cost_turn), 0) - $1 \
      order by e.payload->>'leaseId', e.id \
     on conflict (lease) do update set work_id = excluded.work_id, judged_event_id = excluded.judged_event_id \
      where work_cost_turn.work_id is null";

macro_rules! field {
    ($key:literal) => {
        concat!(
            "case when jsonb_typeof(m.detail->'",
            $key,
            "') = 'number' then least(greatest(trunc((m.detail->>'",
            $key,
            "')::numeric), 0), 1000000000000000)::int8 else 0 end"
        )
    };
}

/// 따라잡기 ② — 토큰 줄에서 장부에 없는 임대를 채운다. 임대 하나에 가장 먼저 적힌 줄 하나. 스레드 꼬리표가 없는 줄은 읽지 않는다
/// (임대가 그 계정 것이 아니었던 줄 — `measure::tag_turn_tokens`). 수가 아닌 칸은 0, 범위 밖은 [`FIELD_MAX`] 로 자른다.
/// 장부가 비어 있으면 처음부터, 아니면 장부의 마지막 토큰 시각에서 [`TOKENS_OVERLAP_SEC`] 앞부터 읽는다(`$1` 초).
pub const CATCH_UP_TOKENS_SQL: &str = concat!(
    "insert into work_cost_turn (lease, thread_root_id, input, output, cache_read, cache_write, duration_ms, tokens_at) \
     select distinct on (m.detail->>'turnLeaseId') m.detail->>'turnLeaseId', m.thread_root_id, ",
    field!("input"),
    ", ",
    field!("output"),
    ", ",
    field!("cacheRead"),
    ", ",
    field!("cacheWrite"),
    ", ",
    field!("durationMs"),
    ", m.created_at \
       from measure_event m \
      where m.kind = 'turn.tokens' and m.thread_root_id is not null and m.detail->>'turnLeaseId' is not null \
        and length(m.detail->>'turnLeaseId') between 1 and 64 \
        and m.created_at >= coalesce((select max(tokens_at) from work_cost_turn), '-infinity'::timestamptz) \
                            - make_interval(secs => $1::float8) \
      order by m.detail->>'turnLeaseId', m.created_at, m.id \
     on conflict (lease) do update set thread_root_id = excluded.thread_root_id, input = excluded.input, \
       output = excluded.output, cache_read = excluded.cache_read, cache_write = excluded.cache_write, \
       duration_ms = excluded.duration_ms, tokens_at = excluded.tokens_at \
      where work_cost_turn.tokens_at is null"
);

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 적기를 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

fn kind_of(e: &sqlx::Error) -> &'static str {
    e.as_database_error().map_or("io", |_| "db")
}

/// 토큰 줄의 한 칸(순수) — 정수가 아니면 0, 범위 밖은 자른다.
pub fn field(detail: &Value, key: &str) -> i64 {
    detail
        .get(key)
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, FIELD_MAX)
}

/// 토큰 줄 → 장부에 적을 값(순수): (임대, 스레드, [input, output, cacheRead, cacheWrite, durationMs]).
/// 토큰 줄이 아니거나 임대 id·스레드 꼬리표가 없으면 `None` — 그 줄은 어느 작업의 비용으로도 세지 않는다.
pub fn tokens_line(e: &super::measure::Event) -> Option<(String, String, [i64; 5])> {
    if e.kind != super::measure::KIND_TURN_TOKENS {
        return None;
    }
    let d = e.detail.as_ref()?;
    let lease = d.get("turnLeaseId").and_then(Value::as_str)?;
    if lease.is_empty() || lease.len() > 64 {
        return None;
    }
    let thread = e.thread_root_id.as_ref()?;
    Some((
        lease.to_owned(),
        thread.clone(),
        ["input", "output", "cacheRead", "cacheWrite", "durationMs"].map(|k| field(d, k)),
    ))
}

async fn settle_on(conn: &mut sqlx::PgConnection, lease: Option<&str>) -> sqlx::Result<i64> {
    sqlx::query_scalar(SETTLE_SQL)
        .bind(lease)
        .fetch_one(conn)
        .await
}

/// 턴 끝 판정 한 건을 장부에 적고, 토큰 쪽이 이미 와 있으면 합계에 더한다(한 트랜잭션). 돌려주는 것은 더했는가.
pub async fn judged_with(
    pool: &PgPool,
    lease: &str,
    work_id: &str,
    event_id: i64,
) -> sqlx::Result<bool> {
    if lease.is_empty() || lease.len() > 64 {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    sqlx::query(JUDGED_SQL)
        .bind(lease)
        .bind(work_id)
        .bind(event_id)
        .execute(&mut *tx)
        .await?;
    let n = settle_on(&mut tx, Some(lease)).await?;
    tx.commit().await?;
    Ok(n > 0)
}

/// 토큰 줄 한 건을 장부에 적고, 판정 쪽이 이미 와 있으면 합계에 더한다(한 트랜잭션). 돌려주는 것은 더했는가.
pub async fn tokens_with(pool: &PgPool, e: &super::measure::Event) -> sqlx::Result<bool> {
    let Some((lease, thread, v)) = tokens_line(e) else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    sqlx::query(TOKENS_SQL)
        .bind(&lease)
        .bind(&thread)
        .bind(v[0])
        .bind(v[1])
        .bind(v[2])
        .bind(v[3])
        .bind(v[4])
        .execute(&mut *tx)
        .await?;
    let n = settle_on(&mut tx, Some(&lease)).await?;
    tx.commit().await?;
    Ok(n > 0)
}

/// [`judged_with`] 의 운영 길 — 켜져 있을 때만. 실패는 삼킨다(로그 한 줄). 판정 사건은 이미 적힌 뒤다.
pub async fn judged(lease: &str, work_id: &str, event_id: i64) {
    let Some(pool) = POOL.get() else { return };
    if let Err(e) = judged_with(pool, lease, work_id, event_id).await {
        eprintln!("front: work cost judged skipped ({})", kind_of(&e));
    }
}

/// [`tokens_with`] 의 운영 길 — 켜져 있을 때만. 실패는 삼킨다(로그 한 줄). 토큰 줄은 이미 적힌 뒤다.
pub async fn tokens(e: &super::measure::Event) {
    let Some(pool) = POOL.get() else { return };
    if let Err(err) = tokens_with(pool, e).await {
        eprintln!("front: work cost tokens skipped ({})", kind_of(&err));
    }
}

/// 따라잡기 한 번의 결과 — 장부에 새로 적은(또는 빈 쪽을 채운) 판정 줄·토큰 줄 수와 합계에 더한 턴 수.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CaughtUp {
    pub judged: u64,
    pub tokens: u64,
    pub settled: i64,
}

/// 원본 표에서 장부에 없는 줄을 채우고 합계에 더한다. 세 문장 모두 되풀이해도 결과가 같다 — 문장마다 따로 커밋한다
/// (긴 트랜잭션으로 장부 줄을 쥐지 않는다. 사이에 끊겨도 다음 따라잡기가 남은 것을 더한다).
pub async fn catch_up(pool: &PgPool) -> sqlx::Result<CaughtUp> {
    let judged = sqlx::query(CATCH_UP_JUDGED_SQL)
        .bind(JUDGED_OVERLAP)
        .execute(pool)
        .await?
        .rows_affected();
    let tokens = sqlx::query(CATCH_UP_TOKENS_SQL)
        .bind(TOKENS_OVERLAP_SEC as f64)
        .execute(pool)
        .await?
        .rows_affected();
    let mut conn = pool.acquire().await?;
    let settled = settle_on(&mut conn, None).await?;
    Ok(CaughtUp {
        judged,
        tokens,
        settled,
    })
}

/// 기동 때 배경에서 [`catch_up`] 을 한 번 돈다 — 켜져 있을 때만. 기동을 기다리게 하지 않는다.
pub fn catch_up_in_background() {
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        match catch_up(pool).await {
            Ok(c) => eprintln!(
                "front: work cost caught up — judged {} · tokens {} · settled {}",
                c.judged, c.tokens, c.settled
            ),
            Err(e) => eprintln!("front: work cost catch-up failed ({})", kind_of(&e)),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_side_keeps_the_first_line_and_settling_is_one_statement() {
        assert!(JUDGED_SQL.contains("on conflict (lease) do update"));
        assert!(JUDGED_SQL.ends_with("where work_cost_turn.work_id is null"));
        assert!(TOKENS_SQL.ends_with("where work_cost_turn.tokens_at is null"));
        assert!(CATCH_UP_JUDGED_SQL.ends_with("where work_cost_turn.work_id is null"));
        assert!(CATCH_UP_TOKENS_SQL.ends_with("where work_cost_turn.tokens_at is null"));
        // 세우는 것과 더하는 것이 한 문장 — 선 줄은 다시 걸리지 않는다.
        assert!(SETTLE_SQL.contains("update work_cost_turn c set counted = true"));
        assert!(
            SETTLE_SQL.contains(
                "where not c.counted and c.work_id is not null and c.tokens_at is not null"
            )
        );
        assert!(SETTLE_SQL.contains("w.id = c.work_id and w.thread_root_id = c.thread_root_id"));
        assert!(SETTLE_SQL.contains(
            "on conflict (work_id) do update set turns = work_cost.turns + excluded.turns"
        ));
        // 따라잡기는 읽기 길과 같은 약속으로 고른다: 임대 하나에 가장 먼저 적힌 줄.
        assert!(CATCH_UP_JUDGED_SQL.contains("order by e.payload->>'leaseId', e.id"));
        assert!(
            CATCH_UP_TOKENS_SQL.contains("order by m.detail->>'turnLeaseId', m.created_at, m.id")
        );
        assert!(CATCH_UP_TOKENS_SQL.contains("m.thread_root_id is not null"));
        assert!(CATCH_UP_TOKENS_SQL.contains(&FIELD_MAX.to_string()));
        let mig = include_str!("../../migrations/264_work_cost.sql");
        for t in ["work_cost_turn", "work_cost"] {
            assert!(mig.contains(&format!("create table if not exists {t} (")));
            for p in ["SELECT", "INSERT", "UPDATE"] {
                assert!(WORK_COST_WRITE_PRIVILEGES.contains(&(t, p)), "{t} {p}");
            }
        }
        // 빈 표만 만든다 — 마이그레이션이 큰 표를 읽거나 고치지 않는다.
        assert!(!mig.contains("insert into"));
        assert!(
            !WORK_COST_WRITE_PRIVILEGES
                .iter()
                .any(|(_, p)| *p == "DELETE")
        );
    }

    #[test]
    fn a_tokens_line_needs_a_lease_and_a_thread_and_fields_are_clamped() {
        let ev = |thread: Option<&str>, detail: Value| super::super::measure::Event {
            kind: super::super::measure::KIND_TURN_TOKENS,
            thread_root_id: thread.map(str::to_owned),
            detail: Some(detail),
            ..Default::default()
        };
        let d = json!({ "turnLeaseId": "l1", "input": 10, "output": "x", "cacheRead": -4, "cacheWrite": 2.5, "durationMs": i64::MAX });
        assert_eq!(
            tokens_line(&ev(Some("t"), d.clone())),
            Some(("l1".into(), "t".into(), [10, 0, 0, 0, FIELD_MAX]))
        );
        // 스레드 꼬리표가 없거나(남의 임대) 임대 id 가 없으면 세지 않는다.
        assert_eq!(tokens_line(&ev(None, d)), None);
        assert_eq!(tokens_line(&ev(Some("t"), json!({ "input": 1 }))), None);
        assert_eq!(
            tokens_line(&ev(Some("t"), json!({ "turnLeaseId": "x".repeat(65) }))),
            None
        );
        let mut other = ev(Some("t"), json!({ "turnLeaseId": "l1" }));
        other.kind = super::super::measure::KIND_TURN_JUDGED;
        assert_eq!(tokens_line(&other), None);
    }
}
