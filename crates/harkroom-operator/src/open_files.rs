//! 열린 파일 한도 — 오퍼레이터가 뜰 때 무른 한도(soft)를 [`WANT`] 까지 올린다. 굳은 한도(hard)를 넘지 않고, 이미 더 높으면 두며,
//! 실패해도 그대로 뜬다. 여기서 뜬 자식(러너·하네스)도 이 한도를 물려받는다.

/// 올려 둘 값. macOS 가 프로세스 하나에 허락하는 기본 상한(10240)보다 낮다.
pub const WANT: u64 = 4096;

/// 새 무른 한도(순수) — 올릴 것이 없으면 `None`.
pub fn target(soft: u64, hard: u64) -> Option<u64> {
    let to = WANT.min(hard);
    (to > soft).then_some(to)
}

/// 한도를 올린다. (앞 값, 뒤 값)을 돌려준다.
#[cfg(unix)]
pub fn raise() -> std::io::Result<(u64, u64)> {
    let mut l = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `l` 은 이 함수의 지역 값이고 호출이 끝날 때까지 산다.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let before = l.rlim_cur;
    let Some(to) = target(before, l.rlim_max) else {
        return Ok((before, before));
    };
    l.rlim_cur = to;
    // SAFETY: 위와 같다. 굳은 한도는 읽은 값 그대로다.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &l) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((before, to))
}

/// 기동 때 한 번 — 올렸거나 실패했을 때만 한 줄 남긴다.
pub fn raise_and_log() {
    #[cfg(unix)]
    match raise() {
        Ok((a, b)) if a != b => eprintln!("open-files: 한도 {a} → {b}"),
        Ok(_) => {}
        Err(e) => eprintln!("open-files: 한도를 못 올렸다({})", e.kind()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_raises_and_never_past_the_hard_limit() {
        assert_eq!(target(256, u64::MAX), Some(WANT));
        assert_eq!(target(256, 1024), Some(1024));
        assert_eq!(target(WANT, u64::MAX), None);
        assert_eq!(target(10240, u64::MAX), None);
        assert_eq!(target(1024, 1024), None);
    }

    #[cfg(unix)]
    #[test]
    fn raising_twice_changes_nothing_the_second_time() {
        let (_, to) = raise().unwrap();
        assert_eq!(raise().unwrap(), (to, to));
    }
}
