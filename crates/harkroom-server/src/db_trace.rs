//! DB 가 막혔을 때 무엇이 연결을 쥐었고 무엇이 막았는지 서버 로그만으로 가리는 기록(`db-trace:` 줄).
//!
//! | 줄 | 언제 | 무엇 |
//! |---|---|---|
//! | `request failed` | 5xx 응답마다 | 경로 틀 · 까닭(`pool_timeout`·`db:<SQLSTATE>`·`io` …) · 걸린 시간 |
//! | `slow sql` | 문장이 1초 넘게 걸림 | 작업 이름 · 동사와 표 이름 · 지문 · 시간 |
//! | `lock wait` / `lock wait ended` | 잠금을 1초 넘게 기다림([`watch`]) | 기다린 작업 · 막은 작업 · 잠금 종류 · 시간 |
//! | `pool busy` | 풀이 바닥남([`watch`]) | 연결마다 지금(또는 마지막으로) 빌려 간 작업 |
//! | `lock span` | 글 올리기 잠금을 1초 넘게 기다리거나 쥠([`LockSpan`]) | 잠금 이름 · 기다린 시간 · 쥔 시간 |
//!
//! **남기지 않는 것**: SQL 원문, 바인드 값, 요청 주소의 id·쿼리 값, 오류 문구. 문장은 [`sql_name`] 이 아는 낱말로 줄인다.
//!
//! **작업 이름**은 요청이면 `메서드 경로틀 [MCP 도구]`, 배경 작업이면 `loop <이름>` 이다. 풀에서 연결을 빌릴 때마다
//! `application_name` 에 `<풀> <작업>` 을 적는다([`with_work`]) — sqlx 가 빌려줄 때마다 하던 ping 을 이 문장이 대신하므로 왕복 수는 같다.
//! 요청이 취소돼 DB 쪽 문장만 남아도 이름은 그 연결에 남는다.
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPoolOptions};
use sqlx::{Connection, PgPool, Row};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// 이보다 오래 걸린 문장·잠금만 적는다(sqlx 의 느린 문장 기준도 기본 1초다).
pub const SLOW: Duration = Duration::from_secs(1);

// ── 내보내기 ────────────────────────────────────────────────────────────────

/// 줄 종류마다 [`WINDOW`] 에 적는 최대 줄 수 — 장애 때 로그가 부하가 되지 않게. 넘친 수는 다음 창의 첫 줄에 싣는다.
const LINES_PER_WINDOW: u32 = 40;
const WINDOW: Duration = Duration::from_secs(10);

struct Budget {
    since: Instant,
    used: u32,
    dropped: u32,
}

impl Budget {
    /// 적어도 되면 `Some(앞 창에서 버린 줄 수)`.
    fn take(&mut self, now: Instant) -> Option<u32> {
        let mut carried = 0;
        if now.duration_since(self.since) >= WINDOW {
            carried = self.dropped;
            *self = Budget {
                since: now,
                used: 0,
                dropped: 0,
            };
        }
        if self.used >= LINES_PER_WINDOW {
            self.dropped += 1;
            return None;
        }
        self.used += 1;
        Some(carried)
    }
}

static BUDGETS: Mutex<Option<HashMap<&'static str, Budget>>> = Mutex::new(None);
static TAP: Mutex<Option<Vec<String>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit(kind: &'static str, rest: &str) {
    let now = Instant::now();
    let carried = {
        let mut b = lock(&BUDGETS);
        let b = b
            .get_or_insert_with(HashMap::new)
            .entry(kind)
            .or_insert(Budget {
                since: now,
                used: 0,
                dropped: 0,
            });
        match b.take(now) {
            Some(c) => c,
            None => return,
        }
    };
    let more = if carried > 0 {
        format!(" suppressed_before={carried}")
    } else {
        String::new()
    };
    let line = format!("db-trace: {kind} {rest}{more}");
    if let Some(t) = lock(&TAP).as_mut() {
        t.push(line.clone());
    }
    eprintln!("{line}");
}

/// 시험용 — 이 뒤로 나가는 줄을 모은다.
#[doc(hidden)]
pub fn tap() {
    *lock(&TAP) = Some(Vec::new());
}

/// 시험용 — 모은 줄.
#[doc(hidden)]
pub fn tapped() -> Vec<String> {
    lock(&TAP).clone().unwrap_or_default()
}

// ── 작업 이름 ───────────────────────────────────────────────────────────────

struct Work {
    name: String,
    tool: Mutex<Option<&'static str>>,
    cause: Mutex<Option<String>>,
}

tokio::task_local! {
    static WORK: Work;
}

/// 이름을 적지 않은 자리(따로 띄운 태스크·기동).
const UNNAMED: &str = "unnamed";

/// `fut` 이 도는 동안 이 태스크의 DB 작업 이름을 `name` 으로 둔다. `name` 은 경로 틀·루프 이름처럼 코드에 있는 글자만 쓴다.
pub async fn scope<F: Future>(name: String, fut: F) -> F::Output {
    let work = Work {
        name,
        tool: Mutex::new(None),
        cause: Mutex::new(None),
    };
    WORK.scope(work, fut).await
}

/// `/mcp` 요청의 도구 이름을 작업 이름에 붙인다 — 부르는 쪽이 보낸 글자가 아니라 도구 표의 이름만 받는다.
pub fn set_tool(tool: &'static str) {
    let _ = WORK.try_with(|w| *lock(&w.tool) = Some(tool));
}

/// 지금 작업의 이름.
pub fn work_name() -> String {
    WORK.try_with(|w| match *lock(&w.tool) {
        Some(t) => format!("{} {t}", w.name),
        None => w.name.clone(),
    })
    .unwrap_or_else(|_| UNNAMED.to_string())
}

// ── 실패한 까닭 ─────────────────────────────────────────────────────────────

static POOL_TIMED_OUT: AtomicBool = AtomicBool::new(false);

/// DB 오류의 갈래(로그용 낱말) — 원문은 싣지 않는다. 지금 요청의 실패 까닭으로도 적어 둔다([`request_failed`]).
pub fn kind(e: &sqlx::Error) -> &'static str {
    let word = match e {
        sqlx::Error::Database(_) => "db",
        sqlx::Error::PoolTimedOut => "pool_timeout",
        sqlx::Error::PoolClosed => "pool_closed",
        _ if crate::core::read_gate::is_busy(e) => "read_gate",
        sqlx::Error::Io(_) => "io",
        sqlx::Error::Tls(_) => "tls",
        sqlx::Error::Protocol(_) => "protocol",
        sqlx::Error::RowNotFound => "row_not_found",
        sqlx::Error::Decode(_) | sqlx::Error::ColumnDecode { .. } => "decode",
        _ => "other",
    };
    if matches!(e, sqlx::Error::PoolTimedOut) {
        POOL_TIMED_OUT.store(true, Ordering::Relaxed);
    }
    let cause = match e.as_database_error().and_then(|d| d.code()) {
        Some(c) if c.len() == 5 && c.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            format!("db:{c}")
        }
        _ => word.to_string(),
    };
    let _ = WORK.try_with(|w| *lock(&w.cause) = Some(cause));
    word
}

/// 5xx 로 끝난 요청 한 줄. `cause=not_recorded` 는 DB 오류를 [`kind`] 로 읽지 않은 자리다(DB 와 무관한 실패 포함).
pub(crate) fn request_failed(status: u16, took: Duration) {
    let cause = WORK
        .try_with(|w| lock(&w.cause).clone())
        .ok()
        .flatten()
        .unwrap_or_else(|| "not_recorded".into());
    emit(
        "request failed",
        &format!(
            "work=\"{}\" status={status} cause={cause} ms={}",
            work_name(),
            took.as_millis()
        ),
    );
}

// ── 문장 이름 ───────────────────────────────────────────────────────────────

const VERBS: &[&str] = &[
    "select",
    "insert",
    "update",
    "delete",
    "with",
    "begin",
    "commit",
    "rollback",
    "savepoint",
    "release",
    "set",
    "listen",
    "notify",
    "lock",
    "explain",
];

/// 문장에서 따옴표 글자·숫자를 `?` 로 바꾼 뼈대. 역슬래시·달러 인용이 있으면 따옴표 짝을 믿을 수 없어 첫 인용에서 자른다.
fn skeleton(sql: &str) -> String {
    let cut = if sql.contains('\\') || sql.contains("$$") {
        sql.find(['\'', '\\'])
            .into_iter()
            .chain(sql.find("$$"))
            .min()
    } else {
        None
    };
    let sql = &sql[..cut.unwrap_or(sql.len())];
    let mut out = String::with_capacity(sql.len());
    let mut quoted = false;
    for c in sql.chars() {
        match c {
            '\'' => {
                if !quoted {
                    out.push('?');
                }
                quoted = !quoted;
            }
            _ if quoted => {}
            c if c.is_ascii_digit() => out.push('?'),
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    out
}

fn ident(w: &str) -> bool {
    w.len() <= 40
        && w.starts_with(|c: char| c.is_ascii_lowercase())
        && w.bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'?')
}

/// SQL → 로그에 적을 이름: `동사 표,표 #지문`. 원문은 싣지 않는다 — 동사는 아는 낱말만, 표는 `from`·`join`·`into`·`update`
/// 뒤의 이름 셋까지, 표가 없으면 처음 부른 함수 이름. 지문은 값을 지운 뼈대의 해시 앞 8자라 같은 문장끼리 묶는 데만 쓴다.
pub fn sql_name(sql: &str) -> String {
    use sha2::{Digest, Sha256};
    let sk = skeleton(sql);
    let norm = sk.split_whitespace().collect::<Vec<_>>().join(" ");
    let print = hex::encode(&Sha256::digest(norm.as_bytes())[..4]);
    let spaced = norm.replace('(', " ( ").replace([')', ',', ';'], " ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let verb = words
        .first()
        .and_then(|w| VERBS.iter().find(|v| *v == w))
        .copied()
        .unwrap_or("other");
    let mut names: Vec<&str> = vec![];
    for pair in words.windows(2) {
        let (kw, name) = (pair[0], pair[1]);
        if matches!(kw, "from" | "join" | "into" | "update")
            && ident(name)
            && !matches!(name, "select" | "lateral" | "only" | "set" | "skip" | "of")
            && !names.contains(&name)
            && names.len() < 3
        {
            names.push(name);
        }
    }
    if names.is_empty()
        && let Some(p) = words.windows(2).find(|p| p[1] == "(" && ident(p[0]))
    {
        names.push(p[0]);
    }
    let names = if names.is_empty() {
        "-".to_string()
    } else {
        names.join(",")
    };
    format!("{verb} {names} #{print}")
}

/// sqlx 의 느린 문장 사건을 받아 이름만 적는 구독자. 다른 사건은 모두 끈다 — sqlx 는 원문(`db.statement`)을 싣지만 여기서 버린다.
struct SlowSql;

#[derive(Default)]
struct SqlFields {
    summary: String,
    statement: String,
    secs: f64,
}

impl tracing::field::Visit for SqlFields {
    fn record_f64(&mut self, f: &tracing::field::Field, v: f64) {
        if f.name() == "elapsed_secs" {
            self.secs = v;
        }
    }
    fn record_str(&mut self, f: &tracing::field::Field, v: &str) {
        match f.name() {
            "summary" => self.summary = v.into(),
            "db.statement" => self.statement = v.into(),
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

impl tracing::Subscriber for SlowSql {
    fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
        m.target() == "sqlx::query" && *m.level() == tracing::Level::WARN
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::WARN)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, e: &tracing::Event<'_>) {
        let mut f = SqlFields::default();
        e.record(&mut f);
        // 짧은 문장은 `db.statement` 가 비고 `summary` 가 전문이다.
        let sql = if f.statement.is_empty() {
            &f.summary
        } else {
            &f.statement
        };
        emit(
            "slow sql",
            &format!(
                "work=\"{}\" sql=\"{}\" ms={}",
                work_name(),
                sql_name(sql),
                (f.secs * 1000.0) as u64
            ),
        );
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// 느린 문장 기록을 켠다(프로세스에 한 번).
pub fn install() {
    let _ = tracing::subscriber::set_global_default(SlowSql);
}

// ── 연결 이름 ───────────────────────────────────────────────────────────────

/// PostgreSQL `application_name` 의 최대 바이트(NAMEDATALEN - 1).
const APP_NAME_MAX: usize = 63;

/// 이름에 쓸 수 있는 글자만 남긴다 — 그 밖은 `?`.
fn clean(s: &str) -> String {
    s.chars()
        .take(APP_NAME_MAX)
        .map(|c| {
            if c.is_ascii_alphanumeric() || " _-./:*".contains(c) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// 접속 옵션 — `application_name` 을 `pool` 로 둔다(연결을 처음 맺을 때의 이름).
pub fn options(url: &str, pool: &str) -> Result<PgConnectOptions, sqlx::Error> {
    Ok(PgConnectOptions::from_str(url)?.application_name(pool))
}

/// 접속 주소에 이름을 붙인다 — 주소로만 붙는 자리(outbox 리스너).
pub fn named_url(url: &str, name: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}application_name={name}")
}

async fn name_conn(c: &mut PgConnection, pool: &str) -> Result<(), sqlx::Error> {
    sqlx::query("select set_config('application_name', $1, false)")
        .bind(clean(&format!("{pool} {}", work_name())))
        .execute(c)
        .await
        .map(|_| ())
}

/// 연결을 빌릴 때마다 `<pool> <작업>` 을 `application_name` 에 적는다. sqlx 의 빌려주기 전 ping 을 대신한다 — 실패하면 ping 이
/// 실패했을 때와 같이 그 연결을 버리고 다른 연결을 쓴다.
pub fn with_work(o: PgPoolOptions, pool: &'static str) -> PgPoolOptions {
    o.test_before_acquire(false)
        .after_connect(move |c, _| Box::pin(name_conn(c, pool)))
        .before_acquire(move |c, _| {
            Box::pin(async move { name_conn(c, pool).await.map(|()| true) })
        })
}

// ── 글 올리기 잠금 ──────────────────────────────────────────────────────────

/// 자문 잠금 하나를 기다린 시간과 쥔 시간. 커밋·되돌리기까지 살려 두고, 버려질 때 둘 중 하나라도 [`SLOW`] 를 넘으면 적는다.
pub struct LockSpan {
    name: &'static str,
    asked: Instant,
    got: Option<Instant>,
}

impl LockSpan {
    /// 잠금 문장을 부르기 바로 앞에서.
    pub fn ask(name: &'static str) -> Self {
        Self {
            name,
            asked: Instant::now(),
            got: None,
        }
    }
    /// 잠금 문장이 돌아온 바로 뒤에서.
    pub fn got(&mut self) {
        self.got = Some(Instant::now());
    }
}

impl Drop for LockSpan {
    fn drop(&mut self) {
        let wait = self.got.unwrap_or_else(Instant::now) - self.asked;
        let hold = self.got.map(|g| g.elapsed()).unwrap_or_default();
        if wait < SLOW && hold < SLOW {
            return;
        }
        emit(
            "lock span",
            &format!(
                "work=\"{}\" lock={} got={} wait_ms={} hold_ms={}",
                work_name(),
                self.name,
                self.got.is_some(),
                wait.as_millis(),
                hold.as_millis()
            ),
        );
    }
}

/// 글 올리기 — 같은 채널의 글 순서 잠금(`msg_post`).
pub const LOCK_CHANNEL: &str = "msg.channel_order";
/// 글 올리기 — 같은 작성자·스레드의 결과 한 번 잠금(`msg_post`).
pub const LOCK_REPLY: &str = "msg.reply_once";

/// 키가 둘인 자문 잠금의 첫째 인자 → 이름. 둘째 키(대상 id 의 해시)는 싣지 않는다.
/// 키가 하나면(`None`) `classid` 도 대상 id 해시의 위쪽 절반이라 숫자를 적지 않는다.
fn advisory_name(class: Option<i64>) -> String {
    match class {
        None => "single".into(),
        Some(1_836_279_153) => LOCK_CHANNEL.into(),
        Some(1_836_216_428) => LOCK_REPLY.into(),
        Some(c) if c == i64::from(crate::loops::LOOP_LOCK_CLASS) => "loop.gate".into(),
        Some(c) => format!("class:{c}"),
    }
}

// ── 잠금·풀 감시 ────────────────────────────────────────────────────────────

/// 감시의 간격. 운영은 [`Pace::default`] 만 쓴다 — 시험이 줄여 넣는다([`watch_paced`]).
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// 감시 주기. 평소에는 [`WAITS_SQL`] 한 문장뿐이고, 기다리는 연결이 없으면 `pg_locks` 는 읽지 않는다.
    pub every: Duration,
    /// 붙지 못했을 때 다시 붙기까지.
    pub retry: Duration,
    /// `pool busy` 묶음의 최소 간격.
    pub busy: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            every: Duration::from_secs(2),
            retry: Duration::from_secs(10),
            busy: Duration::from_secs(10),
        }
    }
}

/// 한 번 훑기(접속 포함)의 한도 — DB 도 문장 시한 2초로 끊는다.
const WATCH_LIMIT: Duration = Duration::from_secs(4);

/// 잠금을 기다리는 연결과 막은 연결. `query`(문장 원문) 칸은 읽지 않는다. 다른 역할의 연결은 이름·pid 만 보인다(권한).
/// `$1` 이 있으면 그 역할의 대기만 — 읽기 쪽 감시가 쓰기 쪽과 같은 줄을 두 번 적지 않게.
const WAITS_SQL: &str = "\
select w.pid as pid, w.application_name as work, w.wait_event as lock, w.query_id as qid,
  (extract(epoch from coalesce(l.waitstart, w.query_start)) * 1000)::bigint as since,
  (extract(epoch from clock_timestamp() - coalesce(l.waitstart, w.query_start)) * 1000)::bigint as ms,
  case when l.objsubid = 2 then l.classid::bigint end as class, l.locktype as locktype, l.relation::regclass::text as rel,
  b.pid as bpid, b.application_name as bwork, b.state as bstate, b.wait_event_type as bwait,
  b.query_id as bqid, (extract(epoch from clock_timestamp() - b.xact_start) * 1000)::bigint as bms
from pg_stat_activity w
left join lateral (select k.waitstart, k.classid, k.objsubid, k.locktype, k.relation from pg_locks k
  where k.pid = w.pid and not k.granted limit 1) l on true
left join lateral unnest(pg_blocking_pids(w.pid)) bp(pid) on true
left join pg_stat_activity b on b.pid = bp.pid
where w.wait_event_type = 'Lock' and w.datname = current_database() and ($1::text is null or w.usename = $1)
order by ms desc nulls last limit 60";

/// 서버 풀의 연결마다 지금(쉬는 연결이면 마지막으로) 빌려 간 작업. 루프 풀은 도는 것만. `$1` 은 [`WAITS_SQL`] 과 같다.
/// `role` 은 거르는 데만 쓰고 적지 않는다.
const BUSY_SQL: &str = "\
select pid, usename::text as role, application_name as work, state, wait_event_type || ':' || wait_event as wait, query_id as qid,
  (extract(epoch from clock_timestamp() - xact_start) * 1000)::bigint as ms
from pg_stat_activity
where datname = current_database() and pid <> pg_backend_pid() and application_name like 'hk-%'
  and ($1::text is null or usename = $1)
  and (application_name like 'hk-read%' or application_name like 'hk-write%' or state <> 'idle')
order by xact_start asc nulls last limit 30";

/// 이 연결이 역할 `$1` 의 연결 상태를 볼 수 있는가 — PostgreSQL 이 `pg_stat_activity` 를 가리는 기준과 같다.
const SEES_SQL: &str = "\
select pg_has_role(current_user, 'pg_read_all_stats', 'usage')
  or coalesce((select pg_has_role(current_user, r.oid, 'usage') from pg_roles r where r.rolname = $1), false)";

/// 기다린 시간이 이 값을 넘을 때마다 한 번씩 적는다. 그 뒤로는 5분마다.
fn next_mark(ms: i64) -> i64 {
    [1_000, 10_000, 60_000]
        .into_iter()
        .find(|m| ms < *m)
        .unwrap_or((ms / 300_000 + 1) * 300_000)
}

/// 기다리는 연결의 열쇠 — (pid, 기다리기 시작한 때).
type WaitKey = (i32, i64);
/// 한 번 훑어 본 대기 하나 — 열쇠 · 기다린 시간 · 작업 · 잠금 · query_id · 막은 쪽들.
type Seen = (WaitKey, i64, String, String, String, String);

struct Waiting {
    next: i64,
    last: i64,
    work: String,
    lock: String,
}

fn opt(v: Option<String>) -> String {
    v.map_or_else(|| "-".into(), |s| clean(&s))
}

fn num(v: Option<i64>) -> String {
    v.map_or_else(|| "-".into(), |n| n.to_string())
}

/// 한 번 훑어 적을 줄을 낸다. `only` 가 있으면 그 역할의 대기만 본다. `seen` 은 (기다리는 pid, 기다리기 시작한 때) → 다음에 적을 시각.
async fn sweep_waits(
    c: &mut PgConnection,
    seen: &mut HashMap<WaitKey, Waiting>,
    only: Option<&str>,
) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(WAITS_SQL).bind(only).fetch_all(c).await?;
    let mut waits: Vec<Seen> = vec![];
    for r in &rows {
        let ms: i64 = r.try_get::<Option<i64>, _>("ms")?.unwrap_or(0);
        let key = (
            r.try_get("pid")?,
            r.try_get::<Option<i64>, _>("since")?.unwrap_or(0),
        );
        let bpid: Option<i32> = r.try_get("bpid")?;
        let mut by = String::new();
        if let Some(p) = bpid {
            let _ = write!(
                by,
                " | by pid={p} work=\"{}\" state=\"{}\" waiting_on={} tx_ms={} query_id={}",
                opt(r.try_get("bwork")?),
                opt(r.try_get("bstate")?),
                opt(r.try_get("bwait")?),
                num(r.try_get("bms")?),
                num(r.try_get("bqid")?),
            );
        }
        if let Some(w) = waits.iter_mut().find(|w| w.0 == key) {
            // 줄 앞에 선 다른 대기자도 막은 쪽으로 온다 — 셋까지만.
            if w.5.matches(" | by ").count() < 3 {
                w.5.push_str(&by);
            }
            continue;
        }
        let lock = match r.try_get::<Option<String>, _>("locktype")?.as_deref() {
            Some("advisory") => format!("advisory:{}", advisory_name(r.try_get("class")?)),
            _ => {
                let kind = opt(r.try_get("lock")?);
                match r.try_get::<Option<String>, _>("rel")? {
                    Some(t) => format!("{kind}:{}", clean(&t)),
                    None => kind,
                }
            }
        };
        waits.push((
            key,
            ms,
            opt(r.try_get("work")?),
            lock,
            num(r.try_get("qid")?),
            by,
        ));
    }
    for (key, ms, work, lock, qid, by) in &waits {
        let e = seen.entry(*key).or_insert_with(|| Waiting {
            next: 1_000,
            last: *ms,
            work: work.clone(),
            lock: lock.clone(),
        });
        e.last = *ms;
        if *ms >= e.next {
            e.next = next_mark(*ms);
            emit(
                "lock wait",
                &format!(
                    "pid={} work=\"{work}\" lock={lock} waited_ms={ms} query_id={qid}{by}",
                    key.0
                ),
            );
        }
    }
    // 60줄에서 잘렸으면 안 보인다고 끝난 것이 아니다.
    if rows.len() < 60 {
        seen.retain(|k, w| {
            let still = waits.iter().any(|x| x.0 == *k);
            if !still && w.next > 1_000 {
                emit(
                    "lock wait ended",
                    &format!(
                        "pid={} work=\"{}\" lock={} waited_at_least_ms={}",
                        k.0, w.work, w.lock, w.last
                    ),
                );
            }
            still
        });
    }
    Ok(())
}

/// `only` 가 있으면 그 역할의 연결만 적는다. `elsewhere` 는 다른 감시가 적는 역할 — 상태가 안 보이는 그 역할의 줄은 건너뛴다.
async fn log_busy(
    c: &mut PgConnection,
    why: &str,
    only: Option<&str>,
    elsewhere: Option<&str>,
) -> Result<(), sqlx::Error> {
    for r in sqlx::query(BUSY_SQL).bind(only).fetch_all(c).await? {
        // 다른 역할의 연결은 state 가 안 보인다 — `hidden`. 풀이 바닥난 때면 이름은 지금 쥔 작업이다.
        let state: Option<String> = r.try_get("state")?;
        let role: Option<String> = r.try_get("role")?;
        if state.is_none() && elsewhere.is_some() && role.as_deref() == elsewhere {
            continue;
        }
        emit(
            "pool busy",
            &format!(
                "why={why} pid={} work=\"{}\" state=\"{}\" wait={} tx_ms={} query_id={}",
                r.try_get::<i32, _>("pid")?,
                opt(r.try_get("work")?),
                state.map_or_else(|| "hidden".into(), |s| clean(&s)),
                opt(r.try_get("wait")?),
                num(r.try_get("ms")?),
                num(r.try_get("qid")?),
            ),
        );
    }
    Ok(())
}

fn full(p: &PgPool) -> bool {
    p.num_idle() == 0 && p.size() >= p.options().get_max_connections()
}

async fn open_watch(url: &str, name: &str) -> Result<PgConnection, sqlx::Error> {
    let o = options(url, name)?.options([("statement_timeout", "2s")]);
    PgConnection::connect_with(&o).await
}

/// 한 번 훑은 결과를 적고(바뀔 때만) 끊겼는지 돌려준다. `who` 는 줄 앞에 붙는 말.
fn settle(
    who: &str,
    was_down: bool,
    got: Result<Result<PgConnection, sqlx::Error>, tokio::time::error::Elapsed>,
    conn: &mut Option<PgConnection>,
) -> bool {
    // 실패·시한이면 연결을 버리고 다시 붙는다.
    let failed = match got {
        Ok(Ok(c)) => {
            *conn = Some(c);
            None
        }
        Ok(Err(e)) => Some(kind(&e)),
        Err(_) => Some("timeout"),
    };
    if let (Some(why), false) = (failed, was_down) {
        emit("watch", &format!("{who}off cause={why}"));
    } else if failed.is_none() && was_down {
        emit("watch", &format!("{who}on again"));
    }
    failed.is_some()
}

/// 두 감시가 주고받는 것. 읽기 쪽이 끊겨도 쓰기 쪽은 기다리지 않는다.
struct Shared {
    /// 읽기 역할 — 주소에서 읽는다. 적지 않는다.
    role: String,
    /// 쓰기 쪽이 읽기 역할의 상태를 못 본다 — 읽기 쪽 연결이 필요하다.
    need: watch::Sender<bool>,
    /// `pool busy` 를 적을 때마다 그 까닭.
    busy: watch::Sender<&'static str>,
    /// 읽기 쪽이 살아 있다 — 아니면 쓰기 쪽이 읽기 연결도 `hidden` 으로 적는다.
    up: AtomicBool,
}

/// 잠금 대기와 풀 고갈을 지켜본다. **풀 밖의 전용 연결**을 쥐므로 풀이 바닥나도 적히고, 풀의 몫을 줄이지 않는다.
/// 읽기만 하고(통계 뷰), DB 가 막히면 문장 시한 2초로 물러난다. `pools` 는 고갈을 볼 요청 풀 — 연결을 빌리지 않고 수만 읽는다.
///
/// 연결은 `url`(쓰기 역할) 하나이고, 그 역할이 `read_url` 역할의 연결 상태를 못 볼 때만 `read_url` 로 **하나 더** 쥔다 —
/// PostgreSQL 은 다른 역할의 상태·잠금 대기를 가리므로 역할마다 자기 것을 본다. 두 역할이 같으면 더 쥐지 않는다.
pub async fn watch(url: String, read_url: Option<String>, pools: Vec<(&'static str, PgPool)>) {
    watch_paced(url, read_url, pools, Pace::default()).await;
}

/// [`watch`] 와 같고 간격만 받는다 — 시험용.
#[doc(hidden)]
pub async fn watch_paced(
    url: String,
    read_url: Option<String>,
    pools: Vec<(&'static str, PgPool)>,
    pace: Pace,
) {
    let shared = read_url.and_then(|u| {
        let role = options(&u, "hk-watch-read").ok()?.get_username().to_owned();
        let s = Shared {
            role,
            need: watch::Sender::new(false),
            busy: watch::Sender::new(""),
            up: AtomicBool::new(false),
        };
        Some((u, s))
    });
    let main = watch_main(&url, &pools, shared.as_ref().map(|(_, s)| s), pace);
    match &shared {
        Some((u, s)) => {
            tokio::join!(main, watch_read(u, s, pace));
        }
        None => main.await,
    }
}

async fn watch_main(
    url: &str,
    pools: &[(&'static str, PgPool)],
    read: Option<&Shared>,
    pace: Pace,
) {
    let mut conn: Option<PgConnection> = None;
    let mut seen = HashMap::new();
    let mut full_ticks = 0u32;
    let mut busy_at: Option<Instant> = None;
    let mut down = false;
    loop {
        tokio::time::sleep(if down { pace.retry } else { pace.every }).await;
        let full_pool = pools.iter().find(|(_, p)| full(p)).map(|(n, _)| *n);
        full_ticks = if full_pool.is_some() {
            full_ticks + 1
        } else {
            0
        };
        let round = async {
            let mut c = match conn.take() {
                Some(c) => c,
                None => {
                    let mut c = open_watch(url, "hk-watch").await?;
                    if let Some(r) = read {
                        // 묻지 못하면 예전처럼 이 연결 하나로 돈다.
                        let sees: Result<bool, _> = sqlx::query_scalar(SEES_SQL)
                            .bind(&r.role)
                            .fetch_one(&mut c)
                            .await;
                        if let Ok(sees) = sees {
                            r.need.send_replace(!sees);
                        }
                    }
                    c
                }
            };
            sweep_waits(&mut c, &mut seen, None).await?;
            if busy_at.is_none_or(|t| t.elapsed() >= pace.busy) {
                let timed_out = POOL_TIMED_OUT.swap(false, Ordering::Relaxed);
                let why = match (timed_out, full_pool) {
                    (true, Some(_)) => Some("pool_timeout"),
                    // 이미 풀렸다 — 이름은 지금 쥔 작업이 아니라 마지막으로 빌려 간 작업이다.
                    (true, None) => Some("pool_timeout_over"),
                    // 한순간 다 쓰는 것은 흔하다 — 두 번 잇따라 가득할 때만.
                    (false, Some(n)) if full_ticks >= 2 => Some(n),
                    _ => None,
                };
                if let Some(why) = why {
                    busy_at = Some(Instant::now());
                    let other = read.filter(|r| r.up.load(Ordering::Relaxed));
                    if let Some(r) = other {
                        r.busy.send_replace(why);
                    }
                    log_busy(&mut c, why, None, other.map(|r| r.role.as_str())).await?;
                }
            }
            Ok::<_, sqlx::Error>(c)
        };
        let got = tokio::time::timeout(WATCH_LIMIT, round).await;
        down = settle("", down, got, &mut conn);
    }
}

/// 읽기 역할의 연결만 본다. 쓰기 쪽이 필요하다고 할 때까지 붙지 않는다.
async fn watch_read(url: &str, s: &Shared, pace: Pace) {
    let mut need = s.need.subscribe();
    let mut busy = s.busy.subscribe();
    let mut conn: Option<PgConnection> = None;
    let mut seen = HashMap::new();
    let mut down = false;
    loop {
        if !*need.borrow_and_update() {
            // 권한이 바뀌어 쓰기 쪽이 다 보게 됐으면 연결을 놓는다.
            conn = None;
            s.up.store(false, Ordering::Relaxed);
            if need.changed().await.is_err() {
                return;
            }
            continue;
        }
        let rest = match (down, &conn) {
            (true, _) => pace.retry,
            // 처음 붙을 때는 쉬지 않는다 — 그 사이의 `pool busy` 가 `hidden` 으로 남지 않게.
            (false, None) => Duration::ZERO,
            (false, Some(_)) => pace.every,
        };
        let why = tokio::select! {
            () = tokio::time::sleep(rest) => None,
            r = busy.changed(), if !down => r.ok().map(|()| *busy.borrow_and_update()),
        };
        if down {
            // 끊긴 사이의 부름은 쓰기 쪽이 이미 `hidden` 으로 적었다 — 다시 붙은 뒤 늦게 적지 않는다.
            busy.mark_unchanged();
        }
        let round = async {
            let mut c = match conn.take() {
                Some(c) => c,
                None => open_watch(url, "hk-watch-read").await?,
            };
            // 풀이 바닥난 순간의 상태가 먼저다.
            if let Some(why) = why {
                log_busy(&mut c, why, Some(&s.role), None).await?;
            }
            sweep_waits(&mut c, &mut seen, Some(&s.role)).await?;
            Ok::<_, sqlx::Error>(c)
        };
        let got = tokio::time::timeout(WATCH_LIMIT, round).await;
        down = settle("read ", down, got, &mut conn);
        s.up.store(!down, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_name_keeps_only_known_words() {
        let n = sql_name(
            "insert into message (body, channel_id) values ('hunter2 from secret_table', 4242) returning id",
        );
        assert!(n.starts_with("insert message #"), "{n}");
        assert!(!n.contains("hunter2") && !n.contains("secret_table") && !n.contains("4242"));
        assert!(
            sql_name("select a from inbox i join message m on m.id = i.message_id")
                .starts_with("select inbox,message #")
        );
        assert!(
            sql_name("select pg_advisory_xact_lock($1, hashtext($2))")
                .starts_with("select pg_advisory_xact_lock #")
        );
        assert!(sql_name("COMMIT").starts_with("commit - #"));
        assert!(sql_name("hunter2 'x'").starts_with("other - #"));
    }

    /// 값만 다른 문장은 지문이 같다 — 지문에 값이 섞이지 않는다.
    #[test]
    fn fingerprint_ignores_values() {
        assert_eq!(
            sql_name("select 1 from t where a = 'x' and b = 12"),
            sql_name("select 1 from t  where a = 'yy' and b = 34")
        );
        assert_ne!(sql_name("select a from t"), sql_name("select b from t"));
    }

    /// 따옴표 짝을 믿을 수 없는 꼴이면 첫 인용 뒤를 읽지 않는다.
    #[test]
    fn odd_quoting_is_cut() {
        for s in [
            r"select 1 where a = E'\' from hunter' ",
            "do $$ begin perform x from hunter; end $$",
        ] {
            assert!(!sql_name(s).contains("hunter"), "{s}");
        }
    }

    #[test]
    fn app_name_fits_postgres() {
        assert_eq!(clean("hk-read GET /a/:id"), "hk-read GET /a/:id");
        assert_eq!(clean("a\"b\n가"), "a?b??");
        assert_eq!(clean(&"x".repeat(200)).len(), APP_NAME_MAX);
    }

    #[test]
    fn marks_grow() {
        assert_eq!(next_mark(1_200), 10_000);
        assert_eq!(next_mark(12_000), 60_000);
        assert_eq!(next_mark(61_000), 300_000);
        assert_eq!(next_mark(301_000), 600_000);
    }

    #[test]
    fn budget_caps_lines() {
        let t = Instant::now();
        let mut b = Budget {
            since: t,
            used: 0,
            dropped: 0,
        };
        let ok = (0..100).filter(|_| b.take(t).is_some()).count();
        assert_eq!(ok, LINES_PER_WINDOW as usize);
        assert_eq!(b.take(t + WINDOW), Some(100 - LINES_PER_WINDOW));
    }

    /// 잠금 이름 표가 실제로 거는 값과 같은지.
    #[test]
    fn advisory_names_match() {
        assert_eq!(advisory_name(Some(1_836_279_153)), LOCK_CHANNEL);
        assert_eq!(advisory_name(Some(1_836_216_428)), LOCK_REPLY);
        assert_eq!(
            advisory_name(Some(i64::from(crate::loops::LOOP_LOCK_CLASS))),
            "loop.gate"
        );
        assert_eq!(advisory_name(Some(7)), "class:7");
        assert_eq!(advisory_name(None), "single");
    }
}
