//! 실행 파일 판정. 유닉스는 실행 비트, Windows 는 실행 비트가 없어 보통 파일이면 후보로 본다.
//!
//! Windows 에서 무엇을 실제로 띄울 수 있는지는 확장자(`.exe`·`.cmd`, `PATHEXT`)가 정한다 — 그 탐지는 부르는 쪽 몫이다(W4).

use std::path::Path;

/// 실행할 수 있는 보통 파일인가(심링크는 따라간다).
#[cfg(unix)]
pub fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// 실행할 수 있는 보통 파일인가(심링크는 따라간다). Windows 에는 실행 비트가 없다.
#[cfg(windows)]
pub fn is_executable_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}
