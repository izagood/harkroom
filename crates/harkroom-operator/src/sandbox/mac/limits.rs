//! 상자가 쓰는 메모리와 프로세스 수의 상한.
//!
//! | 겹 | 어떻게 |
//! |---|---|
//! | 메모리 | 상자의 모든 프로세스의 합을 [`EVERY`] 마다 재고, 상한에 닿기 전에([`MARGIN`]) 끝낸다 |
//! | 프로세스 수 | 같은 때 센다. 그 사이 불어나는 것은 커널의 사용자별 상한이 막는다 |
//! | 기기의 메모리 | 띄우기 전에 모자라면 기다렸다가 거절하고, 도는 중에 바닥나면 많이 쓰는 상자를 끝낸다 |

use std::io;
use std::time::{Duration, Instant};

use super::procs::{Mark, memory, my_pids};
use crate::device_capacity::memory as machine;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// 재는 간격.
pub const EVERY: Duration = Duration::from_millis(50);
/// 재는 사이에 늘어날 몫. 상한보다 이만큼 앞에서 끝낸다.
const MARGIN: u64 = 256 * MIB;
/// 상자 하나의 프로세스 수.
const PROCS: usize = 512;
/// 기기의 메모리가 바닥났을 때 이보다 많이 쓰는 상자를 끝낸다.
const BIG: u64 = GIB;
/// 남은 메모리가 모자랄 때 기다리는 시간.
const MEMORY_WAIT: Duration = Duration::from_secs(30);

/// 커널의 상한에 더하는 여유. 상자 밖에서 이 사용자의 프로세스가 늘 몫이다.
const SPARE: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub memory: u64,
    pub procs: usize,
}

/// 상한 때문에 끝난 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Memory,
    Tasks,
    /// 이 기기의 메모리가 바닥났다.
    Machine,
}

impl Limits {
    /// 메모리가 `total` 바이트인 기기의 값. 리눅스의 상자와 같은 몫이다.
    pub fn of(total: u64) -> Self {
        Self {
            memory: (total / 4).clamp(2 * GIB, 16 * GIB),
            procs: PROCS,
        }
    }

    pub fn here() -> Option<Self> {
        machine().0.map(Self::of)
    }

    /// 지금 넘었는가.
    pub fn over(&self, mark: &Mark) -> io::Result<Option<Over>> {
        let now = mark.members()?;
        if now.len() > self.procs {
            return Ok(Some(Over::Tasks));
        }
        let used = memory(&now);
        if used > self.memory.saturating_sub(MARGIN) {
            return Ok(Some(Over::Memory));
        }
        if used > BIG
            && let (Some(total), Some(left)) = machine()
            && left < total / 20
        {
            return Ok(Some(Over::Machine));
        }
        Ok(None)
    }

    /// 상자가 물려받을, 이 사용자의 프로세스 수의 상한. 지금 도는 수에 상자의 몫과 여유를 더한다.
    pub fn user_procs(&self) -> Option<libc::rlim_t> {
        Some((my_pids()?.len() + self.procs + SPARE) as libc::rlim_t)
    }
}

/// 상자를 띄울 만큼 메모리가 남기를 기다린다. 끝내 모자라거나 `give_up` 이면 `false`.
pub fn wait_for_memory(give_up: impl Fn() -> bool) -> bool {
    let end = Instant::now() + MEMORY_WAIT;
    loop {
        let (Some(total), Some(left)) = machine() else {
            return false;
        };
        if left >= (total / 10).max(4 * GIB).min(total / 2) {
            return true;
        }
        if give_up() || Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
