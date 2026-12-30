//! API 키 연결(전용 제공사 경로) 턴의 작업 폴더 검사 — TS 정본 `packages/agent/src/laneWorkspaceGuard.ts`(security, 2026-10-23).
//!
//! 작업 폴더의 몇몇 이름은 **다음 턴**의 지시·도구·플러그인을 바꾼다(`.claude/`·`.opencode/`·`.codex/`·`CLAUDE.md`·`AGENTS.md`·
//! `.mcp.json`·`opencode.json[c]`·`kilo.json[c]`·`.kilo/`·`.kilocoderules`). 권한 표의 이름 맞추기만으로는 다 닫히지 않는다 — 그래서
//! 하네스를 띄우기 **전에** 폴더를 훑어, 그런 이름이 (대소문자를 가리지 않고) 우리 것이 아닌 꼴로 있으면 그 턴을 띄우지 않는다.
//! 사람의 파일일 수 있으니 지우지 않는다(fail-closed).
//!
//! TS 와 다른 점(둘 다 더 닫힌 쪽):
//! - 러너 스킬 폴더 안 `skills/` 를 lstat 으로 디렉터리라 본 뒤 읽지 못하면 TS 는 빈 목록(=우리 것)으로 넘어갔다. 여기서는 걸린 것으로 본다.
//! - 링크 대상 비교는 경로 글자 그대로(바이트) 맞춘다. TS 는 `join` 으로 `skillsDir` 쪽만 정규화했다 — 러너가 넘기는 값은 이미 정규형이다.

use std::fs;
use std::path::{Path, PathBuf};

/// 다음 턴을 바꾸는 이름(소문자). 대소문자를 가리지 않고 맞춘다.
const PROTECTED_NAMES: &[&str] = &[
    // `.codex`: codex 프로젝트 설정 폴더(security F1). 러너는 여기 아무것도 깔지 않는다.
    ".claude",
    ".opencode",
    ".agents",
    ".codex",
    "claude.md",
    "claude.local.md",
    "agents.md",
    "context.md",
    ".mcp.json",
    "opencode.json",
    "opencode.jsonc",
    // kilo 프로젝트 설정·지시 이름(7.8.17 실측 — 이 이름들이 읽혔다).
    "kilo.json",
    "kilo.jsonc",
    ".kilo",
    ".kilocode",
    ".kilocoderules",
];

/// 러너가 스스로 까는 자리(`sync_skills`): `<이름>/skills/<slug>` 링크만 들어 있으면 우리 것이다. 이름은 글자 그대로 맞춘다.
const RUNNER_SKILL_DIRS: &[&str] = &[".claude", ".agents"];

/// `.claude` 안에서 **비어 있는 진짜 폴더**일 때만 넘기는 이름(글자 그대로). claude 의 linux 키 격리(bwrap) 샌드박스가 기동 때
/// 쓰기 금지 자리로 빈 폴더를 만들고 남긴다 — 빈 폴더는 다음 턴의 지시·도구를 바꾸지 못한다. 안에 무엇이 있거나 링크·파일이면 걸린다.
/// `.cc-writes` 는 API 키 턴이 Bash 를 실행할 때 claude 가 남기는 빈 폴더다(2.1.358 실측) — 없으면 그 스레드의 다음 API 키 턴이 계속 막힌다.
const SANDBOX_EMPTY_DIRS: &[&str] = &["agents", "commands", "hooks", ".cc-writes"];

/// claude 의 linux 키 격리(bwrap)가 Bash 를 돌리는 동안 읽기 금지 자리로 만드는 **0바이트 파일**(글자 그대로, 2.1.358 실측). 작업 폴더와
/// 그 위 폴더마다 생기고 명령이 끝나면 사라지지만, claude 가 SIGKILL 로 죽으면 남는다. 위 폴더는 다른 턴·다른 에이전트와 함께
/// 써서, 막으면 명령 하나가 그 기기의 API 키 턴을 모두 세운다. 0바이트 파일은 없는 것과 같다 — 다음 턴의 지시·도구를 바꾸지 못한다.
const SANDBOX_EMPTY_FILE: &str = ".mcp.json";

/// 명령이 겹치면 **위 폴더**의 `.claude` 안에 생기는 0바이트 파일(글자 그대로, 2.1.358 실측). 작업 폴더의 `.claude` 에는 생기지 않는다.
const SANDBOX_PARENT_CLAUDE_FILES: &[&str] = &[
    "agents",
    "commands",
    "hooks",
    "launch.json",
    "loop.md",
    "output-styles",
    "routines",
    "scheduled_tasks.json",
    "settings.json",
    "settings.local.json",
    "skills",
    "workflows",
];

/// 로그에 싣는 하위 이름의 상한 — 이름은 턴이 지을 수 있는 글자라 개수·길이를 묶는다.
const MAX_LOGGED_NAMES: usize = 5;
const MAX_LOGGED_NAME_CHARS: usize = 64;

/// 사람 홈 바로 그 자리에서 보는 이름 — 하네스가 위로 거슬러 읽는 **프로젝트** 설정 파일만이다. `~/.claude`·`~/.agents`·`~/.codex`
/// 같은 전역 자리는 늘 있어서(사람의 것) 걸면 모든 턴이 서고, 그쪽은 홈 표지 자리·스위치가 맡는다.
const HOME_PROJECT_NAMES: &[&str] = &[
    "opencode.json",
    "opencode.jsonc",
    "kilo.json",
    "kilo.jsonc",
    ".kilocoderules",
];

/// 홈의 하네스 설치 폴더 — 설치 파일만 허용한다(그 밖의 이름이 있으면 걸린다).
const HOME_INSTALL_DIRS: &[&str] = &[".opencode", ".kilo", ".kilocode"];
const HOME_INSTALL_ALLOWED: &[&str] = &[
    "bin",
    "node_modules",
    "package.json",
    "package-lock.json",
    "bun.lock",
    ".gitignore",
];

/// 못 읽은 자리의 표지 — TS 와 같은 글자.
pub const UNREADABLE: &str = "(unreadable)";

/// 폴더의 이름들. 못 읽으면 `None`.
fn names_of(dir: &Path) -> Option<Vec<String>> {
    let rd = fs::read_dir(dir).ok()?;
    let mut out = Vec::new();
    for e in rd {
        out.push(e.ok()?.file_name().to_string_lossy().into_owned());
    }
    Some(out)
}

fn is_protected(lower: &str) -> bool {
    PROTECTED_NAMES.contains(&lower)
}

/// 링크가 아닌 폴더이고 안이 비었다(못 읽으면 아니다).
fn is_empty_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) && names_of(p).is_some_and(|n| n.is_empty())
}

/// 링크가 아닌 0바이트 일반 파일이다. 다른 이름과 이어진 것(하드 링크)은 그쪽으로 내용이 들어올 수 있어 아니라고 본다.
/// 목록을 읽은 뒤 사라졌으면 없는 것이니 참이다(격리 장치는 명령이 끝나면 지운다). 그 밖에 못 읽으면 거짓이다.
fn is_empty_file_or_gone(p: &Path) -> bool {
    match fs::symlink_metadata(p) {
        Ok(m) => m.is_file() && m.len() == 0 && has_one_link(&m),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

#[cfg(unix)]
fn has_one_link(m: &fs::Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(m) == 1
}

/// 격리 장치(bwrap)는 linux 에만 있다 — 링크 수를 못 재는 OS 에서는 넘기지 않는다.
#[cfg(not(unix))]
fn has_one_link(_: &fs::Metadata) -> bool {
    false
}

/// 위 폴더의 `name` 이 claude 격리 장치가 만든 빈 자리인가 — 0바이트 `.mcp.json`, 또는 비었거나 [`SANDBOX_PARENT_CLAUDE_FILES`] 의
/// 0바이트 파일만 든 진짜 `.claude` 폴더. 이름은 글자 그대로 맞춘다.
fn is_sandbox_placeholder_in_parent(dir: &Path, name: &str) -> bool {
    let p = dir.join(name);
    if name == SANDBOX_EMPTY_FILE {
        return is_empty_file_or_gone(&p);
    }
    if name != ".claude" {
        return false;
    }
    match fs::symlink_metadata(&p) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return false,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    }
    names_of(&p).is_some_and(|inside| {
        inside.iter().all(|n| {
            SANDBOX_PARENT_CLAUDE_FILES.contains(&n.as_str()) && is_empty_file_or_gone(&p.join(n))
        })
    })
}

/// 로그 한 줄에 실을 이름 — 줄바꿈·제어 글자는 풀어 적어 로그 줄을 꾸며 내지 못하게 하고, 길면 자른다.
fn log_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .take(MAX_LOGGED_NAME_CHARS)
        .flat_map(char::escape_debug)
        .collect();
    if name.chars().count() > MAX_LOGGED_NAME_CHARS {
        out.push('…');
    }
    out
}

/// 러너 스킬 폴더(`.claude`·`.agents`) 안에서 우리 것이 아닌 자리 — `dir` 기준 상대 이름(`rules`·`skills/x`). 우리 것뿐이면 빈 목록이다.
/// 빈 글자는 `dir` 자신이 걸렸다는 뜻이다(링크·파일). 이름만 들고 파일 내용은 읽지 않는다.
fn foreign_entries(dir: &Path, skills_dir: &Path, allow_sandbox_empty: bool) -> Vec<String> {
    let is_real_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    if !is_real_dir(dir) {
        return vec![String::new()];
    }
    let Some(top) = names_of(dir) else {
        return vec![UNREADABLE.to_string()];
    };
    let mut out: Vec<String> = top
        .iter()
        .filter(|n| n.as_str() != "skills")
        .filter(|n| {
            !(allow_sandbox_empty
                && SANDBOX_EMPTY_DIRS.contains(&n.as_str())
                && is_empty_real_dir(&dir.join(n)))
        })
        .map(|n| log_name(n))
        .collect();
    if top.iter().any(|n| n == "skills") {
        let skills = dir.join("skills");
        if !is_real_dir(&skills) {
            out.push("skills".to_string());
        } else if let Some(entries) = names_of(&skills) {
            out.extend(
                entries
                    .iter()
                    .filter(|name| !is_runner_skill_link(&skills.join(name), skills_dir, name))
                    .map(|name| format!("skills/{}", log_name(name))),
            );
        } else {
            // TS 는 여기서 못 읽으면 빈 목록(=통과)이었다 — 걸린 것으로 본다(머리말).
            out.push(format!("skills/{UNREADABLE}"));
        }
    }
    out.sort();
    out
}

/// `sync_skills` 가 만드는 꼴(`<skillsDir>/<slug>`) 그대로인 링크만 우리 것이다 — 앞머리 비교는 형제 폴더·`..` 를 통과시킨다.
fn is_runner_skill_link(p: &Path, skills_dir: &Path, name: &str) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
        && fs::read_link(p).is_ok_and(|t| t.as_os_str() == skills_dir.join(name).as_os_str())
}

/// 걸린 하위 이름을 `<폴더>/<하위>` 로 적는다. 많으면 앞의 몇 개와 나머지 개수만.
fn label_foreign(name: &str, foreign: &[String]) -> Vec<String> {
    let mut out: Vec<String> = foreign
        .iter()
        .take(MAX_LOGGED_NAMES)
        .map(|f| {
            if f.is_empty() {
                name.to_string()
            } else {
                format!("{name}/{f}")
            }
        })
        .collect();
    if foreign.len() > MAX_LOGGED_NAMES {
        out.push(format!("{name}/(+{})", foreign.len() - MAX_LOGGED_NAMES));
    }
    out
}

/// TS `laneWorkspaceViolations` — 작업 폴더 맨 위에서 다음 턴을 바꾸는 이름 중 우리 것이 아닌 것(없으면 빈 목록, 정렬).
/// 러너 스킬 폴더(`.claude`·`.agents`)는 실제로 걸린 하위 이름까지 적는다(`.claude/rules`) — 로컬 로그에서 까닭을 바로 보려는 것이다.
/// `skills_dir` 은 러너 상태의 스킬 디렉터리(`runner_skills_dir`) — 그곳을 가리키는 링크만 우리 것으로 본다.
pub fn lane_workspace_violations(workspace_dir: &Path, skills_dir: &Path) -> Vec<String> {
    // 못 읽으면 걸린 것으로 본다(fail-closed) — 빈 목록으로 두면 검사 없이 턴이 뜬다.
    let Some(names) = names_of(workspace_dir) else {
        return vec![UNREADABLE.to_string()];
    };
    let mut out: Vec<String> = names
        .into_iter()
        .filter(|name| is_protected(&name.to_lowercase()))
        .filter(|name| {
            !(name == SANDBOX_EMPTY_FILE && is_empty_file_or_gone(&workspace_dir.join(name)))
        })
        .flat_map(|name| {
            if !RUNNER_SKILL_DIRS.contains(&name.as_str()) {
                return vec![name];
            }
            let foreign =
                foreign_entries(&workspace_dir.join(&name), skills_dir, name == ".claude");
            label_foreign(&name, &foreign)
        })
        .collect();
    out.sort();
    out
}

fn label_join(label: &Path, parts: &[&str]) -> String {
    let mut p = PathBuf::from(label);
    for s in parts {
        p.push(s);
    }
    p.to_string_lossy().into_owned()
}

/// TS `laneParentViolations` — 작업 폴더의 **부모 사슬**(바로 위부터 `home` 까지)에서 다음 턴을 바꾸는 이름(security G3, 2026-10-25).
///
/// 하네스 판과 무관한 검사다 — 프로젝트 설정 끄기 스위치가 새 판에서 조용히 안 먹어도 위 폴더에 심은 것이 없으면 구멍이 열리지 않는다.
/// 하네스는 실제 경로로 거슬러 오르므로 두 경로 다 `canonicalize` 로 풀고 시작한다. `home` 밖의 작업 폴더는 보지 않는다.
/// claude 격리 장치가 만든 빈 자리는 넘긴다([`is_sandbox_placeholder_in_parent`]).
/// 못 읽은 것은 걸린 것으로 본다(fail-closed). 찾은 것은 `home` 기준 상대 경로(홈 자리는 `~/…`)로, 정렬해 돌려준다.
pub fn lane_parent_violations(workspace_dir: &Path, home: &Path) -> Vec<String> {
    let (Ok(real_ws), Ok(real_home)) = (fs::canonicalize(workspace_dir), fs::canonicalize(home))
    else {
        return vec![UNREADABLE.to_string()];
    };
    let mut out = Vec::new();
    let under_home = |p: &Path| p != real_home && p.starts_with(&real_home);
    if !under_home(&real_ws) {
        return out;
    }
    let mut dir = real_ws.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        let at_home = d == real_home;
        let label = match d.strip_prefix(&real_home) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
            _ => PathBuf::from("~"),
        };
        let Some(names) = names_of(&d) else {
            out.push(label_join(&label, &[UNREADABLE]));
            break;
        };
        for name in &names {
            let lower = name.to_lowercase();
            if !at_home {
                if is_protected(&lower) && !is_sandbox_placeholder_in_parent(&d, name) {
                    out.push(label_join(&label, &[name]));
                }
            } else if HOME_PROJECT_NAMES.contains(&lower.as_str()) {
                out.push(label_join(&label, &[name]));
            } else if HOME_INSTALL_DIRS.contains(&lower.as_str()) {
                // 홈의 하네스 설치 폴더는 설치 파일만 허용한다.
                match names_of(&d.join(name)) {
                    None => out.push(label_join(&label, &[name])),
                    Some(inside) => out.extend(
                        inside
                            .iter()
                            .filter(|n| !HOME_INSTALL_ALLOWED.contains(&n.as_str()))
                            .map(|n| label_join(&label, &[name, n])),
                    ),
                }
            }
        }
        if at_home || !under_home(&d) {
            break;
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    out.sort();
    out
}

#[cfg(test)]
#[path = "lane_guard_tests.rs"]
mod tests;
