//! 사람의 [중단] 으로 끝난 턴은 다시 뜨지 않는다 — 실물 오류 꼴([`AttemptError`], 실물 접기 [`attempt_outcome`])로
//! [`run_mention`] 을 끝까지 돌려 장부로 확인한다. 가짜 오류 꼴로는 「중단 문장이 그 밖의 실패로 접힌다」가 안 보인다.
//!
//! 세 경우(도는 중 · 프롬프트 넣기 전 · 한도·로그인 오류가 기록에 있을 때)가 모두 같은 결말이어야 한다:
//! 「중단했다」 글 한 번, 읽음 처리, 임대 놓기, 재시도 회계 없음. 대조로, 사람이 중단하지 않은 실패는 지금처럼 다시 뜬다.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::adapter::AgentHarness;
use crate::mention_settle::{FailBody, FailNotice};
use crate::pty_turn::{PtyTurnError, TurnResult};
use crate::turn_attempt::Attempted;
use crate::turn_attempt_live::LiveTurn;
use crate::turn_end::EndState;
use crate::turn_failure::StallInputs;
use crate::turn_outcome::{OutcomeFacts, attempt_outcome};
use crate::turn_policy::AttemptError;

const NOW: u64 = 1_000;
const LEAD: i64 = 7;
const QUOTA_LINE: &str = "You've hit your session limit · resets 3pm (Asia/Seoul)";
const LOGIN_LINE: &str = "authentication_error: OAuth session expired";

#[derive(Default)]
struct Deps {
    lane: Vec<Option<ClaudeAccount>>,
    fails: Vec<FailNotice>,
    read: Vec<Vec<i64>>,
    lease_released: u32,
    fenced_notices: u32,
    before_fail: u32,
    pool_exhausted: u32,
    auth_marks: u32,
}

impl SettleDeps for Deps {
    fn now(&self) -> u64 {
        NOW
    }
    fn fail(&mut self, notice: &FailNotice) -> Result<(), String> {
        self.fails.push(notice.clone());
        Ok(())
    }
    fn waiting(&mut self, _body: &FailBody) -> Result<(), String> {
        Ok(())
    }
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        self.read.push(ids.to_vec());
        Ok(())
    }
    fn note_model_reject(&mut self, _rejected: bool) -> Option<u32> {
        None
    }
    fn no_lease_why(&self) -> crate::mention_settle::NoLeaseWhy {
        crate::mention_settle::NoLeaseWhy::Unknown
    }
    fn release_lease(&mut self) {
        self.lease_released += 1;
    }
    fn notice_fenced(&mut self) {
        self.fenced_notices += 1;
    }
    fn turn_outcome(&mut self, _ok: bool) {}
    fn stop_requested(&mut self, _at: &str) {}
    fn log(&mut self, _line: &str) {}
}

impl RunDeps<AttemptError> for Deps {
    fn lane(&mut self, _thread_key: &str, _anchor: &str) -> Vec<Option<ClaudeAccount>> {
        self.lane.clone()
    }
    fn acquire_lease(&mut self, _mention_id: &str) -> LeaseState {
        LeaseState::Ready
    }
    fn attention(&mut self, _account: &ClaudeAccount, _mark: Mark) {}
    fn auth(&mut self, _account: &ClaudeAccount, mark: Mark) {
        if mark == Mark::Set {
            self.auth_marks += 1;
        }
    }
    fn account_trail(&mut self, _trail: &[AccountFailure]) {}
    fn pool_exhausted(
        &mut self,
        _trail: &[AccountFailure],
        _last: Option<&FailureOf>,
        _mention_id: &str,
    ) -> bool {
        self.pool_exhausted += 1;
        // 서버가 표지를 적었다고 답한다 — 중단이 먼저가 아니면 이 답으로 한도 갈래가 「한 번 다시 띄우기」를 탄다.
        true
    }
    fn before_fail(&mut self, _err: &AttemptError, _mention_id: &str) {
        self.before_fail += 1;
    }
    fn release_slot(&mut self, _thread_key: &str) {}
    fn turn_ended(&mut self, _thread_key: &str, _mention_id: &str) {}
}

/// 시도 하나가 겪는 일.
#[derive(Clone, Copy, PartialEq)]
enum Case {
    /// 프롬프트를 넣은 뒤 도는 중에 [중단] → 종료 신호로 끝난다(143).
    Running,
    /// 띄우기 전에 [중단] 이 와 있어 관문이 막는다.
    BlockedBeforeSpawn,
    /// 띄웠지만 프롬프트를 넣기 전에 [중단] → 143, `injected: false`.
    BeforeInject,
    /// 하네스 기록에 API 오류 줄이 있는 채로 [중단].
    ApiError(&'static str),
    /// 사람이 중단하지 않았다 — 하네스가 스스로 실패(종료 1).
    PlainFailure,
    /// 러너 자신의 중단(`operator`)으로 끝났다 — 사람의 중단이 아니다.
    OperatorCancel,
}

struct CancelTurn {
    slot: LiveSlot,
    case: Case,
    spawned: Rc<Cell<u32>>,
    attempts: Rc<Cell<u32>>,
}

fn facts<'a>(end: &'a EndState, live: &'a LiveTurn) -> OutcomeFacts<'a> {
    OutcomeFacts {
        end,
        live,
        thread_unreadable: false,
        turn_timeout_ms: 600_000,
        harness_stall_ms: 600_000,
        stall: StallInputs {
            watch_now: None,
            screen_tail: "",
            harness: AgentHarness::ClaudeCode,
            signal: None,
        },
        recorded_after: None,
        turn_model: None,
        pat: "hk_pat_example_value_00",
        secrets: &[],
        stop_requested_at: None,
    }
}

fn exited(code: i32, injected: bool) -> Attempted<Result<TurnResult, PtyTurnError>> {
    Attempted::Ran(Ok(TurnResult {
        exit_code: code,
        timed_out: false,
        tail: String::new(),
        injected,
    }))
}

impl TurnAttempt for CancelTurn {
    type Err = AttemptError;
    fn run(
        &mut self,
        _target: &MentionTarget,
        _account: Option<&ClaudeAccount>,
        _is_last: bool,
        delivered: &mut bool,
    ) -> Result<TurnOk, AttemptError> {
        self.attempts.set(self.attempts.get() + 1);
        if self.case == Case::BlockedBeforeSpawn {
            self.slot.cancel_and_stop("human-1");
        }
        let live = Arc::new(LiveTurn::default());
        self.slot.bind(Some(Arc::clone(&live)));
        let mut end = EndState::default();
        let out = match live.gate() {
            Err(blocked) => attempt_outcome(Attempted::Blocked(blocked), &facts(&end, &live)),
            Ok(()) => {
                self.spawned.set(self.spawned.get() + 1);
                let (code, injected) = match self.case {
                    Case::Running | Case::BeforeInject | Case::ApiError(_) => {
                        self.slot.cancel_and_stop("human-1");
                        (143, self.case != Case::BeforeInject)
                    }
                    Case::OperatorCancel => {
                        self.slot.cancel_and_stop("operator");
                        (143, true)
                    }
                    Case::PlainFailure | Case::BlockedBeforeSpawn => (1, true),
                };
                if let Case::ApiError(line) = self.case {
                    end.api_error = Some(line.to_string());
                }
                *delivered = injected;
                attempt_outcome(exited(code, injected), &facts(&end, &live))
            }
        };
        self.slot.bind(None);
        out
    }
}

struct Ran {
    deps: Deps,
    ledger: Mutex<Ledger>,
    spawned: u32,
    attempts: u32,
}

fn acc(name: &str) -> Option<ClaudeAccount> {
    Some(ClaudeAccount {
        name: name.into(),
        config_dir: std::path::PathBuf::from(format!("pool/{name}")),
        pool: None,
    })
}

fn run(case: Case, lane: Vec<Option<ClaudeAccount>>) -> Ran {
    let mut l = Ledger::new(&[], 0);
    let tried = l.start(&[LEAD], "c:t");
    let ledger = Mutex::new(l);
    let launch = Launch {
        lead_entry: json!({ "id": LEAD, "reason": "mention", "messageId": "m7" }),
        lead_mention: json!({ "id": "m7", "channelId": "c" }),
        bundled: vec![],
        anchor: "t".into(),
        thread_key: "c:t".into(),
        tried,
        claim: None,
        slot_held: false,
        reservation: None,
    };
    let mut deps = Deps {
        lane,
        ..Deps::default()
    };
    let slots = MentionSlots::default();
    let (spawned, attempts) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    run_mention(
        &ledger,
        &mut deps,
        &slots,
        launch,
        |_| (),
        |slot, _| CancelTurn {
            slot,
            case,
            spawned: Rc::clone(&spawned),
            attempts: Rc::clone(&attempts),
        },
    );
    assert!(!slots.is_open("m7"), "끝나면 멘션 자리는 닫힌다");
    Ran {
        deps,
        ledger,
        spawned: spawned.get(),
        attempts: attempts.get(),
    }
}

/// 장부가 `after_ms` 뒤 이 항목을 다시 띄울 것인가.
fn relaunches(r: &Ran, after_ms: u64) -> bool {
    r.ledger
        .lock()
        .unwrap()
        .would_proceed(LEAD, NOW + after_ms, &HashSet::new())
}

/// 중단된 턴의 결말 — 글 한 번, 읽음, 임대 놓기, 재시도 회계 없음, 다시 뜨지 않음.
fn assert_ended_as_canceled(r: &Ran, label: &str) {
    assert_eq!(
        r.deps.fails.iter().map(|n| &n.body).collect::<Vec<_>>(),
        [&FailBody::Canceled],
        "{label}: 「중단했다」 글 한 번뿐"
    );
    assert_eq!(r.deps.read, [vec![LEAD]], "{label}: 읽음 처리한다");
    assert_eq!(r.deps.lease_released, 1, "{label}: 임대를 놓는다");
    assert_eq!(
        (
            r.deps.before_fail,
            r.deps.pool_exhausted,
            r.deps.fenced_notices
        ),
        (0, 0, 0),
        "{label}: 물러남 판정·풀 한도 알림·임대 잃음 표지를 지나지 않는다"
    );
    let l = r.ledger.lock().unwrap();
    assert!(l.attempt(LEAD).is_none(), "{label}: 재시도 회계가 없다");
    drop(l);
    for after in [0, 29_000, 31_000, 61_000, 5 * 60_000] {
        assert!(
            !relaunches(r, after),
            "{label}: {after}ms 뒤에도 다시 뜨지 않는다"
        );
    }
}

#[test]
fn canceled_while_running_is_not_relaunched() {
    let r = run(Case::Running, vec![acc("a1")]);
    assert_eq!((r.attempts, r.spawned), (1, 1));
    assert_ended_as_canceled(&r, "도는 중");
}

#[test]
fn canceled_before_spawn_is_not_relaunched() {
    let r = run(Case::BlockedBeforeSpawn, vec![acc("a1"), acc("a2")]);
    assert_eq!(
        (r.attempts, r.spawned),
        (1, 0),
        "띄우지 않고, 다음 계정으로도 안 간다"
    );
    assert_ended_as_canceled(&r, "띄우기 전");
}

#[test]
fn canceled_before_prompt_injection_is_not_relaunched() {
    let r = run(Case::BeforeInject, vec![acc("a1")]);
    assert_eq!((r.attempts, r.spawned), (1, 1));
    assert_ended_as_canceled(&r, "프롬프트 넣기 전");
}

/// 한도 오류가 기록에 있으면 그 오류는 한도 갈래(`TurnEnd::Quota`)로 접히고, 서버가 표지를 적었다고 답하면 「한 번 다시
/// 띄우기」가 된다 — 중단을 먼저 보지 않으면 멈춘 턴이 그 길로 되살아난다.
#[test]
fn canceled_with_quota_error_in_record_is_not_relaunched() {
    let r = run(Case::ApiError(QUOTA_LINE), vec![acc("a1")]);
    assert_eq!((r.attempts, r.spawned), (1, 1));
    assert_ended_as_canceled(&r, "한도 오류 + 계정 하나");

    // 계정이 더 있으면 한도 오류가 다음 계정으로 넘기지만, 그 시도는 관문이 막는다(띄우지 않는다).
    let r = run(
        Case::ApiError(QUOTA_LINE),
        vec![acc("a1"), acc("a2"), acc("a3")],
    );
    assert_eq!(
        (r.attempts, r.spawned),
        (2, 1),
        "a2 는 막히고 a3 는 시도하지 않는다"
    );
    assert_ended_as_canceled(&r, "한도 오류 + 계정 셋");
}

#[test]
fn canceled_with_login_error_in_record_is_not_relaunched() {
    let r = run(Case::ApiError(LOGIN_LINE), vec![acc("a1")]);
    assert_eq!((r.attempts, r.spawned), (1, 1));
    assert_ended_as_canceled(&r, "로그인 오류");
}

/// 대조 — 사람이 중단하지 않은 보통 실패는 지금처럼 재시도된다(읽음 없음, 백오프 30초 뒤 다시 뜬다).
#[test]
fn plain_failure_is_still_retried() {
    let r = run(Case::PlainFailure, vec![acc("a1")]);
    assert_eq!(r.deps.fails.len(), 1);
    assert!(
        matches!(r.deps.fails[0].body, FailBody::Retry { tried: 1, .. }),
        "{:?}",
        r.deps.fails[0].body
    );
    assert!(r.deps.read.is_empty(), "읽음 처리하지 않는다");
    assert_eq!(r.deps.before_fail, 1, "물러남 판정을 지난다");
    assert!(r.ledger.lock().unwrap().attempt(LEAD).is_some());
    assert!(!relaunches(&r, 29_000), "백오프 안에는 쉰다");
    assert!(relaunches(&r, 31_000), "백오프가 지나면 다시 뜬다");
    assert!(relaunches(&r, 61_000));
}

/// 대조 — 러너 자신의 중단(`operator`)은 사람의 중단이 아니다. 이 길은 지금처럼 실패 갈래로 간다.
#[test]
fn operator_cancel_is_not_a_human_cancel() {
    let r = run(Case::OperatorCancel, vec![acc("a1")]);
    assert!(
        matches!(r.deps.fails[0].body, FailBody::Retry { .. }),
        "{:?}",
        r.deps.fails[0].body
    );
    assert!(r.deps.read.is_empty());
    assert!(relaunches(&r, 31_000));
}

/// 대조 — 한도 오류만 있고 중단이 없으면 지금처럼 한도 갈래다(서버가 표지를 적었으면 한 번 다시 띄운다).
#[test]
fn quota_without_cancel_keeps_quota_path() {
    let r = run_quota_without_cancel();
    assert_eq!(r.deps.pool_exhausted, 1);
    assert!(r.deps.fails.is_empty() && r.deps.read.is_empty());
    assert!(relaunches(&r, 0), "표지가 적혔으면 바로 한 번 다시 띄운다");
}

fn run_quota_without_cancel() -> Ran {
    struct QuotaTurn;
    impl TurnAttempt for QuotaTurn {
        type Err = AttemptError;
        fn run(
            &mut self,
            _t: &MentionTarget,
            _a: Option<&ClaudeAccount>,
            _l: bool,
            delivered: &mut bool,
        ) -> Result<TurnOk, AttemptError> {
            *delivered = true;
            let live = LiveTurn::default();
            let end = EndState {
                api_error: Some(QUOTA_LINE.to_string()),
                ..EndState::default()
            };
            attempt_outcome(exited(1, true), &facts(&end, &live))
        }
    }
    let mut l = Ledger::new(&[], 0);
    let tried = l.start(&[LEAD], "c:t");
    let ledger = Mutex::new(l);
    let launch = Launch {
        lead_entry: json!({ "id": LEAD, "reason": "mention", "messageId": "m7" }),
        lead_mention: json!({ "id": "m7", "channelId": "c" }),
        bundled: vec![],
        anchor: "t".into(),
        thread_key: "c:t".into(),
        tried,
        claim: None,
        slot_held: false,
        reservation: None,
    };
    let mut deps = Deps {
        lane: vec![acc("a1")],
        ..Deps::default()
    };
    let slots = MentionSlots::default();
    run_mention(&ledger, &mut deps, &slots, launch, |_| (), |_, _| QuotaTurn);
    Ran {
        deps,
        ledger,
        spawned: 1,
        attempts: 1,
    }
}
