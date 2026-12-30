//! 멘션 몸통(L2b-2) — [`crate::mention_admit_deps::ThreadLauncher`] 가 멘션마다 띄운 스레드 **안에서** 부르는 것(정본 `runOne`
//! 에서 `runMentionTurn` 까지).
//!
//! 차례: `build_mention_target` → [`read_mention`](묶음 손님으로 정의·가이드·승인·규칙·모델) → [`system_inputs`] →
//! [`CallMaker::call_inputs`] 로 그 멘션의 `CallInputs` 를 **새로** → [`run_mention_guarded`] 만 부른다. deps(`MentionDeps`·
//! `LinkHooks`)는 `run_mention_call` 이 그 안에서 새로 짓는다. 몸통은 멘션 사이에 나누는 값이 러너 수명 것(장부·슬롯 지도·
//! 임대 장부·묶음 손님·스케줄러 고리·짓개)뿐이고, 멘션의 재료(읽은 것·지시문 입력·`CallInputs`)는 이 함수의 지역 값이다
//! (security L2 ④).
//!
//! **정의를 못 읽으면 띄우지 않는다**: 장부에서 그 멘션을 놓고(`Ledger::release` — 시도 기록은 남아 재시도 상한이 그대로
//! 센다, 읽음 처리는 하지 않아 다음 폴이 다시 받는다), 임대·자리·턴 끝을 `Launch::release_holds` 로 한 번 놓는다(자리 놓기·
//! 턴 끝은 스케줄러 고리로 — 정상 길의 `OnceRelease` 와 같은 길). 턴 임대는 아직 받지 않았다.
//!
//! 실제 짓개(하네스·명령 옵션·세션 저장소·채널 이름·기억 — 폴 상태에서 나오는 값)는 L3(`main.rs`) 몫이다.

use std::sync::{Arc, Mutex};

use crate::adapter::AgentHarness;
use crate::mention_admit::Launch;
use crate::mention_call::{CallInputs, Guarded, close_canceled, run_mention_guarded};
use crate::mention_clients::{AgentClients, AgentLink};
use crate::mention_hooks::{LeaseBook, SchedulerHooks};
use crate::mention_inputs::{MentionReads, SystemContext, read_mention, system_inputs};
use crate::mention_ledger::Ledger;
use crate::mention_parts::SystemInputs;
use crate::mention_sched::ChannelScheduler;
use crate::mention_target::{MentionTarget, build_mention_target};
use crate::pty_turn::PtyTurnSink;
use crate::relay_session::SessionHandle;
use crate::turn_attempt_account::{LiveSlot, MentionSlot, MentionSlots};

/// 멘션 하나의 러너 쪽 재료를 짓는다(실물은 L3). 부를 때마다 **새** 값을 돌려준다 — 짓개는 멘션 사이 상태를 쥐지 않는다.
pub trait CallMaker<L: AgentLink, S: PtyTurnSink>: Send + Sync {
    /// 지시문 입력의 러너 쪽 값(채널 이름·기억·하네스 …).
    fn system_context(&self, target: &MentionTarget, reads: &MentionReads) -> SystemContext<'_>;
    /// 그 멘션의 `CallInputs`. `reads`·`system` 은 이 멘션 것이다.
    fn call_inputs<'a>(
        &'a self,
        clients: &'a AgentClients<L>,
        book: &'a LeaseBook,
        target: &MentionTarget,
        reads: MentionReads,
        system: SystemInputs,
    ) -> CallInputs<'a, L, S>;
    /// 멘션 하나의 중계 세션(정본 `mentionTurn.ts` `deps.relay?.openSession`) — 장부가 없는 짓개는 `None`(턴은 관찰
    /// 없이 돈다). 시도마다 계정 칩은 `RelayAttempt::begin` 이 고쳐 알린다.
    fn open_relay(
        &self,
        _slot: &LiveSlot,
        _target: &MentionTarget,
        _harness: AgentHarness,
    ) -> Option<Arc<SessionHandle>> {
        None
    }
}

/// 짓개를 러너가 다른 자리(배치 이름 표 갱신)와 나눠 쥘 수 있게 — `Arc` 로 감싼 짓개도 짓개다.
impl<L: AgentLink, S: PtyTurnSink, M: CallMaker<L, S>> CallMaker<L, S> for Arc<M> {
    fn system_context(&self, target: &MentionTarget, reads: &MentionReads) -> SystemContext<'_> {
        (**self).system_context(target, reads)
    }
    #[allow(clippy::result_large_err)]
    fn call_inputs<'a>(
        &'a self,
        clients: &'a AgentClients<L>,
        book: &'a LeaseBook,
        target: &MentionTarget,
        reads: MentionReads,
        system: SystemInputs,
    ) -> CallInputs<'a, L, S> {
        (**self).call_inputs(clients, book, target, reads, system)
    }
    fn open_relay(
        &self,
        slot: &LiveSlot,
        target: &MentionTarget,
        harness: AgentHarness,
    ) -> Option<Arc<SessionHandle>> {
        (**self).open_relay(slot, target, harness)
    }
}

/// 몸통이 러너 수명 동안 나눠 쥐는 것.
pub struct BodyShared<L: AgentLink, M> {
    pub ledger: Arc<Mutex<Ledger>>,
    pub slots: MentionSlots,
    pub book: Arc<LeaseBook>,
    pub clients: Arc<AgentClients<L>>,
    pub sched: ChannelScheduler,
    pub maker: M,
}

/// 몸통이 어떻게 끝났나.
#[derive(Debug, PartialEq, Eq)]
pub enum BodyEnd {
    /// 돌렸다(`true` 면 패닉했고 `run_mention_guarded` 가 정리했다).
    Ran { panicked: bool },
    /// 정의를 못 읽어 띄우지 않았다 — 장부·임대·자리를 놓았다.
    DefinitionUnreadable,
    /// 띄우기 전 준비(읽기·지시문 입력·짓개)가 패닉했다 — 정의 못 읽음과 같이 놓았다.
    PreparePanicked,
    /// 다시 짓던 준비가 실패했는데 그 사이 사람이 [중단] 했다 — 중단으로 닫았다(다시 띄우지 않는다).
    Canceled,
}

/// 띄우지 않고 끝낼 때의 정리(정의 못 읽음·준비 패닉): 장부에서 그 멘션을 놓고(시도 기록은 남는다, 읽음 처리 없음 — 다음
/// 폴이 다시 받는다), 임대·자리·턴 끝을 `Launch::release_holds` 로 한 번 놓는다(자리·턴 끝은 스케줄러 고리). 패닉하지 않는다.
fn give_back<L: AgentLink, M>(sh: &BodyShared<L, M>, mut launch: Launch) {
    let (lead, key) = (launch.lead_id(), launch.thread_key.clone());
    sh.ledger
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .release(lead, &key);
    let (mut a, mut b) = (sh.sched.clone(), sh.sched.clone());
    launch.release_holds(&mut |k| a.release_slot(k), &mut |k, m| b.turn_ended(k, m));
}

/// 멘션 하나의 몸통. `ThreadLauncher` 의 스레드 안에서 부른다.
///
/// **몸통 전체가 지킴 안이다**(security L3 ①): 띄우기 전 준비(`read_mention`·`system_inputs`·`CallMaker`)는 이 함수의
/// `catch_unwind` 안에서, 띄운 뒤는 [`run_mention_guarded`] 안에서 돈다. 준비가 패닉하면 `Launch` 는 아직 이 함수가 쥐고
/// 있으므로 정의 못 읽음과 같은 정리([`give_back`])를 한다 — 멘션 장부 「도는 중」·턴 자리·턴 끝·임대가 남아 그 스레드가
/// 러너 재시작까지 멈추는 길이 없다.
///
/// **임대 값이 부품과 다르면 이 함수 안에서 다시 짓는다**([`Guarded::Rebuild`]) — 장부의 「도는 중」·임대·자리를 쥔 채다. 놓고 다음 폴에
/// 맡기면 그 사이 물러나는 러너가 이 부름을 기다리지 않고 끝난다. 멘션 자리와 중계 세션도 연 채로 넘겨 그 사이 온 [중단] 을 잃지 않는다.
/// 횟수는 장부([`crate::mention_ledger::REBUILD_FAST_MAX`])가 묶는다.
pub fn run_body<L, S, M>(sh: &BodyShared<L, M>, mut launch: Launch) -> BodyEnd
where
    L: AgentLink + 'static,
    S: PtyTurnSink,
    M: CallMaker<L, S>,
{
    let mut carried: Option<Kept> = None;
    loop {
        match run_once::<L, S, M>(sh, launch, carried.take()) {
            Step::End(end) => return end,
            Step::Again(next) => {
                let (l, kept) = *next;
                launch = l;
                carried = Some(kept);
            }
        }
    }
}

/// 다시 짓는 동안 연 채로 쥔 중계 세션과 멘션 자리. 칸의 차례가 떨구는 차례다(세션 → 자리).
struct Kept {
    relay: Option<Arc<SessionHandle>>,
    /// 그 세션을 연 하네스 — 다시 지은 하네스가 다르면 새 세션을 연다(자리는 그대로).
    harness: AgentHarness,
    slot: MentionSlot,
}

/// 준비가 실패한 끝 — 이어 쥔 자리에 사람의 [중단] 이 와 있으면 중단으로 닫고(놓기만 하면 표지가 자리와 함께 사라져 다음 폴이 다시
/// 띄운다), 아니면 놓고 다음 폴에 맡긴다. 자리는 다 놓은 뒤에 닫힌다.
fn end_unprepared<L: AgentLink, M>(
    sh: &BodyShared<L, M>,
    launch: Launch,
    kept: Option<Kept>,
    end: BodyEnd,
) -> Step {
    if kept
        .as_ref()
        .is_some_and(|k| k.slot.slot().human_canceled())
    {
        close_canceled(&sh.ledger, &sh.book, &sh.clients, launch, sh.sched.clone());
        return Step::End(BodyEnd::Canceled);
    }
    give_back(sh, launch);
    Step::End(end)
}

/// 짓고 돌리기 한 번의 끝.
enum Step {
    End(BodyEnd),
    Again(Box<(Launch, Kept)>),
}

fn run_once<L, S, M>(sh: &BodyShared<L, M>, launch: Launch, kept: Option<Kept>) -> Step
where
    L: AgentLink + 'static,
    S: PtyTurnSink,
    M: CallMaker<L, S>,
{
    let clients: &AgentClients<L> = &sh.clients;
    let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let target = build_mention_target(
            &launch.lead_entry,
            &launch.lead_mention,
            &launch.anchor,
            &launch.bundled,
        )
        // P2a C — 작업 턴이면 작업 id 를 싣는다(세션·작업 폴더·지시문이 `채널/뿌리#작업` 으로 나뉜다).
        .with_turn_key(&launch.thread_key);
        let mut reads = read_mention(clients, &target).ok()?;
        let pick = with_slot_harness(
            sh.book.pick(&target.mention_id),
            clients.rest().slot_harness(&launch.thread_key),
        );
        lease_pick_onto(&mut reads, &pick);
        let system = system_inputs(&reads, &target, sh.maker.system_context(&target, &reads));
        Some(
            sh.maker
                .call_inputs(clients, &sh.book, &target, reads, system),
        )
    }));
    match prepared {
        Ok(Some(inputs)) => {
            let target = build_mention_target(
                &launch.lead_entry,
                &launch.lead_mention,
                &launch.anchor,
                &launch.bundled,
            )
            .with_turn_key(&launch.thread_key);
            let harness = inputs.base.harness;
            let (held, mut relay) = match kept {
                Some(k) => (Some(k.slot), k.relay.filter(|_| k.harness == harness)),
                None => (None, None),
            };
            let end = run_mention_guarded(
                &sh.ledger,
                &sh.slots,
                &sh.book,
                clients,
                launch,
                sh.sched.clone(),
                inputs,
                held,
                |slot| {
                    relay
                        .take()
                        .or_else(|| sh.maker.open_relay(slot, &target, harness))
                },
            );
            match end {
                Guarded::Ended => Step::End(BodyEnd::Ran { panicked: false }),
                Guarded::Panicked => Step::End(BodyEnd::Ran { panicked: true }),
                Guarded::Rebuild(c) => {
                    let c = *c;
                    let kept = Kept {
                        relay: c.relay,
                        harness,
                        slot: c.slot,
                    };
                    Step::Again(Box::new((c.launch, kept)))
                }
            }
        }
        Ok(None) => {
            eprintln!(
                "[mentionScheduler] {}: 정의를 못 읽어 띄우지 않는다 — 장부·임대·자리를 놓는다",
                launch.thread_key
            );
            end_unprepared(sh, launch, kept, BodyEnd::DefinitionUnreadable)
        }
        Err(_) => {
            eprintln!(
                "[mentionScheduler] {}: 띄우기 전 준비가 패닉했다 — 장부·임대·자리를 놓는다",
                launch.thread_key
            );
            end_unprepared(sh, launch, kept, BodyEnd::PreparePanicked)
        }
    }
}

/// X5c — 이 멘션의 임대가 하네스를 실었으면(`lease.harness`) 그 하네스로 짓게 정의의 `harness` 를 갈아 끼운다. 정의와 다른
/// 하네스면 스레드·정의 모델·effort 는 그 하네스 것이 아니므로 비운다(그 하네스의 기본 모델로 돈다). 임대가 없거나 칸이 없으면
/// (옛 서버·`CRED_TIER` off·첫 시도) 아무것도 바꾸지 않는다 — 지금 그대로다.
pub fn lease_harness_onto(
    reads: &mut crate::mention_inputs::MentionReads,
    h: Option<crate::adapter::AgentHarness>,
) {
    let Some(h) = h else { return };
    let def_harness = reads
        .def
        .get("harness")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::adapter::AgentHarness::parse);
    if def_harness == Some(h) {
        return;
    }
    if let Some(o) = reads.def.as_object_mut() {
        o.insert("harness".into(), serde_json::json!(h.as_str()));
        o.remove("model");
        o.remove("effort");
    }
    reads.turn_model.model = None;
    reads.turn_model.effort = None;
    reads.turn_model.source = crate::thread_model::TurnModelSource {
        model: crate::thread_model::AxisSource::Agent,
        effort: crate::thread_model::AxisSource::Agent,
    };
}

/// H6(H0 D5) — 임대가 실은 하네스·모델·effort 로 짓게 한다. 하네스는 [`lease_harness_onto`] 그대로, 그 뒤 임대가 모델·effort 를
/// 실었으면 그 축을 임대 값으로 바꾼다 — 서버가 키 줄 → 같은 하네스 스레드 고정 → 하네스별 기본 → 기본 하네스면 에이전트 설정
/// 순으로 이미 골랐다(H3). 값이 바뀐 축의 출처는 `Agent`(스레드 고정이 진 것)이고, 같으면 출처를 그대로 둔다. 칸이 없는 축은
/// 지금 길(스레드 지정 → 정의, 하네스가 바뀌었으면 그 하네스 기본)이다.
pub fn lease_pick_onto(
    reads: &mut crate::mention_inputs::MentionReads,
    pick: &crate::mention_hooks::LeasePick,
) {
    use crate::thread_model::AxisSource;
    lease_harness_onto(reads, pick.harness);
    let tm = &mut reads.turn_model;
    if let Some(m) = &pick.model
        && tm.model.as_ref() != Some(m)
    {
        tm.model = Some(m.clone());
        tm.source.model = AxisSource::Agent;
    }
    if let Some(e) = &pick.effort
        && tm.effort.as_ref() != Some(e)
    {
        tm.effort = Some(e.clone());
        tm.source.effort = AxisSource::Agent;
    }
}

/// H4 — 임대가 아직 하네스를 싣지 않았으면(첫 시도는 임대가 argv 를 지은 **뒤에** 온다) 턴 칸 답에 풀과 같이 실려 온 줄
/// 하네스로 짓는다. 오퍼레이터는 서버 기동 답(임대 고르기와 같은 함수)의 하네스를 실으므로, 임대 하네스와 어긋나 다시 짓는
/// 일이 대부분 사라지고, 계정 축(C1b codex 집 고르기)도 그 하네스로 바로 들어간다. 임대 하네스가 있으면 그것이 이긴다(정본).
/// 모델·effort 는 임대 것만 쓴다 — 칸 답은 모델을 싣지 않는다(하네스가 바뀌면 그 하네스 기본으로 짓고, 임대 모델이 다르면 다시 짓는다).
pub fn with_slot_harness(
    mut pick: crate::mention_hooks::LeasePick,
    slot: Option<crate::adapter::AgentHarness>,
) -> crate::mention_hooks::LeasePick {
    if pick.harness.is_none() {
        pick.harness = slot;
    }
    pick
}

/// `ThreadLauncher` 에 넘길 몸통 닫개.
pub fn body_fn<L, S, M>(sh: Arc<BodyShared<L, M>>) -> impl Fn(Launch, &str) + Send + Sync + 'static
where
    L: AgentLink + Send + Sync + 'static,
    S: PtyTurnSink + 'static,
    M: CallMaker<L, S> + 'static,
{
    move |launch: Launch, _mention_id: &str| {
        let _ = run_body::<L, S, M>(&sh, launch);
    }
}

#[cfg(test)]
#[path = "mention_body_tests.rs"]
mod tests;
