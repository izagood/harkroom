//! 검색을 새 표(`message_search`, 298)로 읽게 하는 스위치와, 바꾸기 전·뒤에 쓰는 손 도구 둘(견주기·대조).
//!
//! - [`READ_ENV`]`=table` 이고 [`not_ready`] 가 비어 있을 때만 새 문장([`Source::Table`])으로 찾는다. 값이 `message` 면 옛 검색이다.
//!   값이 없으면 DB 가 정한다([`table_by_default`]): 글이 없을 때 312 가 돈 새 DB 는 새 표, 그 밖은 모두 옛 검색이다. 두 길 모두 읽기만
//!   하므로 바꿔도 DB 에 되돌릴 것이 없다. 다만 `message` 의 옛 색인을 지운 DB 에서 옛 검색은 표를 통째로 훑는다 — `ALERT` 를 적는다.
//! - 준비가 덜 됐으면(읽기 권한·색인·옛 글 복사·뒤쪽 작업) 기동을 막지 않고 옛 검색에 남아 `ALERT` 한 줄을 적는다. 글을 빠뜨리거나
//!   느린 검색보다 낫다. 기동 때 한 번만 본다.
//! - [`compare`] 는 실제 글에서 뽑은 낱말로 두 검색을 같은 스냅숏에서 돌려 결과를 줄째로 견준다. [`check`] 는 원본과 검색 표를 대조한다.
//!   둘 다 **읽기 역할**로 돌고 쓰지 않는다. 로그에는 수와 시간, 물음의 모양만 남긴다 — 본문·검색어·id 는 적지 않는다.
//! - 운영 절차: `docs/operations.md` 14-6 절.
use super::mcp::search::{Binds, SEARCH_TX_SETUP, Source, is_statement_timeout, query_rows};
use sqlx::{PgPool, Postgres, Transaction};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const READ_ENV: &str = "HARKROOM_MESSAGE_SEARCH_READ";
/// 견줄 물음의 수(기본 [`COMPARE_CASES`]).
pub const COMPARE_ENV: &str = "HARKROOM_MESSAGE_SEARCH_COMPARE_CASES";
/// 물음의 모양(낱말 6 × 거르기 7 × 정렬 2 × 쪽 2)을 한 번씩 다 도는 수.
pub const COMPARE_CASES: i64 = 168;

/// 새 검색과 두 도구가 읽기 역할로 읽는 표. `message`·`channel` 은 지금 검색도 읽는다.
pub const READ_PRIVILEGES: &[(&str, &str)] = &[
    ("message_search", "SELECT"),
    ("message_search_queue", "SELECT"),
    ("message_search_copy", "SELECT"),
];
/// 운영 절차(14-3)에서 만드는 두 색인.
pub const INDEXES: &[&str] = &["message_search_body_trgm_idx", "message_search_tsv_idx"];

static TABLE: AtomicBool = AtomicBool::new(false);

/// 지금 검색이 찾는 길.
pub fn source() -> Source {
    if TABLE.load(Ordering::Relaxed) {
        Source::Table
    } else {
        Source::Message
    }
}

/// 찾는 길을 정한다 — 서버는 기동 때 한 번([`enable`]).
pub fn use_source(s: Source) {
    TABLE.store(s == Source::Table, Ordering::Relaxed);
}

/// 새 표로 찾을 수 없는 까닭들(비어 있으면 준비됨).
pub async fn not_ready(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let missing = crate::write::missing_in(pool, READ_PRIVILEGES, &[]).await?;
    if !missing.is_empty() {
        // 읽을 수 없으면 아래도 볼 수 없다.
        return Ok(vec![format!("missing privileges {missing:?}")]);
    }
    let mut out = vec![];
    let valid: Vec<String> = sqlx::query_scalar(
        "select c.relname::text from pg_index i join pg_class c on c.oid = i.indexrelid \
          where i.indrelid = 'message_search'::regclass and i.indisvalid and i.indisready",
    )
    .fetch_all(pool)
    .await?;
    let absent: Vec<_> = INDEXES
        .iter()
        .filter(|n| !valid.iter().any(|v| v == *n))
        .collect();
    if !absent.is_empty() {
        out.push(format!("missing or invalid indexes {absent:?}"));
    }
    let copied: bool = sqlx::query_scalar(
        "select exists (select 1 from message_search_copy where finished_at is not null)",
    )
    .fetch_one(pool)
    .await?;
    if !copied {
        out.push("old messages are not copied yet".to_string());
    }
    Ok(out)
}

/// 스위치가 없을 때 이 DB 가 새 표로 찾는가(312 — 글이 한 줄도 없을 때 마이그레이션이 돈 DB). 읽을 수 없으면 거짓이다.
pub async fn table_by_default(pool: &PgPool) -> bool {
    let read = async {
        let copy = &[("message_search_copy", "SELECT")];
        if !crate::write::missing_in(pool, copy, &[]).await?.is_empty() {
            return Ok(false);
        }
        sqlx::query_scalar(
            "select exists (select 1 from message_search_copy where read_by_default)",
        )
        .fetch_one(pool)
        .await
    };
    read.await.unwrap_or_else(|e: sqlx::Error| {
        eprintln!(
            "front: message search default unknown ({})",
            crate::db_trace::kind(&e)
        );
        false
    })
}

/// 기동 때 한 번 — 스위치(없으면 `by_default`)가 새 표를 가리키고 준비가 됐으면 새 표로 찾는다. `pool` 은 검색이 쓰는 읽기 풀이다.
pub async fn enable(pool: &PgPool, switch: Option<&str>, worker_on: bool, by_default: bool) {
    let table = match switch.map(str::trim) {
        None | Some("") => by_default,
        Some("table") => true,
        Some("message") => false,
        Some(_) => {
            eprintln!(
                "front: ALERT message search stays on message — {READ_ENV} must be table or message"
            );
            false
        }
    };
    if table {
        turn_on(pool, worker_on).await;
    }
    if source() == Source::Message && !old_index_ready(pool).await {
        eprintln!(
            "front: ALERT message search reads message without its search index — every search scans the table (docs/operations.md 14-6)"
        );
    }
}

/// `message` 의 옛 검색 색인이 쓸 수 있는가 — 카탈로그만 보므로 권한이 필요 없다. 부분 일치 색인(`message_body_trgm_idx`)은 pg_trgm 이
/// 없는 DB 에 원래 없어서 보지 않는다. 확인하지 못하면 있다고 본다(알림만 정한다).
async fn old_index_ready(pool: &PgPool) -> bool {
    sqlx::query_scalar(
        "select exists (select 1 from pg_index i join pg_class c on c.oid = i.indexrelid \
          where i.indrelid = 'message'::regclass and c.relname = 'message_search_idx' and i.indisvalid)",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(true)
}

async fn turn_on(pool: &PgPool, worker_on: bool) {
    let mut why = match not_ready(pool).await {
        Ok(w) => w,
        Err(e) => vec![format!("check failed ({})", crate::db_trace::kind(&e))],
    };
    if !worker_on {
        // 작업이 꺼져 있으면 대기줄이 쌓이고, 검색은 그 줄을 모두 읽는다.
        why.push(format!(
            "{} is not on",
            crate::loops::message_search::WORKER_ENV
        ));
    }
    if why.is_empty() {
        use_source(Source::Table);
        eprintln!("front: message search reads message_search");
    } else {
        eprintln!(
            "front: ALERT message search stays on message — {}",
            why.join("; ")
        );
    }
}

// ── 견주기 ──────────────────────────────────────────────────────────────────

/// 한쪽 검색의 결과 — 줄들과 걸린 시간. `None` 이면 검색 시한(5초)에 끊겼다.
type Answer = (Option<Vec<String>>, Duration);

async fn timed(
    tx: &mut Transaction<'static, Postgres>,
    b: &Binds<'_>,
    askers: &[String],
    source: Source,
) -> Result<Answer, sqlx::Error> {
    sqlx::query("savepoint one").execute(&mut **tx).await?;
    let started = Instant::now();
    let rows = query_rows(tx, b, askers, source).await;
    let took = started.elapsed();
    let rows = match rows {
        Ok(r) => Some(r),
        Err(e) if is_statement_timeout(&e) => None,
        Err(e) => return Err(e),
    };
    // 시한에 끊겼으면 트랜잭션이 멈춰 있다 — 되돌려야 다음 문장이 돈다(읽기만 했으므로 늘 되돌려도 같다).
    sqlx::query("rollback to savepoint one")
        .execute(&mut **tx)
        .await?;
    Ok((rows, took))
}

/// 물음 하나를 두 검색으로 — 같은 스냅숏에서 돌아, 그사이 쓰인 글 때문에 달라지지 않는다. (옛, 새) 차례로 돌려준다.
/// `table_first` 는 도는 차례다(먼저 돈 쪽이 디스크를 읽고 나중 쪽은 캐시를 본다).
pub async fn both(
    pool: &PgPool,
    b: &Binds<'_>,
    askers: &[String],
    table_first: bool,
) -> Result<(Answer, Answer), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("set transaction isolation level repeatable read, read only")
        .execute(&mut *tx)
        .await?;
    sqlx::query(SEARCH_TX_SETUP).execute(&mut *tx).await?;
    let out = if table_first {
        let new = timed(&mut tx, b, askers, Source::Table).await?;
        (timed(&mut tx, b, askers, Source::Message).await?, new)
    } else {
        let old = timed(&mut tx, b, askers, Source::Message).await?;
        (old, timed(&mut tx, b, askers, Source::Table).await?)
    };
    let _ = tx.rollback().await;
    Ok(out)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Compared {
    pub cases: usize,
    /// 결과가 한 줄이라도 있던 물음 — 0 이면 아무것도 견주지 못한 것이다.
    pub with_rows: usize,
    pub different: usize,
    pub old_timeouts: usize,
    pub new_timeouts: usize,
    /// 옛 검색은 끝났는데 새 검색만 시한에 걸린 물음.
    pub only_new_timeouts: usize,
    pub old_ms: Vec<u128>,
    pub new_ms: Vec<u128>,
}

impl Compared {
    pub fn passed(&self) -> bool {
        self.with_rows > 0 && self.different == 0 && self.only_new_timeouts == 0
    }
}

/// (본문, 채널, 글쓴이, 스레드, 쓴 시각, 그 채널을 보는 계정, 아무 계정).
type Sample = (String, String, String, String, String, String, String);

/// 아무 글이나 하나 — 기본 키가 무작위 uuid 라 색인에서 한 줄만 읽는다.
const SAMPLE_SQL: &str = "select left(m.body, 4000), m.channel_id::text, m.author_id::text, \
       coalesce(m.thread_root_id, m.id)::text, to_char(m.created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), \
       coalesce((select cm.account_id from channel_member cm where cm.channel_id = m.channel_id order by random() limit 1), m.author_id)::text, \
       (select a.id from account a order by random() limit 1)::text \
     from message m where m.id >= (select gen_random_uuid()) and m.deleted_at is null and m.kind not in ('progress', 'wake') \
     order by m.id limit 1";

/// 본문에서 검색어를 뽑는다 — 낱말·두 글자·가운데 세 글자·두 낱말·앞 세 글자·따옴표 구절.
fn query_from(body: &str, i: usize) -> String {
    let words: Vec<&str> = body
        .split_whitespace()
        .filter(|w| w.chars().count() >= 2)
        .collect();
    if words.is_empty() {
        return "ab".to_string();
    }
    let at = (i / 6 * 7 + i) % words.len();
    let word = words[at];
    let next = words[(at + 1) % words.len()];
    let cut = |s: &str, skip: usize, n: usize| s.chars().skip(skip).take(n).collect::<String>();
    match i % 6 {
        0 => cut(word, 0, 60),
        1 => cut(word, 0, 2),
        2 => cut(word, word.chars().count().saturating_sub(3) / 2, 3),
        3 => format!("{} {}", cut(word, 0, 60), cut(next, 0, 60)),
        4 => cut(word, 0, 3),
        _ => format!("\"{} {}\"", cut(word, 0, 60), cut(next, 0, 60)),
    }
}

/// 두 검색을 `cases` 번 견준다. 다른 결과가 나오면 물음의 모양과 줄 수만 적는다. 물음마다 걸린 만큼(적어도 `pause`) 쉰다.
pub async fn compare(
    pool: &PgPool,
    cases: usize,
    pause: Duration,
) -> Result<Compared, sqlx::Error> {
    let mut out = Compared::default();
    for i in 0..cases {
        let sample: Option<Sample> = sqlx::query_as(SAMPLE_SQL).fetch_optional(pool).await?;
        let Some((body, channel, author, thread, at, viewer, anyone)) = sample else {
            continue;
        };
        let query = query_from(&body, i);
        let filter = i / 6 % 7;
        let authors = [author];
        let askers = [anyone];
        let b = Binds {
            query: &query,
            me: &viewer,
            channel: (filter == 1).then_some(channel.as_str()),
            thread: (filter == 2).then_some(thread.as_str()),
            offset: if i / 84 % 2 == 1 { 50 } else { 0 },
            authors: (filter == 3).then_some(authors.as_slice()),
            after: (filter == 4).then_some(at.as_str()),
            before: None,
            has_attachment: (filter == 5).then_some(true),
            recent: i / 42 % 2 == 1,
        };
        let askers = if filter == 6 { &askers[..] } else { &[] };
        let started = Instant::now();
        let ((old, old_took), (new, new_took)) = both(pool, &b, askers, i % 2 == 1).await?;
        out.cases += 1;
        out.old_ms.push(old_took.as_millis());
        out.new_ms.push(new_took.as_millis());
        out.old_timeouts += usize::from(old.is_none());
        out.new_timeouts += usize::from(new.is_none());
        out.only_new_timeouts += usize::from(new.is_none() && old.is_some());
        if let (Some(old), Some(new)) = (&old, &new) {
            out.with_rows += usize::from(!old.is_empty());
            if old != new {
                out.different += 1;
                eprintln!(
                    "message search compare: DIFFERENT case={i} query_chars={} filter={filter} recent={} offset={} old_rows={} new_rows={} only_old={} only_new={}",
                    query.chars().count(),
                    b.recent,
                    b.offset,
                    old.len(),
                    new.len(),
                    old.iter().filter(|r| !new.contains(r)).count(),
                    new.iter().filter(|r| !old.contains(r)).count(),
                );
            }
        }
        tokio::time::sleep(started.elapsed().max(pause)).await;
    }
    Ok(out)
}

/// (가운데값, 95번째 백분위, 최댓값).
fn spread(ms: &[u128]) -> (u128, u128, u128) {
    let mut v = ms.to_vec();
    v.sort_unstable();
    let at = |p: usize| {
        v.get((v.len() * p / 100).min(v.len().saturating_sub(1)))
            .copied()
    };
    (
        at(50).unwrap_or(0),
        at(95).unwrap_or(0),
        v.last().copied().unwrap_or(0),
    )
}

// ── 대조 ────────────────────────────────────────────────────────────────────

/// 원본(검색 대상인 글)과 검색 표의 차이. 대기줄에 있는 글은 아직 처리 전이라 `waiting` 으로 따로 센다.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Checked {
    pub messages: i64,
    /// 원본에는 있는데 검색 표에 없다.
    pub missing: i64,
    /// 검색 표에만 있다(지운 글 등).
    pub extra: i64,
    /// 본문이나 검색 값이 다르다.
    pub different: i64,
    pub waiting: i64,
}

impl Checked {
    /// 옛 색인을 지워도 되는 상태인가 — 대기줄에서 건너뛴 글은 부르는 쪽이 따로 본다.
    pub fn clean(&self) -> bool {
        self.missing == 0 && self.extra == 0 && self.different == 0
    }
}

/// 값 대신 해시를 이어 붙인다 — 본문이 정렬·해시 표에 통째로 실리지 않는다. 한 문장이라 도는 동안의 쓰기에 흔들리지 않는다.
const CHECK_SQL: &str = "select count(m.id) as messages, \
       count(*) filter (where q.message_id is null and s.message_id is null) as missing, \
       count(*) filter (where q.message_id is null and m.id is null) as extra, \
       count(*) filter (where q.message_id is null and (m.b <> s.b or m.v <> s.v)) as different, \
       count(*) filter (where q.message_id is not null) as waiting \
     from (select id, md5(body) as b, md5(search::text) as v from message \
            where deleted_at is null and kind not in ('progress', 'wake')) m \
     full join (select message_id, md5(body) as b, md5(search::text) as v from message_search) s on s.message_id = m.id \
     left join (select distinct message_id from message_search_queue) q on q.message_id = coalesce(m.id, s.message_id)";

/// 원본과 검색 표를 대조한다. 두 표를 모두 읽으므로 시한을 넉넉히 둔다 — 한가한 때 한 번만 돌린다.
pub async fn check(pool: &PgPool) -> Result<Checked, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("select set_config('statement_timeout', '30min', true)")
        .execute(&mut *tx)
        .await?;
    let (messages, missing, extra, different, waiting) =
        sqlx::query_as(CHECK_SQL).fetch_one(&mut *tx).await?;
    let _ = tx.rollback().await;
    Ok(Checked {
        messages,
        missing,
        extra,
        different,
        waiting,
    })
}

// ── 손 도구 ─────────────────────────────────────────────────────────────────

/// `HARKROOM_MESSAGE_SEARCH_TOOL=compare`. 어긋나거나 견줄 준비가 안 됐으면 `Err`.
pub async fn compare_tool(pool: &PgPool, cases: usize, pause: Duration) -> Result<(), String> {
    let failed = |e: sqlx::Error| format!("message search compare: {}", crate::db_trace::kind(&e));
    let why = not_ready(pool).await.map_err(failed)?;
    if !why.is_empty() {
        return Err(format!(
            "message search compare: not ready — {}",
            why.join("; ")
        ));
    }
    let c = compare(pool, cases, pause).await.map_err(failed)?;
    let (old, new) = (spread(&c.old_ms), spread(&c.new_ms));
    eprintln!(
        "message search compare: cases={} with_rows={} different={} old_timeouts={} new_timeouts={} only_new_timeouts={} \
         old_ms(p50/p95/max)={}/{}/{} new_ms(p50/p95/max)={}/{}/{}",
        c.cases,
        c.with_rows,
        c.different,
        c.old_timeouts,
        c.new_timeouts,
        c.only_new_timeouts,
        old.0,
        old.1,
        old.2,
        new.0,
        new.1,
        new.2
    );
    if c.passed() {
        Ok(())
    } else {
        Err("message search compare: FAILED".to_string())
    }
}

/// `HARKROOM_MESSAGE_SEARCH_TOOL=check`. 0건이 아니면 `Err`.
pub async fn check_tool(pool: &PgPool) -> Result<(), String> {
    let failed = |e: sqlx::Error| format!("message search check: {}", crate::db_trace::kind(&e));
    let missing = crate::write::missing_in(pool, READ_PRIVILEGES, &[])
        .await
        .map_err(failed)?;
    if !missing.is_empty() {
        return Err(format!(
            "message search check: missing privileges {missing:?}"
        ));
    }
    let c = check(pool).await.map_err(failed)?;
    let (_, skipped, _) = crate::loops::message_search::backlog(pool)
        .await
        .map_err(failed)?;
    eprintln!(
        "message search check: messages={} missing={} extra={} different={} waiting={} skipped={skipped}",
        c.messages, c.missing, c.extra, c.different, c.waiting
    );
    if c.clean() && skipped == 0 {
        Ok(())
    } else {
        Err("message search check: FAILED".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_cover_every_shape() {
        let body = "검색 색인을 고친다 hello";
        assert_eq!(query_from(body, 1).chars().count(), 2);
        assert_eq!(query_from(body, 2).chars().count(), 3);
        assert!(query_from(body, 3).contains(' '));
        assert!(query_from(body, 5).starts_with('"'));
        assert_eq!(query_from("", 0), "ab");
        // 256 단위 상한(검색 질의의 검사)을 넘지 않는다.
        let long = "😀".repeat(500);
        for i in 0..6 {
            assert!(query_from(&long, i).encode_utf16().count() <= 256);
        }
    }

    #[test]
    fn nothing_compared_is_not_a_pass() {
        assert!(!Compared::default().passed());
        assert_eq!(spread(&[]), (0, 0, 0));
        assert_eq!(spread(&[3, 1, 2]), (2, 3, 3));
    }
}
