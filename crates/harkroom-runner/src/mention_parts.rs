//! 대상별 `AttemptParts` 실물 — `MentionParts`. 앞 조각들을 한 struct 로 잇는다.
//!
//! - `prepare`: [`AttemptAccount::of`] → [`prepare_turn`](기록·세션·스레드·부른 글·턴 프롬프트) + [`turn_wake_of`] →
//!   [`write_turn_system_prompt`](0600·링크 안 따라감) → [`AttemptPrep`](기록 찾기 자리는 이 시도 계정 폴더).
//! - 명령: [`MentionParts::command_for`] = [`attempt_command_for_account`](시도 칸 → 계정 폴더 마지막).
//! - `spawn`: 그 명령으로 [`spawn_pty_turn`]. sink 는 `WatchSink(DeliveredSink(안쪽))`, 중계 세션이 있으면 `RelaySink` 로
//!   한 겹 더. 턴 프롬프트는 주입 글(`inject.text`)로만 간다.
//! - `outcome`·`after`·`mount_secrets`: 부르는 쪽이 넣은 닫개(`fold_outcome`·`run_after_turn`·임대 마운트)에 넘긴다.
//!   `outcome` 은 감시 자리의 끝 상태 사본을 받는다.
//! - `bind_live`: 멘션 슬롯([`LiveSlot`]), `account_ranks`: [`account_ranks`](순번만).
//!
//! - 감시 루프: `spawn` 이 PTY 를 도는 동안 [`run_beside`] 로 옆 스레드에서 `watch_loop` 을 돈다 — 그 시도의 자리와 감시 목록으로.
//!
//! B4-5 스위치는 이 조각 밖이다.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::account_assign::ClaudeAccount;
use crate::memory_pin::MemoryContext;
use crate::mention_run::TurnOk;
use crate::mention_target::MentionTarget;
use crate::prompt_system::{ApiOpts, MergeApproved, MergeOpts, PermissionOpts, SystemPromptOpts};
use crate::prompt_turn::TurnClock;
use crate::pty_turn::{InjectPrompt, PtyTurnOptions, PtyTurnSink};
use crate::session_store::SessionStore;
use crate::turn_assemble::{DeliveredSink, PtyTurnArgs, spawn_pty_turn};
use crate::turn_attempt::{Attempted, TurnSecrets};
use crate::turn_attempt_account::{
    AttemptAccount, LaneSnapshot, LiveSlot, account_ranks as ranks_of,
};
use crate::turn_attempt_live::LiveTurn;
use crate::turn_attempt_relay::RelaySink;
use crate::turn_attempt_run::{AttemptParts, AttemptPrep, OwnedHomes, SpawnArgs};
use crate::turn_command::TurnCommandOptions;
use crate::turn_end::EndState;
use crate::turn_launch_io::SecretMountError;
use crate::turn_parts::{attempt_command_for_account, turn_wake_of, write_turn_system_prompt};
use crate::turn_policy::AttemptError;
use crate::turn_prep::AccountAxis;
use crate::turn_prepare::{PrepareInput, PrepareIo, Prepared, prepare_turn};
use crate::turn_probe_records::NoticeSecrets;
use crate::turn_run::PtyOut;
use crate::turn_watch::{Watch, WatchSink};

/// 준비 실패 문장(종류만).
pub const PREPARE_FAILED: &str = "턴을 준비하지 못했다(스레드 읽기 또는 지시문 파일)";

/// 지시문 재료(서버에서 읽어 둔 것).
pub struct SystemInputs {
    pub handle: String,
    pub channel_name: String,
    pub instructions: String,
    pub guide: String,
    pub memory: MemoryContext,
    pub read_only: bool,
    /// 턴 예산(없으면 예산 문장을 뺀다).
    pub turn_budget_ms: Option<u64>,
    /// 머지 절(없으면 뺀다).
    pub merge: Option<MergeInputs>,
    /// 권한 요청 절(없으면 뺀다).
    pub permissions: Option<PermissionInputs>,
    /// 외부 API 절(없으면 뺀다).
    pub api: Option<ApiInputs>,
    pub secret_create: bool,
    /// API 키 레인의 모델 ID.
    pub lane_model: Option<String>,
    /// 이 턴에 싣지 못한 MCP 서버([`crate::mcp_away::left_out`]).
    pub mcp_left_out: Vec<String>,
}

/// 머지 절 재료(정본 `merge`).
#[derive(Clone, Debug, Default)]
pub struct MergeInputs {
    pub operator_bin: String,
    pub repos: Vec<String>,
    pub approved: Vec<MergeApproved>,
}

/// 권한 요청 절 재료(정본 `permissions`).
#[derive(Clone, Debug, Default)]
pub struct PermissionInputs {
    pub tool_allows: Vec<String>,
    /// 이 에이전트의 모든 채널 승인 규칙의 합(서버 `reach`, 안전한 것만). `None` = 옛 서버 — codex 규칙 파일을 쓰지 않는다.
    pub reach: Option<Vec<String>>,
    pub command_hook: bool,
    pub exact_shell_only: bool,
    pub new_posts_hook: bool,
}

/// 외부 API 절 재료(정본 `api`).
#[derive(Clone, Debug, Default)]
pub struct ApiInputs {
    pub operator_bin: String,
    pub connectors: Vec<String>,
    pub delegatable: Vec<String>,
}

impl SystemInputs {
    /// 정본 `buildSystemPrompt` 의 opts.
    pub fn opts(&self) -> SystemPromptOpts<'_> {
        SystemPromptOpts {
            handle: &self.handle,
            channel_name: &self.channel_name,
            instructions: &self.instructions,
            guide: &self.guide,
            memory: &self.memory,
            turn_budget_ms: self.turn_budget_ms,
            merge: self.merge.as_ref().map(|m| MergeOpts {
                operator_bin: &m.operator_bin,
                repos: &m.repos,
                approved: &m.approved,
            }),
            permissions: self.permissions.as_ref().map(|p| PermissionOpts {
                tool_allows: &p.tool_allows,
                command_hook: p.command_hook,
                exact_shell_only: p.exact_shell_only,
                new_posts_hook: p.new_posts_hook,
                judge: crate::turn_rules::LaneJudge::Off,
            }),
            api: self.api.as_ref().map(|a| ApiOpts {
                operator_bin: &a.operator_bin,
                connectors: &a.connectors,
                delegatable: &a.delegatable,
            }),
            secret_create: self.secret_create,
            lane_model: self.lane_model.as_deref(),
            mcp_left_out: &self.mcp_left_out,
            read_only: self.read_only,
        }
    }
}

/// 감시 루프가 받는 **이 시도의** 문맥 — 시도마다 바뀌는 값은 모두 여기로 인자로 온다(security ②-3c 조건 ①). 루프·짓개는
/// 이 값을 바깥에 붙잡아 두지 않는다.
#[derive(Clone, Debug, Default)]
pub struct LoopCtx {
    pub turn_id: String,
    /// 이 시도가 이어 쓰는(또는 새로 여는) 하네스 세션 id. 첫 턴은 모를 수 있다.
    pub session_id: Option<String>,
    /// 이 턴의 작업 폴더.
    pub workspace_dir: Option<PathBuf>,
    /// 띄운 시각(정본 `turnStartedAtMs`) — 기록은 이 뒤 것만 본다.
    pub turn_started_at_ms: i64,
    /// 이 턴에 먹인 스레드의 마지막 seq(정본 `turnStartSeq`) — 내 발화는 이 뒤 글만 센다.
    pub turn_start_seq: i64,
    /// **이 시도의** 계정 폴더(`AttemptAccount::config_dir`) — 기록 읽개는 이 폴더만 본다(#2039 와 같은 경계).
    pub claude_config_dir: Option<PathBuf>,
    /// **이 시도의** opencode·kilo 격리 홈(H11c-2 B2 — 풀 계정이면 그 계정 홈). 기록 조회는 이 홈에 묻는다. 그 밖은 `None`.
    pub opencode_home: Option<PathBuf>,
    /// **이 시도의** pi 홈(H11c-2 B3 — 풀 계정이면 그 계정 홈). 풀 계정으로 돌지 않으면 `None`(탐침은 멘션의 pi 홈을 쓴다).
    pub pi_home: Option<PathBuf>,
    /// **이 시도의** 「턴이 끝났다」 신호 — 시도마다 새로 짓는다. [`run_beside`] 가 PTY 턴이 끝날 때(정상·패닉 모두) 세운다.
    pub ended: Arc<AtomicBool>,
}

/// 정본 `confirmDelivery.withinMs` 기본값 — 주입 뒤 이만큼 증거가 없으면 개행을 한 번 더 친다.
pub const CONFIRM_DELIVERY_WITHIN_MS: u64 = 15_000;

/// 이 시도의 PTY 옵션(정본 `mentionTurn.ts` 가 `runTurn` 에 넘기는 값):
/// - `cwd` = 그 기록의 작업 폴더(`rec.workspaceDir`). 비었거나 상대 경로면 `Err` — 띄우지 않는다. pi·omp 의 턴 집(정본
///   `plan.cwd ?? rec.workspaceDir`)은 계획(`PtyPlan`)이 아직 `cwd` 를 나르지 않아 후속 PR 몫이다.
/// - `timeout_ms` = TUI 면 0(무기한 — 시한은 무발화 시계), 아니면 `turn_timeout_ms`.
/// - `inject` = TUI 면 이 시도의 프롬프트와 어댑터 표의 준비 표지(`injection_facts_for`), 아니면 없음(`exec` 은 stdin 이 프롬프트).
/// - 크기·유예·묶음·기록 자리는 `base`(정본 기본값) 그대로.
pub fn attempt_pty_options(
    base: PtyTurnOptions,
    harness: crate::adapter::AgentHarness,
    workspace_dir: &str,
    prompt: String,
    turn_timeout_ms: u64,
) -> Result<PtyTurnOptions, &'static str> {
    let cwd = PathBuf::from(workspace_dir);
    crate::pty_turn::check_spawn_cwd(&cwd)?;
    let tui =
        crate::adapter::uses_tui_for_mention(harness).map_err(|_| "이 하네스는 어댑터가 없다")?;
    let inject = if tui {
        let facts = crate::adapter::injection_facts_for(harness)
            .map_err(|_| "이 하네스는 어댑터가 없다")?;
        let mut i = InjectPrompt {
            text: prompt,
            ready_pattern: Some(facts.ready_pattern.clone()),
            unsent_hint: facts.unsent_hint.cloned(),
            ..InjectPrompt::default()
        };
        if let Some(ms) = facts.ready_min_ms {
            i.ready_min_ms = ms;
        }
        // grok 의 준비 표시(토큰 수)는 화면 맨 위에 있다.
        if crate::adapter::uses_grok_home(harness) {
            i.ready_scan_bytes = crate::pty_turn::FULL_SCREEN_SCAN_BYTES;
        }
        // 사람을 부를 수 있다(정본 `onAttention: callHuman`) — 준비 대기가 확인 창·선택 화면에서 실패로 접히지 않고 사람을 부른다.
        i.attention = true;
        // 주입이 먹혔는지 잰다(정본 `confirmDelivery`, 기본 `withinMs` 15초) — 증거는 `MarkerSink::confirm` 이 답한다.
        i.confirm = Some(crate::pty_turn::ConfirmDelivery {
            within_ms: CONFIRM_DELIVERY_WITHIN_MS,
            resend_grace_ms: None,
        });
        Some(i)
    } else {
        None
    };
    Ok(PtyTurnOptions {
        cwd,
        timeout_ms: if tui { 0 } else { turn_timeout_ms },
        inject,
        ..base
    })
}

/// 감시 루프 몸통 — 이 시도의 감시 자리·감시 통지 가림 목록·시도 문맥·멈춤 신호를 받아 `run_watch`(실물 `ProbeIo`)를 돈다.
pub type WatchLoopFn<'a> =
    Box<dyn Fn(&Watch, &NoticeSecrets, &LoopCtx, &AtomicBool) + Send + Sync + 'a>;

/// `f`(PTY 턴)를 도는 동안 감시 루프를 옆 스레드에서 돈다 — 넘긴 `watch` 는 **그 시도의 자리**다. `f` 가 끝나면 멈춤 신호를
/// 세우고 루프가 끝날 때까지 기다린다(시도 범위를 넘지 않는다).
pub fn run_beside<R>(
    watch: &Watch,
    notice: &NoticeSecrets,
    ctx: &LoopCtx,
    watch_loop: Option<&WatchLoopFn<'_>>,
    f: impl FnOnce() -> R,
) -> R {
    /// 떨어질 때(정상 끝·패닉 풀림 모두) 멈춤 신호를 세운다 — 패닉이어도 `scope` 가 감시 스레드를 끝없이 기다리지 않게,
    /// 그래서 바깥 정리 가드(열쇠 거두기·임대 끝·입력 놓기·듣기 놓기)까지 풀림이 이어지게.
    struct StopOnDrop<'s>(&'s AtomicBool, &'s AtomicBool);
    impl Drop for StopOnDrop<'_> {
        fn drop(&mut self) {
            // PTY 턴이 끝났다 — 이 시도의 끝 신호를 먼저 세우고(시계·SIGTERM 이 멈춘다) 감시 루프를 멈춘다.
            self.1.store(true, Ordering::SeqCst);
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        if let Some(lf) = watch_loop {
            let (w, st) = (watch.clone(), &stop);
            sc.spawn(move || lf(&w, notice, ctx, st));
        }
        let _stop = StopOnDrop(&stop, &ctx.ended);
        f()
    })
}

/// 결과 접기 닫개 — 시도 결과·가림 목록·[중단] 자리·끝 상태 사본.
pub type OutcomeFn<'a> = Box<
    dyn FnMut(
            Attempted<PtyOut>,
            &TurnSecrets,
            &LiveTurn,
            &EndState,
            &OutcomeCtx,
        ) -> Result<TurnOk, AttemptError>
        + 'a,
>;

/// 결과 접기가 받는 **그 시도의** 사실 — 시도 문맥, 감시 자리의 화면 꼬리(판정용), 서버 스레드를 못 읽었는가.
#[derive(Clone, Debug, Default)]
pub struct OutcomeCtx {
    pub ctx: LoopCtx,
    pub screen: String,
    pub thread_unreadable: bool,
    /// 「확인을 기다려 멈춤」 신호 파일의 그 시도 끝 값(T4c) — 신호를 심지 않은 시도는 `None`. 정지 화면 판정이 쓴다.
    pub gate_signal: Option<crate::mention_turn_parts::GateSignal>,
}
/// 턴 뒤 IO 닫개.
pub type AfterFn<'a> = Box<dyn FnMut(&TurnSecrets, &AfterCtx) -> Result<(), String> + 'a>;

/// 턴 뒤 IO 가 받는 **그 시도의** 사실 — 시도 문맥과 끝 상태에서 꺼낸 거둔 하위 에이전트 수.
#[derive(Clone, Debug, Default)]
pub struct AfterCtx {
    pub ctx: LoopCtx,
    /// 하위 에이전트를 기다리다 거뒀다면 그 수(정본 `end.backgroundCut`).
    pub background_cut: Option<usize>,
    /// 화면으로 끝을 알았다(정본 `end.screenEnded`).
    pub screen_ended: bool,
    /// 그 화면의 답 줄(정본 `end.screenSaid`).
    pub screen_said: Option<String>,
    /// 화면으로 끝을 안 턴의 하네스 기록 끝말(`end.screen_record_said`).
    pub screen_record_said: Option<String>,
    /// 화면으로 끝을 안 턴의 하네스 기록이 끝 선언(`objective.set` done)을 말했다(`end.screen_record_done`).
    pub screen_record_done: bool,
    /// PTY 손잡이가 섰었다(정본 `end.controls !== null`) — 혼자 꺼진 턴 판정(`quit_before_finishing`)의 재료.
    pub had_pty: bool,
    /// 러너가 이 턴을 거뒀다(정본 `end.reclaimed`).
    pub reclaimed: bool,
    /// 하네스 기록 꼬리가 이 턴의 `end_turn` 이었다(정본 `end.finished`).
    pub finished: bool,
    /// 사람이 이 멘션을 [중단] 했다([`LiveSlot::human_canceled`]) — 하네스가 0 으로 끝나도 「멈췄습니다」로 닫는다.
    pub human_canceled: bool,
}
/// 비밀 마운트 닫개.
pub type MountFn<'a> = Box<dyn FnMut(&str) -> Result<(), SecretMountError> + 'a>;

/// 마운트 단계 실물 — **아무것도 하지 않는다.** 비밀 마운트는 오퍼레이터가 한다: 에이전트가 `secret.mount` 를 부르면
/// 오퍼레이터가 임대 폴더에 0600 파일을 쓴다(`harkroom-operator/src/turn_secrets.rs` `mount`). 정본 러너에도 마운트 단계가 없다.
/// 비밀 단계는 「이 턴에 임대가 있다」만 뜻한다 — 단계 자체를 빼면 띄우기 순서·실패 코드(#2018)가 바뀌어 남겨 둔다.
pub fn no_mount<'a>() -> MountFn<'a> {
    Box::new(|_cause: &str| Ok(()))
}
/// 관문 통지 닫개.
/// 관문 통지 닫개 — 세운 글의 id 를 알면 돌려준다(해소 표시 ✅ 를 그 줄에 단다).
pub type PostGateFailFn<'a> =
    Box<dyn Fn(&crate::turn_notice::GateFail) -> Result<Option<String>, String> + 'a>;
/// 글에 리액션을 다는 닫개(글 id·이모지) — 관문 해소 표시(2-c).
pub type ReactFn<'a> = Box<dyn Fn(&str, &str) -> Result<(), String> + 'a>;

/// 사람 부르기의 바깥 일(정본 `callHuman` 둘레) — 기본 로그인 길: 원장·계정 표식·관문 감시 없음, 통지는 스레드에, 화면은 앱으로.
struct HumanIo<'x> {
    post: Option<&'x PostGateFailFn<'x>>,
    relay: Option<&'x crate::turn_attempt_relay::RelayAttempt<'x>>,
    key: &'x str,
}

impl crate::turn_gate::GateIo for HumanIo<'_> {
    fn mark_account_gate(&mut self) {}
    fn post_gate_fail(&mut self, fail: crate::turn_notice::GateFail) -> Option<String> {
        match self.post.map(|post| post(&fail))? {
            Ok(id) => id,
            Err(e) => {
                eprintln!(
                    "[mentionTurn] {}: 관문 통지 발화 실패(턴은 그대로 기다린다) — {e}",
                    self.key
                );
                None
            }
        }
    }
    fn ledger_claim(&mut self, _account_label: &str, _session_key: &str) -> Option<bool> {
        None
    }
    fn reclaim(&mut self, _end: &mut crate::turn_end::EndState) {}
    fn can_watch_gate(&self) -> bool {
        false
    }
    fn arm_gate_watch(&mut self) {}
    fn needs_attention(&mut self, screen: &str, ranks: crate::turn_notice::GateRanks) {
        if let Some(r) = self.relay {
            let (pool, account) = crate::turn_io::attention_ranks(ranks);
            r.session().needs_attention(screen, pool, account);
        }
    }
    fn log(&mut self, line: &str) {
        eprintln!("[mentionTurn] {}: {line}", self.key);
    }
}

/// 스레드 층 묶음 — 계획판 고정 · 메모 고정 · 계획판 상태 · 사람 말 · 부모 계획 · 작업 사실.
type ThreadPins = (
    crate::thread_plan_pin::ThreadPlanPlan,
    crate::thread_note_pin::ThreadNotePlan,
    crate::thread_plan_pin::ThreadPlanState,
    Vec<String>,
    Vec<String>,
    Vec<String>,
);

/// `memory.search`(recall 모드) 닫개.
pub type RecallSearchFn<'a> = Box<
    dyn Fn(&str, &crate::memory_pin::RecallOpts) -> Result<crate::memory_pin::RecallResult, String>
        + 'a,
>;
/// `thread.note` 읽기 닫개(스레드 루트 id).
pub type ReadNoteFn<'a> = Box<dyn Fn(&str) -> Result<Option<crate::mcp::ThreadNote>, String> + 'a>;
/// `thread.plan` 읽기 닫개(스레드 루트 id) — 응답의 `plan` 그대로.
pub type ReadPlanFn<'a> = Box<dyn Fn(&str) -> Result<Option<serde_json::Value>, String> + 'a>;
/// `turn.context` 읽기 닫개(스레드 루트 id) — 서버 턴 맥락 문서의 층들.
pub type ReadContextFn<'a> =
    Box<dyn Fn(&str) -> Result<Vec<crate::mcp::TurnContextLayer>, String> + 'a>;
/// `message.read` 닫개(인자 그대로 → 글 행들) — 사람 말 층(TC3)의 로컬 조립 읽기.
pub type ReadMessagesFn<'a> =
    Box<dyn Fn(&serde_json::Value) -> Result<Vec<serde_json::Value>, String> + 'a>;
/// 승인된 스킬 목록 닫개(정본 `harkroom.listApprovedSkills`). 실패는 던진다 — 빈 목록으로 뭉개면 있는 스킬이 지워진다.
pub type ListSkillsFn<'a> = Box<dyn Fn() -> Result<Vec<crate::skills_sync::Skill>, String> + 'a>;
/// 진행 줄 닫개(`message.progress` — channel·body·anchor). lane 판 경고 한 줄에 쓴다.
pub type PostProgressFn<'a> = Box<dyn Fn(&str, &str, Option<&str>) -> Result<(), String> + 'a>;
/// `memory.recalled` 닫개(실은 키, 턴 id).
pub type RecordRecallFn<'a> = Box<dyn Fn(&[String], &str) -> Result<(), String> + 'a>;
/// `POST /skills/usage` 닫개(부른 스킬 이름들).
pub type RecordSkillUseFn<'a> = Box<dyn Fn(&[String]) -> Result<(), String> + 'a>;

/// 정본 `recallQuery` — 앞 턴이 먹인 뒤의 남(나 아님·진행 글 아님)의 새 말 끝 셋, 1000자. 깨움 턴은 찾지 않는다(빈 값).
pub fn recall_query(
    thread: &[serde_json::Value],
    last_fed_seq: u64,
    me_id: &str,
    wake: bool,
) -> String {
    if wake {
        return String::new();
    }
    let picked: Vec<&str> = thread
        .iter()
        .filter(|m| {
            m.get("seq")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                > last_fed_seq
                && m.get("authorId").and_then(serde_json::Value::as_str) != Some(me_id)
                && m.get("kind").and_then(serde_json::Value::as_str) != Some("progress")
        })
        .filter_map(|m| m.get("body").and_then(serde_json::Value::as_str))
        .collect();
    let start = picked.len().saturating_sub(3);
    picked[start..].join("\n").chars().take(1000).collect()
}

/// 이 멘션의 임대 폴더를 묻는 닫개.
pub type LeaseDirFn<'a> = Box<dyn Fn() -> Option<PathBuf> + 'a>;
/// 이 멘션이 받은 임대 id 를 시도를 준비할 때 묻는다(`LeaseBook::lease_id`, F1c-5).
pub type LeaseIdFn<'a> = Box<dyn Fn() -> Option<String> + 'a>;

/// 시도마다 PTY 옵션(주입 글 틀 포함)을 새로 짓는다.
pub type PtyOptsFn<'a> = Box<dyn Fn() -> PtyTurnOptions + 'a>;

/// 이 시도의 준비 결과.
struct Current {
    account: AttemptAccount,
    prepared: Prepared,
    system_prompt_file: String,
    cause: String,
    /// 이 시도에 실은 기억 고정·recall — 성공한 턴 뒤 `commit`·`memory.recalled`.
    memory: crate::memory_pin::MemoryPlan,
    /// 이 시도에 실은 스레드 계획판·메모 — 성공한 턴 뒤 `commit`.
    plan_pin: crate::thread_plan_pin::ThreadPlanPlan,
    note_pin: crate::thread_note_pin::ThreadNotePlan,
    /// 이 시도에 실은 하네스 메모리 알림(없으면 그 하네스는 자리를 모른다) — 성공한 턴 뒤 `commit`.
    harness_notice: Option<crate::harness_memory::HarnessMemoryNotice>,
    /// pi API 키 연결 턴의 스레드 홈(p2-2, 정본 `ensurePiLaneThread(piHome, key)`) — 그 턴의 `models.json` 이 키 파일 경로를
    /// 담으므로 동시에 도는 턴끼리 덮지 않게 스레드마다 가른다. pi 가 아니거나 lane 러너가 아니면 `None`(러너 루트에서 돈다).
    turn_pi_home: Option<PathBuf>,
    /// omp 턴의 스레드 자리(o2) — 빈 cwd·스레드 agentDir. omp 가 아니면 `None`.
    omp_thread: Option<crate::omp_home::OmpThreadDirs>,
    /// 이 시도의 grok 홈(lane 이면 스레드 홈).
    grok_home: Option<PathBuf>,
    /// 이 시도에 실을 추가 MCP(harkroom·avcs 밖, 정본 `readTurnMcp`) — codex 만 argv 로 싣는다. 그 밖의 하네스는 빈 표.
    extra_mcp: Vec<(String, crate::turn_files::McpServerEntry)>,
    /// 이 시도의 codex 프리셋이 avcs 를 싣는가 — 설정 파일을 따른다(`turn_files::codex_preset_avcs`).
    preset_avcs: bool,
    /// 이 턴의 채널·스레드 id — codex 승인 요청 hook 이 카드를 세울 자리(`HARKROOM_TURN_CHANNEL`·`HARKROOM_TURN_THREAD`).
    channel_id: String,
    thread_root_id: String,
}

impl Current {
    /// 이 시도의 pi 홈 — lane 이면 스레드 홈, 아니면 러너 루트.
    fn pi_home<'s>(&'s self, root: Option<&'s Path>) -> Option<&'s Path> {
        self.turn_pi_home.as_deref().or(root)
    }
}

/// 멘션마다 바뀌는 명령 칸의 소유본(지시문 입력에 없는 것). 띄울 때 [`with_argv`] 가 명령 옵션에 빌려 싣는다.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedArgv {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// 읽기 전용 턴의 닫힌 도구 목록(목록을 쓰는 하네스만). 없으면 그 하네스의 읽기 전용 턴은 **띄우지 않는다**
    /// (`ReadonlyToolListMissing` — 닫히는 쪽, 빈 목록으로 채우지 않는다).
    pub readonly_tool_list: Option<String>,
}

/// 기본 명령 옵션에 그 멘션의 칸을 싣는다(정본 `buildTurnCommand` 의 `toolAllows`·`mergeRepos`·`apiConnectors`·
/// `apiDelegatable`·`model`·`effort`·`readonlyToolList`). 허용 도구·머지 저장소·API 는 그 멘션 지시문 입력(`system`)의 것을
/// 그대로 쓴다 — 지시문에 적힌 것과 argv 가 같은 출처다. 필드를 따로 빌려 `inner` 의 `&mut` 빌림과 겹치지 않는다.
pub fn with_argv<'s>(
    base: &TurnCommandOptions<'s>,
    system: &'s SystemInputs,
    argv: &'s OwnedArgv,
) -> TurnCommandOptions<'s> {
    let mut b = base.clone();
    if let Some(p) = &system.permissions {
        b.tool_allows = &p.tool_allows;
    }
    if let Some(m) = &system.merge {
        b.merge_repos = &m.repos;
    }
    if let Some(a) = &system.api {
        b.api_connectors = &a.connectors;
        b.api_delegatable = &a.delegatable;
    }
    if argv.model.is_some() {
        b.model = argv.model.as_deref();
    }
    if argv.effort.is_some() {
        b.effort = argv.effort.as_deref();
    }
    if argv.readonly_tool_list.is_some() {
        b.readonly_tool_list = argv.readonly_tool_list.as_deref();
    }
    b
}

/// 대상별 `AttemptParts` 실물.
pub struct MentionParts<'a, P: PrepareIo, S: PtyTurnSink> {
    pub io: P,
    pub store: &'a SessionStore,
    pub key: String,
    pub harness: crate::adapter::AgentHarness,
    pub me_id: String,
    pub handles: HashMap<String, String>,
    pub state_dir: PathBuf,
    pub new_workspace_dir: String,
    /// 러너가 만드는 작업 폴더의 뿌리 — 이 밖의 폴더(사람이 지정한 폴더)면 설정을 걷기 전에 사본을 남긴다.
    /// 비어 있으면 남기지 않는다(시험용).
    pub workspace_base_dir: PathBuf,
    pub system: SystemInputs,
    pub base: TurnCommandOptions<'a>,
    pub parent_env: BTreeMap<String, String>,
    pub home: PathBuf,
    pub omp_home: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    /// opencode·kilo 격리 XDG 홈(o1). 시도 명령 옵션에 싣는다 — 없으면 그 하네스 턴은 조립에서 안 뜬다.
    pub opencode_home: Option<PathBuf>,
    /// opencode·kilo 턴 직전 설정 다시 쓰기(o1, 정본 `readTurnMcp`). 없으면 하지 않는다(시험용).
    pub opencode: Option<crate::opencode_prep::OpencodePrep>,
    /// pi 격리 루트(p2). 시도 명령 옵션에 싣는다 — 없으면 pi 턴은 조립에서 안 뜬다. lane 러너면 lane 루트다.
    pub pi_home: Option<PathBuf>,
    /// pi 턴 직전 루트 다시 쓰기(p2, 정본 `readTurnMcp`). 없으면 하지 않는다(시험용).
    pub pi: Option<crate::pi_prep::PiPrep>,
    /// grok 러너 홈 자리 — 계정 없는 홈. 시도의 계정 홈은 [`Self::grok_attempt`] 에 둔다.
    pub grok: Option<crate::grok_home::GrokPrep>,
    grok_attempt: Option<crate::grok_home::GrokPrep>,
    /// omp 턴 직전 루트 다시 쓰기·스레드 자리(o2, 정본 `mentionTurn.ts` 1655~1676). 없으면 omp 턴은 준비에서 안 뜬다.
    pub omp: Option<crate::omp_prep::OmpPrep>,
    /// codex 턴 준비(c1 로그인 링크·남은 규칙 지우기, c2 승인 명령 규칙·hook). 없으면 하지 않는다(시험용).
    pub codex: Option<crate::codex_prep::CodexTurn>,
    pub pty_opts: PtyOptsFn<'a>,
    pub inner: S,
    pub watch: Watch,
    pub slot: LiveSlot,
    pub lane: LaneSnapshot,
    pub secrets: bool,
    pub lease_dir: Option<PathBuf>,
    /// 이 멘션의 임대 폴더를 **시도를 준비할 때** 묻는다(임대는 짓개가 부품을 지은 뒤 받는다 — `LeaseBook::lease_dir`).
    /// `lease_dir` 가 있으면 그것이 먼저다.
    pub lease_dir_of: Option<LeaseDirFn<'a>>,
    /// 이 멘션의 임대 id — 턴 끝 활동 보고의 토큰 줄 꼬리표(F1c-5). 없으면 그 칸 없이 보낸다.
    pub lease_id_of: Option<LeaseIdFn<'a>>,
    /// 관문 통지(정본 `harkroom.fail(gateNotice…)`) — 사람 부르기가 턴마다 한 번 스레드에 남긴다. 없으면 남기지 않는다.
    pub post_gate_fail: Option<PostGateFailFn<'a>>,
    /// 관문 해소 표시(2-c) — 시작 관문이 풀려 프롬프트가 들어가면 그 통지 줄에 ✅ 를 단다. 없으면 달지 않는다.
    pub react_gate: Option<ReactFn<'a>>,
    /// 정본 `harkroom.searchMemory`(recall 모드) — 없으면 recall 을 하지 않는다(기억 고정은 그대로).
    pub recall_search: Option<RecallSearchFn<'a>>,
    /// 정본 `harkroom.recordRecall`(`memory.recalled`) — 성공한 턴 뒤, 실제로 실은 recall 만. 실패는 로그만.
    pub record_recall: Option<RecordRecallFn<'a>>,
    /// 정본 `harkroom.recordSkillUse` — 성공한 턴 뒤, 이 턴에 부른 스킬만. 실패는 로그만.
    pub record_skill_use: Option<RecordSkillUseFn<'a>>,
    /// 정본 `harkroom.readThreadNote`(`thread.note`) — 없거나 실패하면 이번 턴은 메모를 싣지 않는다.
    pub read_note: Option<ReadNoteFn<'a>>,
    /// 정본 `harkroom.readThreadPlan`(`thread.plan`) — 없거나 실패하면 이번 턴은 계획판을 싣지 않는다.
    pub read_plan: Option<ReadPlanFn<'a>>,
    /// s20 TC12b — 서버 `turn.context`. 메모·계획판을 **전문으로** 싣는 턴이면 그 글자를 이것에서 받는다(판 비교·바뀐 때만
    /// 싣기는 위 두 읽기로 그대로). 없거나 실패하면 로컬 조립(옛 서버 대비).
    pub read_context: Option<ReadContextFn<'a>>,
    /// s31 TC3 — 사람 말 층의 로컬 조립 읽기(`message.read`). 서버 문서에 `human-words` 층이 없을 때만 쓴다. 없으면 로컬 조립을 하지 않는다.
    pub read_messages: Option<ReadMessagesFn<'a>>,
    /// 정본 `syncSkills` 의 목록 읽기 — 있으면 띄우기 전에 스킬을 깔고 작업 폴더 설정을 걷는다(`scrubWorkspaceSettings`).
    /// 없으면 둘 다 하지 않는다(시험용).
    pub list_skills: Option<ListSkillsFn<'a>>,
    /// API 키 연결(lane) 턴 — 허용 목록(`name`·`description`) 밖 frontmatter 를 가진 스킬은 깔지 않는다
    /// (정본 `dropToolGrants: Boolean(deps.providerEnv)`, security 2026-10-23: `allowed-tools` 가 카드 없이 도구를 연다).
    pub drop_tool_grants: bool,
    /// lane 판 경고를 스레드에 올리는 길(정본 `deps.harkroom.progress`). 없으면 로그만.
    pub post_progress: Option<PostProgressFn<'a>>,
    pub now: Option<TurnClock>,
    /// 시도를 준비할 때 그 순간의 시계를 잰다(정본 `now: new Date()` — 시도마다). `now` 가 있으면 그것이 먼저(시험용).
    pub clock: Option<fn() -> TurnClock>,
    pub outcome: OutcomeFn<'a>,
    pub after: AfterFn<'a>,
    pub mount: MountFn<'a>,
    /// 띄우는 동안 옆에서 돌 감시 루프(없으면 돌지 않는다 — 시험용).
    pub watch_loop: Option<WatchLoopFn<'a>>,
    /// 멘션마다 바뀌는 명령 칸 중 지시문 입력에 없는 것(모델·effort·읽기 전용 목록)의 소유본.
    pub argv: OwnedArgv,
    /// 정본 `deps.turnTimeoutMs` — TUI 가 아닌(`exec`) 하네스의 PTY 시한. TUI 는 0(무기한, 시한은 무발화 시계가 잰다).
    pub turn_timeout_ms: u64,
    /// 이 멘션이 쓴 스레드별 지시문 파일 — 멘션이 끝나면(값이 떨어지면) 지운다.
    prompt_file: Option<PathBuf>,
    cur: Option<Current>,
    /// 이 시도가 띄울 때 지은 문맥 — 턴 뒤 IO 에 넘긴다(`spawn` 이 시도마다 새로 적는다).
    last_ctx: Option<LoopCtx>,
    /// 이 시도의 신호 파일을 PTY 턴이 끝난 직후(지우기 전) 읽은 값(T4c).
    last_gate: Option<crate::mention_turn_parts::GateSignal>,
    /// 멘션이 받은 codex 홈·준비 묶음(첫 시도 전 값, C1b) — 시도마다 풀 계정 홈으로 바꿀 때 바탕으로 쓴다.
    codex_turn_base: Option<CodexTurnBase>,
    /// 멘션이 받은 opencode·kilo 홈·준비 묶음(첫 시도 전 값, H11c-2 B2) — 시도마다 풀 계정 홈으로 바꿀 때 바탕으로 쓴다.
    opencode_turn_base: Option<OpencodeTurnBase>,
    /// 멘션이 받은 pi 홈·준비 묶음(첫 시도 전 값, H11c-2 B3) — 시도마다 풀 계정 홈으로 바꿀 때 바탕으로 쓴다.
    pi_turn_base: Option<PiTurnBase>,
}

/// 풀 계정 홈을 못 맞춘 시도의 오류(H11c-2 C k1). 로그인 원본 검사 거절이면 그 시도를 띄우지 않고 **그 계정에 「로그인 풀림」
/// 표지**를 세워 다음 계정으로 넘긴다(구조값 오류 `Credential` — 표식은 그 하네스 축의 그 계정 폴더에 선다, `turn_policy`).
/// 그 밖의 준비 실패는 지금처럼 그 시도를 실패로 닫는다. 로그 문장엔 경로·이름이 없다([`crate::pool_login::PoolLoginError`]).
pub(crate) fn pool_prep_failure(
    harness: crate::adapter::AgentHarness,
    e: &crate::pool_login::PoolPrepError,
) -> AttemptError {
    let mut err = AttemptError {
        message: PREPARE_FAILED.to_string(),
        ..AttemptError::default()
    };
    if let crate::pool_login::PoolPrepError::Login(_) = e {
        err.marks.harness_turn_error = Some(crate::harness_records::HarnessTurnError {
            harness,
            kind: crate::harness_records::HarnessErrorKind::Credential,
            info: "pool_login_rejected".to_string(),
            message: String::new(),
        });
    }
    err
}

type PiTurnBase = (Option<PathBuf>, Option<crate::pi_prep::PiPrep>);

type OpencodeTurnBase = (Option<PathBuf>, Option<crate::opencode_prep::OpencodePrep>);

type CodexTurnBase = (Option<PathBuf>, Option<crate::codex_prep::CodexTurn>);

impl<'a, P: PrepareIo, S: PtyTurnSink> MentionParts<'a, P, S> {
    /// codex 풀 계정 축(C1b) — 이 시도의 codex 홈을 그 시도의 계정 홈으로 묶는다. 계정 축이 codex 것인 하네스(`pooled`)에서
    /// 풀 계정을 받았을 때만 바꾸고, 아니면 멘션이 받은 홈(첫 값) 그대로다. 풀 계정 홈을 못 맞추면 그 시도를 띄우지 않는다 —
    /// 다른 계정·기본 로그인으로 대신 돌지 않는다. 풀·계정 이름은 로그에 싣지 않는다.
    #[allow(clippy::result_large_err)]
    pub(crate) fn bind_codex_attempt(
        &mut self,
        account: Option<&ClaudeAccount>,
    ) -> Result<(), AttemptError> {
        if self.harness != crate::adapter::AgentHarness::Codex
            || !crate::adapter::has_account_pool(self.harness).unwrap_or(false)
        {
            return Ok(());
        }
        let (home0, turn0) = self
            .codex_turn_base
            .get_or_insert_with(|| (self.codex_home.clone(), self.codex.clone()))
            .clone();
        let pooled = account.and_then(|a| Some((a.pool.as_deref()?, a)));
        match (pooled, turn0.as_ref()) {
            (Some((pool, a)), Some(cx)) => {
                let t = cx
                    .for_pool_account(pool, &a.name, &a.config_dir, &|l| eprintln!("{l}"))
                    .map_err(|_| {
                        eprintln!(
                            "[mentionTurn] {}: codex 풀 계정 홈을 맞추지 못했다",
                            self.key
                        );
                        AttemptError {
                            message: PREPARE_FAILED.to_string(),
                            ..AttemptError::default()
                        }
                    })?;
                self.codex_home = Some(t.prep.home.clone());
                self.codex = Some(t);
            }
            _ => {
                self.codex_home = home0;
                self.codex = turn0;
            }
        }
        Ok(())
    }

    /// opencode·kilo 풀 계정 축(H11c-2 B2) — 이 시도의 홈을 그 시도의 계정 홈(`opencode-pool-homes/<풀>/<계정>`)으로 묶는다. 계정
    /// 축이 그 하네스 것일 때([`crate::adapter::rotates_accounts`] — 등록부 `pool_turns` 까지 켜졌을 때) 풀 계정을 받았을 때만 바꾸고,
    /// 아니면 멘션이 받은 홈 그대로다. 못 맞추면 그 시도를 띄우지 않는다 — 다른 계정·사람 로그인으로 대신 돌지 않는다.
    /// 풀·계정 이름은 로그에 싣지 않는다.
    #[allow(clippy::result_large_err)]
    pub(crate) fn bind_opencode_attempt(
        &mut self,
        account: Option<&ClaudeAccount>,
    ) -> Result<(), AttemptError> {
        if crate::adapter::xdg_app_for(self.harness).is_none()
            || !crate::adapter::rotates_accounts(self.harness)
        {
            return Ok(());
        }
        let (home0, prep0) = self
            .opencode_turn_base
            .get_or_insert_with(|| (self.opencode_home.clone(), self.opencode.clone()))
            .clone();
        let pooled = account.and_then(|a| Some((a.pool.as_deref()?, a)));
        match (pooled, prep0.as_ref()) {
            (Some((pool, a)), Some(oc)) => {
                let p = oc
                    .for_pool_account(pool, &a.name, &a.config_dir)
                    .map_err(|e| {
                        eprintln!(
                            "[mentionTurn] {}: opencode 풀 계정 홈을 맞추지 못했다: {e}",
                            self.key
                        );
                        pool_prep_failure(self.harness, &e)
                    })?;
                self.opencode_home = Some(p.home.clone());
                self.opencode = Some(p);
            }
            // 풀 계정을 받았는데 준비 묶음이 없다 — 사람 로그인 홈으로 대신 돌지 않는다.
            (Some(_), None) => {
                return Err(AttemptError {
                    message: PREPARE_FAILED.to_string(),
                    ..AttemptError::default()
                });
            }
            (None, _) => {
                self.opencode_home = home0;
                self.opencode = prep0;
            }
        }
        Ok(())
    }

    /// pi 풀 계정 축(H11c-2 B3) — 이 시도의 pi 홈을 그 시도의 계정 홈(`pi-pool-homes/<풀>/<계정>`)으로 묶는다. 계정 축이 pi 것일
    /// 때([`crate::adapter::rotates_accounts`] — 등록부 `pool_turns` 까지 켜졌을 때) 풀 계정을 받았을 때만 바꾸고, 아니면 멘션이
    /// 받은 홈 그대로다. 홈을 짓는 것(`ensure`)은 아래 준비가 한다(pi 턴 직전 몫). 못 맞추면 그 시도를 띄우지 않는다 — 다른
    /// 계정·사람 로그인으로 대신 돌지 않는다. 풀·계정 이름은 로그에 싣지 않는다.
    #[allow(clippy::result_large_err)]
    pub(crate) fn bind_pi_attempt(
        &mut self,
        account: Option<&ClaudeAccount>,
    ) -> Result<(), AttemptError> {
        if !crate::adapter::uses_pi_home(self.harness)
            || !crate::adapter::rotates_accounts(self.harness)
        {
            return Ok(());
        }
        let (home0, prep0) = self
            .pi_turn_base
            .get_or_insert_with(|| (self.pi_home.clone(), self.pi.clone()))
            .clone();
        let pooled = account.and_then(|a| Some((a.pool.as_deref()?, a)));
        let failed = || AttemptError {
            message: PREPARE_FAILED.to_string(),
            ..AttemptError::default()
        };
        match (pooled, prep0.as_ref()) {
            (Some((pool, a)), Some(pi)) => {
                let p = pi
                    .for_pool_account(pool, &a.name, &a.config_dir)
                    .map_err(|e| {
                        eprintln!(
                            "[mentionTurn] {}: pi 풀 계정 홈을 맞추지 못했다: {e}",
                            self.key
                        );
                        pool_prep_failure(self.harness, &e)
                    })?;
                self.pi_home = Some(p.home.clone());
                self.pi = Some(p);
            }
            // 풀 계정을 받았는데 준비 묶음이 없다 — 사람 로그인 홈으로 대신 돌지 않는다.
            (Some(_), None) => return Err(failed()),
            (None, _) => {
                self.pi_home = home0;
                self.pi = prep0;
            }
        }
        Ok(())
    }

    /// 이 시도의 grok 홈 자리 — 풀 계정을 받았으면 그 계정 홈, 아니면 러너 홈. 못 맞추면 띄우지 않는다(다른 로그인으로 대신
    /// 돌지 않는다).
    #[allow(clippy::result_large_err)]
    fn bind_grok_attempt(&mut self, account: Option<&ClaudeAccount>) -> Result<(), AttemptError> {
        if !crate::adapter::uses_grok_home(self.harness) {
            return Ok(());
        }
        let base = self.grok.as_ref().ok_or_else(|| AttemptError {
            message: PREPARE_FAILED.to_string(),
            ..AttemptError::default()
        })?;
        base.check_version().map_err(|message| AttemptError {
            message,
            ..AttemptError::default()
        })?;
        let prep = match account.and_then(|a| Some((a.pool.as_deref()?, a))) {
            Some((pool, a)) => base
                .for_pool_account(pool, &a.name, &a.config_dir)
                .map_err(|e| {
                    eprintln!(
                        "[mentionTurn] {}: grok 풀 계정 홈을 맞추지 못했다: {e}",
                        self.key
                    );
                    pool_prep_failure(self.harness, &e)
                })?,
            None => base.clone(),
        };
        self.grok_attempt = Some(prep);
        Ok(())
    }

    /// 빈 준비 자리로 만든다(나머지 칸은 부르는 쪽이 채운다).
    #[allow(clippy::too_many_arguments)]
    pub fn with_parts(
        io: P,
        store: &'a SessionStore,
        base: TurnCommandOptions<'a>,
        system: SystemInputs,
        pty_opts: PtyOptsFn<'a>,
        inner: S,
        outcome: OutcomeFn<'a>,
        after: AfterFn<'a>,
        mount: MountFn<'a>,
    ) -> Self {
        Self {
            io,
            store,
            key: String::new(),
            harness: base.harness,
            me_id: String::new(),
            handles: HashMap::new(),
            state_dir: PathBuf::new(),
            new_workspace_dir: String::new(),
            workspace_base_dir: PathBuf::new(),
            system,
            base,
            parent_env: BTreeMap::new(),
            home: PathBuf::new(),
            omp_home: None,
            codex_home: None,
            codex: None,
            opencode_home: None,
            opencode: None,
            pi_home: None,
            pi: None,
            grok: None,
            grok_attempt: None,
            omp: None,
            pty_opts,
            turn_timeout_ms: 0,
            inner,
            watch: Watch::default(),
            slot: LiveSlot::default(),
            lane: LaneSnapshot::default(),
            secrets: false,
            lease_dir: None,
            lease_dir_of: None,
            lease_id_of: None,
            post_gate_fail: None,
            react_gate: None,
            recall_search: None,
            record_recall: None,
            record_skill_use: None,
            read_note: None,
            read_plan: None,
            read_context: None,
            read_messages: None,
            list_skills: None,
            drop_tool_grants: false,
            post_progress: None,
            now: None,
            clock: None,
            outcome,
            after,
            mount,
            watch_loop: None,
            argv: OwnedArgv::default(),
            prompt_file: None,
            cur: None,
            last_ctx: None,
            last_gate: None,
            codex_turn_base: None,
            opencode_turn_base: None,
            pi_turn_base: None,
        }
    }

    /// 이 시도의 명령 옵션 — 시도 칸 → 계정 폴더(마지막). 준비 전이면 `None`. `spawn` 과 같은 조립([`attempt_cmd`])이다.
    pub fn command_for<'s>(&'s self, turn_id: &'s str) -> Option<TurnCommandOptions<'s>> {
        let c = self.cur.as_ref()?;
        Some(attempt_cmd(
            &self.base,
            &self.system,
            &self.argv,
            c,
            AttemptHomes {
                codex: self.codex_home.as_deref(),
                opencode: self.opencode_home.as_deref(),
                pi: c.pi_home(self.pi_home.as_deref()),
                omp: self.omp_home.as_deref(),
                grok: c.grok_home.as_deref(),
                opencode_turn_config: None,
            },
            turn_id,
        ))
    }

    /// 이 시도의 추가 MCP(정본 `mentionTurn.ts` 1572 `readTurnMcp`) — **턴마다 다시 읽는다**: 오퍼레이터가 OAuth 토큰을
    /// refresh 하면 설정 파일에 새 토큰을 넣는다. codex 만 파일을 못 받아 argv(`-c mcp_servers.<이름>.*`)로 싣는다 —
    /// 그 밖의 하네스는 읽지 않는다. 못 읽으면 경고하고 빈 표로 띄운다(정본은 기동 때 읽은 표로 돌아가지만 Rust 러너엔 그 표가 없다).
    fn turn_extra_mcp(&self) -> Vec<(String, crate::turn_files::McpServerEntry)> {
        if self.harness != crate::adapter::AgentHarness::Codex
            || self.base.mcp_config_path.is_empty()
        {
            return Vec::new();
        }
        crate::turn_files::read_extra_mcp_servers(Path::new(self.base.mcp_config_path))
            .unwrap_or_else(|e| {
                eprintln!(
                    "[mentionTurn] {}: 추가 MCP 를 읽지 못해 빼고 띄운다: {e:?}",
                    self.key
                );
                Vec::new()
            })
    }

    /// 이 시도의 codex 프리셋이 avcs 를 싣는가 — 오퍼레이터가 이 기기에서 avcs 를 뺐으면(설정 파일에 없음) 싣지 않는다.
    /// codex 가 아니거나 설정 경로가 없으면 `true`(다른 하네스는 이 값을 안 쓴다).
    fn turn_preset_avcs(&self) -> bool {
        self.harness != crate::adapter::AgentHarness::Codex
            || self.base.mcp_config_path.is_empty()
            || crate::turn_files::codex_preset_avcs(Path::new(self.base.mcp_config_path))
    }

    /// 이 시도의 감시 자리 — `spawn` 이 sink 와 감시 루프에 넘기는 것. `bind_live(Some)` 이 시도마다 새로 만든다.
    pub fn attempt_watch(&self) -> Watch {
        self.watch.clone()
    }

    /// 이 시도의 스레드 계획판·메모 고정(정본 `planThreadPlan`·`planThreadNote`). 채널 최상위(앵커 없음)는 둘 다 없다.
    /// 못 읽으면 그쪽만 「못 읽음」 — 싣지 않고 알린 판도 건드리지 않는다.
    fn plan_thread_pins_for(
        &self,
        prepared: &Prepared,
        target: &MentionTarget,
    ) -> Result<ThreadPins, String> {
        use crate::thread_note_pin::ThreadNoteState;
        use crate::thread_plan_pin::ThreadPlanState;
        let s = &prepared.session;
        let anchor = Some(target.thread_root_id.as_str()).filter(|a| !a.is_empty());
        let note = match (anchor, &self.read_note) {
            (Some(a), Some(read)) => match read(a) {
                Ok(Some(n)) => ThreadNoteState::Note(n),
                Ok(None) => ThreadNoteState::Missing,
                Err(e) => {
                    eprintln!(
                        "[mentionTurn] {}: 스레드 메모 조회 실패 — 이번 턴은 싣지 않는다: {e}",
                        self.key
                    );
                    ThreadNoteState::Unavailable
                }
            },
            _ => ThreadNoteState::Unavailable,
        };
        let plan = match (anchor, &self.read_plan) {
            (Some(a), Some(read)) => match read(a) {
                Ok(Some(v)) => match serde_json::from_value(v) {
                    Ok(p) => ThreadPlanState::Plan(Box::new(p)),
                    Err(_) => {
                        // 오류 원문에는 남이 쓴 계획판 글자가 섞일 수 있다 — 종류만 남긴다(security #2114 nit).
                        eprintln!(
                            "[mentionTurn] {}: 계획판 모양이 틀렸다 — 이번 턴은 싣지 않는다",
                            self.key
                        );
                        ThreadPlanState::Unavailable
                    }
                },
                Ok(None) => ThreadPlanState::Missing,
                Err(e) => {
                    eprintln!(
                        "[mentionTurn] {}: 계획판 조회 실패 — 이번 턴은 싣지 않는다: {e}",
                        self.key
                    );
                    ThreadPlanState::Unavailable
                }
            },
            _ => ThreadPlanState::Unavailable,
        };
        let sid = s.rec.session_id.as_deref();
        // 소유자 아닌 사람의 일이면 로컬 조립을 쓰지 않는다 — 「못 읽음」으로 두면 고정도 건드리지 않고, 아래에서 서버 층만 싣는다.
        let required = target.context_required();
        let (local_plan, local_note) = if required {
            (&ThreadPlanState::Unavailable, &ThreadNoteState::Unavailable)
        } else {
            (&plan, &note)
        };
        let mut plan_pin = crate::thread_plan_pin::plan_thread_plan(
            &self.state_dir,
            &self.key,
            sid,
            s.is_first_turn,
            &self.me_id,
            local_plan,
        );
        let mut note_pin = crate::thread_note_pin::plan_thread_note(
            &self.state_dir,
            &self.key,
            sid,
            s.is_first_turn,
            local_note,
        );
        // s20 TC12b — 전문으로 싣는 층은 서버 턴 맥락 문서의 글자로 바꾼다. 바뀐 판 알림·지워짐 알림은 서버 문서에 없어 로컬 그대로.
        let full_note = match local_note {
            ThreadNoteState::Note(n) => {
                !note_pin.lines.is_empty()
                    && note_pin.lines == crate::thread_note_pin::thread_note_lines(n, false)
            }
            _ => false,
        };
        let full_plan = match local_plan {
            ThreadPlanState::Plan(p) => {
                !plan_pin.lines.is_empty()
                    && plan_pin.lines
                        == crate::thread_plan_pin::thread_plan_lines(p, &self.me_id, false)
            }
            _ => false,
        };
        // 사람 말 층(s31 TC3)은 매 턴 싣는다(세션 안 씀, S0) — 그래서 서버 문서는 앵커가 있으면 늘 묻는다.
        let served = match (anchor, self.read_context.as_ref()) {
            (Some(a), Some(read)) => Some(read(a)),
            _ => None,
        };
        if required {
            let layers = match &served {
                Some(Ok(layers)) => layers,
                Some(Err(e)) => return Err(format!("서버 턴 맥락 문서를 못 받았다: {e}")),
                None => return Err("서버 턴 맥락 문서를 물을 길이 없다".into()),
            };
            let lines = |name: &str| -> Vec<String> {
                layers
                    .iter()
                    .find(|l| l.name == name)
                    .map(|l| l.text.split('\n').map(str::to_owned).collect())
                    .unwrap_or_default()
            };
            plan_pin.lines = lines("thread-plan");
            note_pin.lines = lines("thread-note");
        }
        let mut human: Option<Vec<String>> = None;
        if let Some(Ok(layers)) = &served
            && let Some(l) = layers.iter().find(|l| l.name == "human-words")
        {
            human = Some(l.text.split('\n').map(str::to_owned).collect());
        }
        // s23 TC9 — 작업 사실 줄은 서버 층만 싣는다(로컬 조립 없음 — 옛 서버면 이 층이 없다).
        let facts = match &served {
            Some(Ok(layers)) => crate::mcp::work_facts_lines(layers),
            _ => Vec::new(),
        };
        // s41 TC11 — 하위 스레드면 부모 계획의 연결 그룹 한 줄 + 앞뒤 인계 칸(서버 층만, 같은 채널 부모만).
        let parent = match &served {
            Some(Ok(layers)) => crate::mcp::parent_plan_lines(layers),
            _ => Vec::new(),
        };
        // 서버가 가르는 턴이면 사람 말을 로컬로 조립하지 않는다 — 누구의 말인지 가르는 규칙은 서버에만 있다.
        let split = target
            .context_asker
            .as_deref()
            .is_some_and(|a| a != "unknown");
        if let (None, false, Some(a), Some(read)) =
            (&human, split, anchor, self.read_messages.as_ref())
        {
            human = self.local_human_words(a, &target.channel_id, read);
        }
        // s99 EC6 — 결정 장부 층은 서버 층만(로컬 조립 없음). 사람 말 층 바로 앞에 싣는다(같은 스레드 공통 층).
        if let Some(Ok(layers)) = &served {
            let decisions = crate::mcp::thread_decisions_lines(layers);
            if !decisions.is_empty() {
                let mut both = decisions;
                if let Some(h) = human.take() {
                    both.push(String::new());
                    both.extend(h);
                }
                human = Some(both);
            }
            // 요지판 층도 서버 층만 — 사람 말 층 바로 뒤에 싣는다(같은 스레드 공통 층).
            let board = crate::mcp::thread_facts_lines(layers);
            if !board.is_empty() {
                let mut both = human.take().unwrap_or_default();
                if !both.is_empty() {
                    both.push(String::new());
                }
                both.extend(board);
                human = Some(both);
            }
        }
        if let (true, Some(served)) = (full_note || full_plan, served) {
            match served {
                Ok(layers) => {
                    let layer = |name: &str| {
                        layers
                            .iter()
                            .find(|l| l.name == name)
                            .map(|l| l.text.as_str())
                    };
                    if full_plan {
                        take_server_layer(
                            &mut plan_pin.lines,
                            layer("thread-plan"),
                            "계획판",
                            &self.key,
                        );
                    }
                    if full_note {
                        take_server_layer(
                            &mut note_pin.lines,
                            layer("thread-note"),
                            "메모",
                            &self.key,
                        );
                    }
                }
                // 옛 서버(`unsupported_call`)·거절·모양 오류 — 지금 방식(로컬 조립)으로 싣는다. 오류 원문에 남의 글자는 없다(코드·메시지뿐).
                Err(e) => eprintln!(
                    "[mentionTurn] {}: 서버 턴 맥락 문서를 못 받았다 — 로컬 조립으로 싣는다: {e}",
                    self.key
                ),
            }
        }
        Ok((
            plan_pin,
            note_pin,
            plan,
            human.unwrap_or_default(),
            parent,
            facts,
        ))
    }

    /// 사람 말 층의 로컬 조립(서버 문서에 그 층이 없을 때 — 옛 서버·거절, 또는 사람 말이 없는 스레드). 못 읽으면 싣지 않는다.
    fn local_human_words(
        &self,
        root: &str,
        channel_id: &str,
        read: &ReadMessagesFn<'a>,
    ) -> Option<Vec<String>> {
        let [h, c] = crate::human_words_pin::read_filters(channel_id, root);
        let rows = |base: &serde_json::Value| crate::human_words_pin::read_rows(base, &|a| read(a));
        match (rows(&h), rows(&c)) {
            (Ok(h), Ok(c)) => crate::human_words_pin::human_words_lines(&h, &c),
            (Err(e), _) | (_, Err(e)) => {
                // 오류 원문은 코드·메시지뿐이다(글 본문은 없다).
                eprintln!(
                    "[mentionTurn] {}: 사람 말 읽기 실패 — 이번 턴은 싣지 않는다: {e}",
                    self.key
                );
                None
            }
        }
    }

    /// 부른 글이 가리키는 계획 단계를 펼친다(정본 `planRefLines`) — 이 스레드의 계획판은 이미 받은 판을, 다른 스레드는
    /// 뿌리마다 한 번 읽는다(같은 채널만). 고정이 없다 — 부른 글마다 싣는다.
    fn plan_ref_lines_for(
        &self,
        prepared: &Prepared,
        target: &MentionTarget,
        anchor_plan: &crate::thread_plan_pin::ThreadPlanState,
    ) -> Vec<String> {
        let body = prepared
            .fed
            .thread
            .iter()
            .find(|m| {
                m.get("id").and_then(serde_json::Value::as_str) == Some(target.mention_id.as_str())
            })
            .and_then(|m| m.get("body").and_then(serde_json::Value::as_str))
            .unwrap_or("");
        let anchor = Some(target.thread_root_id.as_str()).filter(|a| !a.is_empty());
        let read = self.read_plan.as_ref().map(|f| {
            move |root: &str| -> Result<Option<crate::thread_plan_pin::ThreadPlanSnapshot>, String> {
                match f(root)? {
                    // 모양 오류 원문에는 남이 쓴 계획판 글자가 섞일 수 있다 — 종류만(#2114 nit 와 같은 선).
                    Some(v) => serde_json::from_value(v)
                        .map(Some)
                        .map_err(|_| "계획판 모양이 틀렸다".to_string()),
                    None => Ok(None),
                }
            }
        });
        crate::thread_plan_pin::plan_ref_lines(
            body,
            anchor,
            anchor_plan,
            &target.channel_id,
            read.as_ref()
                .map(|r| r as crate::thread_plan_pin::ReadPlan<'_>),
            &self.me_id,
        )
    }

    /// 이 시도의 기억 고정·recall(정본 `planMemory` 부르기).
    fn plan_memory_for(
        &self,
        prepared: &Prepared,
        target: &MentionTarget,
    ) -> crate::memory_pin::MemoryPlan {
        let s = &prepared.session;
        // 서버가 싣지 말라고 한 턴 — 기억을 못 읽은 턴과 같은 지시문으로 돈다(고정도 건드리지 않는다).
        if target.memory_withheld {
            return crate::memory_pin::plan_memory(
                &self.state_dir,
                &self.key,
                s.rec.session_id.as_deref(),
                s.is_first_turn,
                &MemoryContext::Unavailable,
                None,
                s.fresh_wake,
            );
        }
        let query = recall_query(
            &prepared.fed.thread,
            s.rec.last_fed_seq,
            &self.me_id,
            turn_wake_of(target, None).is_some(),
        );
        let root_head = prepared
            .fed
            .thread
            .iter()
            .find(|m| {
                m.get("id").and_then(serde_json::Value::as_str)
                    == Some(target.thread_root_id.as_str())
            })
            .and_then(|m| m.get("body").and_then(serde_json::Value::as_str))
            .map(|b| {
                b.chars()
                    .take(crate::memory_pin::RECALL_ROOT_HEAD_CHARS)
                    .collect::<String>()
            });
        let search = self
            .recall_search
            .as_ref()
            .map(|f| move |q: &str, o: &crate::memory_pin::RecallOpts| f(q, o));
        let recall = match (&search, query.is_empty()) {
            (Some(f), false) => Some(crate::memory_pin::Recall {
                query,
                search: f,
                root_head,
            }),
            _ => None,
        };
        crate::memory_pin::plan_memory(
            &self.state_dir,
            &self.key,
            s.rec.session_id.as_deref(),
            s.is_first_turn,
            &self.system.memory,
            recall.as_ref(),
            s.fresh_wake,
        )
    }

    /// 이 시도의 턴 프롬프트(주입 글). 준비 전이면 `None`.
    pub fn prompt(&self) -> Option<&str> {
        self.cur.as_ref().map(|c| c.prepared.prompt.prompt.as_str())
    }
}

impl<P: PrepareIo, S: PtyTurnSink> MentionParts<'_, P, S> {
    /// 이 멘션의 pi 홈(lane 이면 스레드 홈) — [`turn_pi_home_for`].
    pub fn turn_pi_home_of(&self) -> Option<PathBuf> {
        turn_pi_home_for(
            self.harness,
            self.pi.as_ref(),
            self.pi_home.as_deref(),
            &self.key,
        )
    }
}

/// omp 실행 파일 경고는 러너마다 스레드에 한 번만 싣는다(정본 `ompNoticeShown`) — 로그에는 매 턴.
static OMP_NOTICE_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl<P: PrepareIo, S: PtyTurnSink> AttemptParts for MentionParts<'_, P, S> {
    fn lane_notice(&mut self, target: &MentionTarget, body: &str) {
        let anchor = Some(target.thread_root_id.as_str()).filter(|a| !a.is_empty());
        let Some(post) = &self.post_progress else {
            return;
        };
        // 정본 `.catch(...)` — 경고를 못 남겨도 턴은 간다. 오류 원문은 로그에만.
        if let Err(e) = post(
            &target.channel_id,
            crate::turn_after::clip_body(body),
            anchor,
        ) {
            eprintln!(
                "[mentionTurn] {}: 하네스 판 경고를 못 남겼다 — {e}",
                self.key
            );
        }
    }

    fn bind_live(&mut self, live: Option<Arc<LiveTurn>>) {
        if live.is_some() {
            // 시도마다 새 감시 자리 — 앞 시도의 끝 상태(API 오류·종료·발화·정지 표지)와 화면 꼬리가 이 시도 판정에
            // 섞이지 않게(#2036·#2042 와 같은 경계). sink·감시 루프·결과 접기는 이 시도 것을 쥔다.
            self.watch = Watch::default();
            // 앞 시도의 문맥이 이 시도의 턴 뒤 IO 에 가지 않게(mem/runner/per-attempt-state).
            self.last_ctx = None;
            self.last_gate = None;
        }
        self.slot.bind(live);
    }

    #[allow(clippy::result_large_err)]
    fn prepare(
        &mut self,
        target: &MentionTarget,
        account: Option<&ClaudeAccount>,
        is_last_account: bool,
        _turn_id: &str,
    ) -> Result<AttemptPrep, AttemptError> {
        let acc = AttemptAccount::of(account, is_last_account);
        self.bind_codex_attempt(account)?;
        self.bind_opencode_attempt(account)?;
        self.bind_pi_attempt(account)?;
        self.bind_grok_attempt(account)?;
        // 디스크가 가득 차서 실패했으면 그렇게 적는다 — 실패한 그때 상태 폴더 자리의 여유를 잰다(`disk_full`).
        let disk_dir = self.state_dir.clone();
        let fail_as = move |storage_full: bool, why: &str| AttemptError {
            message: crate::disk_full::prepare_failure(
                crate::disk_full::free_bytes(&disk_dir),
                storage_full,
            )
            .unwrap_or_else(|| why.to_string()),
            ..AttemptError::default()
        };
        let fail_with = |storage_full: bool| fail_as(storage_full, PREPARE_FAILED);
        let fail = || fail_with(false);
        let mut new_id = crate::link::random_uuid;
        let mut record = self.store.get(&self.key);
        if let Some(r) = record.as_mut()
            && crate::turn_prep::adopt_materialized_session(r, |h, id| {
                // 판정할 길이 있는 하네스만(claude) — 대화형 턴 settle 과 같은 판정.
                h == crate::adapter::AgentHarness::ClaudeCode
                    && acc.config_dir.as_deref().is_some_and(|d| {
                        crate::account_assign::shared::claude_session_file_exists(id, d)
                    })
            })
        {
            eprintln!(
                "[mentionTurn] {}: 「첫 턴」 기록인데 세션 파일이 이미 있다 — 이어받기(-r)로 고친다",
                self.key
            );
            if let Err(e) = self.store.put(&self.key, r.clone()) {
                eprintln!(
                    "[mentionTurn] {}: 세션 기록을 저장하지 못했다(이번 턴은 이어받는다): {}",
                    self.key,
                    e.kind()
                );
            }
        }
        let prepared = prepare_turn(
            &mut self.io,
            PrepareInput {
                target,
                harness: self.harness,
                axis: AccountAxis {
                    account: acc.name.as_deref(),
                    pool: acc.pool.as_deref(),
                },
                record,
                new_workspace_dir: &self.new_workspace_dir,
                me_id: &self.me_id,
                handles: &self.handles,
                now: self.now.clone().or_else(|| self.clock.map(|f| f())),
                wake: turn_wake_of(target, None),
            },
            &mut new_id,
        )
        .map_err(|_| fail())?;
        // 기억 고정·recall(정본 `planMemory`) — 지시문에는 고정된 기억(core)을, 턴 프롬프트 앞머리에는 목록·recall 을 싣는다.
        let mut prepared = prepared;
        let memory = self.plan_memory_for(&prepared, target);
        // 스레드 계획판·메모(정본 `planThreadPlan`·`planThreadNote`) — 새 세션 전문, 이어받으면 바뀐 때만. 앞머리 차례는
        // 정본과 같다: 기억 → 계획판 → 메모.
        let (plan_pin, note_pin, plan_state, human_lines, parent_lines, facts_lines) =
            self.plan_thread_pins_for(&prepared, target).map_err(|e| {
                eprintln!("[mentionTurn] {}: {e} — 띄우지 않는다", self.key);
                fail()
            })?;
        let plan_refs = self.plan_ref_lines_for(&prepared, target, &plan_state);
        // 하네스 파일 메모리 수확 알림(정본 U5 `planHarnessMemoryNotice`) — 그 자리를 아는 하네스만(claude). 깨움 세션은 싣지 않는다.
        let harness_notice = match crate::adapter::file_memory_dir_under_config(self.harness) {
            Some(root) if !prepared.session.fresh_wake && !target.memory_withheld => {
                let dir = crate::harness_memory::claude_memory_dir(
                    acc.config_dir.as_deref(),
                    &self.home,
                    &prepared.session.rec.workspace_dir,
                    root,
                );
                Some(crate::harness_memory::plan_harness_memory_notice(
                    &self.state_dir,
                    &self.key,
                    &crate::harness_memory::scan_harness_memory(&dir),
                ))
            }
            _ => None,
        };
        let empty: Vec<String> = Vec::new();
        let notice_lines = harness_notice.as_ref().map_or(&empty, |n| &n.lines);
        // 앞머리 차례: 기억 → 사람 말(s31 TC3, 스레드 공통이라 먼저) → 계획판 → 부모 계획(s41 TC11) → 계획 단계 펼치기 → 메모 →
        // 작업 사실 줄(s23 TC9, 이 턴의 나만 — 가장 자주 바뀐다) → 하네스 메모리 알림. 덤프(`prompt_dump`)도 같은 함수를 쓴다.
        prepared.prompt.prompt = crate::prompt_dump::attach_head(
            &memory.turn_lines,
            &[
                &human_lines,
                &plan_pin.lines,
                &parent_lines,
                &plan_refs,
                &note_pin.lines,
                &facts_lines,
                notice_lines,
            ],
            &prepared.prompt.prompt,
        );
        // omp 는 저장소 밖 빈 폴더에서 뜬다(security B4) — 셸이 거기서 시작하므로 작업 폴더를 본문 맨 앞에 알린다(정본 1557~1560).
        if crate::adapter::uses_omp_home(self.harness) {
            let ws = &prepared.session.rec.workspace_dir;
            let leftovers = self.omp.as_ref().map(|o| {
                format!(
                    " 빈 폴더에 남긴 파일은 다음 턴 전에 {} 로 옮겨진다.",
                    crate::omp_home::omp_thread_dirs(&o.home, &self.key)
                        .leftovers
                        .display()
                )
            });
            let note = format!(
                "(작업 폴더는 {ws} 이다. 셸은 빈 폴더에서 시작하니 파일·명령은 그 경로에서 다뤄라.{})",
                leftovers.unwrap_or_default()
            );
            prepared.prompt.prompt = format!("{note}\n\n{}", prepared.prompt.prompt);
        }
        let mut sys = self.system.opts();
        sys.memory = &memory.system;
        let file = write_turn_system_prompt(&self.state_dir, &self.key, &sys).map_err(|e| {
            eprintln!("[mentionTurn] {}: 지시문 파일 쓰기 실패 — {e}", self.key);
            fail_with(matches!(
                &e,
                crate::turn_files::TurnFileError::Io { source, .. }
                    if crate::disk_full::is_storage_full(source)
            ))
        })?;
        // 지시문 플래그가 없는 하네스(codex·opencode)는 프롬프트 앞에 붙여야 닿는다(정본 `prefixesSystemPrompt`).
        prepared.prompt.prompt = crate::turn_parts::prefix_system_prompt(
            self.harness,
            &crate::prompt_system::build_system_prompt(&sys),
            &prepared.prompt.prompt,
        );
        // 승인된 스킬 동기화(#140) → 작업 폴더 설정 걷기 — 하네스가 뜨기 **전에** 끝나야 이 턴에 붙는다(정본 차례: 지시문 파일 →
        // `syncSkills` → `scrubWorkspaceSettings`). 실패는 안에서 삼키고 stderr 로만 — 턴은 그대로 간다.
        if let Some(list) = self.list_skills.as_ref() {
            let ws = Path::new(&prepared.session.rec.workspace_dir);
            crate::skills_sync::sync_skills(
                &self.state_dir,
                ws,
                list,
                crate::skills_sync::SyncSkillsOpts {
                    drop_tool_grants: self.drop_tool_grants,
                    builtins: None,
                },
            );
            // 사본을 못 남기면 띄우지 않는다 — 사람의 설정을 되돌릴 길 없이 지우지 않는다(터미널과 같다).
            crate::workspace::keep_outside_settings(
                &self.workspace_base_dir,
                &self.me_id,
                &self.key,
                ws,
            )
            .map_err(|e| {
                eprintln!("[mentionTurn] {}: {e} — 띄우지 않는다", self.key);
                fail_as(e.storage_full(), e.notice())
            })?;
            crate::skills_sync::scrub_workspace_settings(ws).map_err(|e| {
                eprintln!("[mentionTurn] {}: {e} — 띄우지 않는다", self.key);
                fail_as(e.storage_full(), e.notice())
            })?;
        }
        // codex 턴 직전 준비(c1, 정본 `syncCodexAuth` → `sweepCodexRules`) — 로그인 링크는 실패해도 가고, 규칙 지우기 실패는 띄우지 않는다.
        if self.harness == crate::adapter::AgentHarness::Codex
            && let Some(cx) = self.codex.as_ref()
        {
            cx.before_turn().map_err(|e| {
                eprintln!("[mentionTurn] {}: {e}", self.key);
                fail()
            })?;
        }
        // opencode·kilo 턴 직전 — 그 앱의 설정을 지금 MCP 표로 다시 쓴다(o1, 정본 `readTurnMcp`). 실패하면 띄우지 않는다.
        if let (Some(oc), Some(app)) = (
            self.opencode.as_ref(),
            crate::adapter::xdg_app_for(self.harness),
        ) {
            let allows = self
                .system
                .permissions
                .as_ref()
                .map(|p| p.tool_allows.clone())
                .unwrap_or_default();
            oc.before_turn(
                &app,
                self.argv.model.as_deref(),
                Some((target.channel_id.as_str(), allows.as_slice())),
            )
            .map_err(|e| {
                eprintln!("[mentionTurn] {}: opencode 홈 — {e}", self.key);
                fail()
            })?;
            if oc.lane {
                // lane data 폴더에 로그인이 남아 있으면 띄우지 않는다(security o1 조건 2, 정본 `harness_login_present`).
                if oc.lane_login_present(&app) {
                    eprintln!(
                        "[mentionTurn] {}: harness_login_present — lane opencode 로그인",
                        self.key
                    );
                    return Err(fail());
                }
                // 쓴 뒤 확인(security U2, 정본 `opencodeLaneAgentMatches`) — auto 턴의 채널 칸이 지금 규칙과 같아야 띄운다.
                if self.base.mention_permission == crate::adapter::MentionPermission::Auto {
                    crate::turn_mcp_plan::opencode_lane_agent_verified(
                        &oc.home,
                        &target.channel_id,
                        &allows,
                        &app,
                    )
                    .map_err(|_| {
                        eprintln!(
                            "[mentionTurn] {}: lane_setup — lane 채널 칸 확인 실패",
                            self.key
                        );
                        fail()
                    })?;
                }
            }
        }
        // pi 턴 직전 — 러너 루트의 `mcp.json`·`settings.json` 을 지금 MCP 표로 다시 쓴다(p2, 정본 `readTurnMcp`). 실패하면 띄우지 않는다.
        // lane 러너면 이어서 이 스레드의 홈을 짓는다(p2-2, 정본 `mentionTurn.ts` 1586) — 루트의 `settings.json`·`mcp.json` 을
        // 베끼고 링크로 남은 로그인·제공자는 뗀다. 못 지으면 띄우지 않는다.
        let mut turn_pi_home = None;
        if crate::adapter::uses_pi_home(self.harness)
            && let Some(pi) = self.pi.as_ref()
        {
            pi.ensure().map_err(|e| {
                eprintln!("[mentionTurn] {}: pi 홈 — {e}", self.key);
                fail()
            })?;
            if pi.lane {
                let home =
                    crate::pi_lane::ensure_pi_lane_thread(&pi.home, &self.key).map_err(|e| {
                        eprintln!(
                            "[mentionTurn] {}: pi lane 스레드 홈 — {}",
                            self.key,
                            e.local_detail()
                        );
                        fail()
                    })?;
                turn_pi_home = Some(home);
            }
        }
        // omp 턴 직전(o2, 정본 `mentionTurn.ts` 1655~1669) — 러너 루트를 지금 MCP 표로 다시 쓰고, 스레드마다 고정한 빈 cwd 를 짓고,
        // 남은 것을 옮기고, cwd 와 그 위 폴더에 저장소 설정 이름이 있으면 거절하고, 세션 헤더를 그 cwd 로 미리 쓴다.
        // 홈이 없거나 하나라도 못 하면 띄우지 않는다(정본은 던진다).
        let mut omp_thread = None;
        let mut omp_notice: Option<String> = None;
        if crate::adapter::uses_omp_home(self.harness) {
            let Some(omp) = self.omp.as_ref() else {
                eprintln!("[mentionTurn] {}: omp 턴인데 omp 홈이 없다", self.key);
                return Err(fail());
            };
            let Some(sid) = prepared.session.rec.session_id.as_deref() else {
                eprintln!("[mentionTurn] {}: omp 턴인데 세션 id 가 없다", self.key);
                return Err(fail());
            };
            // 판 확인(C1, 정본 1657~1663): PTY 가 띄울 실행 파일이 확인한 판의 공식 바이너리인지 본다 — 아니어도 막지 않고
            // 경고한다(security G2). 로그에는 매 턴, 스레드에는 러너마다 한 번.
            let path = crate::turn_env::harness_path(
                self.harness,
                self.parent_env.get("PATH").map(String::as_str),
                &self.home,
            );
            if let Some(bin) = crate::omp_home::find_omp_binary(Some(&path)) {
                if crate::omp_home::omp_binary_ok(&bin, &crate::omp_home::platform_key()) {
                    eprintln!(
                        "[mentionTurn] {}: omp 실행 파일 판 확인 — 공식 바이너리",
                        self.key
                    );
                } else {
                    let notice = crate::omp_home::omp_unverified_binary_notice();
                    eprintln!("[mentionTurn] {}: {notice}", self.key);
                    if !OMP_NOTICE_SHOWN.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        omp_notice = Some(notice);
                    }
                }
            }
            omp.ensure().map_err(|e| {
                eprintln!("[mentionTurn] {}: omp 홈 — {e}", self.key);
                fail()
            })?;
            let t = omp
                .prepare_thread(
                    &self.key,
                    sid,
                    self.parent_env.get("PATH").map(String::as_str),
                )
                .map_err(|e| {
                    eprintln!("[mentionTurn] {}: omp 스레드 자리 — {e}", self.key);
                    fail()
                })?;
            // 읽기 전용 omp — 글롭이 먹어 묻지 않는다. 서버 이름으로 좁힌 글롭이 곧 목록이다(정본 1594, security R).
            if self.base.mention_permission == crate::adapter::MentionPermission::Readonly
                && let Some(spec) = crate::adapter::readonly_tools_for(self.harness)
            {
                self.argv.readonly_tool_list = Some(crate::omp_home::omp_readonly_tool_list(&spec));
            }
            omp_thread = Some(t);
        }
        if let Some(n) = omp_notice {
            self.lane_notice(target, &n);
        }
        // 하네스를 띄우기 전, **이 시도의 계정 폴더**로 작업 폴더 신뢰·bypass 수락을 적는다(정본 `mentionTurn.ts` 의 차례).
        crate::workspace_trust::prepare_harness_gates(
            self.harness,
            &prepared.session.rec.workspace_dir,
            acc.config_dir.as_deref(),
            self.codex_home.as_deref(),
            &self.home,
        );
        // API 키 턴의 전용 폴더에는 로그인이 없어 첫 실행 표시를 적어 줄 곳이 여기뿐이다. 풀 계정·기본 로그인은 건드리지 않는다.
        if self.harness == crate::adapter::AgentHarness::ClaudeCode {
            let lane = crate::account_lane::provider_lane_account(&self.state_dir);
            if acc.pool.is_none() && acc.config_dir.as_ref() == Some(&lane.config_dir) {
                crate::workspace_trust::ensure_lane_onboarding_done(&lane.config_dir);
            }
        }
        let homes = acc.homes(
            Some(&self.home),
            self.omp_home.as_deref(),
            self.codex_home.as_deref(),
        );
        let session_id = prepared.session.rec.session_id.clone();
        let workspace_dir = PathBuf::from(&prepared.session.rec.workspace_dir);
        // lane 턴의 키 받기 전 판정 재료 — 시도 경로가 lane 일 때만 쓴다. pi 스레드 홈은 위에서 지은 것(lane 러너의 pi 만).
        let lane_pre = Some(crate::turn_attempt_run::LanePre {
            model: self
                .argv
                .model
                .clone()
                .or_else(|| self.base.model.map(str::to_string)),
            workspace_dir: PathBuf::from(&prepared.session.rec.workspace_dir),
            home: self.home.clone(),
            turn_pi_home: turn_pi_home.clone(),
            omp_thread_ready: omp_thread.is_some(),
            sandbox_missing: crate::lane_sandbox::lane_sandbox_missing(self.harness),
        });
        // API 키 턴은 키를 받기 전 판정(`workspace_protected`)이 같은 것을 본다. 여기서는 사람이 읽을 까닭을 남기고 접는다.
        if self.grok_attempt.as_ref().is_some_and(|g| {
            !g.lane
                && crate::grok_home::has_project_config(
                    Path::new(&prepared.session.rec.workspace_dir),
                    &g.user_home,
                )
        }) {
            return Err(AttemptError {
                message: crate::grok_home::PROJECT_CONFIG_NOTICE.to_string(),
                ..AttemptError::default()
            });
        }
        self.prompt_file = Some(file.clone());
        self.cur = Some(Current {
            account: acc,
            prepared,
            system_prompt_file: file.to_string_lossy().into_owned(),
            cause: target.mention_id.clone(),
            memory,
            plan_pin,
            note_pin,
            harness_notice,
            turn_pi_home,
            omp_thread,
            grok_home: self.grok_attempt.as_ref().map(|g| g.turn_home(&self.key)),
            extra_mcp: self.turn_extra_mcp(),
            preset_avcs: self.turn_preset_avcs(),
            channel_id: target.channel_id.clone(),
            // 채널 최상위 글로 부른 턴은 그 글이 스레드 머리다.
            thread_root_id: if target.thread_root_id.is_empty() {
                target.mention_id.clone()
            } else {
                target.thread_root_id.clone()
            },
        });
        Ok(AttemptPrep {
            key: self.key.clone(),
            cause: target.mention_id.clone(),
            secrets: self.secrets,
            lease_dir: self
                .lease_dir
                .clone()
                .or_else(|| self.lease_dir_of.as_ref().and_then(|f| f())),
            lease_id: self.lease_id_of.as_ref().and_then(|f| f()),
            session_id,
            workspace_dir: Some(workspace_dir),
            // pi 기록은 이 시도의 홈(lane 이면 스레드 홈)의 `sessions/` 에서만 찾는다(정본 `piSessionFile(turnPiHome, ..)`).
            homes: OwnedHomes {
                pi_home: turn_pi_home_for(
                    self.harness,
                    self.pi.as_ref(),
                    self.pi_home.as_deref(),
                    &self.key,
                ),
                opencode_home: self.opencode_home.clone(),
                ..homes
            },
            lane_pre,
        })
    }

    fn mount_secrets(&mut self, cause: &str) -> Result<(), SecretMountError> {
        (self.mount)(cause)
    }

    fn spawn(&mut self, args: SpawnArgs<'_>, delivered: &mut bool) -> PtyOut {
        let base_opts = (self.pty_opts)();
        let text = self.prompt().unwrap_or_default().to_string();
        let watch = self.attempt_watch();
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        };
        // 필드를 따로 빌린다(명령은 `cur`·`base`, sink 는 `inner`) — `command_for` 와 같은 차례(시도 칸 → 계정 폴더).
        let Some(c) = self.cur.as_ref() else {
            return Err(crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other(
                "준비 없이 띄우려 했다",
            )));
        };
        // 이 시도의 표식 파일(T4c, 정본 `mcpReadyFile`·`gateFile`) — 시도가 끝나면 `markers` 가 떨어지며 지운다.
        let tui = crate::adapter::uses_tui_for_mention(self.harness).unwrap_or(false);
        let markers = crate::turn_markers::TurnMarkers::plan(
            &self.state_dir,
            &self.key,
            self.harness,
            tui,
            self.base.mention_permission,
            !args.lane_env.is_empty(),
            &mut crate::link::random_uuid,
        );
        // 승인 명령 규칙·hook(c2, 정본 `mentionTurn.ts` 1690) — 턴 열쇠가 있는 auto codex 턴에만. 규칙은 **서버 승인 목록**
        // (`permissions.tool_allows`·`reach`)에서만 온다. hook 신뢰를 확인하지 못하면 띄우지 않는다. 쓴 규칙 파일은 시도가 끝나면 지운다.
        // 규칙 파일은 TUI 로 뜨는 codex 에만 쓴다 — exec 계열은 쓰지 않는다(준비 단계의 지우기가 남은 것을 이미 걷었다).
        let codex_rules = if self.harness == crate::adapter::AgentHarness::Codex
            && crate::adapter::uses_tui_for_mention(self.harness) == Ok(true)
            && args.keys.is_some()
            && self.base.mention_permission == crate::adapter::MentionPermission::Auto
            && let Some(cx) = self.codex.as_ref()
        {
            let perms = self.system.permissions.clone().unwrap_or_default();
            let spec = cx
                .rules(
                    Path::new(&c.prepared.session.rec.workspace_dir),
                    &perms.tool_allows,
                    perms.reach.as_deref(),
                    self.base.operator_bin,
                )
                .map_err(|e| {
                    eprintln!("[mentionTurn] {}: codex 승인 명령 규칙 — {e}", self.key);
                    crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other(
                        "codex_rules_unavailable",
                    ))
                })?;
            Some((cx.clone(), spec))
        } else {
            // codex 턴인데 규칙 준비를 부르지 않은 까닭을 남긴다 — 이 자리에서 빠지면 `[codexRules]` 줄이 없어 승인 hook 이
            // 왜 꺼졌는지(`never`) 로그로 가릴 수 없었다(2026-12-10 한 기기 0.5.484 실측).
            if self.harness == crate::adapter::AgentHarness::Codex {
                eprintln!(
                    "[mentionTurn] {}: codex 승인 명령 규칙을 준비하지 않는다(tui={} keys={} auto={} codexHome={}) — 승인 요청은 never",
                    self.key,
                    crate::adapter::uses_tui_for_mention(self.harness) == Ok(true),
                    args.keys.is_some(),
                    self.base.mention_permission == crate::adapter::MentionPermission::Auto,
                    self.codex.is_some(),
                );
            }
            None
        };
        // pi API 키 연결 턴(p2-2, 정본 `mentionTurn.ts` 1678) — 그 스레드 홈의 `models.json` 에 주소와 키 파일 경로만 쓰고
        // (키 값은 들지 않는다) 하네스에는 `<lane provider>/<id>` 를 모델로 준다. 주소·키 파일·홈·모델이 하나라도 없으면 띄우지 않는다.
        let pi_lane_model = pi_lane_turn_model(
            &self.key,
            self.harness,
            &args.lane_env,
            c.turn_pi_home.as_deref(),
            self.argv.model.as_deref().or(self.base.model),
        )
        .map_err(|code| crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other(code)))?;
        // omp 턴(o2, 정본 `mentionTurn.ts` 1670~1676) — omp 는 lane 으로만 돈다. 그 스레드 agentDir 의 `models.yml` 에 주소와 키 파일
        // 경로만 쓰고(키 값은 들지 않는다) 하네스에는 `<lane provider>/<id>` 를 준다. 하나라도 없으면 띄우지 않는다.
        let omp_lane_model = omp_lane_turn_model(
            &self.key,
            self.harness,
            &args.lane_env,
            c.omp_thread.as_ref(),
            self.argv.model.as_deref().or(self.base.model),
        )
        .map_err(|code| crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other(code)))?;
        let grok_lane_model = match (self.grok_attempt.as_ref(), c.grok_home.as_deref()) {
            (Some(g), Some(home)) => grok_turn_home(
                g,
                home,
                Path::new(&c.prepared.session.rec.workspace_dir),
                &args.lane_env,
                self.argv.model.as_deref().or(self.base.model),
            )
            .map_err(|e| {
                eprintln!("[mentionTurn] {}: grok 홈 — {e}", self.key);
                crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other("lane_setup"))
            })?,
            _ => None,
        };
        let mut cmd = attempt_cmd(
            &self.base,
            &self.system,
            &self.argv,
            c,
            AttemptHomes {
                codex: self.codex_home.as_deref(),
                opencode: self.opencode_home.as_deref(),
                pi: c.pi_home(self.pi_home.as_deref()),
                omp: self.omp_home.as_deref(),
                grok: c.grok_home.as_deref(),
                opencode_turn_config: args.opencode_turn_config,
            },
            args.turn_id,
        );
        if let Some(m) = pi_lane_model
            .as_deref()
            .or(omp_lane_model.as_deref())
            .or(grok_lane_model)
        {
            cmd.model = Some(m);
        }
        cmd.gate_file = markers.gate.as_deref();
        cmd.mcp_ready_file = markers.mcp_ready.as_deref();
        cmd.codex_hook_spec = codex_rules.as_ref().and_then(|(_, (s, _))| s.as_deref());
        // 승인 요청 hook 신뢰를 확인한 턴만 codex 가 승인을 묻는다(on-request) — 그 물음은 hook 이 harkroom 카드로 넘긴다.
        cmd.codex_approval_hook = codex_rules.as_ref().is_some_and(|(_, (_, a))| *a);
        // PTY 옵션은 **이 시도의 값으로** 채운다(정본 `mentionTurn.ts` 의 `deps.runTurn(plan, {...})`) — 기본값(`/`·주입 없음)으로
        // 하네스가 뜨는 길을 남기지 않는다. 작업 폴더가 비었거나 상대 경로면 띄우지 않는다.
        let mut opts = attempt_pty_options(
            base_opts,
            self.harness,
            &c.prepared.session.rec.workspace_dir,
            text,
            self.turn_timeout_ms,
        )
        .map_err(|why| crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other(why)))?;
        markers.apply(opts.inject.as_mut());
        let marker_key = self.key.clone();
        let mcp = args.mcp_config_path.to_string_lossy().into_owned();
        let pargs = PtyTurnArgs {
            lane_env: &args.lane_env,
            keys: args.keys,
            mcp_config_path: &mcp,
            parent_env: &self.parent_env,
            home: Path::new(&self.home),
        };
        // 감시 루프는 **이 시도의 자리**(`self.watch`, `bind_live(Some)` 가 새로 만든 것)와 띄우는 자리에서 지은 감시 목록
        // (`args.notice`)을 받아 PTY 옆에서 돈다.
        let inner = &mut self.inner;
        let slot = self.slot.clone();
        let pty_slot = self.slot.clone();
        let stop_on_spawn = move || slot.stop_requested();
        let ctx = LoopCtx {
            turn_id: args.turn_id.to_string(),
            session_id: c.prepared.session.rec.session_id.clone(),
            workspace_dir: Some(PathBuf::from(&c.prepared.session.rec.workspace_dir)),
            turn_started_at_ms: now(),
            turn_start_seq: i64::try_from(crate::turn_prep::turn_start_seq(&c.prepared.fed.thread))
                .unwrap_or(i64::MAX),
            claude_config_dir: c.account.config_dir.clone(),
            opencode_home: self.opencode_home.clone(),
            pi_home: self
                .pi_turn_base
                .is_some()
                .then(|| {
                    turn_pi_home_for(
                        self.harness,
                        self.pi.as_ref(),
                        self.pi_home.as_deref(),
                        &self.key,
                    )
                })
                .flatten(),
            ended: Arc::new(AtomicBool::new(false)),
        };
        self.last_ctx = Some(ctx.clone());
        // 정본 `sessionTranscriptGrewSince(harness, sessionId, turnStartedAtMs, { configDir })` — 이 시도의 계정 폴더·세션·시작 시각.
        let (probe_harness, probe_session, probe_since, probe_config, probe_home) = (
            self.harness,
            ctx.session_id.clone(),
            ctx.turn_started_at_ms,
            ctx.claude_config_dir.clone(),
            self.home.clone(),
        );
        // 이 시도가 도는 동안 이 스레드의 로그 줄에 세션 표지를 건다(세션을 아직 모르면 스레드 열쇠).
        let _log_scope = harkroom_proto::log_line::scope(Some(
            ctx.session_id.as_deref().unwrap_or(self.key.as_str()),
        ));
        // 턴 시작 때의 기록 길이 — 탐침은 꼬리가 아니라 이 자리부터 읽는다(입력 줄 뒤에 큰 요청 기록 줄이 붙는다).
        let probe_from = crate::harness_errors::session_transcript_len(
            probe_harness,
            probe_session.as_deref(),
            crate::harness_errors::TranscriptDirs {
                config_dir: probe_config.as_deref(),
                home: Some(probe_home.as_path()),
            },
        );
        let confirm_probe = move || {
            crate::harness_errors::session_transcript_grew_since(
                probe_harness,
                probe_session.as_deref(),
                probe_since,
                probe_from,
                crate::harness_errors::TranscriptDirs {
                    config_dir: probe_config.as_deref(),
                    home: Some(probe_home.as_path()),
                },
            )
        };
        // 사람 부르기(정본 `callHuman`) — 이 시도의 감시 자리·멘션·계정 순번으로. 통지는 턴마다 한 번(`GateState`).
        let gate_state = std::cell::RefCell::new(crate::turn_gate::GateState::default());
        let human_ctx = crate::turn_gate::CallHumanCtx {
            account_label: c
                .account
                .name
                .clone()
                .unwrap_or_else(|| "(기본)".to_string()),
            // 이 시도의 계정을 계정 축에서 다시 찾아 순번을 싣는다(턴 줄 칩과 같은 `account_ranks`) — 이름은 싣지 않는다.
            ranks: crate::turn_io::gate_ranks(ranks_of(
                &self.lane,
                match (&c.account.name, &c.account.config_dir) {
                    (Some(name), Some(dir)) => Some(ClaudeAccount {
                        name: name.clone(),
                        config_dir: dir.clone(),
                        pool: c.account.pool.clone(),
                    }),
                    _ => None,
                }
                .as_ref(),
            )),
            mention_id: c.cause.clone(),
            session_key: ctx.session_id.clone().unwrap_or_else(|| self.key.clone()),
        };
        let (human_watch, human_post, human_relay, human_key) = (
            watch.clone(),
            self.post_gate_fail.as_ref(),
            args.relay,
            self.key.clone(),
        );
        // 관문 해소 표시(2-c) — 프롬프트가 들어가면 이 시도가 세운 시작 관문 통지 줄에 ✅ 를 단다(실패는 로그만).
        let (gate_ref, react_gate, react_key) =
            (&gate_state, self.react_gate.as_ref(), self.key.clone());
        let injected = move || {
            let Some(react) = react_gate else { return };
            crate::turn_gate::mark_gate_resolved(
                &mut gate_ref.borrow_mut(),
                |id, emoji| react(id, emoji),
                |line| eprintln!("[mentionTurn] {react_key}: {line}"),
            );
        };
        let human_slot = self.slot.clone();
        let human = move |screen: &str, kind: crate::pty::AttentionKind| {
            // 물러나는(drain) 러너의 관문에는 아무도 답할 수 없다 — 화면·중계가 이미 새 러너로 넘어갔다(앱 업데이트 고아 턴).
            // 사람을 부르지 않고(통지·터미널 열기 없음) 물러나기 길로 접는다. 감시 루프가 다음 주기에 거둔다.
            if human_slot.fold_if_draining(true) {
                eprintln!(
                    "[mentionTurn] {}: 물러나는 중에 관문이 떴다 — 사람을 부르지 않고 접는다(새 러너가 다시 띄운다)",
                    human_ctx.mention_id
                );
                return;
            }
            let mut w = human_watch.lock().unwrap_or_else(|e| e.into_inner());
            let mut io = HumanIo {
                post: human_post,
                relay: human_relay,
                key: &human_key,
            };
            crate::turn_gate::call_human(
                &mut w.end,
                &mut gate_ref.borrow_mut(),
                &human_ctx,
                screen,
                kind,
                &mut io,
            );
        };
        // 사람의 [중단] 이 이 시도를 그 자리에서 거둘 수 있게 닫개를 슬롯에 적는다. 시도가 끝나면 비운다.
        self.slot
            .set_stop_now(Some(crate::turn_watch::stop_on_watch(&watch)));
        let out = run_beside(&watch, &args.notice, &ctx, self.watch_loop.as_ref(), || {
            // 띄운 PTY 손잡이를 슬롯에 적는다 — 물러날 때 유예가 지나면 그 프로세스 그룹에 SIGKILL 한다(P2). 시도가 끝나면 비운다.
            let mut pty_sink = SlotPtySink {
                inner,
                slot: &pty_slot,
            };
            let mut delivered_sink = DeliveredSink {
                inner: &mut pty_sink,
                delivered,
            };
            let mut watch_sink = WatchSink {
                inner: &mut delivered_sink,
                watch: watch.clone(),
                now_ms: &now,
                stop_on_spawn: Some(&stop_on_spawn),
            };
            // 표식(MCP 준비·관문 신호)을 답하는 자리 — 나머지 갈래는 안쪽으로 넘긴다.
            let mut marker_sink = crate::turn_markers::MarkerSink {
                inner: &mut watch_sink,
                markers: &markers,
                key: &marker_key,
                confirm: Some(&confirm_probe),
                human: Some(&human),
                injected: Some(&injected),
            };
            match args.relay {
                Some(r) => {
                    // 이 시도의 계획에서 입력 가능 여부를 읽어 세션에 적는다(security 후속 — 늘 참이던 값을 계획에 잇는다).
                    r.session()
                        .restate_accepts_input(crate::pty::accepts_pty_input(cmd.stdin_file));
                    let mut s = RelaySink {
                        inner: &mut marker_sink,
                        relay: r,
                    };
                    spawn_pty_turn(&cmd, pargs, opts, &mut s)
                }
                None => spawn_pty_turn(&cmd, pargs, opts, &mut marker_sink),
            }
        });
        self.slot.set_pty(None);
        self.slot.set_stop_now(None);
        // 끝난 차례를 러너가 거둔 시도면 적어 둔다 — 턴 종료 줄이 exitCode 143 을 실패처럼 보이지 않게 가른다.
        if crate::turn_failure::ended_by_reclaim(&crate::turn_watch::lock_watch(&watch).end) {
            self.slot.note_reaped();
        }
        // 이 시도가 쓴 승인 명령 규칙 파일을 지운다(c2) — 다음 턴은 그 턴의 서버 목록으로 다시 쓴다.
        if let Some((cx, _)) = &codex_rules {
            cx.end_turn();
        }
        // 정지 화면 판정용 — 지우기(`markers` 떨어짐) 전에 읽는다(정본은 지운 뒤 읽어 늘 0, 모듈 머리 주석).
        self.last_gate = markers.gate_snapshot();
        out
    }

    fn outcome(
        &mut self,
        attempted: Attempted<PtyOut>,
        secrets: &TurnSecrets,
        live: &LiveTurn,
    ) -> Result<TurnOk, AttemptError> {
        let (end, screen, thread_unreadable) = {
            let w = self.watch.lock().unwrap_or_else(|e| e.into_inner());
            (w.end.clone(), w.screen_text(), w.thread_unreadable)
        };
        let o = OutcomeCtx {
            // 띄우지 못한 시도(문맥 없음)는 빈 문맥 — 기록을 읽을 세션도 없다.
            ctx: self.last_ctx.clone().unwrap_or_default(),
            screen,
            thread_unreadable,
            gate_signal: self.last_gate,
        };
        (self.outcome)(attempted, secrets, live, &end, &o)
    }

    fn after(&mut self, secrets: &TurnSecrets) -> Result<(), String> {
        let Some(ctx) = self.last_ctx.clone() else {
            return Err("띄우지 않은 시도의 턴 뒤 IO".to_string());
        };
        let (
            background_cut,
            screen_ended,
            screen_said,
            screen_record_said,
            screen_record_done,
            had_pty,
            reclaimed,
            finished,
        ) = {
            let w = self.watch.lock().unwrap_or_else(|e| e.into_inner());
            (
                w.end.background_cut.map(|n| n as usize),
                w.end.screen_ended,
                w.end.screen_said.clone(),
                w.end.screen_record_said.clone(),
                w.end.screen_record_done,
                w.end.has_controls,
                w.end.reclaimed,
                w.end.finished,
            )
        };
        let res = (self.after)(
            secrets,
            &AfterCtx {
                ctx: ctx.clone(),
                background_cut,
                screen_ended,
                screen_said,
                screen_record_said,
                screen_record_done,
                had_pty,
                reclaimed,
                finished,
                human_canceled: self.slot.human_canceled(),
            },
        );
        // 성공한 턴만(턴 뒤 IO 까지 끝난 때) — 알린 기억을 저장하고(깨움 세션은 저장하지 않는다) 실은 recall 을 센다(정본
        // `commit`·`recordRecall`). `run_attempt` 는 성공한 시도에만 `after` 를 부른다.
        if res.is_ok()
            && let Some(c) = &self.cur
        {
            if !c.prepared.session.fresh_wake {
                c.memory.commit(ctx.session_id.as_deref());
                c.plan_pin.commit(ctx.session_id.as_deref());
                c.note_pin.commit(ctx.session_id.as_deref());
                if let Some(n) = &c.harness_notice {
                    n.commit();
                }
            }
            if !c.memory.recalled.is_empty()
                && let Some(f) = &self.record_recall
                && let Err(e) = f(&c.memory.recalled, &ctx.turn_id)
            {
                eprintln!(
                    "[mentionTurn] {}: recall 집계 실패(턴은 계속한다) — {e}",
                    self.key
                );
            }
        }
        // 이 턴에 부른 스킬을 서버에 남긴다(정본 `recordSkillUse`) — 설정 화면의 사용 횟수와 「안 쓰는 후보」의 재료다. 성공한
        // 턴만 센다: 실패한 시도까지 세면 다시 돈 턴이 같은 스킬을 두 번 센다.
        if res.is_ok()
            && let Some(f) = &self.record_skill_use
        {
            let used = crate::harness_errors::read_skill_uses(
                self.harness,
                ctx.session_id.as_deref(),
                crate::harness_errors::TranscriptDirs {
                    config_dir: ctx.claude_config_dir.as_deref(),
                    home: Some(self.home.as_path()),
                },
                ctx.turn_started_at_ms,
            );
            if !used.is_empty()
                && let Err(e) = f(&used)
            {
                eprintln!(
                    "[mentionTurn] {}: 스킬 사용 기록 실패(턴은 계속한다) — {e}",
                    self.key
                );
            }
        }
        res
    }

    fn account_ranks(&self, account: Option<&ClaudeAccount>) -> (Option<Option<u32>>, Option<u32>) {
        ranks_of(&self.lane, account)
    }

    fn needs_readonly_tool_query(&self) -> bool {
        self.base.mention_permission == crate::adapter::MentionPermission::Readonly
            && crate::adapter::readonly_tools_for(self.harness).is_some_and(|s| s.list.is_some())
    }

    /// 정본 `listPiMcpTools({ command, args: allowlist.list, env: piMcpListEnv(..), cwd })` — env 는 허용 목록 + 소켓·runnerId +
    /// 그 턴의 다리 열쇠 + 이 시도의 pi 홈(lane 이면 스레드 홈)뿐이다. cwd 는 워크스페이스가 아니라 그 pi 홈이다(저장소의 `.pi/`
    /// 를 안 보게). pi 홈을 모르면 묻지 않는다.
    fn query_readonly_tools(
        &self,
        bridge_key: &str,
    ) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
        let spec = crate::adapter::readonly_tools_for(self.harness)?;
        let args: Vec<String> = spec.list?.iter().map(|a| a.to_string()).collect();
        let pi_home = self.cur.as_ref()?.pi_home(self.pi_home.as_deref())?;
        let mut env = crate::pi_home::pi_mcp_list_env(
            &self.parent_env,
            &self.home,
            Some(pi_home),
            bridge_key,
        );
        // 띄울 때와 같은 실행 파일로 묻는다 — 런처를 거치면 사람 설치 폴더를 건드린다(`pi_launch.rs`, security 감②).
        let launch = crate::pi_launch::resolve_pi_launch(&env);
        crate::pi_launch::apply_pi_launch_env(&mut env, &launch);
        crate::pi_home::list_pi_mcp_tools(Path::new(&launch.command), &args, &env, pi_home)
    }

    fn set_readonly_tools(
        &mut self,
        discovered: Option<&std::collections::BTreeMap<String, Vec<String>>>,
    ) {
        let Some(spec) = crate::adapter::readonly_tools_for(self.harness) else {
            return;
        };
        if discovered.is_none()
            || spec
                .mcp_servers
                .iter()
                .any(|s| discovered.and_then(|d| d.get(*s)).is_none_or(Vec::is_empty))
        {
            eprintln!(
                "[mentionTurn] {}: 읽기 전용 — MCP 도구 이름을 못 받아 내장 읽기 도구만 연다",
                self.key
            );
        }
        self.argv.readonly_tool_list = Some(crate::pi_home::readonly_tool_list(&spec, discovered));
    }
}

/// 이 멘션의 pi 홈(정본 `turnPiHome`) — lane 러너면 그 스레드 홈(`pi_lane_thread_home`, 짓는 것은 `prepare`), 아니면 러너 루트.
/// pi 가 아니면 `None`. 사람의 `~/.pi` 는 돌려주지 않는다.
pub(crate) fn turn_pi_home_for(
    harness: crate::adapter::AgentHarness,
    pi: Option<&crate::pi_prep::PiPrep>,
    root: Option<&Path>,
    key: &str,
) -> Option<PathBuf> {
    if !crate::adapter::uses_pi_home(harness) {
        return None;
    }
    match pi {
        Some(p) if p.lane => Some(crate::pi_lane::pi_lane_thread_home(&p.home, key)),
        Some(p) => Some(p.home.clone()),
        None => root.map(Path::to_path_buf),
    }
}

/// pi API 키 연결 턴의 띄우기 직전 몫(p2-2, 정본 `mentionTurn.ts` 1678) — 그 스레드 홈의 `models.json` 에 주소와 키 파일 경로만
/// 쓰고(키 값은 들지 않는다) 하네스에 줄 모델 이름 `<lane provider>/<id>` 를 돌려준다. pi 가 아니거나 lane env 가 없으면 `None`.
/// 주소·키 파일·스레드 홈·모델이 하나라도 없거나 쓰지 못하면 오류 코드(`lane_unset`·`bad_model`·`lane_setup`) — 띄우지 않는다.
pub(crate) fn pi_lane_turn_model(
    key: &str,
    harness: crate::adapter::AgentHarness,
    lane_env: &crate::turn_launch_io::LaneEnv,
    turn_pi_home: Option<&Path>,
    model: Option<&str>,
) -> Result<Option<String>, &'static str> {
    use crate::turn_env_plan::{LaneHarnessModel, lane_harness_model};
    if !crate::adapter::uses_pi_home(harness) || lane_env.is_empty() {
        return Ok(None);
    }
    let m = lane_harness_model(harness, Some(lane_env), turn_pi_home, model).map_err(|e| {
        eprintln!("[mentionTurn] {key}: pi lane 모델 — {}", e.code());
        e.code()
    })?;
    let (LaneHarnessModel::Pi(hm), Some(home)) = (&m, turn_pi_home) else {
        eprintln!("[mentionTurn] {key}: pi lane 모델 — lane_unset");
        return Err("lane_unset");
    };
    let models = [hm.model_id.clone()];
    crate::pi_lane::write_pi_lane_models(
        home,
        &crate::pi_lane::PiLane {
            base_url: &hm.base_url,
            key_path: &hm.key_path,
            models: &models,
        },
    )
    .map_err(|e| {
        eprintln!(
            "[mentionTurn] {key}: pi lane models.json — {}",
            e.local_detail()
        );
        "lane_setup"
    })?;
    Ok(m.run_model(true, harness, model))
}

/// omp 턴의 띄우기 직전 몫(o2, 정본 `mentionTurn.ts` 1670~1676) — 그 스레드 agentDir 의 `models.yml` 에 주소와 키 파일 경로만
/// 쓰고(키 값은 들지 않는다) 하네스에 줄 모델 이름 `<lane provider>/<id>` 를 돌려준다. omp 가 아니면 `None`. omp 는 lane 으로만
/// 돌아 lane env 가 비어도 `lane_unset` 이다. 스레드 자리가 없거나 쓰지 못하면 `lane_setup` — 띄우지 않는다.
pub(crate) fn omp_lane_turn_model(
    key: &str,
    harness: crate::adapter::AgentHarness,
    lane_env: &crate::turn_launch_io::LaneEnv,
    thread: Option<&crate::omp_home::OmpThreadDirs>,
    model: Option<&str>,
) -> Result<Option<String>, &'static str> {
    use crate::turn_env_plan::{LaneHarnessModel, lane_harness_model};
    if !crate::adapter::uses_omp_home(harness) {
        return Ok(None);
    }
    let Some(t) = thread else {
        eprintln!("[mentionTurn] {key}: omp lane 모델 — 스레드 자리 없음");
        return Err("lane_setup");
    };
    let env = (!lane_env.is_empty()).then_some(lane_env);
    let m = lane_harness_model(harness, env, None, model).map_err(|e| {
        eprintln!("[mentionTurn] {key}: omp lane 모델 — {}", e.code());
        e.code()
    })?;
    let LaneHarnessModel::Omp(hm) = &m else {
        return Err("lane_unset");
    };
    let models = [hm.model_id.clone()];
    crate::omp_home::write_omp_lane_models(
        &t.agent_dir,
        &crate::omp_home::OmpLane {
            base_url: &hm.base_url,
            key_path: &hm.key_path,
            models: &models,
        },
    )
    .map_err(|e| {
        eprintln!("[mentionTurn] {key}: omp lane models.yml — {e}");
        "lane_setup"
    })?;
    Ok(m.run_model(true, harness, model))
}

/// grok 홈을 이 턴에 맞춘다. lane 턴이면 모델 항목까지 적고 하네스에 줄 항목 이름을 돌려준다.
fn grok_turn_home(
    g: &crate::grok_home::GrokPrep,
    home: &Path,
    workspace: &Path,
    lane_env: &crate::turn_launch_io::LaneEnv,
    model: Option<&str>,
) -> Result<Option<&'static str>, String> {
    use crate::grok_home::{GROK_LANE_BASE_URL_ENV, GROK_LANE_MODEL, GrokLane, grok_model_ok};
    if g.lane != !lane_env.is_empty() {
        return Err("lane_unset".into());
    }
    if !g.lane {
        return g.ensure(home, workspace, None).map(|()| None);
    }
    let base_url = lane_env
        .get(GROK_LANE_BASE_URL_ENV)
        .filter(|u| crate::pi_lane::lane_base_url_ok(u))
        .ok_or("lane_unset")?;
    let model = model.filter(|m| grok_model_ok(m)).ok_or("bad_model")?;
    g.ensure(home, workspace, Some(&GrokLane { base_url, model }))
        .map(|()| Some(GROK_LANE_MODEL))
}

/// 시도 하나의 명령 옵션(`spawn`·`command_for` 가 같이 쓴다) — 지시문 입력 칸(argv) → 시도 칸 → 계정 폴더 → codex 격리 홈.
/// codex 홈을 여기서 싣지 않으면 codex 턴은 조립에서 `codexHome` 이 비어 뜨지 않는다(실물 턴에서 잡힘, #2142).
/// 시도 명령에 싣는 하네스 홈들.
struct AttemptHomes<'s> {
    codex: Option<&'s Path>,
    opencode: Option<&'s Path>,
    pi: Option<&'s Path>,
    omp: Option<&'s Path>,
    grok: Option<&'s Path>,
    /// 계획이 지은 opencode 턴 설정(다리 열쇠 자리, `OPENCODE_CONFIG`) — `spawn` 만 안다. 빠지면 열쇠 opencode 턴은 조립에서 안 뜬다.
    opencode_turn_config: Option<&'s Path>,
}

fn attempt_cmd<'s>(
    base: &TurnCommandOptions<'s>,
    system: &'s SystemInputs,
    argv: &'s OwnedArgv,
    c: &'s Current,
    homes: AttemptHomes<'s>,
    turn_id: &'s str,
) -> TurnCommandOptions<'s> {
    let mut cmd = attempt_command_for_account(
        &with_argv(base, system, argv),
        &c.account,
        &c.prepared.session,
        &c.system_prompt_file,
        &c.cause,
        turn_id,
    );
    cmd.codex_home = homes.codex;
    cmd.opencode_home = homes.opencode;
    cmd.pi_home = homes.pi;
    cmd.grok_home = homes.grok;
    if homes.grok.is_some() {
        // 오퍼레이터의 판정이 파일 도구를 이 폴더 안으로 묶는다.
        cmd.workspace_dir = Some(Path::new(&c.prepared.session.rec.workspace_dir));
    }
    cmd.opencode_turn_config = homes.opencode_turn_config;
    cmd.extra_mcp_servers = &c.extra_mcp;
    cmd.preset_avcs = c.preset_avcs;
    cmd.turn_channel = Some(c.channel_id.as_str()).filter(|s| !s.is_empty());
    cmd.turn_thread = Some(c.thread_root_id.as_str()).filter(|s| !s.is_empty());
    // 턴 도중 새 글 hook(PostToolUse, 정본 `mentionTurn.ts` `postToolSinceSeq: turnStartSeq`) — 지시문이 「hook 이 붙는다」고
    // 적는 바로 그 판정(`new_posts_hook`)일 때만 이 시도가 먹인 스레드의 마지막 seq 부터 묻게 싣는다. 빠지면 지시문은 hook 을
    // 약속하는데 argv 에는 없어 사람의 「멈춰」 글이 도는 턴에 닿지 않는다(Rust 러너 이전 때 빠졌던 줄).
    if system
        .permissions
        .as_ref()
        .is_some_and(|p| p.new_posts_hook)
    {
        cmd.post_tool_since_seq = Some(
            i64::try_from(crate::turn_prep::turn_start_seq(&c.prepared.fed.thread))
                .unwrap_or(i64::MAX),
        );
    }
    // omp: 러너 홈·스레드 자리·작업 폴더(조립이 cwd 가 작업 폴더 밖인지 본다). 스레드 자리가 없으면 조립에서 안 뜬다.
    if let Some(t) = c.omp_thread.as_ref() {
        cmd.omp_home = homes.omp;
        cmd.omp_thread = Some(crate::turn_command::OmpThread {
            cwd: &t.cwd,
            agent_dir: &t.agent_dir,
        });
        cmd.workspace_dir = Some(Path::new(&c.prepared.session.rec.workspace_dir));
    }
    cmd
}

/// s20 TC12b — 로컬로 지은 층 전문(`lines`)을 서버 문서의 같은 층 글로 바꾼다. 서버 문서에 그 층이 없으면(읽기 사이에 지워짐 등)
/// 로컬 그대로 둔다. 글자가 다르면 길이만 로그에 남긴다(남의 글자는 남기지 않는다) — 정본은 서버다.
fn take_server_layer(lines: &mut Vec<String>, server: Option<&str>, what: &str, key: &str) {
    let Some(text) = server else {
        eprintln!(
            "[mentionTurn] {key}: 서버 턴 맥락 문서에 {what} 층이 없다 — 로컬 조립으로 싣는다"
        );
        return;
    };
    let local = lines.join("\n");
    if local != text {
        eprintln!(
            "[mentionTurn] {key}: {what} 층이 로컬 조립과 다르다(로컬 {}자·서버 {}자) — 서버 문서로 싣는다",
            local.chars().count(),
            text.chars().count()
        );
    }
    *lines = text.split('\n').map(str::to_owned).collect();
}

#[cfg(test)]
#[path = "mention_parts_tests.rs"]
mod tests;

/// 띄운 순간의 PTY 손잡이를 멘션 슬롯에 적는 sink 덧씌우개(P2 물러나기 SIGKILL). 나머지 갈래는 안쪽 sink 로 넘긴다.
struct SlotPtySink<'s, S: PtyTurnSink> {
    inner: &'s mut S,
    slot: &'s LiveSlot,
}

impl<S: PtyTurnSink> crate::pty_turn::PromptHooks for SlotPtySink<'_, S> {
    fn wait_for_ready(&mut self) -> bool {
        self.inner.wait_for_ready()
    }
    fn wait_for_settled(&mut self, ready: bool, waited_ms: u64) {
        self.inner.wait_for_settled(ready, waited_ms)
    }
    fn gate_signal(&mut self) -> u64 {
        self.inner.gate_signal()
    }
    fn confirm_probe(&mut self) -> bool {
        self.inner.confirm_probe()
    }
}

impl<S: PtyTurnSink> PtyTurnSink for SlotPtySink<'_, S> {
    fn on_spawn(&mut self, controls: crate::pty_turn::PtyControls) {
        self.slot.set_pty(Some(controls.clone()));
        self.inner.on_spawn(controls)
    }
    fn on_output(&mut self, frame: &[u8]) {
        self.inner.on_output(frame)
    }
    fn on_injected(&mut self) {
        self.inner.on_injected()
    }
    fn on_attention(&mut self, screen: &str, kind: crate::pty::AttentionKind) {
        self.inner.on_attention(screen, kind)
    }
    fn on_resize(&mut self, cols: u16, rows: u16) {
        self.inner.on_resize(cols, rows)
    }
    fn on_turn_gate(&mut self, screen: &str) {
        self.inner.on_turn_gate(screen)
    }
}

impl<P: PrepareIo, S: PtyTurnSink> Drop for MentionParts<'_, P, S> {
    /// 멘션(턴)이 끝나면 그 스레드의 지시문 파일을 지운다 — 정상·패닉 풀림 모두.
    fn drop(&mut self) {
        if let Some(p) = self.prompt_file.take() {
            crate::turn_files::remove_system_prompt_file(&p);
        }
    }
}
