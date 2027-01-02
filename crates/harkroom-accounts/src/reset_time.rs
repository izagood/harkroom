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
const MINUTE_MS: f64 = 60_000.0;
/// 풀리는 때가 이만큼 안에 지났으면 다음 날이 아니라 방금 지난 그때로 읽는다. 하네스는 분까지만 적어(`1:19am` 이 실제로는
/// 01:19:47) 그 분 안에 다시 걸린 한도는 이미 지난 시각으로 보인다. 몇 분은 줄을 늦게 읽는 때와 시계 차이의 여유다.
const JUST_PASSED_MS: f64 = 5.0 * MINUTE_MS;

/// 그 시간대의 벽시계 시각 → epoch ms. TS `zonedToEpoch` 와 같게 추정값의 오프셋으로 한 번 보정한다
/// (DST 경계 1시간 오차는 감수). `mo` 는 0부터.
fn zoned_to_epoch(y: i64, mo: i64, d: i64, h: i64, mi: i64, tz: &str) -> Option<f64> {
    let zone = crate::tz::load(tz)?;
    let guess_s = days_from_civil(y, mo + 1, d) * 86_400 + h * 3600 + mi * 60;
    Some((guess_s - zone.offset_at(guess_s)) as f64 * 1000.0)
}

static RESET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:([A-Za-z]{3})[a-z]*\.? (\d{1,2})(?:,? at|,)? )?(\d{1,2})(?::(\d{2}))?\s*(am|pm)\s*\(([^)]+)\)\s*$")
        .expect("reset regex")
});

/// TS `parseClaudeReset` — `resets Sep 29 at 5:29am (Asia/Seoul)` · `7pm (Asia/Seoul)` → epoch ms.
/// 연도는 출력에 없으므로 지금 이후로 가장 가까운 해로 잡는다. 날짜가 없으면 **그 시간대의** 오늘이고, 이미 지났으면 내일이다.
/// 방금 지난 때([`JUST_PASSED_MS`])는 곧 다시 해 볼 시각(지금보다 뒤, 길어야 1분)으로 준다.
pub fn parse_claude_reset(text: &str, now: f64) -> Option<f64> {
    let m = RESET_RE.captures(text.trim())?;
    let num = |i: usize| m.get(i).and_then(|g| g.as_str().parse::<i64>().ok());
    let mut hour = num(3)? % 12;
    if m[5].eq_ignore_ascii_case("pm") {
        hour += 12;
    }
    let minute = num(4).unwrap_or(0);
    let tz = &m[6];
    let now_s = (now / 1000.0).floor() as i64;
    let today = (now_s + crate::tz::load(tz)?.offset_at(now_s)).div_euclid(86_400);
    let (mut year, now_m, now_d) = civil_from_days(today);
    let dated = m.get(1).is_some();
    let (month, day) = if let Some(mon) = m.get(1) {
        let lower = mon.as_str().to_ascii_lowercase();
        (MONTHS.iter().position(|x| *x == lower)? as i64, num(2)?)
    } else {
        (now_m - 1, now_d)
    };
    let mut at = zoned_to_epoch(year, month, day, hour, minute, tz)?;
    if let Some(soon) = just_passed(at, now) {
        return Some(soon);
    }
    if !dated && at < now {
        let (y, mo, d) = civil_from_days(today + 1);
        at = zoned_to_epoch(y, mo - 1, d, hour, minute, tz)?;
    }
    if dated && at < now - DAY_MS {
        year += 1;
        at = zoned_to_epoch(year, month, day, hour, minute, tz)?;
    }
    Some(at)
}

/// 방금([`JUST_PASSED_MS`] 안에) 지난 때면 곧 다시 해 볼 시각 — 적힌 분이 끝나는 때, 그것도 지났으면 1분 뒤.
fn just_passed(at: f64, now: f64) -> Option<f64> {
    if at > now || now - at >= JUST_PASSED_MS {
        return None;
    }
    let minute_end = at + MINUTE_MS;
    Some(if minute_end > now {
        minute_end
    } else {
        now + MINUTE_MS
    })
}

static CODEX_RETRY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\btry again at (?:([a-z]{3}) (\d{1,2})(?:st|nd|rd|th), (\d{4}) )?(\d{1,2}):(\d{2}) (am|pm)\.?\s*$")
        .expect("codex retry regex")
});

/// codex 가 한도 오류 문장 끝에 적는 때(`… or try again at 11:04 PM.` · `… Try again at Jan 2nd, 2027 3:09 PM.`) → epoch ms.
///
/// codex 는 제 프로세스의 지역 시간대로 적고 시간대 이름은 안 적는다(`format_retry_timestamp`, 0.154.0·0.180.0 에서 같다). 풀리는 날이
/// 적는 날과 같으면 시각만, 다르면 연도까지 붙은 날짜를 적는다 — 그래서 날짜가 없으면 `now` 의 **그날**이고 다음 날로 넘기지 않는다.
/// `now` 는 그 문장이 적힌 때, `offset_secs` 는 그 순간의 지역 UTC 오프셋(초)이다.
///
/// codex 는 초를 버리고 적는다(실측 23:04:58 에 풀리는 한도가 「11:04 PM」). 적힌 분의 처음으로 읽으면 아직 안 풀린 계정을 다시 고르므로
/// 그 **분이 끝나는 때**를 준다. 방금 지난 때는 [`parse_claude_reset`] 처럼 곧 다시 해 볼 시각으로 주고, 그보다 오래 지난 때는 `None` 이다.
pub fn parse_codex_retry(text: &str, now: f64, offset_secs: &dyn Fn(i64) -> i64) -> Option<f64> {
    let m = CODEX_RETRY_RE.captures(text)?;
    let num = |i: usize| m.get(i).and_then(|g| g.as_str().parse::<i64>().ok());
    let (hour12, minute) = (num(4)?, num(5)?);
    if !(1..=12).contains(&hour12) || minute > 59 {
        return None;
    }
    let hour = hour12 % 12
        + if m[6].eq_ignore_ascii_case("pm") {
            12
        } else {
            0
        };
    let on_day = |day: i64| {
        let wall = day * 86_400 + hour * 3600 + minute * 60;
        // 벽시계 값으로 잰 오프셋은 일광 절약이 바뀌는 날 어긋날 수 있어, 그것으로 얻은 순간에서 한 번 더 잰다.
        let guess = wall - offset_secs(wall);
        (wall - offset_secs(guess)) as f64 * 1000.0
    };
    let at = if let Some(mon) = m.get(1) {
        let lower = mon.as_str().to_ascii_lowercase();
        let month = MONTHS.iter().position(|x| *x == lower)? as i64 + 1;
        let (d, y) = (num(2)?, num(3)?);
        let day = days_from_civil(y, month, d);
        // 그 달에 없는 날(2월 30일 등)은 읽지 않는다.
        if civil_from_days(day) != (y, month, d) {
            return None;
        }
        on_day(day)
    } else {
        let now_s = (now / 1000.0).floor() as i64;
        let today = (now_s + offset_secs(now_s)).div_euclid(86_400);
        // 자정 직전에 지은 문장이 자정 뒤에 적혔으면 어제의 그 시각이다.
        let yesterday = on_day(today - 1);
        if just_passed(yesterday, now).is_some() {
            yesterday
        } else {
            on_day(today)
        }
    };
    let minute_end = at + MINUTE_MS;
    if minute_end > now {
        Some(minute_end)
    } else {
        just_passed(at, now)
    }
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

/// [`rfc3339_utc`] 가 낸 꼴(`2026-09-28T19:00:00Z`, UTC·초까지)만 읽는다 — 러너가 하네스의 구조값(codex `resets_at` epoch)을
/// 글자로 옮겨 실은 풀리는 때다. 다른 꼴(오프셋·소수 초)은 `None`.
pub fn parse_rfc3339_utc(text: &str) -> Option<f64> {
    let b = text.trim().as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let s = std::str::from_utf8(&b[r]).ok()?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    // 날짜가 달을 넘지 않았는지(2월 30일 등) 되돌려 본다.
    if civil_from_days(days) != (y, mo, d) {
        return None;
    }
    Some(((days * 86_400 + h * 3600 + mi * 60 + s) * 1000) as f64)
}

/// 풀리는 때 글자 → epoch ms — 러너가 옮겨 실은 RFC 3339(UTC, codex) 또는 claude 가 적은 꼴(`7pm (Asia/Seoul)`).
pub fn parse_reset(text: &str, now: f64) -> Option<f64> {
    parse_rfc3339_utc(text).or_else(|| parse_claude_reset(text, now))
}

/// 풀리는 때 글자 → 서버 `message.fail` 의 `waitUntil`(RFC 3339). 못 읽으면 `None` — 그 실패는 기다림이 아니다.
pub fn reset_wait_until(text: &str, now_ms: f64) -> Option<String> {
    rfc3339_utc(parse_reset(text, now_ms)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-09-28T17:45:00Z
    const NOW: f64 = 1_790_617_500_000.0;

    #[test]
    fn rfc3339_round_trips_and_parse_reset_reads_both_forms() {
        let at = rfc3339_utc(NOW).unwrap();
        assert_eq!(parse_rfc3339_utc(&at), Some(NOW));
        assert_eq!(parse_reset(&at, 0.0), Some(NOW));
        assert_eq!(
            reset_wait_until(&at, 0.0).as_deref(),
            Some("2026-09-28T17:45:00Z")
        );
        // claude 꼴은 그대로 읽는다.
        assert_eq!(
            parse_reset("7pm (UTC)", NOW),
            parse_claude_reset("7pm (UTC)", NOW)
        );
        // 다른 꼴은 읽지 않는다.
        for bad in [
            "2026-09-28T17:45:00+09:00",
            "2026-09-28T17:45:00.5Z",
            "2026-02-30T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-09-28 17:45:00Z",
            "+026-09-28T17:45:00Z",
        ] {
            assert_eq!(parse_rfc3339_utc(bad), None, "{bad}");
        }
    }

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

    /// 하네스는 분까지만 적는다 — 그 분 안이나 방금 지난 때 다시 걸린 한도를 하루 뒤로 미루지 않는다.
    #[test]
    fn just_passed_minute_retries_soon_not_tomorrow() {
        let at = |s: &str| parse_rfc3339_utc(s).unwrap();
        for (now, text, want) in [
            // 01:19:47 에 풀리는 한도 — 01:19:10 에 다시 걸렸다.
            (
                "2026-12-30T01:19:10Z",
                "1:19am (UTC)",
                "2026-12-30T01:20:00Z",
            ),
            (
                "2026-12-30T01:19:00Z",
                "1:19am (UTC)",
                "2026-12-30T01:20:00Z",
            ),
            (
                "2026-12-30T01:21:30Z",
                "1:19am (UTC)",
                "2026-12-30T01:22:30Z",
            ),
            // 날짜가 붙어도, 자정을 넘어도 같다.
            (
                "2026-12-30T01:19:10Z",
                "Dec 30 at 1:19am (UTC)",
                "2026-12-30T01:20:00Z",
            ),
            (
                "2026-12-29T16:19:10Z",
                "1:19am (Asia/Seoul)",
                "2026-12-29T16:20:00Z",
            ),
            // 여유를 넘겨 지났으면 전처럼 다음 날이다.
            (
                "2026-12-30T01:24:00Z",
                "1:19am (UTC)",
                "2026-12-31T01:19:00Z",
            ),
            ("2026-12-31T23:30:00Z", "1am (UTC)", "2027-01-01T01:00:00Z"),
            // 아직 안 지난 때는 적힌 그대로다.
            (
                "2026-12-30T01:18:59Z",
                "1:19am (UTC)",
                "2026-12-30T01:19:00Z",
            ),
        ] {
            assert_eq!(
                reset_wait_until(text, at(now)).as_deref(),
                Some(want),
                "{now} · {text}"
            );
        }
    }

    /// codex 문장 — 시각만(그날)·날짜와 연도까지, 지역 시간대, 자정, 방금 지난 때.
    #[test]
    fn codex_retry_sentence_becomes_an_instant() {
        let at = |s: &str| parse_rfc3339_utc(s).unwrap();
        let seoul = |_: i64| 9 * 3600;
        const PRO: &str = "You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or";
        for (now, tail, want) in [
            // 2026-12-30 실측 문구 — 22:41:27 KST 에 「11:04 PM」.
            (
                "2026-12-30T13:41:27Z",
                "try again at 11:04 PM.",
                Some("2026-12-30T14:05:00Z"),
            ),
            (
                "2026-12-30T13:41:27Z",
                "try again at Jan 2nd, 2027 3:09 PM.",
                Some("2027-01-02T06:10:00Z"),
            ),
            (
                "2026-12-30T14:59:00Z",
                "try again at Dec 31st, 2026 12:05 AM.",
                Some("2026-12-30T15:06:00Z"),
            ),
            // 그 분 안에 다시 걸렸다 — 내일이 아니다.
            (
                "2026-12-30T14:04:20Z",
                "try again at 11:04 PM.",
                Some("2026-12-30T14:05:00Z"),
            ),
            (
                "2026-12-30T14:06:30Z",
                "try again at 11:04 PM.",
                Some("2026-12-30T14:07:30Z"),
            ),
            // 자정 직전에 지은 문장이 자정 뒤에 적혔다.
            (
                "2026-12-30T15:00:01Z",
                "try again at 11:59 PM.",
                Some("2026-12-30T15:01:01Z"),
            ),
            // 오래 지난 때·없는 날·없는 시각·때 없는 문장.
            ("2026-12-30T14:30:00Z", "try again at 11:04 PM.", None),
            (
                "2026-12-30T14:30:00Z",
                "try again at Dec 29th, 2026 1:00 PM.",
                None,
            ),
            (
                "2026-12-30T13:41:27Z",
                "try again at Feb 30th, 2027 1:00 PM.",
                None,
            ),
            ("2026-12-30T13:41:27Z", "try again at 13:04 PM.", None),
            ("2026-12-30T13:41:27Z", "try again later.", None),
        ] {
            assert_eq!(
                parse_codex_retry(&format!("{PRO} {tail}"), at(now), &seoul)
                    .and_then(rfc3339_utc)
                    .as_deref(),
                want,
                "{now} · {tail}"
            );
        }
    }

    /// 일광 절약이 바뀌는 날 — 바뀐 뒤의 시각은 바뀐 뒤의 오프셋으로 읽는다(뉴욕 2026-03-08 02:00 EST → EDT).
    #[test]
    fn codex_retry_uses_the_offset_of_that_instant() {
        let ny = crate::tz::load("America/New_York").unwrap();
        let now = parse_rfc3339_utc("2026-03-08T05:30:00Z").unwrap();
        assert_eq!(
            parse_codex_retry("Try again at 3:30 AM.", now, &|t| ny.offset_at(t))
                .and_then(rfc3339_utc)
                .as_deref(),
            Some("2026-03-08T07:31:00Z")
        );
    }

    /// 「오늘」은 적힌 시간대의 오늘이다 — UTC 날짜로 잡으면 하루 어긋난다.
    #[test]
    fn undated_time_uses_the_day_of_its_own_zone() {
        let at = |s: &str| parse_rfc3339_utc(s).unwrap();
        for (now, text, want) in [
            // 서울 30일 08:00 — 7am 은 이미 지나 31일이다.
            (
                "2026-12-29T23:00:00Z",
                "7am (Asia/Seoul)",
                "2026-12-30T22:00:00Z",
            ),
            // 뉴욕 29일 20:00 — 9pm 은 한 시간 뒤다.
            (
                "2026-12-30T01:00:00Z",
                "9pm (America/New_York)",
                "2026-12-30T02:00:00Z",
            ),
        ] {
            assert_eq!(
                reset_wait_until(text, at(now)).as_deref(),
                Some(want),
                "{now} · {text}"
            );
        }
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
