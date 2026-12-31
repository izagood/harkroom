//! 막는 hook 을 거는 턴이 시작할 때 본 스킬·하위 에이전트 정의 — 아직 아무 턴도 쓰지 않는다.
//!
//! 읽지 못했거나 아는 꼴이 아니면 모두 쓰지 못하는 쪽으로 답한다. 도는 동안 바뀐 정의는 `ConfigChange` hook 이 막는다
//! (`turn_rules::with_look_hook`).

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::Value;

use crate::workspace_trust::{ACCOUNT_SETTINGS_KEEP_KEYS, scrub_account_permission_settings};

/// 이 턴에 부르게 둘 것.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// 부르게 둘 스킬 이름(명령 파일 포함).
    pub skills: Vec<String>,
    /// 하위 에이전트를 부르게 둘까.
    pub agents: bool,
}

/// 한 턴에 읽는 정의 파일·폴더 수의 상한.
const SEEN_MAX: usize = 4_000;
const DEPTH_MAX: usize = 16;
const FILE_MAX: u64 = 1024 * 1024;
/// hook 명령에 싣는 이름([`encode_names`])의 상한(바이트).
const NAMES_MAX: usize = 16 * 1024;

/// 이 폴더로는 막는 턴을 띄우지 않는다. 폴더는 지우거나 옮기지 않는다 — 사람이 둔 것일 수 있고, 계정 폴더는 다른 턴도 쓴다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// 받을 수 없는 스킬 폴더나 설정 파일.
    pub at: PathBuf,
}

/// 풀 계정으로 막는 턴을 띄우기 전에 — 계정 설정을 허용 목록만 남기고, 남은 것을 다시 읽어 [`check`] 한다.
/// 사람이 평소 쓰는 설정(`~/.claude`)에는 부르지 않는다. 그때는 고치지 않는 [`check`] 만 쓴다.
pub fn prepare(workspace: &Path, pool_dir: &Path) -> Result<Checked, Refused> {
    scrub_account_permission_settings(pool_dir).map_err(|_| Refused {
        at: pool_dir.to_path_buf(),
    })?;
    check(workspace, pool_dir)
}

/// 작업 폴더와 그 위의 `.claude`, 계정 설정 폴더의 정의를 본다. 하나라도 받을 수 없으면 아무것도 부르게 두지 않고,
/// 턴을 띄우면 안 되는 폴더가 있으면 거절한다.
pub fn check(workspace: &Path, config_dir: &Path) -> Result<Checked, Refused> {
    // 하네스가 플러그인으로도 읽는 곳은 이 둘뿐이다(위 폴더의 것은 스킬로만 읽는다).
    for root in [&workspace.join(".claude"), config_dir] {
        only_skills(&root.join("skills"))?;
    }
    for name in SETTINGS {
        // 작업 폴더의 것은 턴 준비가 이미 치웠어야 한다.
        let at = workspace.join(".claude").join(name);
        if !missing(&at) {
            return Err(Refused { at });
        }
        let at = config_dir.join(name);
        if !missing(&at) && !settled(&at) {
            return Err(Refused { at });
        }
    }
    Ok(definitions(workspace, config_dir))
}

const SETTINGS: [&str; 2] = ["settings.json", "settings.local.json"];

/// 없는 것이 분명한가. 끊긴 링크와 볼 수 없는 것은 있는 것이다.
fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

/// 링크가 아닌 파일이고, 허용 목록의 키만 있고, 켜 둔 플러그인이 없는가.
fn settled(path: &Path) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= FILE_MAX) {
        return false;
    }
    let Some(Value::Object(keys)) = fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
    else {
        return false;
    };
    keys.keys()
        .all(|k| ACCOUNT_SETTINGS_KEEP_KEYS.contains(&k.as_str()))
        && match keys.get("enabledPlugins") {
            None => true,
            Some(Value::Object(plugins)) => plugins.values().all(|on| *on == Value::Bool(false)),
            Some(_) => false,
        }
}

/// 바로 아래 폴더가 모두 플러그인이 아닌 보통 스킬인가. 확인하지 못한 것도 거절한다.
fn only_skills(dir: &Path) -> Result<(), Refused> {
    let refused = |at: &Path| Refused {
        at: at.to_path_buf(),
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(refused(dir)),
    };
    for (seen, entry) in entries.enumerate() {
        let path = entry.map_err(|_| refused(dir))?.path();
        if seen >= SEEN_MAX {
            return Err(refused(dir));
        }
        match fs::symlink_metadata(path.join(".claude-plugin")) {
            // 없거나, 폴더가 아닌 것.
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            _ => return Err(refused(&path)),
        }
    }
    Ok(())
}

fn definitions(workspace: &Path, config_dir: &Path) -> Checked {
    let mut roots: Vec<PathBuf> = workspace.ancestors().map(|d| d.join(".claude")).collect();
    roots.push(config_dir.to_path_buf());
    let mut left = SEEN_MAX;
    let mut skills = BTreeSet::new();
    for root in &roots {
        for kind in ["skills", "commands", "agents"] {
            if !all_plain(&root.join(kind), kind == "skills", 0, &mut left) {
                return Checked::default();
            }
        }
        skills.extend(names(&root.join("skills"), |p| {
            p.join("SKILL.md").is_file().then(|| p.file_name())?
        }));
        skills.extend(names(&root.join("commands"), |p| {
            (p.extension()? == "md" && p.is_file()).then(|| p.file_stem())?
        }));
    }
    let skills: Vec<String> = skills.into_iter().collect();
    if encode_names(&skills).len() > NAMES_MAX {
        return Checked::default();
    }
    Checked {
        skills,
        agents: true,
    }
}

fn names(dir: &Path, name: impl Fn(&Path) -> Option<&std::ffi::OsStr>) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| Some(name(&e.path())?.to_str()?.to_owned()))
        .collect()
}

/// 그 아래의 정의가 모두 [`plain`] 인가. 스킬은 `SKILL.md` 만, 그 밖은 `.md` 모두가 정의다. 없는 폴더는 참이다. 링크는 따라간다 — 하네스도 따라간다.
fn all_plain(path: &Path, skills: bool, depth: usize, left: &mut usize) -> bool {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        // 없는 것과 끊긴 링크는 하네스도 읽지 못한다.
        Err(e) => return e.kind() == ErrorKind::NotFound,
    };
    if *left == 0 || depth > DEPTH_MAX {
        return false;
    }
    *left -= 1;
    if meta.is_dir() {
        return fs::read_dir(path).is_ok_and(|entries| {
            entries
                .into_iter()
                .all(|e| e.is_ok_and(|e| all_plain(&e.path(), skills, depth + 1, left)))
        });
    }
    let ends = |tail: &str| {
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(tail))
    };
    if !ends(if skills { "skill.md" } else { ".md" }) {
        return true;
    }
    meta.is_file() && meta.len() <= FILE_MAX && fs::read_to_string(path).is_ok_and(|t| plain(&t))
}

/// 따로 프로세스를 띄우는 머리말 키.
const STARTS_PROCESS: [&str; 2] = ["hooks", "mcpservers"];

/// 머리말이 없거나, 맨 바깥 키가 모두 따옴표 없는 보통 이름이고 [`STARTS_PROCESS`] 가 아닌가.
fn plain(text: &str) -> bool {
    let text = text.trim_start_matches(|c: char| c == '\u{feff}' || c.is_whitespace());
    let text = text.replace("\r\n", "\n");
    let mut lines = text.split('\n');
    if !lines.next().is_some_and(|l| l.starts_with("---")) {
        return true;
    }
    let mut keyed = false;
    for line in lines {
        if line == "---" {
            return true;
        }
        // YAML 이 줄바꿈으로 볼 수 있는 다른 글자.
        if line.contains(['\r', '\u{85}', '\u{2028}', '\u{2029}']) {
            return false;
        }
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        // 첫 키가 줄 머리에 있으면, 들여 쓴 줄과 목록은 그 키의 값이다.
        if keyed && (line.starts_with([' ', '\t']) || line.starts_with("- ")) {
            continue;
        }
        match key(line) {
            Some(k) if !STARTS_PROCESS.contains(&k.to_ascii_lowercase().as_str()) => keyed = true,
            _ => return false,
        }
    }
    // 닫히지 않은 머리말.
    false
}

/// `이름:` 뒤가 공백이거나 줄 끝인 줄의 이름.
fn key(line: &str) -> Option<&str> {
    let (k, rest) = line.split_once(':')?;
    let word = k.starts_with(|c: char| c.is_ascii_alphabetic())
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    (word && (rest.is_empty() || rest.starts_with([' ', '\t']))).then_some(k)
}

/// 오퍼레이터의 `hook_cli::decode_guard_skills` 가 읽는 꼴.
pub fn encode_names(names: &[String]) -> String {
    let body = serde_json::to_string(names).expect("문자열 배열");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
}

#[cfg(test)]
#[path = "turn_guard_tests.rs"]
mod tests;
