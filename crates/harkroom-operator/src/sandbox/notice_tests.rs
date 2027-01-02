//! 막힌 명령의 글을 진짜 상자와 도우미에서 본다.

use super::client;
use super::tests::{GOOD, Shared, help_with, room};

/// 종료 코드, 표준 출력, 표준 오류. `open` 이 있으면 네트워크를 켠다.
fn run(command: &str, open: Option<&'static str>) -> Option<(i32, String, String)> {
    let r = room()?;
    let h = help_with(&r, command, open);
    let (mut out, mut err) = (Shared::default(), Shared::default());
    let code = client::run(GOOD, &h.socket, &mut out, &mut err);
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
    Some((code, out.text(), err.text()))
}

#[test]
fn a_command_that_hides_its_refused_connection_still_says_so() {
    let c = "curl -sf http://no.invalid/ 2>/dev/null | wc -c";
    let Some((code, out, err)) = run(c, Some("yes.invalid")) else {
        return;
    };
    assert_eq!((code, out.trim()), (0, "0"));
    assert!(err.contains("no.invalid:80: "), "{err}");
    assert!(err.contains("(not_opened)"), "{err}");
}

#[test]
fn what_the_box_hides_or_closes_is_explained() {
    for (c, why) in [
        ("cat /data/x", "outside_workspace"),
        ("cat ~/.npmrc", "outside_workspace"),
        ("echo x > CLAUDE.md", "read_only"),
        ("touch /usr/x", "read_only"),
        (
            "/usr/bin/python3 -c 'import socket; socket.socket(socket.AF_UNIX)'",
            "not_permitted",
        ),
        ("curl -sS http://a.example.com/", "no_network"),
    ] {
        let Some((code, _, err)) = run(c, None) else {
            return;
        };
        assert_ne!(code, 0, "{c}");
        assert!(err.contains(&format!("({why})")), "{c}: {err}");
    }
}

#[test]
fn a_command_that_is_not_blocked_gets_nothing_added() {
    for c in [
        "true",
        "cat missing",
        "exit 4",
        "cat /data/x || true",
        "(: </dev/tcp/127.0.0.1/3128); false",
    ] {
        let Some((_, _, err)) = run(c, Some("yes.invalid")) else {
            return;
        };
        assert!(!err.contains("harkroom:"), "{c}: {err}");
    }
}

#[test]
fn the_runner_hears_of_the_second_command_blocked_for_the_same_reason() {
    let Some(r) = room() else { return };
    let h = help_with(&r, "echo x > CLAUDE.md", None);
    let heard = |want: &[&str]| {
        // 도우미는 셸에 끝을 알리기 전에 러너에 적는다. 받는 스레드가 읽을 틈만 준다.
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(*h.blocked.lock().unwrap(), want);
    };
    for want in [&[][..], &["read_only"], &["read_only"]] {
        let (mut out, mut err) = (Shared::default(), Shared::default());
        assert_ne!(client::run(GOOD, &h.socket, &mut out, &mut err), 0);
        assert!(err.text().contains("(read_only)"), "{}", err.text());
        heard(want);
    }
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
}

#[test]
fn names_are_moved_before_the_shell_is_told() {
    use std::io::{BufRead, Write};
    let Some(r) = room() else { return };
    let h = help_with(&r, "echo x > agents.md; echo x > CLAUDE.md", None);
    let mut s = std::os::unix::net::UnixStream::connect(&h.socket).unwrap();
    writeln!(s, "{}", serde_json::json!({ "ticket": GOOD })).unwrap();
    // 마지막 `err` 가 안내다. 그 앞의 `err` 는 명령이 도는 동안 온다.
    let mut there = Vec::new();
    for line in std::io::BufReader::new(&s).lines() {
        if line.unwrap().contains("\"err\"") {
            there.push(r.ws.join("agents.md").exists());
        }
    }
    assert!(there.len() >= 2, "{there:?}");
    assert_eq!(there.last(), Some(&false));
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
}
