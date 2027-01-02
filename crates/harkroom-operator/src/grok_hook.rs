//! grok API 키 턴의 PreToolUse 판정(`hook pretool --grok`).
//!
//! grok 은 `--always-approve` 로 떠서 이 판정 말고는 막는 것이 없다. Claude Code 의 `--lane` 판정은 경로를 하네스가 본다고 보고
//! 이름만 가리므로 여기서는 쓰지 않는다 — 파일 도구는 실제 경로가 작업 폴더 안인지까지 본다. 아는 이름만 허락한다.
//!
//! `Execute`(JavaScript)와 하위 에이전트는 그대로 허락한다. 그 안에서 부르는 도구가 하나씩 다시 이 판정을 지난다(2.0.31 실측).

use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use harkroom_proto::protected_names::is_protected;
use serde_json::{Map, Value};

use crate::hook_cli::{
    LANE_HOOK_DENY_REASON, LANE_HOOK_SHELL_REASON, lane_bash_allowed, pre_tool_decision,
};

/// 이 턴의 판정 재료 — 러너 `grok_home::GROK_HOOK_SPEC_ENV` 와 같은 이름. hook 파일이 아니라 env 로 주는 까닭: 한 홈을 여러
/// 턴이 함께 쓰면 파일에 적은 승인이 다른 턴에 섞인다.
pub const GROK_HOOK_SPEC_ENV: &str = "HARKROOM_GROK_HOOK";

pub const PATH_REASON: &str = "harkroom: this agent's file tools only work inside this turn's working folder, by a plain path without \"..\" or \"~\". Use a path inside the working folder.";
pub const PROTECTED_REASON: &str = "harkroom: this file changes how later turns or git behave (agent instructions, tool settings or .git), so this agent may not write it.";
pub const LINK_REASON: &str = "harkroom: this folder holds a link that leads outside this turn's working folder, and searches follow links. Search a narrower folder that has no such link.";
pub const TOO_BIG_REASON: &str =
    "harkroom: this folder is too large to check before searching. Search a narrower folder.";
pub const SHELL_FIELD_REASON: &str = "harkroom: tools run only in this turn's working folder. Run it again without a different working directory or extra options.";

/// 찾기 전에 훑는 상한. 넘으면 막는다 — hook 의 시한(15초) 안에 답해야 한다.
const WALK_MAX: usize = 300_000;
const WALK_TIME: std::time::Duration = std::time::Duration::from_secs(6);

/// 셸 도구에서 받아들이는 칸. 그 밖의 칸은 실행 자리나 방식을 바꿀 수 있어 막는다.
const SHELL_FIELDS: [&str; 6] = [
    "command",
    "description",
    "timeout",
    "background",
    "is_background",
    "block_until_ms",
];
/// 경로를 보지 않아도 되는 도구. `Execute`·하위 에이전트 안의 호출은 따로 판정된다.
const PLAIN_TOOLS: [&str; 6] = [
    "Execute",
    "todo_write",
    "CreateGoal",
    "UpdateGoal",
    "get_command_or_subagent_output",
    "GetMcpTools",
];
const MCP_SERVERS: [&str; 2] = ["harkroom", "avcs"];
/// 명령을 받아 실행하는 MCP 도구의 이름 끝(`avcs_validate_run`).
const MCP_DENIED: &str = "validate_run";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrokHookSpec {
    pub rules: Vec<String>,
    /// 작업 폴더의 실제 경로.
    pub workspace: PathBuf,
    /// 작업 폴더 안에 있더라도 쓰지 못하는 자리(grok 홈·오퍼레이터).
    pub guarded: Vec<PathBuf>,
}

pub fn allow() -> Value {
    pre_tool_decision("allow", "harkroom: allowed for this turn")
}

/// 값이 없거나 못 풀면 `None`(부르는 쪽이 막는다).
pub fn spec_from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<GrokHookSpec> {
    let bytes = URL_SAFE_NO_PAD.decode(env(GROK_HOOK_SPEC_ENV)?).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let list = |k: &str| -> Option<Vec<String>> {
        v.get(k)?
            .as_array()?
            .iter()
            .map(|r| r.as_str().map(str::to_owned))
            .collect()
    };
    // 링크를 푼 경로로 견준다. 풀지 못하는 자리는 판정할 수 없다.
    let real = |p: &str| {
        Path::new(p)
            .is_absolute()
            .then(|| std::fs::canonicalize(p).ok())?
    };
    Some(GrokHookSpec {
        rules: list("rules")?,
        workspace: real(v.get("workspace")?.as_str()?)?,
        guarded: list("guarded")?
            .iter()
            .map(|p| real(p))
            .collect::<Option<_>>()?,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
}

pub fn decide(raw: &str, spec: &GrokHookSpec) -> Result<(), &'static str> {
    let input: Value = serde_json::from_str(raw).map_err(|_| LANE_HOOK_DENY_REASON)?;
    let tool = input["tool_name"].as_str().unwrap_or("");
    let args = input["tool_input"]
        .as_object()
        .ok_or(LANE_HOOK_DENY_REASON)?;
    // grok 이 긴 입력을 잘라 줬으면 못 본 칸이 있다.
    if input
        .get("toolInputTruncated")
        .is_some_and(|t| *t != Value::Bool(false))
    {
        return Err(LANE_HOOK_DENY_REASON);
    }
    // 셸 도구의 실행 폴더는 도구 칸이 아니라 여기에만 나타난다(2.0.31 실측). 상대 경로도 이 폴더에서 풀린다.
    let here = input["cwd"]
        .as_str()
        .and_then(|c| std::fs::canonicalize(c).ok());
    if here.as_deref() != Some(spec.workspace.as_path()) {
        return Err(SHELL_FIELD_REASON);
    }
    let file = |key, access| check_paths(args, Some(key), access, spec);
    match tool {
        "run_terminal_command" => shell(args, spec),
        "read_file" => file("target_file", Access::Read),
        "write" | "search_replace" | "Delete" => file("file_path", Access::Write),
        // 붙인 파일은 하위 에이전트가 읽는다.
        "spawn_subagent" => check_paths(args, None, Access::Read, spec),
        "list_dir" => {
            plain_pattern(args, "pattern")?;
            search(args, spec)
        }
        "grep" => {
            plain_pattern(args, "glob")?;
            search(args, spec)
        }
        "ListMcpResources" | "FetchMcpResource" => {
            let server = args.get("server").and_then(Value::as_str);
            if !server.is_some_and(|s| MCP_SERVERS.contains(&s)) {
                return Err(LANE_HOOK_DENY_REASON);
            }
            check_paths(args, None, Access::Write, spec)
        }
        _ if PLAIN_TOOLS.contains(&tool) => Ok(()),
        _ if mcp_allowed(tool) => Ok(()),
        _ => Err(LANE_HOOK_DENY_REASON),
    }
}

/// `<서버>__<도구>`. 서버 이름을 정확히 맞춘다 — 이름에 `__` 가 든 다른 서버가 우리 서버처럼 읽히지 않게 도구 이름의 `__` 도 막는다.
fn mcp_allowed(tool: &str) -> bool {
    tool.split_once("__").is_some_and(|(server, name)| {
        MCP_SERVERS.contains(&server)
            && !name.is_empty()
            && !name.contains("__")
            && !name.ends_with(MCP_DENIED)
    })
}

fn shell(args: &Map<String, Value>, spec: &GrokHookSpec) -> Result<(), &'static str> {
    if args
        .iter()
        .any(|(k, v)| !SHELL_FIELDS.contains(&k.as_str()) && !v.is_null())
    {
        return Err(SHELL_FIELD_REASON);
    }
    let command = args.get("command").and_then(Value::as_str);
    if lane_bash_allowed(&spec.rules, command) {
        return Ok(());
    }
    let has_meta = command.is_some_and(crate::hook_cli::has_shell_meta);
    Err(if has_meta {
        LANE_HOOK_SHELL_REASON
    } else {
        LANE_HOOK_DENY_REASON
    })
}

/// 찾기 꼴이 작업 폴더 밖을 가리키지 않는가.
fn plain_pattern(args: &Map<String, Value>, key: &str) -> Result<(), &'static str> {
    let ok = match args.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => {
            // `{..,a}/x` 처럼 묶음 안에 든 것도 본다.
            !s.contains("..") && !s.contains('~') && !s.split(['{', ',', '!']).any(is_rooted)
        }
        Some(_) => false,
    };
    ok.then_some(()).ok_or(PATH_REASON)
}

fn is_rooted(s: &str) -> bool {
    s.starts_with(['/', '\\'])
}

/// 이름이 경로 같은 칸을 모두 본다 — 이 판이 모르는 경로 칸이 늘어도 지나치지 않게. `must` 는 꼭 있어야 하는 칸이다.
fn check_paths(
    args: &Map<String, Value>,
    must: Option<&str>,
    access: Access,
    spec: &GrokHookSpec,
) -> Result<(), &'static str> {
    if must.is_some_and(|k| !args.get(k).is_some_and(Value::is_string)) {
        return Err(PATH_REASON);
    }
    for p in path_values(args) {
        check_path(p.as_str().ok_or(PATH_REASON)?, access, spec)?;
    }
    Ok(())
}

fn path_values(args: &Map<String, Value>) -> impl Iterator<Item = &Value> {
    args.iter()
        .filter(|(k, v)| {
            let low = k.to_lowercase();
            ["path", "file", "dir", "folder", "notebook", "root", "cwd"]
                .iter()
                .any(|w| low.contains(w))
                && !(v.is_null() || v.is_boolean() || v.is_number())
        })
        .flat_map(|(_, v)| {
            v.as_array()
                .map_or(std::slice::from_ref(v), Vec::as_slice)
                .iter()
        })
}

/// 찾기·목록은 폴더 아래의 링크를 따라간다(2.0.31 실측). 찾을 폴더에서 닿는 링크가 모두 작업 폴더 안에 머무는지 본다.
fn search(args: &Map<String, Value>, spec: &GrokHookSpec) -> Result<(), &'static str> {
    check_paths(args, None, Access::Read, spec)?;
    let mut roots = path_values(args)
        .map(|p| real_path(p.as_str()?, &spec.workspace))
        .collect::<Option<Vec<_>>>()
        .ok_or(PATH_REASON)?;
    if roots.is_empty() {
        roots.push(spec.workspace.clone());
    }
    links_stay_inside(roots, &spec.workspace, WALK_MAX)
}

fn links_stay_inside(
    mut todo: Vec<PathBuf>,
    workspace: &Path,
    max: usize,
) -> Result<(), &'static str> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let until = std::time::Instant::now() + WALK_TIME;
    let mut seen = std::collections::HashSet::new();
    let mut count = 0;
    while let Some(dir) = todo.pop() {
        // 안쪽 링크끼리 돌고 도는 것을 끊는다. 여기 오는 경로는 모두 링크를 푼 것이다.
        if !seen.insert(dir.clone()) {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            // 파일이거나 그 사이 사라졌다 — 그 아래에 링크가 없다.
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => continue,
            Err(_) => return Err(PATH_REASON),
        };
        for e in entries {
            count += 1;
            if count > max || std::time::Instant::now() > until {
                return Err(TOO_BIG_REASON);
            }
            let e = e.map_err(|_| PATH_REASON)?;
            let kind = e.file_type().map_err(|_| PATH_REASON)?;
            if kind.is_dir() {
                todo.push(e.path());
            } else if kind.is_symlink() {
                match std::fs::canonicalize(e.path()) {
                    // 링크 너머의 폴더에 또 밖으로 가는 링크가 있을 수 있다.
                    Ok(to) if to.starts_with(workspace) => todo.push(to),
                    Ok(_) => return Err(LINK_REASON),
                    // 끊긴 링크로는 읽을 것이 없다.
                    Err(e) if e.kind() == NotFound => {}
                    Err(_) => return Err(LINK_REASON),
                }
            }
        }
    }
    Ok(())
}

fn check_path(text: &str, access: Access, spec: &GrokHookSpec) -> Result<(), &'static str> {
    let real = real_path(text, &spec.workspace).ok_or(PATH_REASON)?;
    let inside = real
        .strip_prefix(&spec.workspace)
        .map_err(|_| PATH_REASON)?;
    if access == Access::Read {
        return Ok(());
    }
    let protected = inside.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        // `.git` 의 hook·설정은 승인된 git 명령이 실행한다.
        is_protected(&name) || name.eq_ignore_ascii_case(".git")
    });
    if protected || spec.guarded.iter().any(|g| real.starts_with(g)) {
        return Err(PROTECTED_REASON);
    }
    Ok(())
}

/// 링크를 모두 푼 경로. 아직 없는 파일은 있는 데까지 풀고 나머지를 붙인다. 풀 수 없으면 `None`.
fn real_path(text: &str, base: &Path) -> Option<PathBuf> {
    // `~`·`$` 는 grok 이 펼칠 수 있다.
    if text.is_empty()
        || text.starts_with(['~', '$'])
        || text.contains('\0')
        || text.contains("://")
    {
        return None;
    }
    let full = base.join(text);
    if full.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let mut at = full.as_path();
    let mut rest = Vec::new();
    loop {
        match std::fs::symlink_metadata(at) {
            Ok(_) => {
                // 끊긴 링크면 여기서 실패한다 — 그 너머에 쓰게 두지 않는다.
                let mut real = std::fs::canonicalize(at).ok()?;
                real.extend(rest.iter().rev());
                return Some(real);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                rest.push(at.file_name()?);
                at = at.parent()?;
            }
            Err(_) => return None,
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
