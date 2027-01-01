//! 정본 `mentionScheduler.ts::runOne` 의 조립(B4-1b-2b-2b) — 대상 만들기 → 턴 임대 판정 → 계정 축을 돌며 턴 →
//! 오류를 [`TurnEnd`] 로 접기 → 결말([`settle`]) → 장부 `finally`([`Ledger::release`]) → 임대·자리 놓기
//! ([`Launch::release_holds`]).
//!
//! 하네스 턴 자체(정본 `runMentionTurn`)는 [`TurnAttempt`] 뒤에 있다 — 본체는 B4-2 몫이고 여기서는 가짜로 시험한다.
//! 오류 분류(한도·세션 충돌·API 키 연결·모델 거절·정지·관문)는 그 오류 꼴이 [`TurnError::into_turn_end`] 로 접는다.
//!
//! 장부는 `Mutex` 로 받고 **턴이 도는 동안에는 잠그지 않는다** — 임대 판정·결말·`finally` 의 짧은 구간만 잡는다.
//! 정본은 단일 스레드라 같은 장부를 그대로 만지지만, 여기서는 턴이 작업 스레드에서 돌고 스케줄러가 그 사이 폴한다.
//! 결말 구간은 잠근 채 `SettleDeps`(통지·읽음)를 부른다 — 그 구현이 장부를 다시 잠그면 교착이다(`Mutex` 는 재진입하지 않는다).

use std::cell::RefCell;
use std::sync::{Mutex, MutexGuard};

use crate::account_assign::ClaudeAccount;
use crate::account_failover::{
    AccountFailure, AccountFailureClass, AccountFailureKind, AttemptEnd, FailureOf, Mark,
    marks_after, switch_log_line, with_account_failover,
};
use crate::mention_admit::Launch;
use crate::mention_ledger::Ledger;
use crate::mention_settle::{LeaseGate, LeaseState, SettleDeps, TurnEnd, lease_gate, settle};
use crate::mention_target::{MentionTarget, build_mention_target};
use crate::turn_attempt_account::{LiveSlot, MentionSlot, MentionSlots};

/// 턴이 답을 냈다(정본 `runMentionTurn` 의 반환 중 runOne 이 보는 몫).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnOk {
    pub stop_requested_at: Option<String>,
}

/// 턴 오류 하나(정본 `catch` 가 받는 `err`). 계정 전환 방아쇠인지는 [`AccountFailureClass`] 가 말한다.
pub trait TurnError: AccountFailureClass {
    /// 표식 판정용 끝 모양 — `Waiting`·`Credential`·`OtherErr` 중 하나(정본 `PromptNotDeliveredError.kind == 'waiting'`·
    /// `accountFailureOf(err).kind == 'credential'`).
    fn attempt_end(&self) -> AttemptEnd;
    /// 하네스 API 오류 줄이 실렸는가(정본 `turnOutcome(false)` 조건).
    fn harness_api_error(&self) -> bool;
    /// 계정 관문 때문에 접었다(정본 `AccountGateRequeueError`) — 실패가 아니라 다시 띄우기다.
    fn is_gate_requeue(&self) -> bool;
    /// 결말 갈래로 접는다. 준비 실패면 `err_text` 에 종류만 싣는다(화면 원문 금지).
    fn into_turn_end(self) -> TurnEnd;
}

/// 계정 하나로 턴 한 번(정본 `deps.runMentionTurn(deps.buildTurnDeps(...), target)`).
pub trait TurnAttempt {
    type Err: TurnError;
    /// `delivered` 는 프롬프트가 입력창까지 간 순간 `true` 로 세운다(정본 `onPromptDelivered`).
    fn run(
        &mut self,
        target: &MentionTarget,
        account: Option<&ClaudeAccount>,
        is_last_account: bool,
        delivered: &mut bool,
    ) -> Result<TurnOk, Self::Err>;
}

/// runOne 이 결말 밖에서 하는 일.
pub trait RunDeps<E>: SettleDeps {
    /// 이 스레드의 계정 축(정본 `laneFor`·`accountLane`). 풀이 없는 러너는 `[None]`.
    fn lane(&mut self, thread_key: &str, anchor: &str) -> Vec<Option<ClaudeAccount>>;
    /// 정본 `secretLeases.acquire(mention.id)`. 턴 임대를 안 쓰면 `Ready`.
    fn acquire_lease(&mut self, mention_id: &str) -> LeaseState;
    /// 「사람 손 필요」 표식(`Set`·`Clear` 만 온다, 실패는 삼킨다).
    fn attention(&mut self, account: &ClaudeAccount, mark: Mark);
    /// 「로그인 풀림」 표식(`Set`·`Clear` 만 온다, 실패는 삼킨다).
    fn auth(&mut self, account: &ClaudeAccount, mark: Mark);
    /// 계정 축 흔적 — 이어지는 실패 통지(`fail`)에 붙일 몫(정본 `withAccountTrail`·`accountTrailReason`). 축을 넘긴 적 없으면 빈 것.
    fn account_trail(&mut self, trail: &[AccountFailure]);
    /// 계정 축이 계정 탓 실패로 끝났다(R4) — 전부 한도였으면 서버에 풀 한도를 한 번 알릴 자리. `last` 는 축을 끝낸 오류의
    /// 판정이다. 최선 노력이다. 돌려준 값은 서버가 표지를 적었다는 답(`marked`, H12-B″) — 그때만 결말이 실패 글 대신 1회
    /// 다시 띄우기로 바뀐다. 알리지 않았거나 실패했으면 `false`(지금 결말 그대로). 기본은 아무것도 하지 않는다.
    fn pool_exhausted(
        &mut self,
        _trail: &[AccountFailure],
        _last: Option<&FailureOf>,
        _mention_id: &str,
    ) -> bool {
        false
    }
    /// 이 기기에 하네스 로그인이 없다고 서버에 알린다. 서버가 이 기기의 로그인 줄을 잠시 빼 두었으면 참이다 — 그때만 다시 띄운다.
    fn login_missing(&mut self, _mention_id: &str) -> bool {
        false
    }
    /// 계정 축 소진 뒤, 통지보다 먼저(정본 `noticeHarnessLogin` → `exitIfUnrecoverable` — 물러날 수 있다).
    fn before_fail(&mut self, err: &E, mention_id: &str);
    /// 정본 `.finally` 의 자리 놓기와 감시 끝.
    fn release_slot(&mut self, thread_key: &str);
    fn turn_ended(&mut self, thread_key: &str, mention_id: &str);
    /// 부품을 다시 지으러 돌아간다 — 자리 놓기·감시 끝은 이어지는 호출의 몫이다.
    fn carry_on(&mut self) {}
}

fn lock(ledger: &Mutex<Ledger>) -> MutexGuard<'_, Ledger> {
    // 장부는 판정 도중 패닉하지 않는다 — 독이 들어도 장부 값은 쓸 만하다(정리를 멈추면 멘션이 묶인다).
    ledger.lock().unwrap_or_else(|p| p.into_inner())
}

/// 정본 `runOne`. 어느 길로 끝나든 장부 `finally` 와 [`Launch::release_holds`] 를 지난다.
pub fn run_one<T, D>(ledger: &Mutex<Ledger>, deps: &mut D, turn: &mut T, launch: Launch)
where
    T: TurnAttempt,
    D: RunDeps<T::Err>,
{
    let back = run_one_with(ledger, deps, turn, launch, &|| false, &|| false, &|| false);
    debug_assert!(
        back.is_none(),
        "다시 짓기는 `run_mention_held` 의 호출자가 잇는다"
    );
}

/// [`run_one`] 에 「러너 물러나기로 접혔나」(`stopped`, 실물은 멘션 슬롯의 [`LiveSlot::stopping`])를 더한 것.
/// 물러나기로 접힌 턴은 실패가 아니다 — 통지·읽음·회계 없이 접어 두면, 이관 보류가 풀린 뒤 새 러너가 같은 멘션을 다시 띄운다.
/// `handed_over` 는 다른 기기가 이 턴을 넘겨받았나(V10c, [`LiveSlot::handed_over`]) — 스레드 임대를 잃은 것과 같은 길로 접는다.
/// `human_canceled` 는 사람이 이 멘션을 [중단] 했나([`LiveSlot::human_canceled`]) — 답을 내지 못한 턴이면 다른 어떤 실패
/// 판정보다 먼저 보고, 「중단했다」 글 한 번·읽음·임대 놓기로 끝낸다(다시 띄우지 않는다).
///
/// 임대가 부품과 다른 하네스·모델을 실었으면([`LeaseGate::Rebuild`]) **아무것도 놓지 않고** `Launch` 를 돌려준다 — 장부는 「도는 중」
/// 그대로다. 받은 쪽은 부품을 다시 지어 같은 `Launch` 로 다시 부르거나, 못 지으면 그 자리에서 놓아야 한다.
pub fn run_one_with<T, D>(
    ledger: &Mutex<Ledger>,
    deps: &mut D,
    turn: &mut T,
    mut launch: Launch,
    stopped: &dyn Fn() -> bool,
    handed_over: &dyn Fn() -> bool,
    human_canceled: &dyn Fn() -> bool,
) -> Option<Launch>
where
    T: TurnAttempt,
    D: RunDeps<T::Err>,
{
    let lead = launch.lead_id();
    let tried = launch.tried;
    let signals = Signals {
        stopped,
        handed_over,
        human_canceled,
    };
    if run_body(ledger, deps, turn, &launch, lead, tried, signals) == BodyStep::Rebuild {
        deps.carry_on();
        return Some(launch);
    }
    lock(ledger).release(lead, &launch.thread_key);
    let mut release_slot = |key: &str| deps.release_slot(key);
    // 두 클로저가 같은 deps 를 빌리지 않게 감시 끝은 따로 모은다.
    let mut ended: Option<(String, String)> = None;
    launch.release_holds(&mut release_slot, &mut |k, m| {
        ended = Some((k.to_string(), m.to_string()));
    });
    if let Some((k, m)) = ended {
        deps.turn_ended(&k, &m);
    }
    None
}

/// 실물 입구 — 멘션의 [중단]·펜스 신호 자리를 **첫 시도 전에** 열고([`MentionSlots::open`]), 그 자리에 [중단] 이 닿는
/// 중계 세션(`open_relay`, 멘션 하나에 하나 — 시도 사이에 온 [중단] 도 받는다)을 연 뒤, [`run_one`] 이 끝날 때까지
/// (장부 `finally`·임대·자리 놓기까지) 쥔다. 턴(`make_turn`)은 그 자리와 세션을 받아 시도마다 `bind_live`·입력 통로에
/// 쓴다. 떨구는 차례: 턴 → 중계 세션 → 자리.
///
/// 다시 지어야 하면 [`Carried`] 를 돌려준다. `held` 는 앞 호출이 넘긴 그 자리다 — 없으면 새로 연다.
pub fn run_mention_held<T, D, R>(
    ledger: &Mutex<Ledger>,
    deps: &mut D,
    slots: &MentionSlots,
    launch: Launch,
    held: Option<MentionSlot>,
    open_relay: impl FnOnce(&LiveSlot) -> R,
    make_turn: impl FnOnce(LiveSlot, &R) -> T,
) -> Option<Carried<R>>
where
    T: TurnAttempt,
    D: RunDeps<T::Err>,
{
    let mention_id = build_mention_target(
        &launch.lead_entry,
        &launch.lead_mention,
        &launch.anchor,
        &launch.bundled,
    )
    .mention_id;
    let held = held.unwrap_or_else(|| slots.open(&mention_id));
    let relay = open_relay(&held.slot());
    let back = {
        let mut turn = make_turn(held.slot(), &relay);
        let slot = held.slot();
        run_one_with(
            ledger,
            deps,
            &mut turn,
            launch,
            &|| slot.stopping(),
            &|| slot.handed_over(),
            &|| slot.human_canceled(),
        )
    };
    if let Some(launch) = back {
        return Some(Carried {
            launch,
            relay,
            slot: held,
        });
    }
    drop(relay);
    drop(held);
    None
}

/// 부품을 다시 짓는 동안 넘겨 쥐는 것 — 멘션 자리와 중계 세션을 연 채로 둔다. 그 사이 온 [중단]·펜스·물러나기 신호가 그 자리에 남아
/// 다음 시도의 띄우기 관문이 본다. 칸의 차례가 떨구는 차례다(중계 세션 → 자리).
pub struct Carried<R> {
    pub launch: Launch,
    pub relay: R,
    pub slot: MentionSlot,
}

/// [`run_mention_held`] 를 새 자리로 한 번 — 다시 지을 일이 없는 호출.
pub fn run_mention<T, D, R>(
    ledger: &Mutex<Ledger>,
    deps: &mut D,
    slots: &MentionSlots,
    launch: Launch,
    open_relay: impl FnOnce(&LiveSlot) -> R,
    make_turn: impl FnOnce(LiveSlot, &R) -> T,
) where
    T: TurnAttempt,
    D: RunDeps<T::Err>,
{
    let back = run_mention_held(ledger, deps, slots, launch, None, open_relay, make_turn);
    debug_assert!(
        back.is_none(),
        "다시 짓기는 `run_mention_held` 의 호출자가 잇는다"
    );
}

/// [`run_body`] 가 어디서 돌아왔나.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyStep {
    Ended,
    Rebuild,
}

/// 띄우지 않은 채 사람의 [중단] 으로 닫는다 — 「중단했다」 글 한 번·읽음·임대 놓기.
pub(crate) fn settle_canceled(
    ledger: &mut Ledger,
    deps: &mut dyn SettleDeps,
    lead: i64,
    tried: u32,
) {
    ledger.lease_settled(lead);
    settle(ledger, deps, lead, tried, TurnEnd::Canceled, false, false);
}

/// 멘션 자리가 쥔 접힘 신호 셋([`run_one_with`]).
struct Signals<'a> {
    stopped: &'a dyn Fn() -> bool,
    handed_over: &'a dyn Fn() -> bool,
    human_canceled: &'a dyn Fn() -> bool,
}

fn run_body<T, D>(
    ledger: &Mutex<Ledger>,
    deps: &mut D,
    turn: &mut T,
    launch: &Launch,
    lead: i64,
    tried: u32,
    signals: Signals<'_>,
) -> BodyStep
where
    T: TurnAttempt,
    D: RunDeps<T::Err>,
{
    let target = build_mention_target(
        &launch.lead_entry,
        &launch.lead_mention,
        &launch.anchor,
        &launch.bundled,
    )
    .with_turn_key(&launch.thread_key);
    let mention_id = target.mention_id.clone();
    let lane = deps.lane(&launch.thread_key, &launch.anchor);
    let state = deps.acquire_lease(&mention_id);
    // 임대 판정이 이 턴을 미루거나 다시 짓게 할 참이면 그 전에 [중단] 을 본다 — 미루면 자리가 닫히며 표지도 사라져, 다시 뜬 턴은
    // 중단된 줄 모른다. 띄우는 답은 띄우기 관문이 본다. 다른 기기가 돌리는 중이면 그 기기의 것이라 여기서 닫지 않는다.
    if !matches!(
        state,
        LeaseState::Ready | LeaseState::Declined | LeaseState::HeldElsewhere
    ) && (signals.human_canceled)()
    {
        settle_canceled(&mut lock(ledger), deps, lead, tried);
        return BodyStep::Ended;
    }
    match lease_gate(&mut lock(ledger), deps, lead, tried, state) {
        LeaseGate::Run => {}
        LeaseGate::Rebuild => return BodyStep::Rebuild,
        LeaseGate::Deferred | LeaseGate::GaveUp => return BodyStep::Ended,
    }
    let now = deps.now();
    lock(ledger).began(lead, now);

    let cell = RefCell::new(&mut *deps);
    let result = with_account_failover(
        &lane,
        |account, is_last| {
            let mut delivered = false;
            let out = turn.run(&target, account, is_last, &mut delivered);
            if let Some(acc) = account {
                let end = match &out {
                    Ok(_) => AttemptEnd::Ok,
                    Err(e) => e.attempt_end(),
                };
                let marks = marks_after(end, delivered);
                let mut d = cell.borrow_mut();
                if marks.attention != Mark::Keep {
                    d.attention(acc, marks.attention);
                }
                if marks.auth != Mark::Keep {
                    d.auth(acc, marks.auth);
                }
            }
            out
        },
        |from, to, why| {
            cell.borrow_mut()
                .log(&switch_log_line(&mention_id, from, to, why));
        },
    );
    let fenced = launch.claim.as_ref().is_some_and(|c| c.fenced()) || (signals.handed_over)();
    // 사람이 [중단] 한 턴(답을 내지 못한 것만) — 다른 실패 판정(물러나기·임대 잃음·한도·로그인·그 밖)보다 먼저 본다.
    // 중단 표지는 이 멘션 자리에만 있어, 여기서 읽음 처리하지 않으면 다시 뜬 턴은 중단된 줄 모른다. 오류가 무엇이었든
    // (도는 중·프롬프트 넣기 전·한도 오류가 기록에 있을 때) 같은 길이다 — 물러남 판정·풀 한도 알림·재시도 회계를 지나지 않는다.
    if !matches!(result, Ok(Ok(_))) && (signals.human_canceled)() {
        settle(
            &mut lock(ledger),
            deps,
            lead,
            tried,
            TurnEnd::Canceled,
            fenced,
            false,
        );
        return BodyStep::Ended;
    }
    // 러너 물러나기로 접힌 턴(답을 내지 못한 것만) — 실패 통지·물러남 판정·읽음·회계 없이 접는다. 읽지 않은 멘션은
    // 이관 보류가 풀리면 새 러너가 다시 띄운다(앱 업데이트 때 회수 중 러너의 관문 턴, s1).
    if !matches!(result, Ok(Ok(_))) && (signals.stopped)() {
        let mut l = lock(ledger);
        l.uncount(lead, tried);
        drop(l);
        deps.release_lease();
        deps.log("러너가 물러나며 턴을 접었다 — 읽음 처리하지 않는다(새 러너가 다시 띄운다)");
        return BodyStep::Ended;
    }

    let (end, api_error) = match result {
        Err(_empty) => {
            // 호출자 결함(축이 비었다) — 정본은 던져 `catch` 의 그 밖 갈래로 간다.
            (
                TurnEnd::Other {
                    err_text: "계정 축이 비었다".into(),
                    rate_limited: false,
                },
                false,
            )
        }
        Ok(Ok(ok)) => (
            TurnEnd::Done {
                stop_requested_at: ok.stop_requested_at,
            },
            false,
        ),
        Ok(Err(fe)) => {
            let api = fe.error.harness_api_error();
            (
                fold_after_exhaust(deps, fe.error, &fe.trail, &mention_id, fenced),
                api,
            )
        }
    };
    settle(&mut lock(ledger), deps, lead, tried, end, fenced, api_error);
    BodyStep::Ended
}

/// 계정 축 소진 뒤 오류를 접는다. 정본 순서: 펜싱 → 관문 → `noticeHarnessLogin`·`exitIfUnrecoverable` → 흔적 로그 → 갈래.
/// 펜싱·관문은 실패가 아니므로 물러남 판정과 흔적을 건너뛴다([`settle`] 이 그 둘을 먼저 가른다).
fn fold_after_exhaust<E, D>(
    deps: &mut D,
    err: E,
    trail: &[AccountFailure],
    mention_id: &str,
    fenced: bool,
) -> TurnEnd
where
    E: TurnError,
    D: RunDeps<E>,
{
    if fenced || err.is_gate_requeue() {
        return err.into_turn_end();
    }
    deps.before_fail(&err, mention_id);
    if !trail.is_empty() {
        let line = trail
            .iter()
            .map(|f| {
                format!(
                    "{}={}{}",
                    f.account.as_deref().unwrap_or("(기본)"),
                    f.kind.as_str(),
                    f.resets_at
                        .as_deref()
                        .map(|r| format!("({r})"))
                        .unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        deps.log(&format!("  {mention_id} 계정 축 소진: {line}"));
    }
    deps.account_trail(trail);
    // 풀 한도 알림(R4) — 축이 끝난 바로 이 자리에서 한 번. 판정은 `pool_limit_until_ms`, 실패해도 결말은 그대로다.
    let last = err.account_failure();
    let marked = deps.pool_exhausted(trail, last.as_ref(), mention_id);
    let mut end = err.into_turn_end();
    // 마지막 계정까지 로그인이 거절됐고, 앞 계정들도 지금 다시 띄운다고 풀리지 않는 까닭(로그인·한도)이면 되풀이하지 않는다. 입력창을
    // 못 본 계정이 섞였으면 다음 시도에서 그 계정이 될 수 있으니 전처럼 다시 띄운다.
    // 한도가 섞였으면 그 계정이 풀릴 때 답할 수 있으니 한도로 끝낸다 — 로그인 표식이 선 계정은 늘 축의 뒤로 가서 마지막 오류만으로는
    // 한도가 가려진다.
    let refused = |k| {
        matches!(
            k,
            AccountFailureKind::Credential
                | AccountFailureKind::LoginMissing
                | AccountFailureKind::Quota
        )
    };
    if last.as_ref().is_some_and(|f| {
        matches!(
            f.kind,
            AccountFailureKind::Credential | AccountFailureKind::LoginMissing
        )
    }) && trail.iter().all(|f| refused(f.kind))
        && let TurnEnd::Other { err_text, .. } = end
    {
        end = if trail.iter().any(|f| f.kind == AccountFailureKind::Quota) {
            TurnEnd::Quota {
                resets_at: earliest_reset(trail, deps.now() as f64),
                api_line: None,
                marked: false,
            }
        } else {
            // 모든 계정에 로그인이 없을 때만 알린다 — 풀린 로그인·한도가 섞였으면 지금처럼 끝낸다.
            let missing = last
                .iter()
                .map(|f| f.kind)
                .chain(trail.iter().map(|f| f.kind))
                .all(|k| k == AccountFailureKind::LoginMissing);
            TurnEnd::LoginRefused {
                err_text,
                marked: missing && deps.login_missing(mention_id),
            }
        };
    }
    if let TurnEnd::Quota { marked: m, .. } = &mut end {
        *m = marked;
    }
    end
}

/// 흔적에서 가장 먼저 풀리는 한도의 때(하네스가 적은 글자 그대로). 시각으로 읽히는 것이 없으면 적힌 첫 글자다.
fn earliest_reset(trail: &[AccountFailure], now_ms: f64) -> Option<String> {
    let texts = || {
        trail
            .iter()
            .filter(|f| f.kind == AccountFailureKind::Quota)
            .filter_map(|f| f.resets_at.as_deref())
    };
    texts()
        .filter_map(|t| harkroom_accounts::reset_time::parse_reset(t, now_ms).map(|ms| (ms, t)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, t)| t)
        .or_else(|| texts().next())
        .map(str::to_string)
}

#[cfg(test)]
#[path = "mention_run_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "mention_run_cancel_tests.rs"]
mod cancel_tests;
