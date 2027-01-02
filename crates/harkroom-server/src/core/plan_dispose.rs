//! 단계 처분 판정(HD0′, 그림자)의 순수 함수 — 끝나지 않은 단계마다 「지금 무엇이 이 단계를 붙들고 있나」를 살아 있는 사실에서
//! 계산한다. 처분은 저장하지 않는다(적어 둔 값은 낡는다). I/O 가 없고 문서를 고치지 않는다. 부르는 곳은
//! `loops::plan_progress` 하나이고 수만 기록한다 — 이 판정으로 누구를 부르거나 계획을 고치지 않는다.
//!
//! 처분은 앞 줄이 이긴다:
//! - 끝([`Disposition::Done`]) — `state = done`.
//! - 움직임([`Disposition::Moving`]) — 그 단계가 적힌 열린 위임이 있다(누구에게 갔든). 또는 담당이 관리자가 아닌 에이전트이고
//!   이 스레드에 살아 있는 턴 임대가 있다.
//! - 기다림([`Disposition::Waiting`]) — 앞 단계(`dependsOn`)가 안 끝났다 · 단계에 단 카드가 열려 있다 · 단계에 단 PR 의 감시가
//!   열려 있다 · 다른 스레드에 이어진 그룹의 단계다(그쪽 계획이 판정한다).
//! - 보류([`Disposition::Held`]) — 보류 까닭(`hold`)이 있거나 `blocked` 이고 `blockedReason` 이 있다. 다시 볼 시각(`reviewAt`)이
//!   지났으면 근거가 죽는다. 시각이 없으면 보류를 적은 때(`heldAt`)부터 [`UNTIMED_HOLD_SEC`] 가 지나면 죽는다 — 적은 때를
//!   모르면 죽지 않는다([`Summary::held_untimed`] 로 센다).
//! - 미처분([`Disposition::Undisposed`]) — 위 어느 것도 없다. 꼴은 [`Shape`].
//!
//! 닫힌 계획(EC8 — 문서의 `closed` 칸이 객체, [`plan_closed`])은 끝나지 않은 단계가 모두 닫힘([`Disposition::Closed`])이다 —
//! 사람이 「끝」이라 한 일의 남은 단계를 관리자에게 다시 묻지 않는다. 위 어느 줄보다 앞이다(끝 다음).
//!
//! 근거로 **안 치는 것**: 단계가 안 적힌 위임 · 관리자의 턴과 예약 · `waiting` 선언 · 단계에 안 단 카드 · 그 담당의 다른 단계에
//! 걸린 신호.
//! 사람이 맡은 단계는 열린 카드가 달려 있어야 기다림이다(없으면 미처분 — 관리자가 카드를 세우거나 보류한다).
use super::plan_progress::{Card, dep_done, linked_group, step_assignee, step_cards, steps};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// 시각 없는 보류가 죽는 데 걸리는 초(7일).
pub const UNTIMED_HOLD_SEC: i64 = 7 * 24 * 3600;

/// 미처분의 꼴.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Shape {
    /// `pending` 이고 시작할 수 있는데(앞 단계 끝) 아무에게도 안 넘겼다.
    Startable,
    /// `active` 인데 열린 위임도 담당의 턴도 없다.
    Idle,
    /// 사람이 맡았는데 열린 카드가 달려 있지 않다.
    HumanNoCard,
    /// 담당이 없다.
    NoAssignee,
    /// `blocked` 인데 까닭도 열린 카드도 없다.
    BlockedNoReason,
    /// 보류·막힘의 다시 볼 시각이 지났다.
    ReviewDue,
}

impl Shape {
    /// 기록에 쓰는 이름.
    pub fn as_str(self) -> &'static str {
        match self {
            Shape::Startable => "startable",
            Shape::Idle => "idle",
            Shape::HumanNoCard => "human_no_card",
            Shape::NoAssignee => "no_assignee",
            Shape::BlockedNoReason => "blocked_no_reason",
            Shape::ReviewDue => "review_due",
        }
    }
}

/// 단계 하나의 처분.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Done,
    Moving,
    Waiting,
    /// `untimed` — 다시 볼 시각도, 보류를 적은 때도 없다.
    Held {
        untimed: bool,
    },
    Undisposed(Shape),
    /// 계획이 닫혔다(EC8) — 끝나지 않은 단계도 처분 대상에서 빠진다.
    Closed,
}

/// 계획이 닫혔나(EC8) — 문서의 `closed` 칸이 객체다(`{ sourceMessageId, by, closedBy, at }`). 다시 열면 칸이 없다.
pub fn plan_closed(doc: &Value) -> bool {
    doc.get("closed").is_some_and(Value::is_object)
}

/// 한 스레드의 살아 있는 사실 — 계정·카드 id 는 소문자.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// 카드 글 id → 상태.
    pub cards: HashMap<String, Card>,
    /// 에이전트 계정 id.
    pub agents: HashSet<String>,
    /// 열린 위임이 적힌 단계 id.
    pub step_open: HashSet<String>,
    /// 이 스레드에 살아 있는 턴 임대가 있는 계정.
    pub turns: HashSet<String>,
    /// 이 스레드에 열린 감시가 걸린 PR — (저장소 소문자, 번호).
    pub watched: HashSet<(String, i64)>,
    /// 지금(epoch 초).
    pub now: i64,
}

/// 문서의 ISO 시각 칸 → epoch 초. 없거나 읽을 수 없으면 `None`.
pub(super) fn epoch(v: &Value) -> Option<i64> {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.timestamp())
}

pub(super) fn filled(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty())
}

/// 단계에 단 PR — (저장소 소문자, 번호).
fn step_prs(step: &Value) -> impl Iterator<Item = (String, i64)> + '_ {
    step["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["kind"].as_str() == Some("pr"))
        .filter_map(|l| Some((l["repo"].as_str()?.to_lowercase(), l["number"].as_i64()?)))
}

/// 단계 하나에서 서버가 본 근거 — 화면의 「무엇이 없었나」가 읽는다. 판정([`dispose`])과 같은 사실에서 센다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepSignals {
    /// 이 단계가 적힌 열린 위임이 있다.
    pub delegation: bool,
    /// 담당의 살아 있는 턴이 이 스레드에 있다(담당이 관리자·사람이면 판정은 이것을 근거로 치지 않는다).
    pub turn: bool,
    /// 단계에 단 카드가 열려 있다.
    pub card: bool,
    /// 단계에 단 PR 의 감시가 열려 있다.
    pub watch: bool,
    /// 앞 단계가 안 끝났다.
    pub dep: bool,
}

/// 단계 하나의 근거를 센다.
pub fn step_signals(doc: &Value, step: &Value, f: &Facts) -> StepSignals {
    let id = step["id"].as_str().unwrap_or("");
    StepSignals {
        delegation: f.step_open.contains(id),
        turn: step_assignee(doc, step).is_some_and(|w| f.turns.contains(&w)),
        card: step_cards(step).any(|c| f.cards.get(&c) == Some(&Card::Open)),
        watch: step_prs(step).any(|p| f.watched.contains(&p)),
        dep: step["dependsOn"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|d| !d.as_str().is_some_and(|d| dep_done(doc, d))),
    }
}

/// 보류·막힘을 다시 볼 때(epoch 초) — `reviewAt`, 없으면 적은 때(`heldAt`) + [`UNTIMED_HOLD_SEC`]. 둘 다 없으면 `None`.
pub fn review_due_at(step: &Value) -> Option<i64> {
    match (epoch(&step["reviewAt"]), epoch(&step["heldAt"])) {
        (Some(at), _) => Some(at),
        (None, Some(since)) => Some(since.saturating_add(UNTIMED_HOLD_SEC)),
        (None, None) => None,
    }
}

/// 미처분 단계 하나 — 스냅숏([`super::plan_dispose_snapshot`])이 적는 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub id: String,
    pub shape: Shape,
    /// 판정한 때의 단계 상태 — 읽을 때 문서와 대조한다.
    pub state: String,
    pub signals: StepSignals,
    /// [`Shape::ReviewDue`] 일 때 지난 그 시각.
    pub review_at: Option<i64>,
}

/// 계획 한 장의 미처분 단계 — 문서 순서.
pub fn details(doc: &Value, f: &Facts) -> Vec<Detail> {
    let manager = doc["managerId"].as_str().map(str::to_lowercase);
    steps(doc)
        .iter()
        .filter_map(|s| {
            let id = s["id"].as_str()?;
            let Disposition::Undisposed(shape) = dispose_step(doc, s, manager.as_deref(), f) else {
                return None;
            };
            Some(Detail {
                id: id.to_string(),
                shape,
                state: s["state"].as_str().unwrap_or("").to_string(),
                signals: step_signals(doc, s, f),
                review_at: (shape == Shape::ReviewDue)
                    .then(|| review_due_at(s))
                    .flatten(),
            })
        })
        .collect()
}

/// 단계 하나를 판정한다. `manager` 는 계획의 관리자(소문자).
fn dispose_step(doc: &Value, step: &Value, manager: Option<&str>, f: &Facts) -> Disposition {
    let state = step["state"].as_str().unwrap_or("");
    if state == "done" {
        return Disposition::Done;
    }
    if plan_closed(doc) {
        return Disposition::Closed;
    }
    let id = step["id"].as_str().unwrap_or("");
    let who = step_assignee(doc, step);
    // 움직임.
    if f.step_open.contains(id) {
        return Disposition::Moving;
    }
    if let Some(w) = who.as_deref()
        && Some(w) != manager
        && f.agents.contains(w)
        && f.turns.contains(w)
    {
        return Disposition::Moving;
    }
    // 기다림.
    let waits_dep = step["dependsOn"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|d| !d.as_str().is_some_and(|d| dep_done(doc, d)));
    let open_card = step_cards(step).any(|c| f.cards.get(&c) == Some(&Card::Open));
    let watched = step_prs(step).any(|p| f.watched.contains(&p));
    if linked_group(doc, step) || waits_dep || open_card || watched {
        return Disposition::Waiting;
    }
    // 보류.
    let held = filled(&step["hold"]) || (state == "blocked" && filled(&step["blockedReason"]));
    if held {
        return match review_due_at(step) {
            Some(at) if f.now >= at => Disposition::Undisposed(Shape::ReviewDue),
            Some(_) => Disposition::Held { untimed: false },
            None => Disposition::Held { untimed: true },
        };
    }
    // 미처분.
    Disposition::Undisposed(match who.as_deref() {
        None => Shape::NoAssignee,
        Some(w) if !f.agents.contains(w) => Shape::HumanNoCard,
        Some(_) if state == "blocked" => Shape::BlockedNoReason,
        Some(_) if state == "active" => Shape::Idle,
        Some(_) => Shape::Startable,
    })
}

/// 계획 한 장의 처분 — (단계 id, 처분), 문서 순서. id 가 없는 단계는 빠진다.
pub fn dispose(doc: &Value, f: &Facts) -> Vec<(String, Disposition)> {
    let manager = doc["managerId"].as_str().map(str::to_lowercase);
    steps(doc)
        .iter()
        .filter_map(|s| {
            let id = s["id"].as_str()?;
            Some((id.to_string(), dispose_step(doc, s, manager.as_deref(), f)))
        })
        .collect()
}

/// 관리자를 다시 불렀을지(그림자) — 부르지 않는다면 그 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recall {
    /// 미처분이 없다.
    Nothing,
    /// 불렀을 것이다.
    Would,
    /// 관리자가 없거나 에이전트가 아니다 — 부르지 않고 수만 센다.
    NoAgentManager,
    /// 이 스레드에 열린 멈춤 카드가 있다 — 사람의 답을 기다리는 동안은 부르지 않는다.
    StallCard,
}

impl Recall {
    pub fn as_str(self) -> &'static str {
        match self {
            Recall::Nothing => "nothing",
            Recall::Would => "would",
            Recall::NoAgentManager => "no_agent_manager",
            Recall::StallCard => "stall_card",
        }
    }
}

/// 한 계획의 처분 요약.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub moving: usize,
    pub waiting: usize,
    pub held: usize,
    /// `held` 가운데 다시 볼 시각도 적은 때도 없는 것.
    pub held_untimed: usize,
    /// 닫힌 계획(EC8)의 끝나지 않은 단계 수.
    pub closed: usize,
    /// 미처분 단계 — (단계 id, 꼴), 문서 순서, `cap` 개까지.
    pub undisposed: Vec<(String, Shape)>,
    /// 미처분 전체 수(`cap` 과 무관).
    pub undisposed_total: usize,
}

impl Summary {
    /// 꼴별 미처분 수(전체가 아니라 실린 것 기준 — `cap` 을 넘으면 `undisposed_total` 과 다르다).
    pub fn shapes(&self) -> Vec<(&'static str, usize)> {
        let mut by: std::collections::BTreeMap<Shape, usize> = std::collections::BTreeMap::new();
        for (_, s) in &self.undisposed {
            *by.entry(*s).or_default() += 1;
        }
        by.into_iter().map(|(s, n)| (s.as_str(), n)).collect()
    }
}

/// 처분들을 요약한다. 미처분 목록은 `cap` 개까지만 싣는다.
pub fn summarize(all: &[(String, Disposition)], cap: usize) -> Summary {
    let mut out = Summary::default();
    for (id, d) in all {
        match d {
            Disposition::Done => {}
            Disposition::Closed => out.closed += 1,
            Disposition::Moving => out.moving += 1,
            Disposition::Waiting => out.waiting += 1,
            Disposition::Held { untimed } => {
                out.held += 1;
                out.held_untimed += usize::from(*untimed);
            }
            Disposition::Undisposed(shape) => {
                out.undisposed_total += 1;
                if out.undisposed.len() < cap {
                    out.undisposed.push((id.clone(), *shape));
                }
            }
        }
    }
    out
}

/// 미처분이 있을 때 관리자를 불렀을지. 열린 멈춤 카드가 미처분보다 앞이다(카드가 떠 있는 동안 다시 부르면 카드가 뜻을 잃는다).
pub fn recall(doc: &Value, f: &Facts, undisposed: usize, stall_card: bool) -> Recall {
    if undisposed == 0 {
        return Recall::Nothing;
    }
    let agent_manager = doc["managerId"]
        .as_str()
        .is_some_and(|m| f.agents.contains(&m.to_lowercase()));
    if !agent_manager {
        Recall::NoAgentManager
    } else if stall_card {
        Recall::StallCard
    } else {
        Recall::Would
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MGR: &str = "00000000-0000-4000-8000-0000000000a0";
    const BOT: &str = "00000000-0000-4000-8000-0000000000a1";
    const HUMAN: &str = "00000000-0000-4000-8000-0000000000b1";
    const CARD: &str = "00000000-0000-4000-8000-0000000000c1";

    fn facts() -> Facts {
        Facts {
            agents: [MGR, BOT].into_iter().map(str::to_string).collect(),
            now: 1_000_000,
            ..Facts::default()
        }
    }

    fn doc(steps: Value) -> Value {
        json!({ "goal": "x", "managerId": MGR, "groups": [], "steps": steps })
    }

    fn of(doc: &Value, f: &Facts, id: &str) -> Disposition {
        dispose(doc, f)
            .into_iter()
            .find(|(i, _)| i == id)
            .map(|(_, d)| d)
            .unwrap()
    }

    #[test]
    fn closed_plan_takes_open_steps_out_of_disposal() {
        let f = facts();
        let mut d = doc(json!([
            { "id": "s1", "title": "a", "state": "pending", "assigneeId": BOT },
            { "id": "s2", "title": "b", "state": "active", "assigneeId": BOT },
            { "id": "s3", "title": "c", "state": "done", "assigneeId": BOT },
            { "id": "s4", "title": "d", "state": "pending" }
        ]));
        assert_eq!(of(&d, &f, "s1"), Disposition::Undisposed(Shape::Startable));
        assert!(!plan_closed(&d));
        d["closed"] = json!({ "sourceMessageId": CARD, "by": HUMAN, "closedBy": MGR, "at": "2026-12-08T04:00:00.000Z" });
        assert!(plan_closed(&d));
        assert_eq!(of(&d, &f, "s1"), Disposition::Closed);
        assert_eq!(of(&d, &f, "s2"), Disposition::Closed);
        assert_eq!(of(&d, &f, "s3"), Disposition::Done);
        assert_eq!(of(&d, &f, "s4"), Disposition::Closed);
        assert!(details(&d, &f).is_empty());
        let sum = summarize(&dispose(&d, &f), 10);
        assert_eq!((sum.closed, sum.undisposed_total), (3, 0));
        assert_eq!(recall(&d, &f, sum.undisposed_total, false), Recall::Nothing);
        // 닫힘 칸이 객체가 아니면 닫힌 것이 아니다.
        d["closed"] = Value::Null;
        assert!(!plan_closed(&d));
        assert_eq!(of(&d, &f, "s4"), Disposition::Undisposed(Shape::NoAssignee));
    }

    #[test]
    fn shapes_of_undisposed() {
        let d = doc(json!([
            { "id": "s1", "title": "a", "state": "pending", "assigneeId": BOT },
            { "id": "s2", "title": "b", "state": "active", "assigneeId": BOT },
            { "id": "s3", "title": "c", "state": "pending", "assigneeId": HUMAN },
            { "id": "s4", "title": "d", "state": "pending" },
            { "id": "s5", "title": "e", "state": "blocked", "assigneeId": BOT },
            { "id": "s6", "title": "f", "state": "done", "assigneeId": BOT },
        ]));
        let f = facts();
        assert_eq!(of(&d, &f, "s1"), Disposition::Undisposed(Shape::Startable));
        assert_eq!(of(&d, &f, "s2"), Disposition::Undisposed(Shape::Idle));
        assert_eq!(
            of(&d, &f, "s3"),
            Disposition::Undisposed(Shape::HumanNoCard)
        );
        assert_eq!(of(&d, &f, "s4"), Disposition::Undisposed(Shape::NoAssignee));
        assert_eq!(
            of(&d, &f, "s5"),
            Disposition::Undisposed(Shape::BlockedNoReason)
        );
        assert_eq!(of(&d, &f, "s6"), Disposition::Done);
        let s = summarize(&dispose(&d, &f), 3);
        assert_eq!(s.undisposed_total, 5);
        assert_eq!(s.undisposed.len(), 3);
        assert_eq!(recall(&d, &f, s.undisposed_total, false), Recall::Would);
    }

    #[test]
    fn moving_needs_a_step_delegation_or_the_assignees_turn() {
        let d = doc(json!([
            { "id": "s1", "title": "a", "state": "active", "assigneeId": BOT },
            { "id": "s2", "title": "b", "state": "active", "assigneeId": MGR },
            { "id": "s3", "title": "c", "state": "active", "assigneeId": HUMAN },
        ]));
        // 단계가 적힌 열린 위임 — 누구에게 갔든 그 단계만.
        let mut f = facts();
        f.step_open.insert("s3".into());
        assert_eq!(of(&d, &f, "s3"), Disposition::Moving);
        assert_eq!(of(&d, &f, "s1"), Disposition::Undisposed(Shape::Idle));
        // 담당의 턴 — 관리자의 턴은 근거가 아니다.
        let mut f = facts();
        f.turns.insert(BOT.into());
        f.turns.insert(MGR.into());
        f.turns.insert(HUMAN.into());
        assert_eq!(of(&d, &f, "s1"), Disposition::Moving);
        assert_eq!(of(&d, &f, "s2"), Disposition::Undisposed(Shape::Idle));
        assert_eq!(
            of(&d, &f, "s3"),
            Disposition::Undisposed(Shape::HumanNoCard)
        );
    }

    #[test]
    fn waiting_on_deps_cards_and_watched_prs() {
        let d = doc(json!([
            { "id": "s1", "title": "a", "state": "active", "assigneeId": BOT },
            { "id": "s2", "title": "b", "state": "pending", "assigneeId": BOT, "dependsOn": ["s1"] },
            { "id": "s3", "title": "c", "state": "pending", "assigneeId": HUMAN,
              "links": [{ "kind": "card", "messageId": CARD }] },
            { "id": "s4", "title": "d", "state": "active", "assigneeId": BOT,
              "links": [{ "kind": "pr", "repo": "Acme/App", "number": 7 }] },
        ]));
        let mut f = facts();
        assert_eq!(of(&d, &f, "s2"), Disposition::Waiting);
        // 카드를 모르거나 닫혔으면 근거가 아니다.
        assert_eq!(
            of(&d, &f, "s3"),
            Disposition::Undisposed(Shape::HumanNoCard)
        );
        f.cards.insert(CARD.into(), Card::Answered);
        assert_eq!(
            of(&d, &f, "s3"),
            Disposition::Undisposed(Shape::HumanNoCard)
        );
        f.cards.insert(CARD.into(), Card::Open);
        assert_eq!(of(&d, &f, "s3"), Disposition::Waiting);
        // PR 은 감시가 열려 있을 때만(저장소 대소문자 무시, 번호까지 같아야).
        assert_eq!(of(&d, &f, "s4"), Disposition::Undisposed(Shape::Idle));
        f.watched.insert(("acme/app".into(), 8));
        assert_eq!(of(&d, &f, "s4"), Disposition::Undisposed(Shape::Idle));
        f.watched.insert(("acme/app".into(), 7));
        assert_eq!(of(&d, &f, "s4"), Disposition::Waiting);
    }

    #[test]
    fn hold_dies_when_its_review_time_passes() {
        let at = |secs: i64| {
            chrono::DateTime::from_timestamp(secs, 0)
                .unwrap()
                .to_rfc3339()
        };
        let now = 1_000_000;
        let d = doc(json!([
            { "id": "s1", "title": "a", "state": "pending", "assigneeId": BOT, "hold": "다음 주에" },
            { "id": "s2", "title": "b", "state": "blocked", "assigneeId": BOT, "blockedReason": "값 기다림",
              "reviewAt": at(now + 60) },
            { "id": "s3", "title": "c", "state": "blocked", "assigneeId": BOT, "blockedReason": "값 기다림",
              "reviewAt": at(now - 60) },
            { "id": "s4", "title": "d", "state": "pending", "assigneeId": BOT, "hold": "미룸",
              "heldAt": at(now - UNTIMED_HOLD_SEC + 60) },
            { "id": "s5", "title": "e", "state": "pending", "assigneeId": BOT, "hold": "미룸",
              "heldAt": at(now - UNTIMED_HOLD_SEC) },
            { "id": "s6", "title": "f", "state": "pending", "assigneeId": BOT, "hold": "  " },
            // 막힘 까닭은 `blocked` 일 때만 보류다.
            { "id": "s7", "title": "g", "state": "active", "assigneeId": BOT, "blockedReason": "옛 까닭" },
        ]));
        let f = facts();
        assert_eq!(of(&d, &f, "s1"), Disposition::Held { untimed: true });
        assert_eq!(of(&d, &f, "s2"), Disposition::Held { untimed: false });
        assert_eq!(of(&d, &f, "s3"), Disposition::Undisposed(Shape::ReviewDue));
        assert_eq!(of(&d, &f, "s4"), Disposition::Held { untimed: false });
        assert_eq!(of(&d, &f, "s5"), Disposition::Undisposed(Shape::ReviewDue));
        assert_eq!(of(&d, &f, "s6"), Disposition::Undisposed(Shape::Startable));
        assert_eq!(of(&d, &f, "s7"), Disposition::Undisposed(Shape::Idle));
        let s = summarize(&dispose(&d, &f), 20);
        assert_eq!((s.held, s.held_untimed), (3, 1));
        assert_eq!(
            s.shapes(),
            vec![("startable", 1), ("idle", 1), ("review_due", 2)]
        );
    }

    #[test]
    fn details_carry_shape_state_signals_and_review_time() {
        let d = doc(json!([
            { "id": "s1", "title": "a", "state": "active", "assigneeId": MGR },
            { "id": "s2", "title": "b", "state": "blocked", "assigneeId": MGR, "blockedReason": "x",
              "reviewAt": "1970-01-02T00:00:00Z" },
            { "id": "s3", "title": "c", "state": "active", "assigneeId": BOT },
            { "id": "s4", "title": "d", "state": "done", "assigneeId": BOT },
        ]));
        let mut f = facts();
        // 관리자의 턴은 근거로 안 치지만 본 사실로는 남는다. BOT 의 턴이 있으면 s3 은 움직임이라 빠진다.
        f.turns.insert(MGR.into());
        f.turns.insert(BOT.into());
        let got = details(&d, &f);
        assert_eq!(
            got.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            vec!["s1", "s2"]
        );
        assert_eq!(
            (got[0].shape, got[0].state.as_str()),
            (Shape::Idle, "active")
        );
        assert!(got[0].signals.turn && !got[0].signals.delegation && !got[0].signals.dep);
        assert_eq!(got[0].review_at, None);
        assert_eq!(got[1].shape, Shape::ReviewDue);
        assert_eq!(got[1].review_at, Some(86_400));
    }

    #[test]
    fn earlier_rows_win() {
        // 열린 위임이 있으면 보류 시각이 지났어도 움직임이고, 앞 단계가 안 끝났으면 보류보다 기다림이다.
        let d = doc(json!([
            { "id": "s1", "title": "a", "state": "blocked", "assigneeId": BOT, "blockedReason": "x",
              "reviewAt": "1970-01-02T00:00:00Z" },
            { "id": "s2", "title": "b", "state": "pending", "assigneeId": BOT, "hold": "x", "dependsOn": ["s1"],
              "reviewAt": "1970-01-02T00:00:00Z" },
        ]));
        let mut f = facts();
        assert_eq!(of(&d, &f, "s1"), Disposition::Undisposed(Shape::ReviewDue));
        assert_eq!(of(&d, &f, "s2"), Disposition::Waiting);
        f.step_open.insert("s1".into());
        assert_eq!(of(&d, &f, "s1"), Disposition::Moving);
    }

    #[test]
    fn linked_group_steps_wait_for_the_other_plan() {
        let d = json!({ "goal": "x", "managerId": MGR,
            "groups": [{ "id": "g1", "title": "g", "linkedRootId": CARD }],
            "steps": [{ "id": "s1", "title": "a", "state": "pending", "groupId": "g1" }] });
        assert_eq!(of(&d, &facts(), "s1"), Disposition::Waiting);
    }

    #[test]
    fn recall_steps_aside_for_a_stall_card_and_a_human_manager() {
        let d = doc(json!([]));
        let f = facts();
        assert_eq!(recall(&d, &f, 0, false), Recall::Nothing);
        assert_eq!(recall(&d, &f, 2, false), Recall::Would);
        assert_eq!(recall(&d, &f, 2, true), Recall::StallCard);
        let human = json!({ "goal": "x", "managerId": HUMAN, "steps": [] });
        assert_eq!(recall(&human, &f, 2, false), Recall::NoAgentManager);
        assert_eq!(recall(&human, &f, 2, true), Recall::NoAgentManager);
        let none = json!({ "goal": "x", "steps": [] });
        assert_eq!(recall(&none, &f, 2, false), Recall::NoAgentManager);
    }
}
