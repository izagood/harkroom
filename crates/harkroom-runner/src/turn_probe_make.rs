//! 감시 루프 짓개 실물 — [`probe_make`] 가 [`MakeLoop`] 을 돌려준다. 돌 때마다 `run_beside` 가 넘긴 **그 시도의** 감시 자리·
//! 감시 목록·시도 문맥([`LoopCtx`])만으로 탐침 IO 를 짓는다(security ②-3c 조건 ①).
//!
//! - 쥐는 것: 멘션 단위로 바뀌지 않는 설정([`ProbeLoopConfig`] — MCP 손님·채널·앵커·하네스·홈·멘션 슬롯)만.
//!   시도마다 바뀌는 값(세션 id·턴 id·턴 시작 시각·시작 seq·**계정 폴더**·**끝 신호**)은 이 값에 없다 — 인자로만 온다.
//! - 감시 자리로 가는 것: 회수 시계([`reclaim_on_watch`]), SIGTERM([`terminate_on_watch`]), PTY 쓰기([`write_on_watch`]),
//!   재촉 IO([`WatchNudgeIo`] 의 자리)는 모두 **받은 `Watch`** 로 짓는다(조건 ②).
//! - 가림 목록: 통지 sink 의 `secrets` 와 탐침의 `secrets` 는 **받은 `NoticeSecrets`** 의 사본이다.
//! - 펜스: 멘션 슬롯의 지금 걸린 시도가 임대를 잃었는가([`LiveSlot::fenced_out`]). 감시 루프는 이것을 감시 자리를 쥐지 않은 채
//!   묻는다 — 잠금 차례 watch → slot 을 거스르는 길이 없다.
//!
//! - opencode·kilo 의 차례 끝은 `opencode export` 조회([`OpencodeQuery`])로 묻는다(정본 `probeOpencodeTurnState`) — 그래야
//!   말없이 끝난 API 키 연결 턴이 [`crate::turn_probe::ProbeIo::nudge_or_expire`] 까지 간다. 조회 env 는 **허용 목록**
//!   ([`crate::pi_home::aux_query_env`], 정본 #2147 `opencodeQueryEnv`)이라 러너 링크 열쇠·턴 열쇠가 들어가지 않는다.
//!
//! - 재촉 판정의 마지막 말은 claude 기록(`read_last_assistant_text`)을 먼저, 없으면 API 키 연결 턴에 한해 하네스 자체 기록
//!   ([`lane_harness_said`] — codex rollout·opencode/kilo export)을 본다(정본 `recordSaid ?? harnessSaid`).
//!
//! - 화면 끝 감시(TUI·어댑터에 일하는 중 표지가 있는 하네스)가 끝이라 하면 하네스 자체 기록의 차례 끝([`recorded_end_reader`] —
//!   codex rollout·omp 세션)으로 확인한다. 기록이 일하는 중이라 하면 끝이 아니고, 못 읽으면 화면을 따른다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::adapter::{AgentHarness, harness_command, reads_session_transcript, uses_xdg_home};
use crate::adapter::{LastSaidRecord, last_said_record_of};
use crate::config::Env;
use crate::harness_errors::{
    MacPermissionWait, PermissionDenial, TranscriptDirs, read_last_assistant_text,
    session_transcript_mtime_ms,
};
use crate::harness_records::{
    HarnessLastSaidOpts, HarnessTurnError, OpencodeCall, read_harness_last_said,
};
use crate::mcp::HarkroomMcpClient;
use crate::mention_parts::LoopCtx;
use crate::opencode_home::opencode_dirs;
use crate::rest::RunnerLink;
use crate::turn_attempt_account::LiveSlot;
use crate::turn_end::{EndConfig, Tail};
use crate::turn_notice::NudgeCaller;
use crate::turn_nudge_io::WatchNudgeIo;
use crate::turn_probe::ProbeState;
use crate::turn_probe_io::{SpokeKey, TurnProbeIo};
use crate::turn_probe_records::{NoticeSecrets, ProbeRecords, RecordProbeState, TranscriptRecords};
use crate::turn_probe_rest::LANE_NUDGE_WAIT_MS;
use crate::turn_probe_rest::{FenceCheck, NudgeTarget, TurnProbeRest};
use crate::turn_probe_sink::McpProbeSink;
use crate::turn_probe_state::{
    OPENCODE_QUIET_MS, TranscriptTurnStateRecords, TurnStateProbe, TurnStateRecords,
};
use crate::turn_report::off_anchor_evidence;
use crate::turn_watch::{Watch, reclaim_on_watch, terminate_on_watch, write_on_watch};
use crate::turn_watch_loop::{LoopParts, MakeLoop};

/// 러너가 턴 밖에서 opencode·kilo 에 묻는 조회(`session list`·`export`)의 자리 — 소유본. 정본 `mentionTurn.ts` 의
/// `{ command: harnessCommand(h), env: opencodeQueryEnv(h, opencodeDirs(opencodeHome), process.env), cwd: rec.workspaceDir }`.
#[derive(Clone)]
pub struct OpencodeQuery {
    pub command: PathBuf,
    pub env: Env,
    pub cwd: PathBuf,
}

impl OpencodeQuery {
    /// 같은 조회를 다른 격리 홈(H11c-2 B2 — 풀 계정 홈)에 묻는다. env 의 XDG 세 자리만 그 홈으로 바꾼다 — 허용 목록 밖 값은
    /// 처음부터 없다(#2147). 시도가 풀 계정 홈으로 돌면 차례 끝·끝말·인증 실패를 그 홈의 기록에서 읽어야 한다.
    pub fn with_home(&self, opencode_home: &Path) -> OpencodeQuery {
        let d = opencode_dirs(opencode_home);
        let mut env = self.env.clone();
        for (k, v) in [
            ("XDG_CONFIG_HOME", &d.xdg_config_home),
            ("XDG_DATA_HOME", &d.xdg_data_home),
            ("XDG_STATE_HOME", &d.xdg_state_home),
        ] {
            env.insert(k.to_string(), v.to_string_lossy().into_owned());
        }
        OpencodeQuery {
            command: self.command.clone(),
            env,
            cwd: self.cwd.clone(),
        }
    }

    pub fn call(&self) -> OpencodeCall<'_> {
        OpencodeCall {
            command: &self.command,
            env: &self.env,
            cwd: &self.cwd,
        }
    }
}

/// 정본 `opencodeQueryEnv` — 허용 목록(#2147) 위에 격리 홈의 세 XDG 자리만 얹는다. 러너 링크 열쇠·턴 열쇠·그 밖의
/// `HARKROOM_*` 는 `parent` 에 있어도 들어가지 않는다(security #2147 조건 ②: 부모·`runner_env` 통째 금지).
pub fn opencode_query_env(
    harness: AgentHarness,
    parent: &BTreeMap<String, String>,
    home: &Path,
    opencode_home: &Path,
) -> Env {
    let d = opencode_dirs(opencode_home);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    crate::pi_home::aux_query_env(
        harness,
        parent,
        home,
        &[
            ("XDG_CONFIG_HOME", s(&d.xdg_config_home)),
            ("XDG_DATA_HOME", s(&d.xdg_data_home)),
            ("XDG_STATE_HOME", s(&d.xdg_state_home)),
        ],
    )
}

/// opencode·kilo 턴이고 격리 홈이 정해졌을 때만 조회 자리를 짓는다. 그 밖은 `None`(차례 끝 조회를 하지 않는다).
pub fn opencode_query(
    harness: AgentHarness,
    parent: &BTreeMap<String, String>,
    home: &Path,
    opencode_home: Option<&Path>,
    workspace_dir: &Path,
) -> Option<OpencodeQuery> {
    if !uses_xdg_home(harness) {
        return None;
    }
    Some(OpencodeQuery {
        command: PathBuf::from(harness_command(harness).ok()?),
        env: opencode_query_env(harness, parent, home, opencode_home?),
        cwd: workspace_dir.to_path_buf(),
    })
}

/// 정본 `readLaneHarnessSaid` — 화면으로 끝을 아는 하네스(codex·opencode·kilo)의 이 턴 끝말을 하네스 자체 기록에서 읽는다.
/// 부르는 쪽이 API 키 연결 턴에만 부른다(구독 턴은 기록 대리 게시를 켜지 않아 화면 답을 그대로 둔다). 기록 자리가 없으면
/// (codex 홈·opencode 조회 자리 없음) `None` — 짐작으로 다른 홈을 뒤지지 않는다.
pub fn lane_harness_said(
    harness: AgentHarness,
    session_id: Option<&str>,
    since_ms: i64,
    codex_home: Option<&Path>,
    opencode: Option<&OpencodeQuery>,
    cwd: Option<&Path>,
    pi_home: Option<&Path>,
) -> Option<String> {
    let record = last_said_record_of(harness)?;
    let codex_dir = codex_home.map(crate::codex_home::codex_sessions_dir);
    // codex 길은 opencode 조회를 쓰지 않는다 — 빈 자리를 넘겨도 불리지 않는다.
    let unused = OpencodeQuery {
        command: PathBuf::new(),
        env: Env::new(),
        cwd: PathBuf::new(),
    };
    let oc = match (record, opencode) {
        (LastSaidRecord::OpencodeExport, None) => return None,
        (_, Some(q)) => q,
        (_, None) => &unused,
    };
    read_harness_last_said(
        harness,
        &HarnessLastSaidOpts {
            session_id,
            since_ms,
            codex_sessions_dir: codex_dir.as_deref(),
            cwd,
            opencode: oc.call(),
            pi_home,
        },
    )
}

/// 멘션 단위 설정 — 시도마다 바뀌는 값은 넣지 않는다.
pub struct ProbeLoopConfig<'a, L: RunnerLink> {
    pub client: &'a HarkroomMcpClient<L>,
    pub key: String,
    pub me_id: String,
    pub channel_id: String,
    pub anchor: Option<String>,
    pub harness: AgentHarness,
    pub home: Option<PathBuf>,
    pub omp_home: Option<PathBuf>,
    /// codex 격리 홈 — lane 턴의 codex 끝말([`lane_harness_said`])을 찾는 자리. 그 밖은 `None`.
    pub codex_home: Option<PathBuf>,
    /// 이 턴의 pi 홈(API 키 연결이면 스레드 홈) — pi 끝말·끝 선언을 그 `sessions/` 에서 읽는다. 그 밖은 `None`.
    pub pi_home: Option<PathBuf>,
    /// opencode·kilo 차례 끝 조회 자리([`opencode_query`]). 그 밖의 하네스는 `None`.
    pub opencode: Option<Arc<OpencodeQuery>>,
    /// 그 스레드의 작업 폴더 — 화면 끝을 기록으로 확인할 때(codex 첫 턴) 세션을 이 폴더로 찾는다.
    pub workspace_dir: Option<PathBuf>,
    pub end_cfg: EndConfig,
    /// API 키 연결 턴이고 TUI 하네스다.
    pub lane_tui: bool,
    pub caller: NudgeCaller,
    /// MCP 헤더 거절 서버 이름을 오퍼레이터에(실물 `LinkClient::notify_mcp_auth_rejected`). 두 번째 값은 턴 시작 시각.
    pub report_auth: &'a (dyn Fn(&[String], i64) + Send + Sync),
    /// 이 멘션의 슬롯(펜스).
    pub slot: LiveSlot,
    pub clock: fn() -> i64,
}

/// 그 시도의 세션·시작 시각으로 기록을 읽는 소유본 — 부를 때마다 빌림 읽개([`TranscriptRecords`])를 짓는다.
pub struct AttemptRecords {
    pub harness: AgentHarness,
    pub session_id: Option<String>,
    pub config_dir: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub omp_home: Option<PathBuf>,
    pub since_ms: i64,
    pub now: fn() -> i64,
    pub opencode: Option<Arc<OpencodeQuery>>,
    /// codex 기록 자리(러너 codex 홈의 `sessions/`)와 작업 폴더 — 이 턴의 rollout 을 찾아 구조값 오류를 읽는다(C1a).
    /// codex 가 아니거나 자리가 없으면 `None`.
    pub codex_sessions_dir: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    /// 찾은 이 턴의 rollout — 한 번 찾으면 다시 디렉터리를 훑지 않는다(탐침은 몇 초마다 돈다).
    pub codex_rollout: Option<PathBuf>,
    /// **이 시도의** pi 홈(H11c-2 B3 — 풀 계정이면 그 계정 홈, 아니면 멘션의 pi 홈). pi 끝말·끝 선언·인증 실패를 그 `sessions/` 에서 읽는다.
    pub pi_home: Option<PathBuf>,
}

impl AttemptRecords {
    /// codex rollout 의 이 턴 오류(C1a). 파일은 처음 찾을 때만 훑는다.
    fn codex_turn_error(&mut self) -> Option<HarnessTurnError> {
        if crate::adapter::turn_end_record_of(self.harness)
            != Some(crate::adapter::TurnEndRecord::CodexRollout)
        {
            return None;
        }
        if self.codex_rollout.is_none() {
            self.codex_rollout = crate::harness_records::codex_turn_rollout(
                self.codex_sessions_dir.as_deref()?,
                self.session_id.as_deref(),
                self.cwd.as_deref()?,
                self.since_ms,
            );
        }
        crate::harness_records::read_codex_turn_error(self.codex_rollout.as_deref()?, self.since_ms)
            .map(|e| e.into_harness(self.harness))
    }

    /// opencode·kilo `export` 의 이 턴 오류(H11c-2 B2) — 계정 축이 그 하네스 것일 때만 묻는다(축이 없으면 표식을 세울 계정도
    /// 없고, 탐침마다 `export` 를 한 번 더 부를 까닭도 없다).
    fn opencode_turn_error(&mut self) -> Option<HarnessTurnError> {
        if crate::adapter::xdg_app_for(self.harness).is_none()
            || !crate::adapter::rotates_accounts(self.harness)
        {
            return None;
        }
        crate::harness_records::read_opencode_turn_error(
            self.harness,
            self.opencode.as_deref()?.call(),
            self.session_id.as_deref(),
            self.since_ms,
        )
    }

    /// pi 세션 기록의 이 턴 오류(H11c-2 B3) — 계정 축이 pi 것일 때만 묻는다(축이 없으면 표식을 세울 계정도 없다).
    fn pi_turn_error(&mut self) -> Option<HarnessTurnError> {
        if !crate::adapter::uses_pi_home(self.harness)
            || !crate::adapter::rotates_accounts(self.harness)
        {
            return None;
        }
        crate::harness_records::read_pi_turn_error(
            self.harness,
            self.pi_home.as_deref()?,
            self.session_id.as_deref()?,
            self.since_ms,
        )
    }

    fn dirs(&self) -> TranscriptDirs<'_> {
        TranscriptDirs {
            config_dir: self.config_dir.as_deref(),
            home: self.home.as_deref(),
        }
    }
    fn view(&self) -> TranscriptRecords<'_> {
        TranscriptRecords {
            harness: self.harness,
            session_id: self.session_id.as_deref(),
            dirs: self.dirs(),
            since_ms: self.since_ms,
            omp_home: self.omp_home.as_deref(),
            now_ms: self.now,
        }
    }
    fn state_view(&self) -> TranscriptTurnStateRecords<'_> {
        TranscriptTurnStateRecords {
            harness: self.harness,
            session_id: self.session_id.as_deref(),
            dirs: self.dirs(),
            opencode: self.opencode.as_deref().map(OpencodeQuery::call),
        }
    }
}

impl ProbeRecords for AttemptRecords {
    fn denials(&mut self) -> Vec<PermissionDenial> {
        self.view().denials()
    }
    fn mac_waits(&mut self) -> Vec<MacPermissionWait> {
        self.view().mac_waits()
    }
    fn mcp_auth_rejections(&mut self) -> Vec<String> {
        self.view().mcp_auth_rejections()
    }
    fn recorded_api_error(&mut self) -> Option<String> {
        self.view().recorded_api_error()
    }
    fn api_error(&mut self) -> Option<crate::harness_errors::HarnessApiError> {
        self.view().api_error()
    }
    fn harness_turn_error(&mut self) -> Option<HarnessTurnError> {
        self.codex_turn_error()
            .or_else(|| self.opencode_turn_error())
            .or_else(|| self.pi_turn_error())
    }
}

impl TurnStateRecords for AttemptRecords {
    fn turn_state(&mut self, since_ms: i64) -> Option<Tail> {
        self.state_view().turn_state(since_ms)
    }
    fn pending_background(&mut self, since_ms: i64) -> Option<u32> {
        self.state_view().pending_background(since_ms)
    }
    fn transcript_mtime_ms(&mut self) -> Option<i64> {
        self.state_view().transcript_mtime_ms()
    }
    fn opencode_turn_state(&mut self, since_ms: i64) -> Option<Tail> {
        self.state_view().opencode_turn_state(since_ms)
    }
}

/// 실물 탐침 IO.
pub type AttemptProbeIo<'a, L> = TurnProbeIo<
    'a,
    AttemptRecords,
    McpProbeSink<'a, L>,
    AttemptRecords,
    TurnProbeRest<WatchNudgeIo<'a>>,
>;

/// 정본 `usesTui ? screenIdleFactsFor(h) : null` — TUI 이고 어댑터에 `screen.busy` 가 있는 하네스만 화면 끝 감시를 건다.
fn arm_screen_idle(watch: &Watch, h: AgentHarness) -> Option<Watch> {
    if !crate::adapter::uses_tui_for_mention(h).unwrap_or(false) {
        return None;
    }
    crate::adapter::screen_idle_facts_for(h)?;
    let facts = harkroom_screen::facts_for(harkroom_screen::Harness::from_name(h.as_str())?);
    facts.busy.as_ref()?;
    crate::turn_watch::lock_watch(watch).arm_screen_idle(facts);
    Some(watch.clone())
}

/// 정본 `readHarnessTurnEnd(def.harness, { sessionId, cwd, sinceMs, codexSessionsDir(deps.codexHome), ompHome })`.
/// codex 는 러너 codex 홈의 `sessions/` 만, omp 는 러너 omp 홈만 본다 — 자리가 없으면 `None`(화면을 따른다).
fn recorded_end_reader<'r, L: RunnerLink>(
    c: &ProbeLoopConfig<'_, L>,
    ctx: &LoopCtx,
) -> crate::turn_probe_io::ReadRecordedEnd<'r> {
    let harness = c.harness;
    let session_id = ctx.session_id.clone();
    let cwd = c.workspace_dir.clone().unwrap_or_default();
    let codex_dir = c
        .codex_home
        .as_deref()
        .map(crate::codex_home::codex_sessions_dir);
    let omp_home = c.omp_home.clone();
    Box::new(move |since_ms| {
        crate::harness_records::read_harness_turn_end(
            harness,
            &crate::harness_records::HarnessTurnEndOpts {
                session_id: session_id.as_deref(),
                cwd: &cwd,
                since_ms,
                codex_sessions_dir: codex_dir.as_deref(),
                omp_home: omp_home.as_deref(),
            },
        )
    })
}

fn records_of<L: RunnerLink>(c: &ProbeLoopConfig<'_, L>, ctx: &LoopCtx) -> AttemptRecords {
    AttemptRecords {
        harness: c.harness,
        session_id: ctx.session_id.clone(),
        config_dir: ctx.claude_config_dir.clone(),
        home: c.home.clone(),
        omp_home: c.omp_home.clone(),
        since_ms: ctx.turn_started_at_ms,
        now: c.clock,
        // H11c-2 B2 — 이 시도가 풀 계정 홈으로 돌면 조회도 그 홈에 묻는다(멘션의 기본 홈이 아니라).
        opencode: match (c.opencode.as_ref(), ctx.opencode_home.as_deref()) {
            (Some(q), Some(h)) => Some(Arc::new(q.with_home(h))),
            (q, _) => q.cloned(),
        },
        codex_sessions_dir: c
            .codex_home
            .as_deref()
            .map(crate::codex_home::codex_sessions_dir),
        cwd: c.workspace_dir.clone(),
        codex_rollout: None,
        pi_home: attempt_pi_home(c, ctx),
    }
}

/// 이 시도의 pi 홈(H11c-2 B3) — 시도가 풀 계정 홈으로 돌면 그 홈, 아니면 멘션의 pi 홈(lane 이면 스레드 홈).
fn attempt_pi_home<L: RunnerLink>(c: &ProbeLoopConfig<'_, L>, ctx: &LoopCtx) -> Option<PathBuf> {
    ctx.pi_home.clone().or_else(|| c.pi_home.clone())
}

/// 짓개 실물. 돌려준 닫개는 받은 `Watch`·`NoticeSecrets`·`LoopCtx` 와 `c`(멘션 설정)만 쓴다.
///
/// 설정은 **값으로** 받아 닫개가 쥔다 — `run_mention` 한 번에 하나를 지어 넘긴다(그 멘션의 슬롯과 함께).
pub fn probe_make<'a, L: RunnerLink + 'a>(
    c: ProbeLoopConfig<'a, L>,
) -> MakeLoop<'a, AttemptProbeIo<'a, L>> {
    Box::new(
        move |watch: &Watch, notice: &NoticeSecrets, ctx: &LoopCtx| {
            let c = &c;
            let client = c.client;
            let report = c.report_auth;
            let (ch, root) = (c.channel_id.clone(), c.anchor.clone());
            let (spoke_since, spoke_turn) = (ctx.turn_start_seq, ctx.turn_id.clone());
            // 턴 도중 「말했나」도 턴 뒤 확인과 같은 묻기다 — 스레드 첫 쪽만 읽으면 붐비는 스레드에서 내 글을 못 본다.
            let read_thread = Box::new(move || {
                client
                    .read_turn_posts(
                        &ch,
                        root.as_deref(),
                        spoke_since,
                        &spoke_turn,
                        crate::turn_prepare_io::THREAD_PAGE,
                    )
                    .map_err(|e| e.to_string())
            });
            let said_records = records_of(c, ctx);
            let (lane_said, codex_home) = (c.lane_tui, c.codex_home.clone());
            let said_cwd = c.workspace_dir.clone();
            let said_pi_home = attempt_pi_home(c, ctx);
            let (key, me, ch2, root2, start_seq, turn_id) = (
                c.key.clone(),
                c.me_id.clone(),
                c.channel_id.clone(),
                c.anchor.clone(),
                ctx.turn_start_seq,
                ctx.turn_id.clone(),
            );
            let nudge = WatchNudgeIo::new(
                c.key.clone(),
                c.clock,
                c.lane_tui,
                c.caller,
                watch.clone(),
                Box::new(move || {
                    let r = &said_records;
                    read_last_assistant_text(
                        r.harness,
                        r.session_id.as_deref(),
                        r.dirs(),
                        Some(r.since_ms),
                    )
                    .or_else(|| {
                        lane_said
                            .then(|| {
                                lane_harness_said(
                                    r.harness,
                                    r.session_id.as_deref(),
                                    r.since_ms,
                                    codex_home.as_deref(),
                                    r.opencode.as_deref(),
                                    said_cwd.as_deref(),
                                    said_pi_home.as_deref(),
                                )
                            })
                            .flatten()
                    })
                }),
                Box::new(move || {
                    let mut io = client;
                    off_anchor_evidence(
                        &mut io,
                        &key,
                        &me,
                        &ch2,
                        root2.as_deref(),
                        start_seq,
                        &turn_id,
                    )
                }),
            );
            let mtime = records_of(c, ctx);
            let rest = TurnProbeRest {
                nudge,
                nudge_target: NudgeTarget {
                    channel_id: c.channel_id.clone(),
                    thread_root_id: c.anchor.clone(),
                },
                nudge_wait_ms: LANE_NUDGE_WAIT_MS,
                on_reclaim: reclaim_on_watch(watch),
                ended: ctx.ended.clone(),
                terminate: terminate_on_watch(watch),
                write_pty: write_on_watch(watch),
                reads_transcript: reads_session_transcript(c.harness),
                transcript_mtime_ms: Box::new(move || {
                    session_transcript_mtime_ms(
                        mtime.harness,
                        mtime.session_id.as_deref(),
                        mtime.dirs(),
                    )
                }),
                reclaim_timer: None,
            };
            let started = ctx.turn_started_at_ms;
            let io = TurnProbeIo {
                clock: c.clock,
                // PTY 종료 = 이 시도의 끝 신호(`run_beside` 가 PTY 턴이 돌아올 때 세운다).
                exited: ctx.ended.clone(),
                ended: ctx.ended.clone(),
                read_thread,
                spoke_key: SpokeKey {
                    me_id: c.me_id.clone(),
                    since_seq: ctx.turn_start_seq,
                    turn_id: Some(ctx.turn_id.clone()),
                },
                records: records_of(c, ctx),
                record_state: RecordProbeState::default(),
                sink: McpProbeSink {
                    client,
                    key: c.key.clone(),
                    channel_id: c.channel_id.clone(),
                    anchor: c.anchor.clone(),
                    secrets: notice.clone(),
                    report_auth: Box::new(move |s: &[String]| report(s, started)),
                },
                secrets: notice.clone(),
                turn_state_records: records_of(c, ctx),
                turn_state_probe: TurnStateProbe::default(),
                harness: c.harness,
                turn_started_at_ms: started,
                opencode_quiet_ms: OPENCODE_QUIET_MS,
                lane_nudged_at_ms: 0,
                cfg: c.end_cfg,
                // 화면이 끝이라 할 때만 불린다 — 기록이 일하는 중이라 하면 끝이 아니다. 못 읽으면 화면을 따른다.
                read_recorded_end: recorded_end_reader(c, ctx),
                read_harness_said: {
                    let r = records_of(c, ctx);
                    let codex_home = c.codex_home.clone();
                    let cwd = c.workspace_dir.clone();
                    let pi_home = attempt_pi_home(c, ctx);
                    Box::new(move || {
                        lane_harness_said(
                            r.harness,
                            r.session_id.as_deref(),
                            r.since_ms,
                            codex_home.as_deref(),
                            r.opencode.as_deref(),
                            cwd.as_deref(),
                            pi_home.as_deref(),
                        )
                    })
                },
                read_harness_done: {
                    let r = records_of(c, ctx);
                    let pi_home = attempt_pi_home(c, ctx);
                    Box::new(move || {
                        crate::harness_records::read_harness_declared_done(
                            r.harness,
                            r.session_id.as_deref(),
                            pi_home.as_deref(),
                            r.since_ms,
                        )
                    })
                },
                screen_watch: arm_screen_idle(watch, c.harness),
                workspace_dir: c
                    .opencode
                    .as_ref()
                    .map(|q| q.cwd.to_string_lossy().into_owned()),
                terminate: terminate_on_watch(watch),
                rest,
            };
            let slot = c.slot.clone();
            let gate_watch = Arc::clone(watch);
            LoopParts {
                io,
                probe: ProbeState {
                    turn_started_at_ms: started,
                    ..ProbeState::default()
                },
                ended: Some(ctx.ended.clone()),
                fence: Some(FenceCheck {
                    listening: Arc::new(AtomicBool::new(true)),
                    // 임대 잃음 · 러너 물러남(P2) · 사람의 [중단] — 셋 다 같은 거둠·SIGTERM 길이다. 물러남·[중단] 은 임대 잃음
                    // 표지를 세우지 않는다. [중단] 은 갈고리가 그 자리에서 먼저 거두고, 여기는 그 틈(손잡이를 잡기 전에 온 것)을 잇는다.
                    // 물러나기(drain)에 들어간 러너의 턴이 이미 사람을 기다리고 있으면 여기서 물러남으로 접는다 — 그 관문에는
                    // 아무도 답할 수 없다(앱 업데이트 고아 턴). 감시 자리 잠금은 값만 읽고 놓은 뒤 슬롯을 본다(차례 watch → slot).
                    lost: Box::new(move || {
                        let awaiting = crate::turn_watch::lock_watch(&gate_watch)
                            .end
                            .awaiting_human;
                        slot.fold_if_draining(awaiting);
                        slot.fenced_out() || slot.stopping() || slot.human_canceled()
                    }),
                    on_lost: crate::turn_watch::fence_reclaim(),
                }),
            }
        },
    )
}

#[cfg(test)]
#[path = "turn_probe_make_tests.rs"]
mod tests;
