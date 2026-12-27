//! 하네스·러너를 끄고도 남는 하위 명령 걷기(유닉스). 하네스는 명령을 **다른 프로세스 그룹**에서 돌려 `killpg` 가 닿지 않고,
//! 하네스가 끝나면 그 명령의 부모가 1 로 바뀌어 누구 것인지 알 길이 사라진다. 그래서 **끄기 전에** 하위 프로세스를
//! (번호, 커널 시작 시각)으로 적어 두고, 하네스가 끝난 뒤 그중 남은 것만 끈다.
//!
//! - 신호를 보내기 직전에 시작 시각을 다시 읽어 적어 둔 값과 **같을 때만** 보낸다. 못 읽거나 다르면 보내지 않는다 —
//!   번호가 다른 프로그램에 다시 쓰였을 수 있다. (읽기와 신호 사이의 수 µs 는 남는다.)
//! - 적는 것은 부모 사슬이 뿌리까지 이어진 프로세스뿐이다. 스스로 떨어져 나간 것(부모 1)은 적지 않는다.
//! - 명령 이름·인자·환경 변수는 읽지도 남기지도 않는다.
//! - Windows 는 Job(`KILL_ON_JOB_CLOSE`)이 같은 일을 하므로 이 모듈이 없다.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// 종료 신호 뒤 강제 종료까지 기다리는 시간. 러너가 물러나며 강제 종료 뒤 2초만 기다리므로 그 안에 끝나야 한다.
pub const LEFTOVER_TERM_GRACE: Duration = Duration::from_millis(800);
/// 강제 종료 뒤 사라짐을 확인하는 상한.
const KILL_WAIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(40);

/// 프로세스 하나의 부모와 커널 시작 시각. 시각의 단위는 OS 마다 다르다(macOS µs · 리눅스 clock tick) — 같은지만 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcRow {
    pub ppid: i32,
    pub start: u64,
}

/// 한순간의 프로세스 표. 좀비와 읽을 수 없는 것(남의 것)은 없다.
#[derive(Debug, Default, Clone)]
pub struct ProcTable(pub HashMap<i32, ProcRow>);

impl ProcTable {
    pub fn read() -> Self {
        Self(
            all_pids()
                .into_iter()
                .filter(|p| *p > 1)
                .filter_map(|p| Some((p, proc_row(p)?)))
                .collect(),
        )
    }

    fn is(&self, pid: i32, start: u64) -> bool {
        self.0.get(&pid).is_some_and(|r| r.start == start)
    }
}

#[cfg(target_os = "macos")]
fn all_pids() -> Vec<i32> {
    // SAFETY: 빈 버퍼로 부르면 개수만 돌려준다.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let Ok(n) = usize::try_from(n) else {
        return Vec::new();
    };
    // 두 호출 사이에 늘어난 몫까지 넉넉히.
    let mut buf = vec![0i32; n + 256];
    let bytes = std::mem::size_of_val(buf.as_slice()) as libc::c_int;
    // SAFETY: buf 는 bytes 만큼 쓸 수 있다.
    let got = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast(), bytes) };
    buf.truncate(usize::try_from(got).unwrap_or(0));
    buf
}

#[cfg(target_os = "macos")]
fn proc_row(pid: i32) -> Option<ProcRow> {
    // SAFETY: 0 으로 채운 proc_bsdinfo 는 유효하다.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: info 는 size 만큼 쓸 수 있다. 읽기 전용 조회다.
    let got =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if got != size || info.pbi_status == libc::SZOMB {
        return None;
    }
    Some(ProcRow {
        ppid: i32::try_from(info.pbi_ppid).ok()?,
        start: info
            .pbi_start_tvsec
            .checked_mul(1_000_000)?
            .checked_add(info.pbi_start_tvusec)?,
    })
}

#[cfg(target_os = "linux")]
fn all_pids() -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

#[cfg(target_os = "linux")]
fn proc_row(pid: i32) -> Option<ProcRow> {
    parse_stat_row(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// `/proc/<pid>/stat` 한 줄 → 부모와 시작 틱. 좀비(`Z`)·사라지는 중(`X`)이면 `None`.
#[cfg(any(target_os = "linux", test))]
fn parse_stat_row(stat: &str) -> Option<ProcRow> {
    let mut rest = stat[stat.rfind(')')? + 1..].split_ascii_whitespace();
    if matches!(rest.next()?, "Z" | "X" | "x") {
        return None;
    }
    Some(ProcRow {
        ppid: rest.next()?.parse().ok()?,
        start: super::parse_proc_stat_start_ticks(stat)?,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn all_pids() -> Vec<i32> {
    Vec::new()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn proc_row(_pid: i32) -> Option<ProcRow> {
    None
}

/// 걷은 결과 — 개수만 센다.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Swept {
    /// 신호를 받은 프로세스 수.
    pub stopped: usize,
    /// 그중 강제 종료까지 간 수.
    pub forced: usize,
    /// 끝까지 남은 수.
    pub left: usize,
}

impl Swept {
    /// 기록 한 줄. 할 말이 없으면(남은 명령이 없었으면) `None`.
    pub fn log_line(&self, whose: &str) -> Option<String> {
        (self.stopped > 0 || self.left > 0).then(|| {
            format!(
                "[leftover] {whose} — 남은 하위 프로세스 {}개에 종료 신호(강제 {}개, 못 끈 것 {}개)",
                self.stopped, self.forced, self.left
            )
        })
    }
}

/// 뿌리 하나와 그 아래에서 본 프로세스들. 뿌리 자신은 걷을 대상이 아니다.
#[derive(Debug, Clone)]
pub struct Descendants {
    root: (i32, u64),
    seen: HashMap<i32, u64>,
}

impl Descendants {
    /// 지금 살아 있는 `root` 아래를 적는다. `root` 를 못 읽으면(이미 끝났거나 남의 것) `None`.
    pub fn of(root: i32, table: &ProcTable) -> Option<Self> {
        if root <= 1 {
            return None;
        }
        let start = table.0.get(&root)?.start;
        let mut me = Self {
            root: (root, start),
            seen: HashMap::new(),
        };
        me.extend(table);
        Some(me)
    }

    pub fn root_alive(&self, table: &ProcTable) -> bool {
        table.is(self.root.0, self.root.1)
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// 앞서 적은 것에 새로 생긴 하위 프로세스를 더하고, 사라진 것(번호가 없거나 시작 시각이 다름)은 뺀다.
    /// 뿌리나 중간 부모가 끝났어도, 적어 둔 것이 살아 있으면 그 아래를 계속 따라간다.
    pub fn extend(&mut self, table: &ProcTable) {
        self.seen.retain(|pid, start| table.is(*pid, *start));
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for (pid, row) in &table.0 {
            children.entry(row.ppid).or_default().push(*pid);
        }
        let me = std::process::id() as i32;
        let mut todo: Vec<(i32, u64)> = self.seen.iter().map(|(p, s)| (*p, *s)).collect();
        if self.root_alive(table) {
            todo.push(self.root);
        }
        let mut done: HashSet<i32> = HashSet::new();
        while let Some((pid, start)) = todo.pop() {
            if !done.insert(pid) {
                continue;
            }
            for c in children.get(&pid).into_iter().flatten() {
                let Some(row) = table.0.get(c) else { continue };
                // 부모보다 먼저 태어난 자식은 없다 — 표를 읽는 사이 부모 번호가 다시 쓰인 것이다.
                if *c <= 1 || *c == me || *c == self.root.0 || row.start < start {
                    continue;
                }
                self.seen.insert(*c, row.start);
                todo.push((*c, row.start));
            }
        }
    }

    /// 뿌리가 살아 있으면 **지금** 이어진 것만으로 새로 적는다(지난 턴에서 떨어져 나간 것을 들고 있지 않게).
    /// 뿌리가 끝났으면 마지막에 적은 것을 지키며 [`Self::extend`] 한다.
    pub fn refresh(&mut self, table: &ProcTable) {
        if self.root_alive(table) {
            self.seen.clear();
        }
        self.extend(table);
    }

    /// 남은 것을 끈다 — SIGTERM, `term_grace` 뒤에도 있으면 SIGKILL. 뿌리가 끝난 **뒤에** 부른다. 막힌다(최대 `term_grace` + 0.5초).
    pub fn sweep(&mut self, term_grace: Duration) -> Swept {
        let mut termed: HashSet<(i32, u64)> = HashSet::new();
        let mut killed: HashSet<(i32, u64)> = HashSet::new();
        for (sig, wait, sent) in [
            (libc::SIGTERM, term_grace, &mut termed),
            (libc::SIGKILL, KILL_WAIT, &mut killed),
        ] {
            let until = Instant::now() + wait;
            loop {
                self.extend(&ProcTable::read());
                for (pid, start) in &self.seen {
                    if !sent.contains(&(*pid, *start)) && signal_same(*pid, *start, sig) {
                        sent.insert((*pid, *start));
                    }
                }
                if self.seen.is_empty() || Instant::now() >= until {
                    break;
                }
                std::thread::sleep(POLL);
            }
        }
        Swept {
            stopped: termed.union(&killed).count(),
            forced: killed.len(),
            left: self.seen.len(),
        }
    }
}

/// 그 번호의 시작 시각이 `start` 와 같을 때만 신호를 보낸다. 못 읽거나 다르면 보내지 않고 `false`.
pub fn signal_same(pid: i32, start: u64, sig: i32) -> bool {
    pid > 1
        && pid != std::process::id() as i32
        && proc_row(pid).is_some_and(|r| r.start == start)
        && super::signal_sent(pid, sig)
}

#[cfg(test)]
#[path = "leftover_tests.rs"]
mod tests;
