//! 멈춘 일 찾기(마이그레이션 344) — 스위치 `HARKROOM_STALLED_WORK`(기본 꺼짐). **적기만** 한다. 깨움·카드·화면·작업 정리는 이 기록을 읽지 않는다.
//!
//! 「안 끝난 일인데 다음에 움직일 것이 하나도 없으면 멈춤」이다. 안 끝난 일은 둘이다.
//! - 닫히지 않은 작업(`work`) — 사람이 바로 시킨 일과 넘긴 일. 넘긴 일은 담당마다 한 줄이라 담당마다 따로 본다.
//! - 계획판의 끝나지 않은 단계 — 처분은 [`super::plan_dispose`] 와 같은 판정을 쓰고, 그 판정이 못 보는 기다림(예약·다른 스레드의 카드)을 더 본다.
//!
//! 판정은 다섯 가지다([`Verdict`]). 사실을 읽는 것([`load`])과 판정([`judge`], 순수)을 나눈다.
//! - 카드는 답할 사람이 있을 때만 기다림이다. 서버가 멈춤을 알리려고 세운 카드(`stuckCard`·`loopStall`)는 기다림이 아니다.
//! - 담당이 그 스레드의 마지막 턴 동안 다른 스레드에 세운 카드도 기다림이다. 글에는 어느 임대의 글인지가 없어 시각으로 잇는다. 그래서 까닭을
//!   `card_elsewhere` 로 따로 센다.
//! - 못 했다고 끝난 일은 안 끝난 위임이나 계획 단계가 남았을 때만 멈춤이다.
//! - 답은 했는데 끝났다고 적지 않은 일은 멈춤이 아니라 [`Verdict::Quiet`] 다. 근거를 찾지 못한 일은 [`Verdict::Unknown`] 이다.
//! - 아래 일은 맨 아래까지 따라간다. 하나라도 움직이거나 기다리면 기다림이고, 모두 멈췄으면 멈춤(`child`)이다.
//!
//! 상한: 문장마다 [`STATEMENT_MS`], 적을 때의 잠금 대기 [`LOCK_MS`], 훑기마다 [`SWEEP_MAX`], 작업 [`MAX_WORKS`] 개. 상한에 걸린 훑기는 판정을
//! 버리고 `cut` 으로만 적는다. 닫힌 지 90일이 지난 멈춤과 90일이 지난 훑기 줄은 지운다.
use super::plan_dispose::{self, Disposition, Facts, Shape};
use super::plan_dispose_snapshot::Snapshot;
use super::plan_progress::{self, Card};
use super::wake_deliver::is_uuid_shaped;
use crate::directory::is_lock_timeout;
use crate::loops::plan_dispose::{STEP_DELEGATIONS_SQL, WATCHED_SQL, account_ids};
use crate::loops::plan_progress::{AGENTS_SQL, CARDS_SQL, LEASES_SQL, PLANS_SQL};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 이 기록이 쓰는 권한(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("stalled_span", "SELECT"),
    ("stalled_span", "INSERT"),
    ("stalled_span", "UPDATE"),
    ("stalled_span", "DELETE"),
    ("stalled_sweep", "SELECT"),
    ("stalled_sweep", "INSERT"),
    ("stalled_sweep", "DELETE"),
    ("work", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("wake", "SELECT"),
    ("agent_wake", "SELECT"),
    ("device_wait", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
    ("thread_plan", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
];

/// 한 훑기가 보는 작업 수. 오래된 것부터 본다 — 넘치면 갓 생긴 일이 빠지고 오래 멈춘 일은 남는다.
pub const MAX_WORKS: i64 = 5_000;
/// 자리의 사실([`SEATS_SQL`])을 한 문장에 읽는 수 — 일이 많아도 문장 하나가 [`STATEMENT_MS`] 에 걸리지 않게 나눠 읽는다.
const SEATS_AT_ONCE: usize = 500;
/// 문장 하나의 시간 상한(밀리초).
pub const STATEMENT_MS: u32 = 5_000;
/// 판정을 적을 때 잠금 하나를 기다리는 상한(밀리초). 채널·글 지우기와 겹치면 이쪽이 먼저 물러난다 — DB 의 교착 검사(`deadlock_timeout`,
/// 기본 1초)보다 짧아야 한다.
pub const LOCK_MS: u32 = 300;
/// 훑기 하나의 시간 상한.
pub const SWEEP_MAX: Duration = Duration::from_secs(20);
/// 사용 한도를 기다림으로 보는 시간(초). 넘으면 멈춤이다.
const QUOTA_SEC: i64 = 30 * 60;
/// 부른 뒤 턴이 뜨기까지, 예약 시각이 지난 뒤 턴이 뜨기까지 기다려 주는 시간(초).
const START_SEC: i64 = 5 * 60;
/// 다시 볼 때가 지난 단계의 관리자가 불리기까지 기다려 주는 시간(초).
const REVIEW_SEC: i64 = 60 * 60;

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 지금 적는가 — 권한이 있고 스위치가 `on` 일 때만.
pub fn on() -> bool {
    READY.load(Ordering::Relaxed) && super::switches::read(&super::switches::STALLED_WORK) == "on"
}

/// 안 끝난 일 하나의 판정. 글자는 까닭이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 턴이 돌거나 곧 뜬다.
    Moving,
    /// 다음에 움직일 것이 정해져 있다.
    Waiting(&'static str),
    Stalled(&'static str),
    /// 답은 했는데 끝났다고 적지 않은 일.
    Quiet(&'static str),
    /// 서버의 기록으로는 가릴 수 없다.
    Unknown(&'static str),
}

impl Verdict {
    fn name(self) -> String {
        match self {
            Verdict::Moving => "moving".into(),
            Verdict::Waiting(w) => format!("waiting.{w}"),
            Verdict::Stalled(w) => format!("stalled.{w}"),
            Verdict::Quiet(w) => format!("quiet.{w}"),
            Verdict::Unknown(w) => format!("unknown.{w}"),
        }
    }
}

/// 한 스레드에서 한 에이전트의 사실. 시각은 epoch 초다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Seat {
    thread: String,
    who: String,
    /// 턴이 돈다.
    live: bool,
    /// 부른 지 얼마 안 됐거나, 예약 시각이 막 지났다.
    fresh: bool,
    /// 부른 지 오래됐는데 턴이 없다.
    unstarted: bool,
    /// 시각이 아직인 예약이 있다(한도 대기는 뺀다).
    booked: bool,
    /// 시각이 지났는데 턴이 뜨지 않은 예약이 있다.
    overdue: bool,
    /// 이어지는 한도 대기가 처음 선 때와, 풀리는 때.
    quota_since: Option<i64>,
    quota_until: Option<i64>,
    watch: bool,
    /// 답할 사람이 있는 열린 카드.
    card: bool,
    /// 마지막 턴 동안 다른 스레드에 세운, 답할 사람이 있는 열린 카드.
    card_elsewhere: bool,
    /// 답할 사람이 없는 열린 카드, 또는 마지막 턴 뒤로 답 없이 만료된 카드.
    card_dead: bool,
    /// 마지막 턴 뒤로 결과 없이 만료된 PR 감시.
    watch_dead: bool,
    /// 마지막 턴이 끝난 때.
    turn_end: Option<i64>,
    /// 마지막 턴에서 글을 냈다 · 그 마지막 글이 실패다.
    spoke: bool,
    failed: bool,
    /// 그 마지막 글 뒤에 사람이 글을 썼다.
    human_after: bool,
    /// 이 스레드에서 넘긴 일 가운데 담당의 결말이 안 난 것의 수.
    handed: i64,
}

impl Seat {
    /// 아래 일을 뺀, 이 자리만의 움직임과 기다림.
    fn basis(&self, now: i64) -> Option<Verdict> {
        if self.live || self.fresh {
            return Some(Verdict::Moving);
        }
        if self.card {
            return Some(Verdict::Waiting("card"));
        }
        if self.booked {
            return Some(Verdict::Waiting("booked"));
        }
        if self.watch {
            return Some(Verdict::Waiting("pr"));
        }
        if self.card_elsewhere {
            return Some(Verdict::Waiting("card_elsewhere"));
        }
        self.quota_since
            .filter(|s| now - s < QUOTA_SEC)
            .map(|_| Verdict::Waiting("quota"))
    }

    /// 기다림이 깨진 까닭.
    fn broken(&self) -> Option<&'static str> {
        if self.quota_since.is_some() {
            Some("quota")
        } else if self.overdue {
            Some("overdue")
        } else if self.unstarted {
            Some("not_started")
        } else if self.card_dead {
            Some("card_dead")
        } else if self.watch_dead {
            Some("watch_dead")
        } else {
            None
        }
    }
}

/// 닫히지 않은 작업 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Work {
    id: String,
    thread: String,
    who: Option<String>,
    parent: Option<String>,
    delegation: Option<String>,
    /// 넘긴 일이면 넘긴 스레드의 넘긴 에이전트, 보고처 스레드, 단계.
    lead: Option<String>,
    report_to: Option<String>,
    step: Option<String>,
    person: Option<String>,
    created: i64,
}

/// 끝나지 않은 계획 단계 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    thread: String,
    id: String,
    who: Option<String>,
    manager: Option<String>,
    disposition: Disposition,
    /// 달린 카드 가운데 열린 것이 있는데 모두 답할 사람이 없다.
    card_dead: bool,
    review_at: Option<i64>,
    /// 다시 볼 때가 지난 뒤 관리자를 불렀다.
    woken: bool,
}

/// 한 시점의 사실.
#[derive(Debug, Default)]
struct World {
    now: i64,
    works: Vec<Work>,
    /// 상한 밖이라 보지 않은 작업·계획의 수.
    missed: i64,
    steps: Vec<Step>,
    /// (스레드, 계정) → 사실.
    seats: HashMap<(String, String), Seat>,
    /// 서버가 세운 멈춤 카드가 열려 있는 스레드.
    carded: HashSet<String>,
    /// 위의 `works`·`steps` 를 찾는 색인. 처음 쓸 때 짓는다.
    index: OnceLock<Index>,
}

/// [`World`] 의 번호 색인 — 일마다 전체를 훑지 않게 한다. 값은 `works` 의 번호이고 오름차순이다.
#[derive(Debug, Default)]
struct Index {
    /// 부모 작업 → 아래 작업.
    parent: HashMap<String, Vec<usize>>,
    /// (넘긴 에이전트, 넘긴 스레드나 보고받을 스레드) → 넘긴 일.
    handed: HashMap<(String, String), Vec<usize>>,
    /// (스레드, 단계) → 그 단계로 넘긴 일.
    step: HashMap<(String, String), Vec<usize>>,
    /// 끝나지 않은 단계가 있는 (스레드, 담당이나 관리자).
    planned: HashSet<(String, String)>,
}

/// 적을 것 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    subject: String,
    thread: String,
    work: Option<String>,
    step: Option<String>,
    who: Option<String>,
    person: Option<String>,
    verdict: Verdict,
    since: i64,
    until: Option<i64>,
}

impl World {
    fn seat(&self, thread: &str, who: &str) -> Option<&Seat> {
        self.seats.get(&(thread.to_owned(), who.to_owned()))
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            let mut x = Index::default();
            for (n, w) in self.works.iter().enumerate() {
                if let Some(p) = &w.parent {
                    x.parent.entry(p.clone()).or_default().push(n);
                }
                if let Some(lead) = &w.lead {
                    let threads: BTreeSet<&String> = [Some(&w.thread), w.report_to.as_ref()]
                        .into_iter()
                        .flatten()
                        .collect();
                    for t in threads {
                        x.handed
                            .entry((lead.clone(), t.clone()))
                            .or_default()
                            .push(n);
                    }
                }
                if let Some(s) = &w.step {
                    x.step
                        .entry((w.thread.clone(), s.clone()))
                        .or_default()
                        .push(n);
                }
            }
            for s in &self.steps {
                for a in [&s.who, &s.manager].into_iter().flatten() {
                    x.planned.insert((s.thread.clone(), a.clone()));
                }
            }
            x
        })
    }

    /// 작업의 바로 아래 작업들 — 부모로 이어졌거나, 이 담당이 이 스레드에서(또는 이 스레드로 보고받기로) 넘긴 것.
    fn children(&self, w: &Work) -> Vec<usize> {
        let x = self.index();
        let handed = w
            .who
            .as_ref()
            .and_then(|a| x.handed.get(&(a.clone(), w.thread.clone())))
            .into_iter()
            .flatten()
            .filter(|&&n| self.works[n].who != w.who);
        let all: BTreeSet<usize> = x
            .parent
            .get(&w.id)
            .into_iter()
            .flatten()
            .chain(handed)
            .copied()
            .filter(|&n| self.works[n].id != w.id)
            .collect();
        all.into_iter().collect()
    }

    /// 아래 일들의 판정을 하나로. 아래 일이 없으면 `None`.
    fn below(
        &self,
        kids: &[usize],
        memo: &mut [Option<Verdict>],
        path: &mut Vec<usize>,
    ) -> Option<Verdict> {
        let mut unknown = false;
        let mut any = false;
        for &k in kids {
            any = true;
            match self.work(k, memo, path) {
                Verdict::Moving | Verdict::Waiting(_) => return Some(Verdict::Waiting("child")),
                Verdict::Unknown(_) => unknown = true,
                Verdict::Stalled(_) | Verdict::Quiet(_) => {}
            }
        }
        any.then_some(if unknown {
            Verdict::Unknown("child")
        } else {
            Verdict::Stalled("child")
        })
    }

    fn work(&self, n: usize, memo: &mut [Option<Verdict>], path: &mut Vec<usize>) -> Verdict {
        if let Some(v) = memo[n] {
            return v;
        }
        if path.contains(&n) {
            // 서로가 서로의 아래다 — 이 길로는 움직일 것이 나오지 않는다.
            return Verdict::Unknown("cycle");
        }
        path.push(n);
        let v = self.work_now(&self.works[n], memo, path);
        path.pop();
        memo[n] = Some(v);
        v
    }

    fn work_now(&self, w: &Work, memo: &mut [Option<Verdict>], path: &mut Vec<usize>) -> Verdict {
        let Some(who) = w.who.as_deref() else {
            return Verdict::Unknown("no_assignee");
        };
        let Some(seat) = self.seat(&w.thread, who) else {
            return Verdict::Unknown("no_assignee");
        };
        if let Some(v) = seat.basis(self.now) {
            return v;
        }
        let kids = self.children(w);
        let below = self.below(&kids, memo, path);
        if below == Some(Verdict::Waiting("child")) {
            return Verdict::Waiting("child");
        }
        if let Some(why) = seat.broken() {
            return Verdict::Stalled(why);
        }
        if let Some(v) = below {
            return v;
        }
        if seat.handed > 0 {
            // 넘긴 일이 남았는데 그 작업 줄이 없다(상한 밖이거나 적히지 않았다).
            return Verdict::Unknown("child");
        }
        // 턴을 못 띄운 실패는 임대 없이 실패 글만 남는다.
        if !seat.failed && seat.turn_end.is_none_or(|t| t < w.created) {
            return Verdict::Unknown("no_turn");
        }
        if seat.failed {
            if seat.human_after {
                return Verdict::Waiting("human");
            }
            let left = w.delegation.is_some()
                || self
                    .index()
                    .planned
                    .contains(&(w.thread.clone(), who.to_owned()));
            return if left {
                Verdict::Stalled("failed")
            } else {
                Verdict::Quiet("failed")
            };
        }
        if seat.spoke && w.delegation.is_none() {
            return Verdict::Quiet("answered");
        }
        Verdict::Stalled("silent")
    }

    fn step(&self, s: &Step, memo: &mut [Option<Verdict>]) -> Option<Verdict> {
        let assignee = s.who.as_deref().and_then(|w| self.seat(&s.thread, w));
        let manager = s.manager.as_deref().and_then(|w| self.seat(&s.thread, w));
        let kids = self
            .index()
            .step
            .get(&(s.thread.clone(), s.id.clone()))
            .cloned()
            .unwrap_or_default();
        Some(match s.disposition {
            Disposition::Done | Disposition::Closed => return None,
            Disposition::Moving if kids.is_empty() => {
                match assignee.and_then(|a| a.basis(self.now)) {
                    Some(v) => v,
                    None => Verdict::Unknown("child"),
                }
            }
            Disposition::Moving => self
                .below(&kids, memo, &mut vec![])
                .unwrap_or(Verdict::Unknown("child")),
            Disposition::Waiting if s.card_dead => Verdict::Stalled("card_dead"),
            Disposition::Waiting => Verdict::Waiting("step"),
            Disposition::Held { untimed: false } => Verdict::Waiting("held"),
            Disposition::Held { untimed: true } => Verdict::Unknown("held_untimed"),
            Disposition::Undisposed(shape) => {
                // 시작할 수 있는 단계는 관리자나 담당이 곧 움직일 때만 멈춤이 아니다. 관리자가 다른 일을 기다리는 것은 이 단계의 기다림이 아니다.
                let soon = |v: &Verdict| {
                    matches!(v, Verdict::Moving | Verdict::Waiting("booked" | "quota"))
                };
                if let Some(v) = manager.and_then(|m| m.basis(self.now)).filter(soon) {
                    return Some(v);
                }
                if let Some(v) = assignee
                    .and_then(|a| a.basis(self.now))
                    .filter(|v| shape == Shape::Idle || soon(v))
                {
                    return Some(v);
                }
                match shape {
                    Shape::ReviewDue if s.woken => Verdict::Stalled("review_due"),
                    Shape::ReviewDue if s.review_at.is_some_and(|t| self.now - t < REVIEW_SEC) => {
                        Verdict::Waiting("review_call")
                    }
                    Shape::ReviewDue => Verdict::Unknown("review_not_called"),
                    _ => match assignee
                        .filter(|_| shape == Shape::Idle)
                        .and_then(Seat::broken)
                    {
                        Some(why) => Verdict::Stalled(why),
                        None => Verdict::Stalled(shape.as_str()),
                    },
                }
            }
        })
    }
}

/// 안 끝난 일마다 판정 하나(순수).
fn judge(w: &World) -> Vec<Line> {
    let mut memo = vec![None; w.works.len()];
    let mut out = Vec::with_capacity(w.works.len() + w.steps.len());
    let line = |thread: &str, who: Option<&str>, verdict: Verdict, floor: Option<i64>| {
        let seat = who.and_then(|a| w.seat(thread, a));
        let quota = verdict == Verdict::Stalled("quota");
        let since = if quota {
            seat.and_then(|s| s.quota_since)
        } else {
            seat.and_then(|s| s.turn_end).max(floor)
        };
        (
            since.unwrap_or(w.now).min(w.now),
            seat.filter(|_| quota).and_then(|s| s.quota_until),
        )
    };
    for (n, k) in w.works.iter().enumerate() {
        let verdict = w.work(n, &mut memo, &mut vec![]);
        let (since, until) = line(&k.thread, k.who.as_deref(), verdict, Some(k.created));
        out.push(Line {
            subject: format!("work:{}", k.id),
            thread: k.thread.clone(),
            work: Some(k.id.clone()),
            step: None,
            who: k.who.clone(),
            person: k.person.clone(),
            verdict,
            since,
            until,
        });
    }
    for s in &w.steps {
        let Some(verdict) = w.step(s, &mut memo) else {
            continue;
        };
        let who = s.who.as_deref().or(s.manager.as_deref());
        let (mut since, until) = line(&s.thread, who, verdict, s.review_at);
        if verdict != Verdict::Stalled("quota") && verdict != Verdict::Stalled("review_due") {
            // 단계가 언제부터 이 꼴이었는지는 문서에 없다 — 처음 본 때부터 센다.
            since = w.now;
        }
        out.push(Line {
            subject: format!("step:{}:{}", s.thread, s.id),
            thread: s.thread.clone(),
            work: None,
            step: Some(s.id.clone()),
            who: who.map(str::to_owned),
            person: None,
            verdict,
            since,
            until,
        });
    }
    out
}

/// 닫히지 않은 작업 — `$1` 상한. 받을 사람은 일을 시킨 사람, 없으면 요청한 계정이 사람일 때 그 사람이다. 둘째 칸은 닫히지 않은 작업 전체의 수다.
const WORKS_SQL: &str = "with w as materialized (select * from work where closed_at is null order by created_at, id limit $1) \
     select jsonb_build_object('id', w.id, 'thread', w.thread_root_id, 'who', case when a.kind = 'agent' and a.deleted_at is null then a.id end, \
              'parent', w.parent_id, 'delegation', w.delegation_id, 'lead', d.lead_account_id, 'report_to', d.report_to_root_id, \
              'step', d.plan_step_id, 'person', coalesce(p.id, q.id), 'created', extract(epoch from w.created_at)::int8)::text, \
            (select count(*) from work where closed_at is null)::int8 \
       from w left join account a on a.id = w.assignee_account_id left join team_delegation d on d.id = w.delegation_id \
       left join account p on p.id = w.cause_account_id and p.kind = 'human' and p.deleted_at is null \
       left join account q on q.id = w.requester_account_id and q.kind = 'human' and q.deleted_at is null";

/// 카드 `q` 가 답을 기다리나 — 서버가 멈춤을 알리려고 세운 카드는 뺀다.
macro_rules! open_card {
    () => {
        "q.deleted_at is null and q.meta ? 'ask' and not (q.meta ? 'stuckCard') and not (q.meta ? 'loopStall') \
           and q.meta->'ask'->>'answeredWith' is null \
           and (q.meta->'ask'->>'closedAt' is null or q.meta->'ask'->>'closedReason' = 'held')"
    };
}

/// 카드 `q` 에 답할 수 있는 사람(또는 계정)이 있나.
macro_rules! answerable {
    () => {
        "((q.meta->'permissionRequest'->>'expiresAt' is null or (q.meta->'permissionRequest'->>'expiresAt')::timestamptz > now()) \
           and case when q.meta->'ask'->'to'->>'kind' = 'account' \
                 then exists (select 1 from account t where t.id::text = lower(q.meta->'ask'->'to'->>'accountId') and t.deleted_at is null) \
                 else exists (select 1 from channel ch where ch.id = q.channel_id and (ch.visibility = 'public' \
                        or exists (select 1 from channel_member cm join account t on t.id = cm.account_id \
                                    where cm.channel_id = ch.id and t.kind = 'human' and t.deleted_at is null))) end)"
    };
}

/// 자리(`$1` 스레드, `$2` 계정 — 나란한 배열)마다의 사실. `$3` 턴이 뜨기를 기다려 주는 초.
/// 다른 스레드의 카드(`asks`)는 계정마다 한 번만 읽는다 — 자리마다 읽으면 같은 때에 턴이 몰린 에이전트에서 글 수 × 자리 수만큼 읽는다.
const SEATS_SQL: &str = concat!(
    "with seat as materialized (select distinct s.t, s.a from unnest($1::uuid[], $2::uuid[]) as s(t, a)), \
     due as materialized ( \
       select k.account_id as a, coalesce(m.thread_root_id, m.id) as t, m.meta->'wake'->'reportTo'->>'threadRootId' as r, k.wake_at, k.created_at, \
              m.meta->'wake' ? 'quotaWait' as quota \
         from (select account_id, message_id, wake_at, created_at from agent_wake where fired_at is null and canceled_at is null \
               union all select agent_id, line_id, 'infinity', created_at from device_wait where fired_at is null and ended_at is null) k \
         join message m on m.id = k.message_id \
     ), called as materialized ( \
       select w.account_id as a, coalesce(m.thread_root_id, m.id) as t, w.created_at > now() - make_interval(secs => $3) as fresh \
         from wake w join message m on m.id = w.message_id \
        where w.state in ('pending', 'delivered') and w.created_at > now() - interval '7 days' \
          and not exists (select 1 from secret_turn_lease x where x.agent_id = w.account_id and x.cause_message_id = w.message_id) \
     ), last as materialized ( \
       select s.t, s.a, x.created_at, coalesce(x.ended_at, least(x.expires_at, now())) as over from seat s cross join lateral ( \
         select y.created_at, y.ended_at, y.expires_at from secret_turn_lease y where y.agent_id = s.a and y.thread_root_id = s.t \
          order by y.created_at desc limit 1) x \
     ), asks as materialized ( \
       select q.author_id as a, coalesce(q.thread_root_id, q.id) as t, q.created_at \
         from (select a, min(created_at) as lo, max(over) as hi from last group by a) r \
         join message q on q.author_id = r.a and q.created_at between r.lo and r.hi where ",
    open_card!(),
    " and ",
    answerable!(),
    ") select jsonb_build_object('thread', s.t, 'who', s.a, \
        'live', exists (select 1 from secret_turn_lease l where l.agent_id = s.a and l.thread_root_id = s.t and l.ended_at is null and l.expires_at > now()), \
        'fresh', coalesce(c.fresh, false) or coalesce(b.just, false), 'unstarted', coalesce(c.old, false), \
        'booked', coalesce(b.booked, false), 'overdue', coalesce(b.overdue, false), \
        'quota_since', case when b.quota_until is not null then extract(epoch from least(b.quota_at, h.at))::int8 end, \
        'quota_until', extract(epoch from b.quota_until)::int8, \
        'watch', exists (select 1 from pr_watch_subscriber u join pr_watch pw on pw.id = u.watch_id \
                          where pw.state = 'open' and pw.expires_at > now() and u.account_id = s.a and u.thread_root_id = s.t), \
        'watch_dead', exists (select 1 from pr_watch_subscriber u join pr_watch pw on pw.id = u.watch_id \
                          where (pw.state = 'expired' or (pw.state = 'open' and pw.expires_at <= now())) and u.account_id = s.a \
                            and u.thread_root_id = s.t and coalesce(pw.ended_at, pw.expires_at) > coalesce(l.over, '-infinity')), \
        'card', coalesce(k.good, false), 'card_dead', not coalesce(k.good, false) and (coalesce(k.bad, false) \
          or exists (select 1 from message q where q.thread_root_id = s.t and q.author_id = s.a and q.deleted_at is null \
                       and q.meta->'ask'->>'answeredWith' is null and q.meta->'ask'->>'closedReason' = 'expired' \
                       and (q.meta->'ask'->>'closedAt')::timestamptz > coalesce(l.over, '-infinity'))), \
        'card_elsewhere', exists (select 1 from asks q where q.a = s.a and q.created_at between l.created_at and l.over and q.t <> s.t), \
        'turn_end', extract(epoch from l.over)::int8, 'spoke', f.at is not null, 'failed', coalesce(f.failed, false), \
        'human_after', f.at is not null and exists (select 1 from message y join account ya on ya.id = y.author_id and ya.kind = 'human' \
             where y.thread_root_id = s.t and y.kind = 'user' and y.deleted_at is null and y.created_at > f.at), \
        'handed', (select count(*) from team_delegation d join team_delegation_item i on i.delegation_id = d.id and i.outcome is null \
             where d.lead_account_id = s.a and (d.thread_root_id = s.t or d.report_to_root_id = s.t) and i.delegate_account_id <> s.a))::text \
       from seat s \
       left join lateral (select bool_or(fresh) as fresh, bool_or(not fresh) as old from called where called.a = s.a and called.t = s.t) c on true \
       left join lateral (select bool_or(not quota and wake_at > now()) as booked, \
              bool_or(wake_at <= now() and wake_at > now() - make_interval(secs => $3)) as just, \
              bool_or(not quota and wake_at <= now() - make_interval(secs => $3)) as overdue, \
              min(created_at) filter (where quota) as quota_at, max(wake_at) filter (where quota) as quota_until \
         from due where due.a = s.a and (due.t = s.t or lower(due.r) = s.t::text)) b on true \
       left join last l on l.a = s.a and l.t = s.t \
       left join lateral (select q.created_at as at, q.meta->>'kind' = 'failure' as failed from message q \
         where q.thread_root_id = s.t and q.author_id = s.a and q.kind = 'user' and q.deleted_at is null and q.created_at >= coalesce(l.created_at, '-infinity') \
         order by q.seq desc limit 1) f on true \
       left join lateral (select min(q.created_at) as at from message q \
         where b.quota_until is not null and q.thread_root_id = s.t and q.author_id = s.a and q.meta->'wake' ? 'quotaWait' \
           and q.created_at > coalesce((select max(z.created_at) from message z where z.thread_root_id = s.t and z.author_id = s.a \
                 and z.kind = 'user' and z.deleted_at is null and z.meta->>'kind' is distinct from 'failure'), '-infinity')) h on true \
       left join lateral (select bool_or(",
    answerable!(),
    ") as good, bool_or(not ",
    answerable!(),
    ") as bad from message q where q.thread_root_id = s.t and q.author_id = s.a and ",
    open_card!(),
    ") k on true"
);

/// 답할 사람이 없는 카드 — `$1` 카드 글 id 들 가운데.
const DEAD_CARDS_SQL: &str = concat!(
    "select q.id::text from message q where q.id = any($1::uuid[]) and ",
    open_card!(),
    " and not ",
    answerable!()
);

/// 서버가 세운 멈춤 카드가 열려 있는 스레드.
const CARDED_SQL: &str = "select distinct q.thread_root_id::text from message q where q.thread_root_id = any($1::uuid[]) \
      and (q.meta ? 'stuckCard' or q.meta ? 'loopStall') and q.deleted_at is null and q.meta ? 'ask' \
      and q.meta->'ask'->>'answeredWith' is null and q.meta->'ask'->>'closedAt' is null";

const SNAPS_SQL: &str = "select root_id::text, dispose::text from thread_plan where root_id = any($1::uuid[]) and dispose is not null";

fn parse<T: serde::de::DeserializeOwned>(raw: &str) -> sqlx::Result<T> {
    serde_json::from_str(raw).map_err(|e| sqlx::Error::Decode(Box::new(e)))
}

fn shaped(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let set: BTreeSet<String> = ids.into_iter().filter(|s| is_uuid_shaped(s)).collect();
    set.into_iter().collect()
}

/// 최근 계획들의 끝나지 않은 단계. 돌려주는 수는 상한에 밀려 읽지 않은 계획이다.
async fn steps(tx: &mut PgConnection, now: i64) -> sqlx::Result<(Vec<Step>, i64)> {
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as(PLANS_SQL).fetch_all(&mut *tx).await?;
    let seen = rows.len() as i64;
    let missed = rows.first().map_or(0, |r| r.3 - seen);
    let plans: Vec<(String, Value)> = rows
        .into_iter()
        .filter_map(|(root, _, doc, _)| Some((root, serde_json::from_str(&doc).ok()?)))
        .collect();
    let roots: Vec<String> = plans.iter().map(|p| p.0.clone()).collect();
    let card_ids = shaped(plans.iter().flat_map(|p| plan_progress::card_ids(&p.1)));
    let found: Vec<(String, Option<String>)> = sqlx::query_as(CARDS_SQL)
        .bind(&card_ids)
        .fetch_all(&mut *tx)
        .await?;
    let cards: HashMap<String, Card> = found
        .into_iter()
        .map(|(id, ask)| {
            let ask = ask.and_then(|a| serde_json::from_str(&a).ok());
            (id, plan_progress::card_state(&ask.unwrap_or(Value::Null)))
        })
        .collect();
    let dead: HashSet<String> = sqlx::query_scalar(DEAD_CARDS_SQL)
        .bind(&card_ids)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
    let agents: HashSet<String> = sqlx::query_scalar(AGENTS_SQL)
        .bind(shaped(plans.iter().flat_map(|p| account_ids(&p.1))))
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
    let mut handed: HashMap<String, HashSet<String>> = HashMap::new();
    let found: Vec<(String, String)> = sqlx::query_as(STEP_DELEGATIONS_SQL)
        .bind(&roots)
        .fetch_all(&mut *tx)
        .await?;
    for (root, step) in found {
        handed.entry(root).or_default().insert(step);
    }
    let mut turns: HashMap<String, HashSet<String>> = HashMap::new();
    let ids: Vec<&String> = agents.iter().collect();
    let found: Vec<(String, String)> = sqlx::query_as(LEASES_SQL)
        .bind(&roots)
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await?;
    for (root, who) in found {
        turns.entry(root).or_default().insert(who);
    }
    let mut watched: HashMap<String, HashSet<(String, i64)>> = HashMap::new();
    let found: Vec<(String, String, i64)> = sqlx::query_as(WATCHED_SQL)
        .bind(&roots)
        .fetch_all(&mut *tx)
        .await?;
    for (root, repo, number) in found {
        watched.entry(root).or_default().insert((repo, number));
    }
    let found: Vec<(String, String)> = sqlx::query_as(SNAPS_SQL)
        .bind(&roots)
        .fetch_all(&mut *tx)
        .await?;
    let snaps: HashMap<String, Snapshot> = found
        .into_iter()
        .filter_map(|(root, s)| Some((root, Snapshot::parse(&serde_json::from_str(&s).ok()?))))
        .collect();
    let mut out = Vec::new();
    for (root, doc) in &plans {
        let facts = Facts {
            cards: cards.clone(),
            agents: agents.clone(),
            step_open: handed.remove(root).unwrap_or_default(),
            turns: turns.remove(root).unwrap_or_default(),
            watched: watched.remove(root).unwrap_or_default(),
            now,
        };
        let manager = doc["managerId"].as_str().map(str::to_lowercase);
        let all: HashMap<String, Disposition> =
            plan_dispose::dispose(doc, &facts).into_iter().collect();
        for s in plan_progress::steps(doc) {
            let Some((id, disposition)) = s["id"].as_str().and_then(|i| all.get_key_value(i))
            else {
                continue;
            };
            if matches!(disposition, Disposition::Done | Disposition::Closed) {
                continue;
            }
            let signals = plan_dispose::step_signals(doc, s, &facts);
            let mut open = plan_progress::step_cards(s)
                .filter(|c| cards.get(c) == Some(&Card::Open))
                .peekable();
            let card_dead = open.peek().is_some()
                && open.all(|c| dead.contains(&c))
                && !signals.dep
                && !signals.watch
                && !plan_progress::linked_group(doc, s);
            let review_at = plan_dispose::review_due_at(s);
            out.push(Step {
                thread: root.clone(),
                id: id.clone(),
                // 사람이 맡은 단계의 자리는 없다.
                who: plan_progress::step_assignee(doc, s).filter(|w| agents.contains(w)),
                manager: manager.clone().filter(|m| agents.contains(m)),
                disposition: *disposition,
                card_dead,
                review_at,
                woken: snaps
                    .get(root)
                    .and_then(|x| x.steps.get(id))
                    .and_then(|x| x.woken_at)
                    .is_some_and(|w| review_at.is_none_or(|r| w >= r)),
            });
        }
    }
    Ok((out, missed))
}

/// 한 시점의 사실을 읽는다. 읽기 전용 트랜잭션 하나이고 문장마다 시간 상한이 있다.
async fn load(pool: &PgPool) -> sqlx::Result<World> {
    let mut tx = pool.begin_with(super::delegation_stuck::LOAD_BEGIN).await?;
    // 예상 비용만 크고 짧은 문장들이라 JIT 컴파일이 실행보다 오래 걸린다.
    sqlx::query("select set_config('statement_timeout', $1, true), set_config('jit', 'off', true)")
        .bind(STATEMENT_MS.to_string())
        .execute(&mut *tx)
        .await?;
    let now: i64 = sqlx::query_scalar("select extract(epoch from now())::int8")
        .fetch_one(&mut *tx)
        .await?;
    let rows: Vec<(String, i64)> = sqlx::query_as(WORKS_SQL)
        .bind(MAX_WORKS)
        .fetch_all(&mut *tx)
        .await?;
    let missed = rows.first().map_or(0, |r| r.1 - rows.len() as i64);
    let works = rows
        .iter()
        .map(|r| parse::<Work>(&r.0))
        .collect::<sqlx::Result<Vec<_>>>()?;
    let (steps, more) = steps(&mut tx, now).await?;
    let pairs: BTreeSet<(&str, &str)> = works
        .iter()
        .filter_map(|w| Some((w.thread.as_str(), w.who.as_deref()?)))
        .chain(steps.iter().flat_map(|s| {
            [&s.who, &s.manager]
                .into_iter()
                .filter_map(|w| Some((s.thread.as_str(), w.as_deref()?)))
        }))
        .collect();
    let (threads, accounts): (Vec<&str>, Vec<&str>) = pairs.into_iter().unzip();
    let mut seats = HashMap::new();
    for (t, a) in threads
        .chunks(SEATS_AT_ONCE)
        .zip(accounts.chunks(SEATS_AT_ONCE))
    {
        let rows: Vec<String> = sqlx::query_scalar(SEATS_SQL)
            .bind(t)
            .bind(a)
            .bind(START_SEC as f64)
            .fetch_all(&mut *tx)
            .await?;
        for r in rows {
            let s: Seat = parse(&r)?;
            seats.insert((s.thread.clone(), s.who.clone()), s);
        }
    }
    let carded = sqlx::query_scalar(CARDED_SQL)
        .bind(&threads)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
    tx.commit().await?;
    Ok(World {
        now,
        works,
        missed: missed + more,
        steps,
        seats,
        carded,
        index: OnceLock::new(),
    })
}

/// 멈춤을 연다. 이미 열려 있으면 까닭과 풀리는 때만 맞춘다. 받을 사람이 없는 단계는 그 스레드의 일을 시킨 사람을 쓴다.
const OPEN_SQL: &str = "insert into stalled_span as o (subject, work_id, step_id, thread_root_id, assignee_id, person_id, why, since, until_at, card) \
     select x.subject, x.work, x.step, x.thread, x.who, coalesce(x.person, (select w.cause_account_id from work w join account a on a.id = w.cause_account_id \
                and a.kind = 'human' and a.deleted_at is null where w.thread_root_id = x.thread order by w.created_at desc limit 1)), \
            x.why, to_timestamp(x.since), to_timestamp(x.until), x.card \
       from jsonb_to_recordset($1::text::jsonb) as x(subject text, work uuid, step text, thread uuid, who uuid, person uuid, why text, since int8, until int8, card bool) \
       join message m on m.id = x.thread \
      where x.work is null or exists (select 1 from work w where w.id = x.work and w.closed_at is null) \
     on conflict (subject) where cleared_at is null do update set why = excluded.why, until_at = excluded.until_at, card = o.card or excluded.card \
        where (o.why, o.until_at, o.card) is distinct from (excluded.why, excluded.until_at, o.card or excluded.card)";

/// 멈춤을 닫는다 — `$1` 이름, `$2` 풀린 길(나란한 배열).
const CLEAR_SQL: &str = "update stalled_span s set cleared_at = now(), cleared_how = x.how from unnest($1::text[], $2::text[]) as x(subject, how) \
      where s.subject = x.subject and s.cleared_at is null";

/// 이번에 보이지 않은 열린 멈춤 — `$1` 본 이름들, `$2` 상한 밖이라 못 본 일이 있나. 있으면 끝난 것이 확인된 작업만 닫는다.
const GONE_SQL: &str = "update stalled_span s set cleared_at = now(), cleared_how = 'over' where s.cleared_at is null and not (s.subject = any($1::text[])) \
      and (not $2 or exists (select 1 from work w where w.id = s.work_id and w.closed_at is not null))";

const SWEEP_SQL: &str =
    "insert into stalled_sweep (ms, cut, missed, counts) values ($1, $2, $3, $4::text::jsonb)";

async fn write(pool: &PgPool, w: &World, lines: &[Line]) -> sqlx::Result<()> {
    let mut stalled = Vec::new();
    let (mut cleared, mut hows) = (Vec::new(), Vec::new());
    for l in lines {
        let how = match l.verdict {
            Verdict::Stalled(why) => {
                stalled.push(json!({
                    "subject": l.subject, "work": l.work, "step": l.step, "thread": l.thread, "who": l.who, "person": l.person,
                    "why": why, "since": l.since, "until": l.until, "card": w.carded.contains(&l.thread),
                }));
                continue;
            }
            // 가릴 수 없으면 앞 판정을 그대로 둔다.
            Verdict::Unknown(_) => continue,
            Verdict::Moving => "moving",
            Verdict::Waiting(_) => "waiting",
            Verdict::Quiet(_) => "quiet",
        };
        cleared.push(l.subject.as_str());
        hows.push(how);
    }
    let seen: Vec<&str> = lines.iter().map(|l| l.subject.as_str()).collect();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "select set_config('statement_timeout', $1, true), set_config('lock_timeout', $2, true)",
    )
    .bind(STATEMENT_MS.to_string())
    .bind(LOCK_MS.to_string())
    .execute(&mut *tx)
    .await?;
    sqlx::query(CLEAR_SQL)
        .bind(&cleared)
        .bind(&hows)
        .execute(&mut *tx)
        .await?;
    sqlx::query(GONE_SQL)
        .bind(&seen)
        .bind(w.missed > 0)
        .execute(&mut *tx)
        .await?;
    sqlx::query(OPEN_SQL)
        .bind(Value::Array(stalled).to_string())
        .execute(&mut *tx)
        .await?;
    for old in [
        "delete from stalled_span where cleared_at < now() - interval '90 days'",
        "delete from stalled_sweep where at < now() - interval '90 days'",
    ] {
        sqlx::query(old).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// 한 번 훑은 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swept {
    Off,
    Done,
    /// 시간이나 잠금 대기의 상한에 걸렸다 — 아무 판정도 적지 않았다.
    Cut,
}

/// 안 끝난 일을 한 번 훑는다. 꺼져 있으면 아무 문장도 돌지 않는다.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<Swept> {
    if !on() {
        return Ok(Swept::Off);
    }
    let started = Instant::now();
    let run = tokio::time::timeout(SWEEP_MAX, async {
        let w = load(pool).await?;
        let lines = judge(&w);
        write(pool, &w, &lines).await?;
        let mut counts: BTreeMap<String, i64> = BTreeMap::new();
        for l in &lines {
            let kind = if l.step.is_some() { "step" } else { "work" };
            *counts
                .entry(format!("{kind}.{}", l.verdict.name()))
                .or_default() += 1;
        }
        Ok::<_, sqlx::Error>((w.missed, counts))
    })
    .await;
    let (cut, missed, counts) = match run {
        Ok(Ok((missed, counts))) => (false, missed, counts),
        Ok(Err(e)) if is_lock_timeout(&e) => {
            eprintln!("loop stalled.work: lock wait over {LOCK_MS}ms, nothing recorded");
            (true, 0, BTreeMap::new())
        }
        Ok(Err(e)) if !canceled(&e) => return Err(e),
        _ => (true, 0, BTreeMap::new()),
    };
    sqlx::query(SWEEP_SQL)
        .bind(i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX))
        .bind(cut)
        .bind(i32::try_from(missed).unwrap_or(i32::MAX))
        .bind(json!(counts).to_string())
        .execute(pool)
        .await?;
    Ok(if cut { Swept::Cut } else { Swept::Done })
}

/// DB 가 `statement_timeout` 으로 끊었나.
fn canceled(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == "57014")
}

#[cfg(test)]
#[path = "stalled_work_tests.rs"]
mod tests;
