//! 하네스 어댑터 표(정본 `packages/agent/src/adapters/*` — contract·claudeCode·codex·opencode·kilo·pi·omp·index).
//!
//! 러너가 하네스에 대해 아는 **값**(실행 파일·화면 정규식·신뢰 장부·계정 축·XDG 이름·읽기 전용 도구)만 담는다.
//! 판정 로직은 쓰는 자리(`pty.rs` 등)에 두고, 이 표는 그 재료만 선언한다 — 정본 `contract.ts` 의 약속과 같다.
//! 정규식은 정본 문자열을 그대로 옮겼고 동일성은 아래 시험이 실물 화면 조각으로 잰다(같은 판정을 내는가).
//! 하네스 홈(codex·opencode·pi·omp)과 작업 폴더 신뢰는 B3c 다음 조각이다.

use std::sync::LazyLock;

use regex::Regex;

use crate::pty::DEFAULT_GATE_PATTERN;

/// 하네스 값(`@harkroom/shared` 의 `AgentHarness`). 와이어 이름은 [`AgentHarness::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentHarness {
    ClaudeCode,
    Codex,
    Opencode,
    Kilo,
    Pi,
    Omp,
    Grok,
    Gemini,
}

impl AgentHarness {
    pub const ALL: [AgentHarness; 8] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::Opencode,
        Self::Kilo,
        Self::Pi,
        Self::Omp,
        Self::Grok,
        Self::Gemini,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Kilo => "kilo",
            Self::Pi => "pi",
            Self::Omp => "omp",
            Self::Grok => "grok",
            Self::Gemini => "gemini",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.as_str() == s)
    }
}

/// 이 러너가 그 하네스를 띄워도 되는가 — 지금 안 쓰는 하네스(opencode·kilo·pi·omp)는 오퍼레이터가 넘긴
/// `HARKROOM_EXTRA_HARNESSES=on` 일 때만 연다.
pub fn harness_open(
    harness: AgentHarness,
    runner_env: &std::collections::BTreeMap<String, String>,
) -> bool {
    harkroom_accounts::harness_open(
        harness.as_str(),
        harkroom_accounts::extra_harnesses_enabled(
            runner_env
                .get(harkroom_accounts::EXTRA_HARNESSES_ENV)
                .map(String::as_str),
        ),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionModel {
    Tui,
    Exec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Mention,
    Interactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionPermission {
    Auto,
    Readonly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustKind {
    ClaudeJson,
    CodexToml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustRoot {
    AccountConfigDir,
    CodexHome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustLedger {
    pub kind: TrustKind,
    pub root: TrustRoot,
    pub file: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptLayout {
    Flat,
    ByDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptSource {
    Files {
        dir_under_config: &'static str,
        layout: TranscriptLayout,
        file_name: &'static str,
        parsed: bool,
    },
    Cli {
        list: &'static [&'static str],
        export: &'static [&'static str],
        stats: Option<&'static [&'static str]>,
        parsed: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadonlyTools {
    pub builtins: &'static [&'static str],
    pub mcp_servers: &'static [&'static str],
    pub list: Option<&'static [&'static str]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XdgApp {
    pub dir: &'static str,
    pub config_file: &'static str,
    pub schema: &'static str,
    pub user_config_files: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountAxis {
    pub config_dir_env: &'static [&'static str],
    pub pooled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpRegistration {
    ConfigFile,
    CliOverrides,
    AccountConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKeyDelivery {
    McpConfigEnv,
    EnvVars,
    TurnConfigEnv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRules {
    CodexExecpolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemPromptDelivery {
    FlagFile,
    PromptPrefix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastSaidRecord {
    CodexRollout,
    OpencodeExport,
    /// pi 세션 기록(`<pi 홈>/sessions/<시각>_<세션 id>.jsonl`).
    PiSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEndRecord {
    CodexRollout,
    OmpSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    Flag(&'static str),
    ConfigOverride(&'static str),
}

/// 턴 토큰을 어느 기록에서 읽는가([`crate::turn_tokens`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRecord {
    /// claude 세션 기록의 assistant 줄 + `<세션 id>/subagents/`.
    ClaudeTranscript,
    /// codex rollout 의 `token_usage_record` 줄(하위 세션은 제 rollout 이 따로 있다).
    CodexRollout,
    /// opencode·kilo DB 의 `step-finish` 조각.
    OpencodeStore,
    /// pi·omp 세션 기록의 `usage` 칸(omp 의 하위 에이전트는 `<기록 이름>/` 아래).
    PiSession,
}

/// 화면 계약(정본 `HarnessAdapter.screen`). 정규식은 프로세스 수명 동안 한 번만 만든다.
pub struct Screen {
    pub ready: &'static Regex,
    pub gate: &'static Regex,
    pub gate_measured: bool,
    pub busy: Option<&'static Regex>,
    pub ready_min_ms: Option<u64>,
    pub unsent_hint: Option<&'static Regex>,
}

/// 하네스 하나에 대해 러너가 아는 사실 전부(정본 `HarnessAdapter`). 필드 뜻은 정본 주석을 따른다.
pub struct HarnessAdapter {
    pub harness: AgentHarness,
    pub command: &'static str,
    pub execution_mention: ExecutionModel,
    pub execution_interactive: ExecutionModel,
    pub screen: Screen,
    pub trust: Option<TrustLedger>,
    pub mcp_registration: McpRegistration,
    pub waits_for_mcp_before_prompt: bool,
    pub turn_key_delivery: Option<TurnKeyDelivery>,
    pub command_rules: Option<CommandRules>,
    pub system_prompt_delivery: SystemPromptDelivery,
    pub allows_null_session_on_first_turn: bool,
    pub supported_mention_permissions: &'static [MentionPermission],
    pub transcript: Option<TranscriptSource>,
    pub last_said_record: Option<LastSaidRecord>,
    pub turn_end_record: Option<TurnEndRecord>,
    pub token_record: Option<TokenRecord>,
    pub file_memory_dir_under_config: Option<&'static str>,
    pub account: Option<AccountAxis>,
    pub xdg_app: Option<XdgApp>,
    pub readonly_tools: Option<ReadonlyTools>,
    pub effort: Option<Effort>,
    pub skill_dirs: &'static [&'static str],
    pub interactive_handoff: bool,
    pub review_fork: bool,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("adapter pattern")
}

static CLAUDE_READY: LazyLock<Regex> = LazyLock::new(|| re(r"[❯›]\x{a0}"));
static CLAUDE_UNSENT: LazyLock<Regex> = LazyLock::new(|| re(r"❯\s*\[Pasted\s*text\s*#\d+[^❯]*$"));
static CODEX_READY: LazyLock<Regex> = LazyLock::new(|| re(r"Ask\s+\S+\s+to\s+do\s+anything"));
static CODEX_BUSY: LazyLock<Regex> = LazyLock::new(|| re(r"esc to interrupt"));
static CODEX_UNSENT: LazyLock<Regex> = LazyLock::new(|| re(r"tab to queue message"));
static OPENCODE_READY: LazyLock<Regex> = LazyLock::new(|| re(r"Ask anything|ctrl\+p"));
static OPENCODE_BUSY: LazyLock<Regex> = LazyLock::new(|| re(r"esc interrupt"));
static PI_READY: LazyLock<Regex> = LazyLock::new(|| re(r"\d+(?:\.\d+)?%/\d+(?:\.\d+)?[kM]\b"));
static PI_BUSY: LazyLock<Regex> = LazyLock::new(|| re(r"─+ [\x{2800}-\x{28ff}] Working"));
static OMP_READY: LazyLock<Regex> =
    LazyLock::new(|| re(r"\d+(?:\.\d+)?%[^\n]*?\b\d+(?:\.\d+)?[KM]\b"));
static OMP_BUSY: LazyLock<Regex> = LazyLock::new(|| re(r"Working…|[\x{2800}-\x{28ff}] \d+s >"));
/// 머리줄의 `<쓴 토큰> / <한도>k`. `❯` 는 세션이 준비되기 전에도, 일하는 중에도 보여 준비 표시로 쓸 수 없다(2.0.31 실측).
static GROK_READY: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b\d+(?:\.\d+)?[kM]? / \d+(?:\.\d+)?[kM]\b"));
static GROK_BUSY: LazyLock<Regex> = LazyLock::new(|| {
    re(r"Ctrl\+c:cancel|Waiting for response…|Starting session…|Resuming session…")
});
/// 정본 `screenGateFor` 의 `/(?!)/` — 어떤 화면에도 안 맞는다.
static NEVER: LazyLock<Regex> = LazyLock::new(|| re(r"[^\s\S]"));

const AUTO_READONLY: &[MentionPermission] = &[MentionPermission::Auto, MentionPermission::Readonly];
const XDG_ENV: &[&str] = &["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"];
const OPENCODE_CLI: TranscriptSource = TranscriptSource::Cli {
    list: &["session", "list", "--format", "json"],
    export: &["export", "<id>"],
    stats: Some(&["stats"]),
    parsed: false,
};

static CLAUDE_CODE: LazyLock<HarnessAdapter> = LazyLock::new(|| HarnessAdapter {
    harness: AgentHarness::ClaudeCode,
    command: "claude",
    execution_mention: ExecutionModel::Tui,
    execution_interactive: ExecutionModel::Tui,
    screen: Screen {
        ready: &CLAUDE_READY,
        gate: &DEFAULT_GATE_PATTERN,
        gate_measured: true,
        busy: None,
        ready_min_ms: None,
        unsent_hint: Some(&CLAUDE_UNSENT),
    },
    trust: Some(TrustLedger {
        kind: TrustKind::ClaudeJson,
        root: TrustRoot::AccountConfigDir,
        file: ".claude.json",
    }),
    mcp_registration: McpRegistration::ConfigFile,
    waits_for_mcp_before_prompt: true,
    turn_key_delivery: Some(TurnKeyDelivery::McpConfigEnv),
    command_rules: None,
    system_prompt_delivery: SystemPromptDelivery::FlagFile,
    allows_null_session_on_first_turn: false,
    supported_mention_permissions: AUTO_READONLY,
    transcript: Some(TranscriptSource::Files {
        dir_under_config: "projects",
        layout: TranscriptLayout::Flat,
        file_name: "<id>.jsonl",
        parsed: true,
    }),
    last_said_record: None,
    turn_end_record: None,
    token_record: Some(TokenRecord::ClaudeTranscript),
    file_memory_dir_under_config: Some("projects"),
    account: Some(AccountAxis {
        config_dir_env: &["CLAUDE_CONFIG_DIR"],
        pooled: true,
    }),
    xdg_app: None,
    readonly_tools: None,
    effort: Some(Effort::Flag("--effort")),
    skill_dirs: &[".claude/skills"],
    interactive_handoff: true,
    review_fork: true,
});

static CODEX: LazyLock<HarnessAdapter> = LazyLock::new(|| HarnessAdapter {
    harness: AgentHarness::Codex,
    command: "codex",
    execution_mention: ExecutionModel::Tui,
    execution_interactive: ExecutionModel::Tui,
    screen: Screen {
        ready: &CODEX_READY,
        gate: &DEFAULT_GATE_PATTERN,
        gate_measured: false,
        busy: Some(&CODEX_BUSY),
        ready_min_ms: Some(2_500),
        unsent_hint: Some(&CODEX_UNSENT),
    },
    trust: Some(TrustLedger {
        kind: TrustKind::CodexToml,
        root: TrustRoot::CodexHome,
        file: "config.toml",
    }),
    mcp_registration: McpRegistration::CliOverrides,
    waits_for_mcp_before_prompt: false,
    turn_key_delivery: Some(TurnKeyDelivery::EnvVars),
    command_rules: Some(CommandRules::CodexExecpolicy),
    system_prompt_delivery: SystemPromptDelivery::PromptPrefix,
    allows_null_session_on_first_turn: true,
    supported_mention_permissions: AUTO_READONLY,
    transcript: Some(TranscriptSource::Files {
        dir_under_config: "sessions",
        layout: TranscriptLayout::ByDate,
        file_name: "rollout-<ts>-<id>.jsonl",
        parsed: false,
    }),
    last_said_record: Some(LastSaidRecord::CodexRollout),
    turn_end_record: Some(TurnEndRecord::CodexRollout),
    token_record: Some(TokenRecord::CodexRollout),
    file_memory_dir_under_config: None,
    // C1b — codex 도 계정 축을 돈다(풀 계정마다 격리 홈 `codex-pool-homes/<풀>/<계정>`). 풀 설정이 없으면 축은 `[None]` 이라
    // 지금 길(`active.json` 계정 하나)과 같다.
    account: Some(AccountAxis {
        config_dir_env: &["CODEX_HOME"],
        pooled: true,
    }),
    xdg_app: None,
    readonly_tools: None,
    effort: Some(Effort::ConfigOverride("model_reasoning_effort")),
    skill_dirs: &[".agents/skills"],
    interactive_handoff: false,
    review_fork: false,
});

fn opencode_like(
    harness: AgentHarness,
    command: &'static str,
    turn_key_delivery: Option<TurnKeyDelivery>,
    last_said_record: Option<LastSaidRecord>,
    xdg_app: XdgApp,
) -> HarnessAdapter {
    HarnessAdapter {
        harness,
        command,
        execution_mention: ExecutionModel::Tui,
        execution_interactive: ExecutionModel::Tui,
        screen: Screen {
            ready: &OPENCODE_READY,
            gate: &DEFAULT_GATE_PATTERN,
            gate_measured: false,
            busy: Some(&OPENCODE_BUSY),
            ready_min_ms: None,
            unsent_hint: None,
        },
        trust: None,
        mcp_registration: McpRegistration::AccountConfig,
        waits_for_mcp_before_prompt: false,
        turn_key_delivery,
        command_rules: None,
        system_prompt_delivery: SystemPromptDelivery::PromptPrefix,
        allows_null_session_on_first_turn: true,
        supported_mention_permissions: AUTO_READONLY,
        transcript: Some(OPENCODE_CLI),
        last_said_record,
        turn_end_record: None,
        token_record: Some(TokenRecord::OpencodeStore),
        file_memory_dir_under_config: None,
        // H11c-2 B2 — 계정 폴더(XDG 데이터 뿌리)마다 격리 홈(`opencode-pool-homes/<풀>/<계정>`)을 지어 시도마다 바꿔 끼운다.
        // 실제로 풀을 돌리는 것은 등록부 `pool_turns` 까지 켜졌을 때다([`own_pool_axis`], C s144).
        account: Some(AccountAxis {
            config_dir_env: XDG_ENV,
            pooled: true,
        }),
        xdg_app: Some(xdg_app),
        readonly_tools: None,
        effort: Some(Effort::Flag("--variant")),
        skill_dirs: &[],
        interactive_handoff: false,
        review_fork: false,
    }
}

static OPENCODE: LazyLock<HarnessAdapter> = LazyLock::new(|| {
    opencode_like(
        AgentHarness::Opencode,
        "opencode",
        Some(TurnKeyDelivery::TurnConfigEnv),
        Some(LastSaidRecord::OpencodeExport),
        XdgApp {
            dir: "opencode",
            config_file: "opencode.jsonc",
            schema: "https://opencode.ai/config.json",
            user_config_files: &["opencode.json"],
        },
    )
});

/// opencode 포크. 정본 `KILO_ADAPTER` 가 `turnKeyDelivery`·`lastSaidRecord` 를 비우고 XDG 이름만 바꾼 것과 같다.
static KILO: LazyLock<HarnessAdapter> = LazyLock::new(|| {
    opencode_like(
        AgentHarness::Kilo,
        "kilo",
        Some(TurnKeyDelivery::TurnConfigEnv),
        None,
        XdgApp {
            dir: "kilo",
            config_file: "kilo.jsonc",
            schema: "https://app.kilo.ai/config.json",
            user_config_files: &["kilo.jsonc", "kilo.json"],
        },
    )
});

static PI: LazyLock<HarnessAdapter> = LazyLock::new(|| HarnessAdapter {
    harness: AgentHarness::Pi,
    command: "pi",
    execution_mention: ExecutionModel::Tui,
    execution_interactive: ExecutionModel::Tui,
    screen: Screen {
        ready: &PI_READY,
        gate: &DEFAULT_GATE_PATTERN,
        gate_measured: false,
        busy: Some(&PI_BUSY),
        ready_min_ms: Some(1_000),
        unsent_hint: None,
    },
    trust: None,
    mcp_registration: McpRegistration::AccountConfig,
    waits_for_mcp_before_prompt: false,
    // pi 는 stdio MCP 자식에 env 를 통째로 넘긴다(1.4.0 실측) — 다리 열쇠를 하네스 env 로 준다. 셸도 보지만 러너 링크 열쇠보다 좁다.
    turn_key_delivery: Some(TurnKeyDelivery::EnvVars),
    command_rules: None,
    system_prompt_delivery: SystemPromptDelivery::FlagFile,
    allows_null_session_on_first_turn: false,
    supported_mention_permissions: AUTO_READONLY,
    transcript: None,
    // 화면 답 추출이 비는 턴(끝말이 코드·경로 줄뿐)도 끝말을 옮긴다 — 세션 기록에서 읽는다.
    last_said_record: Some(LastSaidRecord::PiSession),
    turn_end_record: None,
    token_record: Some(TokenRecord::PiSession),
    file_memory_dir_under_config: None,
    // H11c-2 B3 — 계정 폴더(`PI_CODING_AGENT_DIR` 뿌리)마다 격리 홈(`pi-pool-homes/<풀>/<계정>`)을 지어 시도마다 바꿔 끼운다.
    // 실제로 풀을 돌리는 것은 등록부 `pool_turns` 까지 켜졌을 때다([`own_pool_axis`], C s144).
    account: Some(AccountAxis {
        config_dir_env: &["PI_CODING_AGENT_DIR"],
        pooled: true,
    }),
    xdg_app: None,
    readonly_tools: Some(ReadonlyTools {
        builtins: &["read", "grep", "find", "ls"],
        mcp_servers: &["harkroom"],
        list: Some(&["mcp", "list", "--json"]),
    }),
    effort: Some(Effort::Flag("--thinking")),
    skill_dirs: &[],
    interactive_handoff: false,
    review_fork: false,
});

static OMP: LazyLock<HarnessAdapter> = LazyLock::new(|| HarnessAdapter {
    harness: AgentHarness::Omp,
    command: "omp",
    execution_mention: ExecutionModel::Tui,
    execution_interactive: ExecutionModel::Tui,
    screen: Screen {
        ready: &OMP_READY,
        gate: &DEFAULT_GATE_PATTERN,
        gate_measured: false,
        busy: Some(&OMP_BUSY),
        ready_min_ms: Some(1_000),
        unsent_hint: None,
    },
    trust: None,
    mcp_registration: McpRegistration::AccountConfig,
    waits_for_mcp_before_prompt: false,
    // omp 는 stdio MCP 자식에 env 를 통째로 넘긴다(18.12.6 실측) — 다리 열쇠를 하네스 env 로 준다(pi 와 같은 꼴).
    turn_key_delivery: Some(TurnKeyDelivery::EnvVars),
    command_rules: None,
    system_prompt_delivery: SystemPromptDelivery::FlagFile,
    allows_null_session_on_first_turn: false,
    supported_mention_permissions: AUTO_READONLY,
    transcript: None,
    last_said_record: None,
    turn_end_record: Some(TurnEndRecord::OmpSession),
    token_record: Some(TokenRecord::PiSession),
    file_memory_dir_under_config: None,
    account: Some(AccountAxis {
        config_dir_env: &["PI_CODING_AGENT_DIR", "HOME"],
        pooled: false,
    }),
    xdg_app: None,
    readonly_tools: Some(ReadonlyTools {
        builtins: &["read", "grep", "glob"],
        mcp_servers: &["harkroom"],
        list: None,
    }),
    effort: Some(Effort::Flag("--thinking")),
    skill_dirs: &[],
    interactive_handoff: false,
    review_fork: false,
});

/// xAI grok CLI 2.x. 2.0.31 을 macOS 에서 가짜 모델로 쟀다 — 실제 로그인·모델 응답은 재지 않았다.
static GROK: LazyLock<HarnessAdapter> = LazyLock::new(|| HarnessAdapter {
    harness: AgentHarness::Grok,
    command: "grok",
    execution_mention: ExecutionModel::Tui,
    execution_interactive: ExecutionModel::Tui,
    screen: Screen {
        ready: &GROK_READY,
        gate: &DEFAULT_GATE_PATTERN,
        gate_measured: false,
        busy: Some(&GROK_BUSY),
        ready_min_ms: Some(1_000),
        unsent_hint: None,
    },
    // 신뢰 장부는 홈을 지을 때 함께 쓴다(`grok_home`).
    trust: None,
    mcp_registration: McpRegistration::AccountConfig,
    waits_for_mcp_before_prompt: false,
    // MCP 자식은 env 를 물려받지 않는다 — `config.toml` 의 `env = { K = "${K}" }` 가 하네스 env 에서 푼다.
    turn_key_delivery: Some(TurnKeyDelivery::EnvVars),
    command_rules: None,
    system_prompt_delivery: SystemPromptDelivery::PromptPrefix,
    allows_null_session_on_first_turn: false,
    supported_mention_permissions: AUTO_READONLY,
    transcript: None,
    last_said_record: None,
    turn_end_record: None,
    // `agent-host/sessions/<id>/usage.json` 에 적힌다 — 읽기는 아직 없다(모름으로 둔다).
    token_record: None,
    file_memory_dir_under_config: None,
    account: Some(AccountAxis {
        config_dir_env: &["GROK_HOME"],
        pooled: true,
    }),
    xdg_app: None,
    readonly_tools: None,
    effort: Some(Effort::Flag("--effort")),
    skill_dirs: &[],
    interactive_handoff: false,
    review_fork: false,
});

/// 표 조회(정본 `ADAPTERS[harness]`). `None` 은 `'unsupported'`(gemini).
pub fn adapter(harness: AgentHarness) -> Option<&'static HarnessAdapter> {
    match harness {
        AgentHarness::ClaudeCode => Some(&CLAUDE_CODE),
        AgentHarness::Codex => Some(&CODEX),
        AgentHarness::Opencode => Some(&OPENCODE),
        AgentHarness::Kilo => Some(&KILO),
        AgentHarness::Pi => Some(&PI),
        AgentHarness::Omp => Some(&OMP),
        AgentHarness::Grok => Some(&GROK),
        AgentHarness::Gemini => None,
    }
}

/// 어댑터가 없는 하네스를 부른 오류(정본 `adapterFor` 의 throw). 문구에 경로·화면 원문은 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported(pub AgentHarness);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "adapter_for: {} has no adapter (caller did not check runnable harnesses)",
            self.0.as_str()
        )
    }
}

impl std::error::Error for Unsupported {}

/// 정본 `adapterFor`.
pub fn adapter_for(harness: AgentHarness) -> Result<&'static HarnessAdapter, Unsupported> {
    adapter(harness).ok_or(Unsupported(harness))
}

// ── 정본 index.ts 의 조회 함수들. 어댑터 없는 하네스의 값은 정본과 같게 둔다. ──────────

pub fn reads_session_transcript(h: AgentHarness) -> bool {
    matches!(
        adapter(h).and_then(|a| a.transcript),
        Some(TranscriptSource::Files { parsed: true, .. })
    )
}

pub fn execution_model_for(h: AgentHarness, mode: Mode) -> Result<ExecutionModel, Unsupported> {
    let a = adapter_for(h)?;
    Ok(match mode {
        Mode::Mention => a.execution_mention,
        Mode::Interactive => a.execution_interactive,
    })
}

pub fn uses_tui_for_mention(h: AgentHarness) -> Result<bool, Unsupported> {
    Ok(execution_model_for(h, Mode::Mention)? == ExecutionModel::Tui)
}

pub fn prefixes_system_prompt(h: AgentHarness) -> Result<bool, Unsupported> {
    Ok(adapter_for(h)?.system_prompt_delivery == SystemPromptDelivery::PromptPrefix)
}

pub fn file_memory_dir_under_config(h: AgentHarness) -> Option<&'static str> {
    adapter(h).and_then(|a| a.file_memory_dir_under_config)
}

pub fn supports_review_fork(h: AgentHarness) -> bool {
    adapter(h).is_some_and(|a| a.review_fork)
}

/// 이 하네스의 계정 풀이 어느 계정 묶음 것인가(계정 크레이트의 고정 표). 풀이 없는 하네스는 `None`.
pub fn account_pool_harness(h: AgentHarness) -> Option<harkroom_accounts::AccountHarness> {
    harkroom_accounts::account_harness_of_server(h.as_str())
}

/// 세션 기록이 **계정 폴더 안에** 있는가 — claude 는 계정마다 기록 폴더가 따로라 계정을 바꾸면 세션을 이을 수 없다. codex 는
/// 계정 홈들이 `sessions` 하나를 같이 쓰므로(C1b) 계정을 넘겨도 세션을 잇는다.
///
/// H11c-2 B2 — opencode·kilo 도 계정마다 홈이 따로고 세션(`opencode.db`)이 그 홈 안에 있다(사람 결정 ① 「계정별 세션」) — 계정이
/// 바뀌면 새 세션이다. B3 — pi 도 같다(세션이 계정 홈의 `sessions/` 안).
pub fn sessions_per_account(h: AgentHarness) -> bool {
    use harkroom_accounts::AccountHarness as A;
    matches!(
        account_pool_harness(h),
        Some(A::Claude | A::Opencode | A::Kilo | A::Pi | A::Grok)
    )
}

/// 이 하네스의 턴이 어느 계정 축으로 도는가(H11c-2 B2) — [`crate::call_maker::CallMaker::hub_for`]·기록 고르기·실패 표식이
/// 같은 판정을 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisOf {
    /// claude 계정 축.
    Claude,
    /// 그 하네스 자기 축([`own_pool_axis`]).
    Own(harkroom_accounts::AccountHarness),
    /// 계정 축 없음 — 기본 축(`[None]`·lane 폴더)으로 돈다. claude 축을 빌리지 않는다: 빌리면 이 하네스의 인증 실패 문구가
    /// claude 계정 폴더에 표식을 세우고(security s146), claude 계정 회전이 이 하네스의 세션을 끊는다.
    None,
}

pub fn axis_of(h: AgentHarness) -> AxisOf {
    match account_pool_harness(h) {
        Some(harkroom_accounts::AccountHarness::Claude) => AxisOf::Claude,
        _ => own_pool_axis(h).map_or(AxisOf::None, AxisOf::Own),
    }
}

/// 이 하네스의 턴이 계정을 **실제로 돌리는가** — 계정 축(claude 또는 자기 축)이 있을 때만. 기록의 계정 칸·세션 버리기·계정 칩은
/// 이것이 참일 때만 뜻이 있다(어댑터 `pooled` 만으로는 아니다 — 등록부 `pool_turns` 가 꺼진 하네스는 축이 없다).
pub fn rotates_accounts(h: AgentHarness) -> bool {
    axis_of(h) != AxisOf::None
}

/// 이 하네스의 사용 한도가 **어느 구독의 것인가** — 실패 글에 적는 이름. 여러 회사의 모델을 쓰는 하네스는 하네스만 보고 알 수 없어
/// `None` 이다. API 키 연결로 도는 턴인지는 부르는 쪽이 먼저 가린다([`crate::mention_deps::MentionDeps::with_subscription`]).
pub fn subscription_name(h: AgentHarness) -> Option<&'static str> {
    match h {
        AgentHarness::ClaudeCode => Some("Claude"),
        AgentHarness::Codex => Some("GPT(Codex)"),
        _ => None,
    }
}

pub fn has_account_pool(h: AgentHarness) -> Result<bool, Unsupported> {
    Ok(adapter_for(h)?.account.is_some_and(|a| a.pooled))
}

/// 이 하네스가 claude 밖의 **자기 계정 축**으로 풀 계정을 턴마다 바꿔 도는가(H11c-2 B1) — 그 축의 계정 묶음. 둘 다여야 한다:
/// 등록부 줄이 `pool_turns`(hello `poolHarnesses` 에 싣는 줄 — 서버가 풀 자격을 정해 보내는 줄)이고, 어댑터가 계정 홈을 턴마다
/// 바꿔 끼울 줄 안다(`pooled`, C1b). C(H11c-2) 부터 codex·opencode·kilo·pi — omp 는 둘 다 거짓이라 `None`(D 몫).
/// [`crate::call_maker::CallMaker::hub_for`] 가 축을 고르는 조건과 [`turn_pool_capable`] 이 같은 이 함수를 쓴다.
pub fn own_pool_axis(h: AgentHarness) -> Option<harkroom_accounts::AccountHarness> {
    let ah = account_pool_harness(h)?;
    (ah != harkroom_accounts::AccountHarness::Claude
        && ah.spec().pool_turns
        && has_account_pool(h).unwrap_or(false))
    .then_some(ah)
}

/// 서버가 턴에 정해 준 풀(CR5)을 이 러너가 **그 하네스의 계정 축으로** 풀 수 있는가(C2). claude 는 언제나, 그 밖의 하네스는
/// 자기 축이 있을 때([`own_pool_axis`] — 등록부 `pool_turns` ∧ 어댑터 `pooled`)만. 그 밖의 하네스에 풀이 정해져 오면 부르는
/// 쪽이 턴을 실패로 닫는다(기동 계정·기본 로그인으로 대신 돌지 않는다).
pub fn turn_pool_capable(h: AgentHarness) -> bool {
    match account_pool_harness(h) {
        Some(harkroom_accounts::AccountHarness::Claude) => true,
        Some(_) => own_pool_axis(h).is_some(),
        None => false,
    }
}

pub fn discovers_session_id_after_turn(h: AgentHarness) -> Result<bool, Unsupported> {
    Ok(adapter_for(h)?.allows_null_session_on_first_turn)
}

/// 정본 `injectionFactsFor`. `readyMinMs` 0 은 정본처럼 "없음"으로 친다.
pub struct InjectionFacts {
    pub ready_pattern: &'static Regex,
    pub ready_min_ms: Option<u64>,
    pub unsent_hint: Option<&'static Regex>,
}

pub fn injection_facts_for(h: AgentHarness) -> Result<InjectionFacts, Unsupported> {
    let s = &adapter_for(h)?.screen;
    Ok(InjectionFacts {
        ready_pattern: s.ready,
        ready_min_ms: s.ready_min_ms.filter(|ms| *ms > 0),
        unsent_hint: s.unsent_hint,
    })
}

pub struct ScreenIdleFacts {
    pub ready: &'static Regex,
    pub busy: &'static Regex,
    pub gate: &'static Regex,
}

/// 정본 `screenIdleFactsFor` — `busy` 가 있는 하네스만 화면으로 끝을 읽는다.
pub fn screen_idle_facts_for(h: AgentHarness) -> Option<ScreenIdleFacts> {
    let s = &adapter(h)?.screen;
    Some(ScreenIdleFacts {
        ready: s.ready,
        busy: s.busy?,
        gate: s.gate,
    })
}

pub fn screen_gate_for(h: AgentHarness) -> &'static Regex {
    adapter(h).map_or(&*NEVER, |a| a.screen.gate)
}

pub fn command_rules_of(h: AgentHarness) -> Option<CommandRules> {
    adapter(h).and_then(|a| a.command_rules)
}

pub fn turn_key_delivery_of(h: AgentHarness) -> Option<TurnKeyDelivery> {
    adapter(h).and_then(|a| a.turn_key_delivery)
}

pub fn waits_for_mcp_before_prompt(h: AgentHarness) -> Result<bool, Unsupported> {
    Ok(adapter_for(h)?.waits_for_mcp_before_prompt)
}

pub fn harness_command(h: AgentHarness) -> Result<&'static str, Unsupported> {
    Ok(adapter_for(h)?.command)
}

pub fn last_said_record_of(h: AgentHarness) -> Option<LastSaidRecord> {
    adapter(h).and_then(|a| a.last_said_record)
}

pub fn token_record_of(h: AgentHarness) -> Option<TokenRecord> {
    adapter(h).and_then(|a| a.token_record)
}

pub fn turn_end_record_of(h: AgentHarness) -> Option<TurnEndRecord> {
    adapter(h).and_then(|a| a.turn_end_record)
}

fn config_dir_env_of(h: AgentHarness) -> &'static [&'static str] {
    adapter(h)
        .and_then(|a| a.account)
        .map_or(&[], |a| a.config_dir_env)
}

pub fn uses_xdg_home(h: AgentHarness) -> bool {
    config_dir_env_of(h).contains(&"XDG_CONFIG_HOME")
}

pub fn reads_builtin_skills(h: AgentHarness, read_only: bool) -> bool {
    !read_only && adapter(h).is_some_and(|a| !a.skill_dirs.is_empty())
}

pub fn readonly_tools_for(h: AgentHarness) -> Option<ReadonlyTools> {
    adapter(h).and_then(|a| a.readonly_tools)
}

pub fn uses_pi_home(h: AgentHarness) -> bool {
    let env = config_dir_env_of(h);
    env.contains(&"PI_CODING_AGENT_DIR") && !env.contains(&"HOME")
}

pub fn uses_grok_home(h: AgentHarness) -> bool {
    config_dir_env_of(h).contains(&"GROK_HOME")
}

pub fn uses_omp_home(h: AgentHarness) -> bool {
    let env = config_dir_env_of(h);
    env.contains(&"PI_CODING_AGENT_DIR") && env.contains(&"HOME")
}

pub fn xdg_app_for(h: AgentHarness) -> Option<XdgApp> {
    adapter(h).and_then(|a| a.xdg_app)
}

/// 정본 `allXdgApps` — 표 순서대로.
pub fn all_xdg_apps() -> Vec<XdgApp> {
    AgentHarness::ALL
        .into_iter()
        .filter_map(xdg_app_for)
        .collect()
}

#[cfg(test)]
mod tests;
