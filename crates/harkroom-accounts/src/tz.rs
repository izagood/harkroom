//! IANA 시간대의 UTC 오프셋 — TS `cliUsage.ts` 의 `zonedToEpoch` 가 `Intl.DateTimeFormat` 으로 재던 값.
//!
//! 오퍼레이터(한도 사용률 읽기)와 러너(한도가 풀리는 때)가 같이 쓴다 — 원래 오퍼레이터의 `provider_usage/tz.rs` 였다.
//!
//! 유닉스는 새 의존 없이 OS 의 zoneinfo(TZif, RFC 8536)를 직접 읽는다. Windows 는 디스크를 읽지 않고 같은 TZif
//! 바이트를 내장한 표(`tzdb_data`, Windows 빌드에만 들어감)에서만 꺼내 같은 파서로 읽는다. 명시 전이 뒤의
//! 시각은 파일 끝 POSIX TZ 규칙(`PST8PDT,M3.2.0,M11.1.0` 꼴, `M` 규칙만)으로 잰다. 못 읽으면 `None`
//! — TS 가 모르는 시간대에서 `null` 을 내는 것과 같다.

use std::path::{Path, PathBuf};

/// 그레고리력 날짜 → 1970-01-01 부터의 일 수(Howard Hinnant days_from_civil). `d` 가 달을 넘쳐도
/// 선형으로 이어진다(`Date.UTC` 의 넘침과 같다).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 일 수 → (연, 월 1~12, 일).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// 시간대 이름이 zoneinfo 안의 파일 이름으로만 읽히게 한다 — `..`·절대 경로·이상한 글자는 거절.
/// 이름은 CLI 출력에서 오므로 경로를 지어낼 수 있는 입력으로 다룬다.
fn zone_path(name: &str) -> Option<PathBuf> {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with('/')
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
        || name
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return None;
    }
    let dir = std::env::var_os("TZDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/zoneinfo"));
    Some(dir.join(name))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    trans: Vec<i64>,
    idx: Vec<u8>,
    offs: Vec<i64>,
    rule: Option<Rule>,
}

#[derive(Debug, Clone, PartialEq)]
struct Rule {
    std_off: i64,
    dst: Option<(i64, RuleDate, i64, RuleDate, i64)>, // dst_off, start, start_time, end, end_time
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RuleDate {
    month: i64,
    week: i64,
    wday: i64,
}

fn be(b: &[u8], at: usize, n: usize) -> Option<i64> {
    let s = b.get(at..at + n)?;
    Some(match n {
        4 => i64::from(i32::from_be_bytes(s.try_into().ok()?)),
        8 => i64::from_be_bytes(s.try_into().ok()?),
        _ => return None,
    })
}

pub fn load(name: &str) -> Option<Zone> {
    load_with(name, |p| std::fs::read(p).ok())
}

/// [`load`] 의 몸통 — 파일 읽기를 받아 시험이 「Windows 는 파일을 읽지 않는다」를 잴 수 있게 한다.
fn load_with(name: &str, read_file: impl FnOnce(&Path) -> Option<Vec<u8>>) -> Option<Zone> {
    if let Some(z) = fixed_utc(name) {
        return Some(z);
    }
    // 이름 검사가 어느 조회보다 먼저다 — 내장 표도 이 검사를 지난 이름만 본다.
    let path = zone_path(name)?;
    load_checked(name, &path, read_file)
}

/// 유닉스: OS zoneinfo 파일(TZif)만 읽는다.
#[cfg(not(windows))]
fn load_checked(
    _name: &str,
    path: &Path,
    read_file: impl FnOnce(&Path) -> Option<Vec<u8>>,
) -> Option<Zone> {
    parse_tzif(&read_file(path)?)
}

/// Windows: 내장 시간대 표만 쓴다 — 디스크의 zoneinfo 는 읽지 않는다(`TZDIR` 도 보지 않는다).
#[cfg(windows)]
fn load_checked(
    name: &str,
    _path: &Path,
    _read_file: impl FnOnce(&Path) -> Option<Vec<u8>>,
) -> Option<Zone> {
    parse_tzif(tzdb_data::find_raw(name.as_bytes())?)
}

/// UTC 별칭은 zoneinfo 파일 없이 오프셋 0 으로 읽는다 — Windows 에는 `/usr/share/zoneinfo` 가 없어서
/// `7pm (UTC)` 같은 한도 시각도 못 읽던 것을 막는다. 유닉스에서도 그 파일 내용과 같은 값이다.
fn fixed_utc(name: &str) -> Option<Zone> {
    const ALIASES: [&str; 8] = [
        "UTC",
        "Etc/UTC",
        "GMT",
        "Etc/GMT",
        "UCT",
        "Etc/UCT",
        "Universal",
        "Zulu",
    ];
    ALIASES
        .iter()
        .any(|a| a.eq_ignore_ascii_case(name))
        .then(|| Zone {
            trans: Vec::new(),
            idx: Vec::new(),
            offs: vec![0],
            rule: None,
        })
}

pub fn parse_tzif(b: &[u8]) -> Option<Zone> {
    if b.get(0..4)? != b"TZif" {
        return None;
    }
    let counts = |at: usize| -> Option<[usize; 6]> {
        let mut c = [0usize; 6];
        for (i, v) in c.iter_mut().enumerate() {
            *v = usize::try_from(be(b, at + 20 + i * 4, 4)?).ok()?;
        }
        Some(c)
    };
    let [isut, isstd, leap, timecnt, typecnt, charcnt] = counts(0)?;
    let v1_len = timecnt
        .checked_mul(5)?
        .checked_add(typecnt.checked_mul(6)?)?
        .checked_add(charcnt)?
        .checked_add(leap.checked_mul(8)?)?
        .checked_add(isstd)?
        .checked_add(isut)?;
    let (base, tsz, [isut, isstd, leap, timecnt, typecnt, charcnt]) = if *b.get(4)? >= b'2' {
        let h2 = v1_len.checked_add(44)?;
        if b.get(h2..h2 + 4)? != b"TZif" {
            return None;
        }
        (h2 + 44, 8, counts(h2)?)
    } else {
        (44, 4, [isut, isstd, leap, timecnt, typecnt, charcnt])
    };
    if typecnt == 0 {
        return None;
    }
    // 머리의 개수는 믿을 수 없는 입력이다 — 할당하기 전에 그만큼의 바이트가 실제로 있는지 본다.
    let body = timecnt
        .checked_mul(tsz + 1)?
        .checked_add(typecnt.checked_mul(6)?)?;
    if b.len() < base.checked_add(body)? {
        return None;
    }
    let mut trans = Vec::with_capacity(timecnt);
    for i in 0..timecnt {
        trans.push(be(b, base + i * tsz, tsz)?);
    }
    let idx_at = base + timecnt * tsz;
    let idx = b.get(idx_at..idx_at + timecnt)?.to_vec();
    let ti_at = idx_at + timecnt;
    let mut offs = Vec::with_capacity(typecnt);
    for i in 0..typecnt {
        offs.push(be(b, ti_at + i * 6, 4)?);
    }
    if idx.iter().any(|&i| usize::from(i) >= typecnt) {
        return None;
    }
    let rule = if tsz == 8 {
        let footer_at = ti_at + typecnt * 6 + charcnt + leap * 12 + isstd + isut;
        b.get(footer_at..)
            .and_then(|f| f.strip_prefix(b"\n"))
            .and_then(|f| f.split(|&c| c == b'\n').next())
            .and_then(|f| std::str::from_utf8(f).ok())
            .and_then(parse_posix)
    } else {
        None
    };
    Some(Zone {
        trans,
        idx,
        offs,
        rule,
    })
}

/// POSIX TZ 문자열 — `std offset [dst [offset] [,Mm.w.d[/time],Mm.w.d[/time]]]`. 오프셋 부호는 POSIX 식
/// (서쪽이 +)이라 뒤집어 UTC 오프셋으로 둔다. `J`·n 줄의 날 규칙은 쓰지 않는다(`None`).
fn parse_posix(s: &str) -> Option<Rule> {
    let mut p = s;
    let name = |p: &mut &str| -> Option<()> {
        if let Some(r) = p.strip_prefix('<') {
            let end = r.find('>')?;
            *p = &r[end + 1..];
        } else {
            let n = p.chars().take_while(char::is_ascii_alphabetic).count();
            if n < 3 {
                return None;
            }
            *p = &p[n..];
        }
        Some(())
    };
    let hms = |p: &mut &str| -> Option<i64> {
        let neg = p.starts_with('-');
        if p.starts_with(['-', '+']) {
            *p = &p[1..];
        }
        let mut total = 0;
        for (i, mul) in [3600, 60, 1].into_iter().enumerate() {
            if i > 0 {
                match p.strip_prefix(':') {
                    Some(r) => *p = r,
                    None => break,
                }
            }
            let n = p.chars().take_while(char::is_ascii_digit).count();
            if n == 0 {
                return None;
            }
            total += p[..n].parse::<i64>().ok()? * mul;
            *p = &p[n..];
        }
        Some(if neg { -total } else { total })
    };
    let date = |p: &mut &str| -> Option<(RuleDate, i64)> {
        let r = p.strip_prefix('M')?;
        let mut it = r.splitn(3, '.');
        let month = it.next()?.parse::<i64>().ok()?;
        let week = it.next()?.parse::<i64>().ok()?;
        let rest = it.next()?;
        let n = rest.chars().take_while(char::is_ascii_digit).count();
        let wday = rest[..n].parse::<i64>().ok()?;
        *p = &rest[n..];
        let time = match p.strip_prefix('/') {
            Some(r) => {
                *p = r;
                hms(p)?
            }
            None => 7200,
        };
        ((1..=12).contains(&month) && (1..=5).contains(&week) && (0..=6).contains(&wday))
            .then_some((RuleDate { month, week, wday }, time))
    };
    name(&mut p)?;
    let std_off = -hms(&mut p)?;
    if p.is_empty() {
        return Some(Rule { std_off, dst: None });
    }
    name(&mut p)?;
    let dst_off = if p.starts_with(',') {
        std_off + 3600
    } else {
        -hms(&mut p)?
    };
    p = p.strip_prefix(',')?;
    let (start, st) = date(&mut p)?;
    p = p.strip_prefix(',')?;
    let (end, et) = date(&mut p)?;
    p.is_empty().then_some(Rule {
        std_off,
        dst: Some((dst_off, start, st, end, et)),
    })
}

/// 그 해의 `Mm.w.d` 날짜(일 수). 5주째는 그 달의 마지막 그 요일.
fn rule_day(y: i64, r: RuleDate) -> i64 {
    let first = days_from_civil(y, r.month, 1);
    let wd1 = (first + 4).rem_euclid(7); // 1970-01-01 은 목요일(4)
    let mut day = first + (r.wday - wd1).rem_euclid(7) + (r.week - 1) * 7;
    let next_month = if r.month == 12 {
        days_from_civil(y + 1, 1, 1)
    } else {
        days_from_civil(y, r.month + 1, 1)
    };
    while day >= next_month {
        day -= 7;
    }
    day
}

impl Rule {
    fn offset_at(&self, t: i64) -> i64 {
        let Some((dst_off, s, st, e, et)) = self.dst else {
            return self.std_off;
        };
        let (y, _, _) = civil_from_days((t + self.std_off).div_euclid(86_400));
        let start = rule_day(y, s) * 86_400 + st - self.std_off;
        let end = rule_day(y, e) * 86_400 + et - dst_off;
        let in_dst = if start < end {
            start <= t && t < end
        } else {
            !(end <= t && t < start)
        };
        if in_dst { dst_off } else { self.std_off }
    }
}

impl Zone {
    /// UTC 시각 `t`(초)에서의 UTC 오프셋(초).
    pub fn offset_at(&self, t: i64) -> i64 {
        match self.trans.iter().rposition(|&x| x <= t) {
            None => match &self.rule {
                // 전이가 하나도 없으면(slim 파일) 꼬리 규칙이 모든 시각을 맡는다.
                Some(r) if self.trans.is_empty() => r.offset_at(t),
                _ => self.offs[0],
            },
            Some(i) if i + 1 == self.trans.len() => match &self.rule {
                Some(r) => r.offset_at(t),
                None => self.offs[usize::from(self.idx[i])],
            },
            Some(i) => self.offs[usize::from(self.idx[i])],
        }
    }
}

#[cfg(test)]
mod fixed_utc_tests {
    use super::*;

    #[test]
    fn utc_aliases_need_no_zoneinfo_file() {
        for name in ["UTC", "utc", "Etc/UTC", "GMT", "Zulu"] {
            assert_eq!(fixed_utc(name).expect(name).offset_at(1_790_617_500), 0);
        }
        assert!(fixed_utc("Asia/Seoul").is_none());
        assert!(fixed_utc("UTC/../x").is_none());
    }
}

/// Windows 는 OS zoneinfo 가 없다 — 내장 표로 IANA 이름을 읽는지 본다(W3f). 유닉스는 OS 파일로 같은 값을 낸다.
#[cfg(test)]
mod iana_zone_tests {
    use super::*;

    fn at(y: i64, m: i64, d: i64, h: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400 + h * 3_600
    }

    #[test]
    fn reads_iana_zones() {
        let seoul = load("Asia/Seoul").expect("Asia/Seoul");
        assert_eq!(seoul.offset_at(at(2026, 12, 10, 0)), 9 * 3_600);
        let ny = load("America/New_York").expect("America/New_York");
        assert_eq!(ny.offset_at(at(2026, 1, 15, 12)), -5 * 3_600);
        assert_eq!(ny.offset_at(at(2026, 7, 15, 12)), -4 * 3_600);
        // 명시 전이 뒤(파일 끝 POSIX 규칙)도 읽힌다.
        assert_eq!(ny.offset_at(at(2060, 7, 15, 12)), -4 * 3_600);
        assert_eq!(ny.offset_at(at(2060, 1, 15, 12)), -5 * 3_600);
        let kolkata = load("Asia/Kolkata").expect("Asia/Kolkata");
        assert_eq!(kolkata.offset_at(at(2026, 6, 1, 0)), 19_800);
    }

    /// Windows 는 디스크의 zoneinfo 를 읽지 않고 내장 표만 쓴다. 유닉스는 파일만 읽는다(내장 표 없음).
    #[test]
    fn windows_reads_embedded_table_only() {
        let read = std::cell::Cell::new(false);
        let z = load_with("Asia/Seoul", |_| {
            read.set(true);
            None
        });
        if cfg!(windows) {
            assert!(!read.get(), "Windows 는 파일을 읽지 않는다");
            assert_eq!(
                z.expect("내장 표").offset_at(at(2026, 12, 10, 0)),
                9 * 3_600
            );
        } else {
            assert!(read.get());
            assert!(z.is_none(), "유닉스는 파일이 없으면 None");
        }
    }

    /// 머리의 개수가 본문보다 크면 할당하기 전에 거절한다.
    #[test]
    fn rejects_counts_larger_than_body() {
        let mut b = vec![0u8; 44];
        b[0..4].copy_from_slice(b"TZif");
        b[4] = 0; // v1
        b[32..36].copy_from_slice(&i32::MAX.to_be_bytes()); // timecnt
        b[36..40].copy_from_slice(&1u32.to_be_bytes()); // typecnt
        assert!(parse_tzif(&b).is_none());
    }

    #[test]
    fn rejects_path_like_names_before_lookup() {
        for bad in [
            "",
            "../etc/passwd",
            "/Asia/Seoul",
            "Asia//Seoul",
            "Asia/./Seoul",
            "Asia\\Seoul",
            "No/Such_Zone",
        ] {
            assert!(load(bad).is_none(), "{bad}");
        }
    }
}

/// 한도 풀림 글자 → 시각이 Windows 에서도 비지 않는다(W3f 의 본래 증상).
#[cfg(test)]
mod reset_on_this_os_tests {
    #[test]
    fn claude_reset_with_iana_zone_parses() {
        let now = super::days_from_civil(2026, 9, 28) as f64 * 86_400_000.0;
        let t = crate::reset_time::parse_claude_reset("Sep 29 at 5:29am (Asia/Seoul)", now);
        // 05:29 KST = 전날 20:29 UTC.
        let want =
            (super::days_from_civil(2026, 9, 28) * 86_400 + 20 * 3_600 + 29 * 60) as f64 * 1_000.0;
        assert_eq!(t, Some(want));
    }
}
