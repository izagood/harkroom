//! 기기가 얼마나 바쁜지 읽는다 — CPU 누적 시간·스왑에서 되읽은 양과 내보낸 양·프로세스 나무가 쓴 CPU 시간.
//!
//! 여기서는 **누적값**만 읽는다. 속도는 부르는 쪽이 두 번 읽어 뺀다. 못 읽은 값은 `None` 이다.
//! - macOS: `host_statistics`(CPU)·`host_statistics64`(swapins·swapouts)·`proc_pid_rusage`(프로세스).
//! - 리눅스: `/proc/stat`·`/proc/vmstat` 의 `pswpin`·`pswpout`·`/proc/pressure/memory`·`/proc/<pid>/stat`.
//! - 프로세스의 명령·인자·환경 변수는 읽지 않는다.

/// 부팅 뒤 모든 코어가 쓴 시간(틱). 단위는 OS 마다 다르다 — 비율로만 쓴다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTicks {
    /// nice 를 포함한다.
    pub user: u64,
    /// 리눅스는 irq·softirq·steal 을 포함한다.
    pub sys: u64,
    /// 리눅스는 iowait 를 포함한다.
    pub idle: u64,
}

impl CpuTicks {
    /// `earlier` 뒤로 흐른 틱. macOS 의 칸은 32비트라 한 바퀴 돌 수 있다.
    pub fn since(self, earlier: Self) -> Self {
        let d = |now: u64, was: u64| {
            if cfg!(target_os = "macos") {
                u64::from((now as u32).wrapping_sub(was as u32))
            } else {
                now.saturating_sub(was)
            }
        };
        Self {
            user: d(self.user, earlier.user),
            sys: d(self.sys, earlier.sys),
            idle: d(self.idle, earlier.idle),
        }
    }
}

/// `/proc/stat` 의 `cpu` 줄.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_stat(text: &str) -> Option<CpuTicks> {
    let line = text.lines().find_map(|l| l.strip_prefix("cpu "))?;
    let v: Vec<u64> = line
        .split_ascii_whitespace()
        .map_while(|x| x.parse().ok())
        .collect();
    let at = |i: usize| v.get(i).copied().unwrap_or(0);
    // user nice system idle iowait irq softirq steal — guest 는 user 에 이미 들어 있다.
    (v.len() >= 4).then(|| CpuTicks {
        user: at(0) + at(1),
        sys: at(2) + at(5) + at(6) + at(7),
        idle: at(3) + at(4),
    })
}

/// `/proc/vmstat` 의 `pswpin`·`pswpout`(쪽 수).
#[cfg(any(target_os = "linux", test))]
fn parse_swap_pages(text: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))?
            .trim()
            .parse::<u64>()
            .ok()
    };
    field("pswpin").zip(field("pswpout"))
}

/// `/proc/pressure/memory` 의 `some avg10`(%).
#[cfg(any(target_os = "linux", test))]
fn parse_psi_some_avg10(text: &str) -> Option<f64> {
    text.lines()
        .find_map(|l| l.strip_prefix("some "))?
        .split_ascii_whitespace()
        .find_map(|f| f.strip_prefix("avg10="))?
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
}

/// `/proc/<pid>/stat` 의 utime+stime+cutime+cstime(틱) — 끝나서 거둔 자식 몫까지.
#[cfg(any(target_os = "linux", test))]
fn parse_pid_ticks(stat: &str) -> Option<u64> {
    let f: Vec<&str> = stat[stat.rfind(')')? + 1..]
        .split_ascii_whitespace()
        .collect();
    f.get(11..15)?
        .iter()
        .try_fold(0u64, |a, x| a.checked_add(x.parse().ok()?))
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc 는 mach2 로 옮기라고 하지만, 의존성을 늘리지 않는다.
mod sys {
    use super::CpuTicks;
    use std::sync::OnceLock;

    /// 부를 때마다 포트 참조가 하나씩 늘어서 한 번만 받는다.
    fn host() -> libc::mach_port_t {
        static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
        // SAFETY: 인자 없는 조회다.
        *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
    }

    pub fn cpu_ticks() -> Option<CpuTicks> {
        // user · system · idle · nice 순서다(CPU_STATE_*).
        let mut t = [0u32; 4];
        let mut n = libc::HOST_CPU_LOAD_INFO_COUNT;
        // SAFETY: t 는 n(=4) 칸만큼 쓸 수 있다.
        let rc = unsafe {
            libc::host_statistics(
                host(),
                libc::HOST_CPU_LOAD_INFO,
                t.as_mut_ptr().cast(),
                &mut n,
            )
        };
        (rc == libc::KERN_SUCCESS).then(|| CpuTicks {
            user: u64::from(t[0]) + u64::from(t[3]),
            sys: u64::from(t[1]),
            idle: u64::from(t[2]),
        })
    }

    pub fn swap_bytes() -> Option<(u64, u64)> {
        // SAFETY: 0 으로 채운 vm_statistics64 는 유효하고, n 은 그 크기다.
        let mut vm: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut n = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: vm 은 n 칸만큼 쓸 수 있다.
        let rc = unsafe {
            libc::host_statistics64(host(), libc::HOST_VM_INFO64, (&raw mut vm).cast(), &mut n)
        };
        (rc == libc::KERN_SUCCESS).then_some(())?;
        let page = super::page_size()?;
        vm.swapins
            .checked_mul(page)
            .zip(vm.swapouts.checked_mul(page))
    }

    pub fn memory_stall_pct() -> Option<f64> {
        None
    }

    pub fn pid_cpu_ns(pid: i32) -> Option<u64> {
        // SAFETY: 0 으로 채운 rusage_info_v1 은 유효하고, 판(1)과 구조체가 맞는다. 읽기 전용 조회다.
        let mut r: libc::rusage_info_v1 = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V1, (&raw mut r).cast()) };
        (rc == 0).then_some(())?;
        let abs = r
            .ri_user_time
            .checked_add(r.ri_system_time)?
            .checked_add(r.ri_child_user_time)?
            .checked_add(r.ri_child_system_time)?;
        let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: tb 에만 쓴다.
        unsafe { libc::mach_timebase_info(&mut tb) };
        let ns = u128::from(abs) * u128::from(tb.numer) / u128::from(tb.denom.max(1));
        u64::try_from(ns).ok()
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::CpuTicks;
    use std::fs::read_to_string;

    pub fn cpu_ticks() -> Option<CpuTicks> {
        super::parse_proc_stat(&read_to_string("/proc/stat").ok()?)
    }

    pub fn swap_bytes() -> Option<(u64, u64)> {
        let (read, written) = super::parse_swap_pages(&read_to_string("/proc/vmstat").ok()?)?;
        let page = super::page_size()?;
        read.checked_mul(page).zip(written.checked_mul(page))
    }

    pub fn memory_stall_pct() -> Option<f64> {
        super::parse_psi_some_avg10(&read_to_string("/proc/pressure/memory").ok()?)
    }

    pub fn pid_cpu_ns(pid: i32) -> Option<u64> {
        let ticks = super::parse_pid_ticks(&read_to_string(format!("/proc/{pid}/stat")).ok()?)?;
        // SAFETY: 인자 하나짜리 조회다.
        let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        ticks.checked_mul(1_000_000_000)?.checked_div(hz)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod sys {
    pub fn cpu_ticks() -> Option<super::CpuTicks> {
        None
    }
    pub fn swap_bytes() -> Option<(u64, u64)> {
        None
    }
    pub fn memory_stall_pct() -> Option<f64> {
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn page_size() -> Option<u64> {
    // SAFETY: 인자 하나짜리 조회다.
    u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()
}

/// 부팅 뒤 CPU 가 쓴 시간.
pub fn cpu_ticks() -> Option<CpuTicks> {
    sys::cpu_ticks()
}

/// 부팅 뒤 스왑에서 되읽은 바이트와 스왑으로 내보낸 바이트.
pub fn swap_bytes() -> Option<(u64, u64)> {
    sys::swap_bytes()
}

/// 최근 10초 가운데 메모리를 기다리느라 멈춘 작업이 있던 시간(%) — 리눅스 PSI `some avg10`. 다른 OS 는 `None`.
pub fn memory_stall_pct() -> Option<f64> {
    sys::memory_stall_pct()
}

/// `roots` 와 그 아래 프로세스가 태어나서 지금까지 쓴 CPU 시간(ns)의 합. 끝나서 부모가 거둔 자식의 몫도 부모 칸에
/// 들어 있으므로, 두 번 읽어 빼면 그 사이에 떴다가 끝난 명령(빌드 등)도 잡힌다. 부모에서 떨어져 나간 것은 빠진다.
/// 뿌리를 하나도 못 읽으면 `None`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn tree_cpu_ns(roots: &[i32]) -> Option<u64> {
    use crate::proctree::leftover::ProcTable;
    use std::collections::{HashMap, HashSet};
    let table = ProcTable::read();
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for (pid, row) in &table.0 {
        children.entry(row.ppid).or_default().push(*pid);
    }
    let mut todo: Vec<i32> = roots
        .iter()
        .copied()
        .filter(|p| table.0.contains_key(p))
        .collect();
    if todo.is_empty() {
        return None;
    }
    let mut done = HashSet::new();
    let mut sum = 0u64;
    while let Some(pid) = todo.pop() {
        if !done.insert(pid) {
            continue;
        }
        sum = sum.saturating_add(sys::pid_cpu_ns(pid).unwrap_or(0));
        todo.extend(children.get(&pid).into_iter().flatten());
    }
    Some(sum)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn tree_cpu_ns(_roots: &[i32]) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_files_are_parsed() {
        assert_eq!(
            parse_proc_stat("cpu  100 5 40 800 20 1 2 3 9 9\ncpu0 1 1 1 1\n"),
            Some(CpuTicks {
                user: 105,
                sys: 46,
                idle: 820
            })
        );
        assert_eq!(parse_proc_stat("intr 1 2\n"), None);
        assert_eq!(parse_swap_pages("pswpout 9\npswpin 42\n"), Some((42, 9)));
        assert_eq!(parse_swap_pages("pswpin 42\n"), None);
        let psi = "some avg10=12.34 avg60=1.00 avg300=0.10 total=5\nfull avg10=3.00 avg60=0 avg300=0 total=1\n";
        assert_eq!(parse_psi_some_avg10(psi), Some(12.34));
        assert_eq!(parse_psi_some_avg10(""), None);
        // 이름에 괄호·빈칸이 있어도 마지막 `)` 뒤부터 센다. 14~17번째 칸의 합이다.
        let stat = "7 (a) b) S 1 2 3 4 5 6 7 8 9 10 100 20 3 4 20 0 1 0 999";
        assert_eq!(parse_pid_ticks(stat), Some(127));
        assert_eq!(parse_pid_ticks("7 (x) S 1"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_wrapped_counter_still_gives_the_difference() {
        let was = CpuTicks {
            user: u64::from(u32::MAX) - 1,
            sys: 5,
            idle: 0,
        };
        let now = CpuTicks {
            user: 3,
            sys: 9,
            idle: 7,
        };
        let d = now.since(was);
        assert_eq!((d.user, d.sys, d.idle), (5, 4, 7));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn this_device_is_readable_and_reaped_children_count() {
        let a = cpu_ticks().expect("cpu");
        assert!(a.user + a.sys + a.idle > 0);
        assert!(swap_bytes().is_some());
        let me = [std::process::id() as i32];
        let before = tree_cpu_ns(&me).expect("tree");
        // 떴다가 끝난 자식 — 두 번 읽는 사이에만 살았다.
        let ok = std::process::Command::new("/bin/sh")
            .args(["-c", "i=0; while [ $i -lt 100000 ]; do i=$((i+1)); done"])
            .status()
            .expect("sh");
        assert!(ok.success());
        let used = tree_cpu_ns(&me).expect("tree") - before;
        assert!(used >= 10_000_000, "{used}ns");
        assert_eq!(tree_cpu_ns(&[i32::MAX]), None);
    }
}
