//! CL-9 N1 — 글의 **칸(lane)** 판정 한 길. 서버가 글을 **넣는 INSERT 안에서** 그 글이 사람 채팅(`human`)인지 작업 로그(`work`)인지
//! 정한다. 뒤따르는 UPDATE·물려받기 사슬은 없다 — 넣는 순간 칸이 서고, 판정은 언제나 둘 중 하나다(null 을 만들지 않는다).
//!
//! 분류(위에서부터 처음 맞는 줄 — 4줄 규칙):
//! 1. 사람이 쓴 보통 글 → `human`.
//! 2. 글 종류로 정해지는 것:
//!    - 진행 줄(`kind = progress`)·대기 줄(`kind = wake`) → `work`(누가 썼든).
//!    - 실패(`meta.kind = failure`) → `human`(위임받은 쪽의 실패도 — 막힘은 숨기지 않는다).
//!    - 카드 → 받는 쪽이 사람이면 `human`, 에이전트면 `work`. 묶음 카드(`askBundle`)·서버 권한 카드([`HUMAN_CARD_KEYS`])는 사람 카드다.
//!    - 위임 글(`meta.kind = delegation`) → `work`.
//!    - 시스템 줄(`kind = system`) → `work`. 사람이 누르거나 고칠 것이 달린 줄([`ACTIONABLE_SYSTEM_KEYS`])만 `human`.
//! 3. 에이전트의 보통 글·보고:
//!    - 본문이 사람 계정을 부른다(저장된 `<@id>` 토큰 가운데 사람 계정) → `human`.
//!    - 이 턴을 사람이 직접 깨웠다(확인된 원인 글의 작성자가 사람, 또는 사람이 답한 카드) → `human`.
//!    - 쓴 이가 지금 이 스레드에서 안 닫힌 위임을 받은 담당이다(`team_delegation`·`team_delegation_item`) → `work`.
//!    - 그 밖(창구) → `human`.
//! 4. 재료를 못 읽으면(DB 오류) → `human`(숨기지 않는 쪽). 판정 실패가 글 쓰기 실패가 되지 않는다.
//!
//! 스위치 `HARKROOM_CHAT_LANE` 는 이제 **찍기와 무관**하다 — `on` 일 때 알림·답글 수·안 읽음을 칸으로 가르는 일(CL-4, 아래)만 켠다.

use serde_json::{Map, Value};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 스위치 이름(README 환경변수 표).
pub const SWITCH_ENV: &str = "HARKROOM_CHAT_LANE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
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
    /// 카드. `to_human` 은 받는 쪽이 사람인가.
    Card { to_human: bool },
    /// `meta.kind = failure`.
    Failure,
    /// `meta.kind = delegation`.
    Delegation,
}

/// 사람에게 가는 카드로 보는 meta 칸 — 묶음 카드와 서버만 쓰는 권한 카드(권한 요청·거울·머지 거절·API 막힘).
/// 이 칸이 있으면 `ask.to` 를 보지 않고 사람 카드다(누를 사람이 사람뿐이다).
pub const HUMAN_CARD_KEYS: [&str; 5] = [
    "askBundle",
    "permissionRequest",
    "permissionMirror",
    "mergeDenial",
    "blocked",
];

/// 사람이 누르거나 고칠 것이 달린 **시스템 줄**의 meta 칸 — 칸 판정에서 이것만 `human`, 나머지 시스템 줄은 `work`.
/// 이 목록이 한 곳이다(옛 글 이관 N2 도 같은 목록을 쓴다).
/// - `secretNotice`: 에이전트가 만든 비밀을 소유자에게 알림(소유자가 맡거나 거둔다).
/// - `planStall`: 계획판 「멈춤?」 줄(사람이 다시 정한다, 옛 줄).
/// - `skillSlug`: 스킬 제안(사람이 승인한다).
/// - `chatApproval`: 사람이 글로 쓴 「승인」에 대한 결과·거절·안내(그 사람이 링크를 붙여 다시 쓴다).
/// - `permissionUserDecision`: 소유자 아닌 사람이 권한을 승인했음을 소유자에게 알림(소유자가 거둘 수 있다).
/// - `operatorOutdated`: 오퍼레이터 판이 낮음(사람이 앱을 올린다).
///
/// 머지 결과 줄(`merge`)·PR 감시(`prWatch`)·자격 넘김·모델/자격 설정·누름 기록 같은 알림 줄은 누를 것이 없어 `work` 다.
/// 머지 **거절**은 카드(`mergeDenial`·`ask`)라 카드 규칙으로 `human` 이다.
pub const ACTIONABLE_SYSTEM_KEYS: [&str; 6] = [
    "secretNotice",
    "planStall",
    "skillSlug",
    "chatApproval",
    "permissionUserDecision",
    "operatorOutdated",
];

fn present(meta: &Map<String, Value>, key: &str) -> bool {
    meta.get(key).is_some_and(|v| !v.is_null())
}

/// 시스템 줄에 사람이 누를 것이 달렸는가([`ACTIONABLE_SYSTEM_KEYS`]).
pub fn actionable(meta: &Map<String, Value>) -> bool {
    ACTIONABLE_SYSTEM_KEYS.iter().any(|k| present(meta, k))
}

/// 글 `meta` 에서 판정 재료를 읽는다.
pub fn meta_of(meta: &Map<String, Value>) -> Meta {
    if meta.get("kind").and_then(Value::as_str) == Some("askBundle")
        || HUMAN_CARD_KEYS.iter().any(|k| present(meta, k))
    {
        return Meta::Card { to_human: true };
    }
    if let Some(ask) = meta.get("ask").filter(|v| !v.is_null()) {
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

/// 규칙 1·2 — 글 종류와 작성자만으로 정해지면 그 칸, 에이전트 보통 글·보고면 `None`(규칙 3 으로).
pub fn by_kind(kind: Kind, meta: Meta, author_human: bool, actionable: bool) -> Option<Lane> {
    if matches!(kind, Kind::Progress | Kind::Wake) {
        return Some(Lane::Work);
    }
    match meta {
        Meta::Failure | Meta::Card { to_human: true } => return Some(Lane::Human),
        Meta::Card { to_human: false } | Meta::Delegation => return Some(Lane::Work),
        Meta::Plain => {}
    }
    if kind == Kind::System {
        return Some(if actionable { Lane::Human } else { Lane::Work });
    }
    author_human.then_some(Lane::Human)
}

/// 규칙 3 — 에이전트의 보통 글·보고.
pub fn agent_post(mentions_human: bool, woken_by_human: bool, open_delegate: bool) -> Lane {
    if mentions_human || woken_by_human || !open_delegate {
        Lane::Human
    } else {
        Lane::Work
    }
}

/// 판정 재료(시험·설명용으로 한데 모은 꼴).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    pub kind: Kind,
    pub meta: Meta,
    /// 작성자 계정이 사람인가.
    pub author_human: bool,
    /// 시스템 줄에 사람이 누를 것이 달렸는가([`actionable`]). 시스템 줄이 아니면 보지 않는다.
    pub actionable: bool,
    /// 본문이 사람 계정을 부른다.
    pub mentions_human: bool,
    /// 이 턴을 사람이 직접 깨웠다(사람 글·사람이 답한 카드).
    pub woken_by_human: bool,
    /// 쓴 이가 지금 이 스레드의 열린 위임 담당이다.
    pub open_delegate: bool,
}

/// 글의 칸을 정한다(규칙 1~3). 규칙 4(못 읽음 → 채팅)는 [`lane_at_insert`] 가 맡는다.
pub fn decide(i: Input) -> Lane {
    by_kind(i.kind, i.meta, i.author_human, i.actionable)
        .unwrap_or_else(|| agent_post(i.mentions_human, i.woken_by_human, i.open_delegate))
}

// ---- 글 넣는 자리에 잇기 ------------------------------------------------------------------------------------------
//
// [`super::msg_post`] 가 INSERT **앞**에서 [`lane_at_insert`] 를 부르고, 받은 칸을 INSERT 의 `lane` 칸에, 원점을 `meta.laneOrigin` 에 싣는다.
// 읽기는 세이브포인트 안에서 하고, 실패하면 되돌린 뒤 `human` 으로 넣는다(글 쓰기는 그대로).
//
// 원점(`meta.laneOrigin.messageId`): 이 턴을 연 **사람 글**의 id. 턴 맥락이 위쪽 사슬의 사람 말을 찾는 데 쓴다(칸 판정에는 쓰지 않는다).
// 원인은 오퍼레이터가 보낸 헤더가 아니라 **확인된 원인**(`cause_link::verified_cause_link`, 나를 최근에 깨운 글)만 쓴다.

/// 칸을 넣는 데 드는 권한(글 쓰기 풀). 없으면 글 쓰기 자체가 실패하므로 기동 때 크게 적는다.
pub const LANE_WRITE_PRIVILEGES: &[(&str, &str)] = &[("message.lane", "INSERT")];

/// 기동 때 권한 확인이 실패했거나 권한이 없다 — 지표 `harkroom_chat_lane_blocked` 로 드러낸다.
static BLOCKED: AtomicBool = AtomicBool::new(false);
static STAMPED_HUMAN: AtomicU64 = AtomicU64::new(0);
static STAMPED_WORK: AtomicU64 = AtomicU64::new(0);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);

/// 기동 때 권한 확인 결과를 한 줄로 — `missing` 이 `None` 이면 확인 자체가 실패한 것이다.
/// 칸은 언제나 INSERT 에 실리므로 권한이 없으면 막힘(`blocked = true`)이고 크게 적는다.
pub fn boot_report(missing: Option<&[String]>) -> (bool, Option<String>) {
    let what = match missing {
        Some([]) => return (false, None),
        Some(m) => format!("missing privileges {m:?}"),
        None => "privilege check failed".to_string(),
    };
    (
        true,
        Some(format!(
            "front: chat lane BLOCKED — posts carry message.lane at insert but {what} (metric harkroom_chat_lane_blocked=1)"
        )),
    )
}

/// [`boot_report`] 의 막힘 표지를 지표에 싣는다.
pub fn set_blocked(blocked: bool) {
    BLOCKED.store(blocked, Ordering::Relaxed);
}

fn count_stamp(lane: Lane) {
    let c = match lane {
        Lane::Human => &STAMPED_HUMAN,
        Lane::Work => &STAMPED_WORK,
    };
    c.fetch_add(1, Ordering::Relaxed);
}

/// 판정 재료 읽기가 DB 오류로 실패했다 — 글은 `human` 으로 들어가고(규칙 4), 그것을 세고 한 줄 남긴다. 글 id·본문은 적지 않는다.
pub fn record_failure(e: &sqlx::Error) {
    FALLBACKS.fetch_add(1, Ordering::Relaxed);
    let code = e
        .as_database_error()
        .and_then(|d| d.code().map(|c| c.into_owned()))
        .unwrap_or_else(|| "io".into());
    eprintln!(
        "front: chat lane read failed (sqlstate {code}) — post kept in the human lane (metric harkroom_chat_lane_fallbacks_total)"
    );
}

/// `/metrics` 에 싣는다 — 계열은 처음부터 0 이다.
/// - `harkroom_chat_lane_blocked`: 글 쓰기 풀에 칸 권한이 없다(또는 확인 실패) — 0 이 아니면 경보.
/// - `harkroom_chat_lane_stamps_total{lane}`: 칸을 정해 넣은 글.
/// - `harkroom_chat_lane_fallbacks_total`: 재료를 못 읽어 `human` 으로 넣은 글(규칙 4).
/// - `harkroom_chat_lane_quieted_total`: 작업 로그 칸이라 사람 알림을 쓰지 않은 수(스위치 `on`).
pub fn render(out: &mut String) {
    let n = "harkroom_chat_lane_blocked";
    let _ = writeln!(
        out,
        "# HELP {n} the write pool lacks the lane grant (posts would fail to insert)\n# TYPE {n} gauge\n{n} {}",
        u8::from(BLOCKED.load(Ordering::Relaxed))
    );
    let n = "harkroom_chat_lane_stamps_total";
    let _ = writeln!(
        out,
        "# HELP {n} posts inserted with a lane\n# TYPE {n} counter"
    );
    for (lane, c) in [("human", &STAMPED_HUMAN), ("work", &STAMPED_WORK)] {
        let _ = writeln!(out, "{n}{{lane=\"{lane}\"}} {}", c.load(Ordering::Relaxed));
    }
    let n = "harkroom_chat_lane_quieted_total";
    let _ = writeln!(
        out,
        "# HELP {n} human inbox entries not written because the post is in the work lane (switch on)\n# TYPE {n} counter\n{n} {}",
        QUIETED.load(Ordering::Relaxed)
    );
    let n = "harkroom_chat_lane_fallbacks_total";
    let _ = writeln!(
        out,
        "# HELP {n} posts put in the human lane because the lane inputs could not be read\n# TYPE {n} counter\n{n} {}",
        FALLBACKS.load(Ordering::Relaxed)
    );
}

/// 원인 글 한 줄 — [`CAUSE_SQL`] 의 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CauseRow {
    pub id: String,
    /// 원인 글의 작성자가 사람이다.
    pub author_human: bool,
    /// 원인 글이 사람이 답한 카드다(`meta.ask.answeredBy` 가 사람 계정).
    pub answered_by_human: bool,
    /// 원인 글이 실어 온 원점(`meta.laneOrigin.messageId`).
    pub origin_id: Option<String>,
}

/// 원인 글 읽기. `answeredBy` 는 글자로 견준다(모양이 틀려도 캐스트 오류가 나지 않게).
pub const CAUSE_SQL: &str = "select m.id::text, (a.kind = 'human') as author_human, \
       exists(select 1 from account b where b.kind = 'human' and b.id::text = m.meta->'ask'->>'answeredBy') as answered_by_human, \
       m.meta->'laneOrigin'->>'messageId' \
       from message m join account a on a.id = m.author_id where m.id = $1::uuid";

impl CauseRow {
    /// 사람이 직접 깨운 턴인가 — 사람 글, 또는 사람이 답한 카드. 예약 줄·위임 글·에이전트 글은 아니다(사슬을 따라가지 않는다).
    pub fn woken_by_human(&self) -> bool {
        self.author_human || self.answered_by_human
    }

    /// 이 턴의 원점(사람 글 id) — 원인이 사람 글이면 그 글, 아니면 원인 글이 실어 온 원점.
    pub fn origin(&self) -> Option<&str> {
        if self.author_human {
            Some(&self.id)
        } else {
            self.origin_id.as_deref()
        }
    }
}

/// 에이전트 글의 `meta.laneOrigin` — 원점이 없으면 싣지 않는다.
pub fn lane_origin(origin: Option<&str>) -> Option<Value> {
    let id = origin?;
    let mut o = Map::new();
    o.insert("messageId".into(), Value::from(id));
    Some(Value::Object(o))
}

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

/// 쓴 이가 지금 이 스레드에서 안 닫힌 위임을 받은 담당인가 — 위임 정본(`team_delegation`·`team_delegation_item`)에서 본다.
/// 닫는 보고는 이 판정 **뒤에** 위임을 닫으므로 아직 열린 것으로 보인다(담당의 끝 보고는 위임자에게 가는 말이라 로그).
pub const OPEN_DELEGATE_SQL: &str = "select exists(select 1 from team_delegation_item i \
       join team_delegation d on d.id = i.delegation_id \
       where d.thread_root_id = $2::uuid and i.delegate_account_id = $1::uuid \
       and i.closed_at is null and i.outcome is null)";

/// 칸 판정에 넘기는 글.
#[derive(Debug, Clone, Copy)]
pub struct Post<'a> {
    pub kind: &'a str,
    pub meta: &'a Map<String, Value>,
    pub author_human: bool,
    pub author: &'a str,
    /// 스레드 머리(최상위 글이면 `None`).
    pub root: Option<&'a str>,
    /// 본문의 저장 토큰 `<@id>` 가 가리킨 계정 id([`super::mention_parse::mentioned_ids`]).
    pub mentioned: &'a [String],
    /// 확인된 원인 글 id(에이전트 글만).
    pub cause: Option<&'a str>,
}

/// 재료를 읽어 칸과 원점을 정한다 — 읽기 오류는 그대로 돌려준다([`lane_at_insert`] 가 `human` 으로 바꾼다).
pub async fn decide_post(
    conn: &mut sqlx::PgConnection,
    p: Post<'_>,
) -> Result<(Lane, Option<Value>), sqlx::Error> {
    let cause = match (p.author_human, p.cause) {
        (false, Some(c)) if is_uuid(c) => {
            sqlx::query_as::<_, (String, bool, bool, Option<String>)>(CAUSE_SQL)
                .bind(c)
                .fetch_optional(&mut *conn)
                .await?
                .map(|r| CauseRow {
                    id: r.0,
                    author_human: r.1,
                    answered_by_human: r.2,
                    origin_id: r.3,
                })
        }
        _ => None,
    };
    let origin = if p.author_human {
        None
    } else {
        lane_origin(cause.as_ref().and_then(CauseRow::origin))
    };
    if let Some(l) = by_kind(
        Kind::parse(p.kind),
        meta_of(p.meta),
        p.author_human,
        actionable(p.meta),
    ) {
        return Ok((l, origin));
    }
    // 규칙 3 — 에이전트의 보통 글·보고. 앞 줄이 맞으면 뒤 읽기는 하지 않는다.
    // uuid 꼴만 넘긴다 — `<@…36자…>` 토큰은 대시만으로도 맞아서, 그대로 넘기면 `::uuid[]` 캐스트 오류가 난다.
    let mentioned: Vec<&str> = p
        .mentioned
        .iter()
        .map(String::as_str)
        .filter(|s| is_uuid(s))
        .collect();
    let mentions_human = !mentioned.is_empty()
        && sqlx::query_scalar(MENTIONS_HUMAN_SQL)
            .bind(&mentioned)
            .fetch_one(&mut *conn)
            .await?;
    let woken_by_human = cause.as_ref().is_some_and(CauseRow::woken_by_human);
    let open_delegate = match (mentions_human || woken_by_human, p.root) {
        (false, Some(r)) if is_uuid(r) => {
            sqlx::query_scalar(OPEN_DELEGATE_SQL)
                .bind(p.author)
                .bind(r)
                .fetch_one(&mut *conn)
                .await?
        }
        _ => false,
    };
    Ok((
        agent_post(mentions_human, woken_by_human, open_delegate),
        origin,
    ))
}

/// INSERT 앞에서 칸을 정한다 — 읽기는 세이브포인트 안에서 하고, 실패하면 되돌린 뒤 `human`(규칙 4)·원점 없음.
/// 세이브포인트를 열거나 닫는 것 자체가 실패하면 그 오류는 돌려준다(그때는 tx 가 이미 쓸 수 없다).
pub async fn lane_at_insert(
    tx: &mut sqlx::PgConnection,
    p: Post<'_>,
) -> Result<(Lane, Option<Value>), sqlx::Error> {
    let mut sp = sqlx::Acquire::begin(&mut *tx).await?;
    let out = match decide_post(&mut sp, p).await {
        Ok(v) => {
            sp.commit().await?;
            v
        }
        Err(e) => {
            sp.rollback().await?;
            record_failure(&e);
            (Lane::Human, None)
        }
    };
    count_stamp(out.0);
    Ok(out)
}

// ---- CL-4: 스위치 `on` 이면 작업 로그 칸 글을 사람의 알림·답글 수·안 읽음에서 뺀다 --------------------------------------
//
// `shadow`·꺼짐이면 아래는 모두 칸과 무관하게 센다·알린다. 칸이 없는 옛 글(null)은 언제나 지금처럼 센다·알린다(N2 이관 전).
// 에이전트에게 가는 깨움(부름·머리 주인 `thread_reply`)은 칸과 상관없이 그대로다 — 빼는 것은 **사람 계정**의 inbox·푸시뿐이다.
// 사람을 부르는 글·사람이 깨운 턴의 글·창구의 글은 판정에서 이미 `human` 이라 여기서 빠지지 않는다(머리말 규칙 3).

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
/// 칸은 글을 넣는 INSERT 에 실려 알림보다 먼저 선다([`lane_at_insert`]).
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

    fn agent(kind: Kind, meta: Meta) -> Input {
        Input {
            kind,
            meta,
            author_human: false,
            actionable: false,
            mentions_human: false,
            woken_by_human: false,
            open_delegate: false,
        }
    }

    fn human(kind: Kind, meta: Meta) -> Input {
        Input {
            author_human: true,
            ..agent(kind, meta)
        }
    }

    fn delegate(i: Input) -> Input {
        Input {
            open_delegate: true,
            ..i
        }
    }

    #[test]
    fn switch_like_other_modes() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("")), Mode::Off);
        assert_eq!(parse_mode(Some("off")), Mode::Off);
        assert_eq!(parse_mode(Some("1")), Mode::Off);
        assert_eq!(parse_mode(Some("shadow")), Mode::Shadow);
        assert_eq!(parse_mode(Some(" ON ")), Mode::On);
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

    /// 규칙 1 — 사람 글은 담당이든 아니든 채팅.
    #[test]
    fn human_post_is_human() {
        assert_eq!(decide(human(Kind::User, Meta::Plain)), Lane::Human);
        assert_eq!(
            decide(delegate(human(Kind::User, Meta::Plain))),
            Lane::Human
        );
    }

    #[test]
    fn progress_and_wake_lines_are_work_whoever_wrote_them() {
        for kind in [Kind::Progress, Kind::Wake] {
            assert_eq!(decide(agent(kind, Meta::Plain)), Lane::Work);
            assert_eq!(decide(human(kind, Meta::Plain)), Lane::Work);
            let loud = Input {
                mentions_human: true,
                woken_by_human: true,
                ..agent(kind, Meta::Failure)
            };
            assert_eq!(decide(loud), Lane::Work);
        }
    }

    #[test]
    fn failure_is_human_even_for_a_delegate() {
        assert_eq!(decide(agent(Kind::User, Meta::Failure)), Lane::Human);
        assert_eq!(
            decide(delegate(agent(Kind::User, Meta::Failure))),
            Lane::Human
        );
    }

    #[test]
    fn card_follows_its_target() {
        for i in [
            agent(Kind::User, Meta::Card { to_human: true }),
            delegate(agent(Kind::User, Meta::Card { to_human: true })),
            agent(Kind::System, Meta::Card { to_human: true }),
        ] {
            assert_eq!(decide(i), Lane::Human, "{i:?}");
        }
        let to_agent = Input {
            mentions_human: true,
            ..agent(Kind::User, Meta::Card { to_human: false })
        };
        assert_eq!(decide(to_agent), Lane::Work);
    }

    #[test]
    fn delegation_post_is_work_even_when_it_names_a_human() {
        let i = Input {
            mentions_human: true,
            woken_by_human: true,
            ..agent(Kind::User, Meta::Delegation)
        };
        assert_eq!(decide(i), Lane::Work);
    }

    #[test]
    fn system_line_is_work_unless_actionable() {
        assert_eq!(decide(agent(Kind::System, Meta::Plain)), Lane::Work);
        // 사람이 남긴 시스템 줄(멤버 넣기 등)도 작업 로그다.
        assert_eq!(decide(human(Kind::System, Meta::Plain)), Lane::Work);
        let actionable = Input {
            actionable: true,
            ..agent(Kind::System, Meta::Plain)
        };
        assert_eq!(decide(actionable), Lane::Human);
        // 누를 것 표지는 시스템 줄에서만 본다 — 담당의 보통 글이면 규칙 3 으로 간다.
        let not_system = Input {
            actionable: true,
            ..delegate(agent(Kind::User, Meta::Plain))
        };
        assert_eq!(decide(not_system), Lane::Work);
    }

    /// 규칙 3 — 사람 부름·사람이 깨운 턴은 담당이어도 채팅, 담당의 그 밖 글은 로그, 담당이 아니면(창구) 채팅.
    #[test]
    fn agent_post_rule() {
        assert_eq!(agent_post(false, false, false), Lane::Human);
        assert_eq!(agent_post(false, false, true), Lane::Work);
        assert_eq!(agent_post(true, false, true), Lane::Human);
        assert_eq!(agent_post(false, true, true), Lane::Human);
        assert_eq!(agent_post(true, true, false), Lane::Human);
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
        assert_eq!(meta_of(&json_meta(json!({"ask": null}))), Meta::Plain);
    }

    /// 묶음 카드·서버 권한 카드는 `ask.to` 와 상관없이 사람 카드다.
    #[test]
    fn bundle_and_grant_cards_go_to_the_human_lane() {
        assert_eq!(
            meta_of(&json_meta(
                json!({"kind": "askBundle", "askBundle": {"items": []}})
            )),
            Meta::Card { to_human: true }
        );
        assert_eq!(
            meta_of(&json_meta(json!({"kind": "askBundle"}))),
            Meta::Card { to_human: true }
        );
        for k in HUMAN_CARD_KEYS {
            let m = json_meta(json!({ k: {}, "ask": {"to": {"kind": "agent"}} }));
            assert_eq!(meta_of(&m), Meta::Card { to_human: true }, "{k}");
            assert_eq!(decide(agent(Kind::System, meta_of(&m))), Lane::Human, "{k}");
        }
        // 값이 null 이면 표지가 없는 것이다.
        assert_eq!(
            meta_of(&json_meta(json!({"permissionRequest": null}))),
            Meta::Plain
        );
    }

    /// 누를 것 있는 시스템 줄 목록 — 목록에 든 것만 채팅, 알림 줄은 로그.
    #[test]
    fn actionable_system_lines_are_one_list() {
        for k in ACTIONABLE_SYSTEM_KEYS {
            let m = json_meta(json!({ k: {"x": 1} }));
            assert!(actionable(&m), "{k}");
            let line = Input {
                actionable: actionable(&m),
                ..agent(Kind::System, meta_of(&m))
            };
            assert_eq!(decide(line), Lane::Human, "{k}");
        }
        for k in [
            "merge",
            "prWatch",
            "uiAction",
            "uiCheck",
            "accountId",
            "permissionUserDecisionX",
        ] {
            let m = json_meta(json!({ k: {"x": 1} }));
            assert!(!actionable(&m), "{k}");
            let line = Input {
                actionable: actionable(&m),
                ..agent(Kind::System, meta_of(&m))
            };
            assert_eq!(decide(line), Lane::Work, "{k}");
        }
        assert!(!actionable(&json_meta(json!({"skillSlug": null}))));
    }

    #[test]
    fn cause_reading() {
        let human = CauseRow {
            id: "h".into(),
            author_human: true,
            ..CauseRow::default()
        };
        assert!(human.woken_by_human());
        assert_eq!(human.origin(), Some("h"));
        let card = CauseRow {
            id: "c".into(),
            answered_by_human: true,
            origin_id: Some("h".into()),
            ..CauseRow::default()
        };
        assert!(card.woken_by_human());
        assert_eq!(card.origin(), Some("h"));
        // 위임 글·예약 줄·보고(에이전트 글)는 사람이 깨운 것이 아니다 — 원점만 잇는다.
        let agent_line = CauseRow {
            id: "w".into(),
            origin_id: Some("h".into()),
            ..CauseRow::default()
        };
        assert!(!agent_line.woken_by_human());
        assert_eq!(agent_line.origin(), Some("h"));
    }

    #[test]
    fn lane_origin_shape() {
        assert_eq!(lane_origin(None), None);
        assert_eq!(lane_origin(Some("h")), Some(json!({"messageId": "h"})));
    }

    #[test]
    fn helper_queries_read_what_they_say() {
        assert!(MENTIONS_HUMAN_SQL.contains("kind = 'human'"));
        assert!(is_uuid("00000000-0000-4000-8000-00000000000a"));
        assert!(!is_uuid("------------------------------------"));
        assert!(!is_uuid("00000000-0000-4000-8000-00000000000"));
        assert!(OPEN_DELEGATE_SQL.contains("i.closed_at is null"));
        assert!(OPEN_DELEGATE_SQL.contains("i.outcome is null"));
        assert!(OPEN_DELEGATE_SQL.contains("d.thread_root_id = $2::uuid"));
        assert!(OPEN_DELEGATE_SQL.contains("i.delegate_account_id = $1::uuid"));
        assert!(CAUSE_SQL.contains("b.kind = 'human'"));
        assert!(!CAUSE_SQL.contains("'lane'"));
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
        // 글 넣기는 칸을 INSERT 안에서 싣는다.
        let ins = v["post_insert"].as_str().unwrap();
        assert!(ins.contains(", lane, work_id)"), "{ins}");
        assert!(ins.contains("$10"), "{ins}");
    }

    #[test]
    fn quiet_query_names_only_humans_on_work_posts() {
        assert!(QUIET_SQL.contains("a.kind = 'human'"));
        assert!(QUIET_SQL.contains("m.lane = 'work'"));
        assert!(QUIET_SQL.contains("m.id = $2::uuid"));
    }

    #[test]
    fn boot_report_is_loud_when_the_grant_is_missing() {
        assert_eq!(boot_report(Some(&[])), (false, None));
        let missing = vec!["INSERT on message.lane".to_string()];
        let (blocked, line) = boot_report(Some(&missing));
        assert!(blocked);
        let line = line.unwrap();
        assert!(line.contains("BLOCKED"), "{line}");
        assert!(line.contains("message.lane"), "{line}");
        let (blocked, line) = boot_report(None);
        assert!(blocked);
        assert!(line.unwrap().contains("privilege check failed"));
    }

    #[test]
    fn metrics_series_exist_from_zero() {
        let mut out = String::new();
        render(&mut out);
        for s in [
            "\nharkroom_chat_lane_blocked ",
            "harkroom_chat_lane_stamps_total{lane=\"human\"} ",
            "harkroom_chat_lane_stamps_total{lane=\"work\"} ",
            "\nharkroom_chat_lane_fallbacks_total ",
            "\nharkroom_chat_lane_quieted_total ",
        ] {
            assert!(out.contains(s), "{s} missing in\n{out}");
        }
        assert!(!out.contains("lane=\"none\""));
        assert!(out.contains("# TYPE harkroom_chat_lane_blocked gauge"));
    }
}
