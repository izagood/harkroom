//! 작업 폴더의 저장소를 샌드박스에서 읽는 길(`harkroom-operator box-git`)과, 그것을 새 폴더로 가져오는 길(`box-git-build`).
//!
//! 이 기기에서 샌드박스를 쓴 적이 있을 때만 쓴다([`harkroom_os::boxes::used`]). 그때는 샌드박스가 안 떠도 밖에서 대신 읽지 않는다.
//! 쓴 적이 없는 기기와 리눅스가 아닌 기기는 전처럼 git 을 바로 부른다.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

/// 호출 하나의 시한. 오퍼레이터도 이보다 오래 돌리지 않는다.
pub const LIMIT: Duration = Duration::from_secs(60);
/// 읽지 못했을 때의 종료 코드.
pub const FAILED: i32 = 125;

static OPERATOR: OnceLock<PathBuf> = OnceLock::new();

/// 오퍼레이터 실행 파일을 정한다(러너 기동).
pub fn install(operator: PathBuf) {
    let _ = OPERATOR.set(operator);
}

pub(crate) fn operator_path() -> Option<PathBuf> {
    OPERATOR.get().cloned()
}

#[cfg(test)]
thread_local! {
    /// 시험에서 이 스레드의 호출을 이 프로그램으로 보낸다.
    pub(crate) static FORCED: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// 샌드박스로 읽어야 하면 그 프로그램. 어느 것인지 모르면 뜨지 못하는 이름을 준다 — 읽기가 실패한다.
fn program() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(p) = FORCED.with_borrow(Clone::clone) {
        return Some(p);
    }
    #[cfg(target_os = "linux")]
    if harkroom_os::boxes::used() {
        return Some(
            OPERATOR
                .get()
                .cloned()
                .unwrap_or_else(|| "/dev/null".into()),
        );
    }
    None
}

/// 샌드박스를 쓰는 기기인가.
pub fn needed() -> bool {
    program().is_some()
}

/// `dir` 의 저장소를 샌드박스에서 읽는 명령. 샌드박스를 쓰지 않는 기기면 `None`.
pub fn command<S: AsRef<OsStr>>(
    dir: &Path,
    limit: Duration,
    args: impl IntoIterator<Item = S>,
) -> Option<Command> {
    let mut c = operator()?;
    c.arg("box-git")
        .arg(limit.as_millis().to_string())
        .arg(dir)
        .args(args)
        .stderr(Stdio::null());
    Some(c)
}

/// 새로 만드는 폴더 `dir` 에서 git 을 돌리는 명령(`box-git-build`). 쓸 수 있는 곳은 `dir` 뿐이고, `from` 은 가져올 저장소다.
/// git 의 오류 글은 표준 오류로 온다. 샌드박스를 쓰지 않는 기기면 `None`.
pub fn build<S: AsRef<OsStr>>(
    dir: &Path,
    from: Option<&Path>,
    limit: Duration,
    args: impl IntoIterator<Item = S>,
) -> Option<Command> {
    let mut c = operator()?;
    c.arg("box-git-build")
        .arg(limit.as_millis().to_string())
        .arg(dir)
        .arg(from.unwrap_or(Path::new("")))
        .args(args);
    Some(c)
}

/// 환경 변수는 홈을 찾는 데 드는 것만 준다.
fn operator() -> Option<Command> {
    let mut c = Command::new(program()?);
    c.env_clear();
    for k in ["HOME", "USER", "LOGNAME"] {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    c.current_dir("/").stdin(Stdio::null());
    Some(c)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{cleanup_report::git_worktree_paths, workdir_mark};
    use std::os::unix::fs::PermissionsExt;

    /// 이 스레드의 호출을 `sh` 글로 보낸다. 글은 인자를 `$D/asked` 에 적고 시작한다.
    fn with(name: &str, script: &str, f: impl FnOnce(&Path)) {
        let d = std::env::temp_dir().join(format!("hk-box-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("repo")).unwrap();
        let p = d.join("operator");
        let text = format!(
            "#!/bin/sh\n{{ echo \"$@\"; env; }} >>'{}/asked'\n{script}\n",
            d.display()
        );
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        FORCED.set(Some(p));
        f(&d);
        FORCED.set(None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reads_go_to_the_operator_without_our_environment() {
        with("asks", "echo worktree /a/b", |d| {
            let dir = d.join("repo");
            assert_eq!(git_worktree_paths(&dir), ["/a/b"]);
            let asked = std::fs::read_to_string(d.join("asked")).unwrap();
            let want = format!("box-git 60000 {} worktree list --porcelain", dir.display());
            assert_eq!(asked.lines().next(), Some(want.as_str()));
            assert!(!asked.contains("CARGO_"), "{asked}");
        });
    }

    #[test]
    fn a_folder_that_could_not_be_read_is_unknown_and_not_absent() {
        with("failed", "exit 125", |d| {
            assert_eq!(workdir_mark::mark(&[d.join("repo")]), None);
            assert!(workdir_mark::has_runnable_git_config(&d.join("repo")));
            assert!(workdir_mark::mark(&[d.join("none")]).is_some());
        });
        with("not-a-repo", "exit 128", |d| {
            assert!(workdir_mark::mark(&[d.join("repo")]).is_some());
        });
        with("gone", "", |d| {
            std::fs::remove_file(d.join("operator")).unwrap();
            assert_eq!(workdir_mark::mark(&[d.join("repo")]), None);
        });
    }
}
