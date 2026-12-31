//! avcs 가 없는 기기의 작업 폴더 — 지정한 저장소의 git worktree 를 스레드마다 하나씩 만든다.
//!
//! - 왜 지정한 폴더에서 바로 돌지 않나: 스레드 여럿이 한 폴더를 같이 쓰면 서로의 파일을 덮어쓰고, 턴 준비가 작업 폴더의
//!   `.claude/settings*.json` 을 지우므로(`skills_sync::scrub_workspace_settings`) 사람의 설정이 사라진다.
//! - worktree 는 그 저장소의 지금 커밋(`HEAD`)에서 갈라진 detached 상태다. 커밋하지 않은 변경은 들어 있지 않다.
//! - git 으로 나눌 수 없는 폴더(저장소가 아님·커밋이 없음·커밋에 없는 하위 폴더·git 이 없음)는 [`Made::NotIsolable`] — 부르는 쪽이
//!   지정한 폴더를 그대로 쓴다. 그때는 [`keep_settings`] 로 지워질 설정의 사본을 먼저 남긴다.
//! - 안전선: 저장소 설정은 에이전트가 쓸 수 있는 자리다. 러너가 부르는 checkout 이 거기 적힌 명령을 실행하지 않도록 전역·시스템
//!   설정은 읽지 않고, hooks·fsmonitor·filter·설정 hook 을 인자로 끄고, 빠진 객체를 원격에서 받지 않는다. 설정은 폴더마다 다르게
//!   읽힐 수 있어, 파일을 꺼내기 전에 **꺼낼 그 worktree 안에서** 끌 이름을 읽는다([`check_out`]).
//! - `.git` 이 있는데 git 이 저장소로 못 읽으면 「나눌 수 없다」가 아니라 오류다 — 설정이 깨졌다고 격리를 풀지 않는다.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;

use crate::workdir_mark::{SAFE_GIT_ARGS, git_env};

/// 만들기는 한 번에 하나 — 같은 스레드의 두 턴(멘션·터미널)이 겹쳐 반쯤 꺼낸 폴더를 집지 않는다.
static MAKING: Mutex<()> = Mutex::new(());

/// 만들기 잠금 — 폴더를 턴에 내주거나 지우는 쪽이 쥔다.
pub(crate) fn making() -> std::sync::MutexGuard<'static, ()> {
    MAKING.lock().unwrap_or_else(|p| p.into_inner())
}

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

/// git 을 불러 성공한 출력만. 실패는 `what` 과 git 의 말을 담은 `Err`.
fn must(dir: &Path, off: &[String], args: &[&str], what: &str) -> Result<Output, String> {
    let o = git(dir, off, args).map_err(|e| format!("git 을 부르지 못했다: {e}"))?;
    if o.status.success() {
        Ok(o)
    } else {
        let said = String::from_utf8_lossy(&o.stderr);
        Err(format!("{what} 실패: {}", said.trim()))
    }
}

/// 지정한 폴더나 그 위에 `.git` 이 있는가(파일·링크 포함).
fn has_dot_git(dir: &Path) -> bool {
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    real.ancestors()
        .any(|d| std::fs::symlink_metadata(d.join(".git")).is_ok())
}

/// 빈 worktree 를 등록하고 → 그 안에서 읽히는 설정으로 끌 이름을 정하고 → 그 값으로 파일을 꺼낸다.
fn check_out(repo: &Path, dir: &Path) -> Result<(), String> {
    let off = switches_off(repo)?;
    let out = dir.to_string_lossy();
    // `-f` 한 번: 폴더만 지워지고 등록이 남은 자리를 다시 쓴다(잠긴 worktree 는 그래도 거절된다).
    let add = [
        "worktree",
        "add",
        "-f",
        "--no-checkout",
        "--detach",
        &out,
        "HEAD",
    ];
    must(repo, &off, &add, "git worktree add")?;
    let off = switches_off(dir)?;
    let reset = ["reset", "-q", "--hard", "--no-recurse-submodules"];
    must(dir, &off, &reset, "새 worktree 에 파일 꺼내기").map(|_| ())
}

fn remove_dir(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("만들다 만 {} 를 치우지 못했다: {e}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// `repo`(지정한 폴더)의 스레드용 worktree 를 `dir` 에 준비한다. 이미 있으면 그것을 쓴다.
pub fn thread_worktree(repo: &Path, dir: &Path) -> Result<Made, String> {
    let _one = making();
    crate::clone_cleanup::note_use_locked(dir)?;
    // 만드는 동안만 있는 표 — 도중에 러너가 죽으면 남아서, 다음 턴이 만들다 만 폴더를 완성된 것으로 집지 않는다.
    let mut making = dir.as_os_str().to_owned();
    making.push(".making");
    let making = PathBuf::from(making);
    if std::fs::symlink_metadata(&making).is_ok() {
        remove_dir(dir)?;
    }
    let exists = std::fs::symlink_metadata(dir).is_ok();
    let prefix = match git(repo, &[], &["rev-parse", "--show-prefix"]) {
        Ok(o) if o.status.success() => text(&o),
        Ok(o) if exists || has_dot_git(repo) => {
            return Err(format!(
                "{} 의 git 저장소를 읽지 못했다: {}",
                repo.display(),
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
        Err(e) if exists => return Err(format!("git 을 부르지 못했다: {e}")),
        _ => return Ok(Made::NotIsolable),
    };
    if !exists {
        // 지정한 폴더가 커밋에 들어 있는가 — 커밋이 없어도 여기서 걸린다.
        let probe = git(repo, &[], &["rev-parse", "--verify", "--quiet", "HEAD:./"]);
        if !matches!(&probe, Ok(o) if o.status.success()) {
            return Ok(Made::NotIsolable);
        }
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("{} 를 만들지 못했다: {e}", parent.display()))?;
        }
        std::fs::write(&making, "")
            .map_err(|e| format!("{} 를 쓰지 못했다: {e}", making.display()))?;
        if let Err(e) = check_out(repo, dir) {
            // 못 치우면 표가 남아 다음 턴이 치운다.
            if remove_dir(dir).is_ok() {
                let _ = std::fs::remove_file(&making);
            }
            return Err(e);
        }
        std::fs::remove_file(&making)
            .map_err(|e| format!("{} 를 지우지 못했다: {e}", making.display()))?;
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

/// 나만 읽는(0700) 폴더로 만든다 — 이미 있으면 권한을 맞춘다.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// 나만 읽는(0600) 새 파일로 베낀다 — 원본의 권한을 따르지 않는다.
fn private_copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut src = std::fs::File::open(from)?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::copy(&mut src, &mut o.open(to)?).map(|_| ())
}

/// 지정한 폴더를 그대로 쓰기 전에, 턴 준비가 지울 `.claude/settings*.json` 의 사본을 `keep` 아래에 남긴다. 있던 사본은 덮지 않고,
/// 같은 내용의 사본이 이미 있으면 더 만들지 않는다.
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
        // 설정에는 비밀이 들어 있을 수 있다.
        if let Some(all) = keep.parent() {
            private_dir(all).map_err(fail)?;
        }
        private_dir(keep).map_err(fail)?;
        let size = std::fs::metadata(&from).map_err(fail)?.len();
        // 우리가 남긴 사본은 늘 보통 파일이다 — 크기까지 같을 때만 읽어 견준다.
        let same = |p: &Path| {
            std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() == size)
                && matches!((std::fs::read(&from), std::fs::read(p)), (Ok(a), Ok(b)) if a == b)
        };
        if (0..)
            .map(|n| keep.join(format!("{name}.{n}")))
            .take_while(|p| std::fs::symlink_metadata(p).is_ok())
            .any(|p| same(&p))
        {
            continue;
        }
        let to = (0..)
            .map(|n| keep.join(format!("{name}.{n}")))
            .find(|p| std::fs::symlink_metadata(p).is_err())
            .expect("빈 번호는 늘 있다");
        private_copy(&from, &to).map_err(fail)?;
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
