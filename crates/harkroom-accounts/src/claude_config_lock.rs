//! claude 가 `.claude.json` 을 고칠 때 쥐는 잠금(`<파일>.lock` **디렉터리**)을 러너와 오퍼레이터도 같은 규약으로 쥔다.
//!
//! claude 는 잠금을 쥔 채 파일을 읽고, 고치고, 통째로 바꿔 쓴다. 실측(2026-12-27, claude 2.1.358): 한 번에 0.1~1.8초 쥔다.
//! 우리가 그 사이 잠금 없이 쓰면 바로 다시 읽었을 때는 칸이 있지만, 곧이어 claude 가 옛 내용으로 덮어 사라진다.
//! 같은 잠금을 쥐면 claude 의 읽기~쓰기 사이에 끼지 않고, 그 뒤의 claude 는 우리가 적은 것을 읽고 이어 쓴다.
//!
//! 규약: 만들기(`mkdir`)가 되면 쥔 것이고 지우면 놓은 것이다. 쥔 쪽은 mtime 을 새로 찍으므로 [`STALE`] 넘게 그대로면 죽은 잠금이다.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// 이만큼 mtime 이 그대로면 쥔 프로세스가 죽은 것으로 본다(claude 와 같은 값).
const STALE: Duration = Duration::from_secs(10);
/// 잠금을 기다리는 상한 — 죽은 잠금이 낡을 때까지보다 길게.
const WAIT_MAX: Duration = Duration::from_secs(12);
const POLL: Duration = Duration::from_millis(20);

/// 쥔 잠금 — 놓일 때(drop) 지운다. 그새 남이 가져갔으면(mtime 이 다르면) 지우지 않는다.
#[derive(Debug)]
pub struct ConfigLock {
    dir: PathBuf,
    made: Option<SystemTime>,
}

fn mtime(dir: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(dir).ok()?.modified().ok()
}

fn lock_dir(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".lock");
    PathBuf::from(s)
}

impl ConfigLock {
    /// `file` 의 잠금을 쥔다. 상한까지 못 쥐었거나 만들 수 없으면 `None` — 부른 쪽은 잠금 없이 이어 간다(턴·로그인을 막지 않는다).
    pub fn acquire(file: &Path) -> Option<Self> {
        Self::acquire_within(file, WAIT_MAX, STALE)
    }

    fn acquire_within(file: &Path, wait: Duration, stale: Duration) -> Option<Self> {
        let dir = lock_dir(file);
        let started = Instant::now();
        loop {
            match fs::create_dir(&dir) {
                Ok(()) => {
                    let made = mtime(&dir);
                    return Some(Self { dir, made });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                // Windows 는 지우는 중인 폴더 자리에 만들기를 「권한 없음」으로 거절한다 — 곧 풀리므로 기다린다.
                Err(e) if cfg!(windows) && e.kind() == ErrorKind::PermissionDenied => {}
                Err(_) => return None,
            }
            let old = mtime(&dir)
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > stale);
            // 빈 디렉터리만 지워진다 — 잠금이 아닌 것(파일·내용 있는 폴더)은 건드리지 않는다.
            if old && fs::remove_dir(&dir).is_ok() {
                continue;
            }
            if started.elapsed() >= wait {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        if self.made.is_some() && mtime(&self.dir) != self.made {
            return;
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-cfglock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn holds_the_lock_directory_and_releases_it() {
        let d = tmp("hold");
        let f = d.join(".claude.json");
        let l = ConfigLock::acquire(&f).unwrap();
        assert!(d.join(".claude.json.lock").is_dir());
        drop(l);
        assert!(!d.join(".claude.json.lock").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn waits_until_the_holder_releases() {
        let d = tmp("wait");
        let f = d.join(".claude.json");
        let held = ConfigLock::acquire(&f).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let started = Instant::now();
        assert!(ConfigLock::acquire(&f).is_some());
        assert!(started.elapsed() >= Duration::from_millis(150));
        t.join().unwrap();
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn gives_up_on_a_live_lock_and_leaves_it() {
        let d = tmp("busy");
        let f = d.join(".claude.json");
        let held = ConfigLock::acquire(&f).unwrap();
        assert!(ConfigLock::acquire_within(&f, Duration::from_millis(60), STALE).is_none());
        assert!(d.join(".claude.json.lock").is_dir());
        drop(held);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn takes_over_a_dead_lock() {
        let d = tmp("stale");
        let f = d.join(".claude.json");
        fs::create_dir(d.join(".claude.json.lock")).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        let l = ConfigLock::acquire_within(&f, Duration::ZERO, Duration::from_millis(40));
        assert!(l.is_some());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_parent_is_not_waited_for() {
        let d = tmp("noparent");
        let started = Instant::now();
        assert!(ConfigLock::acquire(&d.join("x/.claude.json")).is_none());
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = fs::remove_dir_all(&d);
    }
}
