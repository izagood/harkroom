//! 프로세스 신원·신호·그룹 — 오퍼레이터의 러너 채택(시작 시각 대조·생사)과 러너의 턴 정리(그룹 SIGKILL).
//! 유닉스는 `kill`·`killpg`·`/proc`·`ps` 를 직접 쓴다. W1.5: 오퍼레이터 `adopt.rs`·`runners.rs`, 러너
//! `turn_attempt_account.rs` 에서 **그대로** 옮겼다(동작 변화 없음).

#[cfg(not(target_os = "linux"))]
use std::process::{Command, Stdio};

/// 그 pid 의 커널 시작 시각(초 epoch). 러너 spawn 직후 장부에 적을 값도 이것으로 읽는다(c2b-2 배선).
///
/// - 리눅스: `/proc/<pid>/stat` 의 시작 틱과 `/proc/stat` 의 `btime` 으로 잰다 — `ps`(procps)가 없는 최소 설치·컨테이너에서도 읽힌다.
/// - 그 밖(macOS): `ps -o lstart= -p <pid>`.
///
/// 장부에 적는 쪽과 대조하는 쪽이 **같은 길**로 읽으므로 두 길의 값이 서로 같을 필요는 없다.
pub fn ps_boot_time_sec(pid: i32) -> Option<i64> {
    if pid <= 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        proc_boot_time_sec(pid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        lstart_boot_time_sec(pid)
    }
}

/// 시작 시각을 어디서 읽는지 — `doctor` 가 사람에게 보인다.
pub const BOOT_TIME_SOURCE: &str = if cfg!(target_os = "linux") {
    "/proc/<pid>/stat"
} else {
    "/bin/ps -o lstart="
};

#[cfg(not(target_os = "linux"))]
fn lstart_boot_time_sec(pid: i32) -> Option<i64> {
    let out = Command::new("/bin/ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_lstart(String::from_utf8_lossy(&out.stdout).trim())
}

#[cfg(target_os = "linux")]
fn proc_boot_time_sec(pid: i32) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let sys = std::fs::read_to_string("/proc/stat").ok()?;
    // SAFETY: sysconf 는 인자 하나만 읽는다.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    proc_start_sec(&stat, &sys, hz)
}

/// `/proc/<pid>/stat` 한 줄에서 시작 틱(22번째 칸, 부팅 뒤 clock tick)을 고른다.
/// 둘째 칸(`comm`)은 괄호로 싸여 있고 그 안에 공백·괄호가 들 수 있어 **마지막 `)`** 뒤부터 센다.
pub fn parse_proc_stat_start_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // rest 의 첫 칸이 3번째 칸(state)이다 → 22번째 칸은 19번째(0부터).
    rest.split_ascii_whitespace().nth(19)?.parse().ok()
}

/// `/proc/stat` 의 `btime <초 epoch>` 줄.
pub fn parse_proc_btime(sys_stat: &str) -> Option<i64> {
    sys_stat.lines().find_map(|l| {
        let mut w = l.split_ascii_whitespace();
        (w.next() == Some("btime")).then(|| w.next()?.parse().ok())?
    })
}

/// 부팅 시각 + 시작 틱 ÷ 초당 틱 → 초 epoch(초 아래는 버린다 — `lstart` 와 같은 1초 해상도).
pub fn proc_start_sec(pid_stat: &str, sys_stat: &str, ticks_per_sec: i64) -> Option<i64> {
    if ticks_per_sec <= 0 {
        return None;
    }
    let ticks = i64::try_from(parse_proc_stat_start_ticks(pid_stat)?).ok()?;
    parse_proc_btime(sys_stat)?.checked_add(ticks / ticks_per_sec)
}

/// `Wed Nov 11 17:30:56 2026` (C 로캘 `lstart`) → 지역 시각으로 본 초 epoch.
pub fn parse_lstart(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [_, mon, day, hms, year] = parts.as_slice() else {
        return None;
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS.iter().position(|m| m == mon)? as i32;
    let day: i32 = day.parse().ok()?;
    let year: i32 = year.parse().ok()?;
    let mut t = hms.split(':').map(|x| x.parse::<i32>().ok());
    let (h, m, s) = (t.next()??, t.next()??, t.next()??);
    if t.next().is_some() || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    // SAFETY: tm 은 지역 값으로 0 으로 채운 뒤 필드를 넣는다. mktime 은 그 구조체만 읽고 고친다.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = mon;
    tm.tm_mday = day;
    tm.tm_hour = h;
    tm.tm_min = m;
    tm.tm_sec = s;
    tm.tm_isdst = -1;
    // SAFETY: 위 tm 은 유효한 구조체다.
    let secs = unsafe { libc::mktime(&mut tm) };
    (secs != -1).then_some(secs as i64)
}

/// `kill(pid, sig)` 가 보내졌는가. ESRCH·EPERM 모두 "못 보냈다"다(TS `nodeRunnerHost.kill` 과 같은 판정 —
/// 표에 있는 pid 에 EPERM 이 나면 그 pid 는 이미 남의 것으로 재사용된 것이다). pid ≤ 0 은 그룹·전체 대상이라 막는다.
pub fn signal_sent(pid: i32, sig: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: kill(2) 는 메모리를 건드리지 않는다. pid > 0 이라 한 프로세스만 대상이다.
    unsafe { libc::kill(pid, sig) == 0 }
}

/// 그 pid 가 살아 있는가 — 신호 0 으로 존재·권한만 본다. EPERM(남의 것)도 산 것으로 본다.
pub fn process_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: 신호 0 은 보내지 않고 존재·권한만 본다. pid > 0 이라 한 프로세스만 대상이다.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// 프로세스 그룹 SIGKILL 결과.
#[derive(Debug, PartialEq, Eq)]
pub enum KillGroup {
    Sent,
    /// pid·pgid 가 0·1·음수거나 그룹을 못 읽었다.
    Invalid,
    /// 러너 자신의 그룹이다 — 보내면 러너·오퍼레이터가 같이 죽는다.
    OwnGroup,
}

/// PTY 자식의 프로세스 그룹에만 SIGKILL(security P2-2). 그룹이 러너 자신의 것과 같으면 보내지 않는다.
pub fn kill_process_group(pid: u32) -> KillGroup {
    let Ok(pid) = i32::try_from(pid) else {
        return KillGroup::Invalid;
    };
    if pid <= 1 {
        return KillGroup::Invalid;
    }
    // SAFETY: 읽기 전용 시스템 호출 — 인자는 위에서 거른 양의 pid.
    let pgid = unsafe { libc::getpgid(pid) };
    if pgid <= 1 {
        return KillGroup::Invalid;
    }
    // SAFETY: 인자 없는 읽기 호출.
    if pgid == unsafe { libc::getpgrp() } {
        eprintln!("[shutdown] PTY 자식의 그룹이 러너 자신의 것과 같다 — SIGKILL 을 보내지 않는다");
        return KillGroup::OwnGroup;
    }
    // SAFETY: 위에서 1 보다 크고 러너 그룹이 아님을 확인한 그룹에만 보낸다.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
    KillGroup::Sent
}

#[cfg(test)]
mod tests;

/// 아직 거두지 않은 내 자식을 끝낸다(로그인 자식 등). `force` 가 아니면 SIGTERM, 맞으면 SIGKILL.
/// 부르는 쪽이 자식을 거두기 전에만 부른다 — 거둔 뒤라면 번호가 남의 것일 수 있다.
pub fn stop_child(child: &std::process::Child, force: bool) {
    if let Ok(pid) = i32::try_from(child.id()) {
        signal_sent(pid, if force { libc::SIGKILL } else { libc::SIGTERM });
    }
}
