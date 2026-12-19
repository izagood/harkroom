//! 위임 이어짐 W2 — W1 이 깨움 행·임대에 찍은 위임 id(`delegation_id`, 마이그레이션 253)를 **읽어** 지금의 추론과 나란히 견준다.
//! 이 판은 **그림자만** 한다: 다섯 자리(닫기·update·늦은 보고·보고처·부모)에서 찍힌 값으로 「골랐을 것」을 구해 지금 추론이 고른 것과
//! 다르면 측정 한 줄([`KIND_THREAD_SHADOW`])과 로그 한 줄을 남긴다. **동작은 지금 추론 그대로다** — 찍힌 값으로 고르는 `on` 은 그림자
//! 숫자를 본 뒤의 다음 판이다.
//!
//! - 찍힌 값 읽기([`READ_SQL`]): 이 글의 작성자(에이전트)와 이 턴을 깨운 글(원인)로 살아 있는 임대·깨움 행에 찍힌 위임 id 를 모은다.
//!   서로 다른 값이 **하나뿐일 때만** 쓴다 — 없으면 `null`(모름), 둘 이상이면 `many` 로 따로 센다(c2). 둘 다 지금 추론으로 돌아간다.
//! - 다시 대조(c1): 찍힌 위임을 믿기 전에 그 작성자가 그 위임의 **담당 또는 위임자**이고 위임이 **아직 열려 있는지**(작성자 몫의 항목이
//!   안 닫혔거나 보고됨) 다시 본다. 예약을 걸 때 확인했어도 뜨는 시점엔 결말이 났을 수 있다. 어긋나면 견주지 않고 `c1_role`·`c1_closed`
//!   로 센다. 늦은 보고 자리만은 닫힌 위임이 정상이라 `c1_closed` 를 보지 않는다(역할은 본다).
//! - 자리마다 「골랐을 것」:
//!   - 닫기·update: 작성자가 담당이면 그 위임, 위임자면(결말로 깬 턴) 그 위임의 부모. 지금 추론이 고른 위임 목록이 정확히 그것 하나면 같다.
//!   - 늦은 보고: 찍힌 위임의 위임자 — 지금 추론이 고른 위임의 위임자와 견준다(대체된 위임의 보고는 같은 위임자에게 승계되므로 위임자로 본다).
//!   - 보고처: 작성자가 위임자면 그 위임의 보고처(앵커 스레드면 없음), 아니면 없음. 예약 줄·사람 글이 정한 보고처는 견주지 않는다.
//!   - 부모: 작성자가 담당이면 그 위임(받은 턴), 위임자면 그 위임의 부모(결말 턴) — 앵커 스레드의 위임일 때만.
//! - 스위치 `HARKROOM_DELEGATION_THREAD`(등록부 [`super::switches::DELEGATION_THREAD`]): `shadow`·`on` 일 때만 읽는다. 없거나 다른
//!   값이면 꺼짐(아무것도 읽지 않는다). 기동 때 [`READ_PRIVILEGES`] 가 다 있어야 켠다([`enable`]). 읽기는 세이브포인트 안에서 돌아
//!   실패가 글 쓰기 트랜잭션으로 번지지 않는다.
//! - `on` 은 **update 자리만** 찍힌 값을 쓴다([`pick_update`]) — 나머지 네 자리는 `on` 에서도 그림자다. 찍힌 값이 이 턴의 의무 하나를
//!   줄 때만 그 의무에만 「대기 중 update」를 표시하고, 아래 가운데 하나라도 걸리면 지금 추론 그대로 돈다(돌아간 까닭 낱말):
//!   찍힌 값 없음·여럿·원인 없음·c1 실패(`null`·`many`·`no_cause`·`c1_*`) · 찍힌 위임의 위임자가 작성자(`own_piece`·`lead_turn` —
//!   자기 조각만 표시하면 스윕이 건너뛰어 윗 위임자가 소식을 못 받는다) · 결과 글인데 글의 단계가 찍힌 의무의 단계와 다름(`step`) ·
//!   좁힌 표시가 0줄(`zero_rows` — 같은 tx 에서 옛 문장을 그대로 실행). 그래서 `on` 이 표시한 집합은 옛 집합의 부분집합이고,
//!   옛 집합이 비지 않으면 `on` 도 비지 않는다.
//! - 로그·측정에는 자리·판정 낱말·수와 위임 id 만 남긴다(본문·보고처 값은 남기지 않는다). update 자리는 옛 추론이 고른 수(`old`)·
//!   찍힌 값이 고른 수(`on`)·돌아간 까닭(`back`)·글 종류(`post`)를, 모든 자리는 원인 글 종류(`cause`)를 같이 적는다.
use serde_json::json;
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 그림자 견줌 한 건 — `ref_id` 는 찍힌 위임 id(있을 때), `detail.point`·`detail.verdict`.
pub const KIND_THREAD_SHADOW: &str = "delegation.thread_shadow";

/// 읽는 데 드는 권한(글 쓰기 풀). 칸이 없으면(253 전) 확인이 실패하고 꺼진 채 남는다.
pub const READ_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.delegation_id", "SELECT"),
    ("secret_turn_lease.delegation_id", "SELECT"),
    ("team_delegation.parent_delegation_id", "SELECT"),
    ("team_delegation.report_to_root_id", "SELECT"),
    ("team_delegation.plan_step_id", "SELECT"),
    ("team_delegation_item.outcome", "SELECT"),
    ("team_delegation_item.update_pending_message_id", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`READ_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    /// update 자리만 찍힌 값을 쓴다. 나머지 자리는 그림자와 같다.
    On,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Shadow => "shadow",
            Mode::On => "on",
        }
    }
}

/// 스위치 글자 — `shadow`·`on` 만 뜻이 있다(앞뒤 공백·대소문자 무시).
pub fn parse_mode(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Mode::Shadow,
        Some("on") => Mode::On,
        _ => Mode::Off,
    }
}

/// 그 작성자의 글에 유효한 값과, 그 값이 시험 범위 줄에서 왔는가 — 권한이 확인되지 않았으면 꺼짐.
/// `agent` 는 서버가 아는 글 작성자다(스위치 표 → env → 기본값, [`super::switches::read_traced`]).
pub fn mode_for(agent: &str) -> (Mode, bool) {
    if !READY.load(Ordering::Relaxed) {
        return (Mode::Off, false);
    }
    let r = super::switches::read_traced(&super::switches::DELEGATION_THREAD, Some(agent));
    (parse_mode(Some(r.value)), r.trial)
}

/// 그 작성자의 글에서 읽어도 되나 — 스위치가 `shadow`·`on` 이고 권한이 확인됐을 때.
pub fn active_for(agent: &str) -> bool {
    mode_for(agent).0 != Mode::Off
}

/// (작성자 `$1`, 원인 글 `$2`)의 살아 있는 임대·깨움 행에 찍힌 위임 — 서로 다른 값의 수와, 하나뿐이면 그 위임의 칸들과 c1 대조.
/// 칸: 수, 위임 id, 위임자, 스레드 머리, 보고처 채널, 보고처 스레드, 부모, 작성자가 위임자인가, 담당인가, 작성자 몫이 열려 있나, 걸린 단계.
pub const READ_SQL: &str = "with s as ( \
            select l.delegation_id as id from secret_turn_lease l \
             where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid \
               and l.delegation_id is not null and l.ended_at is null \
            union \
            select w.delegation_id from wake w \
             where w.account_id = $1::uuid and w.message_id = $2::uuid and w.delegation_id is not null), \
        one as (select count(distinct s.id) as n, min(s.id::text) as id from s) \
     select one.n, d.id::text, d.lead_account_id::text, d.thread_root_id::text, \
            d.report_to_channel_id::text, d.report_to_root_id::text, d.parent_delegation_id::text, \
            coalesce(d.lead_account_id = $1::uuid, false), \
            exists (select 1 from team_delegation_item i \
                     where i.delegation_id = d.id and i.delegate_account_id = $1::uuid), \
            exists (select 1 from team_delegation_item i \
                     where i.delegation_id = d.id and (i.outcome is null or i.outcome = 'reported') \
                       and (d.lead_account_id = $1::uuid or i.delegate_account_id = $1::uuid)), \
            d.plan_step_id \
       from one left join team_delegation d on one.n = 1 and d.id::text = one.id";

type Row = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    bool,
    bool,
    Option<String>,
);

/// 찍힌 위임 한 줄.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub lead: String,
    pub root: String,
    pub report_to: Option<(String, String)>,
    pub parent: Option<String>,
    pub is_lead: bool,
    pub is_delegate: bool,
    pub open: bool,
    /// 그 위임이 걸린 계획 단계.
    pub step: Option<String>,
}

/// 읽은 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stamp {
    /// 원인 글이 없다(러너가 올린 실패 등).
    NoCause,
    /// 찍힌 값이 없다(c2 — 모름).
    Null,
    /// 서로 다른 값이 둘 이상(모름).
    Many,
    Known(Thread),
}

/// 다섯 자리.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    Close,
    Update,
    Late,
    ReportTo,
    Parent,
}

impl Point {
    pub fn name(self) -> &'static str {
        match self {
            Point::Close => "close",
            Point::Update => "update",
            Point::Late => "late_report",
            Point::ReportTo => "report_to",
            Point::Parent => "parent",
        }
    }
}

/// 지금 추론이 고른 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inferred {
    /// 닫기·update — 고른 위임 id 들.
    Duties(Vec<String>),
    /// 늦은 보고 — 고른 위임의 위임자.
    Lead(Option<String>),
    /// 보고처 — (채널, 스레드 머리).
    ReportTo(Option<(String, String)>),
    /// 부모 위임.
    Parent(Option<String>),
}

/// 판정 낱말.
pub type Verdict = &'static str;

/// c1 — 찍힌 위임을 믿어도 되나. 늦은 보고는 닫힌 위임이 정상이라 열림을 보지 않는다.
pub fn c1(t: &Thread, point: Point) -> Result<(), Verdict> {
    if !t.is_lead && !t.is_delegate {
        return Err("c1_role");
    }
    if point != Point::Late && !t.open {
        return Err("c1_closed");
    }
    Ok(())
}

/// 작성자가 이 턴에 지고 있는 의무 — 담당이면 그 위임, 위임자면(결말로 깬 턴) 그 위임의 부모.
fn duty_of(t: &Thread) -> Option<String> {
    if t.is_delegate {
        Some(t.id.clone())
    } else if t.is_lead {
        t.parent.clone()
    } else {
        None
    }
}

/// 찍힌 값으로 「골랐을 것」 — `anchor` 는 이 글의 스레드 머리.
pub fn expected(t: &Thread, point: Point, anchor: &str) -> Inferred {
    let same = |a: &str| a.eq_ignore_ascii_case(anchor);
    match point {
        Point::Close | Point::Update => Inferred::Duties(duty_of(t).into_iter().collect()),
        Point::Late => Inferred::Lead(Some(t.lead.clone())),
        Point::ReportTo => Inferred::ReportTo(if t.is_lead {
            t.report_to.clone().filter(|(_, rt)| !same(rt))
        } else {
            None
        }),
        Point::Parent => Inferred::Parent(if !same(&t.root) {
            None
        } else if t.is_delegate {
            Some(t.id.clone())
        } else {
            t.parent.clone()
        }),
    }
}

/// 같은가 — 위임 id 는 대소문자를 가리지 않고, 목록은 순서를 가리지 않는다.
pub fn same(a: &Inferred, b: &Inferred) -> bool {
    let low = |s: &String| s.to_ascii_lowercase();
    match (a, b) {
        (Inferred::Duties(x), Inferred::Duties(y)) => {
            let mut x: Vec<String> = x.iter().map(low).collect();
            let mut y: Vec<String> = y.iter().map(low).collect();
            x.sort();
            x.dedup();
            y.sort();
            y.dedup();
            x == y
        }
        (Inferred::Lead(x), Inferred::Lead(y)) | (Inferred::Parent(x), Inferred::Parent(y)) => {
            x.as_ref().map(low) == y.as_ref().map(low)
        }
        (Inferred::ReportTo(x), Inferred::ReportTo(y)) => {
            x.as_ref().map(|(c, r)| (low(c), low(r))) == y.as_ref().map(|(c, r)| (low(c), low(r)))
        }
        _ => false,
    }
}

/// 한 자리의 판정 — DB 없이.
pub fn judge(stamp: &Stamp, point: Point, anchor: &str, inferred: &Inferred) -> Verdict {
    match stamp {
        Stamp::NoCause => "no_cause",
        Stamp::Null => "null",
        Stamp::Many => "many",
        Stamp::Known(t) => match c1(t, point) {
            Err(v) => v,
            Ok(()) if same(&expected(t, point, anchor), inferred) => "same",
            Ok(()) => "differ",
        },
    }
}

/// 찍힌 값을 읽는다 — 세이브포인트 안에서. 실패는 `None`(로그 한 줄).
pub async fn read(conn: &mut PgConnection, agent: &str, cause: Option<&str>) -> Option<Stamp> {
    use sqlx::Connection;
    let Some(cause) = cause.filter(|c| super::msg_read::is_uuid(c)) else {
        return Some(Stamp::NoCause);
    };
    let mut sp = conn.begin().await.ok()?;
    let got: Result<Row, sqlx::Error> = sqlx::query_as(READ_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_one(&mut *sp)
        .await;
    let row = match got {
        Ok(r) => {
            let _ = sp.commit().await;
            r
        }
        Err(e) => {
            eprintln!(
                "delegation shadow: read skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
            return None;
        }
    };
    let (n, id, lead, root, rc, rr, parent, is_lead, is_delegate, open, step) = row;
    Some(match (n, id, lead, root) {
        (0, ..) => Stamp::Null,
        (1, Some(id), Some(lead), Some(root)) => Stamp::Known(Thread {
            id,
            lead,
            root,
            report_to: rc.zip(rr),
            parent,
            is_lead,
            is_delegate,
            open,
            step,
        }),
        (1, ..) => Stamp::Null,
        _ => Stamp::Many,
    })
}

/// 위임 `id` 의 위임자 — 늦은 보고 자리가 지금 추론이 고른 위임을 위임자로 바꿀 때. 세이브포인트 안에서, 실패는 `None`.
/// 부르는 쪽이 [`active_for`] 를 먼저 본다.
pub async fn lead_of(conn: &mut PgConnection, id: &str) -> Option<String> {
    use sqlx::Connection;
    let mut sp = conn.begin().await.ok()?;
    let got: Result<Option<String>, sqlx::Error> = sqlx::query_scalar(
        "select lead_account_id::text from team_delegation where id::text = lower($1::text)",
    )
    .bind(id)
    .fetch_optional(&mut *sp)
    .await;
    match got {
        Ok(v) => {
            let _ = sp.commit().await;
            v
        }
        Err(_) => {
            let _ = sp.rollback().await;
            None
        }
    }
}

/// 한 자리를 견주고 측정 한 줄을 남긴다. 꺼져 있으면 아무것도 읽지 않는다. 동작에는 쓰지 않는다 — 판정만 돌려준다(시험용).
#[allow(clippy::too_many_arguments)]
pub async fn observe(
    conn: &mut PgConnection,
    point: Point,
    agent: &str,
    cause: Option<&str>,
    channel: &str,
    anchor: &str,
    inferred: Inferred,
) -> Option<Verdict> {
    let (mode, trial) = mode_for(agent);
    if mode == Mode::Off {
        return None;
    }
    let stamp = read(conn, agent, cause).await?;
    let verdict = judge(&stamp, point, anchor, &inferred);
    let cause_word = cause_kind(conn, cause).await;
    let ref_id = match &stamp {
        Stamp::Known(t) => Some(t.id.clone()),
        _ => None,
    };
    if verdict == "differ" {
        eprintln!(
            "delegation shadow: {} differ (delegation {})",
            point.name(),
            ref_id.as_deref().unwrap_or("-")
        );
    }
    super::measure::record(super::measure::Event {
        kind: KIND_THREAD_SHADOW,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(anchor.to_owned()),
        ref_id,
        value: None,
        detail: Some(with_trial(
            json!({ "point": point.name(), "verdict": verdict, "mode": mode.name(), "cause": cause_word }),
            trial,
        )),
    });
    Some(verdict)
}

/// 시험 범위 값이 적용된 줄이면 표지([`super::switch_trial::TRIAL_MARK`])를 붙인다 — 시험 판정은 그 표지가 있는 줄만 센다.
fn with_trial(mut detail: serde_json::Value, trial: bool) -> serde_json::Value {
    if let (true, Some(d)) = (trial, detail.as_object_mut()) {
        d.insert(super::switch_trial::TRIAL_MARK.to_owned(), json!(true));
    }
    detail
}

/// 원인 글 종류 낱말(순수) — 글의 `meta.kind` 가 짧은 소문자 낱말이면 그것, 아니면 작성자 종류(`human`·`agent`), 그 밖은 `other`.
pub fn cause_word(author_kind: Option<&str>, meta_kind: Option<&str>) -> String {
    let word = |w: &&str| {
        !w.is_empty() && w.len() <= 24 && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    };
    match (meta_kind.filter(word), author_kind) {
        (Some(k), _) => k.to_owned(),
        (None, Some(k @ ("human" | "agent"))) => k.to_owned(),
        _ => "other".to_owned(),
    }
}

/// [`cause_kind`] — `$1` 원인 글.
pub const CAUSE_KIND_SQL: &str = "select a.kind::text, m.meta->>'kind' from message m \
       join account a on a.id = m.author_id where m.id = $1::uuid";

/// [`CAUSE_KIND_SQL`] 한 줄 — (작성자 종류, `meta.kind`).
type CauseRow = (Option<String>, Option<String>);

/// 원인 글 종류 — 원인이 없으면 `none`, 못 읽으면 `unknown`. 세이브포인트 안에서 돈다. 본문은 읽지 않는다.
pub async fn cause_kind(conn: &mut PgConnection, cause: Option<&str>) -> String {
    use sqlx::Connection;
    let Some(cause) = cause.filter(|c| super::msg_read::is_uuid(c)) else {
        return "none".to_owned();
    };
    let Ok(mut sp) = conn.begin().await else {
        return "unknown".to_owned();
    };
    let got: Result<Option<CauseRow>, sqlx::Error> = sqlx::query_as(CAUSE_KIND_SQL)
        .bind(cause)
        .fetch_optional(&mut *sp)
        .await;
    match got {
        Ok(row) => {
            let _ = sp.commit().await;
            match row {
                Some((a, m)) => cause_word(a.as_deref(), m.as_deref()),
                None => "gone".to_owned(),
            }
        }
        Err(_) => {
            let _ = sp.rollback().await;
            "unknown".to_owned()
        }
    }
}

/// `on` 의 update 자리 — 찍힌 값이 이 턴의 의무 하나를 주면 그 위임 id, 아니면 옛 추론으로 돌아가는 까닭(순수).
/// `result` 는 결과 글(`message.report`·`fail`)인가, `step` 은 그 글이 가리킨 계획 단계다.
pub fn pick_update(
    stamp: &Stamp,
    author: &str,
    result: bool,
    step: Option<&str>,
) -> Result<String, Verdict> {
    let t = match stamp {
        Stamp::NoCause => return Err("no_cause"),
        Stamp::Null => return Err("null"),
        Stamp::Many => return Err("many"),
        Stamp::Known(t) => t,
    };
    c1(t, Point::Update)?;
    // 위임자 = 작성자: 자기 조각이면 스윕이 그 줄을 건너뛰고, 결말로 깬 위임자 턴이면 의무는 부모라 여기서 위임자를 알 수 없다.
    if t.lead.eq_ignore_ascii_case(author) {
        return Err(if t.is_delegate {
            "own_piece"
        } else {
            "lead_turn"
        });
    }
    let Some(duty) = duty_of(t) else {
        return Err("empty");
    };
    if result && step.is_some() && t.step.as_deref() != step {
        return Err("step");
    }
    Ok(duty)
}

/// update 자리의 읽은 값과 고르기.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlan {
    pub mode: Mode,
    pub trial: bool,
    pub stamp: Stamp,
    /// 찍힌 값이 준 의무 하나, 또는 돌아가는 까닭.
    pub pick: Result<String, Verdict>,
}

impl UpdatePlan {
    /// `on` 이고 찍힌 값이 의무 하나를 줬을 때 그 위임 id — 좁힌 표시를 먼저 해 볼 것.
    pub fn narrow_to(&self) -> Option<&str> {
        match (self.mode, &self.pick) {
            (Mode::On, Ok(d)) => Some(d.as_str()),
            _ => None,
        }
    }
}

/// update 자리에서 찍힌 값을 읽어 고른다 — 꺼져 있거나 읽기가 실패하면 `None`(옛 추론 그대로, 측정도 없음).
pub async fn plan_update(
    conn: &mut PgConnection,
    agent: &str,
    cause: Option<&str>,
    result: bool,
    step: Option<&str>,
) -> Option<UpdatePlan> {
    let (mode, trial) = mode_for(agent);
    if mode == Mode::Off {
        return None;
    }
    let stamp = read(conn, agent, cause).await?;
    let pick = pick_update(&stamp, agent, result, step);
    Some(UpdatePlan {
        mode,
        trial,
        stamp,
        pick,
    })
}

/// 닫기를 찍힌 위임 id 로 고른 한 건 — `ref_id` 는 찍힌 위임 id(있을 때), `detail.path`([`close_path`])·`detail.old`(옛 고르기가
/// 닫았을 의무 수)·돌아갔으면 `detail.back`(까닭 낱말).
pub const KIND_CLOSE_BY_ID: &str = "delegation.close_by_id";

/// 닫기 자리에서 찍힌 값을 쓰는가와, 그 값이 시험 범위 줄에서 왔는가(스위치 [`super::switches::DELEGATION_CLOSE_BY_ID`]).
/// 읽기 권한([`READ_PRIVILEGES`])이 확인되지 않았으면 꺼짐이다.
pub fn close_by_id_for(agent: &str) -> (bool, bool) {
    if !READY.load(Ordering::Relaxed) {
        return (false, false);
    }
    let r = super::switches::read_traced(&super::switches::DELEGATION_CLOSE_BY_ID, Some(agent));
    (r.value == "on", r.trial)
}

/// 닫기 자리 — 찍힌 값이 작성자가 담당인 **열린 의무 하나**를 주면 그 위임 id, 아니면 옛 고르기로 돌아가는 까닭(순수).
/// `open` 은 이 자리에서 닫을 수 있는 열린 의무들(결과 글이면 그 스레드의 열린 의무, 첫 답글이면 닫는 조건이 `reply` 인 것),
/// `step` 은 결과 글이 가리킨 계획 단계다. 찍힌 위임의 위임자가 작성자면(자기 조각·결말로 깬 턴) 옛 고르기가 조각 규칙을 그대로 본다.
/// 찍힌 의무가 `open` 밖이면(`other_duty` — 그 턴이 받은 의무가 이 자리에서 닫는 종류가 아니다) 옛 고르기 그대로다.
pub fn pick_close(
    stamp: &Stamp,
    author: &str,
    open: &[String],
    step: Option<&str>,
) -> Result<String, Verdict> {
    let t = match stamp {
        Stamp::NoCause => return Err("no_cause"),
        Stamp::Null => return Err("null"),
        Stamp::Many => return Err("many"),
        Stamp::Known(t) => t,
    };
    c1(t, Point::Close)?;
    if t.lead.eq_ignore_ascii_case(author) {
        return Err(if t.is_delegate {
            "own_piece"
        } else {
            "lead_turn"
        });
    }
    if !t.is_delegate {
        return Err("c1_role");
    }
    if step.is_some() && t.step.as_deref() != step {
        return Err("step");
    }
    if !open.iter().any(|o| o.eq_ignore_ascii_case(&t.id)) {
        return Err("other_duty");
    }
    Ok(t.id.clone())
}

/// 측정 줄의 `detail.path` — 자리(`reply` 첫 답글 · `close` 결과 글)와 골랐는가(`one`)·돌아갔는가(`back`).
pub fn close_path(reply: bool, picked: bool) -> &'static str {
    match (reply, picked) {
        (true, true) => "reply_one",
        (true, false) => "reply_back",
        (false, true) => "close_one",
        (false, false) => "close_back",
    }
}

/// 닫기 자리에서 찍힌 값을 읽어 고른다 — 찍힌 의무 하나를 주면 `Some(그 위임 id)`(부르는 쪽은 그것만 닫는다), 꺼져 있거나 읽기가
/// 실패했거나 돌아가면 `None`(옛 고르기 그대로). 켜져 있을 때는 고르든 돌아가든 측정 한 줄을 남긴다. `old` 는 옛 고르기가 닫았을 수다.
#[allow(clippy::too_many_arguments)]
pub async fn plan_close(
    conn: &mut PgConnection,
    agent: &str,
    cause: Option<&str>,
    channel: &str,
    anchor: &str,
    reply: bool,
    open: &[String],
    step: Option<&str>,
    old: usize,
) -> Option<String> {
    let (on, trial) = close_by_id_for(agent);
    if !on {
        return None;
    }
    let stamp = read(conn, agent, cause).await?;
    let pick = pick_close(&stamp, agent, open, step);
    let ref_id = match &stamp {
        Stamp::Known(t) => Some(t.id.clone()),
        _ => None,
    };
    let mut detail = json!({ "path": close_path(reply, pick.is_ok()), "old": old });
    if let (Err(v), Some(d)) = (&pick, detail.as_object_mut()) {
        d.insert("back".to_owned(), json!(v));
    }
    super::measure::record(super::measure::Event {
        kind: KIND_CLOSE_BY_ID,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(anchor.to_owned()),
        ref_id,
        value: None,
        detail: Some(with_trial(detail, trial)),
    });
    pick.ok()
}

/// 좁힌 표시 — 옛 「대기 중 update」 문장 뒤에 붙인다(`$4` 찍힌 의무). 옛 조건에 AND 로만 더하므로 표시되는 줄은 옛 집합 안이다.
pub const NARROW_SUFFIX: &str = " and i.delegation_id = $4::uuid";

/// 옛 추론이 update 로 표시하는 위임들 — `$1` 담당, `$2` 스레드 머리. 조건은 옛 문장(`delegation_v2_update_pending`)과 같다.
pub const OLD_SET_SQL: &str = "select distinct i.delegation_id::text from team_delegation_item i \
       join team_delegation d on d.id = i.delegation_id \
      where d.thread_root_id = $2::uuid and i.delegate_account_id = $1::uuid \
        and (i.outcome is null or i.outcome = 'reported')";

/// update 자리의 수(순수) — (옛 추론이 고른 수, 찍힌 값이 고른 수, 돌아간 까닭). 찍힌 의무가 옛 집합에 없으면 `zero_rows` 다.
pub fn update_counts(
    pick: &Result<String, Verdict>,
    old: &[String],
) -> (usize, usize, Option<Verdict>) {
    let back = match pick {
        Err(v) => Some(*v),
        Ok(d) if !old.iter().any(|o| o.eq_ignore_ascii_case(d)) => Some("zero_rows"),
        Ok(_) => None,
    };
    let on = if back.is_none() { 1 } else { old.len() };
    (old.len(), on, back)
}

/// update 자리의 측정 한 줄 — 표시가 한 줄이라도 됐을 때 부른다. `narrowed` 는 좁힌 표시가 실제로 쓰였는가다.
/// 옛 집합을 세이브포인트 안에서 읽고(실패하면 적지 않는다) 판정을 돌려준다(시험용).
#[allow(clippy::too_many_arguments)]
pub async fn record_update(
    conn: &mut PgConnection,
    plan: &UpdatePlan,
    agent: &str,
    cause: Option<&str>,
    channel: &str,
    anchor: &str,
    narrowed: bool,
    result: bool,
) -> Option<Verdict> {
    use sqlx::Connection;
    let mut sp = conn.begin().await.ok()?;
    let got: Result<Vec<String>, sqlx::Error> = sqlx::query_scalar(OLD_SET_SQL)
        .bind(agent)
        .bind(anchor)
        .fetch_all(&mut *sp)
        .await;
    let old = match got {
        Ok(v) => {
            let _ = sp.commit().await;
            v
        }
        Err(_) => {
            let _ = sp.rollback().await;
            return None;
        }
    };
    let verdict = judge(
        &plan.stamp,
        Point::Update,
        anchor,
        &Inferred::Duties(old.clone()),
    );
    let (old_n, on_n, back) = update_counts(&plan.pick, &old);
    let act = match (plan.mode, narrowed) {
        (Mode::On, true) => "narrowed",
        (Mode::On, false) => "back",
        _ => "shadow",
    };
    let ref_id = match &plan.stamp {
        Stamp::Known(t) => Some(t.id.clone()),
        _ => None,
    };
    if verdict == "differ" {
        eprintln!(
            "delegation shadow: update differ (delegation {})",
            ref_id.as_deref().unwrap_or("-")
        );
    }
    let cause_word = cause_kind(conn, cause).await;
    super::measure::record(super::measure::Event {
        kind: KIND_THREAD_SHADOW,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(anchor.to_owned()),
        ref_id,
        value: None,
        detail: Some(with_trial(
            json!({
                "point": Point::Update.name(),
                "verdict": verdict,
                "mode": plan.mode.name(),
                "cause": cause_word,
                "old": old_n,
                "on": on_n,
                "back": back,
                "act": act,
                "post": if result { "result" } else { "progress" },
            }),
            plan.trial,
        )),
    });
    Some(verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANCHOR: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";

    fn t(is_lead: bool, is_delegate: bool, open: bool) -> Thread {
        Thread {
            id: "d1".into(),
            lead: "lead".into(),
            root: ANCHOR.into(),
            report_to: Some(("ch".into(), OTHER.into())),
            parent: Some("p1".into()),
            is_lead,
            is_delegate,
            open,
            step: Some("s1".into()),
        }
    }

    #[test]
    fn mode_reads_shadow_and_on() {
        assert_eq!(parse_mode(Some(" Shadow ")), Mode::Shadow);
        assert_eq!(parse_mode(Some("ON")), Mode::On);
        assert_eq!(parse_mode(Some("1")), Mode::Off);
        assert_eq!(parse_mode(None), Mode::Off);
    }

    /// `on` 의 update 자리 — 찍힌 값이 담당의 의무 하나를 줄 때만 고르고, 나머지는 까닭과 함께 옛 추론으로 돌아간다.
    #[test]
    fn update_pick_falls_back_unless_one_delegate_duty() {
        let pick = |s: &Stamp, result, step| pick_update(s, "worker", result, step);
        assert_eq!(pick(&Stamp::Null, false, None), Err("null"));
        assert_eq!(pick(&Stamp::Many, false, None), Err("many"));
        assert_eq!(pick(&Stamp::NoCause, false, None), Err("no_cause"));
        let k = |t| Stamp::Known(t);
        assert_eq!(pick(&k(t(false, false, true)), false, None), Err("c1_role"));
        assert_eq!(
            pick(&k(t(false, true, false)), false, None),
            Err("c1_closed")
        );
        assert_eq!(pick(&k(t(false, true, true)), false, None), Ok("d1".into()));
        // ① 자기 조각·결말로 깬 위임자 턴 — 위임자가 작성자다.
        let own = |is_delegate| Thread {
            lead: "WORKER".into(),
            ..t(true, is_delegate, true)
        };
        assert_eq!(pick(&k(own(true)), false, None), Err("own_piece"));
        assert_eq!(pick(&k(own(false)), false, None), Err("lead_turn"));
        // ③ 결과 글의 단계 어긋남 — 진행 글은 단계를 보지 않는다.
        let d = k(t(false, true, true));
        assert_eq!(pick(&d, true, Some("s2")), Err("step"));
        assert_eq!(pick(&d, true, Some("s1")), Ok("d1".into()));
        assert_eq!(pick(&d, true, None), Ok("d1".into()));
        assert_eq!(pick(&d, false, Some("s2")), Ok("d1".into()));
        let no_step = k(Thread {
            step: None,
            ..t(false, true, true)
        });
        assert_eq!(pick(&no_step, true, Some("s2")), Err("step"));
    }

    /// 불변식 — 찍힌 값이 고른 수 ≤ 옛 추론이 고른 수, 옛 것이 비지 않으면 0 이 아니다.
    #[test]
    fn update_counts_never_exceed_the_old_set() {
        let old = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let picks: [Result<String, Verdict>; 3] = [Ok("D1".into()), Ok("zz".into()), Err("null")];
        for o in [old(&["d1"]), old(&["d1", "d2", "d3"]), old(&["d2"])] {
            for p in &picks {
                let (old_n, on_n, _) = update_counts(p, &o);
                assert!(on_n <= old_n && on_n >= 1, "{p:?} {o:?}");
            }
        }
        assert_eq!(
            update_counts(&Ok("d1".into()), &old(&["d1", "d2"])),
            (2, 1, None)
        );
        assert_eq!(
            update_counts(&Ok("zz".into()), &old(&["d1", "d2"])),
            (2, 2, Some("zero_rows"))
        );
        assert_eq!(
            update_counts(&Err("own_piece"), &old(&["d1"])),
            (1, 1, Some("own_piece"))
        );
    }

    #[test]
    fn narrowing_only_adds_a_condition_to_the_old_statement() {
        assert!(NARROW_SUFFIX.trim_start().starts_with("and "));
        assert!(OLD_SET_SQL.contains("i.outcome is null or i.outcome = 'reported'"));
        assert!(OLD_SET_SQL.contains("d.thread_root_id = $2::uuid"));
        assert!(OLD_SET_SQL.contains("i.delegate_account_id = $1::uuid"));
    }

    #[test]
    fn cause_word_is_a_short_lowercase_word() {
        assert_eq!(cause_word(Some("agent"), Some("delegation")), "delegation");
        assert_eq!(cause_word(Some("human"), None), "human");
        assert_eq!(cause_word(Some("agent"), Some("Not A Word")), "agent");
        assert_eq!(cause_word(Some("weird"), Some("")), "other");
        assert_eq!(cause_word(None, Some(&"x".repeat(25))), "other");
    }

    #[test]
    fn c1_needs_role_and_open_except_late() {
        assert_eq!(c1(&t(false, false, true), Point::Close), Err("c1_role"));
        assert_eq!(c1(&t(false, true, false), Point::Close), Err("c1_closed"));
        assert_eq!(c1(&t(false, true, false), Point::Late), Ok(()));
        assert_eq!(c1(&t(false, false, false), Point::Late), Err("c1_role"));
        assert_eq!(c1(&t(true, false, true), Point::Parent), Ok(()));
    }

    #[test]
    fn unknown_stamps_are_counted_apart() {
        let i = Inferred::Duties(vec!["d1".into()]);
        assert_eq!(judge(&Stamp::Null, Point::Close, ANCHOR, &i), "null");
        assert_eq!(judge(&Stamp::Many, Point::Close, ANCHOR, &i), "many");
        assert_eq!(judge(&Stamp::NoCause, Point::Close, ANCHOR, &i), "no_cause");
    }

    #[test]
    fn close_and_update_expect_the_duty() {
        let s = Stamp::Known(t(false, true, true));
        let one = Inferred::Duties(vec!["D1".into()]);
        assert_eq!(judge(&s, Point::Close, ANCHOR, &one), "same");
        let two = Inferred::Duties(vec!["d1".into(), "d2".into()]);
        assert_eq!(judge(&s, Point::Update, ANCHOR, &two), "differ");
        // 결말로 깬 위임자 턴 — 자기가 진 의무는 부모다.
        let s = Stamp::Known(t(true, false, true));
        assert_eq!(
            judge(
                &s,
                Point::Close,
                ANCHOR,
                &Inferred::Duties(vec!["p1".into()])
            ),
            "same"
        );
    }

    #[test]
    fn report_to_only_for_the_delegator_and_not_the_anchor() {
        let lead = Stamp::Known(t(true, false, true));
        let rt = Inferred::ReportTo(Some(("ch".into(), OTHER.into())));
        assert_eq!(judge(&lead, Point::ReportTo, ANCHOR, &rt), "same");
        assert_eq!(
            judge(&lead, Point::ReportTo, OTHER, &Inferred::ReportTo(None)),
            "same"
        );
        let dele = Stamp::Known(t(false, true, true));
        assert_eq!(judge(&dele, Point::ReportTo, ANCHOR, &rt), "differ");
    }

    #[test]
    fn parent_is_the_taken_delegation_or_its_parent_in_the_anchor() {
        let dele = Stamp::Known(t(false, true, true));
        assert_eq!(
            judge(
                &dele,
                Point::Parent,
                ANCHOR,
                &Inferred::Parent(Some("d1".into()))
            ),
            "same"
        );
        assert_eq!(
            judge(&dele, Point::Parent, OTHER, &Inferred::Parent(None)),
            "same"
        );
        let lead = Stamp::Known(t(true, false, true));
        assert_eq!(
            judge(
                &lead,
                Point::Parent,
                ANCHOR,
                &Inferred::Parent(Some("p1".into()))
            ),
            "same"
        );
    }

    #[test]
    fn late_compares_the_delegator() {
        let s = Stamp::Known(t(false, true, false));
        assert_eq!(
            judge(
                &s,
                Point::Late,
                ANCHOR,
                &Inferred::Lead(Some("LEAD".into()))
            ),
            "same"
        );
        assert_eq!(
            judge(&s, Point::Late, ANCHOR, &Inferred::Lead(Some("x".into()))),
            "differ"
        );
    }

    #[test]
    fn read_sql_checks_role_and_openness_and_counts_distinct() {
        assert!(READ_SQL.contains("count(distinct s.id)"));
        assert!(READ_SQL.contains("one.n = 1"));
        assert!(READ_SQL.contains("l.ended_at is null"));
        assert!(READ_SQL.contains("i.outcome is null or i.outcome = 'reported'"));
        assert!(READ_SQL.contains("i.delegate_account_id = $1::uuid"));
    }
}
