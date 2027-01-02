use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::limits::{Limits, Over};
use super::procs::{Mark, my_pids};
use super::run::{BoxError, Plan, Running, start};
use super::seat::{Seat, clean_leftovers};

struct Home {
    root: PathBuf,
    plan: Plan,
    ws: PathBuf,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 상자의 폴더를 이 시험만의 자리에 두는 계획.
fn home() -> Home {
    let mut raw = [0u8; 4];
    harkroom_os::rand::fill(&mut raw).unwrap();
    let no = u32::from_ne_bytes(raw);
    let root = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("r{no:08x}"));
    let ws = root.join("home/ws");
    std::fs::create_dir_all(&ws).unwrap();
    let env = [("GIT_AUTHOR_NAME", "box"), ("GIT_COMMITTER_NAME", "box")];
    let env = env.map(|(k, v)| (k.to_string(), v.to_string()));
    let mut plan = Plan::new(&ws, &root.join("home"), false, &[], &env).unwrap();
    plan.under = root.join("boxes");
    std::fs::create_dir(&plan.under).unwrap();
    Home { root, plan, ws }
}

impl Home {
    fn start(&self, command: &str) -> Running {
        start(&self.plan, &self.ws, command).unwrap()
    }

    fn run(&self, command: &str) -> (Result<i32, BoxError>, String) {
        let mut r = self.start(command);
        let (mut out, mut err) = (String::new(), String::new());
        let (o, e) = (r.child.stdout.take(), r.child.stderr.take());
        std::thread::scope(|s| {
            s.spawn(|| o.unwrap().read_to_string(&mut out).unwrap());
            s.spawn(|| e.unwrap().read_to_string(&mut err).unwrap());
        });
        (r.wait(), out + &err)
    }

    fn boxes(&self) -> usize {
        std::fs::read_dir(&self.plan.under).unwrap().count()
    }
}

#[test]
fn a_command_runs_and_leaves_nothing() {
    let h = home();
    let (code, text) =
        h.run("cat; echo \"$USER\"; echo bad >&2; echo x > \"$TMPDIR/a\"; pwd; exit 3");
    assert_eq!(code.unwrap(), 3);
    assert_eq!(text, format!("box\n{}\nbad\n", h.ws.display()));
    assert_eq!(h.run("kill -TERM $$").0.unwrap(), 128 + 15);
    // 지우기 어렵게 만들어 둔 것도 지운다.
    let (code, text) = h.run(
        "cd; mkdir -p d/e; echo x > d/e/f; chflags uchg d/e/f; chmod 0 d/e; chflags uchg d/e d",
    );
    assert_eq!(code.unwrap(), 0, "{text}");
    assert_eq!(h.boxes(), 0);
}

#[test]
fn what_a_command_leaves_running_is_ended_with_it() {
    let h = home();
    let begun = Instant::now();
    // 출력을 쥔 채 떨어져 나간 것이 남는다.
    let (code, text) = h.run("perl -MPOSIX -e 'fork and exit; setsid; sleep 60' & wait; echo done");
    assert_eq!((code.unwrap(), text.as_str()), (0, "done\n"));
    assert!(begun.elapsed() < Duration::from_secs(20));
    assert_eq!(h.boxes(), 0);
}

#[test]
fn a_box_is_ended_from_outside() {
    let h = home();
    let r = h.start("sleep 60");
    r.kill();
    assert_eq!(r.wait().unwrap(), 128 + libc::SIGKILL);
    drop(h.start("sleep 60"));
    assert_eq!(h.boxes(), 0);
}

#[test]
fn too_much_memory_or_too_many_processes_end_the_box() {
    let mut h = home();
    h.plan.limits = Limits {
        memory: 512 << 20,
        procs: 20,
    };
    let (code, _) = h.run("perl -e 'for (1..3) { fork } $x = \"x\" x (64 << 20); sleep 60'");
    assert!(
        matches!(code, Err(BoxError::Over(Over::Memory))),
        "{code:?}"
    );
    let (code, _) = h.run("for i in $(seq 30); do sleep 60 & done; wait");
    assert!(matches!(code, Err(BoxError::Over(Over::Tasks))), "{code:?}");
    assert_eq!(h.run("perl -e '$x = \"x\" x (64 << 20)'").0.unwrap(), 0);
    assert_eq!(h.boxes(), 0);
}

#[test]
fn the_kernel_stops_a_burst_of_processes() {
    let h = home();
    let want = h.plan.limits.user_procs().unwrap();
    let (code, text) = h.run("ulimit -Hu; ulimit -c; ulimit -u unlimited || echo kept");
    assert_eq!(code.unwrap(), 0);
    let mut lines = text.lines();
    let got: u64 = lines.next().unwrap().parse().unwrap();
    assert!(got.abs_diff(want) < 200 && got > my_pids().unwrap().len() as u64 / 2);
    assert_eq!(lines.next(), Some("0"));
    assert!(text.contains("kept"), "{text}");
}

#[test]
fn a_box_whose_starter_died_is_found_and_ended() {
    let h = home();
    let live = Seat::new(&h.plan.under).unwrap();
    let r = h.start("sleep 60");
    assert!(clean_leftovers(&h.plan.under).unwrap());
    // 주인이 살아 있는 둘은 그대로다.
    assert_eq!(h.boxes(), 2);
    let dir = std::fs::read_dir(&h.plan.under)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| !live.scratch.starts_with(p))
        .unwrap();
    let pid = r.child.id() as i32;
    let mark = Mark::find(&dir).unwrap().unwrap();
    assert!(mark.has(pid));
    std::mem::forget(mark);
    // 잠금을 새 파일로 바꾸면 주인이 죽은 것과 같다.
    std::fs::remove_file(dir.join("lock")).unwrap();
    std::fs::write(dir.join("lock"), "").unwrap();
    assert!(clean_leftovers(&h.plan.under).unwrap());
    assert!(!dir.exists() && live.scratch.exists());
    // 지켜보던 쪽은 표식이 사라진 것을 보거나, 그보다 먼저 강제로 끝난 것을 본다.
    let code = r.wait();
    assert!(
        !matches!(code, Ok(n) if n != 128 + libc::SIGKILL),
        "{code:?}"
    );
}

#[test]
fn the_folder_and_the_environment_are_checked() {
    let h = home();
    for cwd in [&h.root, &h.ws.join("none"), &h.ws.join("..")] {
        assert!(matches!(start(&h.plan, cwd, "true"), Err(BoxError::Cwd)));
    }
    let env = [("DYLD_INSERT_LIBRARIES".to_string(), "x".to_string())];
    let home_dir = h.root.join("home");
    assert!(matches!(
        Plan::new(&h.ws, &home_dir, false, &[], &env),
        Err(BoxError::Env(_))
    ));
    assert!(Plan::new(&home_dir, &home_dir, false, &[], &[]).is_err());
}

#[test]
fn the_tools_of_this_machine_work() {
    let h = home();
    for c in [
        "printf 'int main(){return 7;}' > a.c && cc a.c -o a && { ./a; [ $? = 7 ]; }",
        "git --version && python3 -c 'from multiprocessing import Pool\nif __name__ == \"__main__\": print(Pool(2).map(abs, [-1]))'",
    ] {
        let (code, text) = h.run(c);
        assert_eq!(code.unwrap(), 0, "{text}");
    }
}

#[test]
fn ending_one_box_does_not_touch_a_box_that_is_starting() {
    let h = home();
    let other = Seat::new(&h.plan.under).unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    other.mark().end(Duration::from_secs(5));
                }
            });
        }
        let codes: Vec<_> = (0..40)
            .map(|_| start(&h.plan, &h.ws, "true").and_then(Running::wait))
            .collect();
        done.store(true, Ordering::Relaxed);
        assert!(codes.iter().all(|c| matches!(c, Ok(0))), "{codes:?}");
    });
}

#[test]
fn cleaning_leaves_a_box_that_is_being_made() {
    let h = home();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let _ = clean_leftovers(&h.plan.under);
                }
            });
        }
        let made: Vec<_> = (0..300).map(|_| Seat::new(&h.plan.under)).collect();
        done.store(true, Ordering::Relaxed);
        assert!(made.iter().flatten().all(|s| s.scratch.exists()));
        assert!(made.iter().all(Result::is_ok));
    });
}
