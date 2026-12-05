//! 목적 루프 그림자 측정(LP0) — **기록만 한다.** 작업·임대·예약·글은 하나도 고치지 않는다.
//!
//! - 자리: 턴 끝 판정([`super::turn_end_judge::turn_ended`])이 판정을 적은 **뒤**. 판정·닫기·다시 부르기(DA)는 건드리지 않는다.
//! - 재는 것 둘:
//!   1. 「루프였다면」 — 열린 작업마다 「턴 끝 → 기다릴 근거가 없으면 다시 부름」 규칙이 켜져 있었다면 이 턴 끝에서 무엇을 했을까
//!      ([`decide`]). 측정 [`KIND_LOOP_SHADOW`] 한 줄 — `detail.branch` 가 갈래, `value` 는 다시 불렀을 것이면 1.
//!   2. 지금 「보통 글만으로 닫힘」(`would_close` 의 `answered → done`) — 측정 [`KIND_ANSWERED_CLOSE`] 한 줄, `value` 는 실제로 닫았으면 1.
//! - 대상은 그 턴이 맡았던 작업(뿌리·하위 모두)이다. 작업을 못 찾은 턴은 적지 않는다 — 그 수는 `turn.judged` 의 `work=none` 이다.
//!   이 턴이 닫기 전에 이미 닫혀 있던 작업도 적지 않는다(루프가 볼 것이 없다).
//! - 기다릴 근거: 판정이 이미 가른 셋(열린 카드·열린 하위 위임·걸린 예약) + 여기서 더 읽는 셋([`Holds`] — 아래 안 끝난 작업·
//!   그 스레드에서 도는 다른 턴·열린 PR 감시) + 닫기가 알려 준 「라우팅됐는데 안 읽힌 글」(`on` 일 때만 안다).
//! - 윗값이다: 「기다림」 선언(끝 선언 칸)이 아직 없으므로 선언으로 빠질 턴까지 다시 부름으로 센다. 회차 간격·헛돎 멈춤도 없다 —
//!   턴 끝마다 한 번씩 센다.
//! - 켬: 턴 끝 판정이 켜져 있고 [`LOOP_SHADOW_PRIVILEGES`] 가 다 있을 때(`main.rs`). 스위치·환경 변수는 따로 없다.
use super::measure;
use super::turn_end_judge::{Judged, Skip};
use super::work_shadow::Verdict;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 「루프였다면」 한 건 — `detail.branch`([`Step::branch`])·`detail.root`·`detail.verdict`·`detail.posted`,
/// `value` 는 다시 불렀을 것이면 1·아니면 0. `ref_id` 는 임대 id.
pub const KIND_LOOP_SHADOW: &str = "loop.shadow";
/// 보통 글만으로 닫히는 턴 한 건(`answered → done`) — `detail.branch` 는 `closed`(실제로 닫음)·`shadow`(판정이 기록만 도는 중)·
/// 닫지 않은 까닭(`Skip`), `value` 는 실제로 닫았으면 1. `ref_id` 는 임대 id.
pub const KIND_ANSWERED_CLOSE: &str = "loop.answered_close";

/// 읽기에 드는 권한 — 전부 턴 끝 판정·다시 부르기가 이미 읽는 것이다(새 GRANT 없음). 임대 표는 읽는 칸만.
pub const LOOP_SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("work", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
];

/// 작업 하나의 기다림 근거 — `$1` 작업, `$2` 담당. 그 담당의 작업이 아니면 0줄.
/// 돌려주는 칸: 닫혔는가, 아래에 안 끝난 작업이 있는가, 그 스레드에서 담당의 살아 있는 임대가 있는가, 열린 PR 감시가 있는가.
pub const HOLDS_SQL: &str = "select w.closed_at is not null, \
       exists (select 1 from work c where (c.parent_id = w.id or c.root_id = w.id) and c.id <> w.id and c.closed_at is null), \
       exists (select 1 from secret_turn_lease tl \
                where tl.agent_id = w.assignee_account_id and tl.thread_root_id = w.thread_root_id \
                  and tl.ended_at is null and tl.expires_at > now()), \
       exists (select 1 from pr_watch_subscriber s join pr_watch pw on pw.id = s.watch_id \
                where pw.state = 'open' and s.account_id = w.assignee_account_id and s.thread_root_id = w.thread_root_id) \
     from work w where w.id = $1::uuid and w.assignee_account_id = $2::uuid";

/// [`HOLDS_SQL`] 이 읽은 것.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Holds {
    /// 작업이 닫혀 있다(이 턴의 판정이 방금 닫았을 수도 있다).
    pub closed: bool,
    /// 아래에 안 끝난 작업이 있다.
    pub open_child: bool,
    /// 그 스레드에서 담당의 다른 턴이 돌고 있다.
    pub live_turn: bool,
    /// 열린 PR 감시가 있다.
    pub pr_watch: bool,
}

/// 루프였다면 이 턴 끝에서 했을 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 닫는다 — 무엇 때문에(`report`·`fail`·`canceled`).
    Close(&'static str),
    /// 기다린다 — 근거.
    Wait(&'static str),
    /// 다시 부른다 — 지금은 어떻게 끝나는 턴인가(`answered`: 보통 글만 냈다 · `silent`: 글도 없다).
    Recall(&'static str),
}

impl Step {
    /// 측정 갈래 이름 — `close.report`·`wait.ask`·`recall.answered` 꼴.
    pub fn branch(self) -> String {
        match self {
            Step::Close(by) => format!("close.{by}"),
            Step::Wait(why) => format!("wait.{why}"),
            Step::Recall(how) => format!("recall.{how}"),
        }
    }

    pub fn recalls(self) -> bool {
        matches!(self, Step::Recall(_))
    }
}

/// 판정 + 기다림 근거 → 루프였다면 했을 일(순수). 앞선 줄이 이긴다:
/// 1. 매듭지었다(실패·보고·취소) → 닫는다. 루프에서도 닫는 것은 명시된 끝뿐이다.
/// 2. 열린 카드 · 열린 하위 위임 · 걸린 예약 → 기다린다(판정이 이미 갈랐다).
/// 3. 아래 안 끝난 작업 · 열린 PR 감시 · 도는 다른 턴 · 안 읽힌 글(턴이 곧 뜬다) → 기다린다.
/// 4. 그 밖 → 다시 부른다. 글을 냈으면 `answered`(지금은 이 글로 닫힌다), 안 냈으면 `silent`(지금은 열린 채 남는다).
pub fn decide(j: &Judged, h: Holds) -> Step {
    let f = j.facts;
    match j.verdict {
        Verdict::Settled if f.posted_fail => Step::Close("fail"),
        Verdict::Settled if f.posted_report && j.skip == Some(Skip::OpenUnder) => {
            Step::Wait("open_under")
        }
        Verdict::Settled if f.posted_report => Step::Close("report"),
        Verdict::Settled => Step::Close("canceled"),
        Verdict::WaitingOnHuman => Step::Wait("ask"),
        Verdict::WaitingOnChild => Step::Wait("sub_delegation"),
        Verdict::WaitingOnWake => Step::Wait("wake"),
        Verdict::Silent if h.open_child => Step::Wait("open_child"),
        Verdict::Silent if h.pr_watch => Step::Wait("pr_watch"),
        Verdict::Silent if h.live_turn => Step::Wait("live_turn"),
        Verdict::Silent if j.skip == Some(Skip::PendingMessage) => Step::Wait("pending_message"),
        Verdict::Silent if f.posted_any => Step::Recall("answered"),
        Verdict::Silent => Step::Recall("silent"),
    }
}

/// 판정 한 건 → 적을 측정 줄들(순수). 작업을 못 찾았거나 이 턴보다 먼저 닫혀 있던 작업이면 빈 목록.
pub fn events(agent_id: &str, lease_id: &str, j: &Judged, h: Holds) -> Vec<measure::Event> {
    let Some(t) = &j.target else {
        return Vec::new();
    };
    if h.closed && !j.closed {
        return Vec::new();
    }
    let base = |kind| measure::Event {
        kind,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(j.channel_id.clone()),
        thread_root_id: Some(j.thread_root_id.clone()),
        ref_id: Some(lease_id.to_owned()),
        ..Default::default()
    };
    let step = decide(j, h);
    let mut out = vec![measure::Event {
        value: Some(i64::from(step.recalls())),
        detail: Some(json!({
            "branch": step.branch(),
            "root": t.root,
            "verdict": j.verdict.as_str(),
            "posted": j.facts.posted_any,
            "overlap": j.overlap,
        })),
        ..base(KIND_LOOP_SHADOW)
    }];
    if j.close.is_some_and(|c| c.by == "answered") {
        let branch = match (j.closed, j.skip) {
            (true, _) => "closed",
            (false, Some(s)) => s.as_str(),
            (false, None) => "shadow",
        };
        out.push(measure::Event {
            value: Some(i64::from(j.closed)),
            detail: Some(json!({ "branch": branch, "loop": step.branch() })),
            ..base(KIND_ANSWERED_CLOSE)
        });
    }
    out
}

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 그림자 측정을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 작업의 기다림 근거를 읽는다. 그 담당의 작업이 아니면 `None`.
pub async fn holds(pool: &PgPool, work_id: &str, agent_id: &str) -> sqlx::Result<Option<Holds>> {
    let row: Option<(bool, bool, bool, bool)> = sqlx::query_as(HOLDS_SQL)
        .bind(work_id)
        .bind(agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(closed, open_child, live_turn, pr_watch)| Holds {
        closed,
        open_child,
        live_turn,
        pr_watch,
    }))
}

/// 판정 한 건의 측정 줄들 — 근거를 읽어 [`events`] 로. 작업이 없으면 읽지 않는다.
pub async fn observe(
    pool: &PgPool,
    agent_id: &str,
    lease_id: &str,
    j: &Judged,
) -> sqlx::Result<Vec<measure::Event>> {
    let Some(t) = &j.target else {
        return Ok(Vec::new());
    };
    let Some(h) = holds(pool, &t.work_id, agent_id).await? else {
        return Ok(Vec::new());
    };
    Ok(events(agent_id, lease_id, j, h))
}

/// 턴 끝 판정이 판정을 적은 뒤 부른다. 꺼져 있으면 아무것도 하지 않는다. 실패는 로그 한 줄(오류 갈래만)로 삼킨다.
pub async fn after_judged(agent_id: &str, lease_id: &str, j: &Judged) {
    let Some(pool) = POOL.get() else { return };
    match observe(pool, agent_id, lease_id, j).await {
        Ok(evs) => evs.into_iter().for_each(measure::record),
        Err(e) => eprintln!(
            "loop shadow: skipped ({})",
            e.as_database_error().map_or("io", |_| "db")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::turn_end_judge::{Close, Target, would_close};
    use crate::core::work_shadow::{Facts, judge};

    fn judged(f: Facts, root: bool) -> Judged {
        let verdict = judge(f);
        Judged {
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            cause_message_id: "m".into(),
            facts: f,
            verdict,
            target: Some(Target {
                work_id: "w".into(),
                root,
                via: "routed".into(),
            }),
            close: if root { would_close(f, verdict) } else { None },
            overlap: false,
            closed: false,
            skip: None,
            declared: None,
            capable: false,
        }
    }

    const NONE: Facts = Facts {
        posted_report: false,
        posted_fail: false,
        open_ask: false,
        scheduled_wake: false,
        sub_delegation_open: false,
        posted_any: false,
        turn_canceled: false,
    };

    #[test]
    fn decide_table() {
        let h = Holds::default();
        let f = |edit: fn(&mut Facts)| {
            let mut x = NONE;
            edit(&mut x);
            x
        };
        let cases: [(Facts, Holds, &str); 12] = [
            (f(|x| x.posted_any = true), h, "recall.answered"),
            (NONE, h, "recall.silent"),
            (f(|x| x.posted_report = true), h, "close.report"),
            (
                f(|x| {
                    x.posted_report = true;
                    x.posted_fail = true
                }),
                h,
                "close.fail",
            ),
            (f(|x| x.turn_canceled = true), h, "close.canceled"),
            (f(|x| x.open_ask = true), h, "wait.ask"),
            (
                f(|x| x.sub_delegation_open = true),
                h,
                "wait.sub_delegation",
            ),
            (f(|x| x.scheduled_wake = true), h, "wait.wake"),
            (
                f(|x| x.posted_any = true),
                Holds {
                    open_child: true,
                    pr_watch: true,
                    live_turn: true,
                    ..h
                },
                "wait.open_child",
            ),
            (
                NONE,
                Holds {
                    pr_watch: true,
                    live_turn: true,
                    ..h
                },
                "wait.pr_watch",
            ),
            (
                NONE,
                Holds {
                    live_turn: true,
                    ..h
                },
                "wait.live_turn",
            ),
            // 매듭지은 턴은 근거가 있어도 닫는다.
            (
                f(|x| x.posted_report = true),
                Holds {
                    pr_watch: true,
                    ..h
                },
                "close.report",
            ),
        ];
        for (facts, holds, want) in cases {
            let step = decide(&judged(facts, true), holds);
            assert_eq!(step.branch(), want, "{facts:?} {holds:?}");
            assert_eq!(step.recalls(), want.starts_with("recall."));
        }
        // 닫기가 「안 읽힌 글」 때문에 건너뛴 턴은 기다린다.
        let mut j = judged(
            Facts {
                posted_any: true,
                ..NONE
            },
            true,
        );
        j.skip = Some(Skip::PendingMessage);
        assert_eq!(decide(&j, h), Step::Wait("pending_message"));
    }

    #[test]
    fn events_count_recalls_and_answered_closes() {
        let answered = Facts {
            posted_any: true,
            ..NONE
        };
        // 그림자 판정: 보통 글로 끝난 뿌리 — 루프였다면 다시 불렀고, 지금은 닫을 것(아직 안 닫음).
        let j = judged(answered, true);
        assert_eq!(
            j.close,
            Some(Close {
                by: "answered",
                state: "done"
            })
        );
        let ev = events("a", "l", &j, Holds::default());
        assert_eq!(ev.len(), 2);
        assert_eq!((ev[0].kind, ev[0].value), (KIND_LOOP_SHADOW, Some(1)));
        let d = ev[0].detail.as_ref().unwrap();
        assert_eq!(d["branch"], "recall.answered");
        assert_eq!(d["root"], true);
        assert_eq!((ev[1].kind, ev[1].value), (KIND_ANSWERED_CLOSE, Some(0)));
        assert_eq!(ev[1].detail.as_ref().unwrap()["branch"], "shadow");
        assert_eq!(ev[0].ref_id.as_deref(), Some("l"));
        assert_eq!(ev[0].account_id.as_deref(), Some("a"));

        // 닫는 판정: 방금 닫혔다 — 닫힌 작업이지만 이 턴이 닫은 것이라 센다.
        let mut closed = judged(answered, true);
        closed.closed = true;
        let ev = events(
            "a",
            "l",
            &closed,
            Holds {
                closed: true,
                ..Default::default()
            },
        );
        assert_eq!(ev[1].value, Some(1));
        assert_eq!(ev[1].detail.as_ref().unwrap()["branch"], "closed");

        // 닫을 판정인데 건너뛴 까닭이 갈래로 남는다.
        let mut skipped = judged(answered, true);
        skipped.skip = Some(Skip::LiveTurn);
        let ev = events(
            "a",
            "l",
            &skipped,
            Holds {
                live_turn: true,
                ..Default::default()
            },
        );
        assert_eq!(ev[0].value, Some(0));
        assert_eq!(ev[0].detail.as_ref().unwrap()["branch"], "wait.live_turn");
        assert_eq!(ev[1].detail.as_ref().unwrap()["branch"], "live_turn");

        // 글 없이 끝난 턴 — 다시 부름만, 닫힘 줄은 없다. 하위 작업도 센다(닫힘 줄은 뿌리뿐).
        let ev = events("a", "l", &judged(NONE, true), Holds::default());
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].detail.as_ref().unwrap()["branch"], "recall.silent");
        let ev = events("a", "l", &judged(answered, false), Holds::default());
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].detail.as_ref().unwrap()["root"], false);

        // 보고로 끝난 턴 — 닫음, 다시 부름 0.
        let report = Facts {
            posted_report: true,
            posted_any: true,
            ..NONE
        };
        let ev = events("a", "l", &judged(report, true), Holds::default());
        assert_eq!(ev.len(), 1);
        assert_eq!(
            (
                ev[0].value,
                ev[0].detail.as_ref().unwrap()["branch"].as_str()
            ),
            (Some(0), Some("close.report"))
        );

        // 작업이 없거나, 이 턴보다 먼저 닫혀 있던 작업이면 적지 않는다.
        let mut none = judged(answered, true);
        none.target = None;
        assert!(events("a", "l", &none, Holds::default()).is_empty());
        let before = Holds {
            closed: true,
            ..Default::default()
        };
        assert!(events("a", "l", &judged(answered, true), before).is_empty());
    }

    #[test]
    fn privileges_are_already_read_by_judge_or_recall() {
        use crate::core::delegation_recall::RECALL_PRIVILEGES;
        use crate::core::turn_end_judge::TURN_JUDGE_PRIVILEGES;
        for p in LOOP_SHADOW_PRIVILEGES {
            assert!(
                TURN_JUDGE_PRIVILEGES.contains(p) || RECALL_PRIVILEGES.contains(p),
                "{p:?}"
            );
            assert_eq!(p.1, "SELECT");
        }
        assert!(!HOLDS_SQL.to_lowercase().contains("update "));
        assert!(!HOLDS_SQL.to_lowercase().contains("insert "));
    }
}
