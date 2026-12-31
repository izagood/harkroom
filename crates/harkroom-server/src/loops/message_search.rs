//! 검색 표(`message_search`, 298)를 글 저장 밖에서 고치는 뒤쪽 작업과, 옛 글을 그 표로 옮기는 손 도구.
//!
//! - 글이 바뀌면 DB 트리거가 `message_search_queue` 에 글 번호 한 줄을 넣는다(서버 판과 무관). [`step`] 이 글 하나를 처리한다.
//! - `HARKROOM_MESSAGE_SEARCH_WORKER=on` 일 때 뜬다. 값이 없으면 처음부터 검색 표로 찾는 새 DB(312)에서만 뜬다. 꺼져 있어도 글 저장은
//!   그대로고 대기줄만 쌓인다.
//! - 한 번에 하나: 처리·복사 트랜잭션은 맨 앞에서 같은 advisory 잠금([`LOCK_KEY`])을 잡는다. 트랜잭션 잠금이라 파드가 죽으면 함께
//!   풀리고, 그 트랜잭션의 쓰기와 대기줄 지우기도 함께 되돌아간다 — 빠지는 글이 없다. 문지기(`run_gated`)는 쓰지 않는다.
//! - 본문은 잠금과 대기줄 읽기 **뒤의 문장**에서 읽는다(READ COMMITTED). 그래서 본 줄보다 오래된 본문을 쓰는 일이 없고, 읽은 뒤의
//!   편집은 새 줄로 남아 다음에 처리된다. `message` 줄은 잠그지 않는다 — 편집이 기다리지 않는다.
//! - 한 글이 [`MAX_ATTEMPTS`] 번 실패하면 건너뛰고 로그에 `ALERT` 를 남긴다. 로그에는 글 번호와 SQLSTATE 만 싣는다(본문 없음).
//! - 운영 절차: `docs/operations.md` 14절.
use crate::core::mcp::search::Source;
use sqlx::{PgPool, Postgres, Transaction};
use std::time::{Duration, Instant};

pub const WORKER_ENV: &str = "HARKROOM_MESSAGE_SEARCH_WORKER";
/// 손 도구 — `copy`(옛 글 복사) · `drain`(대기줄 비우기) · `status` · `compare`(두 검색 견주기) · `check`(원본과 대조).
/// 하고 나면 서버로 뜨지 않고 끝난다.
pub const TOOL_ENV: &str = "HARKROOM_MESSAGE_SEARCH_TOOL";
pub const COPY_BATCH_ENV: &str = "HARKROOM_MESSAGE_SEARCH_COPY_BATCH";
pub const COPY_PAUSE_ENV: &str = "HARKROOM_MESSAGE_SEARCH_COPY_PAUSE_MS";

/// advisory lock — ('SRCH', 1). 루프 문지기의 class('LOOP')와 다르다.
pub const LOCK_CLASS: i32 = 0x5352_4348;
pub const LOCK_KEY: i32 = 1;

pub const INTERVAL: Duration = Duration::from_secs(1);
/// 글 사이의 쉼 — 밀린 줄을 처리할 때 디스크를 혼자 쓰지 않게 한다.
pub const ITEM_PAUSE: Duration = Duration::from_millis(50);
pub const MAX_ATTEMPTS: i32 = 5;
/// 밀린 줄이 이보다 많거나 건너뛴 줄이 있으면 [`REPORT_EVERY`] 마다 경보를 남긴다.
pub const BACKLOG_ALERT: i64 = 100;
const REPORT_EVERY: Duration = Duration::from_secs(10 * 60);

/// 작업과 도구가 쓰는 권한(쓰기 역할). 대기줄 넣기는 트리거(SECURITY DEFINER)가 하므로 INSERT 가 없다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("message", "SELECT"),
    ("message_search", "SELECT"),
    ("message_search", "INSERT"),
    ("message_search", "UPDATE"),
    ("message_search", "DELETE"),
    ("message_search_queue", "SELECT"),
    ("message_search_queue", "UPDATE"),
    ("message_search_queue", "DELETE"),
];
/// 복사 도구가 더 쓰는 권한.
pub const COPY_PRIVILEGES: &[(&str, &str)] = &[
    ("message_search_copy", "SELECT"),
    ("message_search_copy", "INSERT"),
    ("message_search_copy", "UPDATE"),
];

const NEXT_SQL: &str = "select message_id::text from message_search_queue \
     where failed_at is null and retry_at <= now() order by id limit 1";
const ROWS_SQL: &str = "select id from message_search_queue where message_id = $1::uuid";
const UPSERT_SQL: &str = "insert into message_search (message_id, body, search) \
     select id, body, search from message \
      where id = $1::uuid and deleted_at is null and kind not in ('progress', 'wake') \
     on conflict (message_id) do update set body = excluded.body, search = excluded.search \
      where message_search.body is distinct from excluded.body";
const REMOVE_SQL: &str = "delete from message_search s where s.message_id = $1::uuid \
     and not exists (select 1 from message m where m.id = s.message_id \
                      and m.deleted_at is null and m.kind not in ('progress', 'wake'))";
const DONE_SQL: &str = "delete from message_search_queue where id = any($1)";
/// 실패를 적는다 — 30초·1분·2분·4분 뒤 다시, [`MAX_ATTEMPTS`] 번째에 건너뛴다.
const FAIL_SQL: &str = "update message_search_queue \
     set attempts = attempts + 1, last_error = $2, \
         retry_at = now() + interval '30 seconds' * power(2, least(attempts, 10)), \
         failed_at = coalesce(failed_at, case when attempts + 1 >= $3 then now() end) \
     where id = any($1) returning failed_at is not null";
const BACKLOG_SQL: &str = "select count(*) filter (where failed_at is null), \
     count(*) filter (where failed_at is not null), \
     coalesce(extract(epoch from now() - min(enqueued_at) filter (where failed_at is null)), 0)::bigint \
     from message_search_queue";

/// `by_default` 는 값이 없을 때의 답이다(`core::search_table::table_by_default`).
pub fn worker_enabled(v: Option<&str>, by_default: bool) -> bool {
    match v.map(str::trim) {
        None | Some("") => by_default,
        Some(v) => v == "on",
    }
}

/// 켜야 할 작업을 못 띄웠을 때의 기동 로그 한 줄. 검색이 새 표를 읽고 있으면 `ALERT` 다 — 대기줄을 줄일 작업이 없어 검색이 점점
/// 느려진다. 옛 검색이면 대기줄만 쌓이므로 알리기만 한다.
pub fn off_line(source: Source, why: &str) -> String {
    match source {
        Source::Table => format!(
            "front: ALERT loop message.search off — {why}; search reads message_search, so it slows down as the queue grows (docs/operations.md 14-1)"
        ),
        Source::Message => format!("front: loop message.search off — {why}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// 지금 처리할 줄이 없다.
    Idle,
    /// 다른 파드나 복사 도구가 도는 중이다.
    Busy,
    Done,
    /// 이 글이 실패했다 — `skipped` 면 더 시도하지 않는다.
    Failed {
        skipped: bool,
    },
}

/// 트랜잭션을 열고 문장 시한을 넉넉히 둔다 — 긴 글 하나의 색인이 느린 디스크에서 몇 초씩 걸린다(역할 기본값에 끊기면 되풀이된다).
async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("select set_config('statement_timeout', '120s', true)")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// 이 글 때문에 난 오류인가. 연결 끊김·권한·없는 표·자원 부족·잠금·관리자 종료는 어느 글이든 실패하므로 글 탓으로 세지 않는다.
fn blames_message(code: &str) -> bool {
    !["08", "25", "40", "42", "53", "55", "57P", "58"]
        .iter()
        .any(|c| code.starts_with(c))
}

/// 대기줄에서 글 하나를 처리한다. 글 탓이 아닌 실패는 `Err` 로 돌려주고 줄은 그대로 남는다.
pub async fn step(pool: &PgPool) -> Result<Step, sqlx::Error> {
    let mut tx = begin(pool).await?;
    let locked: bool = sqlx::query_scalar("select pg_try_advisory_xact_lock($1, $2)")
        .bind(LOCK_CLASS)
        .bind(LOCK_KEY)
        .fetch_one(&mut *tx)
        .await?;
    if !locked {
        return Ok(Step::Busy);
    }
    let Some(message): Option<String> = sqlx::query_scalar(NEXT_SQL)
        .fetch_optional(&mut *tx)
        .await?
    else {
        // 되돌리기를 기다린다 — 버리기만 하면 잠금이 잠깐 남아, 바로 다음에 다른 연결로 온 쪽이 `Busy` 를 받는다.
        tx.rollback().await?;
        return Ok(Step::Idle);
    };
    // 같은 글의 줄은 한 번에 처리한다. 여기서 본 줄만 지운다 — 이 뒤에 선 줄은 다음 차례다.
    let rows: Vec<i64> = sqlx::query_scalar(ROWS_SQL)
        .bind(&message)
        .fetch_all(&mut *tx)
        .await?;
    let error = match index(&mut tx, &message, &rows).await {
        Ok(()) => match tx.commit().await {
            Ok(()) => return Ok(Step::Done),
            Err(e) => e,
        },
        Err(e) => {
            // 되돌리기가 실패하면 연결이 끊긴 것이다 — 서버가 되돌린다.
            let _ = tx.rollback().await;
            e
        }
    };
    let code = error
        .as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.into_owned());
    let Some(code) = code.filter(|c| blames_message(c)) else {
        return Err(error);
    };
    let skipped: Vec<bool> = sqlx::query_scalar(FAIL_SQL)
        .bind(&rows)
        .bind(&code)
        .bind(MAX_ATTEMPTS)
        .fetch_all(pool)
        .await?;
    let skipped = !skipped.is_empty() && skipped.iter().all(|s| *s);
    if skipped {
        eprintln!(
            "loop message.search: ALERT skipped message {message} after {MAX_ATTEMPTS} failures (sqlstate {code})"
        );
    }
    Ok(Step::Failed { skipped })
}

async fn index(
    tx: &mut Transaction<'static, Postgres>,
    message: &str,
    rows: &[i64],
) -> Result<(), sqlx::Error> {
    sqlx::query(UPSERT_SQL)
        .bind(message)
        .execute(&mut **tx)
        .await?;
    sqlx::query(REMOVE_SQL)
        .bind(message)
        .execute(&mut **tx)
        .await?;
    sqlx::query(DONE_SQL).bind(rows).execute(&mut **tx).await?;
    Ok(())
}

/// 지금 처리할 줄이 없거나 `budget` 이 지날 때까지 돈다(글 사이에서만 멈춘다). 처리한 글 수를 돌려준다. 다른 쪽이 도는 중이면 물러난다.
pub async fn sweep(pool: &PgPool, pause: Duration, budget: Duration) -> Result<u64, sqlx::Error> {
    let started = Instant::now();
    let mut done = 0;
    while started.elapsed() < budget {
        match step(pool).await? {
            Step::Idle | Step::Busy => return Ok(done),
            Step::Done => done += 1,
            Step::Failed { .. } => {}
        }
        tokio::time::sleep(pause).await;
    }
    Ok(done)
}

/// (기다리는 줄, 건너뛴 줄, 가장 오래 기다린 초).
pub async fn backlog(pool: &PgPool) -> Result<(i64, i64, i64), sqlx::Error> {
    sqlx::query_as(BACKLOG_SQL).fetch_one(pool).await
}

/// 작업을 띄운다. `pool` 은 이 작업만 쓰는 연결 하나짜리 풀이다 — 긴 색인이 다른 루프의 연결을 쥐지 않는다.
pub fn spawn(pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut reported: Option<Instant> = None;
        loop {
            every.tick().await;
            // 밀린 동안에도 경보가 나가게 처리보다 먼저 본다.
            if reported.is_none_or(|t| t.elapsed() >= REPORT_EVERY) {
                reported = Some(Instant::now());
                report(&pool).await;
            }
            let turn = crate::db_trace::scope(
                "loop message.search".to_string(),
                sweep(&pool, ITEM_PAUSE, REPORT_EVERY),
            );
            if let Err(e) = turn.await {
                eprintln!(
                    "loop message.search: sweep failed: {}",
                    crate::db_trace::kind(&e)
                );
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    })
}

async fn report(pool: &PgPool) {
    match backlog(pool).await {
        Ok((waiting, skipped, oldest)) if waiting > BACKLOG_ALERT || skipped > 0 => eprintln!(
            "loop message.search: ALERT waiting={waiting} oldest={oldest}s skipped={skipped}"
        ),
        Ok(_) => {}
        Err(e) => eprintln!(
            "loop message.search: backlog check failed: {}",
            crate::db_trace::kind(&e)
        ),
    }
}

// ── 옛 글 복사 ──────────────────────────────────────────────────────────────

const COPY_START_SQL: &str =
    "insert into message_search_copy default values on conflict (id) do nothing";
const COPY_AT_SQL: &str = "select last_channel_id::text, last_seq from message_search_copy \
     where finished_at is null";
/// 다음 묶음을 고르는 문장 — `message_channel_seq` 색인을 차례로 읽는다(시험이 실행 계획을 본다).
pub const COPY_READ_SQL: &str = "select id, channel_id, seq, body, search, kind, deleted_at from message \
     where (channel_id, seq) > ($1::uuid, $2::bigint) order by channel_id, seq limit $3::bigint";
/// 묶음을 넣고 진행 위치를 옮긴다. 이미 있는 글은 건드리지 않는다(작업이 넣은 것이 더 새것일 수 있다).
const COPY_WRITE_SQL: &str = "ins as (insert into message_search (message_id, body, search) \
       select id, body, search from b where deleted_at is null and kind not in ('progress', 'wake') \
       on conflict (message_id) do nothing returning 1), \
     z as (select channel_id, seq from b order by channel_id desc, seq desc limit 1) \
     update message_search_copy c set \
       last_channel_id = coalesce((select channel_id from z), c.last_channel_id), \
       last_seq = coalesce((select seq from z), c.last_seq), \
       scanned = c.scanned + (select count(*) from b), \
       copied = c.copied + (select count(*) from ins), \
       finished_at = case when (select count(*) from b) < $3::bigint then now() end \
     returning c.scanned, c.copied";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Copied {
    /// 지금까지 본 글 수(지운 글·진행 줄까지).
    pub scanned: i64,
    /// 그중 사본을 새로 넣은 수.
    pub copied: i64,
}

/// 묶음 하나를 복사하고 커밋한다. 진행 위치가 같은 트랜잭션에 있어 어디서 죽어도 이어 간다. 다 끝났으면 `None`.
pub async fn copy_batch(pool: &PgPool, size: i64) -> Result<Option<Copied>, sqlx::Error> {
    let mut tx = begin(pool).await?;
    // 묶음 크기를 모르는 공용 계획으로 바뀌면 표를 통째로 훑을 수 있다.
    sqlx::query("select set_config('plan_cache_mode', 'force_custom_plan', true)")
        .execute(&mut *tx)
        .await?;
    // 작업과 겹치지 않게 기다린다 — 지워진 글을 되살리지 않는다(잠금 뒤의 문장이 최신 상태를 읽는다).
    sqlx::query("select pg_advisory_xact_lock($1, $2)")
        .bind(LOCK_CLASS)
        .bind(LOCK_KEY)
        .execute(&mut *tx)
        .await?;
    sqlx::query(COPY_START_SQL).execute(&mut *tx).await?;
    let at: Option<(String, i64)> = sqlx::query_as(COPY_AT_SQL).fetch_optional(&mut *tx).await?;
    let Some((channel, seq)) = at else {
        tx.rollback().await?; // `step` 의 `Idle` 과 같은 이유
        return Ok(None);
    };
    let sql = format!("with b as materialized ({COPY_READ_SQL}), {COPY_WRITE_SQL}");
    let (scanned, copied): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(channel)
        .bind(seq)
        .bind(size)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(Copied { scanned, copied }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Copy,
    Drain,
    Status,
    /// 옛 검색과 새 검색의 결과를 견준다([`crate::core::search_table::compare`]).
    Compare,
    /// 원본과 검색 표를 대조한다([`crate::core::search_table::check`]).
    Check,
}

impl Tool {
    /// 이 도구가 붙는 DB 주소의 환경 변수. 견주기와 대조는 검색과 같은 **읽기 역할**로 돈다 — 권한이 모자라면 여기서 드러난다.
    pub fn url_env(self) -> &'static str {
        match self {
            Tool::Compare | Tool::Check => "DATABASE_URL",
            Tool::Copy | Tool::Drain | Tool::Status => "DATABASE_WRITE_URL",
        }
    }
}

/// `Ok(None)` 이면 도구를 돌리지 않는다. 모르는 값은 거절한다(오타로 서버가 뜨지 않게).
pub fn tool(v: Option<&str>) -> Result<Option<Tool>, String> {
    match v.map(str::trim) {
        None | Some("") => Ok(None),
        Some("copy") => Ok(Some(Tool::Copy)),
        Some("drain") => Ok(Some(Tool::Drain)),
        Some("status") => Ok(Some(Tool::Status)),
        Some("compare") => Ok(Some(Tool::Compare)),
        Some("check") => Ok(Some(Tool::Check)),
        Some(_) => Err(format!(
            "{TOOL_ENV} must be copy, drain, status, compare or check"
        )),
    }
}

/// 숫자 설정 하나 — 없으면 기본값, 범위를 벗어나거나 숫자가 아니면 거절한다.
fn setting(name: &str, v: Option<&str>, default: i64, max: i64) -> Result<i64, String> {
    match v.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(v) => v
            .parse()
            .ok()
            .filter(|n| (1..=max).contains(n))
            .ok_or_else(|| format!("{name} must be a number from 1 to {max}")),
    }
}

/// 손 도구를 끝까지 돌린다. 진행은 표준 오류에 수만 적는다.
pub async fn run_tool(
    tool: Tool,
    url: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let batch = setting(COPY_BATCH_ENV, env(COPY_BATCH_ENV).as_deref(), 50, 10_000)?;
    let pause = setting(COPY_PAUSE_ENV, env(COPY_PAUSE_ENV).as_deref(), 200, 60_000)?;
    let pause = Duration::from_millis(pause.unsigned_abs());
    let failed = |e: sqlx::Error| format!("message search tool: {}", crate::db_trace::kind(&e));
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await
        .map_err(failed)?;
    match tool {
        Tool::Compare => {
            use crate::core::search_table::{COMPARE_CASES, COMPARE_ENV, compare_tool};
            let cases = setting(
                COMPARE_ENV,
                env(COMPARE_ENV).as_deref(),
                COMPARE_CASES,
                10_000,
            )?;
            return compare_tool(&pool, cases.unsigned_abs() as usize, pause).await;
        }
        Tool::Check => return crate::core::search_table::check_tool(&pool).await,
        Tool::Copy | Tool::Drain | Tool::Status => {}
    }
    let missing = crate::write::missing_in(&pool, &[PRIVILEGES, COPY_PRIVILEGES].concat(), &[])
        .await
        .map_err(failed)?;
    if !missing.is_empty() {
        return Err(format!(
            "message search tool: missing privileges {missing:?}"
        ));
    }
    match tool {
        Tool::Copy => {
            let mut started = Instant::now();
            while let Some(c) = copy_batch(&pool, batch).await.map_err(failed)? {
                let took = started.elapsed();
                eprintln!(
                    "message search copy: scanned={} copied={} ms={}",
                    c.scanned,
                    c.copied,
                    took.as_millis()
                );
                // 걸린 만큼은 쉰다 — 디스크가 느려지면 복사도 함께 느려진다.
                tokio::time::sleep(took.max(pause)).await;
                started = Instant::now();
            }
            eprintln!("message search copy: finished");
        }
        Tool::Drain => loop {
            let n = sweep(&pool, ITEM_PAUSE, Duration::from_secs(30))
                .await
                .map_err(failed)?;
            let (waiting, skipped, _) = backlog(&pool).await.map_err(failed)?;
            eprintln!("message search drain: done={n} waiting={waiting} skipped={skipped}");
            if waiting == 0 {
                break;
            }
            // 남은 줄은 다시 시도할 때를 기다리거나, 다른 쪽이 잠금을 쥐고 있다.
            tokio::time::sleep(Duration::from_secs(5)).await;
        },
        Tool::Status => {
            let copy: Option<(i64, i64, bool)> = sqlx::query_as(
                "select scanned, copied, finished_at is not null from message_search_copy",
            )
            .fetch_optional(&pool)
            .await
            .map_err(failed)?;
            match copy {
                Some((scanned, copied, finished)) => eprintln!(
                    "message search copy: scanned={scanned} copied={copied} finished={finished}"
                ),
                None => eprintln!("message search copy: not started"),
            }
            let (waiting, skipped, oldest) = backlog(&pool).await.map_err(failed)?;
            eprintln!("message search queue: waiting={waiting} oldest={oldest}s skipped={skipped}");
        }
        Tool::Compare | Tool::Check => unreachable!("returned above"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_is_opt_in() {
        for v in [None, Some(""), Some("1"), Some("off")] {
            assert!(!worker_enabled(v, false), "{v:?}");
        }
        assert!(worker_enabled(Some("on"), false));
        // 새 DB — 값이 없으면 켜지고, 끈다고 적으면 꺼진다.
        assert!(worker_enabled(None, true) && worker_enabled(Some(""), true));
        assert!(!worker_enabled(Some("off"), true));
    }

    #[test]
    fn tool_rejects_unknown_words() {
        assert_eq!(tool(None), Ok(None));
        assert_eq!(tool(Some("copy")), Ok(Some(Tool::Copy)));
        assert_eq!(tool(Some("drain")), Ok(Some(Tool::Drain)));
        assert_eq!(tool(Some("status")), Ok(Some(Tool::Status)));
        assert_eq!(tool(Some("compare")), Ok(Some(Tool::Compare)));
        assert_eq!(tool(Some("check")), Ok(Some(Tool::Check)));
        assert_eq!(Tool::Compare.url_env(), "DATABASE_URL");
        assert_eq!(Tool::Copy.url_env(), "DATABASE_WRITE_URL");
        assert!(tool(Some("cpoy")).is_err());
        assert_eq!(setting("X", None, 200, 10), Ok(200));
        assert_eq!(setting("X", Some("5"), 200, 10), Ok(5));
        for bad in ["0", "-1", "11", "x"] {
            assert!(setting("X", Some(bad), 200, 10).is_err(), "{bad}");
        }
    }

    /// 연결·권한·자원 문제로 모든 글을 건너뛰면 안 된다.
    #[test]
    fn only_message_errors_count() {
        for code in [
            "08006", "40P01", "42501", "42P01", "53100", "55P03", "57P01", "58030",
        ] {
            assert!(!blames_message(code), "{code}");
        }
        for code in ["54000", "57014", "22021", "P0001", "XX000"] {
            assert!(blames_message(code), "{code}");
        }
    }
}
