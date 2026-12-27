use super::*;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[test]
fn exited_unreaped_surfaces_non_eintr_errors() {
    // 내 자식이 아닌 번호(1번)는 ECHILD — 오류로 돌려주어 부른 쪽이 걷기→회수 길로 가게 한다.
    let e = exited_unreaped(1).unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::ECHILD));
}

#[test]
fn exited_unreaped_sees_exit_without_reaping() {
    let mut t = spawn_tree(Command::new("/bin/sh").args(["-c", "exit 3"])).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !t.exited_unreaped().unwrap() {
        assert!(Instant::now() < deadline, "끝남을 못 봤다");
        std::thread::sleep(Duration::from_millis(10));
    }
    // 회수하지 않았으므로 wait 가 종료 코드를 받는다.
    t.kill_tree();
    assert_eq!(t.wait().unwrap().code(), Some(3));
}

#[test]
fn kill_tree_takes_grandchildren_holding_the_pipe() {
    // 손자(sleep)가 stdout 을 쥐고 남아도 그룹째 걷으면 파이프가 닫혀 읽기가 끝난다.
    let mut t = spawn_tree(
        Command::new("/bin/sh")
            .args(["-c", "sleep 30 & sleep 30"])
            .stdout(Stdio::piped()),
    )
    .unwrap();
    let mut out = t.child_mut().stdout.take().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    t.kill_tree();
    let started = Instant::now();
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut out, &mut buf).unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(t.wait().unwrap().code().is_none());
}
