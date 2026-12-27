use super::*;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

fn t(rows: &[(i32, i32, u64)]) -> ProcTable {
    ProcTable(
        rows.iter()
            .map(|(p, pp, s)| {
                (
                    *p,
                    ProcRow {
                        ppid: *pp,
                        start: *s,
                    },
                )
            })
            .collect(),
    )
}

fn pids(d: &Descendants) -> Vec<i32> {
    let mut v: Vec<i32> = d.seen.keys().copied().collect();
    v.sort_unstable();
    v
}

/// `sh` 가 `sleep` 을 **다른 그룹**에서 돌리고 그 번호를 적는다(하네스가 명령을 돌리는 꼴). `trap` 이면 SIGTERM 을 무시한다.
fn harness_like(trap: bool) -> (Child, i32) {
    let inner = if trap {
        "trap '' TERM; echo $$; while :; do sleep 1; done"
    } else {
        "echo $$; exec sleep 60"
    };
    // 리눅스의 `sh`(dash)는 터미널이 없으면 `set -m` 을 끈다 — 명령이 같은 그룹에 남아 이 시험의 꼴이 안 된다.
    let mut c = Command::new("/bin/bash")
        .args([
            "-c",
            &format!(
                "set -m; /bin/sh -c \"{}\" & wait",
                inner.replace('$', "\\$")
            ),
        ])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(c.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    (c, line.trim().parse().unwrap())
}

#[test]
fn follows_only_the_roots_children() {
    let table = t(&[
        (10, 1, 5),
        (11, 10, 6),
        (12, 11, 7),
        (20, 1, 5),
        (21, 20, 6),
    ]);
    let d = Descendants::of(10, &table).unwrap();
    assert_eq!(pids(&d), [11, 12]);
    assert!(Descendants::of(99, &table).is_none());
    assert!(Descendants::of(1, &table).is_none());
}

/// 뿌리·중간 부모가 끝나 부모가 1 로 바뀌어도 적어 둔 것과 그 아래를 따라간다.
#[test]
fn keeps_orphans_and_their_new_children() {
    let mut d = Descendants::of(10, &t(&[(10, 1, 5), (11, 10, 6), (12, 11, 7)])).unwrap();
    d.refresh(&t(&[(12, 1, 7), (13, 12, 9), (30, 1, 9)]));
    assert_eq!(pids(&d), [12, 13]);
}

/// 번호가 같아도 시작 시각이 다르면 뺀다 — 뿌리 번호가 다시 쓰여도 그 아래를 따라가지 않는다.
#[test]
fn reused_numbers_are_dropped() {
    let mut d = Descendants::of(10, &t(&[(10, 1, 5), (11, 10, 6)])).unwrap();
    d.refresh(&t(&[(10, 1, 50), (11, 1, 60), (12, 10, 70), (13, 11, 70)]));
    assert!(d.is_empty(), "{d:?}");
}

/// 부모보다 먼저 태어난 자식은 번호가 다시 쓰인 흔적이다.
#[test]
fn child_older_than_parent_is_not_followed() {
    let d = Descendants::of(10, &t(&[(10, 1, 5), (11, 10, 4)])).unwrap();
    assert!(d.is_empty());
}

/// 뿌리가 살아 있는 동안 떨어져 나간 것은 `refresh` 가 잊는다.
#[test]
fn refresh_forgets_detached_while_root_lives() {
    let mut d = Descendants::of(10, &t(&[(10, 1, 5), (11, 10, 6)])).unwrap();
    d.refresh(&t(&[(10, 1, 5), (11, 1, 6)]));
    assert!(d.is_empty());
}

#[test]
fn stat_row_skips_zombies() {
    let tail = "0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 777 0";
    assert_eq!(
        parse_stat_row(&format!("42 (a ) b) S 7 {tail}")),
        Some(ProcRow {
            ppid: 7,
            start: 777
        })
    );
    assert_eq!(parse_stat_row(&format!("42 (x) Z 7 {tail}")), None);
}

/// 시작 시각이 다르면 살아 있는 프로세스에도 보내지 않는다.
#[test]
fn different_start_is_never_signalled() {
    let mut c = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let pid = c.id() as i32;
    let start = proc_row(pid).unwrap().start;
    assert!(!signal_same(pid, start + 1, libc::SIGKILL));
    let mut d = Descendants {
        root: (i32::MAX, 1),
        seen: HashMap::from([(pid, start + 1)]),
    };
    assert_eq!(d.sweep(Duration::from_millis(50)), Swept::default());
    std::thread::sleep(Duration::from_millis(100));
    assert!(c.try_wait().unwrap().is_none(), "살아 있어야 한다");
    c.kill().unwrap();
    c.wait().unwrap();
}

/// 그룹째 SIGKILL 해도 남는 명령을 걷고, 같은 때 도는 남의 프로세스는 둔다.
#[test]
fn sweeps_what_killpg_misses() {
    for trap in [false, true] {
        let mut other = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let (mut h, cmd) = harness_like(trap);
        let pid = h.id() as i32;
        let mut d = Descendants::of(pid, &ProcTable::read()).unwrap();
        // SAFETY: 방금 띄운 내 자식의 그룹이다.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
        h.wait().unwrap();
        assert!(proc_row(cmd).is_some(), "killpg 만으로는 남는다");
        let s = d.sweep(Duration::from_millis(300));
        assert!(proc_row(cmd).is_none(), "남은 명령이 꺼진다: {s:?}");
        assert_eq!(s.left, 0);
        assert_eq!(s.forced > 0, trap, "{s:?}");
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
