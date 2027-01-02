//! 에이전트가 쓰는 저장소에서 worktree 와 브랜치를 지우는 git.
//!
//! `.git` 자리는 상자만의 빈 폴더이고, 그 위에 아래 것만 묶는다. 나머지는 안에서 만들어도 명령이 끝나면 사라진다.
//!
//! | | 쓰기 | 읽기 |
//! |---|---|---|
//! | worktree | 그 폴더, `worktrees` | [`READ`], 다른 worktree 의 `worktrees/<이름>` |
//! | 브랜치 | `refs/heads`, `logs/refs/heads` | [`READ`], `logs` |
//!
//! 묶인(packed) 브랜치는 `packed-refs` 를 쓸 수 없어 지우지 못하고 그대로 남는다.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{
    DELETE_REF, DIR, GitError, Pin, REMOVE_WORKTREE, Repo, SAFE_GIT_ARGS, Said, What, find,
    find_tool, finish, open_at,
};
use super::{open_dir, plan_for, run};

/// 지우기 하나의 시한. 큰 폴더는 오래 걸린다.
const LIMIT: Duration = Duration::from_secs(5 * 60);

/// git 이 읽는 `.git` 안의 것. 없으면 건너뛴다.
const READ: &[&str] = &[
    "HEAD",
    "config",
    "config.worktree",
    "info",
    "objects",
    "packed-refs",
    "refs",
    "shallow",
];
/// 링크여도 되는 것. 상자에도 같은 링크를 두므로 안에 보이는 것만 가리킬 수 있다.
const MAY_LINK: &[&str] = &["config", "config.worktree"];

/// 함께 묶는 다른 worktree 의 수. 넘으면 지우지 않는다.
const OTHERS_MAX: usize = 400;

/// 빈 `.git` 에 채울 것.
struct Store {
    at: PathBuf,
    fd: OwnedFd,
    pins: Vec<Pin>,
    links: Vec<(OsString, OsString)>,
}

fn link_text(link: &OwnedFd) -> io::Result<OsString> {
    let mut b = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: 빈 이름은 `O_PATH` 로 연 링크 자신을 뜻하고, 길이는 `b` 의 것이다.
    let n = unsafe {
        libc::readlinkat(
            link.as_raw_fd(),
            c"".as_ptr(),
            b.as_mut_ptr().cast(),
            b.len(),
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    b.truncate(n as usize);
    Ok(OsString::from_vec(b))
}

/// 없으면 `None`. 링크나 폴더가 아닌 것이면 거절이다.
fn folder(at: &OwnedFd, name: &str) -> Result<Option<OwnedFd>, GitError> {
    match open_at(Some(at), OsStr::new(name), DIR) {
        Ok(fd) => Ok(Some(fd)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(GitError::Refused),
    }
}

impl Store {
    fn new(at: &Path, fd: OwnedFd) -> Result<Self, GitError> {
        let mut s = Self {
            at: at.to_path_buf(),
            fd,
            pins: Vec::new(),
            links: Vec::new(),
        };
        for name in READ {
            let fd = match open_at(Some(&s.fd), OsStr::new(name), libc::O_PATH) {
                Ok(fd) => fd,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let m = File::from(fd.try_clone()?).metadata()?;
            if m.is_symlink() && MAY_LINK.contains(name) {
                s.links.push((name.into(), link_text(&fd)?));
            } else if m.is_dir() || m.is_file() {
                s.pin(name, fd, true);
            } else {
                return Err(GitError::Refused);
            }
        }
        Ok(s)
    }

    fn pin(&mut self, rel: impl AsRef<Path>, source: OwnedFd, read_only: bool) {
        self.pins.push(Pin {
            source,
            dest: self.at.join(rel),
            read_only,
        });
    }

    /// `workspace` 에서 git 을 돌린다. `own` 은 저장소 밖에 더 묶을 것이다.
    fn run(
        self,
        workspace: &Path,
        own: Option<Pin>,
        args: &[&str],
        limit: Duration,
    ) -> Result<Said, GitError> {
        let end = Instant::now() + limit;
        let git = find_tool("git").ok_or(GitError::NoGit)?;
        let at = self.at.to_str().ok_or(GitError::Refused)?;
        let mut argv = vec![git.to_str().ok_or(GitError::NoGit)?];
        argv.extend(SAFE_GIT_ARGS);
        argv.extend(["-C", at]);
        argv.extend(args);
        let plan = plan_for(workspace)?.with_scratch(&self.at, self.links);
        let binds = own.into_iter().chain(self.pins).collect();
        let r = run::start_fixed(&plan, workspace, What::Fixed(&argv), binds, &[])?;
        finish(r, end)
    }
}

fn same(a: &OwnedFd, b: &OwnedFd) -> io::Result<bool> {
    let m = |f: &OwnedFd| File::from(f.try_clone()?).metadata();
    let (a, b) = (m(a)?, m(b)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// 지울 worktree 하나. 폴더들은 이미 열려 있다.
pub(crate) struct Removal {
    root: PathBuf,
    root_fd: OwnedFd,
    name: OsString,
    /// `.git/worktrees`.
    entries: OwnedFd,
    store: Store,
}

impl Removal {
    /// `target` 이 `repo` 의 worktree 일 때만 연다.
    pub(crate) fn open(repo: &Path, target: &Path) -> Result<Self, GitError> {
        let Repo {
            root,
            root_fd,
            store,
            main: Some(main),
            entry: Some((name, entry)),
            ..
        } = find(target)?
        else {
            return Err(GitError::Refused);
        };
        if root != target
            || store != repo.join(".git")
            || store.starts_with(&root)
            || root.starts_with(&store)
        {
            return Err(GitError::Refused);
        }
        let entries = folder(&main, "worktrees")?.ok_or(GitError::Refused)?;
        if !same(&open_at(Some(&entries), &name, DIR)?, &entry)? {
            return Err(GitError::Refused);
        }
        let mut s = Store::new(&store, main)?;
        s.pin("worktrees", entries.try_clone()?, false);
        let list = std::fs::read_dir(format!("/proc/self/fd/{}", entries.as_raw_fd()))?;
        for (i, e) in list.enumerate() {
            if i > OTHERS_MAX {
                return Err(GitError::Refused);
            }
            let other = e?.file_name();
            if other == name {
                continue;
            }
            match open_at(Some(&entries), &other, DIR) {
                Ok(fd) => s.pin(Path::new("worktrees").join(&other), fd, true),
                // 폴더가 아닌 것은 worktree 가 아니다. 그 사이 없어졌을 수도 있다.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Self {
            root,
            root_fd,
            name,
            entries,
            store: s,
        })
    }

    pub(crate) fn run(self) -> Result<(), GitError> {
        self.run_for(LIMIT)
    }

    pub(crate) fn run_for(self, limit: Duration) -> Result<(), GitError> {
        let own = Pin {
            source: self.root_fd.try_clone()?,
            dest: self.root.clone(),
            read_only: false,
        };
        let target = self.root.to_str().ok_or(GitError::Refused)?;
        let args = [&REMOVE_WORKTREE[..], &[target]].concat();
        let said = self.store.run(&self.root, Some(own), &args, limit);
        // 지울 폴더가 묶인 자리라 git 은 다 지우고도 오류로 끝난다. 종료 코드 대신 남은 것을 본다.
        match (left(&self.entries, &self.name, &self.root_fd), said) {
            (Ok((false, false)), _) => rmdir(&self.root, &self.root_fd),
            (_, Err(e)) if e.cut_short() => Err(e),
            (Ok((true, true)), said) => Err(said.err().unwrap_or(GitError::Kept)),
            (Ok(_), _) => Err(GitError::Partly),
            (Err(e), _) => Err(e),
        }
    }
}

/// 등록이 남았는가, 폴더에 든 것이 있는가. 읽지 못하면 오류다.
fn left(entries: &OwnedFd, name: &OsStr, root: &OwnedFd) -> Result<(bool, bool), GitError> {
    let entry = match open_at(Some(entries), name, libc::O_PATH) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    let first = std::fs::read_dir(format!("/proc/self/fd/{}", root.as_raw_fd()))?.next();
    Ok((entry, first.transpose()?.is_some()))
}

/// 연 그 폴더가 아직 그 자리에 있을 때만, 비었을 때만 지운다.
fn rmdir(path: &Path, opened: &OwnedFd) -> Result<(), GitError> {
    let (Some(up), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(GitError::Refused);
    };
    let up = open_dir(up)?;
    if !same(&open_at(Some(&up), name, DIR)?, opened)? {
        return Err(GitError::Partly);
    }
    let name = std::ffi::CString::new(name.as_bytes()).map_err(io::Error::from)?;
    // SAFETY: NUL 로 끝나는 이름과 살아 있는 fd 다.
    if unsafe { libc::unlinkat(up.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

/// `repo` 의 worktree `target` 을 지운다. 변경이 있으면 남긴다.
pub fn remove_worktree(repo: &Path, target: &Path) -> Result<(), GitError> {
    Removal::open(repo, target)?.run()
}

/// 지울 브랜치가 있는 저장소. 폴더들은 이미 열려 있다.
pub(crate) struct BranchDeletion {
    root: PathBuf,
    store: Store,
}

impl BranchDeletion {
    pub(crate) fn open(repo: &Path) -> Result<Self, GitError> {
        let r = find(repo)?;
        if r.root != repo || r.main.is_some() {
            return Err(GitError::Refused);
        }
        let store = open_at(Some(&r.root_fd), OsStr::new(".git"), DIR)?;
        let mut s = Store::new(&r.store, store)?;
        let refs = folder(&s.fd, "refs")?.ok_or(GitError::Refused)?;
        let heads = folder(&refs, "heads")?.ok_or(GitError::Refused)?;
        s.pin("refs/heads", heads, false);
        // 기록(reflog)은 없을 수 있다.
        if let Some(logs) = folder(&s.fd, "logs")? {
            let own = match folder(&logs, "refs")? {
                Some(refs) => folder(&refs, "heads")?,
                None => None,
            };
            s.pin("logs", logs, true);
            if let Some(own) = own {
                s.pin("logs/refs/heads", own, false);
            }
        }
        Ok(Self {
            root: r.root,
            store: s,
        })
    }

    pub(crate) fn run(self, branch: &str, old: &str) -> Result<bool, GitError> {
        let name = format!("refs/heads/{branch}");
        let args = [&DELETE_REF[..], &[&name, old]].concat();
        let said = self.store.run(&self.root, None, &args, LIMIT)?;
        Ok(said.code == 0)
    }
}

/// `repo` 의 브랜치가 `old` 를 가리킬 때만 지운다. 지웠으면 `true`.
pub fn delete_branch(repo: &Path, branch: &str, old: &str) -> Result<bool, GitError> {
    BranchDeletion::open(repo)?.run(branch, old)
}
