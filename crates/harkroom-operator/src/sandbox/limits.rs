//! 상자가 쓰는 메모리와 작업(프로세스·스레드) 수의 상한. 사용자 systemd 의 scope 로 건다.
//!
//! | 겹 | 어디에 |
//! |---|---|
//! | 상자 하나 | 상자마다 scope 하나. 임시 폴더에 쓴 것도 메모리로 센다 |
//! | 띄우기 전 | 남은 메모리가 적으면 기다렸다가 거절한다([`wait_for_memory`]) |
//! | 상자 전체 | scope 들을 담은 [`SLICE`]. 이 OS 사용자의 모든 턴이 같이 쓴다 |

use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// 상자들의 scope 를 담는 slice.
pub const SLICE: &str = "harkroom-boxes.slice";
/// 상자 하나의 작업 수(스레드 포함).
const TASKS: u64 = 1024;
/// 남은 메모리가 모자랄 때 기다리는 시간.
const MEMORY_WAIT: Duration = Duration::from_secs(30);

const CGROUPS: &str = "/sys/fs/cgroup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// 상자 하나의 메모리. 스왑은 쓰지 않는다.
    pub memory: u64,
    pub tasks: u64,
    /// 상자 전체의 메모리.
    pub all: u64,
}

impl Limits {
    /// 메모리가 `total` 바이트인 기기의 값. 커널이 쪽 단위로 내리므로 MiB 로 맞춘다.
    pub fn of(total: u64) -> Self {
        let whole = |n: u64| n / MIB * MIB;
        Self {
            memory: whole((total / 4).clamp(2 * GIB, 16 * GIB)),
            tasks: TASKS,
            all: whole(total / 10 * 8),
        }
    }

    /// 이 기기의 값.
    pub fn here() -> io::Result<Self> {
        Ok(Self::of(meminfo("MemTotal:")?))
    }

    /// 임시 폴더 하나의 크기.
    pub fn tmp(&self) -> u64 {
        (self.memory / 4).min(2 * GIB)
    }

    /// 상자를 scope 에 넣는 `systemd-run` 인자. 뒤에 명령이 온다.
    ///
    /// 설명을 정해 둔다 — 비우면 명령줄이 기기의 로그에 남는다.
    pub fn scope_args(&self) -> Vec<String> {
        let mut a: Vec<String> = ["--user", "--scope", "--collect", "--quiet"]
            .map(String::from)
            .into();
        a.push("--description=harkroom box".into());
        a.push(format!("--slice={SLICE}"));
        for p in [
            format!("MemoryMax={}", self.memory),
            "MemorySwapMax=0".into(),
            format!("TasksMax={}", self.tasks),
        ] {
            a.extend(["-p".into(), p]);
        }
        a.push("--".into());
        a
    }

    /// 상자 전체의 상한을 건다. 재부팅하면 사라지므로 도우미가 뜰 때마다 건다.
    pub fn set_all(&self) -> bool {
        let Some(mut c) = user_systemd("systemctl") else {
            return false;
        };
        c.args(["--user", "set-property", "--runtime", SLICE])
            .arg(format!("MemoryMax={}", self.all))
            .arg("MemorySwapMax=0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// `pid` 에 상한이 실제로 걸렸는지 커널에서 읽는다. 하나라도 다르면 `None`.
    pub fn check(&self, pid: u32) -> Option<Meter> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        let path = text.lines().find_map(|l| l.strip_prefix("0::/"))?;
        let scope = Path::new(CGROUPS).join(path);
        let slice = scope.parent()?;
        let is = |dir: &Path, name: &str, want: u64| {
            std::fs::read_to_string(dir.join(name)).is_ok_and(|v| v.trim() == want.to_string())
        };
        let ok = slice.file_name()? == SLICE
            && is(&scope, "memory.max", self.memory)
            && is(&scope, "memory.swap.max", 0)
            && is(&scope, "pids.max", self.tasks)
            && is(slice, "memory.max", self.all);
        if !ok {
            return None;
        }
        Some(Meter {
            memory: File::open(scope.join("memory.events")).ok()?,
            tasks: File::open(scope.join("pids.events")).ok()?,
        })
    }
}

/// 상한 때문에 끝난 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Memory,
    Tasks,
    /// 이 상자는 상한 안이었지만 상자 전체나 기기의 메모리가 모자랐다.
    Machine,
    /// 밖으로 보낼 수 있는 양을 넘었다.
    Sent,
}

/// 도는 상자 하나의 사건 수.
pub struct Meter {
    memory: File,
    tasks: File,
}

impl Meter {
    pub fn over(&self) -> Option<Over> {
        let memory = read_start(&self.memory);
        if count(&memory, "oom_kill") > 0 {
            return Some(if count(&memory, "oom") > 0 {
                Over::Memory
            } else {
                Over::Machine
            });
        }
        (count(&read_start(&self.tasks), "max") > 0).then_some(Over::Tasks)
    }
}

/// 열어 둔 파일을 처음부터 읽는다. 읽을 때마다 지금 값이 온다.
fn read_start(f: &File) -> String {
    let mut buf = [0u8; 512];
    let n = f.read_at(&mut buf, 0).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn count(text: &str, key: &str) -> u64 {
    text.lines()
        .filter_map(|l| l.split_once(' '))
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0)
}

/// 관리자(root)만 바꿀 수 있는 프로그램. `PATH` 는 보지 않는다 — 턴이 바꿀 수 있는 값이다.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/usr/local/bin", "/bin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| {
                m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0
            })
        })
}

/// 사용자 systemd 와 말하는 명령. 주소는 환경 변수를 믿지 않고 정해진 자리를 쓴다.
pub fn user_systemd(tool: &str) -> Option<Command> {
    let mut c = Command::new(find_tool(tool)?);
    // SAFETY: 실패가 없는 부름이다.
    let uid = unsafe { libc::getuid() };
    c.env_clear()
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
        .current_dir("/");
    Some(c)
}

fn meminfo(key: &str) -> io::Result<u64> {
    std::fs::read_to_string("/proc/meminfo")?
        .lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|v| v.trim().strip_suffix(" kB")?.parse::<u64>().ok())
        .map(|kb| kb * 1024)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// 새 상자를 띄울 만큼 메모리가 남기를 기다린다. 끝내 모자라거나 `give_up` 이면 `false`.
pub fn wait_for_memory(give_up: impl Fn() -> bool) -> bool {
    let Ok(total) = meminfo("MemTotal:") else {
        return false;
    };
    wait_until(
        need(total),
        || meminfo("MemAvailable:").unwrap_or(0),
        give_up,
        MEMORY_WAIT,
    )
}

/// 상자를 띄우기 전에 남아 있어야 하는 메모리.
fn need(total: u64) -> u64 {
    (total / 10).max(4 * GIB)
}

fn wait_until(
    need: u64,
    left: impl Fn() -> u64,
    give_up: impl Fn() -> bool,
    wait: Duration,
) -> bool {
    let end = Instant::now() + wait;
    loop {
        if left() >= need {
            return true;
        }
        if give_up() || Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn limits_follow_the_size_of_the_machine() {
        for (total, memory, tmp, need_gib) in [
            (8, 2, 0.5, 4),
            (32, 8, 2.0, 4),
            (64, 16, 2.0, 6),
            (256, 16, 2.0, 25),
        ] {
            let l = Limits::of(total * GIB);
            assert_eq!(l.memory, memory * GIB, "{total}");
            assert_eq!(l.tmp() as f64, tmp * GIB as f64, "{total}");
            assert_eq!(l.all % MIB, 0);
            assert!(l.all <= total * GIB / 5 * 4 && l.all > total * GIB / 100 * 79);
            assert_eq!(need(total * GIB) / GIB, need_gib, "{total}");
        }
    }

    #[test]
    fn a_new_box_waits_for_memory_and_then_gives_up() {
        let short = Duration::from_millis(250);
        let n = Cell::new(0);
        let grows = || n.replace(n.get() + 1) * 10;
        assert!(wait_until(20, grows, || false, Duration::from_secs(5)));
        assert!(!wait_until(20, || 19, || false, short));
        let at = Instant::now();
        assert!(!wait_until(20, || 19, || true, Duration::from_secs(5)));
        assert!(at.elapsed() < short);
    }

    #[test]
    fn the_reason_comes_from_the_kernel_counters() {
        let events = |memory: &str, tasks: &str| {
            let file = |t: &str| {
                use std::io::Write;
                let mut f = File::from(super::super::run::sealed(b"").unwrap());
                f.write_all(t.as_bytes()).unwrap();
                f
            };
            Meter {
                memory: file(memory),
                tasks: file(tasks),
            }
            .over()
        };
        assert_eq!(events("max 9\noom 0\noom_kill 0\n", "max 0\n"), None);
        assert_eq!(events("oom 1\noom_kill 1\n", "max 3\n"), Some(Over::Memory));
        assert_eq!(
            events("oom 0\noom_kill 1\n", "max 0\n"),
            Some(Over::Machine)
        );
        assert_eq!(events("oom 0\noom_kill 0\n", "max 1\n"), Some(Over::Tasks));
    }
}
