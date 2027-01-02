//! 턴 명령 조립(`packages/agent/src/turn.ts` 의 `buildTurnCommand`) — s8 B3d-2b.
//!
//! 하네스 이름이 아니라 표(`turn_preset`·`adapter`)에 묻고, 조각을 정본과 **같은 순서**로 잇는다:
//! 세션 → 항상 → 멘션 권한 → 권한 규칙 → 읽기 전용 `--tools` → chrome → pi/omp 자리 → MCP → lane → 모델 → effort → 지시문.
//! env 는 `turn_env::child_env` 위에 하네스 MCP env·명령 규칙 env 를 얹는다.
//!
//! codex 는 에이전트 추가 MCP(`codexMcpFlags`)·lane 덮어쓰기(`codexLaneArgs`)·bearer env(`codexBearerEnv`)를 `turn_files` 에서 받는다(B3d-4).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::adapter::{
    AgentHarness, MentionPermission, TurnKeyDelivery, readonly_tools_for, turn_key_delivery_of,
    uses_grok_home, uses_omp_home, uses_pi_home, uses_xdg_home,
};
use crate::lane_shell_env::LANE_SHELL_ENV_FILE;
use crate::omp_home::omp_dirs;
use crate::pi_home::pi_sessions_dir;
use crate::turn_env::{
    ChildEnvError, ChildEnvInput, LANE_COMMAND_ENV, TurnKeys, child_env, lane_gh_config_dir,
};
use crate::turn_files::{
    CODEX_LANE_BASE_URL_ENV, McpServerEntry, codex_lane_args, codex_mcp_env, codex_mcp_flags,
    plan_codex_mcp_env,
};
use crate::turn_preset::{
    CodexSandbox, PresetCheckError, RuleArgs, TurnMode, TurnPresetError, assert_valid_session,
    claude, codex, grok, omp, opencode, pi, preset_of,
};
use crate::turn_rules::{turn_off_plan_plugin, with_lane_shell_env, with_path};
use harkroom_proto::exec_key_command;

/// omp 스레드 자리(TS `ompThread`).
#[derive(Debug, Clone, Copy)]
pub struct OmpThread<'a> {
    pub cwd: &'a Path,
    pub agent_dir: &'a Path,
}

/// TS `BuildTurnCommandOptions`. `promptCtx` 는 어느 프리셋도 argv 에 싣지 않아(#117 stdin 파일) 받지 않는다.
/// **`Debug` 는 lane env·턴 열쇠·추가 MCP env 의 값을 싣지 않는다**(손으로 짠다).
#[derive(Clone)]
pub struct TurnCommandOptions<'a> {
    pub harness: AgentHarness,
    pub mode: TurnMode,
    pub session_id: Option<&'a str>,
    pub is_first_turn: bool,
    pub system_prompt: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub mention_permission: MentionPermission,
    pub mcp_config_path: &'a str,
    pub system_prompt_file: Option<&'a str>,
    pub stdin_file: Option<&'a Path>,
    pub operator_bin: &'a str,
    pub merge_repos: &'a [String],
    pub tool_allows: &'a [String],
    pub command_hook: bool,
    pub post_tool_since_seq: Option<i64>,
    pub chrome: bool,
    pub api_connectors: &'a [String],
    pub api_delegatable: &'a [String],
    pub codex_home: Option<&'a Path>,
    pub opencode_home: Option<&'a Path>,
    pub pi_home: Option<&'a Path>,
    pub grok_home: Option<&'a Path>,
    pub readonly_tool_list: Option<&'a str>,
    pub omp_home: Option<&'a Path>,
    pub omp_thread: Option<OmpThread<'a>>,
    pub workspace_dir: Option<&'a Path>,
    pub claude_config_dir: Option<&'a Path>,
    pub cause_message_id: Option<&'a str>,
    pub turn_id: Option<&'a str>,
    pub lane_agent: Option<&'a str>,
    pub provider_env: Option<&'a BTreeMap<String, String>>,
    pub turn_keys: Option<&'a TurnKeys>,
    pub opencode_turn_config: Option<&'a Path>,
    pub command_rule_env: Option<&'a BTreeMap<String, String>>,
    /// 정본 `extraMcpServers` — harkroom·avcs 를 뺀 에이전트 MCP(파일 순서). codex 만 argv 로 싣는다.
    pub extra_mcp_servers: &'a [(String, McpServerEntry)],
    /// codex 프리셋이 avcs MCP 를 싣는가 — 설정 파일에 `avcs` 가 있을 때(`turn_files::codex_preset_avcs`). 기본은 싣는다.
    pub preset_avcs: bool,
    /// 「확인을 기다려 멈춤」 신호 파일(T4c, `HARKROOM_GATE_FILE`) — 물음 hook 이 붙는 TUI 턴에만.
    pub gate_file: Option<&'a Path>,
    /// MCP 준비 표식 파일(T4c, `HARKROOM_MCP_READY_FILE`) — 넣기 전에 브릿지를 기다리는 하네스의 TUI 턴에만.
    pub mcp_ready_file: Option<&'a Path>,
    /// codex 턴 hook 판정 값(c2, `HARKROOM_CODEX_HOOK_SPEC`) — 규칙 파일을 쓴 auto 턴에만. 서버 승인 목록에서만 나온다.
    pub codex_hook_spec: Option<&'a str>,
    /// codex 가 승인 요청 hook(`PermissionRequest`)을 신뢰한다고 확인한 턴 — 이때만 `approval_policy="on-request"`.
    pub codex_approval_hook: bool,
    /// 에이전트별 codex 샌드박스 열 칸(정의 `codexSandbox`) — 멘션 auto 턴의 codex 에만 붙는다. 기본은 지금 그대로.
    pub codex_sandbox: CodexSandbox,
    /// 이 턴의 채널·스레드 id(`HARKROOM_TURN_CHANNEL`·`HARKROOM_TURN_THREAD`) — codex 턴에만 싣는다.
    pub turn_channel: Option<&'a str>,
    pub turn_thread: Option<&'a str>,
    /// 셸 명령이 샌드박스에서 도는 턴이면 읽기용 `git` 이 든 폴더([`crate::turn_git::prepare`]). **아직 어느 턴도 주지 않는다.**
    pub boxed_git: Option<&'a str>,
}

impl<'a> TurnCommandOptions<'a> {
    /// 빈 값으로 채운 시작점 — 호출부·시험이 필요한 칸만 덮는다.
    pub fn new(
        harness: AgentHarness,
        mode: TurnMode,
        mention_permission: MentionPermission,
        operator_bin: &'a str,
    ) -> Self {
        Self {
            harness,
            mode,
            session_id: None,
            is_first_turn: true,
            system_prompt: "",
            model: None,
            effort: None,
            mention_permission,
            mcp_config_path: "",
            system_prompt_file: None,
            stdin_file: None,
            operator_bin,
            merge_repos: &[],
            tool_allows: &[],
            command_hook: false,
            post_tool_since_seq: None,
            chrome: false,
            api_connectors: &[],
            api_delegatable: &[],
            codex_home: None,
            opencode_home: None,
            pi_home: None,
            grok_home: None,
            readonly_tool_list: None,
            omp_home: None,
            omp_thread: None,
            workspace_dir: None,
            claude_config_dir: None,
            cause_message_id: None,
            turn_id: None,
            lane_agent: None,
            provider_env: None,
            turn_keys: None,
            opencode_turn_config: None,
            command_rule_env: None,
            extra_mcp_servers: &[],
            preset_avcs: true,
            gate_file: None,
            mcp_ready_file: None,
            codex_hook_spec: None,
            codex_approval_hook: false,
            codex_sandbox: CodexSandbox::default(),
            turn_channel: None,
            turn_thread: None,
            boxed_git: None,
        }
    }
}

/// TS `TurnPlan`. `env` 에는 PAT·lane 키·턴 열쇠가 든다 — **`Debug` 는 env 이름만** 보인다(손으로 짠다).
#[derive(Clone, PartialEq, Eq)]
pub struct TurnPlan {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub stdin_file: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

impl std::fmt::Debug for TurnPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnPlan")
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env", &crate::turn_env::EnvNames(&self.env))
            .field("stdin_file", &self.stdin_file)
            .field("cwd", &self.cwd)
            .finish()
    }
}

impl std::fmt::Debug for TurnCommandOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnCommandOptions")
            .field("harness", &self.harness)
            .field("mode", &self.mode)
            .field(
                "provider_env",
                &self.provider_env.map(crate::turn_env::EnvNames),
            )
            .field("turn_keys", &self.turn_keys.is_some())
            .finish_non_exhaustive()
    }
}

impl TurnPlan {
    /// PTY 로 띄울 계획 — **env 는 하네스 자식 env 로만** 간다(argv·프롬프트·로그에 싣지 않는다).
    pub fn into_pty_plan(self) -> crate::pty_turn::PtyPlan {
        crate::pty_turn::PtyPlan {
            command: self.command.to_string(),
            args: self.args,
            env: self.env.into_iter().collect(),
            stdin_file: self.stdin_file.map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

/// 조립 거절. 하네스·빠진 칸 이름만 싣는다 — 값·경로는 싣지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnCommandError {
    Check(PresetCheckError),
    EmptyOperatorBin,
    /// 하네스 홈 칸이 비었다(`codexHome`·`opencodeHome`·`piHome`·`omp`).
    MissingHome {
        harness: AgentHarness,
        field: &'static str,
    },
    /// omp 의 cwd 가 작업 폴더 안 — 저장소 설정이 실린다(security B4·C2).
    OmpCwdInsideWorkspace,
    /// grok 에 xAI 것이 아닌 모델이 왔다.
    GrokModelNotAllowed,
    /// 읽기 전용 턴에 허용 도구 목록이 없다 — 그대로 뜨면 쓰기·셸이 열린다.
    ReadonlyToolListMissing(AgentHarness),
    TurnKeysNoDelivery(AgentHarness),
    TurnKeysNeedTurnConfig(AgentHarness),
    /// codex API 키 연결 턴에 주소(`HARKROOM_LANE_BASE_URL`)가 없다 — provider 덮어쓰기 없이 뜨면 홈의 기본 provider 로 돈다.
    CodexLaneNoBaseUrl,
    /// 키에 고쳐 둔 명령이 규칙에 어긋난다.
    LaneCommand,
    /// 계정 설정 폴더 경로가 UTF-8 이 아니다 — 그대로 두면 설정 자기 수정 금지 규칙이 계정 폴더가 아니라 `~/.claude` 를 가리킨다(security #1944 낮음).
    ClaudeConfigDirNotUtf8,
    /// 샌드박스 턴을 띄울 줄 모르는 하네스다.
    NoBox(AgentHarness),
    Preset(TurnPresetError),
    Env(ChildEnvError),
}

impl fmt::Display for TurnCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Check(e) => write!(f, "{e}"),
            Self::EmptyOperatorBin => f.write_str(
                "buildTurnCommand: operatorBin 이 비어 있다 — harkroom MCP(mcp-bridge) 없이는 에이전트가 답할 방법이 없다",
            ),
            Self::MissingHome { harness, field } => write!(
                f,
                "buildTurnCommand: {} 의 {field} 가 비어 있다 — 개인 설정을 격리할 수 없다",
                harness.as_str()
            ),
            Self::GrokModelNotAllowed => f.write_str("grok: grok- 로 시작하는 모델만 쓸 수 있다"),
            Self::OmpCwdInsideWorkspace => f.write_str(
                "buildTurnCommand: omp 의 cwd 가 작업 폴더 안에 있다 — 저장소 설정이 실린다(security B4·C2)",
            ),
            Self::ReadonlyToolListMissing(h) => write!(
                f,
                "buildTurnCommand: {} 의 읽기 전용 턴에 허용 도구 목록이 없다 — 그대로 뜨면 쓰기·셸이 열린다",
                h.as_str()
            ),
            Self::TurnKeysNoDelivery(h) => write!(
                f,
                "buildTurnCommand: {} 에는 다리 열쇠를 셸 밖으로 줄 길이 없다 — 턴 열쇠를 주지 마라",
                h.as_str()
            ),
            Self::TurnKeysNeedTurnConfig(h) => write!(
                f,
                "buildTurnCommand: {} 턴 열쇠에는 턴 설정 파일이 있어야 한다",
                h.as_str()
            ),
            Self::ClaudeConfigDirNotUtf8 => f.write_str(
                "buildTurnCommand: claude 계정 설정 폴더 경로가 UTF-8 이 아니다 — 설정 자기 수정 금지 규칙을 그 폴더에 걸 수 없다",
            ),
            Self::LaneCommand => {
                f.write_str("buildTurnCommand: 이 API 키에 고쳐 둔 명령을 쓸 수 없다")
            }
            Self::CodexLaneNoBaseUrl => {
                f.write_str("buildTurnCommand: codex API 키 연결 턴에 주소가 없다")
            }
            Self::NoBox(h) => write!(
                f,
                "buildTurnCommand: {} 는 샌드박스 턴으로 띄우지 못한다",
                h.as_str()
            ),
            Self::Preset(e) => write!(f, "{e}"),
            Self::Env(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TurnCommandError {}

impl From<PresetCheckError> for TurnCommandError {
    fn from(e: PresetCheckError) -> Self {
        Self::Check(e)
    }
}
impl From<TurnPresetError> for TurnCommandError {
    fn from(e: TurnPresetError) -> Self {
        Self::Preset(e)
    }
}
impl From<ChildEnvError> for TurnCommandError {
    fn from(e: ChildEnvError) -> Self {
        Self::Env(e)
    }
}

fn s(x: &Path) -> String {
    x.to_string_lossy().into_owned()
}

/// 이 연결의 값이 「승인한 도구만 여는」 API 키 턴을 뜻하는가 — 명령을 auto 로 고친 키는 아니다. 구독 턴(빈 값)도 아니다.
pub fn lane_listed_only(h: AgentHarness, lane_env: &BTreeMap<String, String>) -> bool {
    let auto = h == AgentHarness::ClaudeCode
        && lane_env
            .get(LANE_COMMAND_ENV)
            .is_some_and(|t| exec_key_command::read(Some(t)).is_ok_and(|c| c.auto));
    !lane_env.is_empty() && !auto
}

/// 정본 `buildTurnCommand`. `parent_env` 는 러너 env 전체, `home` 은 러너의 홈(`child_env`·gh 자리용).
pub fn build_turn_command(
    o: &TurnCommandOptions<'_>,
    parent_env: &BTreeMap<String, String>,
    home: &Path,
) -> Result<TurnPlan, TurnCommandError> {
    let h = o.harness;
    if preset_of(h).is_none() {
        return Err(PresetCheckError::Unsupported(h).into());
    }
    assert_valid_session(h, o.mode, o.session_id, o.is_first_turn)?;
    if o.operator_bin.is_empty() {
        return Err(TurnCommandError::EmptyOperatorBin);
    }
    if o.boxed_git.is_some() && h != AgentHarness::ClaudeCode {
        return Err(TurnCommandError::NoBox(h));
    }
    let missing = |field| TurnCommandError::MissingHome { harness: h, field };
    if uses_xdg_home(h) && o.opencode_home.is_none() {
        return Err(missing("opencodeHome"));
    }
    if uses_pi_home(h) && o.pi_home.is_none() {
        return Err(missing("piHome"));
    }
    if uses_grok_home(h) {
        if o.grok_home.is_none() {
            return Err(missing("grokHome"));
        }
        // 구독 연결로 다른 회사 모델을 돌리지 않는다 — 홈의 `allowed_models` 와 겹으로 막는다.
        if o.model.is_some_and(|m| !crate::grok_home::grok_model_ok(m)) {
            return Err(TurnCommandError::GrokModelNotAllowed);
        }
    }
    let omp_on = uses_omp_home(h);
    let omp_parts = if omp_on {
        match (o.omp_home, o.omp_thread, o.workspace_dir) {
            (Some(oh), Some(t), Some(ws))
                if !t.cwd.as_os_str().is_empty() && !t.agent_dir.as_os_str().is_empty() =>
            {
                // 정본은 `${cwd}/`.startsWith(`${ws}/`) — 같은 폴더도 안으로 친다. Path::starts_with 는 낱말 단위라 같다.
                if t.cwd.starts_with(ws) {
                    return Err(TurnCommandError::OmpCwdInsideWorkspace);
                }
                Some((oh, t, ws))
            }
            _ => return Err(missing("ompHome·ompThread·workspaceDir")),
        }
    } else {
        None
    };
    let readonly_by_list = readonly_tools_for(h).is_some()
        && o.mode == TurnMode::Mention
        && o.mention_permission == MentionPermission::Readonly;
    if readonly_by_list && o.readonly_tool_list.is_none() {
        return Err(TurnCommandError::ReadonlyToolListMissing(h));
    }
    if h == AgentHarness::Codex && o.codex_home.is_none() {
        return Err(missing("codexHome"));
    }

    let provider_lane = o.provider_env.is_some();
    if o.turn_keys.is_some() {
        match turn_key_delivery_of(h) {
            None => return Err(TurnCommandError::TurnKeysNoDelivery(h)),
            Some(TurnKeyDelivery::TurnConfigEnv) if o.opencode_turn_config.is_none() => {
                return Err(TurnCommandError::TurnKeysNeedTurnConfig(h));
            }
            Some(_) => {}
        }
    }
    // 사람이 고친 명령은 claude-code 만 읽는다. argv 를 짓는 이 자리에서 규칙을 다시 본다.
    let lane_command = match o
        .provider_env
        .filter(|_| h == AgentHarness::ClaudeCode)
        .and_then(|e| e.get(LANE_COMMAND_ENV))
    {
        Some(t) => exec_key_command::read(Some(t)).map_err(|_| TurnCommandError::LaneCommand)?,
        None => Default::default(),
    };
    let turn_keys = o.turn_keys.is_some();
    let mention = o.mode == TurnMode::Mention;
    let p = o.mention_permission;
    let is_auto = p == MentionPermission::Auto;
    let lane_auto = lane_command.auto && mention && is_auto;

    // 하네스별 조각(정본 PRESETS 의 칸). 순서는 아래 `args` 가 정한다.
    struct Parts {
        command: &'static str,
        session: Vec<String>,
        always: Vec<String>,
        permission: Vec<String>,
        rules: Vec<String>,
        chrome: Vec<String>,
        mcp: Vec<String>,
        lane: Vec<String>,
        model: Vec<String>,
        effort: Vec<String>,
        prompt: Vec<String>,
    }
    let claude_config_dir = match o.claude_config_dir {
        Some(d) => Some(d.to_str().ok_or(TurnCommandError::ClaudeConfigDirNotUtf8)?),
        None => None,
    };
    let rule_args = RuleArgs {
        operator_bin: o.operator_bin,
        merge_repos: o.merge_repos,
        api_connectors: o.api_connectors,
        api_delegatable: o.api_delegatable,
        tool_allows: o.tool_allows,
        claude_config_dir,
        command_hook: o.command_hook,
        provider_lane,
        lane_auto,
        boxed: o.boxed_git.is_some(),
        post_tool_since_seq: o.post_tool_since_seq,
    };
    // PAT·턴 열쇠는 argv 에 올리지 않는다 — 자식 env 로만(argv 는 같은 기기의 다른 프로세스가 볼 수 있다).
    let gh = lane_gh_config_dir(
        h,
        provider_lane,
        o.tool_allows,
        parent_env.get("XDG_CONFIG_HOME").map(String::as_str),
        home,
    );
    let mut input = ChildEnvInput::new(h);
    input.codex_home = if h == AgentHarness::Codex {
        o.codex_home
    } else {
        None
    };
    input.opencode_home = if uses_xdg_home(h) {
        o.opencode_home
    } else {
        None
    };
    input.pi_home = if uses_pi_home(h) { o.pi_home } else { None };
    input.grok_home = if uses_grok_home(h) { o.grok_home } else { None };
    input.omp_home = omp_parts.map(|(oh, _, _)| oh);
    input.omp_agent_dir = omp_parts.map(|(_, t, _)| t.agent_dir);
    input.claude_config_dir = if h == AgentHarness::ClaudeCode {
        o.claude_config_dir
    } else {
        None
    };
    input.cause_message_id = o.cause_message_id;
    input.turn_id = o.turn_id;
    input.provider_env = o.provider_env;
    input.gh_config_dir = gh.as_deref();
    input.git_credential_bin = Some(o.operator_bin);
    input.git_dir = o.boxed_git;
    input.turn_keys = o.turn_keys;
    input.opencode_turn_config = o.opencode_turn_config;
    input.gate_file = o.gate_file;
    input.codex_hook_spec = if h == AgentHarness::Codex {
        o.codex_hook_spec
    } else {
        None
    };
    if h == AgentHarness::Codex {
        input.turn_channel = o.turn_channel;
        input.turn_thread = o.turn_thread;
    }
    input.mcp_ready_file = o.mcp_ready_file;
    // 하네스 자식 env 의 바탕 — 추가 MCP env 를 옮길지 판정할 때도 본다(같은 이름·다른 값이면 argv, security #1952 낮음 1).
    let mut env = child_env(&input, parent_env, home)?;
    if lane_auto {
        // 격리를 켠 채로는 auto 로 열리지 않는다. 켜 두라는 값은 `provider_lane` 이 이미 거절했다.
        for (k, v) in exec_key_command::AUTO_ENV {
            env.insert((*k).to_owned(), (*v).to_owned());
        }
    }
    // 세션 id 없음은 위 `assert_valid_session` 이 「null 이 되는 하네스의 첫 턴」으로만 남겼다.
    let sid = o.session_id.unwrap_or_default();
    let parts = match h {
        AgentHarness::ClaudeCode => Parts {
            command: claude::COMMAND,
            session: claude::session(sid, o.is_first_turn),
            always: claude::always_args(),
            permission: if mention {
                claude::permission(p, provider_lane, lane_auto)
            } else {
                Vec::new()
            },
            // 읽기 전용·대화형 턴은 권한 조각에 `--settings` 가 없다 — 모드와 상관없이 여기서 한 번 싣는다.
            rules: with_lane_shell_env(
                turn_off_plan_plugin(claude::permission_rules(o.mode, p, &rule_args)?)
                    .map_err(TurnPresetError::from)?,
                o.provider_env
                    .and_then(|e| e.get(LANE_SHELL_ENV_FILE))
                    .map(String::as_str),
            )
            .and_then(|a| with_path(a, o.boxed_git.and(env.get("PATH")).map(String::as_str)))
            .map_err(TurnPresetError::from)?,
            chrome: claude::chrome(o.chrome),
            mcp: claude::mcp(o.mcp_config_path),
            lane: Vec::new(),
            model: claude::model(o.model),
            effort: claude::effort(o.effort),
            prompt: claude::prompt(o.system_prompt, o.system_prompt_file)?,
        },
        AgentHarness::Codex => {
            // 정본 `laneArgs` — 빈 주소도 없는 것으로 친다(`!baseUrl`).
            let env_plan = plan_codex_mcp_env(o.extra_mcp_servers, &env);
            if !env_plan.argv_servers.is_empty() {
                // 조건 ④: 값이 argv 에 남는 서버의 **이름만** 로컬 로그에(값·env 이름 없이).
                eprintln!(
                    "[codexMcp] 추가 MCP env 값 일부를 argv 에 남김(예약 이름·이름 충돌): {}",
                    env_plan.argv_servers.join(", ")
                );
            }
            let moved_env = env_plan.moved_names();
            let lane = match o.provider_env {
                Some(env) => match env.get(CODEX_LANE_BASE_URL_ENV) {
                    Some(u) if !u.is_empty() => codex_lane_args(u, &moved_env),
                    _ => return Err(TurnCommandError::CodexLaneNoBaseUrl),
                },
                None => Vec::new(),
            };
            let extra: Vec<String> = o
                .extra_mcp_servers
                .iter()
                .flat_map(|(name, entry)| codex_mcp_flags(name, entry, &env_plan))
                .collect();
            Parts {
                command: codex::COMMAND,
                session: codex::session(o.session_id, o.mode),
                always: codex::always_args(o.mode),
                permission: if mention {
                    let mut a = codex::permission(p, o.codex_approval_hook);
                    a.extend(codex::sandbox_args(p, &o.codex_sandbox));
                    a
                } else {
                    Vec::new()
                },
                rules: Vec::new(),
                chrome: Vec::new(),
                mcp: codex::mcp(
                    o.operator_bin,
                    o.preset_avcs,
                    turn_keys,
                    !codex_mcp_env(o.extra_mcp_servers, &env).is_empty(),
                    &moved_env,
                    &extra,
                ),
                lane,
                model: codex::model(o.model),
                effort: codex::effort(o.effort),
                prompt: codex::prompt(),
            }
        }
        AgentHarness::Opencode | AgentHarness::Kilo => Parts {
            command: if h == AgentHarness::Kilo {
                opencode::KILO_COMMAND
            } else {
                opencode::OPENCODE_COMMAND
            },
            session: opencode::session(o.session_id),
            always: Vec::new(),
            permission: match (mention, provider_lane && is_auto, o.lane_agent) {
                (false, _, _) => Vec::new(),
                (true, true, Some(agent)) => opencode::lane_agent_args(agent),
                (true, true, None) => opencode::lane_permission_auto(),
                (true, false, _) => opencode::permission(p),
            },
            rules: Vec::new(),
            chrome: Vec::new(),
            mcp: Vec::new(),
            lane: Vec::new(),
            model: opencode::model(o.model),
            effort: opencode::effort(o.effort),
            prompt: Vec::new(),
        },
        AgentHarness::Pi => Parts {
            command: pi::COMMAND,
            session: pi::session(sid),
            always: pi::always_args(),
            permission: Vec::new(),
            rules: Vec::new(),
            chrome: Vec::new(),
            mcp: Vec::new(),
            lane: if provider_lane {
                pi::lane_args()
            } else {
                Vec::new()
            },
            model: pi::model(o.model),
            effort: pi::effort(o.effort),
            prompt: pi::prompt(o.system_prompt, o.system_prompt_file)?,
        },
        AgentHarness::Omp => Parts {
            command: omp::COMMAND,
            session: omp::session(sid),
            always: omp::always_args(),
            permission: Vec::new(),
            rules: Vec::new(),
            chrome: Vec::new(),
            mcp: Vec::new(),
            lane: Vec::new(),
            model: omp::model(o.model),
            effort: omp::effort(o.effort),
            prompt: omp::prompt(o.system_prompt, o.system_prompt_file)?,
        },
        AgentHarness::Grok => Parts {
            command: grok::COMMAND,
            session: grok::session(sid, o.is_first_turn),
            always: Vec::new(),
            permission: if mention {
                grok::permission(p)
            } else {
                Vec::new()
            },
            rules: Vec::new(),
            chrome: Vec::new(),
            mcp: Vec::new(),
            lane: Vec::new(),
            model: grok::model(o.model),
            effort: grok::effort(o.effort),
            prompt: Vec::new(),
        },
        AgentHarness::Gemini => return Err(PresetCheckError::Unsupported(h).into()),
    };

    let mut args = Vec::new();
    args.extend(parts.session);
    args.extend(parts.always);
    // 사람이 더한 인자는 harkroom 이 정하는 인자보다 앞에 둔다. 읽기 전용 턴에는 붙이지 않는다 — 그 턴의 인자는 harkroom 이 전부 정한다.
    if p != MentionPermission::Readonly {
        args.extend(lane_command.args);
    }
    args.extend(parts.permission);
    args.extend(parts.rules);
    if readonly_by_list {
        args.push("--tools".into());
        args.push(o.readonly_tool_list.unwrap_or_default().into());
    }
    args.extend(parts.chrome);
    // pi 의 세션 자리는 저장소가 정할 수 있다 — CLI 인자로 러너 루트에 못박는다(security U1).
    if let (true, Some(ph)) = (uses_pi_home(h), o.pi_home) {
        args.push("--session-dir".into());
        args.push(s(&pi_sessions_dir(ph)));
    }
    // omp: 세션 자리·오버레이·작업 폴더를 상태 루트로 못박는다(security B4·C4).
    if let Some((oh, t, ws)) = omp_parts {
        let d = omp_dirs(oh);
        args.extend([
            "--session-dir".into(),
            s(&d.sessions_dir),
            "--config".into(),
            s(&d.overlay),
            "--cwd".into(),
            s(t.cwd),
            "--add-dir".into(),
            s(ws),
        ]);
    }
    args.extend(parts.mcp);
    args.extend(parts.lane);
    args.extend(parts.model);
    args.extend(parts.effort);
    args.extend(parts.prompt);

    // 하네스 MCP env(정본 `preset.mcpEnv`) — codex 만: 추가 MCP 의 bearer 토큰·헤더 값을 이름표 env 로(셸에서는 걸러짐).
    if h == AgentHarness::Codex {
        let mcp_env = codex_mcp_env(o.extra_mcp_servers, &env);
        env.extend(mcp_env);
    }
    if let Some(extra) = o.command_rule_env {
        env.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    }

    // pi 는 런처(`<agent>/bin/pi`)를 거치지 않고 release 실행 파일을 직접 띄운다 — 런처가 싣는 관리 자리 이름이 사람 설치
    // 폴더를 건드리게 해서다(`pi_launch.rs`, security 감②). 자식이 받을 PATH 로 찾는다. 못 풀면 지금처럼 `pi`.
    let command = if uses_pi_home(h) {
        let launch = crate::pi_launch::resolve_pi_launch(&env);
        crate::pi_launch::apply_pi_launch_env(&mut env, &launch);
        launch.command
    } else {
        parts.command.to_string()
    };

    Ok(TurnPlan {
        command,
        args,
        env,
        stdin_file: o.stdin_file.map(Path::to_path_buf),
        cwd: omp_parts.map(|(_, t, _)| t.cwd.to_path_buf()),
    })
}

#[cfg(test)]
#[path = "turn_command_tests.rs"]
mod tests;
