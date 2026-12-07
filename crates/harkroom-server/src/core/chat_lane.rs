//! CL-2 — 글의 **칸(lane)** 판정. 서버가 글을 넣는 순간 그 글이 사람이 읽을 칸(`human`)인지 작업 로그(`work`)인지 정한다.
//! 칸은 `message.lane`(마이그레이션 224)에 적는다 — null 은 표지 없는 글(옛 글, 찍지 않는 판이 쓴 글, 원인을 모르는 글)이다.
//!
//! 여기는 **DB 를 읽지 않는 판정**만 둔다. 재료(글 종류·`meta.kind`·작성자·카드 대상·턴의 원인 칸)는 부르는 쪽이 모아 넘긴다.
//!
//! 스위치 `HARKROOM_CHAT_LANE`: 없거나 모르는 값이면 꺼짐(찍지 않는다 = null) · `shadow` 는 찍기만 한다(알림·화면은 그대로) ·
//! `on` 은 뒤 단계가 알림을 가른다. **찍는 일에서는 `shadow` 와 `on` 이 같다**([`Mode::stamps`]).
//!
//! 분류(위에서부터 처음 맞는 줄):
//! 1. 진행 줄(`kind = progress`)·대기 줄(`kind = wake`) → `work`.
//! 2. 실패(`meta.kind = failure`) → `human` — 위임받은 쪽의 실패도 그렇다(막힘은 숨기지 않는다).
//! 3. 카드(선택·묶음·권한·머지 거절) → 받는 쪽이 사람이면 `human`, 에이전트면 `work`.
//! 4. 위임 글(`meta.kind = delegation`) → `work`.
//! 5. 시스템 줄(`kind = system`) → `work`. 사람이 누를 것이 달린 줄(멈춤 카드·막힘·비밀 알림)만 `human`.
//! 6. 사람이 쓴 글 → `human`.
//! 7. 에이전트의 글·보고가 **사람에게 하는 말**이면 → `human`(CL-4b). 깨운 글의 칸과 상관없다.
//!    - 본문이 사람 계정을 부른다(`@사람`).
//!    - 사람 글에서 시작된 사슬(`laneOrigin.messageId`)의 끝 보고(`message.report`·`objective: done`)이고, 쓴 이가 이 스레드에서
//!      아직 안 닫힌 위임을 받은 담당이 아니다 — 담당의 보고는 위임자에게 가는 말이라 `work` 로 남는다.
//!
//!    왜: 사람 「켜」 → 위임 → 담당 보고 → 관리자 결과 보고 사슬에서 관리자의 마지막 보고는 담당 보고(`work`)가 연 턴이라
//!    칸을 물려받아 `work` 로 찍혔고, 사람에게 알림이 0 이 됐다(예약으로 깬 턴도 같다).
//! 8. 그 밖의 에이전트 글 → **그 턴을 연 원인의 칸**. 사람 글·사람의 카드 답이 연 턴이면 `human`, 위임 글이 연 턴이면 `work`.
//!    원인을 모르면 찍지 않는다(null).

/// 스위치 이름(README 환경변수 표).
pub const SWITCH_ENV: &str = "HARKROOM_CHAT_LANE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
}

impl Mode {
    /// 칸을 찍는 판인가 — `shadow`·`on` 둘 다 찍는다.
    pub fn stamps(self) -> bool {
        !matches!(self, Mode::Off)
    }
}

/// 스위치 글자를 읽는다 — `on`·`shadow` 만 뜻이 있고, 없거나 다른 값이면 꺼짐. 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_mode(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("on") => Mode::On,
        Some("shadow") => Mode::Shadow,
        _ => Mode::Off,
    }
}

/// 프로세스에 한 번 읽은 값([`crate::env_once`]).
pub fn mode() -> Mode {
    parse_mode(crate::env_once::CHAT_LANE.as_deref())
}

/// 글의 칸 — `message.lane` 에 적는 글자는 [`Lane::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Human,
    Work,
}

impl Lane {
    /// `message_lane_check` 가 받는 글자.
    pub fn as_str(self) -> &'static str {
        match self {
            Lane::Human => "human",
            Lane::Work => "work",
        }
    }
}

/// `message.kind` 칸.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User,
    Progress,
    Wake,
    System,
}

impl Kind {
    /// `message.kind` 글자에서 읽는다 — 모르는 글자는 `user` 로 본다(칸의 기본값).
    pub fn parse(raw: &str) -> Kind {
        match raw {
            "progress" => Kind::Progress,
            "wake" => Kind::Wake,
            "system" => Kind::System,
            _ => Kind::User,
        }
    }
}

/// `meta` 가 말하는 글의 종류 — 판정에 쓰는 것만 가른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meta {
    /// 표지 없는 글, 그리고 판정에 쓰지 않는 종류(`report` 등).
    Plain,
    /// 카드(선택·묶음·권한·머지 거절). `to_human` 은 받는 쪽이 사람인가(`ask.to.kind = human`).
    Card { to_human: bool },
    /// `meta.kind = failure`.
    Failure,
    /// `meta.kind = delegation`.
    Delegation,
}

/// 이 글을 쓴 턴을 연 원인의 칸.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnCause {
    /// 사람 글·사람의 카드 답이 연 턴.
    Human,
    /// 위임 글이 연 턴.
    Work,
    /// 원인이 없거나 따라갈 수 없다.
    Unknown,
}

impl TurnCause {
    /// 원인 글에서 읽은 칸 글자(`human`·`work`)를 옮긴다 — null·모르는 글자는 [`TurnCause::Unknown`].
    pub fn from_lane(raw: Option<&str>) -> TurnCause {
        match raw {
            Some("human") => TurnCause::Human,
            Some("work") => TurnCause::Work,
            _ => TurnCause::Unknown,
        }
    }
}

/// 판정 재료.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    pub kind: Kind,
    pub meta: Meta,
    /// 작성자 계정이 사람인가.
    pub author_human: bool,
    /// 시스템 줄에 사람이 누를 것이 달렸는가(멈춤 카드·막힘·비밀 알림). 시스템 줄이 아니면 보지 않는다.
    pub actionable: bool,
    pub turn_cause: TurnCause,
    /// 에이전트 글이 사람에게 하는 말인가 — 사람을 부르거나, 사람 요청 사슬의 관리자 끝 보고(모듈 머리말 7).
    pub addresses_human: bool,
}

/// 글의 칸을 정한다 — `None` 은 찍지 않는다(null). 차례는 모듈 머리말의 분류와 같다.
pub fn decide(i: Input) -> Option<Lane> {
    if matches!(i.kind, Kind::Progress | Kind::Wake) {
        return Some(Lane::Work);
    }
    match i.meta {
        Meta::Failure => return Some(Lane::Human),
        Meta::Card { to_human: true } => return Some(Lane::Human),
        Meta::Card { to_human: false } => return Some(Lane::Work),
        Meta::Delegation => return Some(Lane::Work),
        Meta::Plain => {}
    }
    if i.kind == Kind::System {
        return Some(if i.actionable {
            Lane::Human
        } else {
            Lane::Work
        });
    }
    if i.author_human || i.addresses_human {
        return Some(Lane::Human);
    }
    match i.turn_cause {
        TurnCause::Human => Some(Lane::Human),
        TurnCause::Work => Some(Lane::Work),
        TurnCause::Unknown => None,
    }
}

/// 스위치까지 본 판정 — 꺼져 있으면 언제나 `None`(찍지 않는다).
pub fn stamp(mode: Mode, i: Input) -> Option<Lane> {
    if mode.stamps() { decide(i) } else { None }
}

// ---- 글 넣는 자리에 잇기(CL-2′) ----------------------------------------------------------------------------------
//
// [`super::msg_post`] 가 글을 넣은 같은 tx 에서 [`stamp_post`] 를 부른다. 알림·답글 수·안 읽음은 스위치 `on` 일 때만
// 이 칸을 읽는다(CL-4, 아래). 스위치가 꺼졌거나 칸 권한이 없는 DB 에서는 아무것도 쓰지 않는다.
//
// 「턴을 연 글」(원점) 물려주기: 에이전트 글의 `meta.laneOrigin = { lane, messageId? }` 에 그 턴의 칸과, 이 턴을 연 **사람 글**의
// id 를 적는다. 다음 턴의 원인이 이 글(예약 줄·보고)이면 거기서 이어받는다 — 사슬을 몇 번 거쳐도 사람 글 id 가 이어진다.
// 원인은 오퍼레이터가 보낸 헤더가 아니라 **확인된 원인**(`cause_link::verified_cause_link`, 나를 최근에 깨운 글)만 쓴다.

use serde_json::{Map, Value};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 칸을 찍는 데 드는 권한(글 쓰기 풀). 없으면 꺼진 채 남는다 — 글 쓰기는 그대로다.
pub const LANE_WRITE_PRIVILEGES: &[(&str, &str)] =
    &[("message.lane", "UPDATE"), ("message.meta", "UPDATE")];

static WRITE_READY: AtomicBool = AtomicBool::new(false);
/// 스위치는 켜졌는데(`shadow`·`on`) 권한 확인이 실패해 찍지 못하는 판 — 지표 `harkroom_chat_lane_blocked` 로 드러낸다.
static BLOCKED: AtomicBool = AtomicBool::new(false);
static STAMPED_HUMAN: AtomicU64 = AtomicU64::new(0);
static STAMPED_WORK: AtomicU64 = AtomicU64::new(0);
static STAMPED_NONE: AtomicU64 = AtomicU64::new(0);
static STAMP_FAILURES: AtomicU64 = AtomicU64::new(0);

/// 기동 때 [`LANE_WRITE_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_write() {
    WRITE_READY.store(true, Ordering::Relaxed);
}

/// 기동 때 권한 확인 결과를 한 줄로 — `missing` 이 `None` 이면 확인 자체가 실패한 것이다.
/// 스위치가 켜졌는데 못 찍으면 `blocked = true` 와 크게 적은 줄을 돌려준다(조용히 꺼진 채 남지 않게).
/// 스위치가 꺼져 있으면 권한이 없어도 막힘이 아니다 — 알리는 줄만 낮게.
pub fn boot_report(mode: Mode, missing: Option<&[String]>) -> (bool, Option<String>) {
    let what = match missing {
        Some([]) => return (false, None),
        Some(m) => format!("missing privileges {m:?}"),
        None => "privilege check failed".to_string(),
    };
    if mode.stamps() {
        (
            true,
            Some(format!(
                "front: chat lane BLOCKED — {SWITCH_ENV} is set to stamp but {what}; posts are not stamped (metric harkroom_chat_lane_blocked=1)"
            )),
        )
    } else {
        (false, Some(format!("front: chat lane off — {what}")))
    }
}

/// [`boot_report`] 의 막힘 표지를 지표에 싣는다.
pub fn set_blocked(blocked: bool) {
    BLOCKED.store(blocked, Ordering::Relaxed);
}

/// 찍은 글 하나를 센다 — 칸을 정하지 못한 글(원인 모름)은 `none`.
fn count_stamp(lane: Option<Lane>) {
    let c = match lane {
        Some(Lane::Human) => &STAMPED_HUMAN,
        Some(Lane::Work) => &STAMPED_WORK,
        None => &STAMPED_NONE,
    };
    c.fetch_add(1, Ordering::Relaxed);
}

/// 찍기가 DB 오류로 실패했다 — 글은 그대로 들어가고(세이브포인트로 되돌림) 칸만 비는 것을 세고 한 줄 남긴다.
/// 글 id·본문은 적지 않는다.
pub fn record_failure(e: &sqlx::Error) {
    STAMP_FAILURES.fetch_add(1, Ordering::Relaxed);
    let code = e
        .as_database_error()
        .and_then(|d| d.code().map(|c| c.into_owned()))
        .unwrap_or_else(|| "io".into());
    eprintln!(
        "front: chat lane stamp failed (sqlstate {code}) — post kept without a lane (metric harkroom_chat_lane_stamp_failures_total)"
    );
}

/// `/metrics` 에 싣는다 — 계열은 처음부터 0 이다.
/// - `harkroom_chat_lane_active`: 지금 찍는 판인가(스위치 + 권한).
/// - `harkroom_chat_lane_blocked`: 스위치는 켰는데 권한이 없어 못 찍는다 — 0 이 아니면 경보.
/// - `harkroom_chat_lane_stamps_total{lane}`: 찍은 글(`none` 은 원인을 몰라 칸을 비운 에이전트 글).
/// - `harkroom_chat_lane_stamp_failures_total`: 찍다가 DB 오류가 나 칸 없이 남은 글.
pub fn render(out: &mut String) {
    let gauge = |out: &mut String, n: &str, help: &str, v: bool| {
        let _ = writeln!(
            out,
            "# HELP {n} {help}\n# TYPE {n} gauge\n{n} {}",
            u8::from(v)
        );
    };
    gauge(
        out,
        "harkroom_chat_lane_active",
        "message lane stamping is on (switch and grants)",
        active(),
    );
    gauge(
        out,
        "harkroom_chat_lane_blocked",
        "lane switch is on but the write pool lacks the lane grants",
        BLOCKED.load(Ordering::Relaxed),
    );
    let n = "harkroom_chat_lane_stamps_total";
    let _ = writeln!(
        out,
        "# HELP {n} posts stamped with a lane\n# TYPE {n} counter"
    );
    for (lane, c) in [
        ("human", &STAMPED_HUMAN),
        ("work", &STAMPED_WORK),
        ("none", &STAMPED_NONE),
    ] {
        let _ = writeln!(out, "{n}{{lane=\"{lane}\"}} {}", c.load(Ordering::Relaxed));
    }
    let n = "harkroom_chat_lane_quieted_total";
    let _ = writeln!(
        out,
        "# HELP {n} human inbox entries not written because the post is in the work lane (switch on)\n# TYPE {n} counter\n{n} {}",
        QUIETED.load(Ordering::Relaxed)
    );
    let n = "harkroom_chat_lane_stamp_failures_total";
    let _ = writeln!(
        out,
        "# HELP {n} lane stamps that failed with a database error (post kept without a lane)\n# TYPE {n} counter\n{n} {}",
        STAMP_FAILURES.load(Ordering::Relaxed)
    );
}

/// 이 판이 칸을 찍나 — 스위치와 권한 둘 다.
pub fn active() -> bool {
    WRITE_READY.load(Ordering::Relaxed) && mode().stamps()
}

/// 글 `meta` 에서 판정 재료를 읽는다.
pub fn meta_of(meta: &Map<String, Value>) -> Meta {
    if let Some(ask) = meta.get("ask") {
        // 받는 쪽을 적지 않은 카드는 사람에게 가는 카드다(`message.ask` 의 기본).
        let to_human = ask
            .get("to")
            .and_then(|t| t.get("kind"))
            .and_then(Value::as_str)
            .is_none_or(|k| k == "human");
        return Meta::Card { to_human };
    }
    match meta.get("kind").and_then(Value::as_str) {
        Some("failure") => Meta::Failure,
        Some("delegation") => Meta::Delegation,
        _ => Meta::Plain,
    }
}

/// 원인 글 한 줄 — [`CAUSE_SQL`] 의 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CauseRow {
    pub id: String,
    pub kind: String,
    pub author_human: bool,
    pub lane: Option<String>,
    pub meta_kind: Option<String>,
    pub origin_lane: Option<String>,
    pub origin_id: Option<String>,
}

/// 원인 글 읽기.
pub const CAUSE_SQL: &str = "select m.id::text, m.kind, (a.kind = 'human') as author_human, m.lane, m.meta->>'kind', \
       m.meta->'laneOrigin'->>'lane', m.meta->'laneOrigin'->>'messageId' \
       from message m join account a on a.id = m.author_id where m.id = $1::uuid";

/// 원인 글이 연 턴의 칸과 원점(사람 글 id).
/// - 예약 줄은 그 줄을 건 턴의 칸을 이어받는다(`laneOrigin.lane`) — 줄 자체는 `work` 지만 깨어난 턴은 원래 턴의 칸이다.
/// - 위임 글이 연 턴은 `work`.
/// - 그 밖은 원인 글에 찍힌 칸, 없으면 작성자가 사람이면 `human`, 모르면 찍지 않는다.
pub fn cause_of(c: Option<&CauseRow>) -> (TurnCause, Option<String>) {
    let Some(c) = c else {
        return (TurnCause::Unknown, None);
    };
    let origin = if c.author_human {
        Some(c.id.clone())
    } else {
        c.origin_id.clone()
    };
    let cause = if c.kind == "wake" {
        TurnCause::from_lane(c.origin_lane.as_deref())
    } else if c.meta_kind.as_deref() == Some("delegation") {
        TurnCause::Work
    } else if c.lane.is_some() {
        TurnCause::from_lane(c.lane.as_deref())
    } else if c.author_human {
        TurnCause::Human
    } else {
        TurnCause::Unknown
    };
    (cause, origin)
}

/// 에이전트 글의 `meta.laneOrigin` — 칸도 원점도 모르면 싣지 않는다.
pub fn lane_origin(cause: TurnCause, origin: Option<&str>) -> Option<Value> {
    let lane = match cause {
        TurnCause::Human => Some("human"),
        TurnCause::Work => Some("work"),
        TurnCause::Unknown => None,
    };
    if lane.is_none() && origin.is_none() {
        return None;
    }
    let mut o = Map::new();
    if let Some(l) = lane {
        o.insert("lane".into(), Value::from(l));
    }
    if let Some(id) = origin {
        o.insert("messageId".into(), Value::from(id));
    }
    Some(Value::Object(o))
}

const STAMP_SQL: &str = "update message set lane = $2, \
       meta = case when $3::jsonb is null then meta else coalesce(meta, '{}'::jsonb) || jsonb_build_object('laneOrigin', $3::jsonb) end \
       where id = $1::uuid";

/// 8-4-4-4-12 꼴의 16진 uuid 인가.
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// 본문이 부른 계정 가운데 사람이 있는가.
pub const MENTIONS_HUMAN_SQL: &str =
    "select exists(select 1 from account where id = any($1::uuid[]) and kind = 'human')";

/// 쓴 이가 이 스레드에서 아직 안 닫힌 위임을 받은 담당인가(보고하면 닫힐 것 포함 — 찍기는 닫기보다 먼저다).
pub const OPEN_DELEGATE_SQL: &str = "select exists(select 1 from team_delegation_item i \
       join team_delegation d on d.id = i.delegation_id \
       where d.thread_root_id = $2::uuid and i.delegate_account_id = $1::uuid and i.outcome is null)";

/// 끝 보고인가 — `message.report`(`meta.kind = report`) 또는 `message.post` 의 `objective: done`.
pub fn is_end_report(meta: &Map<String, Value>) -> bool {
    meta.get("kind").and_then(Value::as_str) == Some("report")
        || meta.get("objective").and_then(Value::as_str) == Some("done")
}

/// 사람 요청 사슬의 끝 보고가 사람 칸인가 — 사람 글 원점이 있고, 쓴 이가 이 스레드의 열린 담당이 아닐 때.
pub fn end_report_is_human(end_report: bool, has_human_origin: bool, open_delegate: bool) -> bool {
    end_report && has_human_origin && !open_delegate
}

/// 글을 넣은 같은 tx 에서 칸과 원점을 찍는다. [`active`] 가 거짓이면 아무것도 하지 않는다.
/// `cause` 는 확인된 원인 글 id(에이전트 글만). `mentioned` 는 본문이 부른 계정 id, `root` 는 스레드 머리.
#[allow(clippy::too_many_arguments)]
pub async fn stamp_post(
    tx: &mut sqlx::PgConnection,
    id: &str,
    kind: &str,
    meta: &Map<String, Value>,
    author_human: bool,
    author: &str,
    root: Option<&str>,
    mentioned: &[String],
    cause: Option<&str>,
) -> Result<(), sqlx::Error> {
    if !active() {
        return Ok(());
    }
    let row = match (author_human, cause) {
        (false, Some(c)) => sqlx::query_as::<
            _,
            (
                String,
                String,
                bool,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            ),
        >(CAUSE_SQL)
        .bind(c)
        .fetch_optional(&mut *tx)
        .await?
        .map(|r| CauseRow {
            id: r.0,
            kind: r.1,
            author_human: r.2,
            lane: r.3,
            meta_kind: r.4,
            origin_lane: r.5,
            origin_id: r.6,
        }),
        _ => None,
    };
    let (turn_cause, origin) = cause_of(row.as_ref());
    let mut addresses_human = false;
    // uuid 꼴만 넘긴다 — `<@…36자…>` 토큰은 대시만으로도 맞아서, 그대로 넘기면 `::uuid[]` 캐스트 오류로 찍기가 실패한다.
    let mentioned: Vec<&str> = mentioned
        .iter()
        .map(String::as_str)
        .filter(|s| is_uuid(s))
        .collect();
    if !author_human && !mentioned.is_empty() {
        addresses_human = sqlx::query_scalar(MENTIONS_HUMAN_SQL)
            .bind(&mentioned)
            .fetch_one(&mut *tx)
            .await?;
    }
    if let (false, false, Some(r), Some(_)) =
        (author_human, addresses_human, root, origin.as_deref())
        && is_end_report(meta)
    {
        let open_delegate: bool = sqlx::query_scalar(OPEN_DELEGATE_SQL)
            .bind(author)
            .bind(r)
            .fetch_one(&mut *tx)
            .await?;
        addresses_human = end_report_is_human(true, true, open_delegate);
    }
    let lane = decide(Input {
        kind: Kind::parse(kind),
        meta: meta_of(meta),
        author_human,
        actionable: false,
        turn_cause,
        addresses_human,
    });
    let carry = if author_human {
        None
    } else {
        lane_origin(turn_cause, origin.as_deref())
    };
    if lane.is_none() && carry.is_none() {
        count_stamp(None);
        return Ok(());
    }
    sqlx::query(STAMP_SQL)
        .bind(id)
        .bind(lane.map(Lane::as_str))
        .bind(carry.map(|v| v.to_string()))
        .execute(&mut *tx)
        .await?;
    count_stamp(lane);
    Ok(())
}

// ---- CL-4: 스위치 `on` 이면 작업 로그 칸 글을 사람의 알림·답글 수·안 읽음에서 뺀다 --------------------------------------
//
// `shadow` 는 찍기만 하고 아래는 모두 지금 그대로다. 칸이 없는 글(null)은 언제나 지금처럼 센다·알린다.
// 에이전트에게 가는 깨움(부름·머리 주인 `thread_reply`)은 칸과 상관없이 그대로다 — 빼는 것은 **사람 계정**의 inbox·푸시뿐이다.
// 사람을 부르는 글·관리자의 끝 보고는 판정에서 이미 `human` 이라 여기서 빠지지 않는다(CL-4b, 머리말 7).

/// 알림·답글 수·안 읽음을 칸으로 가르는 판인가 — `on` 만.
pub fn splits(mode: Mode) -> bool {
    matches!(mode, Mode::On)
}

/// 답글 수를 사람 칸만 세는 읽기 함수(마이그레이션 239)로 바꾼다 — `on` 이 아니면 글자 그대로.
/// `thread_stat_of_human` 은 `thread_stat_of` 와 out 칸 이름·차례가 같다.
pub fn reply_count_sql(mode: Mode, sql: String) -> String {
    if splits(mode) {
        sql.replace("thread_stat_of(", "thread_stat_of_human(")
    } else {
        sql
    }
}

/// 채널 안 읽음 수(`read_state`·`all_read_states`)에서 작업 로그 칸 글을 뺀다 — `on` 이 아니면 글자 그대로.
pub const UNREAD_ANCHOR: &str = "and m.author_id <> $1::uuid";
pub fn unread_sql(mode: Mode, sql: String) -> String {
    if splits(mode) {
        sql.replace(
            UNREAD_ANCHOR,
            "and m.author_id <> $1::uuid and coalesce(m.lane, 'human') <> 'work'",
        )
    } else {
        sql
    }
}

static QUIETED: AtomicU64 = AtomicU64::new(0);

/// 이 글이 작업 로그 칸이면 받는 사람 가운데 **사람 계정**을 돌려준다(뺄 것). `on` 이 아니면 DB 를 읽지 않고 빈 목록.
/// 칸은 글을 넣은 같은 tx 에서 알림보다 먼저 찍힌다([`stamp_post`]).
pub const QUIET_SQL: &str = "select a.id::text from account a join message m on m.id = $2::uuid \
     where a.id = any($1::uuid[]) and a.kind = 'human' and m.lane = 'work'";

pub async fn quiet_humans(
    conn: &mut sqlx::PgConnection,
    message_id: &str,
    ids: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    if !splits(mode()) || ids.is_empty() {
        return Ok(Vec::new());
    }
    let quiet: Vec<String> = sqlx::query_scalar(QUIET_SQL)
        .bind(ids)
        .bind(message_id)
        .fetch_all(&mut *conn)
        .await?;
    QUIETED.fetch_add(quiet.len() as u64, Ordering::Relaxed);
    Ok(quiet)
}

/// 시험용 — 판정만(DB 없이).
#[cfg(test)]
fn json_meta(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(kind: &str, human: bool) -> CauseRow {
        CauseRow {
            id: "c".into(),
            kind: kind.into(),
            author_human: human,
            ..CauseRow::default()
        }
    }

    #[test]
    fn human_cause_is_human_and_is_the_origin() {
        assert_eq!(
            cause_of(Some(&row("user", true))),
            (TurnCause::Human, Some("c".into()))
        );
        assert_eq!(cause_of(None), (TurnCause::Unknown, None));
    }

    #[test]
    fn delegation_cause_is_work_but_keeps_the_origin() {
        let r = CauseRow {
            meta_kind: Some("delegation".into()),
            lane: Some("work".into()),
            origin_lane: Some("human".into()),
            origin_id: Some("h".into()),
            ..row("user", false)
        };
        assert_eq!(cause_of(Some(&r)), (TurnCause::Work, Some("h".into())));
    }

    #[test]
    fn wake_cause_inherits_the_turn_that_set_it() {
        let r = CauseRow {
            lane: Some("work".into()),
            origin_lane: Some("human".into()),
            origin_id: Some("h".into()),
            ..row("wake", false)
        };
        assert_eq!(cause_of(Some(&r)), (TurnCause::Human, Some("h".into())));
        // 칸을 모르는 옛 예약 줄은 찍지 않는다.
        assert_eq!(
            cause_of(Some(&row("wake", false))),
            (TurnCause::Unknown, None)
        );
    }

    #[test]
    fn agent_cause_follows_its_stamp_or_stays_unknown() {
        let stamped = CauseRow {
            lane: Some("human".into()),
            ..row("user", false)
        };
        assert_eq!(cause_of(Some(&stamped)).0, TurnCause::Human);
        assert_eq!(cause_of(Some(&row("user", false))).0, TurnCause::Unknown);
    }

    #[test]
    fn meta_reading() {
        assert_eq!(meta_of(&json_meta(json!({}))), Meta::Plain);
        assert_eq!(
            meta_of(&json_meta(json!({"kind": "failure"}))),
            Meta::Failure
        );
        assert_eq!(
            meta_of(&json_meta(json!({"kind": "delegation"}))),
            Meta::Delegation
        );
        assert_eq!(meta_of(&json_meta(json!({"kind": "report"}))), Meta::Plain);
        assert_eq!(
            meta_of(&json_meta(json!({"ask": {}}))),
            Meta::Card { to_human: true }
        );
        assert_eq!(
            meta_of(&json_meta(json!({"ask": {"to": {"kind": "agent"}}}))),
            Meta::Card { to_human: false }
        );
    }

    #[test]
    fn lane_origin_shape() {
        assert_eq!(lane_origin(TurnCause::Unknown, None), None);
        assert_eq!(
            lane_origin(TurnCause::Human, Some("h")),
            Some(json!({"lane": "human", "messageId": "h"}))
        );
        assert_eq!(
            lane_origin(TurnCause::Work, None),
            Some(json!({"lane": "work"}))
        );
    }

    #[test]
    fn only_on_splits_reply_counts_unread_and_inbox() {
        assert!(!splits(Mode::Off));
        assert!(!splits(Mode::Shadow));
        assert!(splits(Mode::On));
        let feed = "SELECT * FROM thread_stat_of(CASE WHEN m.thread_root_id IS NULL THEN m.id END)"
            .to_string();
        for m in [Mode::Off, Mode::Shadow] {
            assert_eq!(reply_count_sql(m, feed.clone()), feed);
        }
        assert_eq!(
            reply_count_sql(Mode::On, feed),
            "SELECT * FROM thread_stat_of_human(CASE WHEN m.thread_root_id IS NULL THEN m.id END)"
        );
        let unread = "where m.channel_id = $2::uuid and m.author_id <> $1::uuid -- x".to_string();
        assert_eq!(unread_sql(Mode::Shadow, unread.clone()), unread);
        assert_eq!(
            unread_sql(Mode::On, unread),
            "where m.channel_id = $2::uuid and m.author_id <> $1::uuid and coalesce(m.lane, 'human') <> 'work' -- x"
        );
    }

    /// 골든 조각이 바꿀 자리를 그대로 갖고 있는지 — 조각이 바뀌어 바꿈이 조용히 빠지지 않게.
    #[test]
    fn golden_fragments_keep_the_anchors() {
        let v: Value =
            serde_json::from_str(include_str!("../../golden/sql_fragments.json")).unwrap();
        for k in ["all_read_states", "read_state"] {
            let s = v[k].as_str().unwrap();
            assert_eq!(s.matches(UNREAD_ANCHOR).count(), 1, "{k}");
        }
        for k in [
            "read_list_row",
            "list_messages_threadAround",
            "list_messages_threadBefore",
            "list_messages_threadSince",
            "list_messages_threadLatest",
            "list_messages_around",
            "list_messages_before",
            "list_messages_beforeFeed",
            "list_messages_since",
            "list_messages_latest",
            "inbox_thread_heads",
        ] {
            let s = v[k].as_str().unwrap();
            let on = reply_count_sql(Mode::On, s.to_string());
            assert!(!on.contains("thread_stat_of("), "{k}");
            assert_eq!(
                on.matches("thread_stat_of_human(").count(),
                s.matches("thread_stat_of(").count(),
                "{k}"
            );
        }
    }

    #[test]
    fn quiet_query_names_only_humans_on_work_posts() {
        assert!(QUIET_SQL.contains("a.kind = 'human'"));
        assert!(QUIET_SQL.contains("m.lane = 'work'"));
        assert!(QUIET_SQL.contains("m.id = $2::uuid"));
    }

    #[test]
    fn off_by_default() {
        assert!(!active());
    }

    #[test]
    fn boot_report_is_loud_only_when_the_switch_is_on() {
        let missing = vec!["UPDATE on message.lane".to_string()];
        assert_eq!(boot_report(Mode::On, Some(&[])), (false, None));
        assert_eq!(boot_report(Mode::Off, Some(&[])), (false, None));
        for mode in [Mode::Shadow, Mode::On] {
            let (blocked, line) = boot_report(mode, Some(&missing));
            assert!(blocked);
            let line = line.unwrap();
            assert!(line.contains("BLOCKED"), "{line}");
            assert!(line.contains("message.lane"), "{line}");
            let (blocked, line) = boot_report(mode, None);
            assert!(blocked);
            assert!(line.unwrap().contains("privilege check failed"));
        }
        let (blocked, line) = boot_report(Mode::Off, Some(&missing));
        assert!(!blocked);
        assert!(!line.unwrap().contains("BLOCKED"));
    }

    #[test]
    fn metrics_series_exist_from_zero() {
        let mut out = String::new();
        render(&mut out);
        for s in [
            "\nharkroom_chat_lane_active ",
            "\nharkroom_chat_lane_blocked ",
            "harkroom_chat_lane_stamps_total{lane=\"human\"} ",
            "harkroom_chat_lane_stamps_total{lane=\"work\"} ",
            "harkroom_chat_lane_stamps_total{lane=\"none\"} ",
            "\nharkroom_chat_lane_stamp_failures_total ",
            "\nharkroom_chat_lane_quieted_total ",
        ] {
            assert!(out.contains(s), "{s} missing in\n{out}");
        }
        assert!(out.contains("# TYPE harkroom_chat_lane_blocked gauge"));
    }

    fn agent(kind: Kind, meta: Meta, cause: TurnCause) -> Input {
        Input {
            kind,
            meta,
            author_human: false,
            actionable: false,
            turn_cause: cause,
            addresses_human: false,
        }
    }

    fn to_human(i: Input) -> Input {
        Input {
            addresses_human: true,
            ..i
        }
    }

    fn human(kind: Kind, meta: Meta) -> Input {
        Input {
            author_human: true,
            ..agent(kind, meta, TurnCause::Unknown)
        }
    }

    #[test]
    fn switch_like_other_modes() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("")), Mode::Off);
        assert_eq!(parse_mode(Some("off")), Mode::Off);
        assert_eq!(parse_mode(Some("1")), Mode::Off);
        assert_eq!(parse_mode(Some("true")), Mode::Off);
        assert_eq!(parse_mode(Some("shadow")), Mode::Shadow);
        assert_eq!(parse_mode(Some(" ON ")), Mode::On);
        assert!(!Mode::Off.stamps());
        assert!(Mode::Shadow.stamps());
        assert!(Mode::On.stamps());
    }

    #[test]
    fn lane_letters_match_the_column_check() {
        assert_eq!(Lane::Human.as_str(), "human");
        assert_eq!(Lane::Work.as_str(), "work");
    }

    #[test]
    fn kind_letters() {
        assert_eq!(Kind::parse("user"), Kind::User);
        assert_eq!(Kind::parse("progress"), Kind::Progress);
        assert_eq!(Kind::parse("wake"), Kind::Wake);
        assert_eq!(Kind::parse("system"), Kind::System);
        assert_eq!(Kind::parse("?"), Kind::User);
    }

    #[test]
    fn human_post_is_human() {
        assert_eq!(decide(human(Kind::User, Meta::Plain)), Some(Lane::Human));
    }

    #[test]
    fn card_follows_its_target() {
        for cause in [TurnCause::Human, TurnCause::Work, TurnCause::Unknown] {
            assert_eq!(
                decide(agent(Kind::User, Meta::Card { to_human: true }, cause)),
                Some(Lane::Human)
            );
            assert_eq!(
                decide(agent(Kind::User, Meta::Card { to_human: false }, cause)),
                Some(Lane::Work)
            );
        }
        // 서버가 시스템 줄로 세운 카드도 받는 쪽을 따른다.
        assert_eq!(
            decide(agent(
                Kind::System,
                Meta::Card { to_human: true },
                TurnCause::Unknown
            )),
            Some(Lane::Human)
        );
    }

    #[test]
    fn failure_is_human_even_in_a_delegated_turn() {
        for cause in [TurnCause::Human, TurnCause::Work, TurnCause::Unknown] {
            assert_eq!(
                decide(agent(Kind::User, Meta::Failure, cause)),
                Some(Lane::Human)
            );
        }
    }

    #[test]
    fn delegation_post_is_work() {
        for cause in [TurnCause::Human, TurnCause::Work, TurnCause::Unknown] {
            assert_eq!(
                decide(agent(Kind::User, Meta::Delegation, cause)),
                Some(Lane::Work)
            );
        }
    }

    #[test]
    fn agent_post_follows_the_turn_cause() {
        assert_eq!(
            decide(agent(Kind::User, Meta::Plain, TurnCause::Human)),
            Some(Lane::Human)
        );
        assert_eq!(
            decide(agent(Kind::User, Meta::Plain, TurnCause::Work)),
            Some(Lane::Work)
        );
    }

    /// CL-4b — 사람에게 하는 말은 깨운 글(위임 결과·예약)의 칸과 상관없이 `human`, 같은 턴의 다른 글은 물려받은 `work`.
    #[test]
    fn post_addressing_a_human_is_human_whatever_woke_the_turn() {
        for cause in [TurnCause::Human, TurnCause::Work, TurnCause::Unknown] {
            assert_eq!(
                decide(to_human(agent(Kind::User, Meta::Plain, cause))),
                Some(Lane::Human)
            );
        }
        // 같은 턴의 @ 없는 글은 그대로 원인의 칸이다.
        assert_eq!(
            decide(agent(Kind::User, Meta::Plain, TurnCause::Work)),
            Some(Lane::Work)
        );
        // 진행·대기 줄과 에이전트에게 가는 카드·위임 글은 사람을 불러도 작업 로그다.
        for i in [
            agent(Kind::Progress, Meta::Plain, TurnCause::Work),
            agent(Kind::Wake, Meta::Plain, TurnCause::Work),
            agent(Kind::User, Meta::Card { to_human: false }, TurnCause::Work),
            agent(Kind::User, Meta::Delegation, TurnCause::Human),
            agent(Kind::System, Meta::Plain, TurnCause::Work),
        ] {
            assert_eq!(decide(to_human(i)), Some(Lane::Work), "{i:?}");
        }
    }

    #[test]
    fn end_report_reading() {
        assert!(is_end_report(&json_meta(json!({"kind": "report"}))));
        assert!(is_end_report(&json_meta(json!({"objective": "done"}))));
        assert!(!is_end_report(&json_meta(json!({"objective": "waiting"}))));
        assert!(!is_end_report(&json_meta(json!({"kind": "failure"}))));
        assert!(!is_end_report(&json_meta(json!({}))));
    }

    /// 관리자의 끝 보고만 사람 칸 — 담당의 보고(열린 위임을 받은 쪽)·사람 원점이 없는 사슬은 아니다.
    #[test]
    fn end_report_is_human_only_for_the_top_of_a_human_chain() {
        assert!(end_report_is_human(true, true, false));
        assert!(!end_report_is_human(true, true, true));
        assert!(!end_report_is_human(true, false, false));
        assert!(!end_report_is_human(false, true, false));
    }

    #[test]
    fn helper_queries_read_what_they_say() {
        assert!(MENTIONS_HUMAN_SQL.contains("kind = 'human'"));
        assert!(is_uuid("00000000-0000-4000-8000-00000000000a"));
        assert!(!is_uuid("------------------------------------"));
        assert!(!is_uuid("00000000-0000-4000-8000-00000000000"));
        assert!(OPEN_DELEGATE_SQL.contains("i.outcome is null"));
        assert!(OPEN_DELEGATE_SQL.contains("d.thread_root_id = $2::uuid"));
        assert!(OPEN_DELEGATE_SQL.contains("i.delegate_account_id = $1::uuid"));
    }

    #[test]
    fn unknown_cause_is_not_stamped() {
        assert_eq!(
            decide(agent(Kind::User, Meta::Plain, TurnCause::Unknown)),
            None
        );
    }

    #[test]
    fn progress_and_wake_lines_are_work() {
        for kind in [Kind::Progress, Kind::Wake] {
            for cause in [TurnCause::Human, TurnCause::Work, TurnCause::Unknown] {
                assert_eq!(decide(agent(kind, Meta::Plain, cause)), Some(Lane::Work));
            }
            // 진행·대기 줄은 종류 표지나 작성자가 무엇이든 작업 로그다.
            assert_eq!(decide(human(kind, Meta::Plain)), Some(Lane::Work));
            assert_eq!(
                decide(agent(kind, Meta::Failure, TurnCause::Human)),
                Some(Lane::Work)
            );
        }
    }

    #[test]
    fn system_line_is_work_unless_actionable() {
        let line = agent(Kind::System, Meta::Plain, TurnCause::Human);
        assert_eq!(decide(line), Some(Lane::Work));
        // 사람이 남긴 시스템 줄(멤버 넣기 등)도 작업 로그다.
        assert_eq!(decide(human(Kind::System, Meta::Plain)), Some(Lane::Work));
        let actionable = Input {
            actionable: true,
            ..line
        };
        assert_eq!(decide(actionable), Some(Lane::Human));
        // 누를 것 표지는 시스템 줄에서만 본다.
        let not_system = Input {
            actionable: true,
            ..agent(Kind::User, Meta::Plain, TurnCause::Work)
        };
        assert_eq!(decide(not_system), Some(Lane::Work));
    }

    #[test]
    fn cause_from_stamped_lane() {
        assert_eq!(TurnCause::from_lane(Some("human")), TurnCause::Human);
        assert_eq!(TurnCause::from_lane(Some("work")), TurnCause::Work);
        assert_eq!(TurnCause::from_lane(None), TurnCause::Unknown);
        assert_eq!(TurnCause::from_lane(Some("x")), TurnCause::Unknown);
    }

    #[test]
    fn off_never_stamps_and_shadow_equals_on() {
        let cases = [
            human(Kind::User, Meta::Plain),
            agent(Kind::User, Meta::Failure, TurnCause::Work),
            agent(Kind::User, Meta::Plain, TurnCause::Work),
            agent(Kind::Progress, Meta::Plain, TurnCause::Human),
            agent(Kind::User, Meta::Plain, TurnCause::Unknown),
        ];
        for c in cases {
            assert_eq!(stamp(Mode::Off, c), None);
            assert_eq!(stamp(Mode::Shadow, c), decide(c));
            assert_eq!(stamp(Mode::On, c), decide(c));
        }
    }
}
