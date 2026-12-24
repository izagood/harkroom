//! avcs 가 없는 기기의 작업 폴더 — 지정한 저장소의 git worktree 를 스레드마다 하나씩 만든다.
//!
//! - 왜 지정한 폴더에서 바로 돌지 않나: 스레드 여럿이 한 폴더를 같이 쓰면 서로의 파일을 덮어쓰고, 턴 준비가 작업 폴더의
//!   `.claude/settings*.json` 을 지우므로(`skills_sync::scrub_workspace_settings`) 사람의 설정이 사라진다.
//! - worktree 는 그 저장소의 지금 커밋(`HEAD`)에서 갈라진 detached 상태다. 커밋하지 않은 변경은 들어 있지 않다.
//! - git 으로 나눌 수 없는 폴더(저장소가 아님·커밋이 없음·커밋에 없는 하위 폴더·git 이 없음)는 [`Made::NotIsolable`] — 부르는 쪽이
//!   지정한 폴더를 그대로 쓴다. 그때는 [`keep_settings`] 로 지워질 설정의 사본을 먼저 남긴다.
//! - 안전선: 저장소 설정은 에이전트가 쓸 수 있는 자리다. 러너가 부르는 checkout 이 거기 적힌 명령을 실행하지 않도록 전역·시스템
//!   설정은 읽지 않고, hooks·fsmonitor·filter·설정 hook 을 인자로 끄고, 빠진 객체를 원격에서 받지 않는다.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;

use crate::workdir_mark::{SAFE_GIT_ARGS, git_env};

/// 만들기는 한 번에 하나 — 같은 스레드의 두 턴(멘션·터미널)이 겹쳐 반쯤 꺼낸 폴더를 집지 않는다.
static MAKING: Mutex<()> = Mutex::new(());

#[derive(Debug, PartialEq, Eq)]
pub enum Made {
    /// 이 폴더에서 돈다(지정한 폴더가 저장소의 하위 폴더면 worktree 안의 같은 하위 폴더).
    Dir(PathBuf),
    NotIsolable,
}

/// `Err` = 실행 자체를 못 했다(git 이 없음).
fn git(dir: &Path, off: &[String], args: &[&str]) -> std::io::Result<Output> {
    Command::new("git")
        .args(SAFE_GIT_ARGS)
        .args(off.iter().flat_map(|c| ["-c", c.as_str()]))
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(git_env())
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .output()
}

fn text(o: &Output) -> String {
    // 줄 끝만 뗀다 — 폴더 이름 끝의 빈칸은 이름이다.
    String::from_utf8_lossy(&o.stdout)
        .trim_end_matches(['\n', '\r'])
        .to_string()
}

/// 저장소 설정의 실행 칸(`filter.*`·`hook.*`)을 끄는 `-c` 값들. 설정을 못 읽거나 `-c` 로 적을 수 없는 이름이면 `Err`.
fn switches_off(repo: &Path) -> Result<Vec<String>, String> {
    let args = [
        "config",
        "-z",
        "--name-only",
        "--get-regexp",
        r"^(filter|hook)\.",
    ];
    let o = git(repo, &[], &args).map_err(|e| format!("git 을 부르지 못했다: {e}"))?;
    match o.status.code() {
        Some(1) => return Ok(Vec::new()),
        Some(0) => {}
        _ => return Err("저장소 설정을 읽지 못했다".into()),
    }
    let names = String::from_utf8(o.stdout).map_err(|_| "저장소 설정 이름을 읽지 못했다")?;
    let mut off = Vec::new();
    for name in names.split('\0').filter(|n| !n.is_empty()) {
        let Some((head, _)) = name.rsplit_once('.') else {
            continue;
        };
        if head.contains('=') {
            return Err("저장소 설정에 끌 수 없는 이름의 filter·hook 이 있다".into());
        }
        let more = if head.starts_with("filter.") {
            vec![
                format!("{head}.smudge="),
                format!("{head}.clean="),
                format!("{head}.process="),
                format!("{head}.required=false"),
            ]
        } else {
            vec![format!("{head}.enabled=false")]
        };
        for m in more {
            if !off.contains(&m) {
                off.push(m);
            }
        }
    }
    Ok(off)
}

/// `repo`(지정한 폴더)의 스레드용 worktree 를 `dir` 에 준비한다. 이미 있으면 그것을 쓴다.
pub fn thread_worktree(repo: &Path, dir: &Path) -> Result<Made, String> {
    let _one = MAKING.lock().unwrap_or_else(|p| p.into_inner());
    // 지정한 폴더가 커밋에 들어 있는가 — 저장소가 아니거나 커밋이 없어도 여기서 걸린다.
    let probe = git(repo, &[], &["rev-parse", "--verify", "--quiet", "HEAD:./"]);
    let exists = std::fs::symlink_metadata(dir).is_ok();
    if !exists && !matches!(&probe, Ok(o) if o.status.success()) {
        return Ok(Made::NotIsolable);
    }
    let prefix = git(repo, &[], &["rev-parse", "--show-prefix"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| text(&o))
        .ok_or("저장소 안의 자리를 읽지 못했다")?;
    if !exists {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("{} 를 만들지 못했다: {e}", parent.display()))?;
        }
        let off = switches_off(repo)?;
        let out = dir.to_string_lossy();
        // `-f` 한 번: 폴더만 지워지고 등록이 남은 자리를 다시 쓴다(잠긴 worktree 는 그래도 거절된다).
        let o = git(
            repo,
            &off,
            &["worktree", "add", "-f", "--detach", &out, "HEAD"],
        )
        .map_err(|e| format!("git 을 부르지 못했다: {e}"))?;
        if !o.status.success() {
            return Err(format!(
                "git worktree add 실패: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
    }
    let at = if prefix.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(prefix)
    };
    if !at.is_dir() {
        return Err(format!("{} 가 폴더가 아니다", at.display()));
    }
    Ok(Made::Dir(at))
}

/// 지정한 폴더를 그대로 쓰기 전에, 턴 준비가 지울 `.claude/settings*.json` 의 사본을 `keep` 아래에 남긴다. 있던 사본은 덮지 않는다.
/// 사본을 못 남기면 `Err` — 턴을 띄우지 않는다. `.claude` 가 링크면 링크만 지워지므로 남길 것이 없다.
pub fn keep_settings(repo: &Path, keep: &Path) -> Result<(), String> {
    let claude = repo.join(".claude");
    if !std::fs::symlink_metadata(&claude).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    for name in ["settings.json", "settings.local.json"] {
        let from = claude.join(name);
        if !from.is_file() {
            continue;
        }
        let fail = |e: std::io::Error| format!("{} 의 사본을 남기지 못했다: {e}", from.display());
        std::fs::create_dir_all(keep).map_err(fail)?;
        let to = (0..)
            .map(|n| keep.join(format!("{name}.{n}")))
            .find(|p| std::fs::symlink_metadata(p).is_err())
            .expect("빈 번호는 늘 있다");
        std::fs::copy(&from, &to).map_err(fail)?;
        eprintln!(
            "[workspace] {} 은 이 턴이 지운다 — 사본: {}",
            from.display(),
            to.display()
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "workspace_git_tests.rs"]
mod tests;
