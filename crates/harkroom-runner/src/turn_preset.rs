//! 하네스 프리셋 표(`packages/agent/src/turn.ts` 의 `HarnessPreset`·`*_PRESET`) — s8 B3d-2a.
//!
//! TS 와 같이 `buildTurnCommand` 는 하네스 이름을 보지 않고 표만 부른다. 이 파일은 **조각**만 낸다 —
//! 조립(순서·세션 검사)은 B3d-2b `turn_command` 몫이다.
//!
//! 진행: claude·codex·opencode/kilo·pi·omp 조각(codex lane 덮어쓰기·추가 MCP 조각은 B3d-4). 세션 판정·hook 붙음 판정·계약 검사·chrome 헬퍼는 표 아래 「판정 헬퍼」 절.

use std::path::{Path, PathBuf};

use crate::adapter::{AgentHarness, MentionPermission};
use crate::turn_rules::{
    self, BOXED_DENY_TOOLS, GRANT_DELEGATE_TOOL, LANE_BASE_ALLOW, LANE_DENY, MENTION_DENY_TOOLS,
    MERGE_DENY_RULES, PERMISSION_REQUEST_TOOL, POST_TOOLS, READONLY_RULES,
    SETTINGS_SELF_EDIT_DENY_RULES, TurnRulesError,
};

/// TS `TurnMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnMode {
    Mention,
    Interactive,
}

/// 프리셋 조각 거절. 경로·본문 값은 싣지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnPresetError {
    /// claude 는 지시문을 파일로만 받는다(#92) — 파일 경로 없이 지시문이 왔다.
    SystemPromptNeedsFile,
    Rules(TurnRulesError),
}

impl std::fmt::Display for TurnPresetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SystemPromptNeedsFile => f.write_str(
                "claude 는 지시문을 파일로만 받는다 — systemPromptFile 이 비어 있다(argv 는 ps 로 샌다)",
            ),
            Self::Rules(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TurnPresetError {}

impl From<TurnRulesError> for TurnPresetError {
    fn from(e: TurnRulesError) -> Self {
        Self::Rules(e)
    }
}

/// TS `permissionRules` 의 인자 묶음.
#[derive(Debug, Clone, Default)]
pub struct RuleArgs<'a> {
    pub operator_bin: &'a str,
    pub merge_repos: &'a [String],
    pub api_connectors: &'a [String],
    pub api_delegatable: &'a [String],
    pub tool_allows: &'a [String],
    pub claude_config_dir: Option<&'a str>,
    pub command_hook: bool,
    pub provider_lane: bool,
    pub lane_judge: turn_rules::LaneJudge,
    pub boxed: bool,
    pub post_tool_since_seq: Option<i64>,
}

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

/// claude 프리셋(TS `CLAUDE_PRESET`).
pub mod claude {
    use super::*;

    pub const COMMAND: &str = "claude";
    pub const ALLOWS_NULL_SESSION_ON_FIRST_TURN: bool = false;

    /// 첫 턴은 `--session-id`, 이후는 `-r`. mode 는 보지 않는다(멘션도 TUI).
    pub fn session(session_id: &str, is_first_turn: bool) -> Vec<String> {
        if is_first_turn {
            v(&["--session-id", session_id])
        } else {
            v(&["-r", session_id])
        }
    }

    /// 멘션 턴 권한 플래그. API 키 연결(lane) auto 는 `dontAsk`(classifier 안내 화면·gateway 거절 회피).
    pub fn permission(p: MentionPermission, provider_lane: bool) -> Vec<String> {
        match p {
            MentionPermission::Auto if provider_lane => v(&["--permission-mode", "dontAsk"]),
            MentionPermission::Auto => v(&["--permission-mode", "auto"]),
            MentionPermission::Readonly => v(&["--permission-mode", "dontAsk"]),
        }
    }

    /// `--strict-mcp-config` 는 늘 — 운영자 전역 MCP 상속을 막는다.
    pub fn mcp(mcp_config_path: &str) -> Vec<String> {
        v(&["--mcp-config", mcp_config_path, "--strict-mcp-config"])
    }

    pub fn model(model: Option<&str>) -> Vec<String> {
        model.map(|m| v(&["--model", m])).unwrap_or_default()
    }

    pub fn effort(effort: Option<&str>) -> Vec<String> {
        effort.map(|e| v(&["--effort", e])).unwrap_or_default()
    }

    /// 지시문은 파일로만. 대화 본문은 argv 에 싣지 않는다(stdin 파일, #117).
    pub fn prompt(
        system_prompt: &str,
        system_prompt_file: Option<&str>,
    ) -> Result<Vec<String>, TurnPresetError> {
        match system_prompt_file {
            Some(f) => Ok(v(&["--append-system-prompt-file", f])),
            None if !system_prompt.is_empty() => Err(TurnPresetError::SystemPromptNeedsFile),
            None => Ok(Vec::new()),
        }
    }

    /// 모든 턴은 계정과 작업 폴더의 설정만 읽는다. 허락과 hook 은 [`permission_rules`] 가 `--settings` 로 따로 주므로 그대로 산다.
    /// 백그라운드 회차와 리뷰 포크도 멘션 턴의 argv 에서 만들어져 같다. 사람이 여는 터미널도 같다.
    pub fn always_args() -> Vec<String> {
        v(&["--setting-sources", "user,project"])
    }

    /// 꺼짐도 플래그로 말한다(계정 기억으로 스스로 켜지는 것을 막는다).
    pub fn chrome(enabled: bool) -> Vec<String> {
        v(&[if enabled { "--chrome" } else { "--no-chrome" }])
    }

    /// TS `CLAUDE_PRESET.permissionRules`.
    pub fn permission_rules(
        mode: TurnMode,
        mention_permission: MentionPermission,
        a: &RuleArgs<'_>,
    ) -> Result<Vec<String>, TurnPresetError> {
        if mode == TurnMode::Mention && mention_permission == MentionPermission::Readonly {
            return Ok(READONLY_RULES.clone());
        }
        if mode != TurnMode::Mention || mention_permission != MentionPermission::Auto {
            return Ok(if a.boxed {
                [&["--disallowedTools"], BOXED_DENY_TOOLS]
                    .concat()
                    .into_iter()
                    .map(String::from)
                    .collect()
            } else {
                Vec::new()
            });
        }
        let bin = a.operator_bin;
        // push 래퍼(`harkroom-operator push <repo> <branch>`) — 명령에 경로가 없어 규칙 하나로 끝난다. 범위·막음은 래퍼가 쥔다.
        let mut allow = operator_allows(a);
        if !a.api_delegatable.is_empty() {
            allow.push(GRANT_DELEGATE_TOOL.into());
        }
        allow.push(PERMISSION_REQUEST_TOOL.into());
        allow.extend(POST_TOOLS.iter().map(|s| s.to_string()));
        allow.extend(turn_rules::safe_tool_allows(a.tool_allows));
        if a.provider_lane {
            allow.extend(LANE_BASE_ALLOW.iter().map(|s| s.to_string()));
        }

        let mut out = vec!["--disallowedTools".to_string()];
        out.extend(MERGE_DENY_RULES.iter().map(|s| s.to_string()));
        out.extend(SETTINGS_SELF_EDIT_DENY_RULES.iter().map(|s| s.to_string()));
        out.extend(turn_rules::config_settings_deny_rules(a.claude_config_dir));
        out.extend(MENTION_DENY_TOOLS.iter().map(|s| s.to_string()));
        if a.boxed {
            out.extend(BOXED_DENY_TOOLS.iter().map(|s| s.to_string()));
        }
        if a.provider_lane {
            out.extend(LANE_DENY.iter().map(|s| s.to_string()));
        }
        if a.lane_judge != turn_rules::LaneJudge::Off {
            turn_rules::close_judged_tools(&mut out);
        }
        // allow 는 머지 래퍼가 늘 있어 비지 않는다.
        out.push("--allowedTools".into());
        out.extend(allow.iter().cloned());

        let pre = if a.provider_lane {
            Some(turn_rules::lane_hook_settings(bin, &allow)?)
        } else {
            let approved = turn_rules::safe_tool_allows(a.tool_allows);
            match turn_rules::secret_hook_settings(bin, &approved, a.command_hook)? {
                None if a.command_hook => Some(turn_rules::command_hook_settings(bin)?),
                hook => hook,
            }
        };
        // API 키 턴은 승인된 도구만 쓰므로 살피지 않는다.
        let pre = if a.provider_lane {
            pre
        } else {
            Some(turn_rules::with_look_hook(
                pre.as_deref(),
                bin,
                turn_rules::LookHook::Record,
            )?)
        };
        out.extend(turn_rules::settings_args(
            pre.as_deref(),
            bin,
            a.post_tool_since_seq,
            !a.provider_lane,
        )?);
        Ok(out)
    }
}

/// 승인 없이 여는 오퍼레이터 명령 — 범위와 막음은 그 명령이 쥔다.
fn operator_allows(a: &RuleArgs<'_>) -> Vec<String> {
    let bin = a.operator_bin;
    let mut allow = vec![
        format!("Bash({bin} merge:*)"),
        format!("Bash({bin} push:*)"),
    ];
    if !a.api_connectors.is_empty() {
        allow.push(format!("Bash({bin} api:*)"));
    }
    allow
}

/// API 키 턴의 셸 승인 규칙 전부 — 판정을 오퍼레이터에 맡기는 하네스(grok)가 쓴다.
pub fn lane_shell_allows(a: &RuleArgs<'_>) -> Vec<String> {
    let mut allow = operator_allows(a);
    allow.extend(
        turn_rules::safe_tool_allows(a.tool_allows)
            .into_iter()
            .filter(|r| r.starts_with("Bash(")),
    );
    allow
}

/// 에이전트별 codex 샌드박스 설정(에이전트 정의 `codexSandbox`: `{ networkAccess, writableRoots }`). 칸이 없거나 모양이 틀리면
/// 기본(네트워크 끔·추가 쓰기 폴더 없음) — 지금 동작 그대로다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexSandbox {
    /// `sandbox_workspace_write.network_access` — 켜면 그 턴의 모든 명령이 외부로 나갈 수 있다.
    pub network_access: bool,
    /// `sandbox_workspace_write.writable_roots` — 작업 폴더 밖에 더 쓸 수 있는 폴더(절대 경로만).
    pub writable_roots: Vec<String>,
}

/// 쓰기 폴더 목록 상한 — 정의가 커도 argv 가 끝없이 늘지 않게.
pub const CODEX_WRITABLE_ROOTS_MAX: usize = 16;
/// 쓰기 폴더 한 줄 상한(바이트).
pub const CODEX_WRITABLE_ROOT_LEN_MAX: usize = 1024;

impl CodexSandbox {
    /// 에이전트 정의에서 읽는다. 쓰기 폴더는 절대 경로(`/` 시작)이고 `..` 조각·제어 문자가 없는 것만 받고, 같은 경로는 한 번만,
    /// 앞에서부터 [`CODEX_WRITABLE_ROOTS_MAX`] 개까지다. `/` 하나(디스크 전체)는 받지 않는다. 틀린 줄은 버린다(argv 로 가지 않는다).
    pub fn from_def(def: &serde_json::Value) -> Self {
        let Some(c) = def.get("codexSandbox").filter(|c| c.is_object()) else {
            return Self::default();
        };
        let network_access = c
            .get("networkAccess")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let mut writable_roots: Vec<String> = Vec::new();
        for r in c
            .get("writableRoots")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
        {
            if writable_roots.len() >= CODEX_WRITABLE_ROOTS_MAX {
                break;
            }
            if safe_writable_root(r) && !writable_roots.iter().any(|x| x == r) {
                writable_roots.push(r.to_string());
            }
        }
        Self {
            network_access,
            writable_roots,
        }
    }
}

/// 쓰기 폴더 한 줄의 모양 검사 — 절대 경로, 길이 상한, 제어 문자 없음, 루트(`/`) 아님, 조각마다 비어 있지 않고 `.`·`..` 아님
/// (끝의 `/` 하나만 허용). 서버 검사(`agent_codex_sandbox`)와 같은 규칙이다.
pub fn safe_writable_root(r: &str) -> bool {
    let Some(body) = r.strip_prefix('/') else {
        return false;
    };
    let body = body.strip_suffix('/').unwrap_or(body);
    !body.is_empty()
        && r.len() <= CODEX_WRITABLE_ROOT_LEN_MAX
        && !r.chars().any(char::is_control)
        && body
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// 쓰기 폴더를 실행 기기의 실제 경로로 확인하는 관문 — 모양 검사([`safe_writable_root`]) 뒤 러너가 마지막으로 본다.
/// `home` 은 사람 홈, `data_dirs` 는 러너·오퍼레이터가 에이전트 데이터(격리 codex 홈·계정 로그인·다른 에이전트 상태)를 두는 폴더들이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WritableRootGuard {
    pub home: PathBuf,
    pub data_dirs: Vec<PathBuf>,
}

/// 쓰기 폴더를 버린 까닭 — 로그에는 이것만 남긴다(경로 값은 남기지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritableRootRejection {
    /// 실제 경로로 풀리지 않음(없는 폴더·권한 없음).
    Unresolved,
    /// 풀어 보니 루트(`/`).
    Root,
    /// 사람 홈과 같거나 그 조상.
    HomeOrAncestor,
    /// 에이전트 데이터 폴더와 같거나 그 안·조상.
    AgentData,
    /// 홈을 알 수 없어 판단 못 함(닫는 쪽).
    NoHome,
}

impl WritableRootRejection {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Unresolved => "실제 경로로 풀리지 않음",
            Self::Root => "루트",
            Self::HomeOrAncestor => "홈과 같거나 홈의 조상",
            Self::AgentData => "에이전트 데이터 폴더와 겹침",
            Self::NoHome => "홈을 알 수 없음",
        }
    }
}

/// 있는 가장 긴 앞부분을 실제 경로로 풀고 나머지를 붙인다 — 아직 없는 데이터 폴더도 비교할 수 있게.
fn real_or_lexical(p: &Path) -> PathBuf {
    if let Ok(r) = std::fs::canonicalize(p) {
        return r;
    }
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cur = p;
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            rest.push(name);
        }
        if let Ok(mut r) = std::fs::canonicalize(parent) {
            for n in rest.iter().rev() {
                r.push(n);
            }
            return r;
        }
        cur = parent;
    }
    p.to_path_buf()
}

impl WritableRootGuard {
    /// 한 줄을 실제 경로로 풀어 확인한다. 받으면 풀린 경로(링크를 따라간 뒤)를 돌려준다.
    pub fn check(&self, root: &str) -> Result<PathBuf, WritableRootRejection> {
        let real = std::fs::canonicalize(root).map_err(|_| WritableRootRejection::Unresolved)?;
        if real.parent().is_none() {
            return Err(WritableRootRejection::Root);
        }
        if self.home.as_os_str().is_empty() {
            return Err(WritableRootRejection::NoHome);
        }
        let home = real_or_lexical(&self.home);
        if home.starts_with(&real) {
            return Err(WritableRootRejection::HomeOrAncestor);
        }
        for d in &self.data_dirs {
            if d.as_os_str().is_empty() {
                continue;
            }
            let d = real_or_lexical(d);
            if d.starts_with(&real) || real.starts_with(&d) {
                return Err(WritableRootRejection::AgentData);
            }
        }
        Ok(real)
    }
}

impl CodexSandbox {
    /// 쓰기 폴더를 관문에 통과시킨 사본 — 버린 줄은 `log` 에 까닭만 남기고, 받은 줄은 실제 경로로 바꾼다(겹치면 하나만).
    pub fn confined(&self, guard: &WritableRootGuard, log: &dyn Fn(&str)) -> Self {
        let mut writable_roots: Vec<String> = Vec::new();
        for (i, r) in self.writable_roots.iter().enumerate() {
            match guard.check(r) {
                Ok(real) => {
                    let s = real.to_string_lossy().into_owned();
                    if safe_writable_root(&s) && !writable_roots.contains(&s) {
                        writable_roots.push(s);
                    }
                }
                Err(why) => log(&format!(
                    "[codexSandbox] 쓰기 폴더 {}번째 줄을 버렸다: {}",
                    i + 1,
                    why.reason()
                )),
            }
        }
        Self {
            network_access: self.network_access,
            writable_roots,
        }
    }
}

/// codex 프리셋(TS `CODEX_PRESET`). 세션·항상 붙는 플래그는 **실행 방식**(exec/tui)으로 갈린다 — 모드가 아니다.
pub mod codex {
    use super::*;
    use crate::adapter::{AgentHarness, ExecutionModel, Mode, execution_model_for};
    use crate::config::RUNNER_LINK_ENV_KEYS;
    use crate::turn_env::{RUNNER_TURN_CAUSE_ENV, RUNNER_TURN_ID_ENV, RUNNER_TURN_KEY_BRIDGE_ENV};
    use crate::turn_files::CODEX_MCP_SHELL_EXCLUDE;

    pub const COMMAND: &str = "codex";
    pub const ALLOWS_NULL_SESSION_ON_FIRST_TURN: bool = true;
    /// TS `MCP_BRIDGE_ARGS`.
    pub const MCP_BRIDGE_ARGS: [&str; 1] = ["mcp-bridge"];

    fn exec_model(mode: TurnMode) -> ExecutionModel {
        let m = match mode {
            TurnMode::Mention => Mode::Mention,
            TurnMode::Interactive => Mode::Interactive,
        };
        // codex 는 어댑터 표에 늘 있다 — 없으면 표가 깨진 것이라 exec(옛 답)로 둔다.
        execution_model_for(AgentHarness::Codex, m).unwrap_or(ExecutionModel::Exec)
    }

    /// tui: 첫 턴 맨 `codex`, 이후 `resume <id>`. exec: 첫 턴 `exec`(id 는 rollout 에서 나중에), 이후 `exec resume <id>`.
    pub fn session(session_id: Option<&str>, mode: TurnMode) -> Vec<String> {
        match (exec_model(mode), session_id) {
            (ExecutionModel::Tui, None) => Vec::new(),
            (ExecutionModel::Tui, Some(id)) => v(&["resume", id]),
            (ExecutionModel::Exec, None) => v(&["exec"]),
            (ExecutionModel::Exec, Some(id)) => v(&["exec", "resume", id]),
        }
    }

    /// 멘션 턴의 승인 정책 — 늘 `never`. 멘션 턴은 사람이 터미널을 보지 않으므로 codex 가 샌드박스 밖 실행 승인
    /// (`require_escalated`)을 물으면 아무도 답하지 않아 턴이 끝없이 선다(2026-12-10 실측: 두 턴이 승인 대기로 멈춤).
    /// `never` 면 막힌 명령은 곧바로 실패 결과로 모델에 돌아가고, 모델은 `permission.request` 카드나 `message.fail` 로 사람에게 넘긴다.
    pub const MENTION_APPROVAL_POLICY: &str = "approval_policy=\"never\"";
    /// 승인 요청 hook(`PermissionRequest`) 신뢰를 확인한 auto 턴의 정책 — codex 가 샌드박스에 막힌 명령의 승인을 묻고, 그 물음은
    /// hook 이 harkroom 「이번 한 번」 카드로 넘긴다(사람이 터미널을 안 봐도 카드로 닿는다). hook 은 어떤 실패에도 deny 를 낸다.
    pub const HOOKED_APPROVAL_POLICY: &str = "approval_policy=\"on-request\"";

    /// `-s` 가 아니라 `-c sandbox_mode=` — `-s` 는 `exec resume` 에서 파싱 오류(codex-cli 0.148 실측).
    /// `approval_hook` 은 auto 턴에서만 본다(읽기 전용 턴은 늘 never).
    pub fn permission(p: MentionPermission, approval_hook: bool) -> Vec<String> {
        let mut out = match p {
            MentionPermission::Auto => v(&[
                "-c",
                "sandbox_mode=\"workspace-write\"",
                "-c",
                "mcp_servers.harkroom.default_tools_approval_mode=\"approve\"",
            ]),
            MentionPermission::Readonly => v(&["-c", "sandbox_mode=\"read-only\""]),
        };
        let policy = if approval_hook && p == MentionPermission::Auto {
            HOOKED_APPROVAL_POLICY
        } else {
            MENTION_APPROVAL_POLICY
        };
        out.extend(v(&["-c", policy]));
        out
    }

    fn json<T: serde::Serialize + ?Sized>(x: &T) -> String {
        serde_json::to_string(x).expect("문자열·문자열 배열 직렬화는 실패하지 않는다")
    }

    /// 에이전트별 codex 샌드박스 열 칸(s134 시안 「열 칸」 중 네트워크 허용·추가 쓰기 폴더) — `sandbox_mode="workspace-write"` 뒤에
    /// 붙는다. **auto 턴에서만** 본다: 읽기 전용 턴은 덮어쓰기를 무시하고 read-only 그대로다(s134 결정 6 추천). 기본(끔·빈 목록)이면
    /// 아무것도 붙이지 않아 argv 가 지금과 같다.
    /// codex-cli 0.154 실측: 같은 `-c` 키를 두 번 주면 **뒤 값이 이긴다**(배열은 합치지 않고 통째로 바뀐다). 그래서 이 조각은
    /// 프리셋 고정값 뒤에 와도 되고, 앞으로 사람이 더한 인자가 이 키를 다시 주면 그것이 이긴다 — 잠금은 그때 러너가 다시 검사한다.
    pub fn sandbox_args(p: MentionPermission, sandbox: &CodexSandbox) -> Vec<String> {
        if p != MentionPermission::Auto {
            return Vec::new();
        }
        let mut out = Vec::new();
        if sandbox.network_access {
            out.extend(v(&["-c", "sandbox_workspace_write.network_access=true"]));
        }
        if !sandbox.writable_roots.is_empty() {
            out.push("-c".into());
            // TOML 문자열 배열 — JSON 문자열과 이스케이프가 같다(`effort` 와 같은 까닭).
            out.push(format!(
                "sandbox_workspace_write.writable_roots={}",
                json(&sandbox.writable_roots)
            ));
        }
        out
    }

    /// harkroom 브릿지는 늘, avcs 는 `avcs` 가 참일 때만(오퍼레이터가 이 기기에서 avcs 를 뺐으면 거짓). `transport` 를 반드시 적는다(빠지면 MCP 설정 전체가 로드 실패, 0.154 실측).
    /// `env` 가 아니라 `env_vars`(이름만 — 값은 argv 에 안 오른다). `extra` 는 `codexMcpFlags` 결과(B3d-4)를 그대로 잇는다.
    /// `mcp_secrets`: 추가 MCP 의 비밀 값(bearer·헤더)이 자식 env 에 실린다 — 셸에서 `HARKROOM_MCP_*` 를 거른다.
    /// `moved_env`: 추가 stdio MCP 에서 자식 env 로 옮긴 이름 — 셸 `exclude` 에 이름 그대로 더한다(security #1945 낮음 2 조건 ③).
    pub fn mcp(
        operator_bin: &str,
        avcs: bool,
        turn_keys: bool,
        mcp_secrets: bool,
        moved_env: &[String],
        extra: &[String],
    ) -> Vec<String> {
        let mut env_vars: Vec<&str> = RUNNER_LINK_ENV_KEYS.to_vec();
        env_vars.push(RUNNER_TURN_CAUSE_ENV);
        env_vars.push(RUNNER_TURN_ID_ENV);
        if turn_keys {
            env_vars.push(RUNNER_TURN_KEY_BRIDGE_ENV);
        }
        let mut out = if avcs {
            v(&[
                "-c",
                "mcp_servers.avcs.transport=\"stdio\"",
                "-c",
                "mcp_servers.avcs.command=\"avcs\"",
                "-c",
                "mcp_servers.avcs.args=[\"mcp\"]",
            ])
        } else {
            Vec::new()
        };
        out.extend(v(&["-c", "mcp_servers.harkroom.transport=\"stdio\""]));
        out.push("-c".into());
        out.push(format!(
            "mcp_servers.harkroom.command={}",
            json(operator_bin)
        ));
        out.push("-c".into());
        out.push(format!(
            "mcp_servers.harkroom.args={}",
            json(&MCP_BRIDGE_ARGS)
        ));
        out.push("-c".into());
        out.push(format!("mcp_servers.harkroom.env_vars={}", json(&env_vars)));
        if turn_keys || mcp_secrets {
            // 다리 열쇠·추가 MCP 비밀은 브릿지·MCP 서버에만 — 셸에는 거른다. 스냅숏·로그인 셸·코드 모드·tty 실행은 이 거르기를 지나므로 끈다.
            let mut exclude: Vec<&str> = Vec::new();
            if turn_keys {
                exclude.push(RUNNER_TURN_KEY_BRIDGE_ENV);
            }
            if mcp_secrets {
                exclude.push(CODEX_MCP_SHELL_EXCLUDE);
                exclude.extend(moved_env.iter().map(String::as_str));
            }
            out.push("-c".into());
            out.push(format!(
                "shell_environment_policy.exclude={}",
                json(&exclude)
            ));
            out.extend(v(&[
                "-c",
                "features.shell_snapshot=false",
                "-c",
                "allow_login_shell=false",
                "-c",
                "features.code_mode=false",
                "-c",
                "features.unified_exec_tty=false",
            ]));
        }
        out.extend(extra.iter().cloned());
        out
    }

    pub fn model(model: Option<&str>) -> Vec<String> {
        model.map(|m| v(&["--model", m])).unwrap_or_default()
    }

    /// TOML 문자열로 인용한다(security #968 ③) — JSON 문자열과 이스케이프가 같다.
    pub fn effort(effort: Option<&str>) -> Vec<String> {
        effort
            .map(|e| vec!["-c".into(), format!("model_reasoning_effort={}", json(e))])
            .unwrap_or_default()
    }

    /// 시작 때 업데이트 검사 끄기 — 모든 codex 턴. 켜 두면 홈의 `version.json` 에 새 판이 적힌 다음 기동에 TUI 가
    /// 「Update available」 선택 화면(기본값 `Update now`)을 띄우고, 러너가 프롬프트를 붙여넣고 친 Enter 가 그 기본값을 눌러
    /// `npm install -g @openai/codex` 를 돌린 뒤 「Please restart Codex」로 exit 0 한다(11-16 0.158→0.169, 무발화 턴).
    /// 판 갈아치우기는 사람이 한다. 전에는 API 키 연결(lane) 턴에만 실렸다(`codex_lane_args`).
    pub const NO_UPDATE_CHECK: [&str; 2] = ["-c", "check_for_update_on_startup=false"];

    /// exec 계열에만 있는 두 플래그(`codex resume`·TUI 는 파싱 오류) + 모든 모드의 업데이트 검사 끄기.
    pub fn always_args(mode: TurnMode) -> Vec<String> {
        let mut out = match exec_model(mode) {
            ExecutionModel::Exec => v(&["--skip-git-repo-check", "--ignore-user-config"]),
            ExecutionModel::Tui => Vec::new(),
        };
        out.extend(v(&NO_UPDATE_CHECK));
        out
    }

    /// 지시문·본문 모두 stdin 파일(#117) — argv 에는 아무것도 없다.
    pub fn prompt() -> Vec<String> {
        Vec::new()
    }
}

/// opencode·kilo 프리셋(TS `OPENCODE_PRESET`·`KILO_PRESET` — kilo 는 실행 파일 이름만 다르다).
/// MCP·지시문·본문은 argv 에 없다(설정 파일·PTY 주입). `--auto` 와 읽기 전용 에이전트를 **같이 주지 않는 것**이 보안 경계다(kilo 실측).
pub mod opencode {
    use super::*;
    use crate::opencode_home::{OPENCODE_LANE_AGENT, OPENCODE_READONLY_AGENT};

    pub const OPENCODE_COMMAND: &str = "opencode";
    pub const KILO_COMMAND: &str = "kilo";
    pub const ALLOWS_NULL_SESSION_ON_FIRST_TURN: bool = true;

    pub fn session(session_id: Option<&str>) -> Vec<String> {
        session_id.map(|id| v(&["-s", id])).unwrap_or_default()
    }

    pub fn permission(p: MentionPermission) -> Vec<String> {
        match p {
            MentionPermission::Auto => v(&["--auto"]),
            MentionPermission::Readonly => v(&["--agent", OPENCODE_READONLY_AGENT]),
        }
    }

    /// API 키 연결 턴의 auto — `--auto` 없이 권한 표를 박은 lane 에이전트만. 읽기 전용 lane 은 `permission(Readonly)`.
    pub fn lane_permission_auto() -> Vec<String> {
        v(&["--agent", OPENCODE_LANE_AGENT])
    }

    /// 채널별 lane 에이전트(U3).
    pub fn lane_agent_args(agent: &str) -> Vec<String> {
        v(&["--agent", agent])
    }

    pub fn model(model: Option<&str>) -> Vec<String> {
        model.map(|m| v(&["-m", m])).unwrap_or_default()
    }

    pub fn effort(effort: Option<&str>) -> Vec<String> {
        effort.map(|e| v(&["--variant", e])).unwrap_or_default()
    }
}

/// pi·omp 공통: 지시문은 파일 경로로만(`--append-system-prompt <파일>` 은 파일 내용을 붙인다).
fn pi_family_prompt(
    system_prompt: &str,
    system_prompt_file: Option<&str>,
) -> Result<Vec<String>, TurnPresetError> {
    match system_prompt_file {
        Some(f) => Ok(v(&["--append-system-prompt", f])),
        None if !system_prompt.is_empty() => Err(TurnPresetError::SystemPromptNeedsFile),
        None => Ok(Vec::new()),
    }
}

/// pi 프리셋(TS `PI_PRESET`). 세션 인자 하나(있으면 잇고 없으면 만든다). 권한 플래그 없음 — 읽기 전용 `--tools` 는 조립 몫.
pub mod pi {
    use super::*;

    pub const COMMAND: &str = "pi";
    pub const ALLOWS_NULL_SESSION_ON_FIRST_TURN: bool = false;

    pub fn session(session_id: &str) -> Vec<String> {
        v(&["--session-id", session_id])
    }

    pub fn model(model: Option<&str>) -> Vec<String> {
        model.map(|m| v(&["--model", m])).unwrap_or_default()
    }

    pub fn effort(effort: Option<&str>) -> Vec<String> {
        effort.map(|e| v(&["--thinking", e])).unwrap_or_default()
    }

    /// 워크스페이스 `.pi/`(확장·설정)를 들이지 않는다.
    pub fn always_args() -> Vec<String> {
        v(&["--no-approve"])
    }

    /// API 키 연결 턴은 context 파일을 읽지 않는다.
    pub fn lane_args() -> Vec<String> {
        v(&["--no-context-files"])
    }

    pub fn prompt(
        system_prompt: &str,
        system_prompt_file: Option<&str>,
    ) -> Result<Vec<String>, TurnPresetError> {
        pi_family_prompt(system_prompt, system_prompt_file)
    }
}

/// omp 프리셋(TS `OMP_PRESET`, pi 포크). 첫 턴부터 `--resume`(헤더 파일을 러너가 미리 쓴다). `--add-dir`·`--config`·`--session-dir` 은 조립 몫.
pub mod omp {
    use super::*;

    pub const COMMAND: &str = "omp";
    pub const ALLOWS_NULL_SESSION_ON_FIRST_TURN: bool = false;

    pub fn session(session_id: &str) -> Vec<String> {
        v(&["--resume", session_id])
    }

    pub fn model(model: Option<&str>) -> Vec<String> {
        model.map(|m| v(&["--model", m])).unwrap_or_default()
    }

    pub fn effort(effort: Option<&str>) -> Vec<String> {
        effort.map(|e| v(&["--thinking", e])).unwrap_or_default()
    }

    pub fn always_args() -> Vec<String> {
        v(&["--no-extensions", "--no-title"])
    }

    pub fn prompt(
        system_prompt: &str,
        system_prompt_file: Option<&str>,
    ) -> Result<Vec<String>, TurnPresetError> {
        pi_family_prompt(system_prompt, system_prompt_file)
    }
}

/// grok 프리셋. 세션 id 는 러너가 정한다 — 첫 턴 `-s`, 그다음부터 `-r`(같은 id 로 `-s` 를 두 번 쓰지 않는다).
pub mod grok {
    use super::*;

    pub const COMMAND: &str = "grok";
    pub const ALLOWS_NULL_SESSION_ON_FIRST_TURN: bool = false;

    pub fn session(session_id: &str, is_first_turn: bool) -> Vec<String> {
        v(&[if is_first_turn { "-s" } else { "-r" }, session_id])
    }

    pub fn model(model: Option<&str>) -> Vec<String> {
        model.map(|m| v(&["-m", m])).unwrap_or_default()
    }

    pub fn effort(effort: Option<&str>) -> Vec<String> {
        effort.map(|e| v(&["--effort", e])).unwrap_or_default()
    }

    /// 설정 파일에도 적지만, 이어 여는 세션은 저장된 프로필을 따를 수 있어 인자로 못박는다.
    pub fn lane_args() -> Vec<String> {
        v(&["--sandbox", crate::grok_home::GROK_LANE_SANDBOX])
    }

    /// 읽기 전용은 셸·쓰기 도구를 모델에 주지 않고, harkroom 밖 MCP 는 묻지 않고 거절한다.
    pub fn permission(p: MentionPermission) -> Vec<String> {
        match p {
            MentionPermission::Auto => v(&["--always-approve"]),
            MentionPermission::Readonly => v(&[
                "--permission-mode",
                "dontAsk",
                "--tools",
                "Read,Grep,Glob",
                "--allow",
                "MCPTool(harkroom__*)",
            ]),
        }
    }
}

// ---- 판정 헬퍼(TS `turn.ts` 863~1018) — 하네스 이름을 비교하지 않고 표(아래 `preset_of`)만 본다. ----

/// TS `PRESETS` 의 칸 — 러너가 아직 지원하지 않는 하네스는 `None`(`'unsupported'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetInfo {
    pub allows_null_session_on_first_turn: bool,
    /// `permissionRules` 가 있는 프리셋(지금은 claude 뿐).
    pub has_permission_rules: bool,
}

/// TS `RUNNABLE_HARNESSES`(`@harkroom/shared`).
pub const RUNNABLE_HARNESSES: [AgentHarness; 7] = [
    AgentHarness::ClaudeCode,
    AgentHarness::Codex,
    AgentHarness::Opencode,
    AgentHarness::Kilo,
    AgentHarness::Pi,
    AgentHarness::Omp,
    AgentHarness::Grok,
];

pub fn preset_of(h: AgentHarness) -> Option<PresetInfo> {
    let (null_ok, rules) = match h {
        AgentHarness::ClaudeCode => (claude::ALLOWS_NULL_SESSION_ON_FIRST_TURN, true),
        AgentHarness::Codex => (codex::ALLOWS_NULL_SESSION_ON_FIRST_TURN, false),
        AgentHarness::Opencode | AgentHarness::Kilo => {
            (opencode::ALLOWS_NULL_SESSION_ON_FIRST_TURN, false)
        }
        AgentHarness::Pi => (pi::ALLOWS_NULL_SESSION_ON_FIRST_TURN, false),
        AgentHarness::Omp => (omp::ALLOWS_NULL_SESSION_ON_FIRST_TURN, false),
        AgentHarness::Grok => (grok::ALLOWS_NULL_SESSION_ON_FIRST_TURN, false),
        AgentHarness::Gemini => return None,
    };
    Some(PresetInfo {
        allows_null_session_on_first_turn: null_ok,
        has_permission_rules: rules,
    })
}

/// 판정 헬퍼의 거절. 하네스·모드 이름만 싣는다(값·경로 없음).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetCheckError {
    Unsupported(AgentHarness),
    NullSession {
        harness: AgentHarness,
        mode: TurnMode,
        is_first_turn: bool,
    },
    Contract(AgentHarness),
}

impl std::fmt::Display for PresetCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(h) => {
                write!(f, "harness '{}' 는 러너가 아직 지원하지 않는다", h.as_str())
            }
            Self::NullSession {
                harness,
                mode,
                is_first_turn,
            } => write!(
                f,
                "buildTurnCommand: sessionId 가 null 이다 (harness={}, mode={}, isFirstTurn={is_first_turn}) — 이 harness/모드 조합에서는 호출자가 세션 id 를 먼저 확보했어야 한다",
                harness.as_str(),
                match mode {
                    TurnMode::Mention => "mention",
                    TurnMode::Interactive => "interactive",
                }
            ),
            Self::Contract(h) => write!(
                f,
                "harness 계약 불일치: RUNNABLE_HARNESSES 에 '{}' 이(가) 있지만 PRESETS 에는 구현이 없다",
                h.as_str()
            ),
        }
    }
}

impl std::error::Error for PresetCheckError {}

/// TS `assertValidSession` — 세션 id 가 없어도 되는 것은 「`allowsNullSessionOnFirstTurn` 인 하네스의 첫 턴」뿐이다.
pub fn assert_valid_session(
    harness: AgentHarness,
    mode: TurnMode,
    session_id: Option<&str>,
    is_first_turn: bool,
) -> Result<(), PresetCheckError> {
    let p = preset_of(harness).ok_or(PresetCheckError::Unsupported(harness))?;
    if session_id.is_some() || (p.allows_null_session_on_first_turn && is_first_turn) {
        return Ok(());
    }
    Err(PresetCheckError::NullSession {
        harness,
        mode,
        is_first_turn,
    })
}

/// TS `preassignsSessionId` — 새 세션 기록을 만들 때 러너가 id 를 미리 발급해야 하는 하네스인가.
pub fn preassigns_session_id(harness: AgentHarness) -> Result<bool, PresetCheckError> {
    preset_of(harness)
        .map(|p| !p.allows_null_session_on_first_turn)
        .ok_or(PresetCheckError::Unsupported(harness))
}

/// 가짜 오퍼레이터 경로로 그 프리셋의 멘션 권한 조각을 만들어 본다(TS 는 `operatorBin: '/x'`).
fn probe_rules(harness: AgentHarness, p: MentionPermission, a: &RuleArgs<'_>) -> Vec<String> {
    match preset_of(harness) {
        Some(info) if info.has_permission_rules => {
            claude::permission_rules(TurnMode::Mention, p, a).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// TS `attachesPostToolHook` — 이 턴에 턴 도중 새 글 hook(PostToolUse)이 실제로 붙는가.
pub fn attaches_post_tool_hook(harness: AgentHarness, p: MentionPermission) -> bool {
    let a = RuleArgs {
        operator_bin: "/x",
        post_tool_since_seq: Some(0),
        ..Default::default()
    };
    let args = probe_rules(harness, p, &a);
    args.iter()
        .position(|x| x == "--settings")
        .and_then(|i| args.get(i + 1))
        .is_some_and(|s| s.contains("PostToolUse"))
}

/// TS `attachesGateHook` — 이 턴에 물음 hook·Notification hook(「확인을 기다려 멈춤」 신호)이 실제로 붙는가.
/// API 키 연결 턴(`provider_lane`)은 붙지 않는다.
pub fn attaches_gate_hook(
    harness: AgentHarness,
    p: MentionPermission,
    provider_lane: bool,
) -> bool {
    let a = RuleArgs {
        operator_bin: "/x",
        provider_lane,
        ..Default::default()
    };
    let args = probe_rules(harness, p, &a);
    args.iter()
        .position(|x| x == "--settings")
        .and_then(|i| args.get(i + 1))
        .is_some_and(|s| s.contains("\"Notification\""))
}

/// TS `attachesCommandHook` — 이 턴에 「정확한 명령」 hook 이 실제로 붙는가.
pub fn attaches_command_hook(
    harness: AgentHarness,
    p: MentionPermission,
    command_hook: bool,
) -> bool {
    if !command_hook {
        return false;
    }
    let a = RuleArgs {
        operator_bin: "/x",
        command_hook: true,
        ..Default::default()
    };
    probe_rules(harness, p, &a)
        .iter()
        .any(|x| x == "--settings")
}

/// TS `assertHarnessContract` — 실행 목록의 모든 하네스가 표에 구현돼 있는가. 반대 방향은 보지 않는다.
pub fn assert_harness_contract(runnable: &[AgentHarness]) -> Result<(), PresetCheckError> {
    match runnable.iter().find(|h| preset_of(**h).is_none()) {
        Some(h) => Err(PresetCheckError::Contract(*h)),
        None => Ok(()),
    }
}

/// TS `chromeTurnFor` — 소유자가 켰고(`chrome_enabled`) 이 머신이 열 수 있을 때(`chrome_host`)만. 읽기 전용은 늘 닫는다.
pub fn chrome_turn_for(
    chrome_enabled: Option<bool>,
    mention_permission: Option<MentionPermission>,
    chrome_host: Option<bool>,
) -> bool {
    if mention_permission == Some(MentionPermission::Readonly) {
        return false;
    }
    chrome_enabled == Some(true) && chrome_host == Some(true)
}

#[cfg(test)]
mod helper_tests {
    use super::*;
    use AgentHarness::*;

    #[test]
    fn session_rules_follow_table() {
        // claude·pi·omp 는 id 가 늘 있어야 하고, codex·opencode·kilo 는 첫 턴만 비어도 된다.
        for h in [ClaudeCode, Pi, Omp] {
            assert!(assert_valid_session(h, TurnMode::Mention, None, true).is_err());
            assert!(preassigns_session_id(h).unwrap());
        }
        for h in [Codex, Opencode, Kilo] {
            assert!(assert_valid_session(h, TurnMode::Interactive, None, true).is_ok());
            assert!(assert_valid_session(h, TurnMode::Mention, None, false).is_err());
            assert!(!preassigns_session_id(h).unwrap());
        }
        assert!(assert_valid_session(ClaudeCode, TurnMode::Mention, Some("s"), false).is_ok());
        assert_eq!(
            preassigns_session_id(Gemini),
            Err(PresetCheckError::Unsupported(Gemini))
        );
        let e = assert_valid_session(ClaudeCode, TurnMode::Mention, None, false).unwrap_err();
        assert!(
            e.to_string()
                .contains("harness=claude-code, mode=mention, isFirstTurn=false")
        );
    }

    #[test]
    fn hook_attachment_is_asked_of_the_preset() {
        assert!(attaches_post_tool_hook(ClaudeCode, MentionPermission::Auto));
        assert!(!attaches_post_tool_hook(
            ClaudeCode,
            MentionPermission::Readonly
        ));
        assert!(!attaches_post_tool_hook(Codex, MentionPermission::Auto));
        assert!(attaches_command_hook(
            ClaudeCode,
            MentionPermission::Auto,
            true
        ));
        assert!(!attaches_command_hook(
            ClaudeCode,
            MentionPermission::Auto,
            false
        ));
        assert!(!attaches_command_hook(
            ClaudeCode,
            MentionPermission::Readonly,
            true
        ));
        assert!(!attaches_command_hook(Pi, MentionPermission::Auto, true));
        assert!(attaches_gate_hook(
            ClaudeCode,
            MentionPermission::Auto,
            false
        ));
        assert!(!attaches_gate_hook(
            ClaudeCode,
            MentionPermission::Auto,
            true
        ));
        assert!(!attaches_gate_hook(
            ClaudeCode,
            MentionPermission::Readonly,
            false
        ));
        assert!(!attaches_gate_hook(Codex, MentionPermission::Auto, false));
    }

    #[test]
    fn contract_and_chrome() {
        assert!(assert_harness_contract(&RUNNABLE_HARNESSES).is_ok());
        assert_eq!(
            assert_harness_contract(&[Codex, Gemini]),
            Err(PresetCheckError::Contract(Gemini))
        );
        assert!(chrome_turn_for(
            Some(true),
            Some(MentionPermission::Auto),
            Some(true)
        ));
        assert!(chrome_turn_for(Some(true), None, Some(true)));
        assert!(!chrome_turn_for(
            Some(true),
            Some(MentionPermission::Readonly),
            Some(true)
        ));
        assert!(!chrome_turn_for(None, None, Some(true)));
        assert!(!chrome_turn_for(Some(true), None, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_session_first_and_resume() {
        assert_eq!(claude::session("u1", true), ["--session-id", "u1"]);
        assert_eq!(claude::session("u1", false), ["-r", "u1"]);
    }

    #[test]
    fn claude_permission_lane_auto_is_dont_ask() {
        assert_eq!(
            claude::permission(MentionPermission::Auto, false),
            ["--permission-mode", "auto"]
        );
        assert_eq!(
            claude::permission(MentionPermission::Auto, true),
            ["--permission-mode", "dontAsk"]
        );
        assert_eq!(
            claude::permission(MentionPermission::Readonly, false),
            ["--permission-mode", "dontAsk"]
        );
    }

    #[test]
    fn claude_prompt_refuses_argv_system_prompt() {
        assert_eq!(
            claude::prompt("지시", None),
            Err(TurnPresetError::SystemPromptNeedsFile)
        );
        assert!(claude::prompt("", None).unwrap().is_empty());
        assert_eq!(
            claude::prompt("지시", Some("/x/sp")).unwrap(),
            ["--append-system-prompt-file", "/x/sp"]
        );
    }

    #[test]
    fn claude_names_its_setting_sources() {
        assert_eq!(claude::always_args(), ["--setting-sources", "user,project"]);
    }

    #[test]
    fn claude_chrome_off_is_explicit() {
        assert_eq!(claude::chrome(false), ["--no-chrome"]);
        assert_eq!(claude::chrome(true), ["--chrome"]);
    }

    #[test]
    fn claude_rules_readonly_fixed_and_interactive_empty() {
        let a = RuleArgs {
            operator_bin: "/op",
            tool_allows: &["Bash(ls:*)".to_string()],
            ..Default::default()
        };
        assert_eq!(
            claude::permission_rules(TurnMode::Mention, MentionPermission::Readonly, &a).unwrap(),
            *READONLY_RULES
        );
        assert!(
            claude::permission_rules(TurnMode::Interactive, MentionPermission::Auto, &a)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn claude_rules_auto_order_and_wrapper() {
        let a = RuleArgs {
            operator_bin: "/op",
            ..Default::default()
        };
        let r = claude::permission_rules(TurnMode::Mention, MentionPermission::Auto, &a).unwrap();
        assert_eq!(r[0], "--disallowedTools");
        let allow_at = r.iter().position(|x| x == "--allowedTools").unwrap();
        assert_eq!(r[allow_at + 1], "Bash(/op merge:*)");
        assert_eq!(r[allow_at + 2], "Bash(/op push:*)");
        assert!(!r.iter().any(|x| x == "Bash(/op api:*)"));
        assert!(!r.iter().any(|x| x == GRANT_DELEGATE_TOOL));
        assert!(r.iter().any(|x| x == PERMISSION_REQUEST_TOOL));
        // 구독형 auto 는 하네스 물음 hook 이 붙는다.
        assert!(r.iter().any(|x| x == "--settings"));
    }

    #[test]
    fn claude_rules_auto_guards_prefix_shell_rules() {
        let settings = |allows: &[&str], command_hook: bool| {
            let allows: Vec<String> = allows.iter().map(|s| s.to_string()).collect();
            let a = RuleArgs {
                operator_bin: "/op",
                tool_allows: &allows,
                command_hook,
                ..Default::default()
            };
            let r =
                claude::permission_rules(TurnMode::Mention, MentionPermission::Auto, &a).unwrap();
            let at = r.iter().position(|x| x == "--settings").unwrap();
            r[at + 1].clone()
        };
        for on in [false, true] {
            let s = settings(&["Bash(git log:*)"], on);
            assert_eq!(s.matches("hook pretool").count(), 1);
            assert!(s.contains("hook pretool --secrets "));
            assert_eq!(s.contains("--exact"), on);
            assert!(s.contains("hook look"));
            let s = settings(&["Bash(git status)"], on);
            assert!(!s.contains("--secrets"));
            assert_eq!(s.contains("hook pretool"), on);
        }
    }

    #[test]
    fn claude_rules_auto_denies_unanswerable_tools() {
        // 무인 멘션 턴에서 확인 화면을 띄우는 내장 도구는 거부 목록(`--allowedTools` 앞)에 있어야 한다 —
        // 구독형·API 키 lane 둘 다.
        for lane in [false, true] {
            let a = RuleArgs {
                operator_bin: "/op",
                provider_lane: lane,
                ..Default::default()
            };
            let r =
                claude::permission_rules(TurnMode::Mention, MentionPermission::Auto, &a).unwrap();
            let allow_at = r.iter().position(|x| x == "--allowedTools").unwrap();
            for t in ["AskUserQuestion", "Workflow"] {
                let i = r
                    .iter()
                    .position(|x| x == t)
                    .unwrap_or_else(|| panic!("{t} 없음"));
                assert!(i < allow_at, "{t} 가 거부 목록 밖");
            }
        }
    }

    #[test]
    fn claude_rules_lane_adds_deny_and_base_allow() {
        let a = RuleArgs {
            operator_bin: "/op",
            provider_lane: true,
            ..Default::default()
        };
        let r = claude::permission_rules(TurnMode::Mention, MentionPermission::Auto, &a).unwrap();
        let allow_at = r.iter().position(|x| x == "--allowedTools").unwrap();
        for d in LANE_DENY {
            let i = r.iter().position(|x| x == d).unwrap();
            assert!(i < allow_at);
        }
        for b in LANE_BASE_ALLOW {
            let i = r.iter().position(|x| x == b).unwrap();
            assert!(i > allow_at);
        }
    }

    /// 판정기를 쓰면 정도와 상관없이 거부 목록이 늘고, 끄면 argv 가 그대로다.
    #[test]
    fn claude_rules_judged_lane_denies_more_tools() {
        use crate::turn_rules::{LaneJudge, close_judged_tools};
        let mut closed = Vec::new();
        close_judged_tools(&mut closed);
        assert!(!closed.is_empty());
        let approved = closed.clone();
        let rules = |lane_judge, tool_allows| {
            let a = RuleArgs {
                operator_bin: "/op",
                provider_lane: true,
                lane_judge,
                tool_allows,
                ..Default::default()
            };
            claude::permission_rules(TurnMode::Mention, MentionPermission::Auto, &a).unwrap()
        };
        let denied = |r: &[String]| {
            let allow_at = r.iter().position(|x| x == "--allowedTools").unwrap();
            r[1..allow_at].to_vec()
        };
        let off = rules(LaneJudge::default(), &[]);
        assert_eq!(off, rules(LaneJudge::Off, &[]));
        assert!(closed.iter().all(|t| !off.contains(t)));
        for judge in [LaneJudge::PromptsOnly, LaneJudge::Full] {
            // 승인된 규칙이 있어도 거부가 남는다.
            for allows in [&[][..], &approved[..]] {
                let on = denied(&rules(judge, allows));
                assert!(closed.iter().all(|t| on.contains(t)), "{judge:?}");
                // 더하기만 한다.
                let rest: Vec<String> = on.into_iter().filter(|t| !closed.contains(t)).collect();
                assert_eq!(rest, denied(&off), "{judge:?}");
            }
        }
        // 하네스가 부르는 이름 그대로다.
        assert_eq!(
            closed,
            [
                "mcp__avcs__avcs_validate_run",
                "mcp__avcs__avcs_workspace_project"
            ]
        );
        assert!(READONLY_RULES.iter().all(|r| !r.contains("mcp__avcs")));
    }

    #[test]
    fn codex_session_follows_execution_model() {
        use crate::adapter::{AgentHarness, ExecutionModel, Mode, execution_model_for};
        let em = execution_model_for(AgentHarness::Codex, Mode::Mention).unwrap();
        let (first, next) = (
            codex::session(None, TurnMode::Mention),
            codex::session(Some("s1"), TurnMode::Mention),
        );
        match em {
            ExecutionModel::Tui => {
                assert!(first.is_empty());
                assert_eq!(next, ["resume", "s1"]);
                assert_eq!(
                    codex::always_args(TurnMode::Mention),
                    codex::NO_UPDATE_CHECK
                );
            }
            ExecutionModel::Exec => {
                assert_eq!(first, ["exec"]);
                assert_eq!(next, ["exec", "resume", "s1"]);
                assert_eq!(
                    codex::always_args(TurnMode::Mention),
                    [
                        "--skip-git-repo-check",
                        "--ignore-user-config",
                        "-c",
                        "check_for_update_on_startup=false"
                    ]
                );
            }
        }
    }

    /// 업데이트 검사 끄기는 lane 턴만이 아니라 두 모드 모두에 실린다(11-16 무발화 턴 회귀).
    #[test]
    fn codex_always_disables_update_check_in_every_mode() {
        for mode in [TurnMode::Mention, TurnMode::Interactive] {
            let a = codex::always_args(mode);
            assert!(
                a.windows(2)
                    .any(|w| w == ["-c", "check_for_update_on_startup=false"]),
                "{mode:?}: {a:?}"
            );
        }
    }

    #[test]
    fn codex_permission_uses_c_not_s() {
        let a = codex::permission(MentionPermission::Auto, false);
        assert!(!a.iter().any(|x| x == "-s"));
        assert_eq!(a[1], "sandbox_mode=\"workspace-write\"");
        assert_eq!(
            codex::permission(MentionPermission::Readonly, false),
            [
                "-c",
                "sandbox_mode=\"read-only\"",
                "-c",
                "approval_policy=\"never\""
            ]
        );
    }

    /// 에이전트별 샌드박스 열 칸 — 기본은 아무것도 안 붙고(지금 argv 그대로), auto 턴에서만 붙고, 읽기 전용은 무시한다.
    #[test]
    fn codex_sandbox_args_default_off_and_auto_only() {
        let none = CodexSandbox::default();
        assert!(codex::sandbox_args(MentionPermission::Auto, &none).is_empty());
        let on = CodexSandbox {
            network_access: true,
            writable_roots: vec!["/srv/repo".into(), "/srv/a \"b\"".into()],
        };
        assert_eq!(
            codex::sandbox_args(MentionPermission::Auto, &on),
            [
                "-c",
                "sandbox_workspace_write.network_access=true",
                "-c",
                "sandbox_workspace_write.writable_roots=[\"/srv/repo\",\"/srv/a \\\"b\\\"\"]",
            ]
        );
        assert!(codex::sandbox_args(MentionPermission::Readonly, &on).is_empty());
    }

    #[test]
    fn codex_sandbox_from_def_reads_and_filters() {
        use serde_json::json;
        assert_eq!(CodexSandbox::from_def(&json!({})), CodexSandbox::default());
        assert_eq!(
            CodexSandbox::from_def(&json!({ "codexSandbox": null })),
            CodexSandbox::default()
        );
        assert_eq!(
            CodexSandbox::from_def(&json!({ "codexSandbox": { "networkAccess": "yes" } })),
            CodexSandbox::default()
        );
        let d = json!({ "codexSandbox": {
            "networkAccess": true,
            "writableRoots": ["/srv/repo", "relative/x", "~/x", "/", "//", "/a/../etc", "/a\nb",
                              "/srv/repo", "-c", 7, "/.", "/./", "/./.", "///", "//srv", "/srv//x",
                              "/srv/./x", "/srv/.", "/srv/cache/"]
        }});
        assert_eq!(
            CodexSandbox::from_def(&d),
            CodexSandbox {
                network_access: true,
                writable_roots: vec!["/srv/repo".into(), "/srv/cache/".into()],
            }
        );
        let many: Vec<String> = (0..40).map(|i| format!("/r/{i}")).collect();
        let d = json!({ "codexSandbox": { "writableRoots": many } });
        let got = CodexSandbox::from_def(&d);
        assert!(!got.network_access);
        assert_eq!(got.writable_roots.len(), CODEX_WRITABLE_ROOTS_MAX);
        assert!(!safe_writable_root(&format!(
            "/{}",
            "a".repeat(CODEX_WRITABLE_ROOT_LEN_MAX)
        )));
    }

    /// 모양 검사: `.`·빈 조각은 어디에 있든 버리고, 끝의 `/` 하나만 허용한다.
    #[test]
    fn safe_writable_root_rejects_dot_and_empty_segments() {
        for bad in [
            "/", "//", "///", "/.", "/./", "/./.", "/..", "//srv", "/srv//x", "/srv/./x", "/srv/.",
            "/srv/x//", "srv", "",
        ] {
            assert!(!safe_writable_root(bad), "{bad:?}");
        }
        for ok in ["/srv", "/srv/", "/srv/x", "/srv/.hidden", "/srv/a..b"] {
            assert!(safe_writable_root(ok), "{ok:?}");
        }
    }

    /// 시험용 폴더(실제 경로로 푼 것) — 끝나면 지운다.
    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn guard_fixture(tag: &str) -> (Tmp, WritableRootGuard) {
        let base = std::env::temp_dir().join(format!("hk-wrg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["home/proj", "agents/a1/codex-home", "other/repo"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = std::fs::canonicalize(&base).unwrap();
        let g = WritableRootGuard {
            home: base.join("home"),
            // 아직 없는 데이터 폴더도 비교한다.
            data_dirs: vec![base.join("agents"), base.join("home/not-yet")],
        };
        (Tmp(base), g)
    }

    #[test]
    fn writable_root_guard_rejects_root_home_and_agent_data() {
        use WritableRootRejection as R;
        let (t, g) = guard_fixture("rej");
        let b = |p: &str| t.0.join(p).to_string_lossy().into_owned();
        assert_eq!(g.check("/"), Err(R::Root));
        assert_eq!(g.check("/."), Err(R::Root));
        assert_eq!(g.check(&b("home")), Err(R::HomeOrAncestor));
        assert_eq!(g.check(&b("")), Err(R::HomeOrAncestor));
        assert_eq!(g.check(&b("agents")), Err(R::AgentData));
        assert_eq!(g.check(&b("agents/a1/codex-home")), Err(R::AgentData));
        assert_eq!(g.check(&b("missing")), Err(R::Unresolved));
        // 링크로 돌아가도 실제 경로로 본다.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/", t.0.join("other/to-root")).unwrap();
            std::os::unix::fs::symlink(t.0.join("agents/a1"), t.0.join("other/to-agent")).unwrap();
            assert_eq!(g.check(&b("other/to-root")), Err(R::Root));
            assert_eq!(g.check(&b("other/to-agent")), Err(R::AgentData));
        }
        // 홈 안·관계없는 폴더는 받고, 실제 경로로 돌려준다.
        assert_eq!(g.check(&b("home/proj")), Ok(t.0.join("home/proj")));
        assert_eq!(g.check(&b("other/repo/")), Ok(t.0.join("other/repo")));
        // 아직 없는 데이터 폴더의 조상도 버린다.
        std::fs::create_dir_all(t.0.join("home/x")).unwrap();
        let g2 = WritableRootGuard {
            home: g.home.clone(),
            data_dirs: vec![t.0.join("home/x/not-yet/deeper")],
        };
        assert_eq!(g2.check(&b("home/x")), Err(R::AgentData));
        // 홈을 모르면 닫는다.
        let none = WritableRootGuard::default();
        assert_eq!(none.check(&b("other/repo")), Err(R::NoHome));
    }

    /// 유닉스만 — 쓰기 폴더 모양 검사가 `/` 로 시작하는 경로만 받으므로 Windows 에서는 어느 줄도 남지 않는다.
    #[cfg(unix)]
    #[test]
    fn codex_sandbox_confined_logs_reason_without_path() {
        let (t, g) = guard_fixture("conf");
        let b = |p: &str| t.0.join(p).to_string_lossy().into_owned();
        let sb = CodexSandbox {
            network_access: true,
            writable_roots: vec![b("home/proj"), b("agents/a1"), b("home/proj/"), b("home")],
        };
        let logs = std::cell::RefCell::new(Vec::<String>::new());
        let got = sb.confined(&g, &|l| logs.borrow_mut().push(l.to_string()));
        assert_eq!(
            got,
            CodexSandbox {
                network_access: true,
                writable_roots: vec![b("home/proj")],
            }
        );
        let logs = logs.into_inner();
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert!(logs[0].contains("2번째") && logs[0].contains("에이전트 데이터"));
        assert!(logs[1].contains("4번째") && logs[1].contains("홈"));
        let base = t.0.to_string_lossy().into_owned();
        assert!(logs.iter().all(|l| !l.contains(&base)), "{logs:?}");
    }

    /// 승인 요청 hook 신뢰를 확인한 auto 턴만 on-request — 읽기 전용 턴은 hook 이 있어도 never.
    #[test]
    fn codex_on_request_only_with_trusted_hook_and_auto() {
        let a = codex::permission(MentionPermission::Auto, true);
        assert!(
            a.windows(2)
                .any(|w| w == ["-c", "approval_policy=\"on-request\""]),
            "{a:?}"
        );
        assert!(!a.iter().any(|x| x.contains("\"never\"")));
        let r = codex::permission(MentionPermission::Readonly, true);
        assert!(
            r.windows(2)
                .any(|w| w == ["-c", "approval_policy=\"never\""])
        );
    }

    /// 멘션 턴은 사람이 안 본다 — hook 이 없으면 어떤 권한이든 승인 요청(escalation)을 못 내게 `approval_policy="never"` 를 싣는다.
    #[test]
    fn codex_mention_never_asks_for_approval() {
        for p in [MentionPermission::Auto, MentionPermission::Readonly] {
            let a = codex::permission(p, false);
            assert!(
                a.windows(2)
                    .any(|w| w == ["-c", "approval_policy=\"never\""]),
                "{p:?}: {a:?}"
            );
        }
    }

    #[test]
    fn codex_mcp_bridge_and_env_vars_names_only() {
        let r = codex::mcp("/a b/op", true, false, false, &[], &[]);
        assert!(r.contains(&"mcp_servers.avcs.transport=\"stdio\"".to_string()));
        assert!(r.contains(&"mcp_servers.harkroom.command=\"/a b/op\"".to_string()));
        assert!(r.contains(&"mcp_servers.harkroom.args=[\"mcp-bridge\"]".to_string()));
        let ev = r
            .iter()
            .find(|x| x.starts_with("mcp_servers.harkroom.env_vars="))
            .unwrap();
        assert!(ev.contains("HARKROOM_TURN_CAUSE") && ev.contains("HARKROOM_TURN_ID"));
        assert!(!ev.contains("HARKROOM_TURN_BRIDGE_KEY"));
        assert!(!r.iter().any(|x| x.starts_with("shell_environment_policy")));
        // avcs 가 없는 기기: avcs 세 줄만 빠지고 나머지는 글자 그대로다.
        let n = codex::mcp("/a b/op", false, false, false, &[], &[]);
        assert!(!n.iter().any(|x| x.starts_with("mcp_servers.avcs.")));
        assert_eq!(n[..], r[6..]);

        let k = codex::mcp(
            "/op",
            true,
            true,
            false,
            &[],
            &["-c".into(), "mcp_servers.x.url=\"u\"".into()],
        );
        let ev = k
            .iter()
            .find(|x| x.starts_with("mcp_servers.harkroom.env_vars="))
            .unwrap();
        assert!(ev.contains("HARKROOM_TURN_BRIDGE_KEY"));
        assert!(k.contains(
            &"shell_environment_policy.exclude=[\"HARKROOM_TURN_BRIDGE_KEY\"]".to_string()
        ));
        assert!(k.contains(&"features.unified_exec_tty=false".to_string()));
        assert_eq!(k.last().unwrap(), "mcp_servers.x.url=\"u\"");

        // 추가 MCP 비밀만 있어도 셸 거르기·우회 길 끄기가 붙는다.
        // 조건 ③: 옮긴 stdio env 이름은 셸 exclude 에 이름 그대로.
        let mv = codex::mcp("/op", true, false, true, &["SHARED".to_string()], &[]);
        assert!(
            mv.contains(
                &"shell_environment_policy.exclude=[\"HARKROOM_MCP_*\",\"SHARED\"]".to_string()
            ),
            "{mv:?}"
        );
        let m = codex::mcp("/op", true, false, true, &[], &[]);
        assert!(m.contains(&"shell_environment_policy.exclude=[\"HARKROOM_MCP_*\"]".to_string()));
        assert!(m.contains(&"features.shell_snapshot=false".to_string()));
        let both = codex::mcp("/op", true, true, true, &[], &[]);
        assert!(both.contains(
            &"shell_environment_policy.exclude=[\"HARKROOM_TURN_BRIDGE_KEY\",\"HARKROOM_MCP_*\"]"
                .to_string()
        ));
    }

    #[test]
    fn codex_effort_quotes_toml() {
        assert_eq!(
            codex::effort(Some("hi\"\nx=1")),
            ["-c", "model_reasoning_effort=\"hi\\\"\\nx=1\""]
        );
        assert!(codex::effort(None).is_empty());
        assert!(codex::prompt().is_empty());
    }

    #[test]
    fn opencode_auto_and_readonly_never_together() {
        assert_eq!(opencode::permission(MentionPermission::Auto), ["--auto"]);
        let ro = opencode::permission(MentionPermission::Readonly);
        assert_eq!(ro, ["--agent", "harkroom-readonly"]);
        assert!(!ro.iter().any(|x| x == "--auto"));
        assert_eq!(
            opencode::lane_permission_auto(),
            ["--agent", "harkroom-lane"]
        );
        assert!(opencode::session(None).is_empty());
        assert_eq!(opencode::session(Some("s")), ["-s", "s"]);
        assert_eq!(opencode::model(Some("m")), ["-m", "m"]);
        assert_eq!(opencode::effort(Some("high")), ["--variant", "high"]);
    }

    #[test]
    fn pi_and_omp_fragments() {
        assert_eq!(pi::session("u"), ["--session-id", "u"]);
        assert_eq!(omp::session("u"), ["--resume", "u"]);
        assert_eq!(pi::always_args(), ["--no-approve"]);
        assert_eq!(omp::always_args(), ["--no-extensions", "--no-title"]);
        assert_eq!(pi::lane_args(), ["--no-context-files"]);
        assert_eq!(pi::effort(Some("low")), ["--thinking", "low"]);
        for f in [pi::prompt, omp::prompt] {
            assert_eq!(f("지시", None), Err(TurnPresetError::SystemPromptNeedsFile));
            assert!(f("", None).unwrap().is_empty());
            assert_eq!(
                f("지시", Some("/p")).unwrap(),
                ["--append-system-prompt", "/p"]
            );
        }
    }
}
