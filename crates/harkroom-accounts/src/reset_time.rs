//! 하네스가 적는 「한도가 풀리는 때」 글자(`7pm (Asia/Seoul)`·`Sep 29 at 5:29am (Asia/Seoul)`) → 시각.
//!
//! 오퍼레이터는 `claude -p /usage` 출력에서, 러너는 한도 오류 줄에서 같은 꼴을 읽는다. 해석을 두 벌로 두면 한쪽만
//! 바뀌는 날 화면의 풀리는 때와 서버에 실은 기다림이 어긋난다 — 그래서 여기 한 벌이다(원래 오퍼레이터 `provider_usage/cli.rs`).

use std::sync::LazyLock;

use regex::Regex;

use crate::tz::{civil_from_days, days_from_civil};

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAY_MS: f64 = 86_400_000.0;

/// 그 시간대의 벽시계 시각 → epoch ms. TS `zonedToEpoch` 와 같게 추정값의 오프셋으로 한 번 보정한다
/// (DST 경계 1시간 오차는 감수). `mo` 는 0부터.
fn zoned_to_epoch(y: i64, mo: i64, d: i64, h: i64, mi: i64, tz: &str) -> Option<f64> {
    let zone = crate::tz::load(tz)?;
    let guess_s = days_from_civil(y, mo + 1, d) * 86_400 + h * 3600 + mi * 60;
    Some((guess_s - zone.offset_at(guess_s)) as f64 * 1000.0)
}

static RESET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:([A-Za-z]{3})[a-z]*\.? (\d{1,2})(?:,? at)? )?(\d{1,2})(?::(\d{2}))?\s*(am|pm)\s*\(([^)]+)\)\s*$")
        .expect("reset regex")
});

/// TS `parseClaudeReset` — `resets Sep 29 at 5:29am (Asia/Seoul)` · `7pm (Asia/Seoul)` → epoch ms.
/// 연도는 출력에 없으므로 지금 이후로 가장 가까운 해로 잡는다.
pub fn parse_claude_reset(text: &str, now: f64) -> Option<f64> {
    let m = RESET_RE.captures(text.trim())?;
    let num = |i: usize| m.get(i).and_then(|g| g.as_str().parse::<i64>().ok());
    let mut hour = num(3)? % 12;
    if m[5].eq_ignore_ascii_case("pm") {
        hour += 12;
    }
    let minute = num(4).unwrap_or(0);
    let tz = &m[6];
    let (mut year, now_m, now_d) = civil_from_days((now / DAY_MS).floor() as i64);
    let dated = m.get(1).is_some();
    let (month, day) = if let Some(mon) = m.get(1) {
        let lower = mon.as_str().to_ascii_lowercase();
        (MONTHS.iter().position(|x| *x == lower)? as i64, num(2)?)
    } else {
        // 날짜가 없으면 "오늘" — 이미 지났으면 내일이다.
        (now_m - 1, now_d)
    };
    let mut at = zoned_to_epoch(year, month, day, hour, minute, tz)?;
    if !dated && at < now {
        at += DAY_MS;
    }
    if dated && at < now - DAY_MS {
        year += 1;
        at = zoned_to_epoch(year, month, day, hour, minute, tz)?;
    }
    Some(at)
}

/// epoch ms → `2026-09-28T19:00:00Z`(RFC 3339, UTC, 초까지). 유한하지 않거나 서기 1~9999 밖이면 `None`.
pub fn rfc3339_utc(ms: f64) -> Option<String> {
    if !ms.is_finite() {
        return None;
    }
    let s = (ms / 1000.0).floor() as i64;
    let (days, rem) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    let (y, mo, d) = civil_from_days(days);
    if !(1..=9999).contains(&y) {
        return None;
    }
    Some(format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
}

/// 풀리는 때 글자 → 서버 `message.fail` 의 `waitUntil`(RFC 3339). 못 읽으면 `None` — 그 실패는 기다림이 아니다.
pub fn reset_wait_until(text: &str, now_ms: f64) -> Option<String> {
    rfc3339_utc(parse_claude_reset(text, now_ms)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-09-28T17:45:00Z
    const NOW: f64 = 1_790_617_500_000.0;

    #[test]
    fn rfc3339_is_utc_seconds() {
        assert_eq!(rfc3339_utc(0.0).as_deref(), Some("1970-01-01T00:00:00Z"));
        assert_eq!(rfc3339_utc(NOW).as_deref(), Some("2026-09-28T17:45:00Z"));
        assert_eq!(
            rfc3339_utc(NOW + 999.0).as_deref(),
            Some("2026-09-28T17:45:00Z")
        );
        assert_eq!(rfc3339_utc(-1.0).as_deref(), Some("1969-12-31T23:59:59Z"));
        assert_eq!(rfc3339_utc(f64::NAN), None);
        assert_eq!(rfc3339_utc(f64::INFINITY), None);
        assert_eq!(rfc3339_utc(1e18), None);
    }

    #[test]
    fn harness_limit_line_times_become_wait_until() {
        // 러너가 한도 오류 줄에서 떼어 낸 글자 그대로(`turn_policy::quota_from_text`).
        assert_eq!(
            reset_wait_until("7pm (UTC)", NOW).as_deref(),
            Some("2026-09-28T19:00:00Z")
        );
        assert_eq!(
            reset_wait_until("4:10pm (UTC)", NOW).as_deref(),
            Some("2026-09-29T16:10:00Z")
        );
        assert_eq!(
            reset_wait_until("Dec 3 at 3pm (UTC)", NOW).as_deref(),
            Some("2026-12-03T15:00:00Z")
        );
    }

    #[test]
    fn unreadable_text_is_not_a_wait() {
        for bad in [
            "",
            "soon",
            "11pm",
            "7pm (Not/AZone)",
            "7pm (../../etc/passwd)",
        ] {
            assert_eq!(reset_wait_until(bad, NOW), None, "{bad}");
        }
    }
}
