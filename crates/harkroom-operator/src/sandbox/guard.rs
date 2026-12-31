//! 작업 폴더의 보호 이름과 git 설정을 상자에서 쓰기 금지로 묶는다.
//!
//! - 있는 것은 그대로 읽기 전용으로 덮는다. 없는 보호 이름은 **빈 자리를 만들어** 덮는다 — 안 그러면 상자가 새로 만들 수 있다.
//! - 만든 빈 자리는 만들기 **전에** 장부에 적고, 그 작업 폴더의 **마지막** 상자가 끝난 뒤에 치운다. 도우미가 강제로 죽으면 장부가
//!   남고, 다음 도우미가 뜨면서 치운다([`clean_leftovers`]).
//! - 묶을 자리는 작업 폴더에서부터 링크를 따라가지 않고 연 fd 로 넘긴다. 다른 상자가 그 사이 폴더를 링크로 바꿔도 밖의 파일이
//!   상자에 들어오지 않는다.

use std::collections::BTreeSet;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use harkroom_proto::protected_names::{PROTECTED_LITERALS, is_protected};

/// 하위 저장소를 찾는 상한. 얕은 곳부터 본다.
const WALK_MAX: usize = 20_000;
const WALK_TIME: Duration = Duration::from_millis(300);
const REPOS_MAX: usize = 64;
/// 받은 코드가 쌓이는 폴더 — 안의 저장소는 이 턴이 여는 것이 아니다.
const WALK_SKIP: &[&str] = &["node_modules", "target", ".venv", "venv"];

#[derive(Debug)]
pub enum GuardError {
    /// 보호 이름이 링크나 특수 파일이라 묶을 수 없다.
    Unpinnable(String),
    Io(io::Error),
}

impl From<io::Error> for GuardError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 상자에 덮을 자리 하나.
pub struct Pin {
    pub source: OwnedFd,
    pub dest: PathBuf,
    pub read_only: bool,
}

/// 도는 상자 하나가 쥔 묶음. [`Guard::finish`] 로 놓는다.
pub struct Guard {
    ws: PathBuf,
    root: OwnedFd,
    books: Books,
    /// 이 상자가 도는 동안 쥐는 잠금(여럿이 함께 쥔다).
    running: File,
    /// 상자가 뜨기 전에 없던 git 설정 파일(작업 폴더 기준). 끝난 뒤 생겨 있으면 지운다.
    absent: Vec<PathBuf>,
    /// 저장소가 너무 많아 다 묶지 못했다.
    pub partial: bool,
}

/// 작업 폴더 하나의 장부와 잠금. 작업 폴더 밖, 도우미의 폴더에 둔다.
struct Books {
    journal: PathBuf,
    running: PathBuf,
    turnstile: PathBuf,
}

impl Books {
    fn of(state: &Path, ws: &Path) -> io::Result<Self> {
        use std::os::unix::ffi::OsStrExt;
        let hash = ring::digest::digest(&ring::digest::SHA256, ws.as_os_str().as_bytes());
        let key: String = hash.as_ref()[..12]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        fs::DirBuilder::new()
            .recursive(true)
            .mode_0700()
            .create(state)?;
        Ok(Self {
            journal: state.join(format!("{key}.made")),
            running: state.join(format!("{key}.running")),
            turnstile: state.join(format!("{key}.lock")),
        })
    }

    /// 장부를 고치는 동안 쥐는 잠금.
    fn enter(&self) -> io::Result<File> {
        let f = lock_file(&self.turnstile)?;
        f.lock()?;
        Ok(f)
    }

    fn read(&self) -> Vec<Made> {
        let mut text = String::new();
        if let Ok(mut f) = File::open(&self.journal) {
            let _ = f.read_to_string(&mut text);
        }
        text.lines().filter_map(Made::parse).collect()
    }

    fn write(&self, made: &[Made]) -> io::Result<()> {
        let tmp = self.journal.with_extension("tmp");
        let mut f = File::create(&tmp)?;
        for m in made {
            writeln!(f, "{} {} {}", m.dev, m.ino, m.name)?;
        }
        f.sync_all()?;
        fs::rename(&tmp, &self.journal)
    }
}

trait Mode0700 {
    fn mode_0700(&mut self) -> &mut Self;
}
impl Mode0700 for fs::DirBuilder {
    fn mode_0700(&mut self) -> &mut Self {
        std::os::unix::fs::DirBuilderExt::mode(self, 0o700)
    }
}

fn lock_file(p: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(p)
}

/// 우리가 만든 빈 자리. `ino` 0 은 만들기 직전에 적은 것이다.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Made {
    dev: u64,
    ino: u64,
    name: String,
}

impl Made {
    fn parse(line: &str) -> Option<Self> {
        let mut it = line.splitn(3, ' ');
        let (dev, ino) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
        let name = it.next()?.to_string();
        // 장부에 적을 수 있는 이름은 목록의 것뿐이다.
        PROTECTED_LITERALS
            .iter()
            .any(|(n, _)| *n == name)
            .then_some(Self { dev, ino, name })
    }
}

/// `dir` 아래의 `rel` 을 링크를 하나도 지나지 않고 연다.
pub(super) fn open_beneath(dir: RawFd, rel: &Path, flags: i32) -> io::Result<OwnedFd> {
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(rel.as_os_str().as_bytes())?;
    // SAFETY: `open_how` 는 0 으로 채운 값이 올바른 값이다.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    // SAFETY: 포인터는 살아 있는 지역 값의 것이고 크기를 함께 넘긴다.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            path.as_ptr(),
            &how as *const libc::open_how,
            std::mem::size_of::<libc::open_how>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 받은 fd 이고 다른 주인이 없다.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

pub(super) fn open_dir(p: &Path) -> io::Result<OwnedFd> {
    Ok(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(p)?
        .into())
}

/// fd 가 가리키는 것. `O_PATH` 로 연 것도 된다.
fn stat_fd(fd: &OwnedFd) -> io::Result<fs::Metadata> {
    File::from(fd.try_clone()?).metadata()
}

fn names_in(dir: &OwnedFd, rel: &Path) -> io::Result<Vec<(String, fs::FileType)>> {
    let d = open_beneath(dir.as_raw_fd(), rel, libc::O_RDONLY | libc::O_DIRECTORY)?;
    let mut out = Vec::new();
    for e in fs::read_dir(format!("/proc/self/fd/{}", d.as_raw_fd()))? {
        let e = e?;
        if let (Ok(name), Ok(ty)) = (e.file_name().into_string(), e.file_type()) {
            out.push((name, ty));
        }
    }
    Ok(out)
}

const HERE: &str = ".";

fn unlink(dir: &OwnedFd, name: &str, is_dir: bool) -> io::Result<()> {
    let c = CString::new(name)?;
    let flag = if is_dir { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: 살아 있는 fd 와 NUL 로 끝나는 이름이다.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), flag) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn create_empty(dir: &OwnedFd, name: &str, is_dir: bool) -> io::Result<()> {
    let c = CString::new(name)?;
    let fd = dir.as_raw_fd();
    // SAFETY: 살아 있는 fd 와 NUL 로 끝나는 이름이다. 있는 것은 건드리지 않는다(`O_EXCL`·mkdir).
    let r = unsafe {
        if is_dir {
            libc::mkdirat(fd, c.as_ptr(), 0o755)
        } else {
            libc::openat(
                fd,
                c.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o644,
            )
        }
    };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    if !is_dir {
        // SAFETY: 방금 연 fd 다.
        unsafe { libc::close(r) };
    }
    Ok(())
}

/// 장부의 빈 자리를 치운다. 그 사이 다른 것이 됐거나 내용이 생겼으면 그대로 둔다.
fn remove_made(root: &OwnedFd, made: &[Made]) {
    for m in made {
        let Ok(fd) = open_beneath(
            root.as_raw_fd(),
            Path::new(&m.name),
            libc::O_PATH | libc::O_NOFOLLOW,
        ) else {
            continue;
        };
        let Ok(meta) = stat_fd(&fd) else { continue };
        let same = m.ino == 0 || (m.dev, m.ino) == (meta.dev(), meta.ino());
        if same && meta.is_dir() {
            // 안에 무엇이 있으면 실패한다.
            let _ = unlink(root, &m.name, true);
        } else if same && meta.is_file() && meta.len() == 0 && meta.nlink() == 1 {
            let _ = unlink(root, &m.name, false);
        }
    }
}

/// 앞 도우미가 강제로 죽어 남긴 빈 자리를 치운다. 아직 도는 상자가 있으면 그대로 둔다.
pub fn clean_leftovers(ws: &Path, state: &Path) -> io::Result<()> {
    let books = Books::of(state, ws)?;
    let _turn = books.enter()?;
    settle(&books, &open_dir(ws)?)
}

/// 도는 상자가 없으면 장부를 비운다. [`Books::enter`] 를 쥔 채 부른다.
fn settle(books: &Books, root: &OwnedFd) -> io::Result<()> {
    if lock_file(&books.running)?.try_lock().is_err() {
        return Ok(());
    }
    let made = books.read();
    if !made.is_empty() {
        remove_made(root, &made);
        fs::remove_file(&books.journal)?;
    }
    Ok(())
}

/// 하네스가 찾는 글자는 아니지만 대소문자만 다른 보호 이름(`agents.md`).
fn is_case_variant(name: &str) -> bool {
    is_protected(name) && !PROTECTED_LITERALS.iter().any(|(n, _)| *n == name)
}

pub fn case_variants(ws: &Path) -> io::Result<BTreeSet<String>> {
    Ok(names_in(&open_dir(ws)?, Path::new(HERE))?
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| is_case_variant(n))
        .collect())
}

/// 상자 하나를 띄우기 전에 묶을 것을 모은다. `release` 의 이름은 묶지 않는다(대소문자만 다른 이름을 옮기는 상자).
pub fn prepare(
    ws: &Path,
    state: &Path,
    release: &[String],
) -> Result<(Guard, Vec<Pin>, Vec<String>), GuardError> {
    let books = Books::of(state, ws)?;
    let root = open_dir(ws)?;
    let _turn = books.enter()?;
    settle(&books, &root)?;
    let running = lock_file(&books.running)?;
    running.lock_shared()?;

    let there: BTreeSet<String> = names_in(&root, Path::new(HERE))?
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let mut made = books.read();
    let missing: Vec<(&str, bool)> = PROTECTED_LITERALS
        .iter()
        .copied()
        .filter(|(n, _)| !there.contains(*n))
        .collect();
    let guard = Guard {
        ws: ws.to_path_buf(),
        root,
        books,
        running,
        absent: Vec::new(),
        partial: false,
    };
    let result = guard.pin_all(&mut made, &missing, &there, release);
    match result {
        Ok((pins, absent, partial)) => {
            // git 이 새 파일로 보는 것은 파일뿐이다(빈 폴더는 안 보인다).
            let hidden = made
                .iter()
                .filter(|m| PROTECTED_LITERALS.contains(&(m.name.as_str(), false)))
                .map(|m| m.name.clone())
                .collect();
            Ok((
                Guard {
                    absent,
                    partial,
                    ..guard
                },
                pins,
                hidden,
            ))
        }
        Err(e) => {
            // 이 함수가 이미 장부의 잠금을 쥐고 있다.
            let _ = guard.running.unlock();
            let _ = settle(&guard.books, &guard.root);
            Err(e)
        }
    }
}

type Pinned = (Vec<Pin>, Vec<PathBuf>, bool);

impl Guard {
    fn pin_all(
        &self,
        made: &mut Vec<Made>,
        missing: &[(&str, bool)],
        there: &BTreeSet<String>,
        release: &[String],
    ) -> Result<Pinned, GuardError> {
        if !missing.is_empty() {
            let kept: Vec<Made> = made
                .iter()
                .filter(|m| there.contains(&m.name))
                .cloned()
                .collect();
            let mut next = kept.clone();
            next.extend(missing.iter().map(|(n, _)| Made {
                dev: 0,
                ino: 0,
                name: (*n).to_string(),
            }));
            self.books.write(&next)?;
            next = kept;
            for (n, is_dir) in missing {
                match create_empty(&self.root, n, *is_dir) {
                    Ok(()) => {
                        let m = stat_fd(&self.open(Path::new(n))?)?;
                        next.push(Made {
                            dev: m.dev(),
                            ino: m.ino(),
                            name: (*n).to_string(),
                        });
                    }
                    // 그 사이 누가 만들었다 — 우리 것이 아니니 치우지 않는다.
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
            }
            self.books.write(&next)?;
            *made = next;
        }
        let mut pins = Vec::new();
        for (name, _) in names_in(&self.root, Path::new(HERE))? {
            if is_protected(&name) && !release.contains(&name) {
                pins.push(
                    self.pin(Path::new(&name), true)
                        .map_err(|_| GuardError::Unpinnable(name))?,
                );
            }
        }
        let mut absent = Vec::new();
        let partial = self.pin_repos(&mut pins, &mut absent)?;
        Ok((pins, absent, partial))
    }

    fn open(&self, rel: &Path) -> io::Result<OwnedFd> {
        open_beneath(self.root.as_raw_fd(), rel, libc::O_PATH | libc::O_NOFOLLOW)
    }

    /// 링크·특수 파일은 거절한다.
    fn pin(&self, rel: &Path, read_only: bool) -> io::Result<Pin> {
        let source = self.open(rel)?;
        let m = stat_fd(&source)?;
        if !(m.is_dir() || m.is_file()) {
            return Err(io::Error::other("not a plain file or directory"));
        }
        Ok(Pin {
            source,
            dest: self.ws.join(rel),
            read_only,
        })
    }

    /// 저장소마다 설정과 hook 을 묶는다. 맨 위 저장소를 못 묶으면 상자를 띄우지 않고, 하위의 것은 건너뛴다.
    fn pin_repos(
        &self,
        pins: &mut Vec<Pin>,
        absent: &mut Vec<PathBuf>,
    ) -> Result<bool, GuardError> {
        let mut partial = false;
        let end = Instant::now() + WALK_TIME;
        let mut seen = 0usize;
        let mut repos = 0usize;
        let mut queue = std::collections::VecDeque::from([PathBuf::from(HERE)]);
        while let Some(dir) = queue.pop_front() {
            let Ok(names) = names_in(&self.root, &dir) else {
                continue;
            };
            for (name, ty) in names {
                seen += 1;
                let rel = if dir == Path::new(HERE) {
                    PathBuf::from(&name)
                } else {
                    dir.join(&name)
                };
                if name == ".git" {
                    let top = dir == Path::new(HERE);
                    if repos >= REPOS_MAX && !top {
                        partial = true;
                        continue;
                    }
                    repos += 1;
                    let done = if ty.is_dir() {
                        self.pin_git_dir(&rel, pins, absent, 0)
                    } else {
                        self.pin(&rel, true).map(|p| pins.push(p))
                    };
                    if top && done.is_err() {
                        return Err(GuardError::Unpinnable(name));
                    }
                } else if ty.is_dir() && !WALK_SKIP.contains(&name.as_str()) {
                    queue.push_back(rel);
                }
            }
            if seen > WALK_MAX || Instant::now() > end {
                return Ok(true);
            }
        }
        Ok(partial)
    }

    /// git 폴더 하나: 폴더 자신은 이름을 못 바꾸게 제자리에 묶고, 설정과 hook 은 읽기 전용으로 덮는다.
    fn pin_git_dir(
        &self,
        git: &Path,
        pins: &mut Vec<Pin>,
        absent: &mut Vec<PathBuf>,
        depth: usize,
    ) -> io::Result<()> {
        let here = open_beneath(
            self.root.as_raw_fd(),
            git,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        for (name, is_dir) in [("config", false), ("hooks", true)] {
            match create_empty(&here, name, is_dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        pins.push(self.pin(git, false)?);
        for name in ["config", "hooks"] {
            pins.push(self.pin(&git.join(name), true)?);
        }
        let names = names_in(&self.root, git)?;
        for name in ["config.worktree", "commondir"] {
            if names.iter().any(|(n, _)| n == name) {
                pins.push(self.pin(&git.join(name), true)?);
            } else {
                absent.push(git.join(name));
            }
        }
        if depth < 3 && names.iter().any(|(n, t)| n == "modules" && t.is_dir()) {
            self.pin_modules(&git.join("modules"), pins, absent, depth + 1)?;
        }
        Ok(())
    }

    /// 하위 모듈의 git 폴더는 `.git/modules/<이름>` 에 있고 이름에 `/` 가 들 수 있다.
    fn pin_modules(
        &self,
        dir: &Path,
        pins: &mut Vec<Pin>,
        absent: &mut Vec<PathBuf>,
        depth: usize,
    ) -> io::Result<()> {
        if depth > 6 {
            return Ok(());
        }
        for (name, ty) in names_in(&self.root, dir)? {
            if !ty.is_dir() || pins.len() > REPOS_MAX * 4 {
                continue;
            }
            let sub = dir.join(&name);
            if names_in(&self.root, &sub)?.iter().any(|(n, _)| n == "HEAD") {
                self.pin_git_dir(&sub, pins, absent, depth)?;
            } else {
                self.pin_modules(&sub, pins, absent, depth + 1)?;
            }
        }
        Ok(())
    }

    /// 상자가 끝난 뒤 부른다.
    pub fn finish(self) -> io::Result<()> {
        // 이 파일들이 생기면 git 이 다른 설정을 읽는다. 빈 파일로 미리 막으면 git 이 멈춰서 뒤에 지운다.
        for file in &self.absent {
            let (Some(git), Some(name)) =
                (file.parent(), file.file_name().and_then(|n| n.to_str()))
            else {
                continue;
            };
            if let Ok(d) = open_beneath(
                self.root.as_raw_fd(),
                git,
                libc::O_RDONLY | libc::O_DIRECTORY,
            ) {
                let _ = unlink(&d, name, false);
            }
        }
        let _turn = self.books.enter()?;
        self.running.unlock()?;
        settle(&self.books, &self.root)
    }
}
