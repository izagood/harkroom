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
