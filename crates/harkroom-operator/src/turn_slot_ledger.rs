//! 기기 공용 턴 장부(S3) — 한 기기에 오퍼레이터가 여럿(커뮤니티마다 하나)일 때 동시 턴 상한을 **기기 합계**로 센다.
//!
//! 오퍼레이터마다 자기 턴만 세면, 둘이 각자 같은 가용 메모리를 보고 각자 천장까지 받는다(합치면 기기가 감당할 수를 넘는다).
//! 그래서 같은 사용자의 오퍼레이터들이 같이 보는 자리(`~/.harkroom-agent/turn-slots.json`)에 장부 한 장을 둔다.
//!
//! - 줄 = 오퍼레이터 pid · 쥔 칸 수 · 그 오퍼레이터가 마지막으로 잰 값과 거기서 남은 「더 받을 수」.
//! - 누가 턴 하나를 받으면 잠금 안에서 **모든 줄**의 「더 받을 수」를 하나씩 깎는다 — 저마다 잰 여유를 따로 쓰지 않게.
//! - 남의 줄은 **덜 받는 쪽으로만** 쓴다. 파일이 위조돼도 자기가 잰 여유보다 더 받지 않는다.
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

use crate::device_capacity::{Bound, Capacity};
use crate::file_lock::{FileLockOptions, process_alive, with_file_lock};

pub const LEDGER_FILE: &str = "turn-slots.json";
pub const SHARED_ENV: &str = "HARKROOM_TURN_SLOTS_SHARED";
/// 한 줄이 쥘 수 있는 칸 수의 상한 — 넘는 줄은 잘못된 줄로 보고 버린다(합계가 넘치지 않게).
pub const MAX_ROW_HELD: usize = 1024;
/// 한 줄에서 읽는 이유의 수.
const MAX_WHY: usize = 8;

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
    /// 그때 잰 여유에서 남은 「더 받을 수」. 옛 판의 줄에는 없다.
    pub room: Option<u32>,
    /// 그 여유를 누른 것.
    pub why: Vec<Bound>,
    /// 마지막으로 새 턴을 받은 시각(ms).
    pub admitted_at: Option<u64>,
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
            "room": self.room,
            "why": self.why.iter().map(|b| b.word()).collect::<Vec<_>>(),
            "admittedAt": self.admitted_at,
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
            room: u("room").and_then(|l| u32::try_from(l).ok()),
            why: v
                .get("why")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(MAX_WHY)
                .filter_map(Value::as_str)
                .map(Bound::from_word)
                .collect(),
            admitted_at: u("admittedAt"),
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

/// 잠금 안에서 본 남의 줄(살아 있는 것만)과 파일에 있던 내 줄.
#[derive(Default)]
pub struct Others {
    pub rows: Vec<Row>,
    pub mine: Option<Row>,
}

impl Others {
    pub fn held(&self) -> usize {
        self.rows
            .iter()
            .fold(0usize, |a, r| a.saturating_add(r.held))
    }

    /// 남이 `within` ms 안에 잰 「더 받을 수」 가운데 가장 작은 것과 그 이유. `now` 보다 뒤 시각(미래)의 줄은 믿지 않는다.
    /// `room` 을 모르는 옛 판의 줄은 상한에서 기기 합계 `total` 을 뺀다.
    pub fn lowest_room(&self, now: u64, within: u64, total: usize) -> Option<(u32, &[Bound])> {
        let total = u32::try_from(total).unwrap_or(u32::MAX);
        self.rows
            .iter()
            .filter(|r| r.probed_at.is_some_and(|at| at <= now && now - at < within))
            .filter_map(|r| {
                let room = r.room.or_else(|| Some(r.limit?.saturating_sub(total)))?;
                Some((room, r.why.as_slice()))
            })
            .min_by_key(|(room, _)| *room)
    }

    /// 남이 마지막으로 새 턴을 받은 시각. 미래 시각은 믿지 않는다.
    pub fn last_admitted(&self, now: u64) -> Option<u64> {
        self.rows
            .iter()
            .filter_map(|r| r.admitted_at)
            .filter(|at| *at <= now)
            .max()
    }

    /// 턴 하나를 받았다 — 남들이 잰 「더 받을 수」도 하나씩 깎는다.
    pub fn spend_one(&mut self) {
        for r in &mut self.rows {
            r.room = r.room.map(|n| n.saturating_sub(1));
        }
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
    pub fn update<T>(&self, f: impl FnOnce(&mut Others) -> (Option<Row>, T)) -> io::Result<T> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut lock = self.path.as_os_str().to_owned();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        with_file_lock(&lock, &self.lock, || {
            let (mine, rows): (Vec<Row>, Vec<Row>) = read_rows(&self.path)
                .into_iter()
                .filter(|r| r.pid == self.pid || (self.alive)(r.pid))
                .partition(|r| r.pid == self.pid);
            let mut others = Others {
                rows,
                mine: mine.into_iter().next(),
            };
            let (mine, out) = f(&mut others);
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
            room: None,
            why: Vec::new(),
            admitted_at: None,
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
                mine.room = Some(3);
                mine.why = vec![Bound::Cpu, Bound::Swap];
                mine.admitted_at = Some(4);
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
        assert_eq!((rows[0].limit, rows[0].room), (Some(7), Some(3)));
        assert_eq!(rows[0].why, [Bound::Cpu, Bound::Swap]);
        assert_eq!(rows[0].admitted_at, Some(4));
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
            mine: None,
        };
        assert_eq!(o.held(), usize::MAX);
    }

    #[test]
    fn the_lowest_fresh_room_wins_and_broken_file_reads_empty() {
        let probed = |pid, at, room, limit| Row {
            probed_at: Some(at),
            room,
            limit,
            why: vec![Bound::DiskFree],
            admitted_at: Some(at),
            ..row(pid, 0)
        };
        let mut o = Others {
            rows: vec![
                probed(1, 10, Some(4), Some(9)),
                probed(2, 20, Some(6), Some(9)),
                // 미래 시각의 줄은 믿지 않는다.
                probed(3, u64::MAX, Some(0), Some(0)),
            ],
            mine: None,
        };
        let disk: &[Bound] = &[Bound::DiskFree];
        assert_eq!(o.lowest_room(20, 11, 3), Some((4, disk)));
        // 오래된 줄은 빠진다.
        assert_eq!(o.lowest_room(20, 10, 3), Some((6, disk)));
        assert_eq!(o.lowest_room(40, 10, 3), None);
        assert_eq!(o.last_admitted(20), Some(20));
        assert_eq!(o.last_admitted(15), Some(10));
        // 받으면 남의 여유도 깎인다. 바닥에서 멈춘다.
        o.spend_one();
        assert_eq!(o.lowest_room(20, 11, 3), Some((3, disk)));
        assert_eq!(o.rows[2].room, Some(0));
        // 옛 판의 줄은 상한에서 합계를 뺀다.
        o.rows = vec![probed(4, 20, None, Some(5))];
        assert_eq!(o.lowest_room(20, 10, 3), Some((2, disk)));
        assert_eq!(o.lowest_room(20, 10, 9), Some((0, disk)));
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
