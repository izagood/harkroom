//! 마이그레이션 실행기(S5.4 M1) — TS `packages/server/src/db/migrate.ts` 를 옮긴 것. **기본 꺼짐**:
//! `HARKROOM_RUST_MIGRATE=1` 이고 `DATABASE_MIGRATE_URL`(DDL 을 돌릴 수 있는 역할)이 있을 때만 기동 때 돈다.
//! 켜면 스키마 대조(`schema.rs`)보다 먼저 돈다. `HARKROOM_RUST_MIGRATE=only` 면 마이그레이션만 돌리고 서버로 뜨지 않고
//! 끝난다(성공 0 · 실패 1 · 직전 시도가 끊긴 파일이라 멈춤 3 · SIGTERM 143 — 배포의 마이그레이션 Job 용, [`only`]).
//!
//! - 잠금: 세션 수준 advisory 잠금 키 [`MIGRATION_LOCK_KEY`] 를 `pg_try_advisory_lock` 으로 [`LOCK_RETRY`] 마다 두드린다
//!   (막혀 기다리면 스냅숏을 쥔 채 서서 상대의 `create index concurrently` 와 서로 기다린다).
//! - 표: `schema_migrations (name text primary key)` — 파일 이름만 적는다. 시도마다 `schema_migration_run`(243)에 한 줄.
//! - 순서: 파일 이름 오름차순. 이미 적힌 이름은 건너뛴다.
//! - 트랜잭션 파일은 `begin` · 본문 · 기록 · `commit`. [`NO_TRANSACTION_MARK`] 가 있는 파일은 문장을 하나씩 트랜잭션 밖에서
//!   보내고 끝에 기록한다(원자성 없음).
//! - 시간 한도(모든 파일, no-transaction 포함): `lock_timeout` 5s · `statement_timeout` 5분 · `idle_in_transaction_session_timeout`
//!   1분([`RunOptions::default`]). 더 오래 걸리는 파일은 머리줄 `-- migrate: statement-timeout=30m`([`STATEMENT_TIMEOUT_MARK`])으로
//!   늘린다 — 그 줄은 사람이 같은 크기 DB 에서 잰 시간을 보고 정한다는 뜻이다(CI `migration-risk` 가 그 줄을 짚는다).
//! - 진행: 파일마다 `start`·`done <경과>` 줄. 파일이 도는 동안 **감시 연결**(두 번째 연결)이 [`MONITOR_EVERY`] 마다 그 pid 의
//!   `pg_stat_activity`(state·wait_event·질의 앞부분)와 `pg_blocking_pids` 를 찍는다 — 「잠금 대기 / 얻고 도는 중 / 누가 막음」을 가른다.
//!   돌고 있는 연결의 `application_name` 은 `harkroom-migrate:<파일>` 이다.
//! - 잠금 실패(55P03)는 트랜잭션 파일만 [`LOCK_RETRY_BACKOFF`] 간격으로 다시 시도한다. no-transaction 파일은 다시 시도하지 않는다
//!   (`create index concurrently if not exists` 가 실패하며 남긴 INVALID 인덱스를 다시 시도가 「있음」으로 건너뛴다).
//! - 끊긴 시도: 직전 시도가 `canceled`(57014)·`terminated`(연결이 끊겨 `running` 으로 남음)인 파일은 스스로 다시 돌리지 않고
//!   [`MigrateError::Interrupted`](exit 3)로 멈춘다. 다시 돌리려면 `HARKROOM_MIGRATE_RETRY=<파일 이름>`.
//! - SIGTERM 을 받으면 감시 연결로 `pg_cancel_backend` 를 불러 도는 질의를 끊고 끝난다 — 프로세스가 죽어도 PG 세션이 남아
//!   잠금을 쥐는 일을 막는다.
use regex::Regex;
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, Connection, PgConnection};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

include!(concat!(env!("OUT_DIR"), "/migrations_sql.rs"));

/// TS `MIGRATION_LOCK_KEY` — 'mrmr'.
pub const MIGRATION_LOCK_KEY: i64 = 0x6d72_6d72;
/// TS `MIGRATION_LOCK_TIMEOUT`.
pub const MIGRATION_LOCK_TIMEOUT: &str = "5s";
/// TS `LOCK_RETRY_MS`.
pub const LOCK_RETRY: Duration = Duration::from_millis(250);
/// TS `LOCK_WAIT_LOG_MS`.
pub const LOCK_WAIT_LOG: Duration = Duration::from_secs(30);
/// 파일이 도는 동안 감시 연결이 상태를 찍는 간격.
pub const MONITOR_EVERY: Duration = Duration::from_secs(30);
/// 모든 파일의 기본 `statement_timeout` — 머리줄 [`STATEMENT_TIMEOUT_MARK`] 로만 늘린다.
pub const DEFAULT_STATEMENT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// 모든 파일의 `idle_in_transaction_session_timeout`.
pub const IDLE_IN_TRANSACTION_TIMEOUT: Duration = Duration::from_secs(60);
/// 잠금 실패(55P03) 뒤 다시 시도하기 전 쉬는 간격 — 세 번까지.
pub const LOCK_RETRY_BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
/// 끊긴 파일을 다시 돌리게 하는 env — 값은 파일 이름 하나.
pub const RETRY_ENV: &str = "HARKROOM_MIGRATE_RETRY";
/// [`MigrateError::Interrupted`] 의 종료 코드(배포 Job 이 이 코드면 다시 시도하지 않게 한다).
pub const EXIT_INTERRUPTED: i32 = 3;
/// SIGTERM 으로 멈췄을 때의 종료 코드.
pub const EXIT_SIGTERM: i32 = 143;

/// 시도 기록 표 — 243 파일과 같은 문장이다(시험이 대조한다). 실행기가 파일을 돌리기 전에 만든다.
pub const RUN_TABLE_DDL: &str = "create table if not exists schema_migration_run (
  id bigserial primary key,
  name text not null,
  started_at timestamptz not null default clock_timestamp(),
  ended_at timestamptz,
  outcome text not null default 'running'
    check (outcome in ('running', 'applied', 'failed', 'lock_timeout', 'canceled', 'terminated')),
  sqlstate text,
  error text,
  pid integer not null default pg_backend_pid()
);
create index if not exists schema_migration_run_name_idx on schema_migration_run (name, id desc);";

/// 파일의 `statement_timeout` 을 늘리는 머리줄 — `-- migrate: statement-timeout=30m`(단위 ms·s·m·min·h).
pub static STATEMENT_TIMEOUT_MARK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^\s*--\s*migrate:\s*statement-timeout\s*=\s*(\S+)\s*$").unwrap()
});

/// TS `runMigrationsWhenReachable` 의 기본 시한.
pub const REACHABLE_DEADLINE: Duration = Duration::from_secs(5 * 60);

/// TS `NO_TRANSACTION_MARK` (`/^\s*--\s*migrate:\s*no-transaction\s*$/im`).
pub static NO_TRANSACTION_MARK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^\s*--\s*migrate:\s*no-transaction\s*$").unwrap());

/// 실행기를 켜는 스위치 — `HARKROOM_RUST_MIGRATE=1`(돌리고 서버로 뜸) 또는 `only`(돌리고 끝남)만 켠다
/// (`true`·`0` 따위는 끈 것으로 본다).
pub fn enabled(v: Option<&str>) -> bool {
    v == Some("1") || only(v)
}

/// 마이그레이션만 돌리고 프로세스를 끝내는 모드 — `HARKROOM_RUST_MIGRATE=only`. 서버 기동에 드는
/// `DATABASE_URL`·`UPSTREAM_URL` 은 보지 않는다(`main.rs`).
pub fn only(v: Option<&str>) -> bool {
    v == Some("only")
}

/// 기동 설정. `Ok(None)` 이면 돌리지 않는다(기본). 켰는데 URL 이 없으면 `Err` — 기동을 멈춘다.
pub fn config(get: impl Fn(&str) -> Option<String>) -> Result<Option<String>, String> {
    if !enabled(get("HARKROOM_RUST_MIGRATE").as_deref()) {
        return Ok(None);
    }
    match get("DATABASE_MIGRATE_URL").filter(|u| !u.trim().is_empty()) {
        Some(u) => Ok(Some(u)),
        None => Err(
            "HARKROOM_RUST_MIGRATE is on but DATABASE_MIGRATE_URL is not set (needs a DDL-capable role)"
                .into(),
        ),
    }
}

/// TS `splitStatements` — 주석 줄은 버리고, 줄 끝 `;` 에서 끊는다.
pub fn split_statements(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in sql.split('\n') {
        if line.trim_start().starts_with("--") {
            continue;
        }
        cur.push(line);
        if line.trim_end().ends_with(';') {
            let stmt = cur.join("\n").trim().to_string();
            if stmt != ";" {
                out.push(stmt);
            }
            cur.clear();
        }
    }
    let rest = cur.join("\n").trim().to_string();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// 실행기가 멈춘 까닭. [`MigrateError::exit_code`] 가 `only` 모드의 종료 코드다.
#[derive(Debug)]
pub enum MigrateError {
    Db(sqlx::Error),
    /// 직전 시도가 끊긴(`canceled`·`terminated`) 파일 — 스스로 다시 돌리지 않는다.
    Interrupted {
        name: String,
        outcome: String,
    },
    /// 머리줄이 틀렸다(파일을 돌리지 않았다).
    BadHeader {
        name: String,
        reason: String,
    },
    /// SIGTERM 을 받아 멈췄다.
    Stopped,
}

impl MigrateError {
    pub fn exit_code(&self) -> i32 {
        match self {
            MigrateError::Interrupted { .. } => EXIT_INTERRUPTED,
            MigrateError::Stopped => EXIT_SIGTERM,
            _ => 1,
        }
    }
    /// DB 오류면 그 SQLSTATE.
    pub fn sqlstate(&self) -> Option<String> {
        match self {
            MigrateError::Db(e) => e
                .as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.into_owned()),
            _ => None,
        }
    }
}

impl std::fmt::Display for MigrateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MigrateError::Db(e) => write!(f, "{e}"),
            MigrateError::Interrupted { name, outcome } => write!(
                f,
                "{name}: the previous attempt was {outcome} — not retrying on its own. \
                 Check what stopped it (pg_stat_activity, logs), then rerun with {RETRY_ENV}={name}"
            ),
            MigrateError::BadHeader { name, reason } => write!(f, "{name}: {reason}"),
            MigrateError::Stopped => write!(f, "stopped by SIGTERM"),
        }
    }
}

impl From<sqlx::Error> for MigrateError {
    fn from(e: sqlx::Error) -> Self {
        MigrateError::Db(e)
    }
}

/// 실행기 설정 — 기본값은 [`RunOptions::default`]. 시험은 짧은 값을 넣는다.
#[derive(Clone)]
pub struct RunOptions {
    /// advisory 잠금을 기다리는 동안 로그 간격.
    pub lock_wait_log: Duration,
    /// 감시 연결의 접속 정보 — 없으면 감시·취소를 하지 않는다.
    pub monitor: Option<PgConnectOptions>,
    pub monitor_every: Duration,
    pub lock_timeout: Duration,
    pub statement_timeout: Duration,
    pub idle_in_transaction_timeout: Duration,
    /// 잠금 실패(55P03) 뒤 다시 시도할 간격 — 길이가 다시 시도 횟수다.
    pub lock_retry_backoff: Vec<Duration>,
    /// `HARKROOM_MIGRATE_RETRY` — 끊긴 파일 하나를 다시 돌리게 한다.
    pub retry_file: Option<String>,
    /// 깨우면 감시 연결이 도는 질의를 `pg_cancel_backend` 로 끊는다(SIGTERM).
    pub cancel: Arc<Notify>,
    /// 켜지면 다음 파일로 넘어가지 않고 [`MigrateError::Stopped`] 로 끝난다(SIGTERM).
    pub stopping: Arc<AtomicBool>,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            lock_wait_log: LOCK_WAIT_LOG,
            monitor: None,
            monitor_every: MONITOR_EVERY,
            lock_timeout: Duration::from_secs(5),
            statement_timeout: DEFAULT_STATEMENT_TIMEOUT,
            idle_in_transaction_timeout: IDLE_IN_TRANSACTION_TIMEOUT,
            lock_retry_backoff: LOCK_RETRY_BACKOFF.to_vec(),
            retry_file: None,
            cancel: Arc::new(Notify::new()),
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// 머리줄 `-- migrate: statement-timeout=…` 의 값. 없으면 `Ok(None)`. `0`·단위 없는 값·모르는 단위는 거절한다.
pub fn statement_timeout_header(sql: &str) -> Result<Option<Duration>, String> {
    let Some(c) = STATEMENT_TIMEOUT_MARK.captures(sql) else {
        return Ok(None);
    };
    let v = c[1].to_ascii_lowercase();
    let split = v.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: u64 = num
        .parse()
        .map_err(|_| format!("bad statement-timeout header value {:?}", &c[1]))?;
    let d = match unit {
        "ms" => Duration::from_millis(n),
        "s" => Duration::from_secs(n),
        "m" | "min" => Duration::from_secs(n * 60),
        "h" => Duration::from_secs(n * 3600),
        _ => {
            return Err(format!(
                "bad statement-timeout header unit {:?} (ms, s, m, min, h)",
                &c[1]
            ));
        }
    };
    if d.is_zero() {
        return Err("statement-timeout header must be greater than 0".into());
    }
    Ok(Some(d))
}

/// 감시 연결이 읽는 한 줄 — state · wait_event_type · wait_event · 질의 앞부분 · 막는 pid.
type ProbeRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Vec<i32>,
);

/// 지금 도는 파일 — 감시 연결이 읽는다.
type Current = Mutex<Option<(String, Instant)>>;

/// TS `runMigrations` — `conn` 은 이 실행에만 쓰는 연결이다(잠금은 세션 수준). 기본 설정으로 돈다.
pub async fn run(
    conn: &mut PgConnection,
    files: &[(&str, &str)],
    lock_wait_log: Duration,
    log: &(dyn Fn(&str) + Sync),
) -> Result<Vec<String>, MigrateError> {
    let opts = RunOptions {
        lock_wait_log,
        ..RunOptions::default()
    };
    run_with(conn, files, &opts, log).await
}

/// [`run`] 에 설정을 준다.
pub async fn run_with(
    conn: &mut PgConnection,
    files: &[(&str, &str)],
    opts: &RunOptions,
    log: &(dyn Fn(&str) + Sync),
) -> Result<Vec<String>, MigrateError> {
    let pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await?;
    let current: Current = Mutex::new(None);
    let mon = match &opts.monitor {
        Some(o) => match o
            .clone()
            .application_name("harkroom-migrate-monitor")
            .connect()
            .await
        {
            Ok(c) => Some(c),
            Err(e) => {
                log(&format!(
                    "migrations: monitor connection failed, running without progress probes or cancel ({e})"
                ));
                None
            }
        },
        None => None,
    };
    let res = {
        let work = run_locked(conn, files, opts, &current, log);
        tokio::pin!(work);
        match mon {
            Some(mc) => {
                let probe = monitor(mc, pid, &current, opts, log);
                tokio::pin!(probe);
                tokio::select! {
                    r = &mut work => r,
                    () = &mut probe => work.await,
                }
            }
            None => work.await,
        }
    };
    // 잠금 해제·설정 되돌리기 실패로 원래 에러를 덮지 않는다.
    let _ = sqlx::query("select pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut *conn)
        .await;
    let _ = sqlx::raw_sql(
        "reset statement_timeout; reset lock_timeout; reset idle_in_transaction_session_timeout; reset application_name",
    )
    .execute(&mut *conn)
    .await;
    res
}

/// 감시 연결 — 파일이 도는 동안 `every` 마다 그 pid 의 상태를 찍고, `cancel` 이 오면 도는 질의를 끊는다.
/// 감시 연결이 깨지면 그냥 끝난다(마이그레이션은 계속 돈다).
async fn monitor(
    mut mc: PgConnection,
    pid: i32,
    current: &Current,
    opts: &RunOptions,
    log: &(dyn Fn(&str) + Sync),
) {
    let _ = sqlx::raw_sql("set statement_timeout = '5s'")
        .execute(&mut mc)
        .await;
    loop {
        tokio::select! {
            () = tokio::time::sleep(opts.monitor_every) => {
                let Some((name, since)) = current.lock().unwrap().clone() else { continue };
                let row: Result<Option<ProbeRow>, _> =
                    sqlx::query_as(
                        "select state, wait_event_type, wait_event, left(regexp_replace(query, '\\s+', ' ', 'g'), 80), \
                         pg_blocking_pids(pid) from pg_stat_activity where pid = $1",
                    )
                    .bind(pid)
                    .fetch_optional(&mut mc)
                    .await;
                match row {
                    Ok(Some((state, wt, we, q, blocked_by))) => log(&format!(
                        "migrations: {name} running {}s — pid={pid} state={} wait={} blocked_by={blocked_by:?} query={:?}",
                        since.elapsed().as_secs(),
                        state.unwrap_or_default(),
                        match (wt, we) {
                            (Some(t), Some(e)) => format!("{t}:{e}"),
                            _ => "-".into(),
                        },
                        q.unwrap_or_default(),
                    )),
                    Ok(None) => log(&format!("migrations: {name} running {}s — pid={pid} not in pg_stat_activity", since.elapsed().as_secs())),
                    Err(e) => {
                        log(&format!("migrations: monitor probe failed, stopping probes ({e})"));
                        return;
                    }
                }
            }
            () = opts.cancel.notified() => {
                log(&format!("migrations: cancelling the running statement (pid={pid})"));
                if let Err(e) = sqlx::query("select pg_cancel_backend($1)").bind(pid).execute(&mut mc).await {
                    log(&format!("migrations: pg_cancel_backend failed ({e})"));
                }
            }
        }
    }
}

fn ms(d: Duration) -> String {
    d.as_millis().to_string()
}

async fn run_locked(
    conn: &mut PgConnection,
    files: &[(&str, &str)],
    opts: &RunOptions,
    current: &Current,
    log: &(dyn Fn(&str) + Sync),
) -> Result<Vec<String>, MigrateError> {
    let started = Instant::now();
    let mut next_log = opts.lock_wait_log;
    while !sqlx::query_scalar::<_, bool>("select pg_try_advisory_lock($1) as ok")
        .bind(MIGRATION_LOCK_KEY)
        .fetch_one(&mut *conn)
        .await?
    {
        if opts.stopping.load(Ordering::SeqCst) {
            return Err(MigrateError::Stopped);
        }
        if started.elapsed() >= next_log {
            log(&format!(
                "migrations: waiting for the migration lock held by another instance ({}s)",
                started.elapsed().as_secs()
            ));
            next_log += opts.lock_wait_log;
        }
        tokio::time::sleep(LOCK_RETRY).await;
    }
    sqlx::raw_sql("create table if not exists schema_migrations (name text primary key)")
        .execute(&mut *conn)
        .await?;
    sqlx::raw_sql(RUN_TABLE_DDL).execute(&mut *conn).await?;
    let mut sorted: Vec<&(&str, &str)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut applied_now = Vec::new();
    for (name, sql) in sorted {
        let done = sqlx::query("select 1 from schema_migrations where name = $1")
            .bind(*name)
            .fetch_optional(&mut *conn)
            .await?;
        if done.is_some() {
            continue;
        }
        if opts.stopping.load(Ordering::SeqCst) {
            return Err(MigrateError::Stopped);
        }
        check_previous_attempt(conn, name, opts, log).await?;
        let statement_timeout = statement_timeout_header(sql)
            .map_err(|reason| MigrateError::BadHeader {
                name: name.to_string(),
                reason,
            })?
            .unwrap_or(opts.statement_timeout);
        // 세션 수준 — 트랜잭션 밖에서 건다(롤백에 같이 풀리지 않게). no-transaction 파일에도 걸린다.
        sqlx::query(
            "select set_config('lock_timeout', $1, false), set_config('statement_timeout', $2, false), \
             set_config('idle_in_transaction_session_timeout', $3, false), \
             set_config('application_name', $4, false)",
        )
        .bind(ms(opts.lock_timeout))
        .bind(ms(statement_timeout))
        .bind(ms(opts.idle_in_transaction_timeout))
        .bind(format!("harkroom-migrate:{name}"))
        .execute(&mut *conn)
        .await?;
        let no_tx = NO_TRANSACTION_MARK.is_match(sql);
        let mut attempt = 0usize;
        loop {
            let t0 = Instant::now();
            log(&format!(
                "migrations: start {name} (statement_timeout={}ms{})",
                statement_timeout.as_millis(),
                if no_tx { ", no-transaction" } else { "" }
            ));
            let run_id: i64 = sqlx::query_scalar(
                "insert into schema_migration_run (name) values ($1) returning id",
            )
            .bind(*name)
            .fetch_one(&mut *conn)
            .await?;
            *current.lock().unwrap() = Some((name.to_string(), t0));
            let res = apply_one(conn, name, sql, no_tx).await;
            *current.lock().unwrap() = None;
            let secs = t0.elapsed().as_secs_f64();
            match res {
                Ok(()) => {
                    finish(conn, run_id, "applied", None).await;
                    log(&format!("migrations: done {name} {secs:.1}s"));
                    break;
                }
                Err(e) => {
                    let code = e
                        .as_database_error()
                        .and_then(|d| d.code())
                        .map(|c| c.into_owned());
                    let outcome = match code.as_deref() {
                        Some("55P03") => "lock_timeout",
                        Some("57014") => "canceled",
                        _ => "failed",
                    };
                    finish(
                        conn,
                        run_id,
                        outcome,
                        Some((code.as_deref(), &e.to_string())),
                    )
                    .await;
                    log(&format!(
                        "migrations: {outcome} {name} after {secs:.1}s ({}: {e})",
                        code.as_deref().unwrap_or("-")
                    ));
                    if outcome == "lock_timeout"
                        && !no_tx
                        && attempt < opts.lock_retry_backoff.len()
                        && !opts.stopping.load(Ordering::SeqCst)
                    {
                        let wait = opts.lock_retry_backoff[attempt];
                        attempt += 1;
                        log(&format!(
                            "migrations: retrying {name} in {}ms (lock retry {attempt}/{})",
                            wait.as_millis(),
                            opts.lock_retry_backoff.len()
                        ));
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    if opts.stopping.load(Ordering::SeqCst) {
                        return Err(MigrateError::Stopped);
                    }
                    return Err(MigrateError::Db(e));
                }
            }
        }
        applied_now.push(name.to_string());
    }
    Ok(applied_now)
}

/// 직전 시도가 끊겼으면(`canceled`·`terminated`, 또는 끝을 못 적고 `running` 으로 남음) 멈춘다 — `retry_file` 이 이 파일이면 지나간다.
/// advisory 잠금을 쥔 뒤라 `running` 줄은 살아 있는 시도일 수 없다(세션 잠금은 세션이 끝나야 풀린다) → `terminated` 로 고친다.
async fn check_previous_attempt(
    conn: &mut PgConnection,
    name: &str,
    opts: &RunOptions,
    log: &(dyn Fn(&str) + Sync),
) -> Result<(), MigrateError> {
    let last: Option<(i64, String)> = sqlx::query_as(
        "select id, outcome from schema_migration_run where name = $1 order by id desc limit 1",
    )
    .bind(name)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((id, mut outcome)) = last else {
        return Ok(());
    };
    if outcome == "running" {
        sqlx::query(
            "update schema_migration_run set outcome = 'terminated', ended_at = clock_timestamp(), \
             error = 'left running — the connection ended before the outcome was written' where id = $1",
        )
        .bind(id)
        .execute(&mut *conn)
        .await?;
        outcome = "terminated".into();
    }
    if outcome != "canceled" && outcome != "terminated" {
        return Ok(());
    }
    if opts.retry_file.as_deref() == Some(name) {
        log(&format!(
            "migrations: {name} was {outcome} last time — retrying because {RETRY_ENV}={name}"
        ));
        return Ok(());
    }
    Err(MigrateError::Interrupted {
        name: name.to_string(),
        outcome,
    })
}

async fn apply_one(
    conn: &mut PgConnection,
    name: &str,
    sql: &str,
    no_tx: bool,
) -> Result<(), sqlx::Error> {
    if no_tx {
        for stmt in split_statements(sql) {
            sqlx::raw_sql(sqlx::AssertSqlSafe(stmt))
                .execute(&mut *conn)
                .await?;
        }
        record(conn, name).await
    } else {
        let mut tx = conn.begin().await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
            .execute(&mut *tx)
            .await?;
        record(&mut tx, name).await?;
        tx.commit().await // 실패하면 tx 가 떨어지며 rollback 한다.
    }
}

/// 시도 줄을 결과로 고친다. 연결이 끊겼으면 못 적는다 — 그 줄은 `running` 으로 남고 다음 실행이 `terminated` 로 고친다.
async fn finish(
    conn: &mut PgConnection,
    id: i64,
    outcome: &str,
    err: Option<(Option<&str>, &str)>,
) {
    let _ = sqlx::query(
        "update schema_migration_run set outcome = $2, ended_at = clock_timestamp(), sqlstate = $3, error = $4 where id = $1",
    )
    .bind(id)
    .bind(outcome)
    .bind(err.and_then(|e| e.0))
    .bind(err.map(|e| e.1))
    .execute(conn)
    .await;
}

async fn record(conn: &mut PgConnection, name: &str) -> Result<(), sqlx::Error> {
    sqlx::query("insert into schema_migrations (name) values ($1)")
        .bind(name)
        .execute(conn)
        .await
        .map(|_| ())
}

/// [`run_when_reachable`] 의 실패 — `exit_code` 로 끝낸다.
#[derive(Debug)]
pub struct Failure {
    pub message: String,
    pub exit_code: i32,
}

/// TS `runMigrationsWhenReachable` — DB 에 아직 닿지 못하면(연결 실패) 시한까지 기다린다. 닿은 뒤의 실패는 그대로 낸다.
/// SIGTERM 을 받으면 도는 질의를 끊고 [`EXIT_SIGTERM`] 으로 끝난다. env [`RETRY_ENV`] 를 읽는다.
pub async fn run_when_reachable(url: &str, deadline: Duration) -> Result<Vec<String>, Failure> {
    let fail = |message: String, exit_code: i32| Failure { message, exit_code };
    let base = PgConnectOptions::from_str(url)
        .map_err(|e| fail(format!("migrations: bad DATABASE_MIGRATE_URL: {e}"), 1))?;
    let started = Instant::now();
    let mut conn = loop {
        match base
            .clone()
            .application_name("harkroom-migrate")
            .connect()
            .await
        {
            Ok(c) => break c,
            Err(e) if started.elapsed() < deadline => {
                eprintln!("migrations: database unreachable, retrying ({e})");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => return Err(fail(format!("migrations: database unreachable: {e}"), 1)),
        }
    };
    let opts = RunOptions {
        monitor: Some(base),
        retry_file: std::env::var(RETRY_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty()),
        ..RunOptions::default()
    };
    let sig = {
        let cancel = opts.cancel.clone();
        let stopping = opts.stopping.clone();
        tokio::spawn(async move {
            #[cfg(unix)]
            {
                let Ok(mut term) =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                else {
                    return;
                };
                if term.recv().await.is_some() {
                    eprintln!("migrations: SIGTERM — cancelling and stopping");
                    stopping.store(true, Ordering::SeqCst);
                    cancel.notify_one();
                }
            }
            #[cfg(not(unix))]
            {
                let _ = (cancel, stopping);
            }
        })
    };
    let res = run_with(&mut conn, MIGRATION_FILES, &opts, &|m| eprintln!("{m}"))
        .await
        .map_err(|e| fail(format!("migrations: {e}"), e.exit_code()));
    sig.abort();
    let _ = conn.close().await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_default_off() {
        assert_eq!(config(|_| None), Ok(None));
        // URL 만 있어도 스위치가 없으면 돌지 않는다.
        assert_eq!(
            config(|k| (k == "DATABASE_MIGRATE_URL").then(|| "postgres://db.example.com/x".into())),
            Ok(None)
        );
        assert!(!enabled(Some("true")));
        assert!(!enabled(Some("0")));
    }

    #[test]
    fn switch_on_without_url_fails_fast() {
        let r = config(|k| (k == "HARKROOM_RUST_MIGRATE").then(|| "1".into()));
        assert!(r.unwrap_err().contains("DATABASE_MIGRATE_URL"));
        let u = "postgres://migrator@db.example.com/harkroom";
        let r = config(|k| match k {
            "HARKROOM_RUST_MIGRATE" => Some("1".into()),
            "DATABASE_MIGRATE_URL" => Some(u.into()),
            _ => None,
        });
        assert_eq!(r, Ok(Some(u.into())));
    }

    #[test]
    fn only_mode_also_needs_url() {
        assert!(only(Some("only")));
        assert!(enabled(Some("only")));
        assert!(!only(Some("1")));
        assert!(!only(None));
        assert!(!only(Some("ONLY")));
        let r = config(|k| (k == "HARKROOM_RUST_MIGRATE").then(|| "only".into()));
        assert!(r.unwrap_err().contains("DATABASE_MIGRATE_URL"));
        let u = "postgres://migrator@db.example.com/harkroom";
        let r = config(|k| match k {
            "HARKROOM_RUST_MIGRATE" => Some("only".into()),
            "DATABASE_MIGRATE_URL" => Some(u.into()),
            _ => None,
        });
        assert_eq!(r, Ok(Some(u.into())));
    }

    #[test]
    fn same_constants_as_ts() {
        assert_eq!(MIGRATION_LOCK_KEY, 1_836_215_666);
        assert_eq!(&MIGRATION_LOCK_KEY.to_be_bytes()[4..], b"mrmr");
        assert_eq!(MIGRATION_LOCK_TIMEOUT, "5s");
    }

    #[test]
    fn embedded_files_match_known_names() {
        let names: Vec<&str> = MIGRATION_FILES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, crate::schema::KNOWN_MIGRATIONS);
        assert!(MIGRATION_FILES.iter().all(|(_, s)| !s.trim().is_empty()));
    }

    #[test]
    fn statement_timeout_header_values() {
        let h = |s: &str| statement_timeout_header(s);
        assert_eq!(h("select 1;"), Ok(None));
        assert_eq!(
            h("-- migrate: statement-timeout=30m\nselect 1;"),
            Ok(Some(Duration::from_secs(1800)))
        );
        assert_eq!(
            h("  --  Migrate: statement-timeout = 90s \n"),
            Ok(Some(Duration::from_secs(90)))
        );
        assert_eq!(
            h("-- migrate: statement-timeout=2h"),
            Ok(Some(Duration::from_secs(7200)))
        );
        assert_eq!(
            h("-- migrate: statement-timeout=15min"),
            Ok(Some(Duration::from_secs(900)))
        );
        assert_eq!(
            h("-- migrate: statement-timeout=500ms"),
            Ok(Some(Duration::from_millis(500)))
        );
        assert!(h("-- migrate: statement-timeout=0s").is_err());
        assert!(h("-- migrate: statement-timeout=30").is_err());
        assert!(h("-- migrate: statement-timeout=1d").is_err());
        // 줄 끝 주석은 머리줄이 아니다.
        assert_eq!(h("select 1; -- migrate: statement-timeout=1h"), Ok(None));
    }

    #[test]
    fn default_limits_and_exit_codes() {
        let o = RunOptions::default();
        assert_eq!(o.lock_timeout, Duration::from_secs(5));
        assert_eq!(o.statement_timeout, Duration::from_secs(300));
        assert_eq!(o.idle_in_transaction_timeout, Duration::from_secs(60));
        assert_eq!(
            o.lock_retry_backoff,
            vec![
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8)
            ]
        );
        let i = MigrateError::Interrupted {
            name: "x.sql".into(),
            outcome: "canceled".into(),
        };
        assert_eq!(i.exit_code(), 3);
        assert_eq!(MigrateError::Stopped.exit_code(), 143);
        assert_eq!(
            MigrateError::BadHeader {
                name: "x".into(),
                reason: "y".into()
            }
            .exit_code(),
            1
        );
    }

    /// 243 파일은 실행기가 먼저 만드는 표와 같은 문장이어야 한다(갈라지면 새 DB 와 옛 DB 의 표가 달라진다).
    #[test]
    fn run_table_migration_matches_runner_ddl() {
        let (_, sql) = MIGRATION_FILES
            .iter()
            .find(|(n, _)| *n == "243_schema_migration_run.sql")
            .expect("243");
        let body: String = sql
            .lines()
            .filter(|l| !l.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(body.trim(), RUN_TABLE_DDL);
    }

    #[test]
    fn no_transaction_mark_and_split() {
        assert!(NO_TRANSACTION_MARK.is_match("-- x\n  -- Migrate: no-transaction  \nselect 1;"));
        assert!(!NO_TRANSACTION_MARK.is_match("select 1; -- migrate: no-transaction"));
        let sql = "-- migrate: no-transaction\ndrop index concurrently if exists a;\ncreate index concurrently if not exists a\n  on t (x);\n;\nselect 1";
        assert_eq!(
            split_statements(sql),
            vec![
                "drop index concurrently if exists a;",
                "create index concurrently if not exists a\n  on t (x);",
                "select 1",
            ]
        );
    }
}
