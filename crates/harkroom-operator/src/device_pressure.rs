//! CPU·스왑 압박을 재고 「제안 상한」을 로그에 적는다. **턴을 받는 판정에는 아직 쓰지 않는다** — 판정은
//! [`crate::turn_slots`] 가 하던 대로 한다. 기준값이 맞는지 로그로 먼저 본다.
//!
//! 재기: [`SAMPLE_EVERY`] 마다 누적값을 읽어 최근 [`WINDOW`]번 사이의 차이(약 30초)로 속도를 낸다. 못 읽은 값은 제약에서 빠진다.
//!
//! 계산([`propose`]) — [`crate::device_capacity::decide`] 의 천장·가용 메모리·디스크는 그대로 두고 둘을 더한다:
//! - CPU: 더 띄울 수 있는 수 = (유휴 코어 − 전체의 1/[`CPU_RESERVE_DIV`]) ÷ [`TURN_CORES`].
//! - 스왑: 되읽기가 [`SWAPIN_FULL_BYTES`]/초 이상이면 0. 리눅스에 PSI 가 있으면 그 값([`PSI_FULL_PCT`])으로 본다.
//!
//! CPU 만 찼을 때([`Proposal::slow`]): 하크룸 밖의 일이 CPU 를 채웠다고 하한에 묶이지 않게 천천히 받되, 하크룸 자신이
//! 제 몫(전체 코어의 1/[`OWN_SHARE_DIV`])을 다 썼으면 받지 않는다. 제 몫은 실제로 잰 CPU 와 「도는 턴 × [`TURN_CORES`]」 중
//! 큰 쪽이다 — 기기가 막히면 턴이 CPU 를 못 얻어 작게 재지기 때문이다.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harkroom_os::load::{self, CpuTicks};

use crate::device_capacity::{Capacity, MIN_TURNS, decide, measure};
use crate::turn_slot_ledger::{LEDGER_FILE, Ledger, SHARED_ENV, shared_enabled};
use crate::turn_slots::TurnSlots;

pub const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// 들고 있는 표본 수 — 처음과 끝의 차이가 30초다.
const WINDOW: usize = 4;
/// 턴 하나가 쓰는 CPU(코어). **추정값** — CPU 가 모자란 기기에서 잰 0.19~0.25 를 두 배로 잡았다.
pub const TURN_CORES: f64 = 0.5;
/// 남겨 둘 CPU(전체의 1/N) — 메모리의 남겨 둘 몫과 같은 비율이다.
pub const CPU_RESERVE_DIV: f64 = 8.0;
/// CPU 가 찼을 때 하크룸이 쓸 수 있는 몫(전체의 1/N) — 메모리 천장과 같은 비율이다.
pub const OWN_SHARE_DIV: f64 = 2.0;
/// 스왑에서 초당 이만큼 되읽으면 메모리가 찬 것으로 본다. **추정값**.
pub const SWAPIN_FULL_BYTES: f64 = 16.0 * 1024.0 * 1024.0;
/// 리눅스 PSI `some avg10` 이 이 이상이면 메모리가 찬 것으로 본다. **추정값**.
pub const PSI_FULL_PCT: f64 = 10.0;

/// 이유가 그대로일 때 다시 적는 간격 — 기다리는 동안과 한가할 때.
const LOG_BUSY: Duration = Duration::from_secs(60);
const LOG_IDLE: Duration = Duration::from_secs(600);

/// 한 번 읽은 누적값.
#[derive(Debug, Clone)]
struct Sample {
    at: Instant,
    cpu: Option<CpuTicks>,
    swapin: Option<u64>,
    own_ns: Option<u64>,
    /// `own_ns` 를 센 오퍼레이터들 — 바뀌면 앞뒤를 빼지 않는다.
    roots: Vec<i32>,
}

/// 표본 사이의 속도. 못 읽은 칸은 `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pressure {
    pub secs: f64,
    pub cores: f64,
    /// 0~1.
    pub idle: Option<f64>,
    pub sys: Option<f64>,
    /// 이 기기의 오퍼레이터들과 그 아래 프로세스가 쓴 코어 수.
    pub own_cores: Option<f64>,
    pub swapin_per_sec: Option<f64>,
    pub psi: Option<f64>,
}

fn between(a: &Sample, b: &Sample, cores: f64, psi: Option<f64>) -> Pressure {
    let secs = b.at.duration_since(a.at).as_secs_f64();
    if secs <= 0.0 {
        return Pressure::default();
    }
    let cpu = a
        .cpu
        .zip(b.cpu)
        .map(|(x, y)| y.since(x))
        .map(|d| (d, (d.user + d.sys + d.idle) as f64))
        .filter(|(_, total)| *total > 0.0);
    Pressure {
        secs,
        cores,
        idle: cpu.map(|(d, t)| d.idle as f64 / t),
        sys: cpu.map(|(d, t)| d.sys as f64 / t),
        own_cores: (a.roots == b.roots)
            .then(|| a.own_ns.zip(b.own_ns))
            .flatten()
            .map(|(x, y)| y.saturating_sub(x) as f64 / 1e9 / secs),
        swapin_per_sec: a
            .swapin
            .zip(b.swapin)
            .map(|(x, y)| y.saturating_sub(x) as f64 / secs),
        psi,
    }
}

/// 새 턴이 기다리는 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Cpu,
    Swap,
    MemAvailable,
    Disk,
    Ceiling,
}

impl Reason {
    fn label(self) -> &'static str {
        match self {
            Reason::Cpu => "CPU",
            Reason::Swap => "스왑",
            Reason::MemAvailable => "가용 메모리",
            Reason::Disk => "디스크",
            Reason::Ceiling => "전체 메모리 천장",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub limit: u32,
    /// 비어 있으면 지금 새 턴을 받을 수 있다.
    pub reasons: Vec<Reason>,
    /// CPU 만 찼고 하크룸이 제 몫을 다 쓰지 않았다 — 천천히 받아도 된다.
    pub slow: bool,
}

/// 지금 도는 턴이 `in_use` 개일 때의 제안 상한.
pub fn propose(cap: &Capacity, p: &Pressure, in_use: usize) -> Proposal {
    let used = u32::try_from(in_use).unwrap_or(u32::MAX);
    let mut limit = decide(cap, in_use).limit;
    let mut reasons = Vec::new();
    if let Some(idle) = p.idle.filter(|_| p.cores > 0.0) {
        let spare = idle * p.cores - p.cores / CPU_RESERVE_DIV;
        // 음수·소수점은 `as` 가 0 쪽으로 자른다.
        let n = used.saturating_add((spare / TURN_CORES) as u32);
        if n <= used {
            reasons.push(Reason::Cpu);
        }
        limit = limit.min(n);
    }
    let swapping = match p.psi {
        Some(pct) => pct >= PSI_FULL_PCT,
        None => p.swapin_per_sec.is_some_and(|b| b >= SWAPIN_FULL_BYTES),
    };
    if swapping {
        reasons.push(Reason::Swap);
        limit = limit.min(used);
    }
    // 하나씩만 넣고 다시 계산해, 저마다 새 턴을 막는지 본다.
    let ceiling = Capacity {
        mem_available: None,
        disk_free: None,
        ..*cap
    };
    let blocks = |c: Capacity| decide(&c, in_use).limit <= used;
    if blocks(ceiling) {
        reasons.push(Reason::Ceiling);
    } else {
        if blocks(Capacity {
            mem_available: cap.mem_available,
            ..ceiling
        }) {
            reasons.push(Reason::MemAvailable);
        }
        if blocks(Capacity {
            disk_free: cap.disk_free,
            ..ceiling
        }) {
            reasons.push(Reason::Disk);
        }
    }
    let limit = limit.max(MIN_TURNS);
    if used < limit {
        reasons.clear();
    }
    let own = p.own_cores.unwrap_or(0.0).max(in_use as f64 * TURN_CORES);
    let slow = reasons == [Reason::Cpu] && own < p.cores / OWN_SHARE_DIV;
    Proposal {
        limit,
        reasons,
        slow,
    }
}

fn pct(v: Option<f64>) -> String {
    v.map_or("모름".into(), |x| format!("{:.1}%", x * 100.0))
}

/// 로그 한 줄.
fn describe(d: &Proposal, p: &Pressure, in_use: usize, now: Option<u32>) -> String {
    let why = if d.reasons.is_empty() {
        "새 턴을 받을 수 있다".to_string()
    } else {
        let names: Vec<&str> = d.reasons.iter().map(|r| r.label()).collect();
        let slow = if d.slow {
            ", 천천히 받기 가능"
        } else {
            ""
        };
        format!("새 턴 대기: {}{slow}", names.join("·"))
    };
    let mem = match (p.psi, p.swapin_per_sec) {
        (Some(x), _) => format!("메모리 멈춤 {x:.1}%"),
        (None, Some(b)) => format!("스왑 되읽기 초당 {:.1}MB", b / 1024.0 / 1024.0),
        (None, None) => "스왑 되읽기 모름".into(),
    };
    format!(
        "제안 상한(아직 판정에 쓰지 않음): {} — {why} (최근 {:.0}초 CPU 유휴 {}·sys {}, 코어 {:.0}, 하크룸 {}, {mem}, 도는 턴 {in_use}, 지금 상한 {})",
        d.limit,
        p.secs,
        pct(p.idle),
        pct(p.sys),
        p.cores,
        p.own_cores.map_or("모름".into(), |c| format!("{c:.1}코어")),
        now.map_or("없음".into(), |m| m.to_string()),
    )
}

/// 언제 적을지 — 이유가 바뀌면 바로, 그대로면 간격마다.
#[derive(Default)]
struct LogGate {
    last: Option<(Instant, Vec<Reason>, bool)>,
}

impl LogGate {
    fn pass(&mut self, at: Instant, d: &Proposal) -> bool {
        let every = if d.reasons.is_empty() {
            LOG_IDLE
        } else {
            LOG_BUSY
        };
        let due = self.last.as_ref().is_none_or(|(t, reasons, slow)| {
            *reasons != d.reasons || *slow != d.slow || at.duration_since(*t) >= every
        });
        if due {
            self.last = Some((at, d.reasons.clone(), d.slow));
        }
        due
    }
}

/// 재는 스레드. 프로세스가 사는 동안 돈다. 턴을 받는 길은 이 스레드를 기다리지 않는다.
pub fn spawn(slots: Arc<Mutex<TurnSlots>>, home: Option<PathBuf>) {
    std::thread::spawn(move || {
        let agent = home.as_ref().map(|h| h.join(".harkroom-agent"));
        let ledger = agent
            .as_ref()
            .filter(|_| shared_enabled(std::env::var(SHARED_ENV).ok().as_deref()))
            .map(|d| Ledger::new(d.join(LEDGER_FILE)));
        let disks: Vec<&Path> = [agent.as_deref(), home.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let cores = std::thread::available_parallelism().map_or(0.0, |n| n.get() as f64);
        let mut ring: VecDeque<Sample> = VecDeque::new();
        let mut gate = LogGate::default();
        loop {
            // 같은 기기의 다른 오퍼레이터 몫도 합친다 — 상한은 기기 합계로 센다.
            let others = ledger.as_ref().map(Ledger::others).unwrap_or_default();
            let mut roots: Vec<i32> = others
                .iter()
                .filter_map(|r| i32::try_from(r.pid).ok())
                .chain([std::process::id() as i32])
                .collect();
            roots.sort_unstable();
            let sample = Sample {
                at: Instant::now(),
                cpu: load::cpu_ticks(),
                swapin: load::swapin_bytes(),
                own_ns: load::tree_cpu_ns(&roots),
                roots,
            };
            if let Some(first) = ring.front() {
                let p = between(first, &sample, cores, load::memory_stall_pct());
                let (mine, now_max) = slots.lock().map_or((0, None), |s| (s.in_use(), s.max()));
                let in_use = others.iter().fold(mine, |a, r| a.saturating_add(r.held));
                let d = propose(&measure(&disks), &p, in_use);
                if gate.pass(sample.at, &d) {
                    eprintln!("{}", describe(&d, &p, in_use, now_max));
                }
            }
            ring.push_back(sample);
            if ring.len() >= WINDOW {
                ring.pop_front();
            }
            std::thread::sleep(SAMPLE_EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: f64 = 1024.0 * 1024.0;

    fn mac(avail_gb: f64) -> Capacity {
        Capacity {
            mem_total: Some(16 * GIB),
            mem_available: Some((avail_gb * GIB as f64) as u64),
            disk_free: Some(180 * GIB),
        }
    }

    fn load(idle: f64, own: f64, swap_mb: f64) -> Pressure {
        Pressure {
            secs: 30.0,
            cores: 10.0,
            idle: Some(idle),
            sys: Some(0.6),
            own_cores: Some(own),
            swapin_per_sec: Some(swap_mb * MIB),
            psi: None,
        }
    }

    #[test]
    fn measured_overload_stops_new_turns() {
        // 과부하 실측: 도는 턴 15, 유휴 0.2%, 스왑 초당 9,300쪽(16KB). 옛 식은 16 이었다.
        let (cap, p) = (mac(5.0), load(0.002, 3.0, 145.0));
        assert_eq!(decide(&cap, 15).limit, 16);
        let d = propose(&cap, &p, 15);
        assert_eq!(
            (d.limit, d.reasons, d.slow),
            (15, vec![Reason::Cpu, Reason::Swap], false)
        );
        // 턴이 끝나 8개로 줄어도 다시 채우지 않는다.
        assert_eq!(propose(&cap, &p, 8).limit, 8);
        // 하한은 지킨다.
        let d = propose(&cap, &p, 0);
        assert_eq!((d.limit, d.reasons), (MIN_TURNS, vec![]));
    }

    #[test]
    fn spare_cpu_admits_by_the_core() {
        // (3 − 1.25) ÷ 0.5 = 3개 더.
        let d = propose(&mac(6.0), &load(0.3, 2.0, 0.0), 8);
        assert_eq!((d.limit, d.reasons), (11, vec![]));
    }

    #[test]
    fn full_cpu_admits_slowly_only_within_our_share() {
        let slow = |own: f64, in_use: usize| propose(&mac(10.0), &load(0.0, own, 0.0), in_use).slow;
        // 밖의 일이 CPU 를 채웠다 — 하한에 묶이지 않는다.
        assert!(slow(0.4, 2));
        assert!(slow(0.4, 9));
        // 우리 턴이 적어도 빌드로 제 몫을 다 썼으면 받지 않는다.
        assert!(!slow(5.0, 3));
        // 막힌 기기에서는 작게 재진다 — 턴 수로 센 몫이 막는다.
        assert!(!slow(4.1, 10));
        assert!(!slow(4.1, 15));
        // 스왑까지 찼으면 받지 않는다.
        assert!(!propose(&mac(10.0), &load(0.0, 0.4, 16.0), 2).slow);
        // 하크룸 몫을 못 읽어도 턴 수로 센다.
        let mut p = load(0.0, 0.0, 0.0);
        p.own_cores = None;
        assert!(propose(&mac(10.0), &p, 9).slow);
        assert!(!propose(&mac(10.0), &p, 10).slow);
    }

    #[test]
    fn swap_boundary_and_psi() {
        let swap = |mb: f64| propose(&mac(10.0), &load(0.9, 1.0, mb), 4).reasons;
        assert_eq!(swap(15.9), vec![]);
        assert_eq!(swap(16.0), vec![Reason::Swap]);
        // PSI 가 있으면 되읽기 양은 보지 않는다.
        let mut p = load(0.9, 1.0, 500.0);
        p.psi = Some(9.9);
        assert_eq!(propose(&mac(10.0), &p, 4).reasons, vec![]);
        p.psi = Some(10.0);
        assert_eq!(propose(&mac(10.0), &p, 4).reasons, vec![Reason::Swap]);
    }

    #[test]
    fn unread_values_leave_the_old_decision() {
        for in_use in [0, 3, 15, 16] {
            let cap = mac(5.0);
            let d = propose(&cap, &Pressure::default(), in_use);
            assert_eq!(d.limit, decide(&cap, in_use).limit, "{in_use}");
            assert!(!d.slow);
        }
    }

    #[test]
    fn memory_disk_and_ceiling_are_told_apart() {
        let idle = load(0.9, 1.0, 0.0);
        let why = |cap: Capacity, n: usize| propose(&cap, &idle, n).reasons;
        assert_eq!(why(mac(12.0), 16), vec![Reason::Ceiling]);
        assert_eq!(why(mac(1.0), 5), vec![Reason::MemAvailable]);
        let mut both = mac(1.0);
        both.disk_free = Some(GIB);
        assert_eq!(why(both, 5), vec![Reason::MemAvailable, Reason::Disk]);
    }

    #[test]
    fn rates_come_from_the_difference() {
        let t0 = Instant::now();
        let ticks = |user, sys, idle| Some(CpuTicks { user, sys, idle });
        let a = Sample {
            at: t0,
            cpu: ticks(100, 100, 100),
            swapin: Some(1000),
            own_ns: Some(5_000_000_000),
            roots: vec![1],
        };
        let mut b = Sample {
            at: t0 + Duration::from_secs(10),
            cpu: ticks(130, 160, 110),
            swapin: Some(6000),
            own_ns: Some(25_000_000_000),
            roots: vec![1],
        };
        let p = between(&a, &b, 10.0, None);
        assert_eq!((p.idle, p.sys), (Some(0.1), Some(0.6)));
        assert_eq!((p.own_cores, p.swapin_per_sec), (Some(2.0), Some(500.0)));
        // 센 오퍼레이터가 바뀌었으면 하크룸 몫은 모른다.
        b.roots = vec![1, 2];
        assert_eq!(between(&a, &b, 10.0, None).own_cores, None);
    }

    #[test]
    fn log_line_and_cadence() {
        let p = load(0.002, 2.9, 145.0);
        let d = propose(&mac(5.0), &p, 15);
        assert_eq!(
            describe(&d, &p, 15, Some(16)),
            "제안 상한(아직 판정에 쓰지 않음): 15 — 새 턴 대기: CPU·스왑 (최근 30초 CPU 유휴 0.2%·sys 60.0%, 코어 10, 하크룸 2.9코어, 스왑 되읽기 초당 145.0MB, 도는 턴 15, 지금 상한 16)"
        );
        let free = propose(&mac(10.0), &load(0.9, 1.0, 0.0), 3);
        let mut g = LogGate::default();
        let t = Instant::now();
        let s = Duration::from_secs;
        assert!(g.pass(t, &d));
        assert!(!g.pass(t + s(50), &d));
        assert!(g.pass(t + s(60), &d));
        assert!(g.pass(t + s(70), &free));
        assert!(!g.pass(t + s(600), &free));
        assert!(g.pass(t + s(670), &free));
    }
}
