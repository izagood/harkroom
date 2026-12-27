//! CPU·스왑 압박을 재서 동시 턴 판정([`crate::turn_slots`])에 넘긴다.
//!
//! 재기: [`SAMPLE_EVERY`] 마다 누적값을 읽어 최근 [`WINDOW`]번 사이의 차이(약 30초)로 속도를 낸다. 못 읽은 값은 제약에서 빠진다.
//!
//! 계산([`rooms`]) — [`crate::device_capacity`] 의 천장·가용 메모리·디스크에 둘을 더한다:
//! - CPU: 더 띄울 수 있는 수 = (유휴 코어 − 전체의 1/[`CPU_RESERVE_DIV`]) ÷ [`TURN_CORES`].
//! - 스왑: 되읽기가 [`SWAPIN_FULL_BYTES`]/초 이상이면 0. 리눅스에 PSI 가 있으면 그 값([`PSI_FULL_PCT`])으로 본다.
//!   내보내기는 로그에만 적는다 — 그것만으로 막을 기준값이 아직 없다.
//!
//! CPU 만 찼을 때([`own_share_left`]): 하크룸 밖의 일이 CPU 를 채웠다고 하한에 묶이지 않게 천천히 받되, 하크룸 자신이
//! 제 몫(전체 코어의 1/[`OWN_SHARE_DIV`])을 다 썼으면 받지 않는다. 제 몫은 실제로 잰 CPU 와 「도는 턴 × [`TURN_CORES`]」 중
//! 큰 쪽이다 — 기기가 막히면 턴이 CPU 를 못 얻어 작게 재지기 때문이다.
//!
//! 로그는 판정이 낸 상한과 이유를 그대로 적는다 — 기준값을 나중에 다시 볼 수 있게 잰 값도 함께 적는다.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harkroom_os::load::{self, CpuTicks};

use crate::device_capacity::{Bound, Capacity, Rooms};
use crate::turn_slot_ledger::{LEDGER_FILE, Ledger, SHARED_ENV, shared_enabled};
use crate::turn_slots::{Status, TurnSlots};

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
    /// 되읽은 바이트, 내보낸 바이트.
    swap: Option<(u64, u64)>,
    /// 이 오퍼레이터와 그 아래가 쓴 CPU.
    mine_ns: Option<u64>,
    /// 장부에 있는 다른 오퍼레이터들과 그 아래가 쓴 CPU.
    others_ns: Option<u64>,
    /// `others_ns` 를 센 오퍼레이터들 — 바뀌면 앞뒤를 빼지 않는다.
    others: Vec<i32>,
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
    pub swapout_per_sec: Option<f64>,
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
    let swap = a.swap.zip(b.swap).map(|((r0, w0), (r1, w1))| {
        let rate = |was: u64, now: u64| now.saturating_sub(was) as f64 / secs;
        (rate(r0, r1), rate(w0, w1))
    });
    Pressure {
        secs,
        cores,
        idle: cpu.map(|(d, t)| d.idle as f64 / t),
        sys: cpu.map(|(d, t)| d.sys as f64 / t),
        // 남의 pid 는 장부에서 온다 — 틀리거나 바뀌어도 내가 직접 잰 몫 밑으로는 내려가지 않게 따로 뺀다.
        own_cores: a.mine_ns.zip(b.mine_ns).map(|(x, y)| {
            let others = (a.others == b.others)
                .then(|| a.others_ns.zip(b.others_ns))
                .flatten()
                .map_or(0, |(x, y)| y.saturating_sub(x));
            y.saturating_sub(x).saturating_add(others) as f64 / 1e9 / secs
        }),
        swapin_per_sec: swap.map(|(read, _)| read),
        swapout_per_sec: swap.map(|(_, written)| written),
        psi,
    }
}

/// 잰 값으로 자원마다 더 띄울 수 있는 수를 낸다.
pub fn rooms(cap: &Capacity, p: &Pressure) -> Rooms {
    let mut r = Rooms::of(cap);
    r.cpu = p.idle.filter(|_| p.cores > 0.0).map(|idle| {
        let spare = idle * p.cores - p.cores / CPU_RESERVE_DIV;
        // 음수·소수점은 `as` 가 0 쪽으로 자른다.
        (spare / TURN_CORES) as u32
    });
    let swapping = match p.psi {
        Some(pct) => pct >= PSI_FULL_PCT,
        None => p.swapin_per_sec.is_some_and(|b| b >= SWAPIN_FULL_BYTES),
    };
    r.swap = swapping.then_some(0);
    r
}

/// 하크룸이 제 몫의 CPU 를 아직 다 쓰지 않았는가. `in_use` 는 기기 합계다.
pub fn own_share_left(p: &Pressure, in_use: usize) -> bool {
    p.own_cores.unwrap_or(0.0).max(in_use as f64 * TURN_CORES) < p.cores / OWN_SHARE_DIV
}

fn pct(v: Option<f64>) -> String {
    v.map_or("모름".into(), |x| format!("{:.1}%", x * 100.0))
}

fn mb(v: Option<f64>) -> String {
    v.map_or("모름".into(), |b| {
        format!("초당 {:.1}MB", b / 1024.0 / 1024.0)
    })
}

/// 로그 한 줄.
fn describe(d: &Status, p: &Pressure) -> String {
    let why = if d.why.is_empty() {
        "새 턴을 받을 수 있다".to_string()
    } else {
        let names: Vec<&str> = d.why.iter().map(|r| r.label()).collect();
        let slow = if d.slow {
            ", 천천히 받기 가능"
        } else {
            ""
        };
        format!("새 턴 대기: {}{slow}", names.join("·"))
    };
    let psi = p
        .psi
        .map_or(String::new(), |x| format!(", 메모리 멈춤 {x:.1}%"));
    format!(
        "동시 턴 판정: 상한 {} — {why} (최근 {:.0}초 CPU 유휴 {}·sys {}, 코어 {:.0}, 하크룸 {}, 스왑 되읽기 {}·내보내기 {}{psi}, 도는 턴 {})",
        d.limit,
        p.secs,
        pct(p.idle),
        pct(p.sys),
        p.cores,
        p.own_cores.map_or("모름".into(), |c| format!("{c:.1}코어")),
        mb(p.swapin_per_sec),
        mb(p.swapout_per_sec),
        d.in_use,
    )
}

/// 언제 적을지 — 이유가 바뀌면 바로, 그대로면 간격마다.
#[derive(Default)]
struct LogGate {
    last: Option<(Instant, Vec<Bound>, bool)>,
}

impl LogGate {
    fn pass(&mut self, at: Instant, d: &Status) -> bool {
        let every = if d.why.is_empty() { LOG_IDLE } else { LOG_BUSY };
        let due = self.last.as_ref().is_none_or(|(t, why, slow)| {
            *why != d.why || *slow != d.slow || at.duration_since(*t) >= every
        });
        if due {
            self.last = Some((at, d.why.clone(), d.slow));
        }
        due
    }
}

/// 재는 스레드. 프로세스가 사는 동안 돈다. 턴을 받는 길은 이 스레드를 기다리지 않는다.
pub fn spawn(slots: Arc<Mutex<TurnSlots>>, home: Option<PathBuf>) {
    std::thread::spawn(move || {
        let ledger = home
            .filter(|_| shared_enabled(std::env::var(SHARED_ENV).ok().as_deref()))
            .map(|h| Ledger::new(h.join(".harkroom-agent").join(LEDGER_FILE)));
        let cores = std::thread::available_parallelism().map_or(0.0, |n| n.get() as f64);
        let me = [std::process::id() as i32];
        let mut ring: VecDeque<Sample> = VecDeque::new();
        let mut gate = LogGate::default();
        loop {
            // 같은 기기의 다른 오퍼레이터 몫도 합친다 — 상한은 기기 합계로 센다.
            let mut others: Vec<i32> = ledger
                .as_ref()
                .map(Ledger::others)
                .unwrap_or_default()
                .iter()
                .filter_map(|r| i32::try_from(r.pid).ok())
                .collect();
            others.sort_unstable();
            let sample = Sample {
                at: Instant::now(),
                cpu: load::cpu_ticks(),
                swap: load::swap_bytes(),
                mine_ns: load::tree_cpu_ns(&me),
                others_ns: load::tree_cpu_ns(&others),
                others,
            };
            if let Some(first) = ring.front() {
                let p = between(first, &sample, cores, load::memory_stall_pct());
                let status = slots.lock().ok().and_then(|mut s| s.tick(p));
                if let Some(d) = status
                    && gate.pass(sample.at, &d)
                {
                    eprintln!("{}", describe(&d, &p));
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
    use crate::device_capacity::{MIN_TURNS, decide};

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
            swapout_per_sec: Some(2.0 * MIB),
            psi: None,
        }
    }

    /// 막 잰 값의 상한과 이유.
    fn judge(cap: &Capacity, p: &Pressure, in_use: usize) -> (u32, Vec<Bound>) {
        let r = rooms(cap, p);
        let limit = r.limit(in_use, r.least());
        let full = in_use >= limit as usize;
        (
            limit,
            if full {
                r.bounds(in_use, r.least())
            } else {
                vec![]
            },
        )
    }

    #[test]
    fn measured_overload_stops_new_turns() {
        // 과부하 실측: 도는 턴 15, 유휴 0.2%, 스왑 초당 9,300쪽(16KB). 옛 식은 16 이었다.
        let (cap, p) = (mac(5.0), load(0.002, 3.0, 145.0));
        assert_eq!(decide(&cap, 15).limit, 16);
        let both = vec![Bound::Cpu, Bound::Swap];
        assert_eq!(judge(&cap, &p, 15), (15, both.clone()));
        // 턴이 끝나 8개로 줄어도 다시 채우지 않는다.
        assert_eq!(judge(&cap, &p, 8), (8, both));
        // 하한은 지킨다.
        assert_eq!(judge(&cap, &p, 0), (MIN_TURNS, vec![]));
    }

    #[test]
    fn spare_cpu_admits_by_the_core() {
        // (3 − 1.25) ÷ 0.5 = 3개 더.
        assert_eq!(judge(&mac(6.0), &load(0.3, 2.0, 0.0), 8), (11, vec![]));
    }

    #[test]
    fn our_share_is_the_larger_of_measured_and_counted() {
        let left = |own: f64, in_use: usize| own_share_left(&load(0.0, own, 0.0), in_use);
        assert!(left(0.4, 2));
        assert!(left(0.4, 9));
        // 우리 턴이 적어도 빌드로 제 몫을 다 썼다.
        assert!(!left(5.0, 3));
        // 막힌 기기에서는 작게 재진다 — 턴 수로 센 몫이 막는다.
        assert!(!left(4.1, 10));
        // 하크룸 몫을 못 읽어도 턴 수로 센다. 아무것도 못 쟀으면 남은 몫이 없는 것으로 본다.
        let mut p = load(0.0, 0.0, 0.0);
        p.own_cores = None;
        assert!(own_share_left(&p, 9));
        assert!(!own_share_left(&p, 10));
        assert!(!own_share_left(&Pressure::default(), 0));
    }

    #[test]
    fn swap_boundary_and_psi() {
        let why = |p: &Pressure| judge(&mac(10.0), p, 4).1;
        assert_eq!(why(&load(0.9, 1.0, 15.9)), vec![]);
        assert_eq!(why(&load(0.9, 1.0, 16.0)), vec![Bound::Swap]);
        // 내보내기만으로는 막지 않는다.
        let mut p = load(0.9, 1.0, 0.0);
        p.swapout_per_sec = Some(500.0 * MIB);
        assert_eq!(why(&p), vec![]);
        // PSI 가 있으면 되읽기 양은 보지 않는다.
        let mut p = load(0.9, 1.0, 500.0);
        p.psi = Some(9.9);
        assert_eq!(why(&p), vec![]);
        p.psi = Some(10.0);
        assert_eq!(why(&p), vec![Bound::Swap]);
    }

    #[test]
    fn unread_values_leave_the_old_limit() {
        for in_use in [0, 3, 15, 16] {
            let cap = mac(5.0);
            let d = judge(&cap, &Pressure::default(), in_use);
            assert_eq!(d.0, decide(&cap, in_use).limit, "{in_use}");
        }
    }

    #[test]
    fn memory_disk_and_ceiling_are_told_apart() {
        let why = |cap: Capacity, p: Pressure, n: usize| judge(&cap, &p, n).1;
        let idle = load(0.9, 1.0, 0.0);
        assert_eq!(why(mac(12.0), idle, 16), vec![Bound::MemTotal]);
        assert_eq!(why(mac(1.0), idle, 5), vec![Bound::MemAvailable]);
        let mut both = mac(1.0);
        both.disk_free = Some(GIB);
        assert_eq!(
            why(both, idle, 5),
            vec![Bound::MemAvailable, Bound::DiskFree]
        );
        // 천장까지 돌고 CPU 도 찼다.
        assert_eq!(
            why(mac(12.0), load(0.0, 1.0, 0.0), 16),
            vec![Bound::Cpu, Bound::MemTotal]
        );
    }

    #[test]
    fn rates_come_from_the_difference() {
        let t0 = Instant::now();
        let ticks = |user, sys, idle| Some(CpuTicks { user, sys, idle });
        let a = Sample {
            at: t0,
            cpu: ticks(100, 100, 100),
            swap: Some((1000, 0)),
            mine_ns: Some(1_000_000_000),
            others_ns: Some(4_000_000_000),
            others: vec![1],
        };
        let mut b = Sample {
            at: t0 + Duration::from_secs(10),
            cpu: ticks(130, 160, 110),
            swap: Some((6000, 20_000)),
            mine_ns: Some(6_000_000_000),
            others_ns: Some(19_000_000_000),
            others: vec![1],
        };
        let p = between(&a, &b, 10.0, None);
        assert_eq!((p.idle, p.sys), (Some(0.1), Some(0.6)));
        assert_eq!(p.own_cores, Some(2.0));
        assert_eq!(
            (p.swapin_per_sec, p.swapout_per_sec),
            (Some(500.0), Some(2000.0))
        );
        // 장부의 줄이 바뀌거나 남의 합이 줄어도 내가 잰 몫은 남는다.
        b.others = vec![1, 2];
        assert_eq!(between(&a, &b, 10.0, None).own_cores, Some(0.5));
        b.others = vec![1];
        b.others_ns = Some(0);
        assert_eq!(between(&a, &b, 10.0, None).own_cores, Some(0.5));
        b.mine_ns = None;
        assert_eq!(between(&a, &b, 10.0, None).own_cores, None);
    }

    #[test]
    fn log_line_and_cadence() {
        let status = |limit, in_use, why: &[Bound], slow| Status {
            limit,
            in_use,
            why: why.to_vec(),
            slow,
        };
        let d = status(15, 15, &[Bound::Cpu, Bound::Swap], false);
        let mut p = load(0.002, 2.9, 145.0);
        assert_eq!(
            describe(&d, &p),
            "동시 턴 판정: 상한 15 — 새 턴 대기: CPU·스왑 (최근 30초 CPU 유휴 0.2%·sys 60.0%, 코어 10, 하크룸 2.9코어, 스왑 되읽기 초당 145.0MB·내보내기 초당 2.0MB, 도는 턴 15)"
        );
        p.psi = Some(12.0);
        p.swapin_per_sec = None;
        let line = describe(&status(2, 2, &[Bound::Cpu], true), &p);
        assert!(
            line.contains("새 턴 대기: CPU, 천천히 받기 가능 ("),
            "{line}"
        );
        assert!(
            line.contains("스왑 되읽기 모름·내보내기 초당 2.0MB, 메모리 멈춤 12.0%"),
            "{line}"
        );
        let free = status(9, 3, &[], false);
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
