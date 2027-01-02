//! `run_mention` 호출 자리(C1) — 멘션 하나를 실제로 돌리는 입구. 손님은 **에이전트 묶음([`AgentClients`])에서만** 꺼낸다.
//!
//! - deps(`MentionDeps` → [`LinkHooks`] → [`OnceRelease`])는 이 함수 한 번에 하나 짓고 이 함수 안에서 떨군다. 정상 길은
//!   `run_one` 이 슬롯·턴 끝·(결말이 놓는 갈래면) 임대 끝을 부르고, 패닉 길은 풀림 중 deps 가 떨어질 때 남은 것만 부른다(각 한 번).
//! - 턴 임대는 러너 수명의 [`LeaseBook`] 이 쥔다(정본 `secretLeases`). 재시도 갈래는 놓지 않으므로 다음 호출이 장부의 임대를
//!   그대로 쓴다(다시 발급 청하지 않음 — 서버는 멘션당 한 번만 준다).
//! - 턴(`PtyTurnAttempt`)의 서버 길: 턴 열쇠 REST·임대 끝 알림은 [`AgentClients::attempt_base`], 준비는
//!   [`AgentClients::prepare_io`], 감시 루프는 [`mention_watch_loop`](그 멘션 슬롯), 턴 뒤 IO 는 [`AgentClients::after_turn`].
//!   이 넷은 이 함수가 지어 [`BundleParts`] 로 넘긴다 — 부르는 쪽(`build_parts`)은 손님 없는 재료(지시문·명령·결과 접기·
//!   마운트)만 채운다.
//! - 중계 세션은 `open_relay` 가 그 멘션 슬롯으로 연다. 턴은 그 세션의 공유 복제를 쥔다(떨굼 차례 턴 → 세션 → 자리).
//!
//! 아직 부르는 곳이 없다(스케줄러 고리는 C5). B4-5 스위치는 꺼져 있다.

use std::sync::{Arc, Mutex};

use crate::mention_admit::Launch;
use crate::mention_clients::{AgentClients, AgentLink};
use crate::mention_deps::{LaneFn, MentionDeps, MentionHooks};
use crate::mention_hooks::{LeaseBook, LinkHooks, SchedulerHooks};
use crate::mention_ledger::Ledger;
use crate::mention_parts::{AfterCtx, AfterFn, MentionParts, WatchLoopFn};
use crate::mention_run::{Carried, run_mention_held, settle_canceled};
use crate::mention_sched::OnceRelease;
use crate::mention_target::build_mention_target;
use crate::mention_watch::{MentionWatchInputs, mention_watch_loop};
use crate::pty_turn::PtyTurnSink;
use crate::relay_session::SessionHandle;
use crate::turn_after::SilentSaid;
use crate::turn_attempt::TurnSecrets;
use crate::turn_attempt_account::{LiveSlot, MentionSlot, MentionSlots};
use crate::turn_attempt_fold::AfterInputs;
use crate::turn_attempt_run::{AttemptBase, PtyTurnAttempt};
use crate::turn_prepare_io::McpPrepareIo;
use crate::turn_success::AfterTurnPlan;
use serde_json::Value;

/// 턴 뒤 IO 재료(손님 없음) — 계획·입력·마지막 말 읽개. 손님은 이 함수가 묶음에서 붙인다.
pub struct AfterData {
    pub plan: AfterTurnPlan,
    pub inputs: OwnedAfterInputs,
    /// 통지에 인용할 마지막 말(판정·통지 함수가 가린다).
    pub last_said: Option<String>,
}

/// 보고처 약속 소유본(예약 깨움 턴·보고처 있는 부름 결말 턴) — **그 멘션의** 깨움 줄에서만 짓는다(`mention_inputs::report_promise`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedPromise {
    pub kind: crate::turn_report::PromiseKind,
    pub report_to: crate::mention_scheduler::WakeReportTo,
    pub base_seq: i64,
    pub scheduled_turn_id: Option<String>,
    pub reason: String,
}

/// [`AfterInputs`] 의 소유본.
#[derive(Clone, Debug)]
pub struct OwnedAfterInputs {
    pub key: String,
    pub me_id: String,
    pub channel_id: String,
    pub anchor: Option<String>,
    pub mention_id: String,
    pub caller: crate::turn_notice::NudgeCaller,
    pub proxy_head: String,
    pub record_proxy: bool,
    pub wake_reason: String,
    pub background_wait_ms: u64,
    pub turn_start_seq: i64,
    pub turn_id: String,
    pub promise: Option<OwnedPromise>,
}

impl OwnedAfterInputs {
    pub fn view(&self) -> AfterInputs<'_> {
        AfterInputs {
            key: &self.key,
            me_id: &self.me_id,
            channel_id: &self.channel_id,
            anchor: self.anchor.as_deref(),
            mention_id: &self.mention_id,
            caller: self.caller,
            proxy_head: &self.proxy_head,
            record_proxy: self.record_proxy,
            wake_reason: &self.wake_reason,
            background_wait_ms: self.background_wait_ms,
            turn_start_seq: self.turn_start_seq,
            turn_id: &self.turn_id,
            promise: self
                .promise
                .as_ref()
                .map(|p| crate::turn_attempt_fold::PromiseInputs {
                    kind: p.kind,
                    report_to: &p.report_to,
                    base_seq: p.base_seq,
                    scheduled_turn_id: p.scheduled_turn_id.as_deref(),
                    reason: &p.reason,
                }),
        }
    }
}

/// 턴 뒤 재료를 짓는다 — 그 시도의 사실(`AfterCtx`)과 턴 뒤에 다시 읽은 앵커 스레드(시작 seq 뒤)를 받는다. 실물은
/// [`crate::turn_after_source::after_source`].
pub type AfterSource<'a> = Box<dyn FnMut(&AfterCtx, &[Value]) -> AfterData + 'a>;

/// 이 함수가 묶음에서 지어 넘기는 몫.
pub struct BundleParts<'a, L: AgentLink> {
    pub io: McpPrepareIo<'a, L>,
    pub after: AfterFn<'a>,
    pub watch_loop: WatchLoopFn<'a>,
    pub slot: LiveSlot,
}

/// 부르는 쪽이 손님 없는 재료로 `MentionParts` 를 짓는다.
pub type BuildParts<'a, L, S> =
    Box<dyn FnOnce(BundleParts<'a, L>) -> MentionParts<'a, McpPrepareIo<'a, L>, S> + 'a>;

/// 멘션 하나의 러너 재료(손님 없음).
pub struct CallInputs<'a, L: AgentLink, S: PtyTurnSink> {
    pub key: String,
    pub lane: LaneFn<'a>,
    pub now: fn() -> u64,
    pub claim_holder: Option<&'a str>,
    pub log: &'a dyn Fn(&str),
    pub watch: MentionWatchInputs<'a>,
    pub after: AfterSource<'a>,
    pub build_parts: BuildParts<'a, L, S>,
    /// 턴 열쇠 등록 가능 여부·상태 폴더·MCP 설정·러너 env·PAT(`AttemptBase` 의 손님 아닌 칸).
    pub base: BaseInputs<'a>,
}

/// `AttemptBase` 의 손님 아닌 칸.
pub struct BaseInputs<'a> {
    pub harness: crate::adapter::AgentHarness,
    /// H6 — 부품을 지은 모델·effort(임대 대조용). 없으면 모델 대조를 하지 않는다.
    pub built_model: Option<crate::mention_deps::BuiltModel>,
    pub can_register_turn_keys: bool,
    pub state_dir: &'a std::path::Path,
    pub mcp_config_path: &'a std::path::Path,
    pub runner_env: &'a std::collections::BTreeMap<String, String>,
    pub pat: &'a str,
    /// API 키 연결(lane) — 있으면 시도마다 턴 MCP 계획 앞에서 lane env 를 받는다(정본 `deps.providerEnv`, L3c-3d2).
    pub lane: Option<&'a dyn crate::turn_lane_first::LaneSource>,
}

/// 멘션 하나를 돌린다. 👀·💬 달기가 곁 스레드에서 돌 수 있게 범위 하나를 열고 그 안에서 몸통을 돌린다 — 범위는 몸통이
/// 끝나고(가드가 💬 를 뗀 뒤) 닫힌다.
#[allow(clippy::too_many_arguments, clippy::result_large_err)]
pub fn run_mention_call<'a, L, S, H>(
    ledger: &Mutex<Ledger>,
    slots: &MentionSlots,
    book: &'a LeaseBook,
    clients: &'a AgentClients<L>,
    launch: Launch,
    sched: H,
    i: CallInputs<'a, L, S>,
    held: Option<MentionSlot>,
    open_relay: impl FnOnce(&LiveSlot) -> Option<Arc<SessionHandle>>,
) -> Option<Carried<Option<Arc<SessionHandle>>>>
where
    L: AgentLink + 'a,
    S: PtyTurnSink + 'a,
    H: SchedulerHooks,
{
    std::thread::scope(|reactions| {
        run_mention_call_in(
            reactions, ledger, slots, book, clients, launch, sched, i, held, open_relay,
        )
    })
}

#[allow(clippy::too_many_arguments, clippy::result_large_err)]
fn run_mention_call_in<'scope, 'a: 'scope, L, S, H>(
    reactions: &'scope std::thread::Scope<'scope, '_>,
    ledger: &Mutex<Ledger>,
    slots: &MentionSlots,
    book: &'a LeaseBook,
    clients: &'a AgentClients<L>,
    launch: Launch,
    sched: H,
    i: CallInputs<'a, L, S>,
    held: Option<MentionSlot>,
    open_relay: impl FnOnce(&LiveSlot) -> Option<Arc<SessionHandle>>,
) -> Option<Carried<Option<Arc<SessionHandle>>>>
where
    L: AgentLink + 'a,
    S: PtyTurnSink + 'a,
    H: SchedulerHooks,
{
    let target = build_mention_target(
        &launch.lead_entry,
        &launch.lead_mention,
        &launch.anchor,
        &launch.bundled,
    )
    .with_turn_key(&launch.thread_key);
    let note_cause = target.mention_id.clone();
    let log = i.log;
    // 👀(받음)·💬(진행 중): 멘션을 집은 **즉시** 곁 스레드에 맡긴다 — 턴 임대·준비는 그 왕복을 기다리지 않는다.
    // 가드는 이 함수가 끝날 때(정상·실패·패닉) 달기를 기다린 뒤 💬 를 뗀다(정본 `finally` 의 removeReaction).
    let _working =
        crate::turn_reactions::TurnReactions::start(reactions, clients.mcp(), &target, log);
    let hooks = LinkHooks::new(
        clients.operator(),
        book,
        OnceRelease::new(
            sched,
            &launch.thread_key,
            launch.slot_held,
            &target.mention_id,
        ),
        i.key.clone(),
        i.now,
    )
    .with_thread(&launch.thread_key);
    // 이 멘션의 deps — 이 함수 안에서만 산다(정상·패닉 모두 여기서 떨어진다).
    let lease_key = launch.thread_key.clone();
    let mut deps = MentionDeps::new(
        clients
            .link_io(
                i.claim_holder,
                Some(&lease_key),
                Some(i.base.harness),
                i.log,
            )
            .with_built_model(i.base.built_model.clone()),
        hooks,
        target.channel_id.clone(),
        Some(target.thread_root_id.clone()),
        target.mention_id.clone(),
        i.lane,
    )
    .with_subscription(i.base.harness, i.base.lane.is_some());
    let CallInputs {
        watch,
        mut after,
        build_parts,
        base,
        ..
    } = i;
    run_mention_held(
        ledger,
        &mut deps,
        slots,
        launch,
        held,
        open_relay,
        move |slot: LiveSlot, relay: &Option<Arc<SessionHandle>>| {
            let (ch, root) = (target.channel_id.clone(), target.thread_root_id.clone());
            let after_fn: AfterFn<'a> = Box::new(move |s: &TurnSecrets, a: &AfterCtx| {
                // 정본 `readThread(channelId, anchor, turnStartSeq)` 를 턴으로 좁힌 묻기 — 묶음 손님으로. 못 읽으면 턴 뒤 IO 를 접는다(best-effort,
                // 정본은 로그만 남기고 턴을 실패로 만들지 않는다).
                // 스레드를 쪽으로 읽지 않고 「이 턴이 쓴 글」을 서버에 묻는다 — 첫 쪽(30줄) 밖의 발화를 침묵으로 보지 않게.
                let rows = match clients.mcp().read_turn_posts(
                    &ch,
                    Some(&root),
                    a.ctx.turn_start_seq,
                    &a.ctx.turn_id,
                    crate::turn_prepare_io::THREAD_PAGE,
                ) {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("[mentionTurn] 턴 뒤 발화 확인 실패(통지 생략) — {e}");
                        return Ok(());
                    }
                };
                // 묻기는 이 스레드로 했지만, 섞여 와도 이 스레드 글만 센다(준비 쪽 #2061·#2062 와 짝).
                let rows: Vec<Value> = rows
                    .into_iter()
                    .filter(|m| crate::turn_prepare::in_thread(m, &ch, &root))
                    .collect();
                let d = after(a, &rows);
                let inputs = d.inputs.view();
                let said = d.last_said;
                let said2 = said.clone();
                let (screen_ended, screen_said, harness_said, declared_done) = (
                    a.screen_ended,
                    a.screen_said.clone(),
                    a.screen_record_said.clone(),
                    a.screen_record_done,
                );
                clients.after_turn(
                    &d.plan,
                    s,
                    &inputs,
                    Box::new(move || said.clone()),
                    Box::new(move || SilentSaid {
                        declared_done,
                        ..silent_said_of(
                            said2.clone(),
                            screen_ended,
                            screen_said.clone(),
                            harness_said.clone(),
                        )
                    }),
                )
            });
            let mut parts = build_parts(BundleParts {
                io: clients.prepare_io(),
                after: after_fn,
                watch_loop: mention_watch_loop(clients, watch, slot.clone()),
                slot,
            });
            // 시도마다 그 시도의 기록 경로를 장부에 적는다(정본 `noteTranscript`) — 결말이 끝 알림 전에 가린다. 경로는 그 시도의
            // 세션 id·계정 폴더(`OutcomeCtx.ctx`)로 찾는다. 결과 접기는 띄운 시도마다 한 번 불린다.
            let fold = std::mem::replace(
                &mut parts.outcome,
                Box::new(|_, _, _, _, _| Err(crate::turn_policy::AttemptError::default())),
            );
            parts.outcome = noting_outcome(
                book,
                note_cause.clone(),
                NoteHomes {
                    harness: parts.harness,
                    home: parts.home.clone(),
                    omp_home: parts.omp_home.clone(),
                    codex_home: parts.codex_home.clone(),
                    pi_home: parts.turn_pi_home_of(),
                },
                fold,
            );
            let ab: AttemptBase<'a, L, crate::mention_clients::KeepMentionLease> = clients
                .attempt_base(
                    base.harness,
                    base.can_register_turn_keys,
                    base.state_dir,
                    base.mcp_config_path,
                    base.runner_env,
                    base.pat,
                );
            let turn = PtyTurnAttempt::new(ab, parts);
            let turn = match base.lane {
                Some(l) => turn.with_lane(l),
                None => turn,
            };
            match relay {
                Some(r) => turn.with_relay(Arc::clone(r)),
                None => turn,
            }
        },
    )
}

/// 기록 찾기에 쓰는 멘션 단위 홈(계정 폴더는 시도 문맥에서 온다).
pub struct NoteHomes {
    pub harness: crate::adapter::AgentHarness,
    pub home: std::path::PathBuf,
    pub omp_home: Option<std::path::PathBuf>,
    pub codex_home: Option<std::path::PathBuf>,
    /// 이 멘션의 pi 홈(lane 이면 스레드 홈) — 기록 찾기가 이 안의 `sessions/` 만 본다.
    pub pi_home: Option<std::path::PathBuf>,
}

/// 결과 접기를 감싸 시도마다 **그 시도의** 기록 경로(세션 id·계정 폴더 = `OutcomeCtx.ctx`)를 임대 장부에 적는다(정본
/// `noteTranscript`). 결말이 끝 알림 전에 이 경로들을 가린다.
#[allow(clippy::result_large_err)]
pub fn noting_outcome<'a>(
    book: &'a LeaseBook,
    cause: String,
    h: NoteHomes,
    mut fold: crate::mention_parts::OutcomeFn<'a>,
) -> crate::mention_parts::OutcomeFn<'a> {
    Box::new(move |attempted, secrets, live, end, o| {
        let homes = crate::turn_launch::TranscriptHomes {
            claude_config_dir: o.ctx.claude_config_dir.as_deref(),
            home: Some(&h.home),
            omp_home: h.omp_home.as_deref(),
            codex_home: h.codex_home.as_deref(),
            pi_home: h.pi_home.as_deref(),
            opencode_home: o.ctx.opencode_home.as_deref(),
        };
        let sid = o.ctx.session_id.as_deref();
        let window = crate::late_records::TurnWindow {
            session_id: sid,
            cwd: o.ctx.workspace_dir.as_deref(),
            since_ms: o.ctx.turn_started_at_ms,
        };
        for r in crate::late_records::find(&cause, h.harness, homes, window) {
            book.note_late_record(&cause, r);
        }
        book.note_needles(&cause, secrets.needles());
        let (_, paths) = crate::turn_launch::transcript_record_paths(h.harness, sid, homes);
        for p in paths {
            crate::cleanup_report::on_transcript(&cause, &p);
            book.note_transcript(&cause, p);
        }
        fold(attempted, secrets, live, end, o)
    })
}

/// [`run_mention_guarded`] 의 끝.
pub enum Guarded {
    /// 돌렸고 다 놓았다.
    Ended,
    /// 임대 값으로 부품을 다시 지어 이어야 한다 — 놓은 것이 없다.
    Rebuild(Box<Carried<Option<Arc<SessionHandle>>>>),
    /// 패닉했고 정리했다.
    Panicked,
}

/// [`run_mention_call`] 을 패닉에서 지킨다(C5 스케줄러가 부른다). 패닉이면 `run_one` 이 못 간 정리를 한다: 장부(멘션 장부)에서
/// 그 멘션을 놓고, 임대 장부에 남았으면(이미 `LinkHooks` 패닉 Drop 이 놓았으면 없다) 박동을 멈추고 기록을 가린 뒤 끝을 알린다
/// — 끝난 멘션의 박동이 계속 늘리지 않게. 이 함수 자체는 패닉하지 않는다(독 든 잠금은 `into_inner`).
#[allow(clippy::too_many_arguments, clippy::result_large_err)]
pub fn run_mention_guarded<'a, L, S, H>(
    ledger: &Mutex<Ledger>,
    slots: &MentionSlots,
    book: &'a LeaseBook,
    clients: &'a AgentClients<L>,
    launch: Launch,
    sched: H,
    i: CallInputs<'a, L, S>,
    held: Option<MentionSlot>,
    open_relay: impl FnOnce(&LiveSlot) -> Option<Arc<SessionHandle>>,
) -> Guarded
where
    L: AgentLink + 'a,
    S: PtyTurnSink + 'a,
    H: SchedulerHooks,
{
    let lead = launch.lead_id();
    let thread_key = launch.thread_key.clone();
    let cause = build_mention_target(
        &launch.lead_entry,
        &launch.lead_mention,
        &launch.anchor,
        &launch.bundled,
    )
    .mention_id;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_mention_call(
            ledger, slots, book, clients, launch, sched, i, held, open_relay,
        )
    }));
    match r {
        Ok(None) => return Guarded::Ended,
        Ok(Some(c)) => return Guarded::Rebuild(Box::new(c)),
        Err(_) => {}
    }
    if book.release(&cause) {
        crate::mention_hooks::LeaseHandoff::lease_ended(clients.operator(), &cause);
    }
    ledger
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .release(lead, &thread_key);
    eprintln!("[mentionScheduler] {thread_key}: 멘션 실행이 패닉했다 — 장부를 정리했다");
    Guarded::Panicked
}

/// 다시 짓던 준비가 실패했는데 그 사이 사람이 [중단] 했다 — 띄우지 않고 중단으로 닫는다(「중단했다」 글·읽음·턴 임대 놓기, 그 뒤
/// 장부·스레드 임대·자리·턴 끝을 한 번씩). 재료(`CallInputs`)가 없을 때의 길이라 계정 축도 임대 청하기도 없다. 패닉하지 않는다.
pub fn close_canceled<L, H>(
    ledger: &Mutex<Ledger>,
    book: &LeaseBook,
    clients: &AgentClients<L>,
    mut launch: Launch,
    sched: H,
) where
    L: AgentLink,
    H: SchedulerHooks,
{
    let (lead, tried) = (launch.lead_id(), launch.tried);
    let thread_key = launch.thread_key.clone();
    let target = build_mention_target(
        &launch.lead_entry,
        &launch.lead_mention,
        &launch.anchor,
        &launch.bundled,
    );
    let mut sched = OnceRelease::new(sched, &thread_key, launch.slot_held, &target.mention_id);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let log = |line: &str| eprintln!("[mentionScheduler] {thread_key}: {line}");
        let mut hooks = LinkHooks::new(
            clients.operator(),
            book,
            NoSched,
            thread_key.clone(),
            crate::call_maker::now_u64,
        );
        // 앞 시도가 받은 임대를 이 결말이 놓게 잇는다.
        let _ = hooks.prior_lease(&target.mention_id);
        let mut deps = MentionDeps::new(
            clients.link_io(None, Some(&thread_key), None, &log),
            hooks,
            target.channel_id.clone(),
            Some(target.thread_root_id.clone()),
            target.mention_id.clone(),
            Box::new(|_: &str, _: &str| Vec::new()),
        );
        let mut l = ledger.lock().unwrap_or_else(|p| p.into_inner());
        settle_canceled(&mut l, &mut deps, lead, tried);
    }));
    if r.is_err() {
        eprintln!("[mentionScheduler] {thread_key}: 중단으로 닫다가 패닉했다 — 장부를 정리한다");
    }
    ledger
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .release(lead, &thread_key);
    // 자리 놓기 → 턴 끝(정본 차례). 두 클로저가 같은 고리를 빌리지 않게 턴 끝은 따로 부른다.
    let mut ended = None;
    launch.release_holds(&mut |k| sched.release_slot(k), &mut |k, m| {
        ended = Some((k.to_string(), m.to_string()));
    });
    if let Some((k, m)) = ended {
        sched.turn_ended(&k, &m);
    }
}

/// 결말만 내는 자리의 빈 스케줄러 고리 — 자리·턴 끝은 [`close_canceled`] 가 직접 놓는다.
struct NoSched;

impl SchedulerHooks for NoSched {
    fn notice_fenced(&mut self, _thread_key: &str) {}
    fn turn_outcome(&mut self, _ok: bool) {}
    fn stop_requested(&mut self, _at: &str) {}
    fn executable_missing(&mut self) {}
    fn release_slot(&mut self, _thread_key: &str) {}
    fn turn_ended(&mut self, _thread_key: &str, _mention_id: &str) {}
}

#[cfg(test)]
#[path = "mention_call_tests.rs"]
mod tests;

/// 정본 `recordSaid ?? harnessSaid ?? end.screenSaid` 와 `screenAnswer`·`screenEnded` 고르기 — 기록이 말해 주면 그것이 끝말이고
/// 화면 답·화면 끝은 싣지 않는다. 기록이 말이 없을 때만 화면으로 안 끝과 그 답을 싣는다(에이전트가 부른 턴은 그 답을 옮긴다).
pub fn silent_said_of(
    record_said: Option<String>,
    screen_ended: bool,
    screen_said: Option<String>,
    harness_said: Option<String>,
) -> SilentSaid {
    let record_said = record_said.filter(|s| !s.is_empty());
    let no_record = record_said.is_none();
    // 화면으로 끝을 안 하네스의 자체 기록 끝말 — 화면 답보다 먼저 옮긴다(화면 답 추출은 `</div>` 같은 줄을 경로로 보고 버린다).
    let harness_said = harness_said.filter(|s| no_record && !s.trim().is_empty());
    SilentSaid {
        last_said: record_said
            .or_else(|| harness_said.clone())
            .or_else(|| screen_said.clone()),
        screen_answer: if no_record { screen_said } else { None },
        record_answer: harness_said,
        screen_ended: no_record && screen_ended,
        declared_done: false,
    }
}
