//! 신호 E 나머지 — 사람이 멈춘 턴이 넘긴 일의 **담당 턴까지** 멈춤을 전한다.
//!
//! 지금까지: 사람이 턴을 멈추면 그 에이전트가 그 스레드에서 넘긴 미결 위임은 DB 에서 닫히지만([`super::turn_settle`] ②),
//! 그 위임으로 돌던 담당의 턴은 신호를 못 받아 끝까지 돈다. 이 모듈은 그 사이를 메운다.
//!
//! - 스위치 `HARKROOM_CANCEL_DOWN=on`(기본 꺼짐, 등록부 [`super::switches::CANCEL_DOWN`]). 꺼져 있으면 읽는 것도 보내는 것도 없다.
//!   스위치의 주체는 **사람이 멈춘 그 에이전트**다(릴레이 세션의 에이전트 — 서버가 아는 값).
//! - 차례: ① 정리 **전에** 그 에이전트가 그 스레드에서 넘긴 미결 위임 id 를 읽어 둔다([`led_open`]) ② 정리가 끝난 뒤
//!   그 가운데 **실제로 닫힌**(`notified_at` 이 찍히고 의무가 `canceled`) 위임의 작업 행만 고른다([`TARGETS_SQL`]) —
//!   정리가 롤백됐으면 아무도 끊지 않는다 ③ 담당의 도는 세션 가운데 **세션의 작업 id 가 그 작업 행**인 것만 멈춤 신호를 보낸다
//!   ([`pick`]). 작업을 밝히지 않은 세션은 끊지 않고 세기만 한다 — 같은 담당이 그 스레드·다른 스레드에서 돌리는 다른 일은 산다.
//! - 아래로: 닫힌 위임의 담당이 **그 위임을 하다가** 넘긴 일(`parent_delegation_id` 가 그 위임)만 닫고 같은 차례를 되풀이한다
//!   ([`MAX_DEPTH`] 까지) — 담당의 턴이 지금 돌고 있지 않아도 내려간다(손자 턴은 돌고 있을 수 있다). 부모를 모르는 부름
//!   (칸이 빈 것)은 닫지도 끊지도 않는다 — 좁은 쪽으로 떨어진다.
//! - 담당의 예약은 **작업 id 가 그 작업 행과 정확히 같은 것만** 닫는다. 작업 없는(`''`) 예약과 다른 작업의 예약은 산다.
//! - 던지지 않는다. 읽기·쓰기가 실패하면 그 자리에서 멈추고 종류만 로그에 남긴다 — 사람의 멈춤 답은 바뀌지 않는다.
use super::relay::{CancelOutcome, RelayHub, Session};
use super::wake_preempt::{Preempted, announce};
use serde_json::{Value, json};
use sqlx::PgPool;

/// 측정 종류 — 아래로 전한 멈춤 한 건. `account_id` 는 사람이 멈춘 에이전트, `ref_id` 는 닫힌 위임 id,
/// `detail.outcome` 은 [`Outcome::code`], `detail.depth` 는 몇 단 아래인가(1 = 바로 아래).
pub const KIND_CANCEL_DOWN: &str = "turn.cancel_down";
/// 따라 내려가는 깊이 상한.
pub const MAX_DEPTH: usize = 4;
/// 한 번에 보는 위임·작업 행 상한.
pub const MAX_ROWS: i64 = 200;

/// 이 모듈이 쓰는 권한(쓰기 역할) — 닫는 쓰기는 [`super::turn_settle::SETTLE_CANCEL_PRIVILEGES`] 에 이미 있다.
pub const CANCEL_DOWN_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("work", "SELECT"),
];

/// 그 에이전트가 그 스레드에서 넘긴 미결 위임(정리 ②가 닫을 것과 같은 조건 — 잠그지 않고 읽는다).
pub const LED_OPEN_SQL: &str = "select id::text from team_delegation \
      where lead_account_id = $1::uuid and thread_root_id = $2::uuid and notified_at is null \
      order by created_at limit $3";

/// 닫힌 위임의 작업 행 — (작업 id, 담당, 위임 id, 작업의 스레드). 위임이 실제로 닫혔고 그 담당의 의무가 `canceled` 일 때만 나온다.
pub const TARGETS_SQL: &str = "select w.id::text, w.assignee_account_id::text, d.id::text, w.thread_root_id::text \
       from team_delegation d \
       join team_delegation_item i on i.delegation_id = d.id and i.outcome = 'canceled' \
       join work w on w.delegation_id = d.id and w.assignee_account_id = i.delegate_account_id \
      where d.id = any($1::uuid[]) and d.notified_at is not null \
      order by d.created_at, w.id limit $2";

/// 끊긴 담당이 그 위임을 하다가 넘긴 미결 위임 — 부모 칸으로만 잇는다.
pub const CHILDREN_SQL: &str = "select id::text from team_delegation \
      where parent_delegation_id = $1::uuid and lead_account_id = $2::uuid and notified_at is null \
      order by created_at limit $3 for update";

/// 작업 행 한 줄 — (작업 id, 담당, 위임 id, 작업의 스레드).
pub type Target = (String, String, String, String);

/// 세션 하나의 판정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// 그 위임의 작업으로 도는 턴 — 멈춤 신호를 보낸다(위임 id).
    Cut(String),
    /// 작업을 밝히지 않은 세션 — 끊지 않고 센다.
    NoWork,
    /// 다른 일로 도는 세션 — 건드리지 않는다.
    Other,
}

/// 세션(에이전트, 작업 id)을 닫힌 위임의 작업 행에 견준다(순수). 담당과 작업 id 가 **둘 다** 맞아야 끊는다.
pub fn pick(agent: &str, work: &str, targets: &[Target]) -> Pick {
    if !targets.iter().any(|t| t.1 == agent) {
        return Pick::Other;
    }
    if !super::channels::is_uuid(work) {
        return Pick::NoWork;
    }
    match targets
        .iter()
        .find(|t| t.1 == agent && t.0.eq_ignore_ascii_case(work))
    {
        Some(t) => Pick::Cut(t.2.clone()),
        None => Pick::Other,
    }
}

/// 측정 줄의 갈래.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 멈춤 신호를 러너에 넘겼다.
    Sent,
    /// 누르는 사이 스스로 끝났다.
    Gone,
    /// 러너가 없거나 너무 옛 판이라 못 넘겼다.
    NotSent,
    /// 작업을 밝히지 않은 세션이라 끊지 않았다.
    NoWork,
}

impl Outcome {
    pub fn code(self) -> &'static str {
        match self {
            Outcome::Sent => "sent",
            Outcome::Gone => "gone",
            Outcome::NotSent => "not_sent",
            Outcome::NoWork => "no_work",
        }
    }

    pub fn of(o: &CancelOutcome) -> Self {
        match o {
            CancelOutcome::Ok => Outcome::Sent,
            CancelOutcome::NotFound => Outcome::Gone,
            CancelOutcome::NoRunner | CancelOutcome::RunnerOutdated => Outcome::NotSent,
        }
    }
}

/// 그 에이전트에게 켜져 있는가와, 값이 시험 범위 줄에서 왔는가. `agent` 는 릴레이 세션의 에이전트(서버가 아는 값)만 준다.
pub fn on_for(agent: &str) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::CANCEL_DOWN, Some(agent));
    (r.value == "on", r.trial)
}

/// 측정 줄(순수). 글 본문·핸들은 싣지 않는다.
pub fn event(
    root_agent: &str,
    thread_root: &str,
    delegation: &str,
    outcome: Outcome,
    depth: usize,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({ "outcome": outcome.code(), "depth": depth });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = Value::Bool(true);
    }
    super::measure::Event {
        kind: KIND_CANCEL_DOWN,
        account_id: Some(root_agent.to_owned()),
        thread_root_id: Some(thread_root.to_owned()),
        ref_id: Some(delegation.to_owned()),
        value: Some(1),
        detail: Some(detail),
        ..Default::default()
    }
}

/// 정리 **전에** 부른다 — 켜져 있으면 그 에이전트가 그 스레드에서 넘긴 미결 위임 id. 꺼져 있으면 읽지 않고 빈 목록이다.
pub async fn led_open(write: &PgPool, agent: &str, thread_root: &str) -> Vec<String> {
    if !on_for(agent).0 {
        return Vec::new();
    }
    sqlx::query_scalar(LED_OPEN_SQL)
        .bind(agent)
        .bind(thread_root)
        .bind(MAX_ROWS)
        .fetch_all(write)
        .await
        .unwrap_or_else(|e| {
            log_err("read", &e);
            Vec::new()
        })
}

fn log_err(what: &str, e: &sqlx::Error) {
    // 값·id 를 남기지 않는다 — 종류만.
    eprintln!(
        "front: cancel-down {what} failed ({})",
        e.as_database_error().map_or("io", |_| "db")
    );
}

fn field(s: &Session, k: &str) -> String {
    s.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

/// 닫힌 위임의 작업 행 하나 아래를 닫는다(한 트랜잭션) — 담당이 그 위임을 하다가 넘긴 미결 위임과, 담당이 그 작업으로 건 예약.
/// 닫은 위임 id.
pub async fn close_below(write: &PgPool, t: &Target) -> Result<Vec<String>, sqlx::Error> {
    let (work, lead, delegation, thread) = (&t.0, &t.1, &t.2, &t.3);
    let mut tx = write.begin().await?;
    let ids: Vec<String> = sqlx::query_scalar(CHILDREN_SQL)
        .bind(delegation)
        .bind(lead)
        .bind(MAX_ROWS)
        .fetch_all(&mut *tx)
        .await?;
    let mut out = Preempted::default();
    for d in &ids {
        super::turn_settle::close_led(&mut tx, d, &mut out).await?;
    }
    super::turn_settle::close_work_wakes(&mut tx, thread, lead, work, &mut out).await?;
    announce(&mut tx, &out).await?;
    tx.commit().await?;
    Ok(ids)
}

/// 정리 **뒤에** 부른다. `led` 는 [`led_open`] 이 준 목록, `agent` 는 사람이 멈춘 에이전트, `by_handle` 은 멈춘 사람이다.
/// 보낸 멈춤 신호 수를 돌려준다(시험용).
pub async fn run(
    hub: &RelayHub,
    write: &PgPool,
    by_handle: &str,
    agent: &str,
    thread_root: &str,
    led: Vec<String>,
) -> usize {
    let (on, trial) = on_for(agent);
    if !on || led.is_empty() {
        return 0;
    }
    let mut frontier = led;
    let mut sent = 0;
    for depth in 1..=MAX_DEPTH {
        if frontier.is_empty() {
            break;
        }
        let targets: Vec<Target> = match sqlx::query_as(TARGETS_SQL)
            .bind(&frontier)
            .bind(MAX_ROWS)
            .fetch_all(write)
            .await
        {
            Ok(t) => t,
            Err(e) => {
                log_err("read", &e);
                break;
            }
        };
        if targets.is_empty() {
            break;
        }
        let mut agents: Vec<String> = targets.iter().map(|t| t.1.clone()).collect();
        agents.sort();
        agents.dedup();
        // 담당의 턴이 돌든 안 돌든 작업 행마다 아래를 닫는다 — 손자 턴은 돌고 있을 수 있다.
        let mut next = Vec::new();
        for t in &targets {
            match close_below(write, t).await {
                Ok(ids) => next.extend(ids),
                Err(e) => log_err("close", &e),
            }
        }
        for s in hub.list_sessions(Some(&agents)) {
            let (sid, who, work) = (
                field(&s, "sessionId"),
                field(&s, "agentAccountId"),
                field(&s, "workId"),
            );
            let note = |d: &str, o: Outcome| {
                super::measure::record(event(agent, thread_root, d, o, depth, trial));
            };
            match pick(&who, &work, &targets) {
                Pick::Other => {}
                Pick::NoWork => {
                    // 어느 위임인지 모른다 — 그 담당의 첫 줄을 근거로 적는다.
                    if let Some(t) = targets.iter().find(|t| t.1 == who) {
                        note(&t.2, Outcome::NoWork);
                    }
                }
                Pick::Cut(d) => {
                    let o = Outcome::of(&hub.cancel_session(&sid, by_handle));
                    note(&d, o);
                    if o == Outcome::Sent {
                        sent += 1;
                    }
                }
            }
        }
        frontier = next;
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    const W1: &str = "00000000-0000-4000-8000-000000000101";
    const W2: &str = "00000000-0000-4000-8000-000000000102";
    const D1: &str = "00000000-0000-4000-8000-000000000201";

    fn targets() -> Vec<Target> {
        vec![(W1.into(), A.into(), D1.into(), B.into())]
    }

    #[test]
    fn only_the_session_running_that_work_is_cut() {
        assert_eq!(pick(A, W1, &targets()), Pick::Cut(D1.into()));
        assert_eq!(
            pick(A, &W1.to_ascii_uppercase(), &targets()),
            Pick::Cut(D1.into())
        );
        // 같은 담당이 다른 일로 도는 턴(다른 스레드·다른 사람이 건 위임).
        assert_eq!(pick(A, W2, &targets()), Pick::Other);
        // 작업은 같아도 담당이 다르면 아니다.
        assert_eq!(pick(B, W1, &targets()), Pick::Other);
    }

    #[test]
    fn a_session_without_a_work_id_is_counted_not_cut() {
        assert_eq!(pick(A, "", &targets()), Pick::NoWork);
        assert_eq!(pick(A, "not-a-uuid", &targets()), Pick::NoWork);
        // 닫힌 위임의 담당이 아니면 세지도 않는다.
        assert_eq!(pick(B, "", &targets()), Pick::Other);
        assert_eq!(pick(A, W1, &[]), Pick::Other);
    }

    #[test]
    fn outcomes_map_from_the_hub_answer() {
        assert_eq!(Outcome::of(&CancelOutcome::Ok), Outcome::Sent);
        assert_eq!(Outcome::of(&CancelOutcome::NotFound), Outcome::Gone);
        assert_eq!(Outcome::of(&CancelOutcome::NoRunner), Outcome::NotSent);
        assert_eq!(
            Outcome::of(&CancelOutcome::RunnerOutdated),
            Outcome::NotSent
        );
        assert_eq!(Outcome::Sent.code(), "sent");
        assert_eq!(Outcome::NoWork.code(), "no_work");
    }

    #[test]
    fn the_event_carries_ids_only_and_the_trial_mark_when_scoped() {
        let e = event(A, B, D1, Outcome::Sent, 2, true);
        assert_eq!(e.kind, KIND_CANCEL_DOWN);
        assert_eq!(e.account_id.as_deref(), Some(A));
        assert_eq!(e.ref_id.as_deref(), Some(D1));
        let d = e.detail.unwrap();
        assert_eq!(d["outcome"], "sent");
        assert_eq!(d["depth"], 2);
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
        let d = event(A, B, D1, Outcome::NoWork, 1, false).detail.unwrap();
        assert!(d.get(crate::core::switch_trial::TRIAL_MARK).is_none());
    }

    #[test]
    fn the_reads_stay_narrow() {
        // 실제로 닫힌 위임의, 그 담당의 작업 행만.
        assert!(TARGETS_SQL.contains("d.notified_at is not null"));
        assert!(TARGETS_SQL.contains("i.outcome = 'canceled'"));
        assert!(TARGETS_SQL.contains("w.assignee_account_id = i.delegate_account_id"));
        // 아래로는 부모 칸과 넘긴 이가 둘 다 맞는 미결 위임만.
        assert!(CHILDREN_SQL.contains("parent_delegation_id = $1::uuid"));
        assert!(CHILDREN_SQL.contains("lead_account_id = $2::uuid"));
        assert!(CHILDREN_SQL.contains("notified_at is null"));
        assert!(LED_OPEN_SQL.contains("thread_root_id = $2::uuid"));
        for q in [LED_OPEN_SQL, TARGETS_SQL, CHILDREN_SQL] {
            assert!(q.contains("limit"));
        }
        const { assert!(MAX_DEPTH >= 1 && MAX_DEPTH <= 8) };
    }
}
