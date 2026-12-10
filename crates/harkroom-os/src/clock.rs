//! 이 기계의 지역 시계 — 그 순간의 UTC 오프셋(분). 러너 「지금 시각」 줄의 재료(`harkroom-runner` `local_clock`).
//!
//! - 유닉스: libc `localtime_r` 의 `tm_gmtoff`(옮기기 전 러너 코드 그대로).
//! - Windows: UTC 를 FILETIME 으로 → `SystemTimeToTzSpecificLocalTime`(시스템 시간대, 그 순간의 일광 절약 포함)
//!   → 다시 FILETIME 으로 바꿔 두 값의 차이를 분으로 낸다.
//!
//! 실패하면 0(UTC 로 읽힌다).

/// 그 순간(`unix_secs`)의 UTC 오프셋(분). 실패하면 0.
#[cfg(unix)]
pub fn utc_offset_minutes(unix_secs: i64) -> i32 {
    let t: libc::time_t = unix_secs as libc::time_t;
    // SAFETY: `tm` 은 0 으로 채운 지역 값이고 `localtime_r` 은 그 자리에만 쓴다(스레드 안전 판).
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::localtime_r(&t, &mut tm) };
    if r.is_null() {
        return 0;
    }
    i32::try_from(tm.tm_gmtoff / 60).unwrap_or(0)
}

/// 그 순간(`unix_secs`)의 UTC 오프셋(분). 실패하면 0.
#[cfg(windows)]
pub fn utc_offset_minutes(unix_secs: i64) -> i32 {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    };

    let Some(utc_ticks) = unix_secs_to_filetime_ticks(unix_secs) else {
        return 0;
    };
    let utc_ft = FILETIME {
        dwLowDateTime: utc_ticks as u32,
        dwHighDateTime: (utc_ticks >> 32) as u32,
    };
    // SAFETY: 모든 포인터는 이 함수의 지역 값을 가리키고, 호출은 그 자리에만 쓴다. 시간대 정보는 null(시스템 시간대).
    unsafe {
        let mut utc_st: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&utc_ft, &mut utc_st) == 0 {
            return 0;
        }
        let mut local_st: SYSTEMTIME = std::mem::zeroed();
        if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_st, &mut local_st) == 0 {
            return 0;
        }
        let mut local_ft: FILETIME = std::mem::zeroed();
        if SystemTimeToFileTime(&local_st, &mut local_ft) == 0 {
            return 0;
        }
        let local_ticks =
            (u64::from(local_ft.dwHighDateTime) << 32) | u64::from(local_ft.dwLowDateTime);
        offset_minutes_from_ticks(utc_ticks, local_ticks)
    }
}

/// 1601-01-01 부터 100ns 단위(FILETIME). 1970 이전·넘침이면 None.
#[cfg(any(windows, test))]
fn unix_secs_to_filetime_ticks(unix_secs: i64) -> Option<u64> {
    const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
    let secs = unix_secs.checked_add(EPOCH_DIFF_SECS)?;
    u64::try_from(secs).ok()?.checked_mul(10_000_000)
}

/// 지역·UTC FILETIME 의 차이(분). ±14 시간을 넘으면 믿지 않고 0.
#[cfg(any(windows, test))]
fn offset_minutes_from_ticks(utc_ticks: u64, local_ticks: u64) -> i32 {
    let diff = i128::from(local_ticks) - i128::from(utc_ticks);
    let mins = diff / (10_000_000 * 60);
    if mins.abs() > 14 * 60 {
        return 0;
    }
    mins as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_ticks_from_unix_epoch() {
        assert_eq!(
            unix_secs_to_filetime_ticks(0),
            Some(116_444_736_000_000_000)
        );
        assert_eq!(
            unix_secs_to_filetime_ticks(1),
            Some(116_444_736_000_000_000 + 10_000_000)
        );
        assert_eq!(unix_secs_to_filetime_ticks(i64::MAX), None);
    }

    #[test]
    fn offset_from_ticks_is_signed_minutes_and_bounded() {
        let u = 116_444_736_000_000_000u64;
        assert_eq!(offset_minutes_from_ticks(u, u + 9 * 3600 * 10_000_000), 540);
        assert_eq!(
            offset_minutes_from_ticks(u, u - 5 * 3600 * 10_000_000),
            -300
        );
        assert_eq!(offset_minutes_from_ticks(u, u + 5 * 1800 * 10_000_000), 150);
        assert_eq!(offset_minutes_from_ticks(u, u + 15 * 3600 * 10_000_000), 0);
    }

    #[test]
    fn offset_now_is_sane() {
        assert!(utc_offset_minutes(1_765_000_000).abs() <= 14 * 60);
    }
}
