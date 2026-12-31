//! 작업 폴더의 보호 이름과 git 설정을 상자에서 쓰기 금지로 묶는다.
//!
//! - 있는 것은 그대로 읽기 전용으로 덮는다. 없는 보호 이름은 **빈 자리를 만들어** 덮는다 — 안 그러면 상자가 새로 만들 수 있다.
//! - 만든 빈 자리는 만들기 **전에** 장부에 적고, 그 작업 폴더의 **마지막** 상자가 끝난 뒤에 치운다. 도우미가 강제로 죽으면 장부가
//!   남고, 다음 도우미가 뜨면서 치운다([`clean_leftovers`]).
//! - 빈 자리로 막을 수 없는 git 설정 파일은 「없던 파일」로 장부에 적는다. 장부는 상자가 아니라 작업 폴더의 것이라, 겹쳐 도는
//!   상자들이 같은 답을 본다. 상자가 끝날 때마다 지우고, 마지막 상자가 끝나야 장부에서 뺀다.
//! - 묶을 자리는 작업 폴더에서부터 링크를 따라가지 않고 연 fd 로 넘긴다. 다른 상자가 그 사이 폴더를 링크로 바꿔도 밖의 파일이
//!   상자에 들어오지 않는다.

use std::collections::BTreeSet;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use harkroom_proto::protected_names::{PROTECTED_LITERALS, is_protected};

/// 하위 저장소를 찾는 상한. 얕은 곳부터 본다.
const WALK_MAX: usize = 20_000;
const WALK_TIME: Duration = Duration::from_millis(300);
const REPOS_MAX: usize = 64;
/// 받은 코드가 쌓이는 폴더 — 안의 저장소는 이 턴이 여는 것이 아니다.
const WALK_SKIP: &[&str] = &["node_modules", "target", ".venv", "venv"];
/// git 폴더에 있으면 읽는 설정. 빈 파일로 미리 막으면 git 이 멈춰서, 없던 것은 장부에 적고 뒤에 지운다.
const GIT_EXTRA: &[&str] = &["config.worktree", "commondir"];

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
    /// 하위 저장소 가운데 묶지 못했거나 보지 못한 것이 있다.
    pub partial: bool,
}

/// 묶을 것을 모으는 동안의 값.
struct Found {
    pins: Vec<Pin>,
    /// 없던 git 설정 파일(작업 폴더 기준). 처음에는 장부에 이미 있던 것이다.
    absent: BTreeSet<PathBuf>,
    partial: bool,
}

/// 작업 폴더 하나의 장부와 잠금. 작업 폴더 밖, 도우미의 폴더에 둔다.
struct Books {
    journal: PathBuf,
    absent: PathBuf,
    running: PathBuf,
    turnstile: PathBuf,
}

impl Books {
    fn of(state: &Path, ws: &Path) -> io::Result<Self> {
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
            absent: state.join(format!("{key}.absent")),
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
        let mut text = Vec::new();
        for m in made {
            writeln!(text, "{} {} {}", m.dev, m.ino, m.name)?;
        }
        replace(&self.journal, &text)
    }

    /// 없던 git 설정 파일들. 이름에 줄바꿈이 들 수 있어 NUL 로 가른다.
    fn read_absent(&self) -> io::Result<BTreeSet<PathBuf>> {
        let bytes = match fs::read(&self.absent) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
            r => r?,
        };
        Ok(bytes
            .split(|b| *b == 0)
            .map(|b| PathBuf::from(OsString::from_vec(b.to_vec())))
            // 장부에 적을 수 있는 이름은 목록의 것뿐이다.
            .filter(|p| {
                GIT_EXTRA
                    .iter()
                    .any(|n| p.file_name() == Some(OsStr::new(n)))
                    && p.components().all(|c| matches!(c, Component::Normal(_)))
            })
            .collect())
    }

    fn write_absent(&self, files: &BTreeSet<PathBuf>) -> io::Result<()> {
        if files.is_empty() {
            return match fs::remove_file(&self.absent) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                r => r,
            };
        }
        let mut bytes = Vec::new();
        for p in files {
            bytes.extend_from_slice(p.as_os_str().as_bytes());
            bytes.push(0);
        }
        replace(&self.absent, &bytes)
    }
}

fn replace(p: &Path, content: &[u8]) -> io::Result<()> {
    let tmp = p.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(content)?;
    f.sync_all()?;
    fs::rename(&tmp, p)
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

fn names_in(dir: &OwnedFd, rel: &Path) -> io::Result<Vec<(OsString, fs::FileType)>> {
    let d = open_beneath(dir.as_raw_fd(), rel, libc::O_RDONLY | libc::O_DIRECTORY)?;
    let mut out = Vec::new();
    for e in fs::read_dir(format!("/proc/self/fd/{}", d.as_raw_fd()))? {
        let e = e?;
        match e.file_type() {
            Ok(ty) => out.push((e.file_name(), ty)),
            // 읽는 사이 사라졌다.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

const HERE: &str = ".";

/// 글자로 읽히는 이름만. 보호 이름은 모두 글자로 읽힌다.
fn text_names(dir: &OwnedFd) -> io::Result<impl Iterator<Item = String>> {
    Ok(names_in(dir, Path::new(HERE))?
        .into_iter()
        .filter_map(|(n, _)| n.into_string().ok()))
}

/// 치우기를 막는 폴더 권한을 푼다. 명령이 바꿔 둔 것일 수 있다.
fn open_up(dir: &OwnedFd) -> io::Result<()> {
    let mode = stat_fd(dir)?.mode() & 0o7777;
    fs::set_permissions(
        format!("/proc/self/fd/{}", dir.as_raw_fd()),
        fs::Permissions::from_mode(mode | 0o700),
    )
}

/// 치울 폴더를 한 칸씩 연다. 링크는 지나지 않는다.
fn open_to_clean(root: &OwnedFd, rel: &Path) -> io::Result<OwnedFd> {
    let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    let mut at = root.try_clone()?;
    for c in rel.components() {
        let next = Path::new(c.as_os_str());
        at = match open_beneath(at.as_raw_fd(), next, flags) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                open_up(&at)?;
                open_beneath(at.as_raw_fd(), next, flags)?
            }
            r => r?,
        };
    }
    Ok(at)
}

/// 없던 파일이 생겨 있으면 지운다. 지우지 못해 남은 것을 돌려준다.
fn remove_absent(root: &OwnedFd, files: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let gone = |r: io::Result<()>| match r {
        Ok(()) => true,
        // 폴더째 사라졌거나 다른 것이 됐다.
        Err(e) => matches!(
            e.raw_os_error(),
            Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)
        ),
    };
    files
        .iter()
        .filter(|file| {
            let (Some(git), Some(name)) =
                (file.parent(), file.file_name().and_then(|n| n.to_str()))
            else {
                return false;
            };
            match open_to_clean(root, git) {
                Ok(d) => !gone(unlink(&d, name, false)) && !gone(unlink(&d, name, true)),
                Err(e) => !gone(Err(e)),
            }
        })
        .cloned()
        .collect()
}

fn unlink(dir: &OwnedFd, name: &str, is_dir: bool) -> io::Result<()> {
    let c = CString::new(name)?;
    let flag = if is_dir { libc::AT_REMOVEDIR } else { 0 };
    let once = || {
        // SAFETY: 살아 있는 fd 와 NUL 로 끝나는 이름이다.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), flag) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    match once() {
        Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
            open_up(dir)?;
            once()
        }
        r => r,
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

/// 앞 도우미가 강제로 죽어 남긴 것을 치운다. 아직 도는 상자가 있으면 그대로 둔다.
pub fn clean_leftovers(ws: &Path, state: &Path) -> io::Result<()> {
    let books = Books::of(state, ws)?;
    let _turn = books.enter()?;
    settle(&books, &open_dir(ws)?)
}

/// 도는 상자가 없으면 장부를 비운다. [`Books::enter`] 를 쥔 채 부른다.
fn settle(books: &Books, root: &OwnedFd) -> io::Result<()> {
    let alone = lock_file(&books.running)?;
    if alone.try_lock().is_err() {
        return Ok(());
    }
    // 닫히기만 기다리면, 그 순간 다른 스레드가 띄우던 자식이 잠금을 잠깐 더 쥔다.
    alone.unlock()?;
    let made = books.read();
    if !made.is_empty() {
        remove_made(root, &made);
        fs::remove_file(&books.journal)?;
    }
    let absent = books.read_absent()?;
    if absent.is_empty() {
        return Ok(());
    }
    // 못 지운 것은 장부에 남겨 다음에 다시 본다.
    books.write_absent(&remove_absent(root, &absent))
}

/// 하네스가 찾는 글자는 아니지만 대소문자만 다른 보호 이름(`agents.md`).
fn is_case_variant(name: &str) -> bool {
    is_protected(name) && !PROTECTED_LITERALS.iter().any(|(n, _)| *n == name)
}

pub fn case_variants(ws: &Path) -> io::Result<BTreeSet<String>> {
    Ok(text_names(&open_dir(ws)?)?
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

    let there: BTreeSet<String> = text_names(&root)?.collect();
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
        partial: false,
    };
    let result = guard.pin_all(&mut made, &missing, &there, release);
    match result {
        Ok(found) => {
            // git 이 새 파일로 보는 것은 파일뿐이다(빈 폴더는 안 보인다).
            let hidden = made
                .iter()
                .filter(|m| PROTECTED_LITERALS.contains(&(m.name.as_str(), false)))
                .map(|m| m.name.clone())
                .collect();
            Ok((
                Guard {
                    partial: found.partial,
                    ..guard
                },
                found.pins,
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

impl Guard {
    fn pin_all(
        &self,
        made: &mut Vec<Made>,
        missing: &[(&str, bool)],
        there: &BTreeSet<String>,
        release: &[String],
    ) -> Result<Found, GuardError> {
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
        // 앞에 뜬 상자가 도는 중이면 그때 없던 것을 이어받는다. 지금 있는 것은 그 상자가 만든 것일 수 있다.
        let mut found = Found {
            pins: Vec::new(),
            absent: self.books.read_absent()?,
            partial: false,
        };
        remove_absent(&self.root, &found.absent);
        for name in text_names(&self.root)? {
            if is_protected(&name) && !release.contains(&name) {
                found.pins.push(
                    self.pin(Path::new(&name), true)
                        .map_err(|_| GuardError::Unpinnable(name))?,
                );
            }
        }
        self.pin_repos(&mut found)?;
        // 상자가 뜨기 전에 적는다.
        self.books.write_absent(&found.absent)?;
        Ok(found)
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

    /// 저장소마다 설정과 hook 을 묶는다. 맨 위 저장소를 못 묶으면 상자를 띄우지 않고, 하위의 것은 건너뛰고 알린다.
    fn pin_repos(&self, found: &mut Found) -> Result<(), GuardError> {
        let end = Instant::now() + WALK_TIME;
        let mut seen = 0usize;
        let mut repos = 0usize;
        let mut queue = std::collections::VecDeque::from([PathBuf::from(HERE)]);
        while let Some(dir) = queue.pop_front() {
            let top = dir == Path::new(HERE);
            let Ok(names) = names_in(&self.root, &dir) else {
                found.partial = true;
                continue;
            };
            for (name, ty) in names {
                seen += 1;
                let rel = if top {
                    PathBuf::from(&name)
                } else {
                    dir.join(&name)
                };
                if name == ".git" {
                    if repos >= REPOS_MAX && !top {
                        found.partial = true;
                        continue;
                    }
                    repos += 1;
                    let done = if ty.is_dir() {
                        self.pin_git_dir(&rel, found, 0)
                    } else {
                        self.pin(&rel, true).map(|p| found.pins.push(p))
                    };
                    if done.is_err() {
                        if top {
                            return Err(GuardError::Unpinnable(".git".into()));
                        }
                        found.partial = true;
                    }
                } else if ty.is_dir()
                    && !WALK_SKIP.iter().any(|s| name == *s)
                    // 이미 통째로 묶은 폴더 안에는 따로 묶을 것이 없다.
                    && !(top && found.pins.iter().any(|p| p.dest == self.ws.join(&rel)))
                {
                    queue.push_back(rel);
                }
            }
            if seen > WALK_MAX || Instant::now() > end {
                found.partial = true;
                return Ok(());
            }
        }
        Ok(())
    }

    /// git 폴더 하나: 폴더 자신은 이름을 못 바꾸게 제자리에 묶고, 설정과 hook 은 읽기 전용으로 덮는다.
    fn pin_git_dir(&self, git: &Path, found: &mut Found, depth: usize) -> io::Result<()> {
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
        found.pins.push(self.pin(git, false)?);
        for name in ["config", "hooks"] {
            found.pins.push(self.pin(&git.join(name), true)?);
        }
        let names = names_in(&self.root, git)?;
        for name in GIT_EXTRA {
            let file = git.join(name);
            if found.absent.contains(&file) {
                continue;
            }
            if names.iter().any(|(n, _)| n == name) {
                found.pins.push(self.pin(&file, true)?);
            } else {
                found.absent.insert(file);
            }
        }
        if names.iter().any(|(n, t)| n == "modules" && t.is_dir()) {
            if depth < 3 {
                self.pin_modules(&git.join("modules"), found, depth + 1)?;
            } else {
                found.partial = true;
            }
        }
        Ok(())
    }

    /// 하위 모듈의 git 폴더는 `.git/modules/<이름>` 에 있고 이름에 `/` 가 들 수 있다.
    fn pin_modules(&self, dir: &Path, found: &mut Found, depth: usize) -> io::Result<()> {
        if depth > 6 {
            found.partial = true;
            return Ok(());
        }
        for (name, ty) in names_in(&self.root, dir)? {
            if !ty.is_dir() {
                continue;
            }
            if found.pins.len() > REPOS_MAX * 4 {
                found.partial = true;
                return Ok(());
            }
            let sub = dir.join(&name);
            if names_in(&self.root, &sub)?.iter().any(|(n, _)| n == "HEAD") {
                self.pin_git_dir(&sub, found, depth)?;
            } else {
                self.pin_modules(&sub, found, depth + 1)?;
            }
        }
        Ok(())
    }

    /// 상자가 끝난 뒤 부른다.
    pub fn finish(self) -> io::Result<()> {
        let _turn = self.books.enter()?;
        // 다른 상자가 돌고 있어도 지금 지운다. 장부에는 마지막 상자가 끝날 때까지 남는다.
        remove_absent(&self.root, &self.books.read_absent()?);
        self.running.unlock()?;
        settle(&self.books, &self.root)
    }
}
