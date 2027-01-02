//! 샌드박스의 장부 폴더가 어디인가, 이 기기에서 샌드박스를 쓴 적이 있는가(리눅스). 오퍼레이터와 러너가 같은 답을 본다.

use std::ffi::{CStr, CString, OsStr};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const DIR: &str = ".harkroom-box";

pub fn books_in(home: &Path) -> PathBuf {
    home.join(DIR)
}

/// 이 사용자의 홈. 계정 정보에서 찾고, 없으면 `HOME` 을 본다. 둘째 값은 계정 정보에서 찾았는가.
pub fn find_home() -> Option<(PathBuf, bool)> {
    let env = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    let account = home()
        .or_else(|| home_after_name(&env("USER").or_else(|| env("LOGNAME")).unwrap_or_default()));
    match account {
        Some(h) => Some((h, true)),
        None => Some((fs::canonicalize(std::env::var_os("HOME")?).ok()?, false)),
    }
}

/// 샌드박스 안의 턴이 이 기기에서 한 번이라도 뜬 적이 있는가. 장부 폴더는 첫 턴보다 먼저 생기고 지워지지 않는다.
/// 있는지 모르면 `true` 다. 홈이 없으면 샌드박스도 뜨지 못한다. 한 번 `true` 였으면 이 프로세스에서는 계속 `true` 다.
pub fn used() -> bool {
    static SEEN: AtomicBool = AtomicBool::new(false);
    seen(&SEEN, || find_home().is_some_and(|(h, _)| used_in(&h)))
}

fn seen(before: &AtomicBool, look: impl FnOnce() -> bool) -> bool {
    if before.load(Ordering::SeqCst) {
        return true;
    }
    let now = look();
    if now {
        before.store(true, Ordering::SeqCst);
    }
    now
}

fn used_in(home: &Path) -> bool {
    !matches!(fs::symlink_metadata(books_in(home)), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// 번호로 찾은 홈. 링크를 푼다.
pub fn home() -> Option<PathBuf> {
    fs::canonicalize(home_of_uid()?).ok()
}

/// 이름으로 한 번 찾은 뒤 번호로 다시 묻는다.
pub fn home_after_name(user: &str) -> Option<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_counts_as_used_once_the_books_exist_or_cannot_be_read() {
        let d = std::env::temp_dir().join(format!("hk-os-boxes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        assert!(!used_in(&d));
        fs::create_dir(books_in(&d)).unwrap();
        assert!(used_in(&d));
        // 홈 자리가 폴더가 아니라 읽지 못한다.
        fs::write(d.join("file"), b"").unwrap();
        assert!(used_in(&d.join("file")));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn once_used_stays_used() {
        let s = AtomicBool::new(false);
        assert!(!seen(&s, || false));
        assert!(seen(&s, || true));
        assert!(seen(&s, || false));
    }
}
