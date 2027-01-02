use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use super::procs::{Mark, memory};
use super::profile_tests::{Room, room};

const WAIT: Duration = Duration::from_secs(5);

/// 자식을 낳고 끝나기를 되풀이하는 것 넷. 낳을 때마다 한 글자를 적는다. 시험이 실패해도 곧 스스로 끝난다.
const HOP: &str = "perl -e '$|=1; open F, \">>\", \"$ENV{TMPDIR}/n\"; fork; fork; print \"go\"; close STDOUT; close STDERR; $t = time; while (time - $t < 20) { fork and exit; syswrite F, \"x\" }'";

/// 상자에서 `script` 를 새 세션으로 돌리고, `go` 를 적을 때까지 기다린다.
fn start(r: &Room, script: &str) -> Child {
    let mut c = r.boxed(false, script);
    // SAFETY: async-signal-safe 한 부름 하나다.
    unsafe {
        c.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let mut child = c.stdout(Stdio::piped()).spawn().unwrap();
    let mut b = [0u8; 2];
    child.stdout.as_mut().unwrap().read_exact(&mut b).unwrap();
    assert_eq!(&b, b"go");
    child
}

#[test]
fn only_the_processes_of_this_box_are_found_and_ended() {
    let (a, b) = (room(), room());
    // 부모를 끊고 새 세션으로 떨어져 나간 것이 남는다.
    let detach = "perl -MPOSIX -e 'fork and exit; setsid; fork and exit; $|=1; print \"go\"; close STDOUT; sleep 60'";
    let (mut one, mut two) = (start(&a, detach), start(&b, detach));
    let _ = (one.wait(), two.wait());
    assert_eq!(
        (
            a.mark.members().unwrap().len(),
            b.mark.members().unwrap().len()
        ),
        (1, 1)
    );
    assert_ne!(a.mark.members().unwrap(), b.mark.members().unwrap());
    assert!(!a.mark.has(std::process::id() as i32) && !a.mark.has(1));
    assert!(a.mark.end(WAIT));
    assert_eq!(
        (
            a.mark.members().unwrap().len(),
            b.mark.members().unwrap().len()
        ),
        (0, 1)
    );
    assert!(b.mark.end(WAIT));
    assert!(b.mark.members().unwrap().is_empty());
}

/// 늘어나는 것을 끝내고, 정말 멈췄는지 적은 글자로 본다.
fn end_hopping(r: &Room) {
    let size = || std::fs::metadata(r.scratch.join("tmp/n")).unwrap().len();
    let (before, end) = (size(), Instant::now() + WAIT);
    while size() < before + 100 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(r.mark.end(WAIT));
    let after = size();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(size(), after);
    assert!(r.mark.members().unwrap().is_empty());
}

#[test]
fn processes_that_keep_multiplying_are_ended() {
    let r = room();
    let _ = start(&r, HOP).wait();
    end_hopping(&r);
}

#[test]
fn a_box_is_ended_while_other_boxes_keep_multiplying() {
    let rooms: Vec<Room> = (0..4).map(|_| room()).collect();
    for r in &rooms {
        let _ = start(r, HOP).wait();
    }
    for r in &rooms {
        end_hopping(r);
    }
}

#[test]
fn memory_is_counted_over_the_whole_box() {
    let r = room();
    let big = "perl -e '$|=1; $p = fork; $x = \"x\" x (64 << 20); print \"go\" if !$p; sleep 60'";
    let mut c = start(&r, big);
    let end = Instant::now() + WAIT;
    while memory(&r.mark.members().unwrap()) < 128 << 20 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let all = memory(&r.mark.members().unwrap());
    assert!((128 << 20..512 << 20).contains(&all), "{all}");
    assert!(r.mark.end(WAIT));
    let _ = c.wait();
}

#[test]
fn a_lost_mark_is_an_error_and_not_an_empty_box() {
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let m = Mark::new(&dir).unwrap();
    assert!(m.members().unwrap().is_empty() && m.end(WAIT));
    std::fs::remove_file(m.path()).unwrap();
    assert!(m.members().is_err() && !m.end(WAIT));
}
