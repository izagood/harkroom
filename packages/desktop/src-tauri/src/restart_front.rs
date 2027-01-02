//! 앱이 **스스로 다시 뜬 때만** 새 앱을 앞으로 가져온다(macOS).
//!
//! ## 왜 필요한가
//!
//! 업데이트 설치 뒤와 전체 디스크 접근의 「다시 시작」은 `plugin-process` 의 relaunch 를 부른다. tauri 2.12 는 그때 새 앱을
//! `open -n -g` 로 띄운다(`tauri/src/process.rs`). `-g` 는 「뒤에서 열기」라 새 앱의 창이 다른 앱 뒤에 남는다(실물 확인
//! 2026-12-28). 2.11 은 실행 파일을 직접 띄워 앞으로 왔다.
//!
//! ## 왜 `set_focus` 가 아닌가
//!
//! 이미 부르고 있다 — tao 는 기동 때, `show_after_restore` 는 창을 보일 때 `activateIgnoringOtherApps` 를 부른다. 그래도 뒤에
//! 남았다. 그래서 `open <번들>`(`-g`·`-n` 없이)로 LaunchServices 에 청한다: 이미 떠 있는 앱을 앞으로 부르는 길이고,
//! 우리 앱에는 Dock 클릭과 같은 `RunEvent::Reopen` 으로 온다.
//!
//! ## 어떻게 재시작인지 아는가
//!
//! 옛 앱이 재시작 종료(`RESTART_EXIT_CODE`) 때 앱 데이터 폴더에 자기 pid 와 시각을 적고, 새 앱이 뜨자마자 읽고 지운다. 표지가
//! 없거나 낡았으면 아무것도 하지 않는다 — 평소 실행·로그인 자동 시작·`open -g` 는 지금 동작 그대로다.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE_NAME: &str = "restart-front";
/// 이보다 오래된 표지는 버린다 — 재시작이 실패해 남은 표지가 나중 실행을 앞으로 끌어오지 않게 한다.
const FRESH: Duration = Duration::from_secs(120);
/// 옛 앱이 끝나기를 기다리는 한도. 옛 앱이 살아 있을 때 `open` 하면 그쪽이 앞으로 올 수 있다.
const OLD_APP_EXIT: Duration = Duration::from_secs(5);

/// 옛 앱: 재시작하러 끝나기 직전에 부른다. 못 적어도 재시작은 그대로 간다(창이 뒤에 남을 뿐이다).
pub fn mark(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    if let Err(e) = std::fs::write(dir.join(FILE_NAME), format!("{} {}", std::process::id(), now_secs())) {
        eprintln!("harkroom: 재시작 표지를 못 적었다 — {e}");
    }
}

/// 새 앱: 표지를 읽고 지운다. 방금 재시작한 것이면 옛 앱의 pid.
pub fn take(dir: &Path) -> Option<i32> {
    let file = dir.join(FILE_NAME);
    let text = std::fs::read_to_string(&file).ok()?;
    // 지우지 못한 표지는 쓰지 않는다 — 다음 실행이 또 읽는다.
    std::fs::remove_file(&file).ok()?;
    parse(&text, now_secs())
}

/// 새 앱: 옛 앱이 끝난 뒤 이 앱을 앞으로 부른다. 기다림이 있어 자기 스레드에서 돈다.
pub fn bring_to_front(old_pid: i32) {
    let Some(bundle) = std::env::current_exe().ok().and_then(|exe| bundle_root(&exe)) else {
        return;
    };
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while is_alive(old_pid) {
            if start.elapsed() > OLD_APP_EXIT {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        match std::process::Command::new("/usr/bin/open").arg(&bundle).stdin(std::process::Stdio::null()).output() {
            Ok(o) if o.status.success() => {}
            Ok(o) => eprintln!("harkroom: 재시작 뒤 앞으로 못 불렀다 — {}", String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) => eprintln!("harkroom: 재시작 뒤 앞으로 못 불렀다 — {e}"),
        }
    });
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn parse(text: &str, now: u64) -> Option<i32> {
    let (pid, at) = text.trim().split_once(' ')?;
    let pid: i32 = pid.parse().ok()?;
    let age = now.checked_sub(at.parse().ok()?)?;
    (pid > 1 && age <= FRESH.as_secs()).then_some(pid)
}

/// `X.app/Contents/MacOS/<실행 파일>` 의 `X.app`. 번들이 아니면 `None` — 그때 tauri 는 실행 파일을 직접 띄운다.
pub fn bundle_root(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let root = contents.parent()?;
    (macos.ends_with("MacOS") && contents.ends_with("Contents") && root.extension()? == "app").then(|| root.to_path_buf())
}

fn is_alive(pid: i32) -> bool {
    // SAFETY: 신호 0 은 아무것도 보내지 않고 그 pid 가 있는지만 본다.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 방금_적은_표지만_재시작으로_읽는다() {
        assert_eq!(parse("4321 1000", 1000), Some(4321));
        assert_eq!(parse("4321 1000", 1120), Some(4321));
        assert_eq!(parse("4321 1000", 1121), None);
        // 시계가 뒤로 간 표지·깨진 표지·프로세스 묶음을 뜻하는 pid
        assert_eq!(parse("4321 1000", 999), None);
        for bad in ["", "4321", "x 1000", "4321 x", "0 1000", "-1 1000", "1 1000"] {
            assert_eq!(parse(bad, 1000), None, "{bad:?}");
        }
    }

    #[test]
    fn 표지는_한_번만_쓰인다() {
        let dir = std::env::temp_dir().join(format!("harkroom-restart-front-{}", std::process::id()));
        assert_eq!(take(&dir), None);
        mark(&dir);
        assert_eq!(take(&dir), Some(std::process::id() as i32));
        assert_eq!(take(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 번들_안의_실행_파일만_앱으로_본다() {
        assert_eq!(bundle_root(Path::new("/A/Harkroom.app/Contents/MacOS/x")), Some(PathBuf::from("/A/Harkroom.app")));
        assert_eq!(bundle_root(Path::new("/w/target/debug/x")), None);
        assert_eq!(bundle_root(Path::new("/A/Harkroom/Contents/MacOS/x")), None);
    }

    #[test]
    fn 끝난_프로세스를_가린다() {
        assert!(is_alive(std::process::id() as i32));
        let mut child = std::process::Command::new("/bin/sleep").arg("0").spawn().unwrap();
        let pid = child.id() as i32;
        child.wait().unwrap();
        assert!(!is_alive(pid));
    }
}
