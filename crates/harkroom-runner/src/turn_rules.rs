//! 턴 권한 상수와 hook 설정 빌더(`turn.ts` 의 `READONLY_*`·`LANE_*`·`MERGE_DENY_RULES`·`commandHookSettings`·`laneHookSettings`·
//! `settingsArgs` 등, s8 B3d-1). 프리셋·`buildTurnCommand` 가 이것을 argv 에 싣는다(B3d-2).
//!
//! TS 와 다른 점: hook 명령에 박는 오퍼레이터 경로에 셸이 해석하는 글자(`$`·백틱·`"`·`\`·제어 문자)가 있으면 **거절**한다
//! (TS 는 `JSON.stringify` 로 감싸기만 해 큰따옴표 안에서 `$`·백틱이 셸에 풀릴 수 있었다 — #1940 security 낮음).

use std::fmt;
use std::sync::LazyLock;

use crate::turn_guard::{Checked, encode_names};
use base64::Engine;
use harkroom_proto::tool_rules::{ToolRuleVerdict, validate_tool_rule};
use regex::Regex;
use serde_json::{Map, Value, json};

/// 읽기 전용(`dontAsk`) 멘션 턴에 여는 harkroom 도구 이름(접두 `mcp__harkroom__` 앞).
const READONLY_HARKROOM_TOOLS: &[&str] = &[
    "message_post",
    "message_report",
    "message_fail",
    "message_ask",
    "message_progress",
    "message_react",
    "message_unreact",
    "message_read",
    "message_search",
    "thread_note",
    "thread_note_list",
    "thread_plan",
    "thread_plan_item",
    "memory_get",
    "memory_list",
    "memory_search",
    "turn_wake",
    "attachment_fetch",
    "attachment_upload",
    "account_me",
    "account_list",
    "channel_list",
    "channel_doc",
    "workspace_guide",
];

/// `READONLY_ALLOW` — `ToolSearch` 와 이름으로 고른 harkroom 도구. 읽기 내장 도구는 넣지 않는다(security F1).
pub static READONLY_ALLOW: LazyLock<Vec<String>> = LazyLock::new(|| {
    std::iter::once("ToolSearch".to_string())
        .chain(
            READONLY_HARKROOM_TOOLS
                .iter()
                .map(|t| format!("mcp__harkroom__{t}")),
        )
        .collect()
});

/// `READONLY_DENY` — 셸·웹은 통째로 막는다.
pub const READONLY_DENY: &[&str] = &["Bash", "WebFetch", "WebSearch"];

/// `READONLY_TOOLS` — 읽기 전용 턴이 볼 수 있는 내장 도구 목록(못박음, security F1).
pub const READONLY_TOOLS: &[&str] = &["ToolSearch", "Read", "Grep", "Glob"];

/// `READONLY_RULES` — 값은 쉼표로 이은 한 토큰(백그라운드 조립이 정확히 떼어 낸다).
pub static READONLY_RULES: LazyLock<Vec<String>> = LazyLock::new(|| {
    vec![
        "--disallowedTools".into(),
        READONLY_DENY.join(","),
        "--allowedTools".into(),
        READONLY_ALLOW.join(","),
        "--tools".into(),
        READONLY_TOOLS.join(","),
    ]
});

/// `LANE_BASE_ALLOW` — API 키 연결 턴 기본 허용. 쓰기는 경로 규칙으로만, 맨 이름 `Edit`·`Write`·`Read` 는 넣지 않는다.
pub const LANE_BASE_ALLOW: &[&str] = &[
    "ToolSearch",
    "TodoWrite",
    "Edit(./**)",
    "Write(./**)",
    "Agent",
    "Skill",
    "mcp__harkroom",
    "mcp__avcs",
];

/// `LANE_DENY` — 다음 턴의 도구·지시·MCP 를 바꾸는 작업 폴더 파일.
pub const LANE_DENY: &[&str] = &[
    "Edit(./.claude/**)",
    "Write(./.claude/**)",
    "Edit(./CLAUDE.md)",
    "Write(./CLAUDE.md)",
    "Edit(./CLAUDE.local.md)",
    "Write(./CLAUDE.local.md)",
    "Edit(./.mcp.json)",
    "Write(./.mcp.json)",
];

/// 공통 판정기를 쓰는 턴에서 빼는 MCP 도구. 하네스에서는 거부 목록이 허용 목록을 이긴다.
const JUDGED_DENY_TOOLS: &[&str] = &[
    "mcp__avcs__avcs_validate_run",
    "mcp__avcs__avcs_workspace_project",
];

/// API 키 멘션 턴이 공통 판정기를 쓰는 정도. 아직 모든 턴이 `Off` 다. 켜는 쪽은 이 값을 [`crate::turn_preset::RuleArgs`]
/// 로만 준다 — `Off` 가 아니면 [`close_judged_tools`] 가 늘 함께 돈다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LaneJudge {
    #[default]
    Off,
    /// 확인 창의 자동 거절만 쓴다(샌드박스가 아직 없는 OS).
    PromptsOnly,
    Full,
}

/// 거부 목록에 [`JUDGED_DENY_TOOLS`] 를 실었다는 표시. [`close_judged_tools`] 만 만든다. 막는 hook([`LookHook::Guard`])은
/// 이것이 있어야 걸 수 있다.
#[derive(Debug, PartialEq, Eq)]
pub struct JudgedToolsClosed(());

/// `deny` 는 `--disallowedTools` 에 이어 붙는 이름들이다.
pub fn close_judged_tools(deny: &mut Vec<String>) -> JudgedToolsClosed {
    deny.extend(JUDGED_DENY_TOOLS.iter().map(|s| s.to_string()));
    JudgedToolsClosed(())
}

pub const GRANT_DELEGATE_TOOL: &str = "mcp__harkroom__grant_delegate";
pub const PERMISSION_REQUEST_TOOL: &str = "mcp__harkroom__permission_request";

/// `POST_TOOLS` — 구독형 auto 멘션 턴에서 분류기 없이 여는 발화 도구(정확한 이름 넷).
pub const POST_TOOLS: &[&str] = &[
    "mcp__harkroom__message_post",
    "mcp__harkroom__message_report",
    "mcp__harkroom__message_fail",
    "mcp__harkroom__message_progress",
];

/// `MENTION_DENY_TOOLS` — auto 멘션 턴에서 빼는 내장 도구(답할 사람이 없는 화면을 띄운다).
/// - `AskUserQuestion`: 선택 화면.
/// - `Workflow`: auto 모드에서도 매번 사용자 확인을 묻는다(사용자가 명시로 고른 때만 쓰는 도구) — 무인 턴에서는
///   그 확인이 gate 로 잡혀 사람이 답할 때까지 턴이 선다. 병렬 일은 `Agent` 로 한다.
pub const MENTION_DENY_TOOLS: &[&str] = &["AskUserQuestion", "Workflow"];
/// 샌드박스 턴에서 더 빼는 내장 도구. 하네스의 git 이 읽기 전용이라 worktree 를 만들지 못한다.
pub const BOXED_DENY_TOOLS: &[&str] = &["EnterWorktree"];

pub const MERGE_DENY_RULES: &[&str] = &[
    "Bash(gh pr merge:*)",
    "Bash(gh api -X PUT:*)",
    "Bash(gh api --method PUT:*)",
    "Bash(git push origin main)",
    "Bash(git push origin HEAD:main)",
    "Bash(git push -u origin main)",
    "Bash(git push --force origin main)",
];

pub const SETTINGS_SELF_EDIT_DENY_RULES: &[&str] = &[
    "Edit(**/.claude/settings.json)",
    "Edit(**/.claude/settings.local.json)",
];

/// `configSettingsDenyRules` — 계정 config 의 settings.json(security R2). 절대 경로는 `//` 로 시작한다(claude 문법).
pub fn config_settings_deny_rules(claude_config_dir: Option<&str>) -> Vec<String> {
    match claude_config_dir {
        None => vec![
            "Edit(~/.claude/settings.json)".into(),
            "Edit(~/.claude/settings.local.json)".into(),
        ],
        Some(dir) => {
            let abs = dir.trim_end_matches('/');
            vec![
                format!("Edit(/{abs}/settings.json)"),
                format!("Edit(/{abs}/settings.local.json)"),
            ]
        }
    }
}

/// `safeToolAllows` — 서버와 같은 판정(`validate_tool_rule`)에서 정규형 그대로인 것만 남긴다.
pub fn safe_tool_allows<S: AsRef<str>>(rules: &[S]) -> Vec<String> {
    rules
        .iter()
        .map(AsRef::as_ref)
        .filter(|r| matches!(validate_tool_rule(r), ToolRuleVerdict::Ok { rule, .. } if rule == *r))
        .map(str::to_string)
        .collect()
}

/// shared `LANE_HOOK_RULE`(오퍼레이터 `hook_run` 과 같은 식).
static LANE_HOOK_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^[A-Za-z_][A-Za-z0-9_]*(\(.*\))?$").expect("정규식"));

/// shared `encodeLaneHookRules` — 꼴이 맞는 규칙만 JSON 배열로, base64url(패딩 없음).
pub fn encode_lane_hook_rules<S: AsRef<str>>(rules: &[S]) -> String {
    let kept: Vec<&str> = rules
        .iter()
        .map(AsRef::as_ref)
        .filter(|r| LANE_HOOK_RULE.is_match(r))
        .collect();
    let body = serde_json::to_string(&kept).expect("문자열 배열");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
}

/// hook 설정 조립 거절. 경로 값은 싣지 않는다(로그·화면으로 새지 않게).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnRulesError {
    /// 오퍼레이터 경로에 셸이 해석하는 글자가 있다.
    UnsafeOperatorPath,
    /// 앞 설정(`pre_settings`)이 JSON 객체가 아니다.
    BadPreSettings,
}

impl fmt::Display for TurnRulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsafeOperatorPath => f.write_str("operator path has shell-unsafe characters"),
            Self::BadPreSettings => f.write_str("pre-settings is not a JSON object"),
        }
    }
}

impl std::error::Error for TurnRulesError {}

/// hook 명령에 넣을 오퍼레이터 경로 — 큰따옴표로 감싼다(TS `JSON.stringify` 와 같은 글자). 큰따옴표 안에서도 셸이 푸는
/// `$`·백틱·`"`·`\` 와 제어 문자(개행 포함)는 거절한다.
pub(crate) fn quoted_operator(operator_bin: &str) -> Result<String, TurnRulesError> {
    if operator_bin.is_empty()
        || operator_bin
            .chars()
            .any(|c| matches!(c, '$' | '`' | '"' | '\\') || c.is_control())
    {
        return Err(TurnRulesError::UnsafeOperatorPath);
    }
    Ok(format!("\"{operator_bin}\""))
}

fn hook_entry(matcher: &str, command: String) -> Value {
    json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": command, "timeout": 15 }] })
}

/// 막는 판정의 hook — 시한을 넘기거나 뜨지 못해도 그 도구를 막는다. `onFailure` 는 Claude Code 2.1.295 부터 읽는다.
fn blocking_hook_entry(matcher: &str, command: String) -> Value {
    let mut entry = hook_entry(matcher, command);
    entry["hooks"][0]["onFailure"] = json!("block");
    entry
}

/// 판정 hook 하나를 담은 `--settings`. 이 값은 작업 폴더·계정 설정의 같은 키를 이긴다.
fn judge_settings(entry: Value) -> String {
    json!({ "disableAllHooks": false, "hooks": { "PreToolUse": [entry] } }).to_string()
}

/// `commandHookSettings` — 「정확한 명령」 PreToolUse hook(Bash 에만). 허락만 더하는 hook 이라, 답하지 못하면 하네스의 평소
/// 규칙으로 간다.
pub fn command_hook_settings(operator_bin: &str) -> Result<String, TurnRulesError> {
    let command = format!("{} hook pretool", quoted_operator(operator_bin)?);
    Ok(judge_settings(hook_entry("Bash", command)))
}

/// 앞부분만 승인한 셸 규칙(`Bash(…:*)`)이 있으면, 그것이 비밀 읽기까지 열지 않게 하는 PreToolUse hook. 하네스에서는 hook 의 거절이
/// 허용 규칙보다 앞선다. `exact` 면 「정확한 명령」 승인도 이 hook 이 함께 묻는다 — 따로 걸면 거절이 그 승인을 이긴다.
/// 그런 규칙이 없으면 `None`. hook 이 죽으면 차단 종료 2.
pub fn secret_hook_settings<S: AsRef<str>>(
    operator_bin: &str,
    allow_rules: &[S],
    exact: bool,
) -> Result<Option<String>, TurnRulesError> {
    let shell: Vec<&str> = allow_rules
        .iter()
        .map(AsRef::as_ref)
        .filter(|r| r.starts_with("Bash("))
        .collect();
    if !shell.iter().any(|r| r.ends_with(":*)")) {
        return Ok(None);
    }
    let command = format!(
        "{} hook pretool --secrets {}{} || exit 2",
        quoted_operator(operator_bin)?,
        encode_lane_hook_rules(&shell),
        if exact { " --exact" } else { "" }
    );
    Ok(Some(judge_settings(blocking_hook_entry(
        LOOK_MATCHER,
        command,
    ))))
}

/// 되돌리기 어려운 명령의 hook 이 하는 일.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookHook<'a> {
    /// 적기만 한다 — 결정도 막기도 없고, 짧게 끊는다. 어디서 실패해도 명령은 실행된다.
    Record,
    /// 판정을 듣지 못하면 막는다. hook 이 뜨지 못하거나 죽어도 차단 종료 2 다. 아직 아무 턴도 쓰지 않는다.
    /// 설정과 스킬도 이 턴이 시작할 때 본 것([`Checked`])만 쓰게 한다.
    Guard(&'a Checked, &'a JudgedToolsClosed),
}

/// 셸 명령을 돌리는 도구 — 오퍼레이터의 `hook_cli::LOOK_TOOLS` 와 같은 목록이다.
const LOOK_MATCHER: &str = "Bash|Monitor";
/// 막는 hook 은 판정할 줄 모르는 셸 도구에도 걸어, 그 도구를 막는다.
const GUARD_MATCHER: &str = "Bash|Monitor|PowerShell|Skill";
/// 하위 에이전트까지 막는 턴의 것.
const GUARD_MATCHER_NO_AGENTS: &str = "Bash|Monitor|PowerShell|Skill|Agent|Task";

/// PreToolUse 에 되돌리기 어려운 명령의 hook 을 더한다(셸 명령만). 있던 hook 은 그대로 앞에 둔다.
pub fn with_look_hook(
    pre_settings: Option<&str>,
    operator_bin: &str,
    mode: LookHook<'_>,
) -> Result<String, TurnRulesError> {
    let mut base = parse_object(pre_settings)?;
    let mut pre = match base.get("hooks").and_then(|h| h.get("PreToolUse")) {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    let bin = quoted_operator(operator_bin)?;
    pre.push(match mode {
        LookHook::Record => json!({ "matcher": LOOK_MATCHER, "hooks": [{ "type": "command", "command": format!("{bin} hook look"), "timeout": LOOK_HOOK_TIMEOUT_SEC }] }),
        // hook 은 하네스의 시한보다 먼저(10초) 스스로 막고 끝난다.
        LookHook::Guard(checked, _) => blocking_hook_entry(
            if checked.agents {
                GUARD_MATCHER
            } else {
                GUARD_MATCHER_NO_AGENTS
            },
            format!(
                "{bin} hook look --guard --skills {} || exit 2",
                encode_names(&checked.skills)
            ),
        ),
    });
    let mut hooks = vec![("PreToolUse", Value::Array(pre))];
    if let LookHook::Guard(..) = mode {
        // `--settings` 의 값은 작업 폴더·계정 설정의 같은 키를 이긴다.
        base.insert("disableAllHooks".into(), Value::Bool(false));
        base.insert("disableSkillShellExecution".into(), Value::Bool(true));
        // 도는 동안 바뀐 설정·스킬은 다시 읽지 않는다.
        hooks.push(("ConfigChange", json!([hook_entry("", "exit 2".into())])));
    }
    merge_hooks(base, hooks)
}

/// 오퍼레이터의 `hook_cli::LOOK_TIMEOUT_MS`(1.5초)보다 조금 길다.
const LOOK_HOOK_TIMEOUT_SEC: u64 = 3;

/// `laneHookSettings` — API 키 연결 턴의 PreToolUse hook(모든 도구). hook 이 죽으면 차단 종료 2.
pub fn lane_hook_settings<S: AsRef<str>>(
    operator_bin: &str,
    allow_rules: &[S],
) -> Result<String, TurnRulesError> {
    let command = format!(
        "{} hook pretool --lane {} || exit 2",
        quoted_operator(operator_bin)?,
        encode_lane_hook_rules(allow_rules)
    );
    Ok(judge_settings(blocking_hook_entry("*", command)))
}

/// `postToolHookEntry` — 턴 도중 새 글 hook. 음수는 0(TS: 안전 정수 아니면 0).
pub fn post_tool_hook_entry(operator_bin: &str, since_seq: i64) -> Result<Value, TurnRulesError> {
    let since = since_seq.max(0);
    Ok(hook_entry(
        "*",
        format!(
            "{} hook posttool --since {since}",
            quoted_operator(operator_bin)?
        ),
    ))
}

/// `permissionRequestHookEntry` — 하네스 물음 hook.
pub fn permission_request_hook_entry(operator_bin: &str) -> Result<Value, TurnRulesError> {
    Ok(hook_entry(
        "*",
        format!("{} hook permission", quoted_operator(operator_bin)?),
    ))
}

/// `notificationHookEntry` — 「확인을 기다려 멈춤」 신호 hook.
pub fn notification_hook_entry(operator_bin: &str) -> Result<Value, TurnRulesError> {
    Ok(hook_entry(
        "*",
        format!("{} hook notify", quoted_operator(operator_bin)?),
    ))
}

fn parse_object(pre: Option<&str>) -> Result<Map<String, Value>, TurnRulesError> {
    match pre {
        None => Ok(Map::new()),
        Some(s) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(m)) => Ok(m),
            _ => Err(TurnRulesError::BadPreSettings),
        },
    }
}

/// `{...base, hooks: {...base.hooks, ...add}}` — 있던 키 자리는 그대로, 새 키는 뒤에.
fn merge_hooks(
    mut base: Map<String, Value>,
    add: Vec<(&str, Value)>,
) -> Result<String, TurnRulesError> {
    let mut hooks = match base.get("hooks") {
        Some(Value::Object(h)) => h.clone(),
        _ => Map::new(),
    };
    for (k, v) in add {
        hooks.insert(k.to_string(), v);
    }
    base.insert("hooks".into(), Value::Object(hooks));
    Ok(Value::Object(base).to_string())
}

/// `withPostToolHook`.
pub fn with_post_tool_hook(
    pre_settings: Option<&str>,
    operator_bin: &str,
    since_seq: i64,
) -> Result<String, TurnRulesError> {
    let entry = post_tool_hook_entry(operator_bin, since_seq)?;
    merge_hooks(
        parse_object(pre_settings)?,
        vec![("PostToolUse", json!([entry]))],
    )
}

/// `settingsArgs` — PreToolUse 설정에 새 글 hook·물음 hook 을 합쳐 한 장의 `--settings` 로. 아무것도 없으면 빈 배열.
pub fn settings_args(
    pre_settings: Option<&str>,
    operator_bin: &str,
    post_tool_since_seq: Option<i64>,
    permission_hook: bool,
) -> Result<Vec<String>, TurnRulesError> {
    if post_tool_since_seq.is_none() && !permission_hook {
        return Ok(pre_settings
            .map(|s| vec!["--settings".to_string(), s.to_string()])
            .unwrap_or_default());
    }
    let merged = match post_tool_since_seq {
        Some(seq) => Some(with_post_tool_hook(pre_settings, operator_bin, seq)?),
        None => pre_settings.map(str::to_string),
    };
    if !permission_hook {
        return Ok(vec!["--settings".into(), merged.expect("post 있음")]);
    }
    let out = merge_hooks(
        parse_object(merged.as_deref())?,
        vec![
            (
                "PermissionRequest",
                json!([permission_request_hook_entry(operator_bin)?]),
            ),
            (
                "Notification",
                json!([notification_hook_entry(operator_bin)?]),
            ),
        ],
    )?;
    Ok(vec!["--settings".into(), out])
}

/// 러너가 띄우는 Claude Code 에서 끄는 내장 플러그인. 이 플러그인은 프롬프트에 낱말 `plan` 이 있으면 「계획은 로컬 파일에
/// 쓰고 답은 한 문장으로」라는 지시를 끼워 넣는다 — 하크룸 프롬프트의 `<thread-plan>`·`thread.plan` 이 늘 걸려, 계획과
/// 상관없는 턴의 답까지 스레드에 오르지 않을 수 있었다.
pub const PLAN_PLUGIN_ID: &str = "cc-plugin-plan@builtin";

/// `--settings` 값에 [`PLAN_PLUGIN_ID`] 끄기를 합친다. 다른 키와 다른 플러그인 칸은 그대로 둔다.
fn with_plan_plugin_off(settings: Option<&str>) -> Result<String, TurnRulesError> {
    let mut base = parse_object(settings)?;
    let mut plugins = match base.get("enabledPlugins") {
        Some(Value::Object(p)) => p.clone(),
        _ => Map::new(),
    };
    plugins.insert(PLAN_PLUGIN_ID.into(), Value::Bool(false));
    base.insert("enabledPlugins".into(), Value::Object(plugins));
    Ok(Value::Object(base).to_string())
}

/// `--settings` 의 `env.PATH`. 계정 설정의 같은 칸을 이긴다.
pub fn with_path(mut args: Vec<String>, path: Option<&str>) -> Result<Vec<String>, TurnRulesError> {
    let Some(path) = path else {
        return Ok(args);
    };
    let at = match args.iter().rposition(|a| a == "--settings") {
        Some(i) if i + 1 < args.len() => i + 1,
        _ => {
            args.extend(["--settings".to_string(), "{}".into()]);
            args.len() - 1
        }
    };
    let mut base = parse_object(Some(&args[at]))?;
    let mut env = match base.get("env") {
        Some(Value::Object(e)) => e.clone(),
        _ => Map::new(),
    };
    env.insert("PATH".into(), path.into());
    base.insert("env".into(), Value::Object(env));
    args[at] = Value::Object(base).to_string();
    Ok(args)
}

/// 내장 계획 플러그인만 끄는 `--settings` 한 벌 — 원 턴의 설정을 버리는 길(리뷰 포크·백그라운드 회차)이 쓴다. 원 턴이 정한
/// PATH([`with_path`])는 그대로 잇는다.
pub fn plan_plugin_off_args(turn_args: &[String]) -> Vec<String> {
    let mut off = json!({ "enabledPlugins": { PLAN_PLUGIN_ID: false } });
    let path = turn_args
        .iter()
        .rposition(|a| a == "--settings")
        .and_then(|i| serde_json::from_str::<Value>(turn_args.get(i + 1)?).ok())
        .and_then(|v| v.pointer("/env/PATH").cloned());
    if let Some(p) = path {
        off["env"] = json!({ "PATH": p });
    }
    vec!["--settings".into(), off.to_string()]
}

/// claude argv 조각에 내장 계획 플러그인 끄기를 싣는다. `--settings` 는 되풀이하면 마지막 것만 살므로, 이미 있으면 그
/// 값에 합치고 없을 때만 새로 붙인다.
pub fn turn_off_plan_plugin(mut args: Vec<String>) -> Result<Vec<String>, TurnRulesError> {
    match args.iter().rposition(|a| a == "--settings") {
        Some(i) if i + 1 < args.len() => {
            args[i + 1] = with_plan_plugin_off(Some(&args[i + 1]))?;
        }
        _ => args.extend(plan_plugin_off_args(&[])),
    }
    Ok(args)
}

#[cfg(test)]
#[path = "turn_rules_tests.rs"]
mod tests;

/// `--settings` 값에 셸 env 파일을 읽히는 `SessionStart` hook 을 합친다([`crate::lane_shell_env`]). 파일이 없는 턴은 그대로다.
/// [`turn_off_plan_plugin`] 뒤에 부른다 — 그때는 `--settings` 가 늘 하나 있다.
pub fn with_lane_shell_env(
    mut args: Vec<String>,
    file: Option<&str>,
) -> Result<Vec<String>, TurnRulesError> {
    let at = args.iter().rposition(|a| a == "--settings");
    if let (Some(file), Some(i)) = (file, at)
        && i + 1 < args.len()
    {
        args[i + 1] = merge_hooks(
            parse_object(Some(&args[i + 1]))?,
            vec![(
                "SessionStart",
                crate::lane_shell_env::session_start_hook(file),
            )],
        )?;
    }
    Ok(args)
}
