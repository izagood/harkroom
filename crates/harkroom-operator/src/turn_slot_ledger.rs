//! 기기 공용 턴 장부(S3) — 한 기기에 오퍼레이터가 여럿(커뮤니티마다 하나)일 때 동시 턴 상한을 **기기 합계**로 센다.
//!
//! 오퍼레이터마다 자기 턴만 세면, 둘이 각자 같은 가용 메모리를 보고 각자 천장까지 받는다(합치면 기기가 감당할 수를 넘는다).
//! 그래서 같은 사용자의 오퍼레이터들이 같이 보는 자리(`~/.harkroom-agent/turn-slots.json`)에 장부 한 장을 둔다.
//!
//! - 줄 = 오퍼레이터 pid · 쥔 칸 수 · 그 오퍼레이터가 마지막으로 잰 상한과 측정값.
//! - 고칠 때는 [`crate::file_lock`] 로 잠근다(`turn-slots.json.lock`). 잠금 안에서 죽은 pid 의 줄을 치운다.
//! - 쓰기는 옆 파일에 쓰고 rename 한다 — 읽는 쪽이 반쯤 쓴 파일을 보지 않는다.
//! - 잠금을 못 잡거나 파일을 못 읽고 쓰면 부르는 쪽([`crate::turn_slots`])이 자기 턴만 세는 옛 판정으로 돌아간다 —
//!   장부가 턴을 막는 원인이 되지 않게.
//! - `HARKROOM_TURN_SLOTS_SHARED=0`(또는 `off`·`false`)이면 장부를 쓰지 않는다(옛 동작).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::device_capacity::Capacity;
use crate::file_lock::{FileLockOptions, process_alive, with_file_lock};

pub const LEDGER_FILE: &str = "turn-slots.json";
pub const SHARED_ENV: &str = "HARKROOM_TURN_SLOTS_SHARED";
/// 한 줄이 쥘 수 있는 칸 수의 상한 — 넘는 줄은 잘못된 줄로 보고 버린다(합계가 넘치지 않게).
pub const MAX_ROW_HELD: usize = 1024;

/// 끄는 낱말이면 false. 없음·빈 값·그 밖은 켜짐(기본).
pub fn shared_enabled(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "off" | "false" | "no")
    )
}

/// 장부 한 줄 — 오퍼레이터 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub pid: u32,
    /// 지금 쥔 칸 수.
    pub held: usize,
    /// 줄을 고친 시각(ms).
    pub at: u64,
    /// 마지막으로 잰 시각(ms)과 그때 기기 합계로 정한 상한. 잰 적 없으면 `None`.
    pub probed_at: Option<u64>,
    pub limit: Option<u32>,
    /// 그때 잰 값(바이트) — 판정에는 쓰지 않는다. 사람이 장부를 열어 볼 때와 기다리는 이유를 말할 때의 근거다.
    pub cap: Capacity,
}

impl Row {
    fn to_json(&self) -> Value {
        json!({
            "pid": self.pid,
            "held": self.held,
            "at": self.at,
            "probedAt": self.probed_at,
            "limit": self.limit,
            "memTotal": self.cap.mem_total,
            "memAvailable": self.cap.mem_available,
            "diskFree": self.cap.disk_free,
        })
    }

    fn from_json(v: &Value) -> Option<Row> {
        let u = |k: &str| v.get(k).and_then(Value::as_u64);
        let pid = u32::try_from(u("pid")?)
            .ok()
            .filter(|p| *p > 0 && *p <= i32::MAX as u32)?;
        Some(Row {
            pid,
            held: usize::try_from(u("held")?)
                .ok()
                .filter(|h| *h <= MAX_ROW_HELD)?,
            at: u("at").unwrap_or(0),
            probed_at: u("probedAt"),
            limit: u("limit").and_then(|l| u32::try_from(l).ok()),
            cap: Capacity {
                mem_total: u("memTotal"),
                mem_available: u("memAvailable"),
                disk_free: u("diskFree"),
            },
        })
    }
}

/// 장부 자리와 이 프로세스의 pid. 시험은 pid·생존 판정을 바꿔 끼운다.
pub struct Ledger {
    pub path: PathBuf,
    pub pid: u32,
    pub alive: fn(u32) -> bool,
    pub lock: FileLockOptions,
}

fn alive_pid(pid: u32) -> bool {
    process_alive(pid as i32)
}

/// 판정이 턴 하나를 띄우는 길 위에 있으므로 오래 기다리지 않는다 — 못 잡으면 옛 판정으로 간다.
pub fn lock_options() -> FileLockOptions {
    FileLockOptions {
        timeout: Duration::from_millis(500),
        retry: Duration::from_millis(10),
        ..FileLockOptions::default()
    }
}

fn read_rows(path: &Path) -> Vec<Row> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    v.get("rows")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Row::from_json).collect())
        .unwrap_or_default()
}

fn write_rows(path: &Path, rows: &[Row]) -> io::Result<()> {
    let body =
        json!({"v": 1, "rows": rows.iter().map(Row::to_json).collect::<Vec<_>>()}).to_string();
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    {
        let mut f = harkroom_os::privfs::open_truncate_private(&tmp)?;
        f.write_all(body.as_bytes())?;
    }
    fs::rename(&tmp, path)
}

/// 잠금 안에서 본 남의 줄(살아 있는 것만).
pub struct Others {
    pub rows: Vec<Row>,
}

impl Others {
    pub fn held(&self) -> usize {
        self.rows
            .iter()
            .fold(0usize, |a, r| a.saturating_add(r.held))
    }

    /// 남이 가장 최근에 잰 상한 — `(잰 시각, 상한, 잰 값)`. `now` 보다 뒤 시각(미래)의 줄은 믿지 않는다.
    pub fn newest_probe(&self, now: u64) -> Option<(u64, u32, Capacity)> {
        self.rows
            .iter()
            .filter_map(|r| Some((r.probed_at?, r.limit?, r.cap)))
            .filter(|(at, ..)| *at <= now)
            .max_by_key(|(at, ..)| *at)
    }
}

impl Ledger {
    pub fn new(path: PathBuf) -> Self {
        Ledger {
            path,
            pid: std::process::id(),
            alive: alive_pid,
            lock: lock_options(),
        }
    }

    /// 살아 있는 다른 오퍼레이터의 줄 — 읽기만 한다(잠그지 않는다. 쓰기가 rename 이라 반쯤 쓴 파일은 보이지 않는다).
    pub fn others(&self) -> Vec<Row> {
        read_rows(&self.path)
            .into_iter()
            .filter(|r| r.pid != self.pid && (self.alive)(r.pid))
            .collect()
    }

    /// 잠그고 → 죽은 pid 줄을 치우고 → 남의 줄을 `f` 에 보인다. `f` 가 돌려준 내 줄을 써 넣는다(`None` 이면 내 줄을 지운다).
    /// 잠금·읽기·쓰기 어느 하나라도 실패하면 `Err` — 부르는 쪽이 옛 판정으로 간다.
    pub fn update<T>(&self, f: impl FnOnce(&Others) -> (Option<Row>, T)) -> io::Result<T> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut lock = self.path.as_os_str().to_owned();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        with_file_lock(&lock, &self.lock, || {
            let rows: Vec<Row> = read_rows(&self.path)
                .into_iter()
                .filter(|r| r.pid != self.pid && (self.alive)(r.pid))
                .collect();
            let others = Others { rows };
            let (mine, out) = f(&others);
            let mut rows = others.rows;
            if let Some(mut mine) = mine {
                mine.pid = self.pid;
                rows.push(mine);
            }
            rows.sort_by_key(|r| r.pid);
            write_rows(&self.path, &rows).map(|()| out)
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hk-ledger-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn row(pid: u32, held: usize) -> Row {
        Row {
            pid,
            held,
            at: 1,
            probed_at: None,
            limit: None,
            cap: Capacity::default(),
        }
    }

    #[test]
    fn switch_is_on_unless_turned_off() {
        for v in [None, Some(""), Some("1"), Some("on"), Some("yes")] {
            assert!(shared_enabled(v), "{v:?}");
        }
        for v in ["0", "off", "OFF", " false ", "no"] {
            assert!(!shared_enabled(Some(v)), "{v}");
        }
    }

    #[test]
    fn rows_round_trip_and_dead_pids_are_dropped() {
        let d = dir("rt");
        let path = d.join(LEDGER_FILE);
        let a = Ledger {
            path: path.clone(),
            pid: 100,
            alive: |p| p != 300,
            lock: lock_options(),
        };
        // 죽은 300 의 줄이 남아 있다 — 치운다.
        write_rows(&path, &[row(200, 3), row(300, 9)]).unwrap();
        let seen = a
            .update(|o| {
                let mut mine = row(0, 2);
                mine.probed_at = Some(5);
                mine.limit = Some(7);
                mine.cap.mem_available = Some(42);
                (Some(mine), o.held())
            })
            .unwrap();
        assert_eq!(seen, 3);
        let rows = read_rows(&path);
        assert_eq!(
            rows.iter().map(|r| (r.pid, r.held)).collect::<Vec<_>>(),
            [(100, 2), (200, 3)]
        );
        assert_eq!(rows[0].limit, Some(7));
        assert_eq!(rows[0].cap.mem_available, Some(42));
        // 읽기만 하는 길도 내 줄과 죽은 줄을 뺀다.
        assert_eq!(a.others(), [row(200, 3)]);
        // 내 줄을 지우면 남의 줄만 남는다.
        a.update(|_| (None, ())).unwrap();
        assert_eq!(read_rows(&path), [row(200, 3)]);
        assert!(!d.join(format!("{LEDGER_FILE}.lock")).exists());
    }

    #[test]
    fn oversized_held_rows_are_dropped_and_sum_saturates() {
        let ok = json!({"pid": 7, "held": MAX_ROW_HELD});
        let big = json!({"pid": 8, "held": MAX_ROW_HELD + 1});
        let huge = json!({"pid": 9, "held": u64::MAX});
        assert_eq!(Row::from_json(&ok).map(|r| r.held), Some(MAX_ROW_HELD));
        assert!(Row::from_json(&big).is_none());
        assert!(Row::from_json(&huge).is_none());
        let o = Others {
            rows: vec![row(1, usize::MAX), row(2, 5)],
        };
        assert_eq!(o.held(), usize::MAX);
    }

    #[test]
    fn newest_probe_wins_and_broken_file_reads_empty() {
        let mut r1 = row(1, 0);
        r1.probed_at = Some(10);
        r1.limit = Some(4);
        let mut r2 = row(2, 0);
        r2.probed_at = Some(20);
        r2.limit = Some(6);
        let mut r3 = row(3, 0);
        r3.probed_at = Some(u64::MAX);
        r3.limit = Some(u32::MAX);
        let o = Others {
            rows: vec![r1, r2, r3],
        };
        // 미래 시각의 줄은 믿지 않는다.
        assert_eq!(o.newest_probe(20), Some((20, 6, Capacity::default())));
        assert_eq!(o.newest_probe(15), Some((10, 4, Capacity::default())));
        let d = dir("broken");
        let path = d.join(LEDGER_FILE);
        fs::write(&path, "{not json").unwrap();
        assert!(read_rows(&path).is_empty());
    }

    #[test]
    fn held_lock_is_an_error_not_a_wait() {
        let d = dir("held");
        let path = d.join(LEDGER_FILE);
        // 살아 있는 나의 잠금이 서 있다 — 시한 안에 못 잡는다.
        fs::write(
            d.join(format!("{LEDGER_FILE}.lock")),
            format!(
                "{} {} x\n",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis()
            ),
        )
        .unwrap();
        let l = Ledger {
            path,
            pid: 1,
            alive: |_| true,
            lock: FileLockOptions {
                timeout: Duration::from_millis(50),
                ..lock_options()
            },
        };
        let t = std::time::Instant::now();
        assert!(l.update(|_| (None, ())).is_err());
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
