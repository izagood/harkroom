//! 홈 폴더 env. 오퍼레이터·러너·하네스 자리(자격증명·설정·워크스페이스)는 `HOME` 을 기준으로 잰다.
//! Windows 에는 `HOME` 이 보통 없고 `USERPROFILE` 이 그 자리다(W4).

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// `HOME` 이 비었을 때 넣을 값 — `USERPROFILE` 이 절대 경로일 때만. `HOME` 이 이미 있으면 `None`(사람이 정한 값을 덮지 않는다).
pub fn home_fallback(home: Option<&OsStr>, profile: Option<&OsStr>) -> Option<OsString> {
    if home.is_some_and(|h| !h.is_empty()) {
        return None;
    }
    let p = profile.filter(|p| !p.is_empty())?;
    Path::new(p).is_absolute().then(|| p.to_owned())
}

/// 프로세스 `main` 첫머리(스레드를 띄우기 전)에서 한 번 부른다. Windows 에서 `HOME` 이 없으면 `USERPROFILE` 로 채운다 —
/// 이 프로세스의 `HOME` 기반 자리와, env 를 물려받는 자식(러너·하네스)이 같은 홈을 본다. 유닉스는 아무것도 하지 않는다.
pub fn fill_home_from_profile() {
    #[cfg(windows)]
    if let Some(v) = home_fallback(
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
    ) {
        // SAFETY: main 첫머리에서, 다른 스레드가 env 를 읽거나 쓰기 전에 한 번만 부른다(문서 계약).
        unsafe { std::env::set_var("HOME", v) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_only_when_home_missing() {
        let abs = if cfg!(windows) {
            r"C:\Users\u"
        } else {
            "/home/u"
        };
        let o = |s: &str| OsString::from(s);
        assert_eq!(home_fallback(None, Some(&o(abs))), Some(o(abs)));
        assert_eq!(home_fallback(Some(&o("")), Some(&o(abs))), Some(o(abs)));
        assert_eq!(home_fallback(Some(&o(abs)), Some(&o(abs))), None);
        assert_eq!(home_fallback(None, Some(&o("relative"))), None);
        assert_eq!(home_fallback(None, Some(&o(""))), None);
        assert_eq!(home_fallback(None, None), None);
    }
}
