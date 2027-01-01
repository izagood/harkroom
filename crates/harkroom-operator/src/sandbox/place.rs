//! 작업 폴더의 장부를 두는 곳. OS 사용자마다 **하나**다.
//!
//! - 자리는 도우미가 스스로 정한다: 계정 정보에 적힌 홈의 `.harkroom-box`. 환경 변수도, 띄운 쪽이 준 값도 보지 않는다 —
//!   에이전트나 커뮤니티가 달라도 같은 작업 폴더면 같은 장부를 본다.
//! - 장부의 꼴에는 판 번호가 있다(`version`). 모르는 판이면 아무것도 지우지 않고 거절한다. 판을 올리는 쪽은 `*.use` 가
//!   모두 풀려 있을 때만 옮긴다.
//! - 도우미가 사는 동안 `<열쇠>.use` 를 함께 쥔다. 쓰이고 있는 작업 폴더의 안이나 위는 새 작업 폴더가 될 수 없다.
//!   같은 폴더는 여럿이 함께 쓴다.
//! - 치울 것이 적힌 장부(`*.made`·`*.absent`)가 남아 있으면 `*.use` 도 남는다 — 어느 작업 폴더의 것인지는 거기에만 적혀 있다.
//! - `*.use` 를 만들고 지우고 쥐는 일은 모두 `all` 을 쥔 채 한다. 그래서 지운 파일을 누가 쥐고 있는 일이 없다.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const DIR: &str = ".harkroom-box";
const VERSION: &[u8] = b"1\n";

#[derive(Debug)]
pub enum PlaceError {
    /// 계정 정보에서 홈을 찾지 못했다.
    NoHome,
    /// 장부 폴더가 이 사용자만의 폴더가 아니다.
    NotOurs,
    /// 모르는 판의 장부다.
    Version,
    /// 쓰이고 있는 다른 작업 폴더의 안이나 위다.
    Overlaps,
    /// 작업 폴더와 장부 폴더가 겹친다.
    HoldsBooks,
    Io(io::Error),
}

impl PlaceError {
    /// 러너와 로그에 적는 낱말. 경로는 싣지 않는다.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoHome => "no_home",
            Self::NotOurs => "books_not_private",
            Self::Version => "books_version",
            Self::Overlaps => "workspace_overlaps",
            Self::HoldsBooks => "bad_plan",
            Self::Io(_) => "bad_state",
        }
    }
}

impl From<io::Error> for PlaceError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 이 OS 사용자의 장부 폴더.
///
/// 계정 서버를 쓰는 기기(sssd)는 이름으로 한 번 찾기 전까지 번호로는 없다고 답할 때가 있다. 그래서 못 찾으면 `user` 로 한 번
/// 찾고 다시 묻는다. 그 답은 쓰지 않는다 — 자리는 늘 번호로 찾은 홈이라, 이름이 틀려도 다른 자리가 되지 않는다.
pub fn books_dir(user: &str) -> Result<PathBuf, PlaceError> {
    let home = home()
        .or_else(|| home_after_name(user))
        .ok_or(PlaceError::NoHome)?;
    Ok(books_in(&home))
}

pub(super) fn books_in(home: &Path) -> PathBuf {
    home.join(DIR)
}

/// 번호로 찾은 홈. 링크를 푼다.
pub(super) fn home() -> Option<PathBuf> {
    fs::canonicalize(home_of_uid()?).ok()
}

/// 이름으로 한 번 찾은 뒤 번호로 다시 묻는다.
pub(super) fn home_after_name(user: &str) -> Option<PathBuf> {
    let name = CString::new(user).ok()?;
    entry(|e, buf, len, found| {
        // SAFETY: NUL 로 끝나는 이름이고, 나머지는 `entry` 가 준 살아 있는 값들이다.
        unsafe { libc::getpwnam_r(name.as_ptr(), e, buf, len, found) }
    });
    home()
}

fn home_of_uid() -> Option<PathBuf> {
    entry(|e, buf, len, found| {
        // SAFETY: `entry` 가 준 살아 있는 값들이다.
        unsafe { libc::getpwuid_r(libc::getuid(), e, buf, len, found) }
    })
}

/// 계정 정보의 한 줄을 `ask` 로 찾아 그 홈을 돌려준다.
fn entry(
    ask: impl Fn(
        *mut libc::passwd,
        *mut libc::c_char,
        libc::size_t,
        *mut *mut libc::passwd,
    ) -> libc::c_int,
) -> Option<PathBuf> {
    let mut buf = vec![0u8; 4096];
    loop {
        // SAFETY: 0 으로 채운 값이 올바른 값이다.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        let r = ask(&mut entry, buf.as_mut_ptr().cast(), buf.len(), &mut found);
        if r == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if r != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: 찾았으면 `buf` 안의 NUL 로 끝나는 글자를 가리킨다.
        let dir = unsafe { CStr::from_ptr(entry.pw_dir) };
        let dir = PathBuf::from(OsStr::from_bytes(dir.to_bytes()));
        return dir.is_absolute().then_some(dir);
    }
}

pub(super) fn lock_file(p: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(p)
}

/// 통째로 바꿔 쓴다.
pub(super) fn replace(p: &Path, content: &[u8]) -> io::Result<()> {
    let tmp = p.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(content)?;
    f.sync_all()?;
    fs::rename(&tmp, p)
}

/// 쥔 작업 폴더 하나. 떨어지거나 [`Place::leave`] 를 부르면 놓는다.
pub struct Place {
    ws: PathBuf,
    dir: PathBuf,
    key: String,
    using: File,
    left: AtomicBool,
}

impl Place {
    /// `ws` 는 링크를 푼 경로다([`super::plan::Plan`] 이 확인한다).
    pub fn open(ws: &Path, dir: &Path) -> Result<Self, PlaceError> {
        if dir.starts_with(ws) || ws.starts_with(dir) {
            return Err(PlaceError::HoldsBooks);
        }
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let m = fs::symlink_metadata(dir)?;
        // SAFETY: 실패가 없는 부름이다.
        if !m.is_dir() || m.uid() != unsafe { libc::getuid() } || m.mode() & 0o077 != 0 {
            return Err(PlaceError::NotOurs);
        }
        let all = lock_all(dir)?;
        check_version(dir)?;
        let hash = ring::digest::digest(&ring::digest::SHA256, ws.as_os_str().as_bytes());
        let key: String = hash.as_ref()[..12]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        look_at_others(dir, &key, ws)?;
        let path = dir.join(format!("{key}.use"));
        let using = lock_file(&path)?;
        using.lock_shared()?;
        // 함께 쓰는 쪽이 있으면 이미 같은 글자다.
        if fs::read(&path)? != ws.as_os_str().as_bytes() {
            using.set_len(0)?;
            (&using).write_all(ws.as_os_str().as_bytes())?;
        }
        drop(all);
        Ok(Self {
            ws: ws.to_path_buf(),
            dir: dir.to_path_buf(),
            key,
            using,
            left: AtomicBool::new(false),
        })
    }

    pub fn workspace(&self) -> &Path {
        &self.ws
    }

    /// 이 작업 폴더의 장부 파일.
    pub(super) fn file(&self, kind: &str) -> PathBuf {
        self.dir.join(format!("{}.{kind}", self.key))
    }

    /// 샌드박스 안의 턴이 시작했다고 적는다([`crate::turn_mix`]).
    pub(super) fn mark_boxed(&self) -> io::Result<()> {
        crate::turn_mix::mark(&self.dir.join(crate::turn_mix::BOXED_FILE))
    }

    /// 놓고, 마지막이면 표시를 치운다. 다른 스레드가 아직 이것을 들고 있어도 된다. 도는 상자가 없을 때 부르고, 뒤에는 상자를 띄우지 않는다.
    pub fn leave(&self) {
        if self.left.swap(true, Ordering::SeqCst) {
            return;
        }
        let Ok(_all) = lock_all(&self.dir) else {
            return;
        };
        let _ = self.using.unlock();
        if self.using.try_lock().is_ok() {
            forget(&self.dir, &self.key);
            let _ = self.using.unlock();
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.leave();
    }
}

fn lock_all(dir: &Path) -> io::Result<File> {
    let f = lock_file(&dir.join("all"))?;
    f.lock()?;
    Ok(f)
}

/// 처음이면 판 번호를 적는다. 번호 없이 다른 것이 있으면 모르는 판이다.
fn check_version(dir: &Path) -> Result<(), PlaceError> {
    let path = dir.join("version");
    match fs::read(&path) {
        Ok(v) if v == VERSION => return Ok(()),
        Ok(_) => return Err(PlaceError::Version),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    for e in fs::read_dir(dir)? {
        if !["all", "version.tmp"]
            .iter()
            .any(|n| e.as_ref().is_ok_and(|e| e.file_name() == *n))
        {
            return Err(PlaceError::Version);
        }
    }
    Ok(replace(&path, VERSION)?)
}

/// 쓰이고 있는 다른 작업 폴더와 겹치는지 본다. 도우미가 죽어 남은 표시는 치운다. `all` 을 쥔 채 부른다.
fn look_at_others(dir: &Path, key: &str, ws: &Path) -> Result<(), PlaceError> {
    for e in fs::read_dir(dir)? {
        let name = e?.file_name();
        let Some(other) = name.to_str().and_then(|n| n.strip_suffix(".use")) else {
            continue;
        };
        if other == key {
            continue;
        }
        let path = dir.join(&name);
        let f = lock_file(&path)?;
        match f.try_lock() {
            Ok(()) => forget(dir, other),
            Err(TryLockError::WouldBlock) => {
                let bytes = fs::read(&path)?;
                let used = Path::new(OsStr::from_bytes(&bytes));
                if used.starts_with(ws) || ws.starts_with(used) {
                    return Err(PlaceError::Overlaps);
                }
            }
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Ok(())
}

/// 아무도 안 쓰는 작업 폴더의 표시를 지운다. 치울 것이 적힌 장부가 있으면 모두 남긴다. `all` 을 쥔 채 부른다.
fn forget(dir: &Path, key: &str) {
    let file = |kind: &str| dir.join(format!("{key}.{kind}"));
    if file("made").exists() || file("absent").exists() {
        return;
    }
    for kind in ["running", "lock", "use"] {
        let _ = fs::remove_file(file(kind));
    }
}
