//! P1 부름의 보고처 — `agent.call` 의 의무 있는 부름(`expect: report|reply`)이 결과를 돌려줄 **다른 스레드**를 위임 행
//! (`team_delegation.report_to_channel_id`·`report_to_root_id`, 마이그레이션 231)과 위임 글 `meta.delegation.reportTo` 에 적는다.
//!
//! - **정하는 순서**: ① 부른 쪽의 `reportTo` 인자(검사는 `turn.wake` 와 같다 — 볼 수 있는 채널의 스레드 머리, 앵커와 같으면 싣지 않는다)
//!   → ② 인자가 없으면 [`decide`] 가 이 턴을 깨운 글(오퍼레이터가 확인한 원인) **한 단계만** 보고 정한다. 사슬을 거슬러 올라가지 않는다.
//! - **이 모듈은 적기만 한다.** 결말을 그 스레드로 보내거나 목적을 다시 부르는 일은 뒤 판(P3·P4)이 이 칸을 읽어 한다.
//! - 칸이 아직 없는 DB(마이그레이션 전)에서는 [`write_ready`] 가 거짓이다 — 자동 결정은 조용히 건너뛰고, 인자를 준 부름은 거절한다
//!   (적힌 줄 알고 기다리지 않게).
use serde_json::Value;
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 위임 행에 보고처를 적는 데 드는 권한(글 쓰기 풀). 칸이 없으면 확인이 실패하고 꺼진 채 남는다.
pub const REPORT_TO_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation.report_to_channel_id", "INSERT"),
    ("team_delegation.report_to_root_id", "INSERT"),
];

static WRITE_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`REPORT_TO_WRITE_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_write() {
    WRITE_READY.store(true, Ordering::Relaxed);
}

/// 보고처를 적을 수 있나.
pub fn write_ready() -> bool {
    WRITE_READY.load(Ordering::Relaxed)
}

/// 보고처까지 적는 위임 행 문장 — [`super::delegate_write::insert_row`] 가 보고처가 있을 때만 쓴다(없으면 옛 문장 그대로).
/// `$1`~`$9` 는 [`super::delegation_paths::INSERT_WITH_PATHS_SQL`] 과 같고 `$10` 보고처 채널, `$11` 보고처 스레드 머리.
pub const INSERT_WITH_REPORT_TO_SQL: &str = "insert into team_delegation \
       (message_id, team_id, lead_account_id, channel_id, thread_root_id, kind, plan_step_id, close_on, paths, \
        report_to_channel_id, report_to_root_id, deadline_at) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6, $7, $8, $9::text[], $10::uuid, $11::uuid, \
             now() + interval '1 day') \
     returning id::text";

/// 원인 글 한 줄 — 채널, 스레드 머리(머리면 자기), 작성자 종류, 작성자, 예약 줄이면 그 `meta.wake.reportTo`.
const CAUSE_SQL: &str = "select m.channel_id::text, coalesce(m.thread_root_id, m.id)::text, a.kind, m.author_id::text, \
            m.meta -> 'wake' -> 'reportTo' \
       from message m left join account a on a.id = m.author_id \
      where m.id = $1::uuid and m.deleted_at is null";

/// 물려받을 앞 부름 — 내가 넘긴 부름(`lead = 나`) 가운데 ⓐ 원인 글이 그 위임 글이거나(결말 inbox 는 위임 글을 가리킨다)
/// ⓑ 앵커 스레드에서 원인 글이 **닫은** 부름(`team_delegation_item.closed_by_message_id` — 글 종류는 가리지 않는다:
/// 보고·실패 글이든 `expect: reply` 를 닫은 답글이든 같다). 찾은 부름의 보고처는 비어 있어도 그대로 쓴다 — 비었으면
/// 「보고처 없음」이지 「모름」이 아니다. 서로 다른 보고처 줄을 모두 돌려주고 [`decide`] 가 하나로 모일 때만 쓴다 —
/// 한 글이 여러 부름을 닫았는데 보고처가 갈리면 임의로 하나를 고르지 않고 비운다. 원인 글과 이어진 부름이 없으면
/// 아무것도 물려받지 않는다(같은 담당에게 넘긴 다른 부름·가장 최근 부름으로 대신하지 않는다 — 그 부름은 이 결말과 상관없다).
const INHERIT_SQL: &str = "select distinct d.report_to_channel_id::text, d.report_to_root_id::text \
       from team_delegation d \
      where d.lead_account_id = $1::uuid \
        and (d.message_id = $2::uuid \
             or (d.thread_root_id = $3::uuid \
                 and exists (select 1 from team_delegation_item i \
                              where i.delegation_id = d.id and i.closed_by_message_id = $2::uuid)))";

/// [`CAUSE_SQL`] 한 줄 — 채널, 스레드 머리, 작성자 종류, 작성자, 예약 줄의 보고처.
type CauseRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<Value>,
);

/// 원인 글 한 줄을 판정에 쓰는 꼴로.
#[derive(Debug, Clone)]
pub(crate) struct Cause {
    pub(crate) channel_id: String,
    pub(crate) root_id: String,
    pub(crate) author_kind: Option<String>,
    pub(crate) author_id: Option<String>,
    pub(crate) wake_report_to: Option<(String, String)>,
}

/// [`decide`] 의 DB 없는 판정 한 단계. `Inherit` 는 앞 부름의 보고처를 DB 에서 읽어야 한다는 뜻이다.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// 이 보고처로.
    To(String, String),
    /// 내가 넘긴 일의 결말일 수 있다 — 앞 부름의 보고처를 물려받는다.
    Inherit,
    /// 보고처 없음(같은 스레드의 사람 글·내 글·모르는 원인).
    None,
}

/// 원인 한 단계만 보고 정한다. 앵커와 같은 스레드를 가리키면 언제나 없음이다.
pub(crate) fn step(c: &Cause, anchor_root: &str) -> Step {
    let other = |root: &str| !root.eq_ignore_ascii_case(anchor_root);
    // 예약 줄 — 그 예약이 약속한 보고처를 그대로 잇는다.
    if let Some((ch, rt)) = &c.wake_report_to {
        return if other(rt) {
            Step::To(ch.clone(), rt.clone())
        } else {
            Step::None
        };
    }
    let human = c.author_kind.as_deref() == Some("human");
    if human && other(&c.root_id) {
        return Step::To(c.channel_id.clone(), c.root_id.clone());
    }
    if human {
        return Step::None;
    }
    // 에이전트 글(담당의 보고)·내 위임 글(결말 inbox) — 앞 부름에서 물려받을 수 있다. 어느 부름인지는 [`INHERIT_SQL`] 이
    // 원인 글로 정한다(그 위임 글이거나 그 글이 닫은 부름).
    if c.author_id.is_some() {
        return Step::Inherit;
    }
    Step::None
}

/// 인자 없이 선 부름의 보고처를 정한다. `cause` 는 오퍼레이터가 확인한 이 턴의 원인 글(없으면 없음).
/// 칸이 없는 DB 에서는 읽지 않고 없음이다. 첫 값은 (채널, 스레드 머리) — 앵커 스레드와는 늘 다르다. 둘째 값은 앞 부름에서
/// 물려받는 길([`Step::Inherit`])로 정했는가 — W2 그림자([`super::delegation_shadow`])는 그 길만 찍힌 위임과 견준다
/// (예약 줄·사람 글이 정한 보고처는 위임 사슬이 아니다).
pub(crate) async fn decide_traced(
    conn: &mut PgConnection,
    me: &str,
    cause: Option<&str>,
    anchor_root: &str,
) -> Result<(Option<(String, String)>, bool), sqlx::Error> {
    if !write_ready() {
        return Ok((None, false));
    }
    let Some(cause) = cause.filter(|c| super::msg_read::is_uuid(c)) else {
        return Ok((None, false));
    };
    let row: Option<CauseRow> = sqlx::query_as(CAUSE_SQL)
        .bind(cause)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((channel_id, root_id, author_kind, author_id, wake)) = row else {
        return Ok((None, false));
    };
    let c = Cause {
        channel_id,
        root_id,
        author_kind,
        author_id,
        wake_report_to: wake.as_ref().and_then(super::turn_settle::report_to),
    };
    match step(&c, anchor_root) {
        Step::To(ch, rt) => Ok((Some((ch, rt)), false)),
        Step::None => Ok((None, false)),
        Step::Inherit => {
            let got: Vec<(Option<String>, Option<String>)> = sqlx::query_as(INHERIT_SQL)
                .bind(me)
                .bind(cause)
                .bind(anchor_root)
                .fetch_all(&mut *conn)
                .await?;
            Ok((
                only_one(got)
                    .and_then(|(ch, rt)| ch.zip(rt))
                    .filter(|(_, rt)| !rt.eq_ignore_ascii_case(anchor_root)),
                true,
            ))
        }
    }
}

/// 물려받을 값이 하나로 모일 때만 그 값 — 없거나 서로 다른 값이 둘 이상이면 없음(임의로 고르지 않는다).
/// [`super::call_parent`] 도 같은 판정을 쓴다.
pub(crate) fn only_one<T>(mut rows: Vec<T>) -> Option<T> {
    if rows.len() == 1 { rows.pop() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const ANCHOR: &str = "11111111-1111-4111-8111-111111111111";
    const TASK: &str = "22222222-2222-4222-8222-222222222222";
    const CH: &str = "33333333-3333-4333-8333-333333333333";

    fn cause(root: &str, kind: Option<&str>, author: Option<&str>) -> Cause {
        Cause {
            channel_id: CH.into(),
            root_id: root.into(),
            author_kind: kind.map(str::to_owned),
            author_id: author.map(str::to_owned),
            wake_report_to: None,
        }
    }

    #[test]
    fn human_in_other_thread_is_the_report_target() {
        let c = cause(TASK, Some("human"), Some(OTHER));
        assert_eq!(step(&c, ANCHOR), Step::To(CH.into(), TASK.into()));
    }

    #[test]
    fn human_in_same_thread_has_no_report_target() {
        let c = cause(ANCHOR, Some("human"), Some(OTHER));
        assert_eq!(step(&c, ANCHOR), Step::None);
        // 글자 대소문자만 다른 같은 스레드도 같다.
        let c = cause(&ANCHOR.to_uppercase(), Some("human"), Some(OTHER));
        assert_eq!(step(&c, ANCHOR), Step::None);
    }

    #[test]
    fn wake_line_passes_its_report_to() {
        let mut c = cause(ANCHOR, Some("agent"), Some(ME));
        c.wake_report_to = Some((CH.into(), TASK.into()));
        assert_eq!(step(&c, ANCHOR), Step::To(CH.into(), TASK.into()));
        // 예약의 보고처가 앵커 자신이면 없음.
        c.wake_report_to = Some((CH.into(), ANCHOR.into()));
        assert_eq!(step(&c, ANCHOR), Step::None);
    }

    #[test]
    fn agent_outcome_inherits() {
        // 담당의 보고 글·내 위임 글(결말 inbox) — 앞 부름에서 물려받는다.
        assert_eq!(
            step(&cause(ANCHOR, Some("agent"), Some(OTHER)), ANCHOR),
            Step::Inherit
        );
        assert_eq!(
            step(&cause(ANCHOR, Some("agent"), Some(ME)), ANCHOR),
            Step::Inherit
        );
        // 작성자를 모르는 원인은 없음.
        assert_eq!(step(&cause(ANCHOR, None, None), ANCHOR), Step::None);
    }

    #[test]
    fn insert_sql_binds_report_to_last() {
        assert!(
            INSERT_WITH_REPORT_TO_SQL
                .contains("report_to_channel_id, report_to_root_id, deadline_at)")
        );
        assert!(INSERT_WITH_REPORT_TO_SQL.contains("$10::uuid, $11::uuid"));
        assert!(INHERIT_SQL.contains("d.lead_account_id = $1::uuid"));
    }

    #[test]
    fn inherit_follows_the_delegation_the_cause_closed() {
        // ⓑ 는 담당이 아니라 원인 글이 닫은 부름으로 찾는다 · 빈 보고처를 걸러 다른 부름으로 넘어가지 않는다.
        assert!(INHERIT_SQL.contains("i.closed_by_message_id = $2::uuid"));
        assert!(!INHERIT_SQL.contains("delegate_account_id"));
        assert!(!INHERIT_SQL.contains("is not null"));
        assert!(!INHERIT_SQL.contains("$4"));
    }

    #[test]
    fn inherit_returns_every_distinct_target_without_picking_one() {
        // ⓐ·ⓑ 모두 원인 글 일치만 — 최신순 한 건으로 고르지 않고, 글 종류(보고·실패)로 가르지 않는다.
        assert!(INHERIT_SQL.starts_with("select distinct "));
        assert!(!INHERIT_SQL.contains("order by"));
        assert!(!INHERIT_SQL.contains("limit"));
        assert!(!INHERIT_SQL.contains("m.kind"));
        assert!(INHERIT_SQL.contains("d.message_id = $2::uuid"));
    }

    #[test]
    fn only_one_refuses_ambiguity() {
        assert_eq!(only_one::<i32>(vec![]), None);
        assert_eq!(only_one(vec![7]), Some(7));
        assert_eq!(only_one(vec![7, 8]), None);
    }
}
