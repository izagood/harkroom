//! 상자 하나의 폴더. 명령이 끝나면 지운다.
//!
//! ```text
//! b.<번호>/
//!   s/        상자가 쓰는 임시 폴더. 그 안의 home 이 상자의 홈이다
//!   *.box     표식([`super::procs`]). 상자는 읽기만 한다
//!   lock      띄운 쪽이 살아 있는 동안 잡고 있다
//! ```
//!
//! 이름이 짧은 것은 유닉스 소켓의 경로에 길이 상한(104)이 있어서다.

use std::ffi::CString;
use std::fs::{DirBuilder, File, Permissions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::procs::Mark;

const PREFIX: &str = "b.";
/// 이보다 새 폴더에 잠금이 없으면 막 만드는 중으로 본다.
const FRESH: Duration = Duration::from_secs(60);

pub struct Seat {
    pub(super) dir: PathBuf,
    pub scratch: PathBuf,
    /// 비어 있으면 상자를 다 끝내지 못한 것이다. 폴더를 두어 다음에 치운다.
    mark: Option<Mark>,
    _lock: File,
}

impl Seat {
    /// `under` 는 링크를 푼 폴더다.
    pub fn new(under: &Path) -> io::Result<Self> {
        let mut raw = [0u8; 4];
        harkroom_os::rand::fill(&mut raw)?;
        let no: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let dir = under.join(format!("{PREFIX}{no}"));
        DirBuilder::new().mode(0o700).create(&dir)?;
        let made = || {
            // 잠근 뒤에 제 이름을 준다. 치우는 쪽은 잠기지 않은 `lock` 을 주인이 죽은 것으로 본다.
            let lock = File::create_new(dir.join("new"))?;
            lock.lock()?;
            std::fs::rename(dir.join("new"), dir.join("lock"))?;
            let scratch = dir.join("s");
            std::fs::create_dir(&scratch)?;
            std::fs::create_dir(scratch.join("home"))?;
            Ok((lock, scratch, Mark::new(&dir)?))
        };
        match made() {
            Ok((lock, scratch, mark)) => Ok(Self {
                dir,
                scratch,
                mark: Some(mark),
                _lock: lock,
            }),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    pub fn mark(&self) -> &Mark {
        self.mark.as_ref().expect("떨어질 때만 비운다")
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(mark) = self.mark.take() {
            clear(&self.dir, mark);
        }
    }
}

/// 상자를 끝내고 폴더를 지운다. 못 끝냈으면 표식을 그대로 두어 다음에 찾을 수 있게 한다.
fn clear(dir: &Path, mark: Mark) -> bool {
    if !mark.end(super::run::END_WAIT) {
        std::mem::forget(mark);
        return false;
    }
    drop(mark);
    remove(dir)
}

fn remove(dir: &Path) -> bool {
    if std::fs::remove_dir_all(dir).is_ok() {
        return true;
    }
    open_up(dir);
    std::fs::remove_dir_all(dir).is_ok()
}

/// 상자가 권한이나 표시를 바꿔 지우지 못하게 둔 것을 위에서부터 되돌린다. 링크는 따라가지 않는다. 상자의 프로세스를 모두 끝낸 뒤에만 부른다.
fn open_up(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if let Ok(c) = CString::new(path.as_os_str().as_bytes()) {
        // SAFETY: NUL 로 끝나는 살아 있는 글자다.
        unsafe { libc::lchflags(c.as_ptr(), 0) };
    }
    if meta.is_dir() {
        let _ = std::fs::set_permissions(path, Permissions::from_mode(0o700));
        for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
            open_up(&e.path());
        }
    }
}

/// 띄운 쪽이 죽어 남은 상자를 끝내고 치운다. 하나라도 못 끝냈으면 `false`.
pub fn clean_leftovers(under: &Path) -> io::Result<bool> {
    let mut all = true;
    for e in std::fs::read_dir(under)? {
        let e = e?;
        let Ok(meta) = e.metadata() else { continue };
        // SAFETY: 실패가 없는 부름이다.
        let mine = meta.is_dir() && meta.uid() == unsafe { libc::getuid() };
        if !mine || !is_seat(&e.file_name().to_string_lossy()) {
            continue;
        }
        let dir = e.path();
        let Ok(lock) = File::open(dir.join("lock")) else {
            let fresh = meta
                .modified()
                .is_ok_and(|t| t.elapsed().is_ok_and(|d| d < FRESH));
            if !fresh {
                remove(&dir);
            }
            continue;
        };
        if lock.try_lock().is_err() {
            continue;
        }
        match Mark::find(&dir) {
            Ok(Some(mark)) => all &= clear(&dir, mark),
            Ok(None) => {
                remove(&dir);
            }
            // 방금 주인이 스스로 지웠다.
            Err(_) => {}
        }
    }
    Ok(all)
}

fn is_seat(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|n| n.len() == 8 && n.bytes().all(|b| b.is_ascii_hexdigit()))
}
