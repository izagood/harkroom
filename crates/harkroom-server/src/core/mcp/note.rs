//! C4b B2-1 — `thread.note`(읽기·덮어쓰기·지우기)를 Rust 가 답한다. TS `mcpPlugin.ts` 의 그 도구와 `services/threadNote.ts`
//! (`threadRootChannel`·`getThreadNote`·`setThreadNote`)를 같은 글자로 옮긴다.
//!
//! - zod 가 거절할 인자(uuid 아님·본문 0자/4000자 넘음·날짜 꼴 아님)도 Rust 가 답한다 — SDK(1.30, zod 3.25)가 핸들러 앞에서 내는
//!   도구 오류 `MCP error -32602: Input validation error: Invalid arguments for tool thread.note: …`(`isError: true`)와 같은 글자.
//!   인자 자체가 객체가 아니면(없음·`null`·배열 — SDK 의 요청 꼴 검사에 먼저 걸린다) 지금처럼 `None`(TS).
//! - 쓰기 전 DB 오류(루트·채널·읽기)는 [`super::db_retry`] 와 같은 간격으로 다시 돌고, 끝내 안 되면 TS 로 넘기지 않고
//!   `temporarily_unavailable`(TS 가 꺼졌을 때 앞단이 내는 답과 같은 꼴). 쓰기 트랜잭션을 연 뒤의 오류는 `internal`(security W1).
//! - 쓰기 검사는 TS `scanWrite(body)` 와 같은 [`crate::core::content_scan::scan_write`]. 걸려도 저장하고 `flag_reason` 에 남긴다.
//! - TC13 — 쓰기·지우기에는 판 대조(`ifUpdatedAt`)가 필수다. 없으면 `if_updated_at_required`, 다르면 `conflict` 이고 둘 다 지금
//!   `updatedAt`·`body` 를 실어 다시 읽지 않고 합칠 수 있게 한다(부른 에이전트 자신의 메모다). 읽기는 그대로 인자 없이 된다.
//! - 백그라운드 회차의 읽기 전용 관문(`bg_note_read_only`)은 TS `/mcp/admit` 이 이미 봤다([`super::route::serve`]).
use super::tools::err;
use crate::auth::Account;
use serde_json::Value;
use sqlx::PgPool;

/// TS `MAX_THREAD_NOTE_LENGTH`.
pub const MAX_THREAD_NOTE_LENGTH: usize = 4000;

/// 쓰기 풀에 있어야 하는 권한 — 없으면 `main.rs` 가 이 도구를 TS 에 둔다.
pub const THREAD_NOTE_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_note", "SELECT"),
    ("thread_note", "INSERT"),
    ("thread_note", "UPDATE"),
    ("thread_note", "DELETE"),
];

/// P2a D1 — 작업 메모 표(마이그 250)의 권한. 없으면 작업 범위를 끄고 스레드 메모로만 돈다(메모 자체는 그대로 Rust).
pub const WORK_NOTE_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_work_note", "SELECT"),
    ("thread_work_note", "INSERT"),
    ("thread_work_note", "UPDATE"),
    ("thread_work_note", "DELETE"),
];

static WORK_NOTE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 작업 메모를 켠다(기동 때 [`WORK_NOTE_PRIVILEGES`] 가 다 있을 때 한 번).
pub fn enable_work_note() {
    WORK_NOTE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 이 턴의 메모 열쇠 — `''` 면 스레드 메모(옛 동작·스위치 꺼짐), 아니면 작업 id.
async fn note_key(
    read: &PgPool,
    me: &str,
    channel: &str,
    root: &str,
    cause: Option<&str>,
) -> Result<String, sqlx::Error> {
    if !WORK_NOTE.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(String::new());
    }
    crate::core::work_scope::turn_work(read, me, channel, root, cause).await
}

/// timestamptz → JS `toISOString()` 꼴(밀리초 버림). `thread.note.list`(reads2)와 같은 식.
macro_rules! iso {
    () => {
        "to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
    };
}

/// 인자 `body`: 없음 = 읽기, `null` = 지우기, 문자열 = 덮어쓰기.
#[derive(Debug, PartialEq, Eq)]
enum BodyArg<'a> {
    Read,
    Delete,
    Write(&'a str),
}

/// zod v3 `getParsedType` 의 이름 — JSON 이 낼 수 있는 값만(`undefined`·`nan` 은 오지 않는다).
pub(super) fn zod_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn expected_string(v: &Value) -> String {
    format!("Expected string, received {}", zod_type(v))
}

/// `z.string().uuid()` — `Err` 는 zod 문구.
fn root_arg(o: &serde_json::Map<String, Value>) -> Result<&str, String> {
    match o.get("threadRootId") {
        None => Err("Required".into()),
        Some(Value::String(s)) if crate::core::channels::is_uuid(s) => Ok(s),
        Some(Value::String(_)) => Err("Invalid uuid".into()),
        Some(v) => Err(expected_string(v)),
    }
}

/// `z.string().min(1).max(4000).nullable().optional()` — 길이는 UTF-16. `Err` 는 zod 문구.
fn body_arg(o: &serde_json::Map<String, Value>) -> Result<BodyArg<'_>, String> {
    match o.get("body") {
        None => Ok(BodyArg::Read),
        Some(Value::Null) => Ok(BodyArg::Delete),
        Some(Value::String(s)) => match s.encode_utf16().count() {
            0 => Err("String must contain at least 1 character(s)".into()),
            n if n > MAX_THREAD_NOTE_LENGTH => Err(format!(
                "String must contain at most {MAX_THREAD_NOTE_LENGTH} character(s)"
            )),
            _ => Ok(BodyArg::Write(s)),
        },
        Some(v) => Err(expected_string(v)),
    }
}

/// `ifUpdatedAt` 이 고르는 판 검사.
#[derive(Debug, PartialEq, Eq)]
enum Guard {
    /// 없음 — 읽기만 된다. 쓰기·지우기는 `if_updated_at_required`(TC13).
    Any,
    /// `null` = 아직 없어야 함, 날짜 = 그 판이어야 함.
    Expect(Option<String>),
    /// zod 는 통과하나 JS 가 `Invalid Date`(또는 ISO 로 못 적는 해)로 읽는 값 — TS 의 `getTime()` 비교는 늘 다르다 → 늘 `conflict`.
    Never,
}

/// `z.string().datetime({ offset: true }).nullable().optional()` — `Err` 는 zod 문구.
fn guard_arg(o: &serde_json::Map<String, Value>) -> Result<Guard, String> {
    match o.get("ifUpdatedAt") {
        None => Ok(Guard::Any),
        Some(Value::Null) => Ok(Guard::Expect(None)),
        Some(Value::String(s)) => match crate::write::zod_datetime_offset(s) {
            Ok(Some(iso)) => Ok(Guard::Expect(Some(iso))),
            Ok(None) => Ok(Guard::Never),
            Err(()) => Err("Invalid datetime".into()),
        },
        Some(v) => Err(expected_string(v)),
    }
}

/// SDK `validateToolInput` 의 거절 — `McpError(InvalidParams)` 를 `createToolError` 로 싼 결과. 이슈는 스키마 키 순서, 한 줄에 하나
/// (`<문구> at <키>`).
fn invalid(issues: &[(&str, String)]) -> String {
    sdk_invalid("thread.note", issues)
}

/// [`invalid`] 의 도구 이름을 받는 꼴 — `message.read`([`super::tools`])도 같은 글자를 쓴다.
pub(super) fn sdk_invalid(tool: &str, issues: &[(&str, String)]) -> String {
    let lines: Vec<String> = issues.iter().map(|(k, m)| format!("{m} at {k}")).collect();
    let text = format!(
        "MCP error -32602: Input validation error: Invalid arguments for tool {tool}: {}",
        lines.join("\n")
    );
    format!(
        "{{\"content\":[{{\"type\":\"text\",\"text\":{}}}],\"isError\":true}}",
        Value::String(text)
    )
}

/// 인자 셋. `Err(None)` = 객체가 아님(TS), `Err(Some(답))` = zod 거절.
fn parse(args: &Value) -> Result<(&str, BodyArg<'_>, Guard), Option<String>> {
    let o = args.as_object().ok_or(None)?;
    let (root, body, guard) = (root_arg(o), body_arg(o), guard_arg(o));
    let mut issues = Vec::new();
    if let Err(m) = &root {
        issues.push(("threadRootId", m.clone()));
    }
    if let Err(m) = &body {
        issues.push(("body", m.clone()));
    }
    if let Err(m) = &guard {
        issues.push(("ifUpdatedAt", m.clone()));
    }
    match (root, body, guard) {
        (Ok(r), Ok(b), Ok(g)) => Ok((r, b, g)),
        _ => Err(Some(invalid(&issues))),
    }
}

fn json(v: Value) -> String {
    super::respond::text_result(&v.to_string())
}

/// 키 순서를 TS 객체 리터럴 그대로 둔 JSON 객체 글자 — `serde_json::Map` 은 키를 abc 순으로 늘어놓는다.
fn obj(pairs: &[(&str, String)]) -> String {
    let body: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}:{v}", Value::from(*k)))
        .collect();
    format!("{{{}}}", body.join(","))
}

fn internal() -> String {
    err("internal", "the write failed; it was not retried")
}

/// TS `threadRootChannel` — `Err(code)` 는 `not_found`·`not_root`.
async fn root_channel(
    read: &PgPool,
    root: &str,
) -> Result<Result<String, &'static str>, sqlx::Error> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "select channel_id::text, thread_root_id::text from message where id = $1::uuid and deleted_at is null",
    )
    .bind(root)
    .fetch_optional(read)
    .await?;
    Ok(match row {
        None => Err("not_found"),
        Some((_, Some(_))) => Err("not_root"),
        Some((c, None)) => Ok(c),
    })
}

pub async fn answer(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    // SDK 는 핸들러 앞에서 인자를 검사한다 — 사람 계정 거절보다 먼저.
    let (root, body, guard) = match parse(args) {
        Ok(p) => p,
        Err(reply) => return reply,
    };
    // 사람 계정에는 실어 줄 러너가 없다(TS 와 같은 첫 거절).
    if me.kind != "agent" {
        return Some(err("agents_only", "스레드 메모는 에이전트만 쓴다"));
    }
    // 쓰기 전 DB 오류만 `Err` 로 온다(아직 아무것도 안 썼다) — 다시 돈다. TS 로는 넘기지 않는다.
    for n in 0..super::db_retry::ATTEMPTS {
        if let Ok(r) = attempt(read, write, me, root, &body, &guard, cause).await {
            return Some(r);
        }
        if let Some(ms) = super::db_retry::GAPS_MS.get(n) {
            tokio::time::sleep(std::time::Duration::from_millis(*ms)).await;
        }
    }
    Some(super::db_retry::unavailable("thread.note"))
}

/// 한 번 답해 본다. `Err` 는 쓰기 트랜잭션을 열기 전의 DB 오류뿐이다.
async fn attempt(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    root: &str,
    body: &BodyArg<'_>,
    guard: &Guard,
    cause: Option<&str>,
) -> Result<String, sqlx::Error> {
    let channel = match root_channel(read, root).await? {
        Err("not_found") => return Ok(err("not_found", "그런 글이 없다")),
        Err(_) => {
            return Ok(err(
                "not_root",
                "스레드 루트 글의 id 를 줘라(대화 프롬프트 맨 위의 threadRootId)",
            ));
        }
        Ok(channel) => {
            if !crate::core::channels::visible(read, &me.id, &channel).await? {
                return Ok(err("forbidden", "not a member of this channel"));
            }
            channel
        }
    };
    let key = note_key(read, &me.id, &channel, root, cause).await?;
    let text = match body {
        BodyArg::Read => return read_note(read, write, &me.id, root, &key).await,
        BodyArg::Delete => None,
        BodyArg::Write(s) => Some(*s),
    };
    let flag = text.and_then(|t| crate::core::content_scan::scan_write(&[Some(t)]));
    // 여기부터 쓰기다(security W1) — 오류가 나도 다시 돌거나 TS 로 넘기지 않는다.
    Ok(
        match set_note(
            write,
            &me.id,
            root,
            &key,
            text,
            guard,
            flag.as_ref().map(|f| f.reason.as_str()),
        )
        .await
        {
            Ok(Set::Conflict(now)) => conflict(now),
            Ok(Set::Required(now)) => required(now),
            Ok(Set::Done(at)) => {
                // TS `{ ok, updatedAt, ...(flag ? { flagged: { reason, rules }, notice } : {}) }` — 그 키 순서.
                let mut pairs = vec![
                    ("ok", "true".to_string()),
                    ("updatedAt", Value::from(at).to_string()),
                ];
                if let Some(f) = flag {
                    pairs.push((
                        "flagged",
                        obj(&[
                            ("reason", Value::from(f.reason.as_str()).to_string()),
                            ("rules", serde_json::json!(f.rules).to_string()),
                        ]),
                    ));
                    pairs.push((
                        "notice",
                        Value::from(format!(
                            "저장했지만 쓰기 검사에 걸렸다({}) — 다음 턴에 싣지 않는다. 남의 글을 옮겼거나 비밀 값을 넣었다면 빼고 다시 써라.",
                            f.reason
                        ))
                        .to_string(),
                    ));
                }
                super::respond::text_result(&obj(&pairs))
            }
            Err(_) => internal(),
        },
    )
}

/// TS `getThreadNote` + 답 모양. 보관된 메모는 없는 것으로 본다.
/// 작업 메모는 쓰기 풀로 읽는다 — 새 표의 SELECT 는 기동 때 그 풀에서만 확인했다([`WORK_NOTE_PRIVILEGES`]).
async fn read_note(
    read: &PgPool,
    write: &PgPool,
    me: &str,
    root: &str,
    key: &str,
) -> Result<String, sqlx::Error> {
    // 작업 열쇠가 있으면 그 작업 메모 먼저, 없으면 스레드 메모로 떨어진다(쪼개기 전 메모를 잇는다).
    let mut scope = None;
    if !key.is_empty() {
        let row: Option<(String, String, Option<String>)> = sqlx::query_as(WORK_READ_SQL)
            .bind(me)
            .bind(root)
            .bind(key)
            .fetch_optional(write)
            .await?;
        if let Some(r) = row {
            return Ok(note_reply(r, Some("work")));
        }
        scope = Some("thread");
    }
    let row: Option<(String, String, Option<String>)> = sqlx::query_as(concat!(
        "select body, ",
        iso!(),
        ", flag_reason from thread_note \
          where account_id = $1::uuid and thread_root_id = $2::uuid and archived_at is null"
    ))
    .bind(me)
    .bind(root)
    .fetch_optional(read)
    .await?;
    let Some(r) = row else {
        return Ok(json(serde_json::json!({ "note": null })));
    };
    Ok(note_reply(r, scope))
}

/// 작업 메모 읽기 — $1 me, $2 root, $3 work. 보관된 것은 없는 것.
const WORK_READ_SQL: &str = concat!(
    "select body, ",
    iso!(),
    ", flag_reason from thread_work_note \
      where account_id = $1::uuid and thread_root_id = $2::uuid and work_id = $3::uuid and archived_at is null"
);

/// 메모 답 모양. `scope` 는 작업 범위가 켜진 턴에서만 붙는다(꺼진 턴의 답은 글자까지 같다).
fn note_reply((body, at, flag): (String, String, Option<String>), scope: Option<&str>) -> String {
    // TS `{ body, updatedAt, ...(note.flagReason ? { flagged: { reason } } : {}) }` — 그 키 순서. 빈 문자열은 거짓이다.
    let mut pairs = vec![
        ("body", Value::from(body).to_string()),
        ("updatedAt", Value::from(at).to_string()),
    ];
    if let Some(r) = flag.filter(|r| !r.is_empty()) {
        pairs.push(("flagged", obj(&[("reason", Value::from(r).to_string())])));
    }
    if let Some(s) = scope {
        pairs.push(("scope", Value::from(s).to_string()));
    }
    super::respond::text_result(&obj(&[("note", obj(&pairs))]))
}

/// 지금 판 — (updatedAt, 본문). 없거나 보관됐으면 `None`.
type Current = Option<(String, String)>;

enum Set {
    Done(Option<String>),
    Conflict(Current),
    /// 쓰기·지우기에 `ifUpdatedAt` 이 없었다(TC13).
    Required(Current),
}

/// TS `setThreadNote` — 같은 잠금(`for update`)·같은 비교(밀리초)·같은 문장.
async fn set_note(
    write: &PgPool,
    me: &str,
    root: &str,
    key: &str,
    body: Option<&str>,
    guard: &Guard,
    flag_reason: Option<&str>,
) -> Result<Set, sqlx::Error> {
    if !key.is_empty() {
        return set_work_note(write, me, root, key, body, guard, flag_reason).await;
    }
    let mut tx = write.begin().await?;
    let cur: Option<(String, String, bool)> = sqlx::query_as(concat!(
        "select ",
        iso!(),
        ", body, archived_at is not null from thread_note \
          where account_id = $1::uuid and thread_root_id = $2::uuid for update"
    ))
    .bind(me)
    .bind(root)
    .fetch_optional(&mut *tx)
    .await?;
    // 보관된 메모는 없는 것과 같다.
    let now: Current = cur.and_then(|(at, body, archived)| (!archived).then_some((at, body)));
    let differs = match guard {
        Guard::Any => {
            tx.rollback().await?;
            return Ok(Set::Required(now));
        }
        Guard::Expect(want) => *want != now.as_ref().map(|(at, _)| at.clone()),
        Guard::Never => true,
    };
    if differs {
        tx.rollback().await?;
        return Ok(Set::Conflict(now));
    }
    let Some(body) = body else {
        sqlx::query(
            "delete from thread_note where account_id = $1::uuid and thread_root_id = $2::uuid",
        )
        .bind(me)
        .bind(root)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(Set::Done(None));
    };
    let at: String = sqlx::query_scalar(concat!(
        "insert into thread_note (account_id, thread_root_id, body, flag_reason) values ($1::uuid, $2::uuid, $3, $4) \
         on conflict (account_id, thread_root_id) do update \
           set body = excluded.body, flag_reason = excluded.flag_reason, archived_at = null, archived_by_run = null, \
               updated_at = greatest(now(), thread_note.updated_at + interval '1 millisecond') \
         returning ",
        iso!()
    ))
    .bind(me)
    .bind(root)
    .bind(body)
    .bind(flag_reason)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Set::Done(Some(at)))
}

/// 작업 메모 잠금 읽기 — $1 me, $2 root, $3 work.
const WORK_LOCK_SQL: &str = concat!(
    "select ",
    iso!(),
    ", body, archived_at is not null from thread_work_note \
      where account_id = $1::uuid and thread_root_id = $2::uuid and work_id = $3::uuid for update"
);

/// 작업 메모 덮어쓰기 — $1 me, $2 root, $3 work, $4 body, $5 flag.
const WORK_UPSERT_SQL: &str = concat!(
    "insert into thread_work_note (account_id, thread_root_id, work_id, body, flag_reason) \
       values ($1::uuid, $2::uuid, $3::uuid, $4, $5) \
     on conflict (account_id, thread_root_id, work_id) do update \
       set body = excluded.body, flag_reason = excluded.flag_reason, archived_at = null, archived_by_run = null, \
           updated_at = greatest(now(), thread_work_note.updated_at + interval '1 millisecond') \
     returning ",
    iso!()
);

const WORK_DELETE_SQL: &str = "delete from thread_work_note \
      where account_id = $1::uuid and thread_root_id = $2::uuid and work_id = $3::uuid";

/// 작업 범위 쓰기·지우기. 판 대조는 **읽기가 보여 준 판**(작업 메모, 없으면 스레드 메모)과 한다 — 쓰기·지우기는 작업 메모만.
/// 작업 메모를 지우면 스레드 메모가 다시 보인다. 스레드 메모는 건드리지 않는다(잠그기만).
async fn set_work_note(
    write: &PgPool,
    me: &str,
    root: &str,
    key: &str,
    body: Option<&str>,
    guard: &Guard,
    flag_reason: Option<&str>,
) -> Result<Set, sqlx::Error> {
    let mut tx = write.begin().await?;
    let work: Option<(String, String, bool)> = sqlx::query_as(WORK_LOCK_SQL)
        .bind(me)
        .bind(root)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
    let thread: Option<(String, String, bool)> = sqlx::query_as(concat!(
        "select ",
        iso!(),
        ", body, archived_at is not null from thread_note \
          where account_id = $1::uuid and thread_root_id = $2::uuid for share"
    ))
    .bind(me)
    .bind(root)
    .fetch_optional(&mut *tx)
    .await?;
    let live = |r: Option<(String, String, bool)>| {
        r.and_then(|(at, b, archived)| (!archived).then_some((at, b)))
    };
    let now: Current = live(work).or_else(|| live(thread));
    let differs = match guard {
        Guard::Any => {
            tx.rollback().await?;
            return Ok(Set::Required(now));
        }
        Guard::Expect(want) => *want != now.as_ref().map(|(at, _)| at.clone()),
        Guard::Never => true,
    };
    if differs {
        tx.rollback().await?;
        return Ok(Set::Conflict(now));
    }
    let Some(body) = body else {
        sqlx::query(WORK_DELETE_SQL)
            .bind(me)
            .bind(root)
            .bind(key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(Set::Done(None));
    };
    let at: String = sqlx::query_scalar(WORK_UPSERT_SQL)
        .bind(me)
        .bind(root)
        .bind(key)
        .bind(body)
        .bind(flag_reason)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Set::Done(Some(at)))
}

fn conflict(now: Current) -> String {
    let message = match &now {
        Some((at, _)) => format!(
            "그 사이 다른 턴이 이 메모를 고쳤다(지금 판 {at}). 같이 온 body 와 합쳐서 그 updatedAt 으로 다시 써라."
        ),
        None => "그 사이 메모가 지워졌거나 아직 없다. 새로 쓸 거면 ifUpdatedAt: null 로 써라."
            .to_string(),
    };
    refusal("conflict", now, message)
}

/// TC13 — 쓰기·지우기에 `ifUpdatedAt` 이 없었다.
fn required(now: Current) -> String {
    let message = match &now {
        Some((at, _)) => format!(
            "메모를 쓰거나 지울 때는 ifUpdatedAt 이 필수다(지금 판 {at}). 같이 온 body 가 지금 메모다 — 합쳐서 그 updatedAt 으로 다시 써라."
        ),
        None => "메모를 쓰거나 지울 때는 ifUpdatedAt 이 필수다. 아직 메모가 없다 — 새로 쓸 거면 ifUpdatedAt: null 로 써라."
            .to_string(),
    };
    refusal("if_updated_at_required", now, message)
}

/// `{ error: { code, updatedAt, body, message } }` — 그 키 순서. 메모가 없으면 `updatedAt`·`body` 가 `null`.
fn refusal(code: &str, now: Current, message: String) -> String {
    let (at, body) = now.map_or((None, None), |(a, b)| (Some(a), Some(b)));
    let inner = obj(&[
        ("code", Value::from(code).to_string()),
        ("updatedAt", Value::from(at).to_string()),
        ("body", Value::from(body).to_string()),
        ("message", Value::from(message).to_string()),
    ]);
    super::respond::text_result(&obj(&[("error", inner)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn o(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn body_follows_zod() {
        assert_eq!(body_arg(&o(json!({}))), Ok(BodyArg::Read));
        assert_eq!(body_arg(&o(json!({"body": null}))), Ok(BodyArg::Delete));
        let m = o(json!({"body": "x"}));
        assert_eq!(body_arg(&m), Ok(BodyArg::Write("x")));
        assert_eq!(
            body_arg(&o(json!({"body": ""}))),
            Err("String must contain at least 1 character(s)".into())
        );
        assert_eq!(
            body_arg(&o(json!({"body": 1}))),
            Err("Expected string, received number".into())
        );
        assert_eq!(
            body_arg(&o(json!({"body": [] }))),
            Err("Expected string, received array".into())
        );
        // 4000 은 UTF-16 길이다 — BMP 밖 글자 하나는 둘로 센다.
        let edge = o(json!({ "body": "a".repeat(3998) + "😀" }));
        assert!(matches!(body_arg(&edge), Ok(BodyArg::Write(_))));
        assert_eq!(
            body_arg(&o(json!({ "body": "a".repeat(3999) + "😀" }))),
            Err("String must contain at most 4000 character(s)".into())
        );
    }

    #[test]
    fn guard_follows_zod() {
        assert_eq!(guard_arg(&o(json!({}))), Ok(Guard::Any));
        assert_eq!(
            guard_arg(&o(json!({"ifUpdatedAt": null}))),
            Ok(Guard::Expect(None))
        );
        assert_eq!(
            guard_arg(&o(
                json!({"ifUpdatedAt": "2026-11-16T02:00:00.123456+09:00"})
            )),
            Ok(Guard::Expect(Some("2026-11-15T17:00:00.123Z".into())))
        );
        assert_eq!(
            guard_arg(&o(json!({"ifUpdatedAt": "yesterday"}))),
            Err("Invalid datetime".into())
        );
        assert_eq!(
            guard_arg(&o(json!({"ifUpdatedAt": 1}))),
            Err("Expected string, received number".into())
        );
        // zod 는 받지만 JS 가 Invalid Date 로 읽는 오프셋(시 > 23) — TS 는 늘 conflict 로 답한다.
        assert_eq!(
            guard_arg(&o(json!({"ifUpdatedAt": "2026-11-16T02:00:00+24:00"}))),
            Ok(Guard::Never)
        );
    }

    /// SDK 의 검증 오류 글자 — 키 순서대로 한 줄씩, 결과는 `isError: true`. 인자가 객체가 아니면 TS.
    #[test]
    fn invalid_args_follow_sdk() {
        let text = |r: String| {
            let v: Value = serde_json::from_str(&r).unwrap();
            assert_eq!(v["isError"], json!(true), "{r}");
            assert!(r.ends_with(",\"isError\":true}"), "{r}");
            v["content"][0]["text"].as_str().unwrap().to_owned()
        };
        const HEAD: &str =
            "MCP error -32602: Input validation error: Invalid arguments for tool thread.note: ";
        assert_eq!(
            text(parse(&json!({})).unwrap_err().unwrap()),
            format!("{HEAD}Required at threadRootId")
        );
        assert_eq!(
            text(
                parse(&json!({"threadRootId": "x", "body": "", "ifUpdatedAt": "y"}))
                    .unwrap_err()
                    .unwrap()
            ),
            format!(
                "{HEAD}Invalid uuid at threadRootId\nString must contain at least 1 character(s) at body\nInvalid datetime at ifUpdatedAt"
            )
        );
        assert_eq!(
            text(parse(&json!({"threadRootId": null})).unwrap_err().unwrap()),
            format!("{HEAD}Expected string, received null at threadRootId")
        );
        for v in [Value::Null, json!([]), json!("x")] {
            assert_eq!(parse(&v).unwrap_err(), None, "{v}");
        }
        let ok = json!({"threadRootId": "11111111-1111-4111-8111-111111111111", "x": 1});
        assert!(parse(&ok).is_ok());
    }

    /// TC13 — 거절 꼴: 지금 판·본문을 싣는다(없으면 null).
    #[test]
    fn refusals_carry_current_note() {
        let inner = |r: String| {
            let v: Value = serde_json::from_str(&r).unwrap();
            let t: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
            t["error"].clone()
        };
        let now = Some((
            "2026-12-07T00:00:00.000Z".to_string(),
            "앞 턴 메모".to_string(),
        ));
        let e = inner(required(now.clone()));
        assert_eq!(e["code"], "if_updated_at_required");
        assert_eq!(e["updatedAt"], "2026-12-07T00:00:00.000Z");
        assert_eq!(e["body"], "앞 턴 메모");
        let e = inner(required(None));
        assert_eq!(e["updatedAt"], Value::Null);
        assert_eq!(e["body"], Value::Null);
        assert!(e["message"].as_str().unwrap().contains("ifUpdatedAt: null"));
        let e = inner(conflict(now));
        assert_eq!(e["code"], "conflict");
        assert_eq!(e["body"], "앞 턴 메모");
        // 키 순서 그대로.
        let v: Value = serde_json::from_str(&conflict(None)).unwrap();
        assert!(
            v["content"][0]["text"].as_str().unwrap().starts_with(
                r#"{"error":{"code":"conflict","updatedAt":null,"body":null,"message":"#
            )
        );
    }

    fn agent() -> Account {
        Account {
            id: "11111111-1111-4111-8111-111111111111".into(),
            handle: "a".into(),
            display_name: "a".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    /// 쓰기 전 DB 오류 — 다시 돌다가 TS 로 넘기지 않고 `temporarily_unavailable`. 검증 거절은 DB 없이 먼저 답한다.
    #[tokio::test]
    async fn db_down_answers_unavailable_not_ts() {
        let dead = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(100))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .unwrap();
        let root = json!({"threadRootId": "22222222-2222-4222-8222-222222222222"});
        for args in [
            root.clone(),
            json!({"threadRootId": root["threadRootId"], "body": null}),
            json!({"threadRootId": root["threadRootId"], "body": "x"}),
        ] {
            let r = answer(&dead, &dead, &agent(), &args, None)
                .await
                .expect("answered");
            assert!(r.contains("temporarily_unavailable"), "{r}");
        }
        let r = answer(&dead, &dead, &agent(), &json!({"threadRootId": "x"}), None)
            .await
            .expect("answered");
        assert!(r.contains("Invalid uuid at threadRootId"), "{r}");
        assert_eq!(
            answer(&dead, &dead, &agent(), &Value::Null, None).await,
            None
        );
    }
}
