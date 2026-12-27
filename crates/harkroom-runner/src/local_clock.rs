//! 턴을 시작한 때의 시계(정본 `mentionTurn.ts` 의 `now: new Date()` + `turnClockLine` 의 시스템 시간대) — 턴 프롬프트의
//! 「지금 시각」 줄 재료. TS 는 `Intl` 로 시간대 이름과 오프셋을 얻는다. 이 crate 에는 tz 데이터가 없어 이름은 `TZ` →
//! `/etc/localtime` 링크 대상에서, 그 순간의 오프셋은 OS 층(`harkroom_os::clock`)에서 얻는다.

use crate::prompt_turn::TurnClock;

/// 지금 이 기계의 시계.
pub fn turn_clock_now() -> TurnClock {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let utc_offset_minutes = utc_offset_minutes(now_ms.div_euclid(1000));
    let name = zone_name(
        std::env::var("TZ").ok().as_deref(),
        std::fs::read_link("/etc/localtime")
            .ok()
            .as_deref()
            .and_then(std::path::Path::to_str),
    );
    TurnClock {
        now_ms,
        time_zone: zone_label(name, utc_offset_minutes),
        utc_offset_minutes,
    }
}

/// 시간대 이름 — `TZ`(IANA 이름이면) → `/etc/localtime` 링크의 `zoneinfo/` 뒤 → 없으면 `UTC`.
pub fn zone_name(tz_env: Option<&str>, localtime_link: Option<&str>) -> String {
    if let Some(tz) = tz_env.map(|t| t.trim_start_matches(':'))
        && looks_iana(tz)
    {
        return tz.to_string();
    }
    if let Some(link) = localtime_link
        && let Some((_, name)) = link.split_once("zoneinfo/")
        && looks_iana(name)
    {
        return name.to_string();
    }
    "UTC".to_string()
}

fn looks_iana(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c))
}

/// 그 순간의 UTC 오프셋(분) — OS 층(`harkroom_os::clock`)에서 얻는다(유닉스 `tm_gmtoff`, Windows 시스템 시간대). 실패하면 0.
pub fn utc_offset_minutes(unix_secs: i64) -> i32 {
    harkroom_os::clock::utc_offset_minutes(unix_secs)
}

/// 줄에 실을 시간대 이름. IANA 이름을 못 찾았는데(`UTC` 로 떨어짐) 오프셋이 0 이 아니면 `UTC` 라고 쓰지 않는다 —
/// `(UTC, UTC+09:00)` 처럼 서로 어긋나는 줄이 된다. Windows 는 `/etc/localtime` 이 없어 `TZ` 가 없으면 늘 이 길이다.
pub fn zone_label(name: String, utc_offset_minutes: i32) -> String {
    if name == "UTC" && utc_offset_minutes != 0 {
        "local".to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_name_prefers_tz_then_localtime_link() {
        assert_eq!(zone_name(Some("Asia/Seoul"), None), "Asia/Seoul");
        assert_eq!(zone_name(Some(":Europe/Paris"), None), "Europe/Paris");
        assert_eq!(
            zone_name(None, Some("/var/db/timezone/zoneinfo/Asia/Seoul")),
            "Asia/Seoul"
        );
        assert_eq!(
            zone_name(Some(""), Some("/usr/share/zoneinfo/America/New_York")),
            "America/New_York"
        );
        assert_eq!(zone_name(None, None), "UTC");
        assert_eq!(zone_name(Some("/etc/x"), Some("/nowhere")), "UTC");
        assert_eq!(zone_name(Some("../../x"), None), "UTC");
    }

    #[test]
    fn zone_label_hides_utc_name_when_offset_is_not_zero() {
        assert_eq!(zone_label("UTC".into(), 0), "UTC");
        assert_eq!(zone_label("UTC".into(), 540), "local");
        assert_eq!(zone_label("Asia/Seoul".into(), 540), "Asia/Seoul");
    }

    #[test]
    fn clock_now_has_a_recent_time_and_sane_offset() {
        let c = turn_clock_now();
        assert!(c.now_ms > 1_700_000_000_000);
        assert!(c.utc_offset_minutes.abs() <= 14 * 60);
        assert!(!c.time_zone.is_empty());
    }
}
