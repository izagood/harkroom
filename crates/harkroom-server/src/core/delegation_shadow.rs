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
//! - 스위치 `HARKROOM_DELEGATION_THREAD`: `shadow` 일 때만 읽는다. 없거나 다른 값이면 꺼짐(아무것도 읽지 않는다). 기동 때
//!   [`READ_PRIVILEGES`] 가 다 있어야 켠다([`enable`]). 읽기는 세이브포인트 안에서 돌아 실패가 글 쓰기 트랜잭션으로 번지지 않는다.
//! - 로그·측정에는 자리·판정 낱말과 위임 id 만 남긴다(본문·보고처 값은 남기지 않는다).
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
}

/// 스위치 글자 — `shadow` 만 뜻이 있다(앞뒤 공백·대소문자 무시). `on` 은 아직 없다(꺼짐으로 읽는다).
pub fn parse_mode(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Mode::Shadow,
        _ => Mode::Off,
    }
}

/// 지금 읽어도 되나 — 스위치가 `shadow` 이고 권한이 확인됐을 때.
pub fn active() -> bool {
    READY.load(Ordering::Relaxed)
        && parse_mode(crate::env_once::DELEGATION_THREAD.as_deref()) == Mode::Shadow
}

/// (작성자 `$1`, 원인 글 `$2`)의 살아 있는 임대·깨움 행에 찍힌 위임 — 서로 다른 값의 수와, 하나뿐이면 그 위임의 칸들과 c1 대조.
/// 칸: 수, 위임 id, 위임자, 스레드 머리, 보고처 채널, 보고처 스레드, 부모, 작성자가 위임자인가, 담당인가, 작성자 몫이 열려 있나.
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
                       and (d.lead_account_id = $1::uuid or i.delegate_account_id = $1::uuid)) \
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
    let (n, id, lead, root, rc, rr, parent, is_lead, is_delegate, open) = row;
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
        }),
        (1, ..) => Stamp::Null,
        _ => Stamp::Many,
    })
}

/// 위임 `id` 의 위임자 — 늦은 보고 자리가 지금 추론이 고른 위임을 위임자로 바꿀 때. 세이브포인트 안에서, 실패는 `None`.
pub async fn lead_of(conn: &mut PgConnection, id: &str) -> Option<String> {
    use sqlx::Connection;
    if !active() {
        return None;
    }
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

/// 글 `message` 가 update 로 표시된, 작성자 `agent` 가 담당인 위임 id 들 — update 자리의 「지금 추론이 고른 것」.
pub async fn marked_updates(
    conn: &mut PgConnection,
    agent: &str,
    message: &str,
) -> Option<Vec<String>> {
    use sqlx::Connection;
    let mut sp = conn.begin().await.ok()?;
    let got: Result<Vec<String>, sqlx::Error> = sqlx::query_scalar(MARKED_SQL)
        .bind(agent)
        .bind(message)
        .fetch_all(&mut *sp)
        .await;
    match got {
        Ok(v) => {
            let _ = sp.commit().await;
            Some(v)
        }
        Err(_) => {
            let _ = sp.rollback().await;
            None
        }
    }
}

/// [`marked_updates`] — `$1` 담당, `$2` 글.
pub const MARKED_SQL: &str = "select distinct delegation_id::text from team_delegation_item \
      where delegate_account_id = $1::uuid and update_pending_message_id = $2::uuid";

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
    if !active() {
        return None;
    }
    let stamp = read(conn, agent, cause).await?;
    let verdict = judge(&stamp, point, anchor, &inferred);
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
        detail: Some(json!({ "point": point.name(), "verdict": verdict })),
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
        }
    }

    #[test]
    fn mode_is_shadow_only() {
        assert_eq!(parse_mode(Some(" Shadow ")), Mode::Shadow);
        assert_eq!(parse_mode(Some("on")), Mode::Off);
        assert_eq!(parse_mode(None), Mode::Off);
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
