//! avcs 가 없는 기기의 작업 폴더 — 지정한 저장소의 git worktree 를 스레드마다 하나씩 만든다(스위치를 켜면 복제 —
//! [`crate::thread_clone`]).
//!
//! - 왜 지정한 폴더에서 바로 돌지 않나: 스레드 여럿이 한 폴더를 같이 쓰면 서로의 파일을 덮어쓰고, 턴 준비가 작업 폴더의
//!   `.claude/settings*.json` 을 지우므로(`skills_sync::scrub_workspace_settings`) 사람의 설정이 사라진다.
//! - worktree 는 그 저장소의 지금 커밋(`HEAD`)에서 갈라진 detached 상태다. 커밋하지 않은 변경은 들어 있지 않다.
//! - git 으로 나눌 수 없는 폴더(저장소가 아님·커밋이 없음·커밋에 없는 하위 폴더·git 이 없음)는 [`Made::NotIsolable`] — 부르는 쪽이
//!   지정한 폴더를 그대로 쓴다. 지워질 설정의 사본은 설정을 지우기 직전에 [`keep_settings`] 로 남긴다.
//! - 안전선: 저장소 설정은 에이전트가 쓸 수 있는 자리다. 러너가 부르는 checkout 이 거기 적힌 명령을 실행하지 않도록 전역·시스템
//!   설정은 읽지 않고, hooks·fsmonitor·filter·설정 hook 을 인자로 끄고, 빠진 객체를 원격에서 받지 않는다. 설정은 폴더마다 다르게
//!   읽힐 수 있어, 파일을 꺼내기 전에 **꺼낼 그 worktree 안에서** 끌 이름을 읽는다([`check_out`]).
//! - `.git` 이 있는데 git 이 저장소로 못 읽으면 「나눌 수 없다」가 아니라 오류다 — 설정이 깨졌다고 격리를 풀지 않는다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Condvar, Mutex};

use crate::workdir_mark::{SAFE_GIT_ARGS, git_env};

/// 지금 만들거나 내주거나 지우는 중인 스레드 폴더.
static MAKING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static MADE: Condvar = Condvar::new();
/// 한 저장소에 worktree 를 등록하는 일은 겹치지 않게 한다.
static WORKTREES: Mutex<()> = Mutex::new(());

/// 폴더 하나의 만들기 잠금. 떨어지면 푼다.
pub(crate) struct Making(PathBuf);

impl Drop for Making {
    fn drop(&mut self) {
        let mut all = MAKING.lock().unwrap_or_else(|p| p.into_inner());
        all.remove(&self.0);
        MADE.notify_all();
    }
}

/// 만들기 잠금 — 스레드 폴더 `root` 를 턴에 내주거나 지우는 쪽이 쥔다. 같은 폴더는 한 번에 하나라, 같은 스레드의 두 턴(멘션·터미널)이
/// 겹쳐 반쯤 꺼낸 폴더를 집지 않는다. 다른 폴더는 기다리지 않는다.
pub(crate) fn making(root: &Path) -> Making {
    let all = MAKING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = MADE
        .wait_while(all, |all| all.contains(root))
        .unwrap_or_else(|p| p.into_inner());
    all.insert(root.to_path_buf());
    Making(root.to_path_buf())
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

/// 지정한 저장소에 묻는다. `boxed` 면 샌드박스에서 읽는다.
fn ask(repo: &Path, boxed: bool, args: &[&str]) -> std::io::Result<Output> {
    let c = boxed.then(|| crate::box_git::command(repo, crate::box_git::LIMIT, args));
    match c.flatten() {
        Some(mut c) => c.output(),
        None => git(repo, &[], args),
    }
}

/// 지정한 폴더가 커밋에 없는 것이 맞는지 본다. 커밋에 있거나, 커밋을 읽지 못해 모르는 것이면 오류다.
fn surely_absent(repo: &Path, boxed: bool) -> Result<(), String> {
    let said = |args: &[&str]| {
        let o = ask(repo, boxed, args).ok()?;
        Some((o.status.code()?, text(&o)))
    };
    match said(&["ls-tree", "HEAD", "./"]) {
        Some((0, out)) if out.is_empty() => return Ok(()),
        Some((0, _)) => {
            return Err(format!("{} 가 커밋에 있는지 읽지 못했다", repo.display()));
        }
        _ => {}
    }
    // 커밋이 아직 없는 저장소인가 — `HEAD` 가 가리키는 브랜치를 읽을 수 있고, 그 브랜치도 그 기록(reflog)도 없다.
    let none = |args: &[&str]| matches!(said(args), Some((1, _)));
    let unborn = none(&["rev-parse", "--verify", "--quiet", "HEAD"])
        && match said(&["symbolic-ref", "-q", "HEAD"]) {
            Some((0, branch)) => none(&["reflog", "exists", &branch]),
            _ => false,
        };
    if unborn {
        return Ok(());
    }
    Err(format!(
        "{} 의 지금 커밋을 읽지 못했다 — 그 폴더에서 `git status` 와 `git fsck` 로 브랜치가 온전한지 본다",
        repo.display()
    ))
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

/// worktree 를 만든다. `making` = 만드는 동안만 있는 표.
fn make_worktree(repo: &Path, dir: &Path, making: &Path) -> Result<(), String> {
    let _one = WORKTREES.lock().unwrap_or_else(|p| p.into_inner());
    std::fs::write(making, "").map_err(|e| format!("{} 를 쓰지 못했다: {e}", making.display()))?;
    if let Err(e) = check_out(repo, dir) {
        // 못 치우면 표가 남아 다음 턴이 치운다.
        if remove_dir(dir).is_ok() {
            let _ = std::fs::remove_file(making);
        }
        return Err(e);
    }
    std::fs::remove_file(making).map_err(|e| format!("{} 를 지우지 못했다: {e}", making.display()))
}

/// `repo`(지정한 폴더)의 스레드용 폴더를 `dir` 에 준비한다. 이미 있으면 worktree 든 복제든 그것을 쓴다. 새로 만들 때 `clone` 이면
/// 복제([`crate::thread_clone`]), 아니면 worktree 다.
pub fn thread_folder(repo: &Path, dir: &Path, clone: bool) -> Result<Made, String> {
    let _one = making(dir);
    crate::clone_cleanup::note_use_locked(dir)?;
    // 만드는 동안만 있는 표 — 도중에 러너가 죽으면 남아서, 다음 턴이 만들다 만 폴더를 완성된 것으로 집지 않는다.
    let mut making = dir.as_os_str().to_owned();
    making.push(".making");
    let making = PathBuf::from(making);
    if std::fs::symlink_metadata(&making).is_ok() {
        remove_dir(dir)?;
        // 표도 치운다 — 이 자리에 복제가 서면 다음 턴이 만들다 만 것으로 읽는다.
        std::fs::remove_file(&making)
            .map_err(|e| format!("{} 를 지우지 못했다: {e}", making.display()))?;
    }
    let exists = std::fs::symlink_metadata(dir).is_ok();
    let boxed = clone && crate::box_git::needed();
    let prefix = match ask(repo, boxed, &["rev-parse", "--show-prefix"]) {
        Ok(o) if o.status.success() => text(&o),
        Ok(o) if exists || has_dot_git(repo) => {
            return Err(format!(
                "{} 의 git 저장소를 읽지 못했다: {}",
                repo.display(),
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
        Err(e) if exists || boxed => return Err(format!("git 을 부르지 못했다: {e}")),
        _ => return Ok(Made::NotIsolable),
    };
    if !exists {
        // 지정한 폴더가 커밋에 들어 있는가 — 커밋이 없어도 여기서 걸린다.
        let probe = ask(
            repo,
            boxed,
            &["rev-parse", "--verify", "--quiet", "HEAD:./"],
        );
        if !matches!(&probe, Ok(o) if o.status.success()) {
            surely_absent(repo, boxed)?;
            return Ok(Made::NotIsolable);
        }
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("{} 를 만들지 못했다: {e}", parent.display()))?;
        }
        crate::clone_cleanup::drop_stale_refs(dir)?;
        let partial = clone && crate::thread_clone::partial(repo)?;
        if partial {
            eprintln!(
                "[workspace] {} 는 부분 복제(--filter)라 따로 복제하지 못한다 — worktree 를 쓴다",
                repo.display()
            );
        }
        if clone && !partial {
            crate::thread_clone::make(repo, dir)?;
        } else {
            make_worktree(repo, dir, &making)?;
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

/// 나만 읽는(0700) 폴더로 만든다 — 이미 있으면 권한을 맞춘다.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// 나만 읽는(0600) 새 파일로 쓴다 — 원본의 권한을 따르지 않는다.
fn private_file(to: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(to)?, content)
}

/// 이보다 큰 설정 파일은 읽지 않는다 — 사람의 설정은 수 KB 다.
const SETTINGS_MAX: u64 = 16 * 1024 * 1024;

/// 지울 설정 하나에서 남길 것.
enum Source {
    File(Vec<u8>),
    /// 설정 자리가 링크다. 지워지는 것도 링크뿐이라 가리키던 경로만 적는다.
    Link(Vec<u8>),
}

fn read_all(f: std::fs::File) -> std::io::Result<Option<Source>> {
    if !f.metadata()?.is_file() {
        return Ok(None);
    }
    let mut v = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(f, SETTINGS_MAX + 1), &mut v)?;
    if v.len() as u64 > SETTINGS_MAX {
        return Err(std::io::Error::other("설정 파일이 너무 크다"));
    }
    Ok(Some(Source::File(v)))
}

/// 작업 폴더의 `.claude`. 폴더가 아니면(없거나 링크거나 파일) `None`.
#[cfg(unix)]
fn open_claude_dir(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path);
    match opened {
        Ok(d) => Ok(Some(d)),
        Err(_) if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) => Ok(None),
        Err(e) => Err(e),
    }
}

/// 연 폴더 안의 `name` 을 읽는다. 없거나 파일도 링크도 아니면 `None`.
#[cfg(unix)]
fn read_source(dir: &std::fs::File, name: &str) -> std::io::Result<Option<Source>> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let c = std::ffi::CString::new(name).expect("NUL 없음");
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: 살아 있는 폴더 fd 와 NUL 로 끝나는 이름이다.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags) };
    if fd >= 0 {
        // SAFETY: 방금 받은 fd 이고 다른 주인이 없다.
        return read_all(unsafe { std::fs::File::from_raw_fd(fd) });
    }
    let failed = std::io::Error::last_os_error();
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: 위와 같고, 커널이 지역 구조체를 채운다.
    let seen = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if seen != 0 {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e)
        };
    }
    match st.st_mode & libc::S_IFMT {
        libc::S_IFREG => Err(failed),
        libc::S_IFLNK => {
            let mut buf = vec![0u8; libc::PATH_MAX as usize];
            // SAFETY: 크기를 함께 넘기는 지역 버퍼에 커널이 채운다.
            let n = unsafe {
                libc::readlinkat(
                    dir.as_raw_fd(),
                    c.as_ptr(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            if n < 0 {
                return Err(std::io::Error::last_os_error());
            }
            buf.truncate(n as usize);
            Ok(Some(Source::Link(buf)))
        }
        _ => Ok(None),
    }
}

#[cfg(not(unix))]
fn open_claude_dir(path: &Path) -> std::io::Result<Option<PathBuf>> {
    Ok(std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_dir())
        .then(|| path.to_path_buf()))
}

#[cfg(not(unix))]
fn read_source(dir: &Path, name: &str) -> std::io::Result<Option<Source>> {
    let path = dir.join(name);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_symlink() => {
            let to = std::fs::read_link(&path)?;
            Ok(Some(Source::Link(
                to.to_string_lossy().into_owned().into_bytes(),
            )))
        }
        Ok(m) if m.is_file() => read_all(std::fs::File::open(&path)?),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// 사본을 못 남긴 까닭. `Display` 는 이 기기의 로그에만 적는다(경로가 든다).
#[derive(Debug)]
pub enum KeepError {
    Read(PathBuf, std::io::Error),
    Write(PathBuf, std::io::Error),
}

impl std::fmt::Display for KeepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(p, e) => write!(f, "{} 을 읽지 못해 사본을 남기지 못했다: {e}", p.display()),
            Self::Write(p, e) => write!(f, "{} 에 설정의 사본을 쓰지 못했다: {e}", p.display()),
        }
    }
}

impl KeepError {
    /// 스레드와 터미널에 보일 문장. 경로와 오류 원문은 싣지 않는다.
    pub fn notice(&self) -> &'static str {
        match self {
            Self::Read(..) => {
                "작업 폴더의 .claude 설정 파일을 읽지 못해 띄우지 않았다. 이 기기에서 settings.json 과 settings.local.json 의 권한과 크기(16MB 이하)를 확인한 뒤 다시 시도해 주세요"
            }
            Self::Write(..) => {
                "작업 폴더 설정의 사본을 이 기기에 저장하지 못해 띄우지 않았다. 디스크 여유와 하크룸 상태 폴더의 권한을 확인한 뒤 다시 시도해 주세요"
            }
        }
    }

    pub fn storage_full(&self) -> bool {
        matches!(self, Self::Write(_, e) if crate::disk_full::is_storage_full(e))
    }
}

/// 지정한 폴더를 그대로 쓰기 전에, 턴 준비가 지울 `.claude/settings*.json` 의 사본을 `keep` 아래에 남긴다. 있던 사본은 덮지 않고,
/// 같은 내용의 사본이 이미 있으면 더 만들지 않는다.
/// 사본을 못 남기면 `Err` — 턴을 띄우지 않는다. `.claude` 가 링크면 링크만 지워지므로 남길 것이 없다.
pub fn keep_settings(repo: &Path, keep: &Path) -> Result<(), KeepError> {
    let claude = repo.join(".claude");
    let Some(dir) = open_claude_dir(&claude).map_err(|e| KeepError::Read(claude.clone(), e))?
    else {
        return Ok(());
    };
    let fail = |e: std::io::Error| KeepError::Write(keep.to_path_buf(), e);
    for name in ["settings.json", "settings.local.json"] {
        let from = claude.join(name);
        let (stem, content) = match read_source(&dir, name) {
            Ok(None) => continue,
            Ok(Some(Source::File(v))) => (name.to_string(), v),
            Ok(Some(Source::Link(v))) => (format!("{name}.link"), v),
            Err(e) => return Err(KeepError::Read(from, e)),
        };
        // 설정에는 비밀이 들어 있을 수 있다.
        if let Some(all) = keep.parent() {
            private_dir(all).map_err(fail)?;
        }
        private_dir(keep).map_err(fail)?;
        // 우리가 남긴 사본은 늘 보통 파일이다 — 크기까지 같을 때만 읽어 견준다.
        let same = |p: &Path| {
            std::fs::symlink_metadata(p)
                .is_ok_and(|m| m.is_file() && m.len() == content.len() as u64)
                && std::fs::read(p).is_ok_and(|old| old == content)
        };
        let slot = |n: usize| keep.join(format!("{stem}.{n}"));
        let mut n = 0;
        let mut kept = false;
        while std::fs::symlink_metadata(slot(n)).is_ok() {
            if same(&slot(n)) {
                kept = true;
                break;
            }
            n += 1;
        }
        if kept {
            continue;
        }
        private_file(&slot(n), &content).map_err(fail)?;
        eprintln!(
            "[workspace] {} 은 이 턴이 지운다 — 사본: {}",
            from.display(),
            slot(n).display()
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "workspace_git_tests.rs"]
mod tests;
