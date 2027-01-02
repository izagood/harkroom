//! 하네스 자식 env 조립(S3 B3d-3). 정본 `packages/agent/src/turn.ts` 의 `childEnv`·`HARNESS_ENV_DENYLIST`·`LANE_ENV_ALLOW`·
//! `laneGhConfigDir`·`harnessPath` 와 `providerLane.ts` 의 lane env 표.
//!
//! 정본과 다른 점(security 낮음 닫기): 턴마다 바뀌는 이름(`HARKROOM_TURN_ID`·`HARKROOM_TURN_CAUSE`·`HARKROOM_GATE_FILE`·
//! `HARKROOM_CODEX_HOOK`·턴 열쇠 둘)은 **부모 env 에서 먼저 지우고** 이 턴이 받은 값만 얹는다. 정본은 관문 파일·codex hook 을
//! 받은 턴에만 덮어써, 러너 env 에 남은 옛 값이 그 값을 안 받은 턴에 그대로 흘렀다.
//!
//! 부모 env 와 홈은 인자로 받는다 — 프로세스 env 를 읽는 자리는 부르는 쪽 하나로 둔다(시험이 프로세스 env 를 건드리지 않게).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::adapter::{AgentHarness, TurnKeyDelivery, turn_key_delivery_of};
use crate::lane_shell_env::LANE_SHELL_ENV_FILE;
use crate::omp_home::omp_dirs;
use crate::opencode_home::{opencode_dirs, opencode_lane_home};

/// 자식에 물려주지 않는 키(#374·인증 주입 넷). 근거는 정본 상수 주석에 있다 — 지우려거든 거기부터 읽어라.
pub const HARNESS_ENV_DENYLIST: [&str; 5] = [
    "CLAUDE_CODE_CHILD_SESSION",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// API 키 연결 턴은 물려받지 않고 이 목록으로 짓는다(security W2, L1b).
pub const LANE_ENV_ALLOW: [&str; 25] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "LANG",
    "TMPDIR",
    "TZ",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HARKROOM_OPERATOR_SOCKET",
    "HARKROOM_RUNNER_ID",
    // 링크 열쇠(`HARKROOM_RUNNER_SECRET`)는 넣지 않는다(security #2095 nit) — 부모 env 허용 목록에서 이미 빠졌지만, 이 목록에
    // 남아 있으면 부모 env 짓기가 바뀌었을 때 lane 자식에게 다시 새는 길이 된다. 브릿지는 턴 열쇠로 붙는다.
    "HARKROOM_MCP_READY_FILE",
    "HARKROOM_OPERATOR_VERSION",
];
const LANE_ENV_ALLOW_PREFIXES: [&str; 2] = ["LC_", "XDG_"];

pub fn lane_env_allowed(key: &str) -> bool {
    LANE_ENV_ALLOW.contains(&key) || LANE_ENV_ALLOW_PREFIXES.iter().any(|p| key.starts_with(p))
}

/// 하네스 자식의 **부모 env 허용 목록**(L3d-2, security #2093 조건 ②). 러너 env 전체를 물려주지 않고 이 이름만 넘긴다 —
/// 러너가 쥔 오퍼레이터 링크 열쇠(`HARKROOM_RUNNER_SECRET`)·옛 PAT(`HARKROOM_PAT`)·사람 셸에서 샌 토큰은 목록에 없어 자식에 닿지 않는다.
///
/// 정본 `childEnv` 는 러너 env 를 통째로 상속하고 [`HARNESS_ENV_DENYLIST`] 만 뺐다(하네스가 무엇을 읽는지 다 모른다는 이유).
/// 여기서는 닫힌 쪽을 고른다: 기본 실행 환경(lane 목록과 같은 바탕) + git ssh(`SSH_AUTH_SOCK`). 로그인은 `HOME`·`USER`(Keychain)로
/// 닿는다. `CODEX_HOME` 은 **넣지 않는다**(c1) — codex 홈은 러너가 정한 격리 홈만 쓴다([`child_env`]). 러너 env 의 값을 물려주면
/// 사람 `~/.codex`(개인 config·MCP·세션)로 돈다. 하네스 홈·턴 값은 [`child_env`] 가 이 위에 얹는다.
/// 링크 열쇠는 일부러 뺀다 — 브릿지는 턴 열쇠(`HARKROOM_TURN_GRANT`·`HARKROOM_TURN_BRIDGE_KEY`)로 붙는다. 턴 열쇠를 못 맡긴 턴은
/// 브릿지가 오퍼레이터에 못 붙는다(닫히는 쪽).
pub const HARNESS_PARENT_ENV_ALLOW: [&str; 26] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "LANG",
    "TMPDIR",
    "TZ",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HARKROOM_OPERATOR_SOCKET",
    "HARKROOM_RUNNER_ID",
    "HARKROOM_MCP_READY_FILE",
    "HARKROOM_OPERATOR_VERSION",
    "SSH_AUTH_SOCK",
];

pub fn harness_parent_env_allowed(key: &str) -> bool {
    HARNESS_PARENT_ENV_ALLOW.contains(&key)
        || LANE_ENV_ALLOW_PREFIXES.iter().any(|p| key.starts_with(p))
}

/// 러너 env 에서 하네스 자식에 넘길 이름만 고른다(`MakerConfig::parent_env` 를 채우는 자리). 값은 그대로 옮긴다.
pub fn harness_parent_env(runner_env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    runner_env
        .iter()
        .filter(|(k, _)| harness_parent_env_allowed(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub const RUNNER_TURN_CAUSE_ENV: &str = "HARKROOM_TURN_CAUSE";
pub const RUNNER_TURN_ID_ENV: &str = "HARKROOM_TURN_ID";
pub const RUNNER_GATE_FILE_ENV: &str = "HARKROOM_GATE_FILE";
/// 브릿지가 첫 `tools/list` 답을 쓴 뒤 만드는 표식 파일(정본 `RUNNER_MCP_READY_FILE_ENV`, 오퍼레이터 `mcp_bridge::ENV_READY_FILE`).
pub const RUNNER_MCP_READY_FILE_ENV: &str = "HARKROOM_MCP_READY_FILE";
pub const CODEX_HOOK_SPEC_ENV: &str = "HARKROOM_CODEX_HOOK";
/// 이 턴의 채널·스레드 id(`codex_rules::TURN_CHANNEL_ENV`·`TURN_THREAD_ENV`, 오퍼레이터 `codex_permission` 과 같은 값).
pub const RUNNER_TURN_CHANNEL_ENV: &str = crate::codex_rules::TURN_CHANNEL_ENV;
pub const RUNNER_TURN_THREAD_ENV: &str = crate::codex_rules::TURN_THREAD_ENV;
pub const RUNNER_TURN_KEY_SHELL_ENV: &str = "HARKROOM_TURN_GRANT";
pub const RUNNER_TURN_KEY_BRIDGE_ENV: &str = "HARKROOM_TURN_BRIDGE_KEY";
pub const RUNNER_LINK_SECRET_ENV: &str = "HARKROOM_RUNNER_SECRET";
/// grok 의 `config.toml` 이 harkroom 다리에 넘기는 이름들. grok 은 env 에 없는 이름을 글자 그대로(`${이름}`) 넘기므로,
/// 비어 있더라도 늘 env 에 둔다(다리는 빈 값을 「없음」으로 읽는다).
pub const GROK_BRIDGE_ENV: [&str; 6] = [
    crate::config::RUNNER_LINK_ENV_KEYS[0],
    crate::config::RUNNER_LINK_ENV_KEYS[1],
    RUNNER_LINK_SECRET_ENV,
    RUNNER_TURN_CAUSE_ENV,
    RUNNER_TURN_ID_ENV,
    RUNNER_TURN_KEY_BRIDGE_ENV,
];
pub const GH_CONFIG_DIR_ENV: &str = "GH_CONFIG_DIR";

/// 정본 `PROVIDER_LANE_ENV_KEYS` — lane 이 넣을 수 있는 키. 없는 하네스는 lane 을 못 쓴다.
pub fn provider_lane_keys(h: AgentHarness) -> Option<&'static [&'static str]> {
    use AgentHarness::*;
    match h {
        ClaudeCode => Some(&["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"]),
        Opencode => Some(&["OPENCODE_CONFIG"]),
        Kilo => Some(&["KILO_CONFIG"]),
        Codex => Some(&["HARKROOM_LANE_API_KEY", "HARKROOM_LANE_BASE_URL"]),
        Omp => Some(&["HARKROOM_OMP_LANE_BASE_URL", "HARKROOM_OMP_LANE_KEY_FILE"]),
        Pi => Some(&["HARKROOM_PI_LANE_BASE_URL", "HARKROOM_PI_LANE_KEY_FILE"]),
        Grok => Some(&["HARKROOM_GROK_LANE_KEY", "HARKROOM_GROK_LANE_BASE_URL"]),
        Gemini => None,
    }
}

/// 정본 `PROVIDER_LANE_ARGV_ONLY_KEYS` — 허용되지만 하네스 env 에는 넣지 않는다(argv 조립에만).
pub fn provider_lane_argv_only_keys(h: AgentHarness) -> &'static [&'static str] {
    use AgentHarness::*;
    match h {
        Codex => &["HARKROOM_LANE_BASE_URL"],
        Omp => &["HARKROOM_OMP_LANE_BASE_URL", "HARKROOM_OMP_LANE_KEY_FILE"],
        Pi => &["HARKROOM_PI_LANE_BASE_URL", "HARKROOM_PI_LANE_KEY_FILE"],
        Grok => &["HARKROOM_GROK_LANE_BASE_URL"],
        _ => &[],
    }
}

/// 그 lane 턴의 모델 주소가 이 기기 안(`127.0.0.1`·`localhost`)이라는 표지. `provider_lane` 이 싣고 [`child_env`] 가 읽은 뒤
/// 버린다 — 하네스 env 에는 넣지 않는다(주소가 턴 파일에만 있는 하네스도 같은 표지로 안다).
pub const LANE_LOCAL_ENV: &str = "HARKROOM_LANE_LOCAL";
/// 이 기기 안 주소로 직접 붙게 하는 이름들.
const LOCAL_HOSTS: [&str; 2] = ["127.0.0.1", "localhost"];

/// 이 기기 안 주소([`LOCAL_HOSTS`])를 `NO_PROXY`·`no_proxy` 에 더한다. 있던 값은 지킨다 — 한쪽 이름에만 값이 있으면 다른
/// 쪽도 그 값에서 잇는다(하네스마다 먼저 읽는 이름이 달라 한쪽만 새로 생기면 있던 값이 가려진다).
fn add_local_no_proxy(env: &mut BTreeMap<String, String>) {
    const NAMES: [&str; 2] = ["NO_PROXY", "no_proxy"];
    let had = NAMES.map(|n| env.get(n).filter(|v| !v.trim().is_empty()).cloned());
    for (i, name) in NAMES.into_iter().enumerate() {
        let mut v = had[i]
            .clone()
            .or_else(|| had[1 - i].clone())
            .unwrap_or_default();
        // `*` 하나면 이미 전부다(뒤에 덧붙이면 그 뜻을 잃는 구현이 있다).
        if v.trim() != "*" {
            for host in LOCAL_HOSTS {
                if !v.split(',').any(|e| e.trim().eq_ignore_ascii_case(host)) {
                    if !v.is_empty() {
                        v.push(',');
                    }
                    v.push_str(host);
                }
            }
        }
        env.insert(name.to_owned(), v);
    }
}

/// 정본 `PROVIDER_LANE_FIXED_ENV` — lane 턴에 기본으로 얹는 동작 스위치. 키의 추가 설정에 같은 이름이 있으면 그 값이 이긴다.
pub fn provider_lane_fixed_env(h: AgentHarness) -> &'static [(&'static str, &'static str)] {
    use AgentHarness::*;
    match h {
        ClaudeCode => &[("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", "1")],
        Opencode => &[
            ("OPENCODE_DISABLE_CLAUDE_CODE", "1"),
            ("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1"),
            ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
            ("OPENCODE_DISABLE_PROJECT_CONFIG", "1"),
        ],
        Kilo => &[
            ("KILO_DISABLE_PROJECT_CONFIG", "1"),
            ("KILO_DISABLE_CLAUDE_CODE", "1"),
            ("KILO_DISABLE_EXTERNAL_SKILLS", "1"),
            ("KILO_DISABLE_AUTOUPDATE", "1"),
        ],
        _ => &[],
    }
}

/// 러너가 띄우는 하네스에 **늘** 얹는 스위치 — 계정 로그인이든 lane 이든, 어느 모드든 같다.
///
/// claude 의 자동 메모리(`<CLAUDE_CONFIG_DIR>/projects/<cwd>/memory/`)를 끈다. 거기 적힌 기억은 그 기기·계정·작업 폴더에서만
/// 보이므로, 기억을 쓰는 자리를 서버(`memory.set`) 하나로 둔다(소유자 결정 2026-12-29). 설정(`autoMemoryEnabled`)이 아니라
/// env 인 까닭: 모든 claude 턴이 [`child_env`] 를 지나고, `--settings` 는 모드·권한마다 따로 지어져 빠지는 길이 생기기 쉽다.
pub fn harness_fixed_env(h: AgentHarness) -> &'static [(&'static str, &'static str)] {
    match h {
        AgentHarness::ClaudeCode => &[("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")],
        _ => &[],
    }
}

/// 정본 `LANE_TEST_HOME_ENV` — lane 턴의 홈 표지 자리 이름.
pub fn lane_test_home_env(h: AgentHarness) -> Option<&'static str> {
    match h {
        AgentHarness::Opencode => Some("OPENCODE_TEST_HOME"),
        AgentHarness::Kilo => Some("KILO_TEST_HOME"),
        _ => None,
    }
}

/// 정본 shared `harnessFallbackBinDirs` — PATH 밖 설치 자리(홈 기준).
pub fn harness_fallback_bin_dirs(h: AgentHarness) -> &'static [&'static str] {
    use AgentHarness::*;
    match h {
        Opencode => &[".opencode/bin"],
        Kilo => &[".kilo/bin"],
        Pi => &[".pi/agent/bin"],
        Omp => &[".local/bin"],
        Grok => &[".grok/bin"],
        _ => &[],
    }
}

/// 정본 `harnessPath` — 주어진 PATH **뒤에** 설치 관례 자리를 붙인다(사람이 둔 것이 이긴다).
/// PATH 목록 구분자 — 유닉스 `:`, Windows `;`.
pub const PATH_LIST_SEP: &str = if cfg!(windows) { ";" } else { ":" };

pub fn harness_path(h: AgentHarness, base_path: Option<&str>, home: &Path) -> String {
    // 하크룸이 받은 grok 은 **앞에** 붙인다 — 사람 PATH 에 못 쓰는 다른 판이 있어도 받은 판으로 돈다.
    let own = (h == AgentHarness::Grok).then(|| {
        home.join(harkroom_accounts::GROK_BIN_DIR)
            .to_string_lossy()
            .into_owned()
    });
    let fallback: Vec<String> = harness_fallback_bin_dirs(h)
        .iter()
        .map(|d| home.join(d).to_string_lossy().into_owned())
        .collect();
    if fallback.is_empty() {
        return base_path.unwrap_or("").to_owned();
    }
    let mut parts: Vec<String> = own.into_iter().collect();
    if let Some(p) = base_path.filter(|p| !p.is_empty()) {
        parts.push(p.to_owned());
    }
    parts.extend(fallback);
    parts.join(PATH_LIST_SEP)
}

/// 정본 `laneGhConfigDir` — API 키 연결 opencode 턴에 `gh` 승인 규칙이 있을 때만 gh 설정 자리.
pub fn lane_gh_config_dir(
    h: AgentHarness,
    provider_lane: bool,
    tool_allows: &[String],
    xdg_config_home: Option<&str>,
    home: &Path,
) -> Option<PathBuf> {
    if h != AgentHarness::Opencode || !provider_lane {
        return None;
    }
    if !tool_allows.iter().any(|r| gh_rule(r)) {
        return None;
    }
    let base = match xdg_config_home {
        Some(x) if x.starts_with('/') => PathBuf::from(x),
        _ => home.join(".config"),
    };
    Some(base.join("gh"))
}

/// 정본 정규식 `/^Bash\(gh(\s|:\*\)$|\)$)/`.
fn gh_rule(rule: &str) -> bool {
    let Some(rest) = rule.strip_prefix("Bash(gh") else {
        return false;
    };
    rest.starts_with(|c: char| c.is_whitespace()) || rest == ":*)" || rest == ")"
}

/// 턴 열쇠 둘(정본 `TurnKeys`). **`Debug` 는 값을 싣지 않는다**(손으로 짠다).
#[derive(Clone, PartialEq, Eq)]
pub struct TurnKeys {
    pub shell: String,
    pub bridge: String,
}

impl fmt::Debug for TurnKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TurnKeys(<가림>)")
    }
}

/// env 맵을 **이름만** 보인다(값에 lane 키·PAT·턴 열쇠가 든다).
pub(crate) struct EnvNames<'a>(pub &'a BTreeMap<String, String>);

impl fmt::Debug for EnvNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

/// 정본 `childEnv` 의 `homes` 인자 + 이 조각에서 턴마다 덮어쓰는 두 값(`gate_file`·`codex_hook_spec`).
/// **`Debug` 는 lane env 의 값과 턴 열쇠를 싣지 않는다**(손으로 짠다) — 하네스 env 로만 간다.
#[derive(Clone)]
pub struct ChildEnvInput<'a> {
    pub harness: AgentHarness,
    pub codex_home: Option<&'a Path>,
    pub claude_config_dir: Option<&'a Path>,
    pub opencode_home: Option<&'a Path>,
    pub pi_home: Option<&'a Path>,
    pub grok_home: Option<&'a Path>,
    pub omp_home: Option<&'a Path>,
    pub omp_agent_dir: Option<&'a Path>,
    pub cause_message_id: Option<&'a str>,
    pub turn_id: Option<&'a str>,
    pub provider_env: Option<&'a BTreeMap<String, String>>,
    pub gh_config_dir: Option<&'a Path>,
    pub turn_keys: Option<&'a TurnKeys>,
    pub opencode_turn_config: Option<&'a Path>,
    pub gate_file: Option<&'a Path>,
    /// 이 턴의 MCP 준비 표식 자리(T4c) — 있으면 `HARKROOM_MCP_READY_FILE` 로 싣는다.
    pub mcp_ready_file: Option<&'a Path>,
    pub codex_hook_spec: Option<&'a str>,
    /// grok lane 턴의 판정 재료(`grok_home::encode_hook_spec`).
    pub grok_hook_spec: Option<&'a str>,
    /// 이 턴의 채널·스레드 id — codex 승인 요청 hook 이 읽는다(hook 입력에 없다).
    pub turn_channel: Option<&'a str>,
    pub turn_thread: Option<&'a str>,
    /// 오퍼레이터 실행 파일 — 있으면 턴 셸의 git 이 `https://github.com` 자격을 그 `git-credential` 명령에 묻게 한다
    /// ([`add_git_credential_env`]). 턴 열쇠가 있는 턴에만, API 키 연결(lane) 턴이 아닐 때만 얹는다.
    pub git_credential_bin: Option<&'a str>,
    /// 샌드박스 턴이면 읽기용 `git` 이 든 폴더([`crate::turn_git`]) — PATH 맨 앞에 서고, git 자격은 얹지 않는다.
    pub git_dir: Option<&'a str>,
}

impl fmt::Debug for ChildEnvInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildEnvInput")
            .field("harness", &self.harness)
            .field("provider_env", &self.provider_env.map(EnvNames))
            .field("turn_keys", &self.turn_keys.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a> ChildEnvInput<'a> {
    pub fn new(harness: AgentHarness) -> Self {
        Self {
            harness,
            codex_home: None,
            claude_config_dir: None,
            opencode_home: None,
            pi_home: None,
            grok_home: None,
            omp_home: None,
            omp_agent_dir: None,
            cause_message_id: None,
            turn_id: None,
            provider_env: None,
            gh_config_dir: None,
            turn_keys: None,
            opencode_turn_config: None,
            gate_file: None,
            mcp_ready_file: None,
            codex_hook_spec: None,
            grok_hook_spec: None,
            turn_channel: None,
            turn_thread: None,
            git_credential_bin: None,
            git_dir: None,
        }
    }
}

/// 조립 거절. 값·경로는 싣지 않는다 — 하네스와 env **이름**만.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildEnvError {
    /// lane 이 그 하네스에 허용되지 않은 env 를 넣으려 했다(조용히 버리면 계정 로그인으로 돈다).
    LaneKeyNotAllowed { harness: AgentHarness, key: String },
    /// lane 턴의 홈 표지 이름을 모른다 — 사람 홈 설정이 실린다.
    LaneTestHomeUnknown { harness: AgentHarness },
    /// codex 턴인데 격리 홈이 없다 — 띄우면 codex 가 사람 `~/.codex` 를 쓴다(c1). 턴을 띄우지 않는다.
    CodexHomeMissing,
    /// opencode·kilo 턴인데 격리 XDG 홈이 없다 — 띄우면 사람 `~/.config`·`~/.local/share` 를 쓴다(o1). 턴을 띄우지 않는다.
    OpencodeHomeMissing,
}

impl fmt::Display for ChildEnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LaneKeyNotAllowed { harness, key } => {
                write!(
                    f,
                    "전용 제공사 경로가 {harness:?} 에 허용되지 않은 env 를 넣으려 했다: {key}"
                )
            }
            Self::LaneTestHomeUnknown { harness } => {
                write!(
                    f,
                    "{harness:?} lane 턴의 홈 표지 이름을 모른다 — 사람 홈 설정이 실린다"
                )
            }
            Self::OpencodeHomeMissing => {
                write!(
                    f,
                    "opencode_home_missing — opencode·kilo 격리 홈이 없어 턴을 띄우지 않는다(사람 XDG 로 돌지 않게)"
                )
            }
            Self::CodexHomeMissing => {
                write!(
                    f,
                    "codex_home_missing — codex 격리 홈이 없어 턴을 띄우지 않는다(사람 홈으로 돌지 않게)"
                )
            }
        }
    }
}

impl std::error::Error for ChildEnvError {}

fn set(env: &mut BTreeMap<String, String>, k: &str, v: &Path) {
    env.insert(k.to_owned(), v.to_string_lossy().into_owned());
}

/// 정본 `childEnv`. `parent` 는 러너 env 전체, `home` 은 러너의 홈(PATH 뒤 자리를 지을 때만 쓴다).
pub fn child_env(
    input: &ChildEnvInput<'_>,
    parent: &BTreeMap<String, String>,
    home: &Path,
) -> Result<BTreeMap<String, String>, ChildEnvError> {
    let h = input.harness;
    // codex 는 격리 홈 없이 띄우지 않는다(c1) — `CODEX_HOME` 이 없으면 codex 는 `$HOME/.codex`(사람 것)를 쓴다.
    if h == AgentHarness::Codex && input.codex_home.is_none() {
        return Err(ChildEnvError::CodexHomeMissing);
    }
    // opencode·kilo 도 격리 XDG 홈 없이 띄우지 않는다(o1) — 없으면 부모의 `XDG_*`(사람 자리)가 그대로 간다.
    if crate::adapter::uses_xdg_home(h) && input.opencode_home.is_none() {
        return Err(ChildEnvError::OpencodeHomeMissing);
    }
    let mut env = parent.clone();
    for k in HARNESS_ENV_DENYLIST {
        env.remove(k);
    }
    // 부모(러너) env 의 `CODEX_HOME` 은 어느 하네스에도 물려주지 않는다 — codex 는 아래에서 격리 홈만 얹는다.
    env.remove("CODEX_HOME");
    // 턴마다 바뀌는 이름은 옛 값을 먼저 지운다 — 아래에서 이 턴의 값만 얹는다(security 낮음: 남의 턴 값 상속).
    for k in [
        RUNNER_TURN_CAUSE_ENV,
        RUNNER_TURN_ID_ENV,
        RUNNER_GATE_FILE_ENV,
        CODEX_HOOK_SPEC_ENV,
        crate::grok_home::GROK_HOOK_SPEC_ENV,
        RUNNER_TURN_KEY_SHELL_ENV,
        RUNNER_TURN_KEY_BRIDGE_ENV,
    ] {
        env.remove(k);
    }
    if let Some(lane) = input.provider_env {
        env.retain(|k, _| lane_env_allowed(k));
        let allowed = provider_lane_keys(h).unwrap_or(&[]);
        for (k, v) in lane
            .iter()
            .filter(|(k, _)| *k != LANE_LOCAL_ENV && *k != LANE_SHELL_ENV_FILE)
        {
            // 커스텀 키 줄의 모델·추가 env 는 이름이 자유다(공용 규칙 `harkroom_proto::exec_key_env`) — claude-code 만 싣는다.
            let custom = h == AgentHarness::ClaudeCode
                && harkroom_proto::exec_key_env::env_name_ok(k)
                && harkroom_proto::exec_key_env::env_value_ok(v);
            if !allowed.contains(&k.as_str()) && !custom {
                return Err(ChildEnvError::LaneKeyNotAllowed {
                    harness: h,
                    key: k.clone(),
                });
            }
            env.insert(k.clone(), v.clone());
        }
        for k in provider_lane_argv_only_keys(h) {
            env.remove(*k);
        }
        for (k, v) in provider_lane_fixed_env(h) {
            // 키 줄의 추가 env 에 같은 이름이 있으면 그 값을 따른다(부모 env 의 값은 따르지 않는다).
            if !lane.contains_key(*k) {
                env.insert((*k).to_owned(), (*v).to_owned());
            }
        }
        if lane.contains_key(LANE_LOCAL_ENV) {
            add_local_no_proxy(&mut env);
        }
    }
    // 커스텀 키 줄의 추가 env 에 같은 이름이 있으면 그 값을 따른다 — 사용자가 적은 값을 조용히 덮지 않는다.
    for (k, v) in harness_fixed_env(h) {
        if !input.provider_env.is_some_and(|lane| lane.contains_key(*k)) {
            env.insert((*k).to_owned(), (*v).to_owned());
        }
    }
    if let Some(p) = input.codex_home {
        set(&mut env, "CODEX_HOME", p);
    }
    if let Some(oh) = input.opencode_home {
        let d = opencode_dirs(oh);
        set(&mut env, "XDG_CONFIG_HOME", &d.xdg_config_home);
        set(&mut env, "XDG_DATA_HOME", &d.xdg_data_home);
        set(&mut env, "XDG_STATE_HOME", &d.xdg_state_home);
        if input.provider_env.is_some() {
            let name =
                lane_test_home_env(h).ok_or(ChildEnvError::LaneTestHomeUnknown { harness: h })?;
            set(&mut env, name, &opencode_lane_home(oh));
        }
    }
    if let Some(p) = input.gh_config_dir {
        set(&mut env, GH_CONFIG_DIR_ENV, p);
    }
    if let Some(p) = input.pi_home {
        set(&mut env, "PI_CODING_AGENT_DIR", p);
        env.remove("PI_CODING_AGENT_SESSION_DIR");
    }
    if let Some(oh) = input.omp_home {
        let d = omp_dirs(oh);
        set(&mut env, "HOME", &d.home);
        set(
            &mut env,
            "PI_CODING_AGENT_DIR",
            input.omp_agent_dir.unwrap_or(&d.agent_dir),
        );
        env.remove("PI_CODING_AGENT_SESSION_DIR");
        env.remove("OMP_PROFILE");
    }
    // null 이면 키 자체를 넣지 않는다 — 빈 문자열은 claude 가 경로로 읽는다.
    if let Some(p) = input.claude_config_dir {
        set(&mut env, "CLAUDE_CONFIG_DIR", p);
    }
    // 원인·턴 id 는 없으면 빈 값으로 덮는다 — 브릿지는 빈 값을 "없음"으로 읽는다.
    env.insert(
        RUNNER_TURN_CAUSE_ENV.into(),
        input.cause_message_id.unwrap_or("").into(),
    );
    env.insert(
        RUNNER_TURN_ID_ENV.into(),
        input.turn_id.unwrap_or("").into(),
    );
    if let Some(p) = input.gate_file {
        set(&mut env, RUNNER_GATE_FILE_ENV, p);
    }
    if let Some(p) = input.mcp_ready_file {
        set(&mut env, RUNNER_MCP_READY_FILE_ENV, p);
    }
    if let Some(spec) = input.codex_hook_spec {
        env.insert(CODEX_HOOK_SPEC_ENV.into(), spec.into());
    }
    if let Some(spec) = input.grok_hook_spec {
        env.insert(crate::grok_home::GROK_HOOK_SPEC_ENV.into(), spec.into());
    }
    // 채널·스레드는 늘 덮는다(없으면 빈 값) — 부모 env 에 남은 옛 값이 다른 턴의 카드 자리로 흐르지 않게.
    env.insert(
        RUNNER_TURN_CHANNEL_ENV.into(),
        input.turn_channel.unwrap_or("").into(),
    );
    env.insert(
        RUNNER_TURN_THREAD_ENV.into(),
        input.turn_thread.unwrap_or("").into(),
    );
    if let Some(keys) = input.turn_keys {
        env.remove(RUNNER_LINK_SECRET_ENV);
        env.insert(RUNNER_TURN_KEY_SHELL_ENV.into(), keys.shell.clone());
        match turn_key_delivery_of(h) {
            Some(TurnKeyDelivery::EnvVars) => {
                env.insert(RUNNER_TURN_KEY_BRIDGE_ENV.into(), keys.bridge.clone());
            }
            Some(TurnKeyDelivery::TurnConfigEnv) => {
                if let Some(p) = input.opencode_turn_config {
                    // env 이름은 하네스마다(`OPENCODE_CONFIG`·`KILO_CONFIG`, 정본 `LANE_TURN_FILE_ENV`).
                    let name = crate::provider_lane::lane_turn_file_env_name(h)
                        .unwrap_or("OPENCODE_CONFIG");
                    set(&mut env, name, p);
                }
            }
            _ => {}
        }
    }
    // 턴 셸의 git 자격 — 셸 열쇠가 있어야 도우미가 오퍼레이터에 묻는다. lane 턴은 사람 자격과 떼어 둔 턴이라 얹지 않는다.
    if let Some(bin) = input.git_credential_bin.filter(|b| !b.is_empty())
        && input.turn_keys.is_some()
        && input.provider_env.is_none()
        && input.git_dir.is_none()
    {
        add_git_credential_env(&mut env, bin);
    }
    if let Some(p) = input.grok_home {
        for k in crate::grok_home::DROPPED_ENV {
            env.remove(k);
        }
        set(&mut env, "GROK_HOME", p);
        for k in GROK_BRIDGE_ENV {
            env.entry(k.into()).or_default();
        }
    }
    let mut path = harness_path(h, env.get("PATH").map(String::as_str), home);
    if let Some(d) = input.git_dir {
        drop_git_credential_env(&mut env);
        path = if path.is_empty() {
            d.to_owned()
        } else {
            format!("{d}{PATH_LIST_SEP}{path}")
        };
    }
    if !path.is_empty() {
        env.insert("PATH".into(), path);
    }
    Ok(env)
}

/// 얹은 git 설정의 첫 번호(`GIT_CONFIG_KEY_<n>`)를 적어 두는 이름 — 오퍼레이터의 `git-credential` 명령이 사람의 원래
/// 도우미에 되물을 때 이 번호부터 [`GIT_CREDENTIAL_ENTRIES`] 줄을 걷는다(`harkroom-operator` `git_credential_cli` 와 같은 이름).
pub const GIT_CREDENTIAL_AT_ENV: &str = "HARKROOM_GIT_CREDENTIAL_AT";
/// 얹는 줄 수.
pub const GIT_CREDENTIAL_ENTRIES: usize = 3;
const GIT_CREDENTIAL_SECTION: &str = "credential.https://github.com";

/// 셸의 작은따옴표 낱말 하나로.
pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn count_of(env: &BTreeMap<String, String>) -> usize {
    env.get("GIT_CONFIG_COUNT")
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0)
}

/// 부모 env 에 남은 우리 세 줄([`add_git_credential_env`])을 걷는다.
fn drop_git_credential_env(env: &mut BTreeMap<String, String>) {
    if let Some(at) = env
        .remove(GIT_CREDENTIAL_AT_ENV)
        .and_then(|a| a.parse::<usize>().ok())
        && count_of(env) == at + GIT_CREDENTIAL_ENTRIES
    {
        for i in at..at + GIT_CREDENTIAL_ENTRIES {
            env.remove(&format!("GIT_CONFIG_KEY_{i}"));
            env.remove(&format!("GIT_CONFIG_VALUE_{i}"));
        }
        env.insert("GIT_CONFIG_COUNT".into(), at.to_string());
    }
}

/// 턴 env 에 git 설정 세 줄을 얹는다(`GIT_CONFIG_COUNT`·`GIT_CONFIG_KEY_<n>`·`GIT_CONFIG_VALUE_<n>` — 파일을 고치지 않는다).
///
/// `https://github.com` 에만 건다: ① 앞서 쌓인 도우미를 비우고(빈 값) ② 오퍼레이터의 `git-credential` 하나를 넣고
/// ③ 저장소 경로를 도우미에 넘기게 한다(`useHttpPath` — 어느 저장소인지 알아야 줄을 고른다).
/// env 설정은 사람의 설정 파일들보다 **뒤에** 읽히므로 ①이 사람의 도우미(기기의 활성 gh 계정 토큰을 주는 것)를 이 호스트에서만
/// 비운다. 줄이 없는 저장소는 그 명령이 이 세 줄을 걷고 사람의 원래 도우미에 되묻는다. 다른 호스트는 건드리지 않는다.
///
/// 이미 있던 `GIT_CONFIG_COUNT` 줄들은 그대로 두고 그 뒤에 잇는다. 부모 env 에 우리가 얹은 줄이 이미 있으면(턴 안에서 뜬
/// 러너) 그 줄을 먼저 걷는다 — 줄이 겹쳐 쌓이지 않는다.
pub fn add_git_credential_env(env: &mut BTreeMap<String, String>, operator_bin: &str) {
    drop_git_credential_env(env);
    let at = count_of(env);
    let entries: [(String, String); GIT_CREDENTIAL_ENTRIES] = [
        (format!("{GIT_CREDENTIAL_SECTION}.helper"), String::new()),
        (
            format!("{GIT_CREDENTIAL_SECTION}.helper"),
            format!("!{} git-credential", sh_quote(operator_bin)),
        ),
        (
            format!("{GIT_CREDENTIAL_SECTION}.useHttpPath"),
            "true".into(),
        ),
    ];
    for (i, (k, v)) in entries.into_iter().enumerate() {
        env.insert(format!("GIT_CONFIG_KEY_{}", at + i), k);
        env.insert(format!("GIT_CONFIG_VALUE_{}", at + i), v);
    }
    env.insert(
        "GIT_CONFIG_COUNT".into(),
        (at + GIT_CREDENTIAL_ENTRIES).to_string(),
    );
    env.insert(GIT_CREDENTIAL_AT_ENV.into(), at.to_string());
}

#[cfg(test)]
#[path = "turn_env/tests.rs"]
mod tests;
