//! 에이전트가 쓰는 저장소를 읽는 git. 저장소 폴더와 그 `.git` 만 읽기로 보이고, 네트워크와 이 프로세스의 환경은 없다.
//! worktree 와 브랜치를 지우는 것은 `git_remove.rs` 다.
//!
//! - 무엇을 묶을지는 [`find`] 가 정한다. git 에게도 묻지 않고, 명령의 `-C`·`--git-dir` 로도 바뀌지 않는다.
//! - 묶는 것은 경로가 아니라 [`find`] 가 **연** 폴더다. 상자는 묶인 것이 그 폴더가 맞을 때만 시작한다.
//! - 상자가 안 뜨거나 시한·출력 상한을 넘으면 오류다. 상자 없이 대신 돌리지 않는다.
//!
//! | 폴더의 `.git` | |
//! |---|---|
//! | 진짜 폴더 | 그 폴더를 묶는다 |
//! | 파일 | `<본체>/.git/worktrees/<이름>` 을 가리키고, 그쪽도 이 폴더를 가리키며 `commondir` 가 `git worktree add` 가 적은 그대로일 때만 본체의 `.git` 을 함께 묶는다 |
//! | 링크 등 | 거절 |

use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::guard::Pin;
use super::limits::find_tool;
use super::plan::Plan;
use super::run::{self, BoxError, What};
use crate::workspace_cleanup::scan::{BOX_FAILED, DELETE_REF, REMOVE_WORKTREE, SAFE_GIT_ARGS};

/// 호출 하나의 시한.
pub const LIMIT: Duration = Duration::from_secs(60);
/// 새 폴더를 만드는 호출([`build`]) 하나의 시한.
const BUILD_LIMIT: Duration = Duration::from_secs(10 * 60);
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;
/// `.git` 파일과 `gitdir` 파일의 크기 상한.
const MAX_LINK: u64 = 8192;
/// 로그에 남기는 git 오류 글의 상한.
pub(super) const MAX_LOG: usize = 4096;

const PROTOCOL: &str = "GIT_ALLOW_PROTOCOL";

/// 상자 안 git 의 환경.
const ENV: &[(&str, &str)] = &[
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_NO_LAZY_FETCH", "1"),
    (PROTOCOL, "none"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
];

#[path = "git_remove.rs"]
mod remove;
#[cfg(test)]
pub(super) use remove::{BranchDeletion, Removal};
pub use remove::{delete_branch, remove_worktree};

#[derive(Debug)]
pub enum GitError {
    /// 저장소가 아니다.
    NoRepo,
    /// 묶을 수 없는 꼴의 저장소다.
    Refused,
    NoGit,
    TimedOut,
    TooMuch,
    /// git 이 지우지 않았다. 폴더는 등록된 채 남아 있다.
    Kept,
    /// 일부만 지워졌다. 다음 청소가 이 폴더를 찾지 못할 수 있다.
    Partly,
    Box(BoxError),
    Io(io::Error),
}

impl GitError {
    /// 시한이나 상한으로 도중에 끝냈는가.
    pub fn cut_short(&self) -> bool {
        matches!(
            self,
            Self::TimedOut | Self::TooMuch | Self::Box(BoxError::Over(_))
        )
    }

    /// 로그에 적는 낱말. 경로는 싣지 않는다.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoRepo => "no_repo",
            Self::Refused => "repo_refused",
            Self::NoGit => "no_git",
            Self::TimedOut => "timed_out",
            Self::TooMuch => "too_much_output",
            Self::Kept => "kept",
            Self::Partly => "partly_removed",
            Self::Box(e) => e.code(),
            Self::Io(_) => "git_io",
        }
    }
}

impl From<io::Error> for GitError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<BoxError> for GitError {
    fn from(e: BoxError) -> Self {
        Self::Box(e)
    }
}

/// 묶을 저장소 하나. 폴더는 이미 열려 있다.
#[derive(Debug)]
pub struct Repo {
    /// 부른 쪽이 준 폴더의 실제 경로.
    dir: PathBuf,
    root: PathBuf,
    root_fd: OwnedFd,
    store: PathBuf,
    /// worktree 면 본체의 `.git`.
    main: Option<OwnedFd>,
    /// worktree 면 본체의 `.git/worktrees/<이름>` 과 그 이름.
    entry: Option<(OsString, OwnedFd)>,
}

impl Repo {
    /// `.git` 이 있는 폴더.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// 객체와 ref 가 있는 `.git` 폴더.
    pub fn store(&self) -> &Path {
        &self.store
    }

    /// git 이 읽는 이 저장소의 설정 파일이 모두 보통 파일이거나 링크이거나 없는가. 링크는 따라가지 않는다 — 샌드박스에서는 안에
    /// 보이는 것만 가리킬 수 있다.
    pub fn config_is_plain(&self) -> io::Result<bool> {
        let own;
        let store = match &self.main {
            Some(fd) => fd,
            None => {
                own = open_at(Some(&self.root_fd), OsStr::new(".git"), DIR)?;
                &own
            }
        };
        let worktree = self.entry.as_ref().map(|(_, e)| (e, "config.worktree"));
        for (at, name) in [(store, "config"), (store, "config.worktree")]
            .into_iter()
            .chain(worktree)
        {
            match open_at(Some(at), OsStr::new(name), libc::O_PATH) {
                Ok(fd) => {
                    let m = File::from(fd).metadata()?;
                    if !(m.is_file() || m.is_symlink()) {
                        return Ok(false);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }
}

fn open_at(at: Option<&OwnedFd>, name: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
    let name = CString::new(name.as_bytes())?;
    let at = at.map_or(libc::AT_FDCWD, AsRawFd::as_raw_fd);
    let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: NUL 로 끝나는 이름과 살아 있는 fd 다.
    let fd = unsafe { libc::openat(at, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 받은 fd 이고 다른 주인이 없다.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

const DIR: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;

/// 절대 경로를 `/` 부터 한 칸씩 연다. 링크가 끼면 오류다.
fn open_dir(p: &Path) -> io::Result<OwnedFd> {
    let mut at = open_at(None, OsStr::new("/"), DIR)?;
    for c in p.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(n) => at = open_at(Some(&at), n, DIR)?,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
    Ok(at)
}

/// 작은 보통 파일에 적힌 경로 하나. 여는 데서 기다리지 않는다.
fn read_path(at: &OwnedFd, name: &str, before: &[u8]) -> Result<PathBuf, GitError> {
    let fd = open_at(
        Some(at),
        OsStr::new(name),
        libc::O_RDONLY | libc::O_NONBLOCK,
    )?;
    let f = File::from(fd);
    if !f.metadata()?.is_file() {
        return Err(GitError::Refused);
    }
    let mut b = Vec::new();
    f.take(MAX_LINK + 1).read_to_end(&mut b)?;
    let b = b.strip_suffix(b"\n").unwrap_or(&b);
    match b.strip_prefix(before) {
        Some(p) if !p.is_empty() && b.len() as u64 <= MAX_LINK && !p.contains(&b'\n') => {
            Ok(PathBuf::from(OsStr::from_bytes(p)))
        }
        _ => Err(GitError::Refused),
    }
}

/// `base` 에서 본 `p`. 글자로만 푼다 — 링크가 끼었으면 여는 데서 걸린다.
fn join(base: &Path, p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in base.join(p).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// `dir` 이 든 저장소를 찾아 연다. git 처럼 위로 올라가며 처음 만나는 `.git` 을 본다.
pub fn find(dir: &Path) -> Result<Repo, GitError> {
    let dir = std::fs::canonicalize(dir)?;
    for root in dir.ancestors() {
        let root_fd = open_dir(root)?;
        let dot = match open_at(Some(&root_fd), OsStr::new(".git"), libc::O_PATH) {
            Ok(fd) => File::from(fd).metadata()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let root = root.to_path_buf();
        // `O_PATH | O_NOFOLLOW` 는 링크를 그 자체로 연다 — 폴더도 파일도 아니다.
        if dot.is_dir() {
            return Ok(Repo {
                store: root.join(".git"),
                main: None,
                entry: None,
                dir,
                root,
                root_fd,
            });
        }
        if !dot.is_file() {
            return Err(GitError::Refused);
        }
        let own = join(&root, &read_path(&root_fd, ".git", b"gitdir: ")?);
        let (name, store) = match (own.file_name(), own.parent()) {
            (Some(n), Some(w)) if w.file_name() == Some(OsStr::new("worktrees")) => {
                (n, w.parent().ok_or(GitError::Refused)?)
            }
            _ => return Err(GitError::Refused),
        };
        if store.file_name() != Some(OsStr::new(".git")) {
            return Err(GitError::Refused);
        }
        let main = open_dir(store).map_err(|_| GitError::Refused)?;
        let entry = open_at(Some(&main), OsStr::new("worktrees"), DIR)
            .and_then(|w| open_at(Some(&w), name, DIR))
            .map_err(|_| GitError::Refused)?;
        if join(&own, &read_path(&entry, "gitdir", b"")?) != root.join(".git") {
            return Err(GitError::Refused);
        }
        // `git worktree add` 가 적는 글자 그대로만 받는다.
        let common = read_path(&entry, "commondir", b"").map_err(|_| GitError::Refused)?;
        if common.as_os_str() != "../.." {
            return Err(GitError::Refused);
        }
        return Ok(Repo {
            store: store.to_path_buf(),
            main: Some(main),
            entry: Some((name.to_os_string(), entry)),
            dir,
            root,
            root_fd,
        });
    }
    Err(GitError::NoRepo)
}

pub struct Said {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// `dir` 에서 git 을 읽기로 돌린다. 저장소가 아니면 git 처럼 128 로 답한다.
///
/// 부른 스레드에서 상자를 띄우고 끝까지 기다린다([`run::start`]).
pub fn read(dir: &Path, args: &[String], stdin: &[u8], limit: Duration) -> Result<Said, GitError> {
    match find(dir) {
        Ok(r) => read_repo(r, args, stdin, limit),
        Err(GitError::NoRepo) => Ok(Said {
            code: 128,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }),
        Err(e) => Err(e),
    }
}

/// 상자 전체의 상한은 프로세스마다 한 번 건다. 실제로 걸렸는지는 상자마다 다시 본다.
fn limits_set(plan: &Plan) -> bool {
    static DONE: AtomicBool = AtomicBool::new(false);
    if !DONE.load(Ordering::SeqCst) && plan.limits.set_all() {
        DONE.store(true, Ordering::SeqCst);
    }
    DONE.load(Ordering::SeqCst)
}

pub(super) fn read_repo(
    repo: Repo,
    args: &[String],
    stdin: &[u8],
    limit: Duration,
) -> Result<Said, GitError> {
    let end = Instant::now() + limit;
    let git = find_tool("git").ok_or(GitError::NoGit)?;
    let git = git.to_str().ok_or(GitError::NoGit)?;
    let mut argv = vec![git];
    argv.extend(SAFE_GIT_ARGS);
    argv.extend(args.iter().map(String::as_str));
    run_in(repo, &argv, stdin, end)
}

pub(super) fn run_in(
    repo: Repo,
    argv: &[&str],
    stdin: &[u8],
    end: Instant,
) -> Result<Said, GitError> {
    let plan = plan_for(&repo.root)?;
    let mut binds = vec![Pin {
        source: repo.root_fd,
        dest: repo.root,
        read_only: true,
    }];
    if let Some(main) = repo.main {
        binds.push(Pin {
            source: main,
            dest: repo.store,
            read_only: true,
        });
    }
    let r = run::start_reading(&plan, &repo.dir, What::Fixed(argv), binds, stdin)?;
    finish(r, end)
}

/// `workspace` 에서 도는, 하크룸이 스스로 띄우는 상자.
fn plan_for(workspace: &Path) -> Result<Plan, GitError> {
    plan_with(workspace, ENV)
}

fn plan_with(workspace: &Path, env: &[(&str, &str)]) -> Result<Plan, GitError> {
    let (home, _) = harkroom_os::boxes::find_home().ok_or(GitError::Refused)?;
    let plan = Plan::reading(workspace, &home, env).map_err(BoxError::from)?;
    if !limits_set(&plan) {
        return Err(BoxError::NoLimits.into());
    }
    Ok(plan)
}

/// 끝날 때까지 기다린다. `end` 가 지나면 끝낸다.
fn finish(mut r: run::Running, end: Instant) -> Result<Said, GitError> {
    let out = r.child.stdout.take().map(drain);
    let err = r.child.stderr.take().map(drain);
    let mut late = false;
    while matches!(r.child.try_wait(), Ok(None)) {
        if Instant::now() >= end {
            late = true;
            r.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let code = r.wait();
    let take = |t: Option<std::thread::JoinHandle<io::Result<Vec<u8>>>>| {
        t.and_then(|t| t.join().ok())
            .unwrap_or_else(|| Err(io::ErrorKind::BrokenPipe.into()))
    };
    let (out, err) = (take(out), take(err));
    if late {
        return Err(GitError::TimedOut);
    }
    let (code, stdout) = (code?, out?);
    if stdout.len() as u64 > MAX_OUTPUT {
        return Err(GitError::TooMuch);
    }
    Ok(Said {
        code,
        stdout,
        stderr: err.unwrap_or_default(),
    })
}

/// 상한보다 하나 더 읽으면 관을 놓는다 — 쓰던 쪽은 거기서 끝난다.
fn drain(from: impl Read + Send + 'static) -> std::thread::JoinHandle<io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut b = Vec::new();
        from.take(MAX_OUTPUT + 1).read_to_end(&mut b)?;
        Ok(b)
    })
}

/// 하크룸이 새로 만드는 폴더 `dir` 에서 git 을 돌린다. 쓸 수 있는 곳은 `dir` 뿐이다. `from` 이 있으면 그 저장소의 `.git` 만 읽기로
/// 함께 묶고, 그때만 이 기기의 폴더에서 가져올 수 있다.
pub fn build(
    dir: &Path,
    from: Option<&Path>,
    args: &[String],
    limit: Duration,
) -> Result<Said, GitError> {
    let end = Instant::now() + limit;
    let mut binds = vec![Pin {
        source: open_dir(dir)?,
        dest: dir.to_path_buf(),
        read_only: false,
    }];
    let mut env = ENV.to_vec();
    if let Some(from) = from {
        let r = find(from)?;
        if r.store.starts_with(dir) || dir.starts_with(&r.store) {
            return Err(GitError::Refused);
        }
        let source = match r.main {
            Some(fd) => fd,
            None => open_at(Some(&r.root_fd), OsStr::new(".git"), DIR)?,
        };
        binds.push(Pin {
            source,
            dest: r.store,
            read_only: true,
        });
        env.retain(|(k, _)| *k != PROTOCOL);
        env.push((PROTOCOL, "file"));
    }
    let git = find_tool("git").ok_or(GitError::NoGit)?;
    let mut argv = vec![git.to_str().ok_or(GitError::NoGit)?];
    argv.extend(SAFE_GIT_ARGS);
    argv.extend(args.iter().map(String::as_str));
    let plan = plan_with(dir, &env)?;
    let r = run::start_fixed(&plan, dir, What::Fixed(&argv), binds, &[])?;
    finish(r, end)
}

/// `box-git <시한 ms> <폴더> <git 인자…>`. 표준 입력은 끝까지 읽어 git 에 준다. 읽지 못했으면 [`BOX_FAILED`] 로 끝난다.
pub fn main(args: Vec<OsString>) -> i32 {
    answer(|| {
        let [limit, dir, rest @ ..] = args.as_slice() else {
            return Err(GitError::Refused);
        };
        let rest = texts(rest)?;
        let mut stdin = Vec::new();
        io::stdin().take(MAX_OUTPUT + 1).read_to_end(&mut stdin)?;
        if stdin.len() as u64 > MAX_OUTPUT {
            return Err(GitError::TooMuch);
        }
        read(Path::new(dir), &rest, &stdin, limit_of(limit, LIMIT)?)
    })
}

/// `box-git-build <시한 ms> <새 폴더> <원본 폴더, 없으면 빈 글자> <git 인자…>`. git 의 오류 글도 전한다. 돌리지 못했으면 [`BOX_FAILED`] 로 끝난다.
pub fn build_main(args: Vec<OsString>) -> i32 {
    answer(|| {
        let [limit, dir, from, rest @ ..] = args.as_slice() else {
            return Err(GitError::Refused);
        };
        let from = (!from.is_empty()).then(|| Path::new(from));
        let limit = limit_of(limit, BUILD_LIMIT)?;
        let said = build(Path::new(dir), from, &texts(rest)?, limit)?;
        io::stderr().write_all(log_lines(&said.stderr).as_bytes())?;
        Ok(said)
    })
}

/// 로그에 남길 git 의 오류 글. 끝의 [`MAX_LOG`] 바이트만 두고, 줄마다 `git: ` 을 붙인다.
pub(super) fn log_lines(said: &[u8]) -> String {
    let tail = &said[said.len().saturating_sub(MAX_LOG)..];
    String::from_utf8_lossy(tail)
        .split(['\n', '\r'])
        .filter(|l| !l.trim().is_empty())
        .map(|l| format!("git: {}\n", l.replace(char::is_control, "?")))
        .collect()
}

fn texts(args: &[OsString]) -> Result<Vec<String>, GitError> {
    args.iter()
        .map(|a| a.to_str().map(String::from).ok_or(GitError::Refused))
        .collect()
}

fn limit_of(text: &OsString, most: Duration) -> Result<Duration, GitError> {
    let ms: u64 = text
        .to_str()
        .and_then(|t| t.parse().ok())
        .ok_or(GitError::Refused)?;
    Ok(Duration::from_millis(ms).min(most))
}

fn answer(run: impl FnOnce() -> Result<Said, GitError>) -> i32 {
    let said = run().and_then(|s| {
        io::stdout().write_all(&s.stdout)?;
        io::stdout().flush()?;
        Ok(s.code)
    });
    said.unwrap_or_else(|e| {
        eprintln!("{}", e.code());
        BOX_FAILED
    })
}

/// `box-git-here <git 인자…>`. 지금 폴더의 저장소를 읽는다 — 샌드박스 턴의 하네스가 PATH 에서 만나는 `git` 이 이것을 부른다.
///
/// 인자는 묶을 저장소를 바꾸지 않는다. 표준 입력은 git 이 읽겠다고 한 때만 기다린다 — 하네스가 열어 둔 채 둘 수 있다.
pub fn here_main(args: Vec<OsString>) -> i32 {
    let run = || -> Result<Said, GitError> {
        let args = args
            .iter()
            .map(|a| a.to_str().map(String::from).ok_or(GitError::Refused))
            .collect::<Result<Vec<_>, _>>()?;
        let mut stdin = Vec::new();
        if reads_stdin(&args) {
            io::stdin().take(MAX_OUTPUT + 1).read_to_end(&mut stdin)?;
            if stdin.len() as u64 > MAX_OUTPUT {
                return Err(GitError::TooMuch);
            }
        }
        let dir = std::env::current_dir()?;
        read_repo(find(&dir)?, &args, &stdin, LIMIT)
    };
    let said = run().and_then(|s| {
        io::stdout().write_all(&s.stdout)?;
        io::stdout().flush()?;
        Ok(s.code)
    });
    match said {
        Ok(code) => code,
        Err(GitError::NoRepo) => {
            eprintln!("fatal: not a git repository (or any of the parent directories): .git");
            128
        }
        Err(e) => {
            eprintln!("harkroom: git 을 돌리지 않았습니다 ({})", e.code());
            BOX_FAILED
        }
    }
}

fn reads_stdin(args: &[String]) -> bool {
    args.iter().any(|a| {
        a.starts_with("--stdin") || a.starts_with("--batch") || a == "--pathspec-from-file=-"
    })
}
