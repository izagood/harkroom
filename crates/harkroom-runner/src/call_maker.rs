//! 실물 짓개(L3c-2) — [`RunnerMaker`] 가 [`CallMaker`] 를 채운다. 정본 `main.ts` 의 턴 deps 조립(멘션 하나의 러너 쪽 재료)이다.
//!
//! **멘션마다 새 값**(security L3c-2 ④): 짓개가 쥐는 것은 러너 수명 값(설정·세션 저장소·기억 캐시·이름 표·묶음 손님)뿐이다.
//! 감시 입력·턴 뒤 설정(`AfterConfig`)·결과 접기 설정(`OutcomeConfig`)·명령 옵션은 `call_inputs` 한 번에 **소유본으로 새로**
//! 짓고, 그 멘션의 닫개가 가져간다. 두 멘션이 동시에 지어도 서로의 값을 빌리지 않는다.
//!
//! - **서버 길은 묶음 하나뿐이다**: 기억은 짓개가 쥔 `Arc<AgentClients>` 의 MCP 로만 읽는다. 몸통(`BodyShared.clients`)은
//!   [`RunnerMaker::clients`] 로 **같은 묶음**을 받아 쥔다(main.rs, L3d). 기억은 계정 단위(core·mem/*)라 채널 인자가 없다 —
//!   그 에이전트 계정 것만 실린다.
//! - **계정 축은 기본 로그인 하나**(`vec![None]`): 계정 폴더는 `None`, 기록 찾기는 홈 기본(`cfg.home`). 계정 풀 배정은 L3c-3.
//! - **지시문 파일 자리는 그대로**(`state_dir`, 카드 답 대기) — `MentionParts::prepare` 가 쓴다.
//! - 정본과 다른 점: 스레드별 기억 고정·recall(`plan_memory`)은 아직 안 이어져 있다 — 지시문에는 기억 캐시 읽기만 실린다.
//!   PTY 옵션은 시도마다 `attempt_pty_options` 가 채우고(T3), 부모 env 는 main.rs 가 채운다.
//! - 마운트한 비밀의 가림 자리는 시도를 준비할 때 임대 장부에서 받는다(`LeaseBook::lease_dir`, T3a).
//!
//! main.rs 가 부른다(L3d). B4-5 스위치는 꺼져 있다. 자리만 채운 곳의 정본 목록은 #2107 PR 본문에 있다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use crate::adapter::{AgentHarness, MentionPermission};
use crate::memory_cache::MemoryCache;
use crate::memory_pin::MemoryContext;
use crate::mention_body::CallMaker;
use crate::mention_call::{BaseInputs, BundleParts, CallInputs};
use crate::mention_clients::{AgentClients, AgentLink};
use crate::mention_hooks::LeaseBook;
use crate::mention_inputs::{MentionReads, SystemContext, report_promise};
use crate::mention_ledger::{thread_key, work_turn_key};
use crate::mention_parts::{MentionParts, SystemInputs, no_mount};
use crate::mention_target::{MentionTarget, TargetWake};
use crate::mention_turn_parts::{SilentCaller, silent_turn_caller};
use crate::mention_watch::{MentionWatchInputs, PROBE_MS};
use crate::pty_turn::{PtyTurnOptions, PtyTurnSink};
use crate::session_store::SessionStore;
use crate::turn_after_source::{AfterConfig, after_source_owned};
use crate::turn_command::TurnCommandOptions;
use crate::turn_end::EndConfig;
use crate::turn_notice::NudgeCaller;
use crate::turn_outcome_source::{OutcomeConfig, outcome_source_owned};
use crate::turn_preset::{TurnMode, chrome_turn_for};
use crate::turn_success::SuccessTarget;

/// 러너 수명 설정(기동 때 한 번).
#[derive(Clone, Debug)]
pub struct MakerConfig {
    pub operator_bin: String,
    pub command_hook: bool,
    pub post_tool_hook: bool,
    /// 이 머신이 Claude in Chrome 을 열 수 있는가(오퍼레이터 env `HARKROOM_CHROME_HOST`, 정본 `deps.chromeHost`).
    pub chrome_host: bool,
    /// 상태 폴더 — 지시문 파일 자리(카드 답 대기, 지금 자리 그대로).
    pub state_dir: PathBuf,
    /// 오퍼레이터가 쓴 기본 MCP 설정(`HARKROOM_MCP_CONFIG`).
    pub mcp_config_path: PathBuf,
    pub runner_env: BTreeMap<String, String>,
    /// 하네스 자식에 물려줄 부모 env(main.rs 가 채운다).
    pub parent_env: BTreeMap<String, String>,
    pub pat: String,
    /// 기본 로그인의 홈 — 기록 찾기의 기준.
    pub home: PathBuf,
    pub turn_timeout_ms: u64,
    pub harness_stall_ms: u64,
    /// 스레드별 작업 폴더의 뿌리(정본 `workspaceBaseDir`) — 멘션마다 그 스레드 폴더를 [`crate::workspace`] 로 짓는다.
    pub workspace_base_dir: PathBuf,
    pub me_id: String,
    /// 이 러너 프로세스의 스레드 임대 holder(기동 때 무작위, `ThreadClaims` 와 같은 값).
    pub claim_holder: String,
    pub can_register_turn_keys: bool,
    /// PTY 원시 출력 녹화 폴더(정본 `config.ptyRecordDir`, `AGENT_PTY_RECORD_DIR` 절대 경로, 기본 `None` = 끔). 폴더 0700·파일 0600.
    pub pty_record_dir: Option<PathBuf>,
    /// codex 격리 홈(c1, 정본 `codexHome`) — main.rs 가 기동 때 정한다. 없으면 codex 턴은 `codex_home_missing` 으로 안 뜬다.
    pub codex: Option<crate::codex_prep::CodexPrep>,
    /// opencode·kilo 격리 XDG 홈(o1, 정본 `opencodeHome`) — main.rs 가 기동 때 정한다. 없으면 그 하네스 턴은 조립에서 안 뜬다.
    pub opencode: Option<crate::opencode_prep::OpencodePrep>,
    /// pi 격리 홈(p2, 정본 `piHome`) — main.rs 가 기동 때 정한다. 없으면 pi 턴은 조립에서 안 뜬다(`MissingHome`).
    pub pi: Option<crate::pi_prep::PiPrep>,
    /// grok 러너 홈 자리.
    pub grok: Option<crate::grok_home::GrokPrep>,
    /// omp 러너 전용 홈(o2, 정본 `ompHome`) — main.rs 가 기동 때 정한다. 없으면 omp 턴은 준비에서 안 뜬다.
    pub omp: Option<crate::omp_prep::OmpPrep>,
    /// 에이전트별 codex 쓰기 폴더를 실제 경로로 확인하는 관문(홈·에이전트 데이터 폴더) — 기본값이면 홈을 몰라 모든 쓰기 폴더를 버린다.
    pub writable_guard: crate::turn_preset::WritableRootGuard,
}

/// 배치마다 갱신하는 이름 표 — 이름은 바뀔 수 있어 멘션을 지을 때 꺼낸 **사본**을 쓴다.
#[derive(Clone, Debug, Default)]
pub struct Names {
    pub channel_names: HashMap<String, String>,
    /// 계정 id → handle.
    pub handles: HashMap<String, String>,
    pub me_handle: String,
    /// 에이전트 계정 id(모르면 `None` — 침묵 통지는 사람 쪽으로 틀린다).
    pub agent_ids: Option<HashSet<String>>,
}

/// MCP 인증 거절 알림(정본 `mcp.authRejected`) — main.rs 가 링크로 잇는다.
pub type ReportAuth = Box<dyn Fn(&[String], i64) + Send + Sync>;

/// 실물 짓개.
pub struct RunnerMaker<L: AgentLink> {
    cfg: MakerConfig,
    mcp_config: String,
    clients: Arc<AgentClients<L>>,
    store: Arc<SessionStore>,
    /// 턴마다 정한 작업 폴더 — 작업 폴더 지문([`Self::mark_resolver`])이 읽는다.
    folders: Arc<crate::workspace::TurnFolders>,
    memory: MemoryCache,
    /// 계정 축(L3c-3b). 없으면 기본 로그인 하나(`[None]`) — API 키 lane 러너는 L3c-3d 가 채운다.
    accounts: Option<Arc<crate::account_lane::AccountLaneHub>>,
    /// codex 계정 축(C1b). codex 풀 설정이 없으면 빈 축(`[None]`)이라 codex 턴은 지금 길(`active.json` 계정)로 돈다.
    pool_accounts: std::collections::HashMap<
        harkroom_accounts::AccountHarness,
        Arc<crate::account_lane::AccountLaneHub>,
    >,
    /// API 키 연결(lane, 정본 `createProviderLane`) — lane 러너만 있다(L3c-3d2).
    provider_lane: Option<Arc<crate::provider_lane::ProviderLane>>,
    names: RwLock<Names>,
    report_auth: ReportAuth,
    /// 중계 세션 장부(정본 `relay`) — 멘션마다 세션을 연다. 없으면 턴은 관찰 없이 돈다(시험).
    relay: Option<Arc<crate::relay_session::RelaySessions>>,
    /// 도는 새 터미널 턴(분기 ③) 목록 — 러너가 물러날 때 회수한다(정본 `shutdown` 의 `live` 순회).
    interactive: interactive_spawn::Roster,
}

/// 실물 PTY sink — 기본 메서드만(감시·전달 표지는 `MentionParts` 가 감싼다).
#[derive(Default)]
pub struct RunnerSink;
impl crate::pty_turn::PromptHooks for RunnerSink {}
impl PtyTurnSink for RunnerSink {}

pub(crate) fn now_u64() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_i64() -> i64 {
    i64::try_from(now_u64()).unwrap_or(i64::MAX)
}

fn log_line(l: &str) {
    eprintln!("{l}");
}

fn nudge_caller(c: SilentCaller) -> NudgeCaller {
    match c {
        SilentCaller::Agent => NudgeCaller::Agent,
        SilentCaller::Human => NudgeCaller::Human,
        SilentCaller::Delegated => NudgeCaller::Delegated,
        SilentCaller::Wake => NudgeCaller::Wake,
        SilentCaller::DelegationOutcome => NudgeCaller::DelegationOutcome,
    }
}

/// 그 멘션의 깨움 사유(정본 `target.wake?.reason ?? ''`).
fn wake_reason(t: &MentionTarget) -> String {
    match &t.wake {
        Some(TargetWake::Scheduled(w)) => w.reason.clone(),
        Some(TargetWake::AskAnswered(w)) => w.reason.clone(),
        Some(TargetWake::AskClosed(r)) => (*r).to_string(),
        Some(TargetWake::UiAction(_)) => crate::prompt_turn::UI_ACTION_REASON.to_string(),
        None => String::new(),
    }
}

/// 그 멘션의 성공 판정 대상(정본 `target.wake`·`scheduledWake`·`wake.watch`·`delegatedBy`·보고처 약속).
fn success_target(t: &MentionTarget, promise: bool) -> SuccessTarget {
    SuccessTarget {
        wake: t.wake.is_some(),
        scheduled_wake: t.scheduled_wake(),
        watch: matches!(&t.wake, Some(TargetWake::Scheduled(w)) if w.watch),
        delegated_by: t.delegated_by.is_some(),
        report_promise: promise,
    }
}

impl<L: AgentLink> RunnerMaker<L> {
    pub fn new(cfg: MakerConfig, clients: Arc<AgentClients<L>>, report_auth: ReportAuth) -> Self {
        Self {
            mcp_config: cfg.mcp_config_path.to_string_lossy().into_owned(),
            store: Arc::new(SessionStore::new(cfg.state_dir.join("sessions.json"))),
            folders: Arc::default(),
            accounts: None,
            pool_accounts: std::collections::HashMap::new(),
            provider_lane: None,
            memory: MemoryCache::new(&cfg.state_dir),
            names: RwLock::new(Names::default()),
            clients,
            cfg,
            report_auth,
            relay: None,
            interactive: interactive_spawn::Roster::default(),
        }
    }

    /// 중계 세션 장부를 붙인다(기동 때 한 번, `Arc` 로 감싸기 전). 링크에 꽂힌(`wire`·`attach_link`) 장부여야 한다.
    pub fn set_relay(&mut self, relay: Arc<crate::relay_session::RelaySessions>) {
        self.relay = Some(relay);
    }

    /// 스레드 기록 — 계정 축의 스레드 고정(`claudeAccount`·`claudePool`·세션 id)을 읽는 쪽과 같은 장부다.
    pub fn store(&self) -> Arc<SessionStore> {
        Arc::clone(&self.store)
    }

    /// N2 — 「턴 키 → 지문을 뜰 범위」. 폴더는 그 턴의 부품을 지을 때 정한 것이고(임대는 그 뒤에 받는다), 거기에 그 스레드의 턴이
    /// 만든 worktree 목록 파일을 더한다. 이 프로세스가 그 턴의 부품을 지은 적이 없으면 폴더가 비고, 지문은 「모름」이 된다.
    pub fn mark_resolver(&self) -> crate::workdir_mark::Resolver {
        let folders = Arc::clone(&self.folders);
        let state = self.cfg.state_dir.clone();
        let home = self.cfg.home.to_string_lossy().into_owned();
        Box::new(move |k| crate::workdir_mark::Scope {
            base: folders.get(k).into_iter().collect(),
            store: Some(crate::workdir_mark::store_file(&state, k)),
            home: home.clone(),
        })
    }

    /// 계정 축을 붙인다(기동 때 한 번, `Arc` 로 감싸기 전).
    pub fn set_accounts(&mut self, hub: crate::account_lane::AccountLaneHub) {
        self.accounts = Some(Arc::new(hub));
    }

    /// claude 밖 하네스 하나의 계정 축을 붙인다(C1b codex → H11c-2 B1 하네스별, 기동 때 한 번). 같은 하네스를 다시 주면 덮는다.
    pub fn set_pool_accounts(
        &mut self,
        harness: harkroom_accounts::AccountHarness,
        hub: crate::account_lane::AccountLaneHub,
    ) {
        self.pool_accounts.insert(harness, Arc::new(hub));
    }

    /// 그 하네스의 계정 축(C1b → H11c-2 B1·B2) — claude 면 claude 축, 자기 축으로 풀을 돌리는 하네스([`crate::adapter::own_pool_axis`])면
    /// 그 하네스의 축, 그 밖(축 없는 하네스)은 `None`. 자기 축이 붙지 않았으면(lane 러너·기동 때 못 읽음) `None` — 부르는 쪽은 기본 축(`[None]`)으로 돈다.
    pub fn hub_for(
        &self,
        harness: AgentHarness,
    ) -> Option<&Arc<crate::account_lane::AccountLaneHub>> {
        match crate::adapter::axis_of(harness) {
            crate::adapter::AxisOf::Own(own) => self.pool_accounts.get(&own),
            crate::adapter::AxisOf::Claude => self.accounts.as_ref(),
            // H11c-2 B2 — 축 없는 하네스는 claude 축을 빌리지 않는다(security s146: claude 계정 표식·세션 회전).
            crate::adapter::AxisOf::None => None,
        }
    }

    /// lane 을 붙인다(기동 때 한 번, lane 러너만).
    pub fn set_provider_lane(&mut self, lane: crate::provider_lane::ProviderLane) {
        self.provider_lane = Some(Arc::new(lane));
    }

    /// 몸통(`BodyShared.clients`)이 쥘 묶음 — 짓개와 **같은** 묶음이다(서버 길은 하나).
    pub fn clients(&self) -> Arc<AgentClients<L>> {
        Arc::clone(&self.clients)
    }

    /// 배치마다 이름 표를 바꾼다.
    pub fn set_names(&self, n: Names) {
        *self.names.write().unwrap_or_else(|p| p.into_inner()) = n;
    }

    /// 배치 머리의 기억 rev(정본 `noteRev`).
    pub fn note_memory_rev(&self, rev: Option<&str>) {
        self.memory.note_rev(rev);
    }

    fn names(&self) -> Names {
        self.names.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// opencode·kilo 격리 홈을 정한다(o1, main.rs 가 기동 때 한 번).
    pub fn set_opencode(&mut self, opencode: crate::opencode_prep::OpencodePrep) {
        self.cfg.opencode = Some(opencode);
    }

    /// pi 격리 홈을 정한다(p2, main.rs 가 기동 때 한 번).
    pub fn set_grok(&mut self, grok: crate::grok_home::GrokPrep) {
        self.cfg.grok = Some(grok);
    }

    pub fn set_pi(&mut self, pi: crate::pi_prep::PiPrep) {
        self.cfg.pi = Some(pi);
    }

    /// omp 러너 전용 홈을 정한다(o2, main.rs 가 기동 때 한 번).
    pub fn set_omp(&mut self, omp: crate::omp_prep::OmpPrep) {
        self.cfg.omp = Some(omp);
    }

    /// codex 격리 홈을 정한다(c1, main.rs 가 기동 때 한 번).
    pub fn set_codex(&mut self, codex: crate::codex_prep::CodexPrep) {
        self.cfg.codex = Some(codex);
    }

    /// 백그라운드 회차가 쓸 계정 폴더 — 지금 축의 첫 계정(정본 `liveLane.current().lane[0]`). 없으면 기본 로그인.
    /// 턴 칸 답에 풀이 실려 온 백그라운드 회차의 계정 폴더(CR5) — 그 풀의 첫 계정. 풀지 못하면 `Err` 다(기동 때 축으로 대신
    /// 돌리지 않는다). 풀 이름은 오류 글에 싣지 않는다.
    /// `model` 은 그 회차가 돌 모델(정의) — 풀 안 계정을 그 모델의 주간 창으로도 거른다.
    pub fn bg_account_dir_in_pool(
        &self,
        key: &str,
        pool: &str,
        model: Option<&str>,
    ) -> Result<PathBuf, String> {
        self.accounts
            .as_ref()
            .map(|hub| hub.lane_for_turn(key, model, Some(pool)))
            .and_then(|lane| lane.into_iter().next().flatten())
            .map(|a| a.config_dir)
            .ok_or_else(|| "이 회차에 정해진 계정 풀을 이 기기에서 풀지 못했다".to_string())
    }

    pub fn bg_account_dir(&self) -> Option<PathBuf> {
        let lane = match self.accounts.as_ref() {
            Some(hub) => hub.current_lane(),
            None => crate::account_lane::fallback_lane(&self.cfg.runner_env, &self.cfg.state_dir),
        };
        lane.into_iter().next().flatten().map(|a| a.config_dir)
    }
    pub fn config(&self) -> &MakerConfig {
        &self.cfg
    }
}

impl<L, S> CallMaker<L, S> for RunnerMaker<L>
where
    L: AgentLink + Send + Sync,
    S: PtyTurnSink + Default,
{
    fn system_context(&self, target: &MentionTarget, reads: &MentionReads) -> SystemContext<'_> {
        let n = self.names();
        // 기억은 짓개가 쥔 묶음으로만 읽는다(그 에이전트 계정 것). 사본도 서버도 못 읽으면 기억 절을 「못 읽음」으로.
        let memory = match self.memory.read(self.clients.mcp()) {
            Ok(r) => MemoryContext::Read(r),
            Err(e) => {
                eprintln!("[mentionTurn] 기억을 못 읽었다 — 기억 절 없이 돈다: {e}");
                MemoryContext::Unavailable
            }
        };
        SystemContext {
            handle: n.me_handle,
            channel_name: n
                .channel_names
                .get(&target.channel_id)
                .cloned()
                .unwrap_or_default(),
            memory,
            operator_bin: &self.cfg.operator_bin,
            harness: harness_of(&reads.def),
            command_hook: self.cfg.command_hook,
            post_tool_hook: self.cfg.post_tool_hook,
            lane: self.provider_lane.is_some(),
            // lane 턴이면 그 턴 모델 id(정본 `laneModel: deps.providerEnv ? providerLaneModelId(turnModel.model) : null`).
            lane_model: self.provider_lane.as_ref().and_then(|_| {
                crate::opencode_home::provider_lane_model_id(reads.turn_model.model.as_deref())
            }),
            turn_budget_ms: self.cfg.turn_timeout_ms,
        }
    }

    fn call_inputs<'a>(
        &'a self,
        clients: &'a AgentClients<L>,
        book: &'a LeaseBook,
        target: &MentionTarget,
        reads: MentionReads,
        mut system: SystemInputs,
    ) -> CallInputs<'a, L, S> {
        let c = &self.cfg;
        let harness = harness_of(&reads.def);
        let n = self.names();
        // P2a C — 턴 키(작업이 있으면 `채널/뿌리#작업`): 세션·작업 폴더·지시문 파일이 작업마다 나뉜다.
        let key = work_turn_key(
            &thread_key(&target.channel_id, Some(&target.thread_root_id)),
            target.work_id.as_deref(),
        );
        let anchor = Some(target.thread_root_id.clone());
        let caller = nudge_caller(silent_turn_caller(
            n.agent_ids.as_ref(),
            target,
            std::slice::from_ref(&target.mention_row),
        ));
        let promise = report_promise(target);
        let home = Some(c.home.clone());
        let lane_on = self.provider_lane.is_some();

        let mut watch = MentionWatchInputs {
            key: key.clone(),
            me_id: c.me_id.clone(),
            channel_id: target.channel_id.clone(),
            anchor: anchor.clone(),
            harness,
            home: home.clone(),
            // omp 기록(`sessions/`)은 러너 omp 홈에서만 찾는다(정본 `ompSessionFile(deps.ompHome, ..)`).
            omp_home: c.omp.as_ref().map(|o| o.home.clone()),
            // codex 끝말(rollout)은 러너 codex 홈에서만 찾는다(정본 `codexSessionsDir(deps.codexHome)`).
            codex_home: c.codex.as_ref().map(|x| x.home.clone()),
            // pi 기록(`sessions/`)은 이 턴의 pi 홈(API 키 연결이면 스레드 홈)에서만 찾는다 — 띄울 때 쓰는 홈과 같은 계산.
            pi_home: crate::mention_parts::turn_pi_home_for(harness, c.pi.as_ref(), None, &key),
            // 작업 폴더를 정한 뒤 채운다(아래).
            opencode: None,
            workspace_dir: None,
            end_cfg: EndConfig {
                stall_ms: i64::try_from(c.harness_stall_ms).unwrap_or(i64::MAX),
                ..EndConfig::new(c.turn_timeout_ms)
            },
            // lane 의 TUI 하네스만 재촉한다(정본 `providerEnv !== null && usesTui`).
            lane_tui: lane_on && crate::adapter::uses_tui_for_mention(harness).unwrap_or(false),
            caller,
            report_auth: &*self.report_auth,
            clock: now_i64,
            probe_ms: PROBE_MS,
        };
        let mut after_inner = after_source_owned(AfterConfig {
            key: key.clone(),
            me_id: c.me_id.clone(),
            channel_id: target.channel_id.clone(),
            anchor,
            mention_id: target.mention_id.clone(),
            caller,
            // 대리 글은 API 키 연결 턴에만(정본 `recordProxy: providerEnv !== null`) — 기본 로그인은 끈다. 머리는 부른 사람
            // handle(정본 `proxyHead: \`@${callerHandle}\n\n\``) — 모르면 비운다.
            proxy_head: if lane_on {
                target
                    .mention_row
                    .get("authorId")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|id| n.handles.get(id))
                    .map(|h| format!("@{h}\n\n"))
                    .unwrap_or_default()
            } else {
                String::new()
            },
            record_proxy: lane_on,
            wake_reason: wake_reason(target),
            background_wait_ms: c.turn_timeout_ms,
            target: success_target(target, promise.is_some()),
            harness,
            home: home.clone(),
            promise,
        });
        let after: crate::mention_call::AfterSource<'a> =
            Box::new(move |a, rows| after_inner(a, rows));
        // 그 스레드의 작업 폴더(정본 `resolveWorkspaceDir`) — 새 스레드마다 다른 폴더, 같은 스레드는 같은 폴더. 짓지 못하면 이 멘션은
        // 띄우지 않는다: 준비 구간 패닉은 몸통 지킴(L3a)이 장부·자리·임대를 놓는다(다음 폴이 다시 받는다).
        let workspace = crate::workspace::resolve_workspace_dir(
            &c.workspace_base_dir,
            &c.me_id,
            &key,
            reads
                .def
                .get("workingDir")
                .and_then(serde_json::Value::as_str),
            &crate::workspace::exec_command,
        )
        .unwrap_or_else(|e| panic!("작업 폴더를 짓지 못했다: {e}"))
        .to_string_lossy()
        .into_owned();
        // N2 — 턴이 실제로 돌 폴더를 적어 둔다. 세션 기록이 있으면 준비(`prepare_turn`)가 그 기록의 폴더를 쓴다 — 같은 차례로 고른다.
        let runs_in: PathBuf = self
            .store
            .get(&key)
            .map_or_else(|| PathBuf::from(&workspace), |r| r.workspace_dir.into());
        // 세션 기록의 폴더는 위의 폴더 짓기를 지나지 않는다 — 쓴 때를 여기서 적는다.
        crate::clone_cleanup::note_use(&c.workspace_base_dir, &runs_in)
            .unwrap_or_else(|e| panic!("작업 폴더를 준비하지 못했다: {e}"));
        crate::mcp_away::note_folder(&runs_in);
        system.mcp_left_out = crate::mcp_away::left_out(&c.mcp_config_path);
        self.folders.note(&key, runs_in);
        // opencode·kilo 차례 끝 조회(정본 `probeOpencodeTurnState`) — 그 스레드 작업 폴더에서, 허용 목록 env 로 묻는다(#2147).
        watch.opencode = crate::turn_probe_make::opencode_query(
            harness,
            &c.parent_env,
            &c.home,
            c.opencode.as_ref().map(|o| o.home.as_path()),
            std::path::Path::new(&workspace),
        )
        .map(std::sync::Arc::new);
        watch.workspace_dir = Some(std::path::PathBuf::from(&workspace));
        // 계정 축이 볼 모델 — 하네스에 넘기는 값과 같은 것(스레드 지정 → 정의).
        let lane_model = reads.turn_model.model.clone();
        // H6 — 이 부품을 지은 모델·effort. 임대가 다른 값을 실었으면 문지기가 다시 짓게 한다(`MentionDeps::harness_gate`).
        let built_model = crate::mention_deps::BuiltModel {
            model: reads.turn_model.model.clone(),
            effort: reads.turn_model.effort.clone(),
        };
        let argv = owned_argv(
            &key,
            harness,
            system.read_only,
            reads.turn_model.model.clone(),
            reads.turn_model.effort.clone(),
        );
        let outcome = OutcomeConfig {
            harness,
            home,
            turn_timeout_ms: c.turn_timeout_ms,
            harness_stall_ms: c.harness_stall_ms,
            turn_model: Some(reads.turn_model),
            stop_requested_at: reads
                .def
                .get("stopRequestedAt")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        };
        let (pkey, handles) = (key.clone(), n.handles);
        // 마운트한 비밀을 꼬리·통지·기록에서 가릴 바늘 자리(정본 `secretNeedles(cause)`) — 임대는 부품을 지은 뒤 받으므로 시도
        // 준비 때 묻는다.
        let lease_cause = target.mention_id.clone();
        // 서버가 맥락을 가르는 턴에만 싣는다. 정리 회차는 시킨 사람이 없다.
        let read_cause = (target.context_asker.is_some() && target.bg_round.is_none())
            .then(|| target.mention_id.clone());
        let (gate_channel, gate_anchor) = (
            target.channel_id.clone(),
            Some(target.thread_root_id.clone()),
        );
        // 정본 `main.ts:76` `recordDir: config.ptyRecordDir`(`AGENT_PTY_RECORD_DIR`, 기본 끔).
        let record_dir = c.pty_record_dir.clone();
        // 칩이 보는 계정 축(정본 `liveLane.snapshot()`) — 멘션마다 지금 값.
        let lane_snapshot = self
            .hub_for(harness)
            .map(|h| h.snapshot())
            .unwrap_or_default();
        // 이 턴에 Claude in Chrome 을 여는가(정본 `chromeTurnFor(def, deps.chromeHost)`) — 소유자가 켰고 이 머신이 열 수 있을 때만.
        let chrome_enabled = reads
            .def
            .get("chromeEnabled")
            .and_then(serde_json::Value::as_bool);
        // 에이전트별 codex 샌드박스 열 칸(네트워크 허용·추가 쓰기 폴더) — 칸이 없으면 기본(지금 그대로).
        // 쓰기 폴더는 이 기기의 실제 경로로 한 번 더 확인한다(루트·홈·에이전트 데이터 폴더와 겹치면 버림).
        let codex_sandbox = crate::turn_preset::CodexSandbox::from_def(&reads.def)
            .confined(&c.writable_guard, &|l| eprintln!("{l}"));
        let build_parts = Box::new(move |b: BundleParts<'a, L>| {
            let perm = if system.read_only {
                MentionPermission::Readonly
            } else {
                MentionPermission::Auto
            };
            let mut base =
                TurnCommandOptions::new(harness, TurnMode::Mention, perm, &c.operator_bin);
            base.mcp_config_path = &self.mcp_config;
            base.command_hook = system.permissions.as_ref().is_some_and(|p| p.command_hook);
            base.chrome = chrome_turn_for(chrome_enabled, Some(perm), Some(c.chrome_host));
            base.codex_sandbox = codex_sandbox.clone();
            let mut p = MentionParts::with_parts(
                b.io,
                &self.store,
                base,
                system,
                // 작업 폴더는 시도마다 `attempt_pty_options` 가 채운다 — 여기서는 비워 둬, 빠뜨리면 띄우기 직전 검사에 걸린다.
                Box::new(move || PtyTurnOptions {
                    record_dir: record_dir.clone(),
                    ..PtyTurnOptions::at(PathBuf::new())
                }),
                S::default(),
                outcome_source_owned(outcome),
                b.after,
                no_mount(),
            );
            p.key = pkey;
            p.me_id = c.me_id.clone();
            p.handles = handles;
            p.state_dir = c.state_dir.clone();
            p.new_workspace_dir = workspace;
            p.workspace_base_dir = c.workspace_base_dir.clone();
            p.home = c.home.clone();
            p.parent_env = c.parent_env.clone();
            if let Some(oc) = c.opencode.clone() {
                p.opencode_home = Some(oc.home.clone());
                p.opencode = Some(oc);
            }
            if let Some(pi) = c.pi.clone() {
                p.pi_home = Some(pi.home.clone());
                p.pi = Some(pi);
            }
            p.grok = c.grok.clone();
            if let Some(omp) = c.omp.clone() {
                p.omp_home = Some(omp.home.clone());
                p.omp = Some(omp);
            }
            // codex 턴은 **그 턴의 계정 홈**으로 돈다(security S5) — 활성 계정의 홈을 지금 정하고, 그 뒤로는 바꾸지 않는다.
            // 못 정하면 홈을 비운다 — 띄우기 직전 `codex_home_missing` 으로 막힌다(남의 로그인으로 돌지 않게).
            let codex = match c.codex.as_ref() {
                Some(cx) if harness == crate::adapter::AgentHarness::Codex => cx
                    .for_turn(&|l| eprintln!("{l}"))
                    .map_err(|e| eprintln!("[mentionTurn] codex 계정 홈을 맞추지 못했다: {e}"))
                    .ok(),
                other => other.cloned(),
            };
            if let Some(cx) = codex {
                let codex_home = cx.home.clone();
                p.codex_home = Some(cx.home.clone());
                p.codex = Some(crate::codex_prep::CodexTurn {
                    prep: cx,
                    deps: std::sync::Arc::new(crate::codex_prep::SystemCodexDeps::new(
                        c.parent_env.get("PATH").map(String::as_str),
                        &c.home,
                        &codex_home,
                    )),
                });
            }
            p.slot = b.slot;
            p.watch_loop = Some(b.watch_loop);
            p.argv = argv;
            // 턴 프롬프트의 「지금 시각」 줄 — 시도마다 그 순간을 잰다(정본 `now: new Date()`).
            p.clock = Some(crate::local_clock::turn_clock_now);
            let id_cause = lease_cause.clone();
            p.lease_id_of = Some(Box::new(move || book.lease_id(&id_cause)));
            p.lease_dir_of = Some(Box::new(move || book.lease_dir(&lease_cause)));
            // 사람 부르기의 관문 통지(정본 `harkroom.fail(channelId, gateNotice, anchor, …)`) — 이 에이전트 묶음으로, 이 스레드에.
            let (gate_mcp, gate_channel, gate_anchor) =
                (clients.mcp(), gate_channel.clone(), gate_anchor.clone());
            // 관문 해소 표시(2-c) — 풀린 관문 통지 줄에 ✅. 같은 묶음·같은 채널로.
            let (react_mcp, react_channel) = (clients.mcp(), gate_channel.clone());
            p.react_gate = Some(Box::new(move |id, emoji| {
                react_mcp
                    .add_reaction(&react_channel, id, emoji)
                    .map_err(|e| e.message)
            }));
            p.post_gate_fail = Some(Box::new(move |f| {
                let opts = crate::turn_io::gate_fail_opts(f);
                let sent =
                    gate_mcp.fail_message(&gate_channel, &f.body, gate_anchor.as_deref(), &opts);
                // 새 코드(주입 미확인)를 모르는 옛 서버는 입력 검증에서 거절한다 — 그때는 코드 없이 한 번 더 남긴다
                // (통지가 통째로 사라지는 것보다 보통 실패 글이 낫다).
                let sent = match (sent, crate::turn_io::without_new_code(&opts)) {
                    (Err(_), Some(plain)) => gate_mcp.fail_message(
                        &gate_channel,
                        &f.body,
                        gate_anchor.as_deref(),
                        &plain,
                    ),
                    (r, _) => r,
                };
                sent.map(|(_, id)| id).map_err(|e| e.message)
            }));
            // 기억 recall(정본 `searchMemory(q, RECALL_MAX_ITEMS + 3, o)`)·실은 recall 세기(`memory.recalled`) — 이 에이전트 묶음으로만.
            let mcp = clients.mcp();
            p.recall_search = Some(Box::new(move |q, o| {
                let v = mcp
                    .search_memory(
                        q,
                        u32::try_from(crate::memory_pin::RECALL_MAX_ITEMS + 3).unwrap_or(5),
                        &o.exclude,
                        None,
                        o.focus.as_deref(),
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::from_value(v).map_err(|e| e.to_string())
            }));
            p.record_recall = Some(Box::new(move |keys, turn_id| {
                mcp.record_recall(keys, turn_id).map_err(|e| e.to_string())
            }));
            // 스레드 메모·계획판 읽기(정본 `readThreadNote`·`readThreadPlan`) — 이 에이전트 묶음으로만.
            // 원인 글을 싣는다 — 서버가 시킨 사람별로 가를 때 이 턴이 누구 쪽인지 그 글에서 정한다.
            let causes: [Option<String>; 3] = std::array::from_fn(|_| read_cause.clone());
            let [note_cause, plan_cause, context_cause] = causes;
            p.read_note = Some(Box::new(move |root| {
                mcp.read_thread_note(root, note_cause.as_deref())
                    .map_err(|e| e.to_string())
            }));
            p.read_plan = Some(Box::new(move |root| {
                mcp.read_thread_plan(root, plan_cause.as_deref())
                    .map_err(|e| e.to_string())
            }));
            // 서버 턴 맥락 문서(s20 TC12b) — 메모·계획판 전문의 글자를 서버에서 받는다. 실패하면 위 읽기로 로컬 조립.
            p.read_context = Some(Box::new(move |root| {
                mcp.read_turn_context(root, context_cause.as_deref())
                    .map_err(|e| e.to_string())
            }));
            // 사람 말 층의 로컬 조립 읽기(s31 TC3) — 서버 문서에 그 층이 없을 때만 쓴다.
            p.read_messages = Some(Box::new(move |args| {
                mcp.read_messages(args.clone()).map_err(|e| e.to_string())
            }));
            // 승인된 스킬(정본 `syncSkills(..., { dropToolGrants: Boolean(deps.providerEnv) })`) — lane 턴은 도구를 여는
            // frontmatter 를 가진 스킬을 깔지 않는다.
            let rest = clients.rest();
            p.list_skills = Some(Box::new(move || {
                rest.list_approved_skills()
                    .map(|v| {
                        v.into_iter()
                            .map(|s| crate::skills_sync::Skill {
                                slug: s.slug,
                                body: s.body,
                            })
                            .collect()
                    })
                    .map_err(|e| e.message)
            }));
            p.drop_tool_grants = lane_on;
            // 부른 스킬 보고(정본 `recordSkillUse`) — 이 에이전트 묶음으로.
            let usage_rest = clients.rest();
            p.record_skill_use = Some(Box::new(move |slugs| {
                usage_rest.record_skill_use(slugs).map_err(|e| e.message)
            }));
            // lane 판 경고 한 줄(정본 `deps.harkroom.progress`) — 이 에이전트 묶음으로.
            let progress_mcp = clients.mcp();
            p.post_progress = Some(Box::new(move |channel, body, anchor| {
                progress_mcp
                    .progress(channel, body, anchor)
                    .map(|_| ())
                    .map_err(|e| e.message)
            }));
            p.turn_timeout_ms = c.turn_timeout_ms;
            p.lane = lane_snapshot;
            p
        });
        CallInputs {
            key,
            // 계정 축(L3c-3b): 스레드별 고르기 → 지운 계정 거르기. 축이 없는 러너(API 키 lane)는 기본 로그인 하나.
            // 모델은 스레드 지정 → 정의 순으로 푼 이 턴의 모델이다 — 풀 순서·풀 안 계정 판정이 그 모델의 주간 창도 본다.
            lane: match self.hub_for(harness) {
                Some(hub) => {
                    let hub = Arc::clone(hub);
                    // 턴 칸 답에 실려 온 풀(CR5)은 그 턴만의 강제 풀이다 — 그 하네스의 계정 축으로 풀 수 있을 때만 읽는다
                    // (claude, C2 부터 codex). 정해진 풀을 못 풀면(없는 풀·빈 계정 폴더) `lane_for_turn` 이 빈 축 → 턴 실패다 —
                    // 기동 축·`active.json` 기본 로그인으로 넘어가지 않는다(security C1b 후속 ①).
                    let clients = Arc::clone(&self.clients);
                    let turn_pools = crate::adapter::turn_pool_capable(harness);
                    Box::new(move |k: &str, _a: &str| {
                        let pool = clients.rest().slot_pool(k);
                        // 풀을 턴마다 고를 수 없는 하네스에 풀이 정해져 왔다 — 기동 때 계정으로 대신 돌리지 않고 턴을 실패로 닫는다.
                        if pool.is_some() && !turn_pools {
                            return turn_pool_unsupported();
                        }
                        hub.lane_for_turn(k, lane_model.as_deref(), pool.as_deref())
                    })
                }
                // 축 묶음이 없어도 lane 러너는 lane 전용 폴더로만 띄운다(기본 로그인 길 0, L3c-3d).
                None => {
                    let lane = crate::account_lane::fallback_lane(&c.runner_env, &c.state_dir);
                    let clients = Arc::clone(&self.clients);
                    // 계정 축이 없는 러너는 정해진 풀을 풀 수 없다 — 기본 로그인으로 대신 돌리지 않는다.
                    Box::new(move |k: &str, _a: &str| match clients.rest().slot_pool(k) {
                        Some(_) => turn_pool_unsupported(),
                        None => lane.clone(),
                    })
                }
            },
            now: now_u64,
            claim_holder: Some(&c.claim_holder),
            log: &log_line,
            watch,
            after,
            build_parts,
            base: BaseInputs {
                harness,
                built_model: Some(built_model),
                can_register_turn_keys: c.can_register_turn_keys,
                state_dir: &c.state_dir,
                mcp_config_path: &c.mcp_config_path,
                runner_env: &c.runner_env,
                pat: &c.pat,
                lane: self
                    .provider_lane
                    .as_deref()
                    .map(|l| l as &dyn crate::turn_lane_first::LaneSource),
            },
        }
    }
    fn open_relay(
        &self,
        slot: &crate::turn_attempt_account::LiveSlot,
        target: &MentionTarget,
        harness: AgentHarness,
    ) -> Option<Arc<crate::relay_session::SessionHandle>> {
        let relay = self.relay.as_ref()?;
        Some(Arc::new(relay.open_session(
            crate::relay_session::OpenSessionInput {
                agent_account_id: self.cfg.me_id.clone(),
                channel_id: target.channel_id.clone(),
                thread_root_id: Some(target.thread_root_id.clone()),
                work_id: target.work_id.clone(),
                cause_message_id: Some(target.mention_id.clone()),
                harness: harness.as_str().to_string(),
                mode: None,
                // 첫 값일 뿐이다 — 계획(`TurnCommandOptions.stdin_file`)은 시도마다 지어지므로, 띄우기 직전에 그 시도의
                // 계획에서 다시 읽어 고쳐 알린다(`SessionHandle::restate_accepts_input`, 정본 `acceptsPtyInput(plan)`).
                // 그 전에는 입력 통로가 없어(`bind_input` 은 spawn 때) 이 값이 무엇이든 입력은 닿지 않는다.
                // 계정 칩도 시도마다 `RelayAttempt::begin` 이 싣는다.
                accepts_input: crate::pty::accepts_pty_input(None::<&str>),
                claude_account_rank: None,
                claude_pool_rank: None,
                on_viewer_count: None,
                // 사람이 [중단] 을 눌렀다 — 죽이는 것은 장부가 아니라 그 멘션 자리(지금 시도·다음 시도 관문)다.
                on_cancel: Some(crate::turn_attempt_account::cancel_hook(slot)),
            },
        )))
    }
}

/// 정해진 풀을 쓸 수 없는 턴의 계정 축 — 비어 있어 턴이 실패로 닫힌다. 풀 이름은 적지 않는다.
fn turn_pool_unsupported() -> crate::account_assign::Lane {
    eprintln!(
        "[accounts] 이 턴에 계정 풀이 정해졌지만 이 러너는 그 풀을 턴마다 고를 수 없다 — 턴을 실패로 닫는다"
    );
    Vec::new()
}

/// 그 멘션이 읽은 정의의 하네스(정본 `mentionTurn` 이 턴마다 `def.harness` 를 쓰는 것과 같다). 기본값은 없다 — 없거나 모르는
/// 값이면 짓지 않는다: 준비 구간 패닉 → 몸통 지킴(L3a)이 장부·자리·턴 끝·임대를 놓는다. 패닉 문구는 상태 한 줄이고 값은 싣지 않는다.
pub fn harness_of(def: &serde_json::Value) -> AgentHarness {
    def.get("harness")
        .and_then(serde_json::Value::as_str)
        .and_then(AgentHarness::parse)
        .unwrap_or_else(|| {
            panic!(
                "에이전트 정의의 하네스를 쓸 수 없다(없거나 모르는 값) — 이 멘션은 띄우지 않는다"
            )
        })
}

/// 그 멘션의 명령 칸 소유본(정본 `buildTurnCommand` 의 `model`·`effort`·`readonlyToolList`). 허용 도구·머지 저장소·API 는
/// 지시문 입력에서 `with_argv` 가 싣는다.
///
/// 읽기 전용 목록: 글롭으로 좁히는 하네스(목록 명령이 없는 것)는 묻지 않고 바로 짓는다. 이름을 하네스에게 물어야 하는
/// 하네스(pi)는 여기서 `None` 으로 두고, 시도마다 그 턴의 열쇠를 맡긴 뒤 물어 채운다(`AttemptParts::set_readonly_tools`,
/// p2-2b). 채우지 못한 채 띄우려 하면 `ReadonlyToolListMissing` 으로 **띄우지 않는다**(닫히는 쪽, security L3d ①).
pub fn owned_argv(
    key: &str,
    harness: AgentHarness,
    read_only: bool,
    model: Option<String>,
    effort: Option<String>,
) -> crate::mention_parts::OwnedArgv {
    let perm = if read_only {
        MentionPermission::Readonly
    } else {
        MentionPermission::Auto
    };
    let asks_harness =
        crate::adapter::readonly_tools_for(harness).is_some_and(|s| s.list.is_some());
    let readonly_tool_list = if asks_harness {
        None
    } else {
        crate::turn_mcp_plan::turn_readonly_tools(key, harness, perm, |_| None)
    };
    crate::mention_parts::OwnedArgv {
        model,
        effort,
        readonly_tool_list,
    }
}

#[cfg(test)]
#[path = "call_maker_tests.rs"]
mod tests;

#[path = "interactive_spawn.rs"]
mod interactive_spawn;
pub use interactive_spawn::{KILL_GRACE, ORPHAN_GRACE};
