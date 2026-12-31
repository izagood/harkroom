//! C4a-6b — `message.search`. [`super::tools`] 와 같은 약속이다 — TS 와 **같은 글자**(대조: `rustFrontDb.test.ts` 의 MCP 줄),
//! zod 가 그대로 받는 인자만, DB 오류·모르는 꼴은 TS 로.
//!
//! - 문장은 TS 정본 `SEARCH_MESSAGES_SQL`(`services/messages.ts`, 정렬 두 갈래)을 `golden/sql_fragments.json` 에서 읽는다.
//!   가시성 술어·스코프·거르기는 그 문장 안에 있다.
//! - 답하지 않고 TS 로 넘기는 것(보수적으로):
//!   - `after`·`before` 가 zod `datetime({ offset: true })` 를 지나지 못하면(그 거절 문구는 TS 몫).
//! - 질의의 `@handle` 은 TS `normalizeSearchQuery` 처럼 저장 토큰으로 바꾼다([`normalize_search_query`](crate::core::mention_parse::normalize_search_query)).
//! - 결과: TS `searchMessages` 처럼 `limit + 1`(51)을 떠서 50 을 싣고, `hasMore` 는 `searchHasMore`(천장 1000).
//!   그 뒤 `message.read` 와 같은 `denormalizeBodies` → `markSystemLines`([`super::tools::denormalize_marked`]).
//! - 글을 찾는 길은 둘이다([`Source`]) — 옛 길은 `message` 의 색인, 새 길은 검색 표(298)와 대기줄. 문장은 후보를 좁히는 조건만
//!   다르고 일치·삭제·채널 권한·순위는 두 길 모두 원본 `message`·`channel` 에서 본다. 기본은 옛 길이다([`crate::core::search_table`]).
use super::respond::{minify, text_result};
use super::tools::{denormalize_marked, err, opt_int, opt_uuid};
use crate::auth::Account;
use serde_json::Value;
use sqlx::PgPool;

/// TS `SEARCH_MAX_OFFSET`.
pub(crate) const SEARCH_MAX_OFFSET: i64 = 1000;
/// TS `SEARCH_MAX_AUTHORS`.
pub(crate) const SEARCH_MAX_AUTHORS: usize = 10;
/// TS MCP 는 `limit` 을 주지 않는다 — `searchMessages` 의 기본 50.
pub(crate) const LIMIT: i64 = 50;

/// 골든 문장을 감싸 행마다 JSON 글자 하나를 낸다. 맨 겉 `createdAt`·`editedAt` 만 JS `toISOString()` 꼴로(첨부 요약 안에는
/// 시각 칸이 없다). 행 순서는 TS 문장의 `order by` 그대로 — 정렬된 부분 질의를 `json_agg` 로 모으고 `with ordinality` 로 펼친다.
fn rows_sql(golden: &str) -> String {
    format!(
        "select (select json_object_agg(e.key, case \
             when e.key in ('createdAt', 'editedAt') and json_typeof(e.value) = 'string' \
               then to_json(to_char((e.value #>> '{{}}')::timestamptz at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) \
             else e.value end order by e.ord) \
           from json_each(r.v) with ordinality as e(key, value, ord))::text \
         from (select coalesce(json_agg(t), '[]'::json) as j from ({golden}) t) a, \
              json_array_elements(a.j) with ordinality as r(v, n) \
         order by r.n"
    )
}

/// 검색어에 맞는 글을 어디에서 찾나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `message` 의 검색 색인(기본).
    Message,
    /// 검색 표 `message_search` 와 아직 색인되지 않은 글의 대기줄 `message_search_queue`(298).
    Table,
}

/// 골든 검색 문장. [`Source::Table`] 이면 일치 조건 앞에 「후보 번호 안에 있다」를 더한다.
///
/// - 후보는 검색 표에서 맞는 글과 대기줄에 있는 글 전부다. 한 문장(한 스냅숏)이라 그사이 표로 옮겨진 글이 양쪽에서 빠지지 않고,
///   `union` 이 겹친 번호를 하나로 만든다. 일치는 원본에서 다시 본다 — 사본에 남은 지운 글·고치기 전 본문은 결과에 나오지 않는다.
/// - `is true` 는 원본의 일치 조건이 `message` 의 옛 검색 색인을 타지 못하게 한다(뜻은 같다). 후보는 새 표에서만 찾으므로 실행 계획이
///   옛 색인이 있든 없든 같다.
/// - 대기줄을 배열로 한 번 감싸는 것은 어림 때문이다. 줄이 빠르게 드나드는 표라 통계가 틀리기 쉽고, 크게 어림하면 드문 낱말 하나를
///   찾는 데 `message` 를 통째로 훑는다(`tests/scale_explain.rs`). 배열은 길이와 상관없이 작게 어림한다.
pub fn golden_sql(recent: bool, source: Source) -> String {
    let key = if recent {
        "search_messages_recent"
    } else {
        "search_messages_relevance"
    };
    let golden = crate::core::channels::frag(key);
    if source == Source::Message {
        return golden.to_string();
    }
    let (head, rest) = golden
        .split_once("where (")
        .expect("search golden: match start");
    let (matches, tail) = rest
        .split_once(") and m.deleted_at is null")
        .expect("search golden: match end");
    let copy = matches
        .replace("m.search", "s.search")
        .replace("m.body", "s.body");
    assert!(
        !copy.contains("m.") && copy.contains("s.search @@") && copy.contains("lower(s.body)"),
        "{key}: match condition"
    );
    format!(
        "{head}where m.id in (\
           select s.message_id from message_search s where ({copy}) \
           union select unnest(array(select q.message_id from message_search_queue q))\
         ) and ({matches}) is true and m.deleted_at is null{tail}"
    )
}

/// 정렬 두 갈래 × 찾는 길 두 갈래의 문장을 한 번만 짓는다.
struct Texts([String; 4]);

impl Texts {
    fn build(f: impl Fn(bool, Source) -> String) -> Self {
        Texts([
            f(false, Source::Message),
            f(true, Source::Message),
            f(false, Source::Table),
            f(true, Source::Table),
        ])
    }

    fn get(&self, recent: bool, source: Source) -> &str {
        &self.0[usize::from(recent) + 2 * usize::from(source == Source::Table)]
    }
}

pub fn sql(recent: bool, source: Source) -> &'static str {
    static S: std::sync::OnceLock<Texts> = std::sync::OnceLock::new();
    S.get_or_init(|| Texts::build(|r, s| rows_sql(&golden_sql(r, s))))
        .get(recent, source)
}

/// 동시에 도는 검색 문장의 상한(파드당). 읽기 풀(`READ_POOL_CONNECTIONS`)을 인증 확인 등 다른 요청과 같이 쓰므로, 검색이
/// 풀을 다 쥐지 못하게 이보다 작게 둔다(`main.rs` 의 컴파일 검사). 한글 부분 일치처럼 색인을 못 타는 질의는 message 를
/// 전부 훑어 수 초씩 연결을 쥔다 — 타이핑마다 검색이 나가면 풀이 막혀 로그인 확인까지 `pool timed out` 으로 실패했다.
pub const SEARCH_CONCURRENCY: usize = 2;
/// 자리를 기다리는 시한 — 넘기면 `Busy`(503). 옛 질의가 자리를 쥐고 있어도 다음 타이핑은 곧 실패로 끝난다.
const SEARCH_GATE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
/// 검색 문장 하나의 시한(`statement_timeout`, 트랜잭션 범위). 넘기면 DB 가 문장을 끊고 `Timeout`(503) — 연결을 20초씩 쥐지 않는다.
pub const SEARCH_STATEMENT_TIMEOUT_MS: u64 = 5_000;
/// 검색 트랜잭션 머리에서 한 번 거는 설정 — [`SEARCH_STATEMENT_TIMEOUT_MS`] 와 `plan_cache_mode = force_custom_plan`.
/// `set_config(…, true)` 는 `set local` 과 같다(그 트랜잭션에만 걸리고 연결이 풀로 돌아갈 때 남지 않는다). 둘을 한 문장으로 묶어 왕복을
/// 늘리지 않는다. sqlx 는 글자로 지은 SQL 을 받지 않는다 — 값이 상수와 같은지는 시험이 본다.
///
/// 맞춤 계획을 강제하는 까닭: sqlx 는 검색 문장을 연결마다 prepared 로 재사용하는데, PG 는 같은 문장을 다섯 번 돌린 뒤 generic plan 으로
/// 바꿀 수 있고 바뀌면 그 연결에서 계속 쓴다. generic plan 에선 `char_length($1) >= 3`·`$n is null or …` 범위 술어가 값으로 접히지 않아
/// 짧은 낱말도 trigram 색인을 통째로 훑는다.
pub const SEARCH_TX_SETUP: &str = "select set_config('statement_timeout', '5000', true), set_config('plan_cache_mode', 'force_custom_plan', true)";
/// [`sql`] 에 「`$11` 의 계정이 모두 그 채널을 본다」를 가시성 술어 바로 뒤에 더한 문장.
fn sql_for_askers(recent: bool, source: Source) -> &'static str {
    static S: std::sync::OnceLock<Texts> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        Texts::build(|r, s| {
            let seen = crate::core::channels::frag("channel_visible_c_p1uuid")
                .replace("$1::uuid", "$3::uuid");
            let g = golden_sql(r, s);
            assert_eq!(g.matches(&seen).count(), 1, "가시성 술어 자리");
            let both = format!(
                "{seen} and {}",
                crate::core::principal_read::all_see_expr(11)
            );
            rows_sql(&g.replace(&seen, &both))
        })
    })
    .get(recent, source)
}

static SEARCH_GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(SEARCH_CONCURRENCY);

/// 검색 문장에 넣는 값 — 골든 문장의 `$1..$10` 순서.
pub struct Binds<'a> {
    pub query: &'a str,
    pub me: &'a str,
    pub channel: Option<&'a str>,
    pub thread: Option<&'a str>,
    pub offset: i64,
    pub authors: Option<&'a [String]>,
    pub after: Option<&'a str>,
    pub before: Option<&'a str>,
    /// MCP 는 `null`(거르지 않음)을 넘긴다 — 문장이 `$10 is not true` 라 `None` 과 `Some(false)` 는 같은 결과다.
    pub has_attachment: Option<bool>,
    pub recent: bool,
}

#[derive(Debug)]
pub enum SearchFail {
    /// 검색 자리가 [`SEARCH_GATE_WAIT`] 안에 나지 않았다.
    Busy,
    /// 문장이 [`SEARCH_STATEMENT_TIMEOUT_MS`] 를 넘겨 DB 가 끊었다(SQLSTATE 57014).
    Timeout,
    Db(sqlx::Error),
}

pub(crate) fn is_statement_timeout(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("57014"))
}

/// 검색 문장을 돌린다 — 동시 상한([`SEARCH_CONCURRENCY`]) 안에서, [`SEARCH_TX_SETUP`] 을 건 트랜잭션 하나로.
/// REST `GET /search` 와 MCP `message.search` 가 같이 쓴다(DB 시험 `tests/search_custom_plan.rs` 도 부른다).
pub async fn fetch_rows(pool: &PgPool, b: &Binds<'_>) -> Result<Vec<String>, SearchFail> {
    fetch_rows_for(pool, b, &[]).await
}

/// [`fetch_rows`] 를 `askers` 모두가 보는 채널로 좁힌 것. 비어 있으면 같은 문장이다. 찾는 길은 기동 때 정한 것이다.
pub async fn fetch_rows_for(
    pool: &PgPool,
    b: &Binds<'_>,
    askers: &[String],
) -> Result<Vec<String>, SearchFail> {
    // 검색 자리에 더해 무거운 읽기 전체의 자리도 잡는다 — 검색과 스레드·받은함 조회가 함께 몰려도 풀이 다 차지 않는다.
    let seat = async {
        let own = SEARCH_GATE.acquire().await.ok()?;
        crate::core::read_gate::seat_with(own).await
    };
    let seat = match tokio::time::timeout(SEARCH_GATE_WAIT, seat).await {
        Ok(Some(s)) => s,
        _ => return Err(SearchFail::Busy),
    };
    let mut conn = seat.conn(pool).await.map_err(SearchFail::Db)?;
    let mut tx = sqlx::Connection::begin(&mut *conn)
        .await
        .map_err(SearchFail::Db)?;
    sqlx::query(SEARCH_TX_SETUP)
        .execute(&mut *tx)
        .await
        .map_err(SearchFail::Db)?;
    let rows = query_rows(&mut tx, b, askers, crate::core::search_table::source()).await;
    match rows {
        Ok(r) => {
            // 읽기만 했다 — 되돌려도 같다. 실패해도 연결은 풀이 정리한다.
            let _ = tx.rollback().await;
            Ok(r)
        }
        Err(e) if is_statement_timeout(&e) => Err(SearchFail::Timeout),
        Err(e) => Err(SearchFail::Db(e)),
    }
}

/// 검색 문장 하나 — [`SEARCH_TX_SETUP`] 은 부르는 쪽 트랜잭션이 걸어 둔다.
pub(crate) async fn query_rows(
    conn: &mut sqlx::PgConnection,
    b: &Binds<'_>,
    askers: &[String],
    source: Source,
) -> Result<Vec<String>, sqlx::Error> {
    let text = if askers.is_empty() {
        sql(b.recent, source)
    } else {
        sql_for_askers(b.recent, source)
    };
    let mut q = sqlx::query_scalar::<_, String>(text)
        .bind(b.query)
        .bind(LIMIT + 1)
        .bind(b.me)
        .bind(b.channel)
        .bind(b.thread)
        .bind(b.offset)
        .bind(b.authors)
        .bind(b.after)
        .bind(b.before)
        .bind(b.has_attachment);
    if !askers.is_empty() {
        q = q.bind(askers);
    }
    q.fetch_all(conn).await
}

/// TS `searchHasMore`.
pub(crate) fn has_more(fetched: usize, limit: i64, offset: i64) -> bool {
    fetched as i64 > limit && offset + limit <= SEARCH_MAX_OFFSET
}

/// 인자 — zod 스키마(`searchInput` 조각)가 그대로 받는 것만. 틀린 꼴이나 TS 에 맡길 것은 `None`.
#[derive(Debug, PartialEq)]
struct Args {
    query: String,
    channel: Option<String>,
    thread: Option<String>,
    offset: i64,
    authors: Option<Vec<String>>,
    has_attachment: Option<bool>,
    recent: bool,
    after: Option<String>,
    before: Option<String>,
}

fn parse(args: &Value) -> Option<Args> {
    let o = args.as_object()?;
    // `z.string().min(1).max(256)` — JS 길이(UTF-16 단위).
    let query = o.get("query")?.as_str()?;
    let n = query.encode_utf16().count();
    if !(1..=256).contains(&n) {
        return None;
    }
    // zod `datetime({ offset: true })` — 틀리면 TS 가 거절한다(그 문구째로).
    let after = opt_datetime(o.get("after"))?;
    let before = opt_datetime(o.get("before"))?;
    let authors = match o.get("authorIds") {
        None => None,
        Some(v) => {
            let a = v.as_array()?;
            if a.len() > SEARCH_MAX_AUTHORS {
                return None;
            }
            let ids = a
                .iter()
                .map(|x| {
                    x.as_str()
                        .filter(|s| crate::core::channels::is_uuid(s))
                        .map(str::to_owned)
                })
                .collect::<Option<Vec<_>>>()?;
            // TS: `authorIds?.length ? … : null` — 빈 배열은 거르지 않는다.
            (!ids.is_empty()).then_some(ids)
        }
    };
    let has_attachment = match o.get("hasAttachment") {
        None => None,
        Some(v) => Some(v.as_bool()?),
    };
    let recent = match o.get("sort") {
        None => false,
        Some(Value::String(s)) if s == "relevance" => false,
        Some(Value::String(s)) if s == "recent" => true,
        Some(_) => return None,
    };
    Some(Args {
        query: query.to_owned(),
        channel: opt_uuid(args, "channelId")?,
        thread: opt_uuid(args, "threadRootId")?,
        offset: opt_int(args, "offset", 0, SEARCH_MAX_OFFSET)?.unwrap_or(0),
        authors,
        has_attachment,
        recent,
        after,
        before,
    })
}

/// 없으면 `Some(None)`, zod 가 받는 문자열이면 `Some(Some(s))`, 그 밖은 `None`(TS 로).
fn opt_datetime(v: Option<&Value>) -> Option<Option<String>> {
    match v {
        None => Some(None),
        Some(Value::String(s)) if zod_datetime_offset(s) => Some(Some(s.clone())),
        Some(_) => None,
    }
}

/// zod 3.25 `z.string().datetime({ offset: true })` 의 정규식 그대로(`\d` 는 ASCII 숫자).
pub fn zod_datetime_offset(s: &str) -> bool {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            "^((([0-9][0-9][2468][048]|[0-9][0-9][13579][26]|[0-9][0-9]0[48]|[02468][048]00|[13579][26]00)-02-29|",
            "[0-9]{4}-((0[13578]|1[02])-(0[1-9]|[12][0-9]|3[01])|(0[469]|11)-(0[1-9]|[12][0-9]|30)|(02)-(0[1-9]|1[0-9]|2[0-8]))))",
            "T([01][0-9]|2[0-3]):[0-5][0-9](:[0-5][0-9](\\.[0-9]+)?)?",
            "(Z|([+-][0-9]{2}:?[0-9]{2}))$"
        ))
        .expect("datetime regex")
    });
    RE.is_match(s)
}

pub async fn answer(pool: &PgPool, me: &Account, args: &Value) -> Option<String> {
    answer_for(pool, me, args, &[]).await
}

/// [`answer`] 를 `askers` 모두가 보는 채널로 좁힌 것.
pub async fn answer_for(
    pool: &PgPool,
    me: &Account,
    args: &Value,
    askers: &[String],
) -> Option<String> {
    let a = parse(args)?;
    // 볼 수 없는 채널을 범위로 주면 REST 의 403 과 같은 거절(TS 와 같은 문장).
    if let Some(ch) = a.channel.as_deref()
        && !(crate::core::channels::visible(pool, &me.id, ch)
            .await
            .ok()?
            && crate::core::principal_read::all_see(pool, askers, ch)
                .await
                .ok()?)
    {
        return Some(err("forbidden", "not a member of this channel"));
    }
    // TS `normalizeSearchQuery` — `@handle` 을 저장 토큰(`<@id>`)으로.
    let query = crate::core::mention_parse::normalize_search_query(pool, &a.query)
        .await
        .ok()?;
    let binds = Binds {
        query: &query,
        me: &me.id,
        channel: a.channel.as_deref(),
        thread: a.thread.as_deref(),
        offset: a.offset,
        authors: a.authors.as_deref(),
        after: a.after.as_deref(),
        before: a.before.as_deref(),
        has_attachment: a.has_attachment,
        recent: a.recent,
    };
    let rows = match fetch_rows_for(pool, &binds, askers).await {
        Ok(r) => r,
        Err(SearchFail::Busy) => {
            return Some(err(
                "search_busy",
                "too many searches running — try again shortly",
            ));
        }
        Err(SearchFail::Timeout) => {
            return Some(err(
                "search_timeout",
                "search took too long — narrow the query (channel, author, date) or use a longer word",
            ));
        }
        Err(SearchFail::Db(_)) => return None,
    };
    let more = has_more(rows.len(), LIMIT, a.offset);
    let page: Vec<String> = rows
        .iter()
        .take(LIMIT as usize)
        .map(|r| minify(r))
        .collect();
    let arr = denormalize_marked(pool, &page).await?;
    Some(text_result(&format!(
        "{{\"messages\":{arr},\"hasMore\":{more}}}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const U: &str = "00000000-0000-4000-8000-000000000001";

    #[test]
    fn args_follow_zod_or_go_to_ts() {
        let ok = parse(&json!({ "query": "검색", "extra": 1 })).unwrap();
        assert_eq!((ok.offset, ok.recent, ok.authors), (0, false, None));
        let full = parse(&json!({
            "query": "x", "channelId": U, "threadRootId": U, "offset": 1000,
            "authorIds": [U], "hasAttachment": false, "sort": "recent",
        }))
        .unwrap();
        assert_eq!(full.authors, Some(vec![U.to_owned()]));
        assert!(full.recent && full.has_attachment == Some(false));
        assert_eq!(
            parse(&json!({ "query": "x", "authorIds": [] }))
                .unwrap()
                .authors,
            None
        );
        // 256 UTF-16 단위까지 — 이모지 하나는 2 단위.
        assert!(parse(&json!({ "query": "가".repeat(256) })).is_some());
        assert!(parse(&json!({ "query": "😀".repeat(129) })).is_none());
        for bad in [
            json!({}),
            json!({ "query": "" }),
            json!({ "query": 1 }),
            json!({ "query": "x", "after": "2026-11-15" }),
            json!({ "query": "x", "before": 1 }),
            json!({ "query": "x", "offset": 1001 }),
            json!({ "query": "x", "offset": -1 }),
            json!({ "query": "x", "offset": 1.5 }),
            json!({ "query": "x", "offset": null }),
            json!({ "query": "x", "channelId": "nope" }),
            json!({ "query": "x", "authorIds": ["nope"] }),
            json!({ "query": "x", "authorIds": vec![U; 11] }),
            json!({ "query": "x", "hasAttachment": "true" }),
            json!({ "query": "x", "sort": "old" }),
            json!("x"),
        ] {
            assert!(parse(&bad).is_none(), "{bad}");
        }
        let a = parse(&json!({ "query": "x", "after": "2026-11-15T00:00:00Z", "before": "2026-11-16T09:00-0500" })).unwrap();
        assert_eq!(a.after.as_deref(), Some("2026-11-15T00:00:00Z"));
        assert_eq!(a.before.as_deref(), Some("2026-11-16T09:00-0500"));
    }

    #[test]
    fn tx_setup_matches_constants() {
        assert_eq!(
            SEARCH_TX_SETUP,
            format!(
                "select set_config('statement_timeout', '{SEARCH_STATEMENT_TIMEOUT_MS}', true), \
                 set_config('plan_cache_mode', 'force_custom_plan', true)"
            )
        );
        // 클라이언트 GET 시한(20초)보다 한참 짧아야 사람이 「요청 실패」 대신 서버의 답을 받는다.
        const { assert!(SEARCH_STATEMENT_TIMEOUT_MS < 20_000) };
    }

    #[test]
    fn has_more_stops_at_ceiling() {
        assert!(has_more(51, 50, 0));
        assert!(!has_more(50, 50, 0));
        assert!(has_more(51, 50, 950));
        assert!(!has_more(51, 50, 951));
    }

    #[test]
    fn golden_statements_load() {
        for source in [Source::Message, Source::Table] {
            assert!(sql(false, source).contains("ts_rank(m.search"));
            assert!(sql(true, source).contains("m.created_at desc, m.seq desc"));
            for recent in [false, true] {
                assert!(sql_for_askers(recent, source).contains("$11::uuid[]"));
            }
            assert_eq!(
                sql(false, source).contains("message_search"),
                source == Source::Table
            );
        }
    }
}
