//! 글 → 작업 라우팅(B2) — 글을 올리는 길(멘션 → `inbox` → 깨움)은 바꾸지 않고, 그 글이 어느 작업으로 가는지를 옆에 적는다.
//!
//! - 이름은 그림자지만 **여기서 적은 것은 읽힌다**: 턴 끝 판정([`super::turn_end_judge`])과 목적 루프([`super::objective_loop`])가
//!   [`EVENT_ROUTED`] 사건으로 턴의 작업·안 읽힌 글을 찾고, 원장 위임장([`super::ledger_mandate`])이 그 길을 정밀한 길로 치며,
//!   작업 잡기([`super::work_claim`])가 여기서 세운 뿌리 작업을 잡는다. 라우팅이 빠진 글은 그 길들에서 근삿값으로 떨어진다.
//! - 글이 커밋된 뒤 [`after_post`] 가 「이 글이 깨운 에이전트」마다 그 글이 어느 작업으로 가는지를 옆에 적는다:
//!   같은 스레드에서 그 에이전트가 맡은 열린 작업(`open`·`running`·`waiting`)이 있으면 가장 최근에 고쳐진 그 작업(`existing`),
//!   없으면 뿌리 작업을 새로 만든다(`new`). 어느 쪽이든 그 작업에 [`EVENT_ROUTED`] 사건 한 줄을 남긴다.
//! - 「깨운 에이전트」는 글 올리기가 이미 계산한 값이다 — `Outcome::Posted.notified`(이 글로 `inbox` 행이 간 계정, 넣은 순서)에서
//!   `account.kind = 'agent'` 인 것만 고른다. 본문을 다시 해석하지 않는다.
//! - 위임 글(`meta.kind = 'delegation'`)은 건너뛴다 — 위임의 하위 작업은 다른 그림자(D1)가 세운다.
//! - 알리기 부름 글(`agent.call` 의 `expect: "none"`, `meta.callExpect = 'none'`)도 건너뛴다 — 결말을 받지 않는 부름이라 받은
//!   에이전트에게 작업(목적)을 세우지 않는다. 세우면 목적 루프가 「끝났다」 선언 없이 끝난 알림 턴을 「목적을 다시 알림」으로 다시 부른다.
//! - **기존 트랜잭션 안에서 문장을 돌리지 않는다.** 요청 밖(`tokio::spawn`)에서 다른 연결로 돈다 — 실패는 로그 한 줄
//!   (오류 갈래만)로 삼킨다. 기존 작업의 상태·`updated_at` 은 건드리지 않고, 신호(outbox)도 내지 않는다.
//! - 새 작업 행에 글 본문을 베끼지 않는다(`title`·`body` 는 빈 채).
//! - 라우팅은 프로세스 안에서 하나씩 돈다([`GATE`]) — 쓰기 풀 연결을 많아야 1개 쓴다(잠금·작업·사건이 한 트랜잭션). 기다리는 라우팅은 [`QUEUE_MAX`] 까지만
//!   줄을 서고(넘으면 버리고 센다), 한 건은 [`ROUTE_TIMEOUT`] 안에 못 끝내면 놓는다 — 느린 DB 뒤에 일이 끝없이 쌓이지 않는다.
//! - (글, 에이전트)마다 한 번 — 같은 글로 두 번 돌아도 작업·사건이 늘지 않는다. (스레드, 에이전트) 자문 잠금 아래에서
//!   「이 글의 사건이 이미 있는가」를 먼저 본다.
//! - 언제나 켬(옛 스위치 `HARKROOM_WORK_ROUTE` 는 운영 3곳 모두 `on` 이라 걷었다). `work` 고치기 권한이 있으면 글이 이미 열린 작업으로 갈 때
//!   그 작업의 `updated_at` 을 지금으로 고친다([`TOUCH_SQL`]) — 작업 행이 「마지막으로 글이 온 때」를 갖고, 옛 뿌리 정리
//!   (`turn_end_judge::sweep`)가 그 시각으로 나이를 잰다. 상태는 여기서 바꾸지 않는다.
//! - **P2a 쪼개기**(스위치 [`SPLIT_ENV`], 기본 꺼짐): 같은 스레드라도 사람이 새로 부른 맨글([`HEAD_SQL`] 의 `fresh` — 사람이 쓴
//!   보통 글이고, 메시지 링크(인용·카드 가리킴)·`>` 인용 줄·그림 버튼 누름이 없다)은 열린 작업에 붙이지 않고 새 뿌리 작업으로 보낸다.
//!   위임 글·알리기 부름은 위처럼 건너뛰고, 에이전트 글·카드 답·인용은 예전대로 열린 작업으로 간다.
//!   - `shadow`: 판정은 그대로(`existing`) 두고, 사건 payload 에 `wouldBe: "new"` 만 더 적는다 — 켜기 전에 「같은 일인데
//!     작업이 둘로 갈렸을」 경우를 잰다.
//!   - `on`: 새 뿌리 작업으로 보내고 payload 에 `splitFrom`(붙었을 열린 작업 id)을 적는다.
use super::msg_post::Outcome;
use super::work::{self, NewWork};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 그림자 라우팅이 쓰는 권한 — 작업 표 읽기·넣기 + 글·계정 읽기. 시퀀스는 `work::WORK_SEQUENCE_PRIVILEGES`.
/// `work` 의 update 는 쓰지 않는다(기존 작업을 고치지 않는다). 없으면 `main.rs` 가 켜지 않는다(나머지는 그대로 돈다).
pub const WORK_ROUTE_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("work", "INSERT"),
    ("work_event", "SELECT"),
    ("work_event", "INSERT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
];

/// `on` 에 더 드는 권한 — 열린 작업의 `updated_at` 고치기. 없으면 `shadow` 로 돈다.
pub const WORK_ROUTE_ON_PRIVILEGES: &[(&str, &str)] = &[("work", "UPDATE")];

/// 알리기 부름 표지 — `agent.call` 이 `expect: "none"` 글의 meta 에 싣는 키와 값.
pub const CALL_EXPECT_META: &str = "callExpect";
pub const CALL_EXPECT_NONE: &str = "none";

/// 글이 작업으로 갔을 때 남기는 사건 종류.
pub const EVENT_ROUTED: &str = "message.routed";
/// 기다리는 라우팅 수 상한(도는 것 포함) — 라우팅은 하나씩 돌고([`GATE`]) 나머지는 여기까지만 줄을 선다.
pub const QUEUE_MAX: usize = 256;
/// 라우팅 한 건(글 하나)의 시간 상한 — 넘으면 그 건을 놓고 다음 건으로 간다. 잠금 트랜잭션은 떨어지며 되돌려진다.
pub const ROUTE_TIMEOUT: Duration = Duration::from_secs(30);
/// 버린 라우팅을 측정·로그에 적는 간격.
const DROP_NOTE_EVERY: Duration = Duration::from_secs(60);

/// 글 한 줄 — 채널, 스레드 뿌리(뿌리 글은 자기 자신), 작성자, `meta.kind`, `meta.callExpect`, 그리고 `fresh`(사람이 새로 부른
/// 맨글인가 — 쪼개기 후보). 본문은 판정에만 쓰고 가져오지 않는다.
/// `fresh` = 글쓴이가 사람 · 보통 글(`kind = 'user'`, `meta.kind` 없음) · 그림 버튼 누름(`uiAction`·`uiCheck`) 아님 ·
/// 자동화 글(`meta.automation` — 승인한 사람 이름으로 나가지만 사람이 새로 부른 글이 아니다) 아님 ·
/// 메시지 링크(`harkroom://message/` — 인용·카드 가리킴) 없음 · `>` 로 시작하는 인용 줄 없음.
const HEAD_SQL: &str = "select m.channel_id::text, coalesce(m.thread_root_id, m.id)::text, m.author_id::text, \
            coalesce(m.meta->>'kind', ''), coalesce(m.meta->>'callExpect', ''), \
            coalesce(a.kind = 'human' and m.kind = 'user' and coalesce(m.meta->>'kind', '') = '' \
              and not coalesce(m.meta ?| array['uiAction', 'uiCheck', 'automation'], false) \
              and strpos(m.body, 'harkroom://message/') = 0 \
              and m.body !~ '(^|\n)[ \t]*>', false) \
       from message m left join account a on a.id = m.author_id where m.id = $1::uuid";

/// 받은 계정 가운데 에이전트만(id 순 — 되풀이해도 같은 순서).
const AGENTS_SQL: &str =
    "select id::text from account where id = any($1::uuid[]) and kind = 'agent' order by id";

/// (스레드, 에이전트) 자문 잠금 — 트랜잭션이 끝나면 풀린다. 같은 스레드·같은 에이전트의 라우팅을 한 줄로 세운다.
pub(crate) const LOCK_SQL: &str = "select pg_advisory_xact_lock(hashtextextended('work_route:' || $1::text || ':' || $2::text, 0))";

/// 이 글의 라우팅 사건이 그 에이전트의 작업에 이미 있는가.
pub(crate) const ROUTED_SQL: &str = "select exists(select 1 from work_event e join work w on w.id = e.work_id \
          where w.thread_root_id = $1::uuid and w.assignee_account_id = $2::uuid \
            and e.kind = $3 and e.payload->>'messageId' = $4)";

/// 같은 스레드에서 그 에이전트가 맡은 열린 작업 가운데 가장 최근에 고쳐진 것.
const OPEN_WORK_SQL: &str = "select id::text from work \
          where thread_root_id = $1::uuid and assignee_account_id = $2::uuid \
            and state in ('open', 'running', 'waiting') \
          order by updated_at desc, created_at desc, id desc limit 1";

/// 글이 온 열린 작업의 `updated_at` 을 지금으로 — 닫힌 작업은 건드리지 않는다.
const TOUCH_SQL: &str =
    "update work set updated_at = now() where id = $1::uuid and closed_at is null";

static POOL: OnceLock<PgPool> = OnceLock::new();
/// `on` 인가 — [`enable`] 이 정한다.
static TOUCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 한 번에 도는 라우팅 수. 라우팅 하나는 잠금·쓰기를 한 트랜잭션(연결 하나)으로 한다 — 글이 몰릴 때 저마다 연결을 쥐면
/// 요청과 나눠 쓰는 쓰기 풀이 마른다. 하나씩 세우면 이 그림자가 쓰는 연결은 많아야 1개다.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
/// 줄 선 라우팅 수(도는 것 포함).
static PENDING: AtomicUsize = AtomicUsize::new(0);
/// 버린 라우팅 수(아직 측정에 안 적은 것)와 마지막으로 적은 때.
static DROPPED: AtomicU64 = AtomicU64::new(0);
static DROP_NOTED: Mutex<Option<Instant>> = Mutex::new(None);

/// 쪼개기 스위치 — `off`(기본)·`shadow`·`on`.
pub const SPLIT_ENV: &str = "HARKROOM_WORK_ROUTE_SPLIT";

/// 쪼개기 모드.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Split {
    /// 예전 그대로 — 열린 작업이 있으면 거기로.
    #[default]
    Off,
    /// 판정은 그대로, 「새 작업이었을 것」만 사건에 적는다.
    Shadow,
    /// 사람이 새로 부른 맨글은 새 뿌리 작업으로.
    On,
}

impl Split {
    fn as_u8(self) -> u8 {
        match self {
            Split::Off => 0,
            Split::Shadow => 1,
            Split::On => 2,
        }
    }
    fn from_u8(v: u8) -> Split {
        match v {
            1 => Split::Shadow,
            2 => Split::On,
            _ => Split::Off,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Split::Off => "off",
            Split::Shadow => "shadow",
            Split::On => "on",
        }
    }
}

/// 스위치 값 → 모드(순수). 모르는 값·빈 값은 `off`.
pub fn parse_split(raw: Option<&str>) -> Split {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Split::Shadow,
        Some("on") => Split::On,
        _ => Split::Off,
    }
}

/// 환경 변수 [`SPLIT_ENV`] 를 읽는다.
pub fn split_from_env() -> Split {
    parse_split(std::env::var(SPLIT_ENV).ok().as_deref())
}

static SPLIT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// 쪼개기 모드를 정한다(기동 때 한 번).
pub fn set_split(mode: Split) {
    SPLIT.store(mode.as_u8(), Ordering::Relaxed);
}

/// 지금 쪼개기 모드(기동 때 [`set_split`] 로 정한 값).
pub fn split() -> Split {
    Split::from_u8(SPLIT.load(Ordering::Relaxed))
}

/// 라우팅을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다. `on` 이면 열린 작업의 `updated_at` 도 고친다.
pub fn enable(pool: PgPool, on: bool) {
    if POOL.set(pool).is_ok() {
        TOUCH.store(on, Ordering::Relaxed);
    }
}

/// 라우팅이 켜졌는가 — 작업 표 권한이 확인돼 [`enable`] 이 불렸다.
pub fn enabled() -> bool {
    POOL.get().is_some()
}

/// 알리기 부름 글인가(순수) — 위임 글이 아니고 `meta.callExpect = 'none'`. 얇은 작업 행([`super::light_work`])이 이 글에만 선다.
pub fn notify_call(meta_kind: &str, call_expect: &str) -> bool {
    meta_kind != "delegation" && call_expect == CALL_EXPECT_NONE
}

/// 라우팅 판정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// 이미 열린 작업으로 간다(그 작업 id).
    Existing(String),
    /// 뿌리 작업을 새로 만든다.
    New,
}

impl Decision {
    /// 사건 payload 에 싣는 이름.
    pub fn as_str(&self) -> &'static str {
        match self {
            Decision::Existing(_) => "existing",
            Decision::New => "new",
        }
    }
}

/// 이 글을 라우팅하는가(순수) — 위임 글은 D1 그림자가 하위 작업을 세우므로, 알리기 부름 글(`meta.callExpect = 'none'`)은
/// 결말을 받지 않는 부름이라 건너뛴다.
pub fn routes(meta_kind: &str, call_expect: &str) -> bool {
    meta_kind != "delegation" && call_expect != CALL_EXPECT_NONE
}

/// 열린 작업 → 판정(순수). 열린 작업이 있으면 그 작업, 없으면 새로.
pub fn decide(open_work: Option<String>) -> Decision {
    match open_work {
        Some(id) => Decision::Existing(id),
        None => Decision::New,
    }
}

/// 사건 payload — 글 id 와 판정뿐이다(본문은 싣지 않는다).
pub fn payload(message_id: &str, decision: &Decision) -> Value {
    json!({ "messageId": message_id, "decision": decision.as_str() })
}

/// 쪼개기 판정(순수) — 열린 작업이 있고 `fresh` 인 글일 때만 모드를 본다.
/// 돌려주는 것: (판정, 붙었을 열린 작업 id — 쪼개기가 걸렸을 때만).
pub fn decide_split(
    open_work: Option<String>,
    fresh: bool,
    split: Split,
) -> (Decision, Option<String>) {
    match open_work {
        Some(id) if fresh && split == Split::On => (Decision::New, Some(id)),
        Some(id) if fresh && split == Split::Shadow => (Decision::Existing(id.clone()), Some(id)),
        open => (decide(open), None),
    }
}

/// 쪼개기가 걸린 글의 payload — `shadow` 면 `wouldBe: "new"`, `on` 이면 `splitFrom`(붙었을 열린 작업 id).
/// 걸리지 않았으면 [`payload`] 그대로다.
pub fn payload_split(
    message_id: &str,
    decision: &Decision,
    split_from: Option<&str>,
    split: Split,
) -> Value {
    let mut p = payload(message_id, decision);
    match (split_from, split) {
        (Some(_), Split::Shadow) => p["wouldBe"] = json!("new"),
        (Some(from), Split::On) => p["splitFrom"] = json!(from),
        _ => {}
    }
    p
}

fn kind_of(e: &sqlx::Error) -> &'static str {
    e.as_database_error().map_or("io", |_| "db")
}

/// 줄 선 라우팅 하나 — 떨어질 때 수를 돌려놓는다.
struct Queued;

impl Queued {
    /// 줄에 선다. [`QUEUE_MAX`] 를 넘으면 `None`.
    fn enter() -> Option<Queued> {
        if PENDING.fetch_add(1, Ordering::Relaxed) >= QUEUE_MAX {
            PENDING.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        Some(Queued)
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 버린 라우팅을 센다. [`DROP_NOTE_EVERY`] 에 한 번, 그동안 버린 수를 측정 한 줄과 로그 한 줄로 남긴다(글 id 는 싣지 않는다).
fn note_dropped() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let Ok(mut at) = DROP_NOTED.lock() else {
        return;
    };
    if at.is_some_and(|t| now.duration_since(t) < DROP_NOTE_EVERY) {
        return;
    }
    *at = Some(now);
    drop(at);
    let n = DROPPED.swap(0, Ordering::Relaxed);
    eprintln!("work route: queue full ({QUEUE_MAX}) — dropped {n}");
    super::measure::record(super::measure::Event {
        kind: super::measure::KIND_WORK_ROUTE_DROPPED,
        value: Some(i64::try_from(n).unwrap_or(i64::MAX)),
        detail: Some(json!({ "queueMax": QUEUE_MAX })),
        ..Default::default()
    });
}

/// [`GATE`] 아래에서 `work` 를 돈다 — `limit` 안에 못 끝내면 놓고 `None`(문은 풀린다). 문이 닫혔어도 `None`.
async fn gated<T>(limit: Duration, work: impl std::future::Future<Output = T>) -> Option<T> {
    let _one = GATE.acquire().await.ok()?;
    tokio::time::timeout(limit, work).await.ok()
}

/// 글 올리기가 **돌아온 뒤**(커밋 뒤) 부른다 — 올라간 글이고 받은 계정이 있으면 요청 밖에서 라우팅을 적는다.
/// 꺼져 있거나 글이 올라가지 않았으면 아무것도 하지 않는다.
pub(crate) fn after_post(out: &Result<Outcome, sqlx::Error>) {
    let Some(pool) = POOL.get() else { return };
    let Ok(Outcome::Posted {
        row,
        notified,
        delegation_id: None,
        ..
    }) = out
    else {
        return;
    };
    if notified.is_empty() {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(id) = serde_json::from_str::<Value>(row)
        .ok()
        .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
    else {
        return;
    };
    let Some(queued) = Queued::enter() else {
        note_dropped();
        return;
    };
    let notified = notified.clone();
    rt.spawn(async move {
        let _queued = queued;
        let on = TOUCH.load(Ordering::Relaxed);
        let split = Split::from_u8(SPLIT.load(Ordering::Relaxed));
        match gated(
            ROUTE_TIMEOUT,
            route_with_split(pool, &id, &notified, on, split),
        )
        .await
        {
            Some(Ok(_)) => {}
            Some(Err(e)) => eprintln!("work route: message.routed skipped ({})", kind_of(&e)),
            None => eprintln!("work route: message.routed skipped (timeout)"),
        }
    });
}

/// [`after_post`] 의 몸통. `notified` 는 이 글로 `inbox` 행이 간 계정이다(사람이 섞여 있어도 된다 — 에이전트만 고른다).
/// 되풀이해도 같은 결과다. 새로 남긴 `(작업 id, 판정)` 을 에이전트 id 순으로 돌려준다. 글이 없거나 위임 글·알리기 부름 글이면 빈 목록.
pub async fn route_with(
    pool: &PgPool,
    message_id: &str,
    notified: &[String],
) -> sqlx::Result<Vec<(String, Decision)>> {
    route_with_mode(pool, message_id, notified, false).await
}

/// [`route_with`] + `on` — `true` 면 글이 간 열린 작업의 `updated_at` 을 고친다.
pub async fn route_with_mode(
    pool: &PgPool,
    message_id: &str,
    notified: &[String],
    on: bool,
) -> sqlx::Result<Vec<(String, Decision)>> {
    route_with_split(pool, message_id, notified, on, Split::Off).await
}

/// [`route_with_mode`] + 쪼개기 모드([`Split`]).
pub async fn route_with_split(
    pool: &PgPool,
    message_id: &str,
    notified: &[String],
    on: bool,
    split: Split,
) -> sqlx::Result<Vec<(String, Decision)>> {
    let mut made = Vec::new();
    if notified.is_empty() {
        return Ok(made);
    }
    let head: Option<(String, String, String, String, String, bool)> = sqlx::query_as(HEAD_SQL)
        .bind(message_id)
        .fetch_optional(pool)
        .await?;
    let Some((channel, thread, author, meta_kind, call_expect, fresh)) = head else {
        return Ok(made);
    };
    if !routes(&meta_kind, &call_expect) {
        // s58 — 알리기 부름은 라우팅하지 않는다. 스위치(`HARKROOM_LIGHT_WORK`)가 켜진 에이전트에게만, 열린 작업이 없을 때
        // 얇은 뿌리 작업 한 줄을 세운다. 이 함수가 돌려주는 목록(보통 라우팅)에는 넣지 않는다.
        if notify_call(&meta_kind, &call_expect) {
            let agents: Vec<String> = sqlx::query_scalar(AGENTS_SQL)
                .bind(notified)
                .fetch_all(pool)
                .await?;
            super::light_work::call_posted(pool, message_id, &agents).await?;
        }
        return Ok(made);
    }
    let agents: Vec<String> = sqlx::query_scalar(AGENTS_SQL)
        .bind(notified)
        .fetch_all(pool)
        .await?;
    for agent in &agents {
        // 잠금도 쓰기도 이 트랜잭션 하나다 — 새 작업·`updated_at`·라우팅 사건이 함께 서거나 함께 없다
        // (사건을 못 쓰거나 [`ROUTE_TIMEOUT`] 에 놓이면 사건 없는 작업 행이 남지 않는다).
        let mut lock = pool.begin().await?;
        sqlx::query(LOCK_SQL)
            .bind(&thread)
            .bind(agent)
            .execute(&mut *lock)
            .await?;
        let done: bool = sqlx::query_scalar(ROUTED_SQL)
            .bind(&thread)
            .bind(agent)
            .bind(EVENT_ROUTED)
            .bind(message_id)
            .fetch_one(&mut *lock)
            .await?;
        if done {
            lock.commit().await?;
            continue;
        }
        let open: Option<String> = sqlx::query_scalar(OPEN_WORK_SQL)
            .bind(&thread)
            .bind(agent)
            .fetch_optional(&mut *lock)
            .await?;
        let (decision, split_from) = decide_split(open, fresh, split);
        let work_id = match &decision {
            Decision::Existing(id) => {
                if on {
                    sqlx::query(TOUCH_SQL).bind(id).execute(&mut *lock).await?;
                }
                id.clone()
            }
            Decision::New => {
                let root = NewWork {
                    channel_id: &channel,
                    thread_root_id: &thread,
                    source_message_id: Some(message_id),
                    assignee_account_id: Some(agent),
                    requester_account_id: Some(&author),
                    ..Default::default()
                };
                match work::create_on(&mut lock, &root, Some(&author)).await? {
                    Some(id) => id,
                    None => {
                        lock.commit().await?;
                        continue;
                    }
                }
            }
        };
        let p = payload_split(message_id, &decision, split_from.as_deref(), split);
        work::append_event_on(&mut lock, &work_id, EVENT_ROUTED, Some(&author), &p).await?;
        lock.commit().await?;
        made.push((work_id, decision));
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_prefers_the_open_work() {
        assert_eq!(decide(None), Decision::New);
        assert_eq!(decide(Some("w1".into())), Decision::Existing("w1".into()));
        assert_eq!(Decision::New.as_str(), "new");
        assert_eq!(Decision::Existing("w1".into()).as_str(), "existing");
    }

    #[test]
    fn split_switch_defaults_off() {
        assert_eq!(parse_split(None), Split::Off);
        for v in ["", "off", "1", "true", "yes", "shadowy"] {
            assert_eq!(parse_split(Some(v)), Split::Off, "{v}");
        }
        assert_eq!(parse_split(Some(" Shadow ")), Split::Shadow);
        assert_eq!(parse_split(Some("ON")), Split::On);
        for m in [Split::Off, Split::Shadow, Split::On] {
            assert_eq!(Split::from_u8(m.as_u8()), m);
        }
        assert_eq!(Split::default(), Split::Off);
    }

    #[test]
    fn split_only_moves_fresh_human_posts_and_only_when_on() {
        let w = || Some("w1".to_string());
        // 꺼짐 — fresh 여도 예전 그대로.
        assert_eq!(
            decide_split(w(), true, Split::Off),
            (Decision::Existing("w1".into()), None)
        );
        // 그림자 — 판정은 그대로, 붙었을 작업만 돌려준다.
        assert_eq!(
            decide_split(w(), true, Split::Shadow),
            (Decision::Existing("w1".into()), Some("w1".into()))
        );
        // 켬 — 새 작업.
        assert_eq!(
            decide_split(w(), true, Split::On),
            (Decision::New, Some("w1".into()))
        );
        // fresh 가 아니면(인용·카드 답·에이전트 글) 어느 모드든 예전 그대로.
        for m in [Split::Off, Split::Shadow, Split::On] {
            assert_eq!(
                decide_split(w(), false, m),
                (Decision::Existing("w1".into()), None)
            );
            assert_eq!(decide_split(None, true, m), (Decision::New, None));
        }
    }

    #[test]
    fn split_payload_marks_would_be_or_split_from() {
        let ex = Decision::Existing("w1".into());
        assert_eq!(
            payload_split("m1", &ex, None, Split::Shadow),
            payload("m1", &ex)
        );
        assert_eq!(
            payload_split("m1", &ex, Some("w1"), Split::Shadow),
            json!({ "messageId": "m1", "decision": "existing", "wouldBe": "new" })
        );
        assert_eq!(
            payload_split("m1", &Decision::New, Some("w1"), Split::On),
            json!({ "messageId": "m1", "decision": "new", "splitFrom": "w1" })
        );
        assert_eq!(
            payload_split("m1", &ex, Some("w1"), Split::Off),
            payload("m1", &ex)
        );
    }

    #[test]
    fn head_reads_freshness_without_selecting_the_body() {
        for s in [
            "a.kind = 'human'",
            "m.kind = 'user'",
            "'uiAction'",
            "'uiCheck'",
            "'automation'",
            "harkroom://message/",
            "left join account",
        ] {
            assert!(HEAD_SQL.contains(s), "{s}");
        }
        // 본문은 판정 식 안에서만 쓴다 — 고른 칸으로 나가지 않는다.
        let cols = HEAD_SQL.split(" from message").next().unwrap();
        assert!(!cols.contains(", m.body,"));
        assert!(!cols.trim_end().ends_with("m.body"));
    }

    #[test]
    fn delegation_posts_are_left_to_the_delegation_shadow() {
        assert!(!routes("delegation", ""));
        for k in ["", "report", "ask", "fail", "progress"] {
            assert!(routes(k, ""), "{k}");
        }
    }

    #[test]
    fn notify_only_calls_make_no_work() {
        // 알리기 부름 글은 어떤 kind 든 라우팅하지 않는다.
        for k in ["", "report", "ask"] {
            assert!(!routes(k, CALL_EXPECT_NONE), "{k}");
        }
        // 표지가 없거나 다른 값이면 예전 그대로다.
        for e in ["", "report", "reply"] {
            assert!(routes("", e), "{e}");
        }
        assert!(!routes("delegation", "report"));
        // 얇은 작업 행이 서는 글은 알리기 부름뿐이다 — 위임 글은 아니다.
        assert!(notify_call("", CALL_EXPECT_NONE));
        assert!(notify_call("report", CALL_EXPECT_NONE));
        assert!(!notify_call("delegation", CALL_EXPECT_NONE));
        assert!(!notify_call("", "report"));
        assert!(!notify_call("", ""));
    }

    #[test]
    fn payload_carries_only_the_message_id_and_decision() {
        let p = payload("m1", &Decision::Existing("w1".into()));
        assert_eq!(p, json!({ "messageId": "m1", "decision": "existing" }));
        assert_eq!(payload("m1", &Decision::New)["decision"], "new");
    }

    #[test]
    fn privileges_never_update_or_delete() {
        assert!(
            WORK_ROUTE_PRIVILEGES
                .iter()
                .all(|(_, p)| matches!(*p, "SELECT" | "INSERT"))
        );
        // 넣는 표는 작업 판뿐이다 — 글·계정은 읽기만.
        assert!(
            WORK_ROUTE_PRIVILEGES
                .iter()
                .all(|(t, p)| *p != "INSERT" || t.starts_with("work"))
        );
    }

    #[test]
    fn sql_reads_open_states_and_writes_nothing() {
        for s in ["'open'", "'running'", "'waiting'"] {
            assert!(OPEN_WORK_SQL.contains(s), "{s}");
        }
        for s in ["'done'", "'failed'", "'canceled'"] {
            assert!(!OPEN_WORK_SQL.contains(s), "{s}");
        }
        assert!(OPEN_WORK_SQL.contains("order by updated_at desc"));
        for sql in [HEAD_SQL, AGENTS_SQL, LOCK_SQL, ROUTED_SQL, OPEN_WORK_SQL] {
            let low = sql.to_ascii_lowercase();
            assert!(low.starts_with("select "), "{sql}");
            for w in ["insert ", "update ", "delete ", " body"] {
                assert!(!low.contains(w), "{sql}");
            }
        }
        assert!(ROUTED_SQL.contains("payload->>'messageId'"));
        assert_eq!(EVENT_ROUTED, "message.routed");
        // `on` 이 더 쓰는 문장은 닫히지 않은 작업의 시각 한 칸뿐이다.
        assert!(TOUCH_SQL.starts_with("update work set updated_at = now() where"));
        assert!(TOUCH_SQL.ends_with("closed_at is null"));
        assert_eq!(WORK_ROUTE_ON_PRIVILEGES, &[("work", "UPDATE")]);
    }

    /// 줄은 [`QUEUE_MAX`] 까지만 — 넘는 라우팅은 서지 못하고, 하나가 빠지면 다시 선다.
    #[test]
    fn queue_holds_at_most_queue_max_waiters() {
        let held: Vec<Queued> = (0..QUEUE_MAX)
            .map(|_| Queued::enter().expect("room"))
            .collect();
        assert!(Queued::enter().is_none());
        assert!(Queued::enter().is_none());
        assert_eq!(PENDING.load(Ordering::Relaxed), QUEUE_MAX);
        drop(held);
        assert_eq!(PENDING.load(Ordering::Relaxed), 0);
        assert!(Queued::enter().is_some());
        assert_eq!(PENDING.load(Ordering::Relaxed), 0);
    }

    /// 끝나지 않는 라우팅은 시간 상한에서 놓이고 문이 풀린다 — 뒤에 선 라우팅이 돈다.
    #[tokio::test]
    async fn a_stuck_routing_lets_go_of_the_gate_at_the_time_limit() {
        let stuck = gated(Duration::from_millis(20), std::future::pending::<()>()).await;
        assert!(stuck.is_none());
        assert_eq!(gated(ROUTE_TIMEOUT, async { 7 }).await, Some(7));
        assert_eq!(GATE.available_permits(), 1);
    }

    #[test]
    fn hook_is_a_noop_when_not_enabled_or_not_posted() {
        // 풀이 없으면(켜지 않았으면) 런타임 밖에서도 그냥 돌아온다.
        after_post(&Ok(Outcome::ToTs));
        after_post(&Err(sqlx::Error::RowNotFound));
    }
}
