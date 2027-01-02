//! 진짜 실행 파일로 도는 맥의 상자: 도우미(`box-helper`)·셸 쪽(`box-run`)·지킴이(`box-keeper`).
#![cfg(target_os = "macos")]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const OPERATOR: &str = env!("CARGO_BIN_EXE_harkroom-operator");

struct Turn {
    root: PathBuf,
    ws: PathBuf,
    helper: Child,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let _ = self.helper.kill();
        let _ = self.helper.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn helper() -> Child {
    Command::new(OPERATOR)
        .arg("box-helper")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

/// 표 번호가 가리키는 명령을 `jobs` 에서 꺼내 주는 턴. 번호는 자리의 차례다.
fn turn(name: &str, jobs: &[&str]) -> Turn {
    let root = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("t{name}{}", std::process::id()));
    let ws = root.join("home/ws");
    std::fs::create_dir_all(&ws).unwrap();
    let mut helper = helper();
    let mut input = helper.stdin.take().unwrap();
    let setup = json!({
        "workspace": ws, "user": "", "home": root.join("home"), "socket": root.join("s"),
        "readOnly": false, "tools": [], "env": [],
    });
    writeln!(input, "{setup}").unwrap();
    let mut lines = BufReader::new(helper.stdout.take().unwrap()).lines();
    assert_eq!(lines.next().unwrap().unwrap(), r#"{"ready":true}"#);
    let (jobs, cwd): (Vec<String>, _) = (jobs.iter().map(|j| j.to_string()).collect(), ws.clone());
    std::thread::spawn(move || {
        let mut jobs: Vec<Option<String>> = jobs.into_iter().map(Some).collect();
        for line in lines.map_while(Result::ok) {
            let v: Value = serde_json::from_str(&line).unwrap();
            let Some(no) = v["ticket"].as_str() else {
                continue;
            };
            let at = usize::from_str_radix(no, 16).unwrap();
            let job = jobs
                .get_mut(at)
                .and_then(Option::take)
                .map(|c| json!({ "command": c, "cwd": cwd }));
            let _ = writeln!(input, "{}", json!({ "id": v["id"], "job": job }));
        }
    });
    Turn { root, ws, helper }
}

impl Turn {
    fn shell(&self, no: usize) -> Command {
        let mut c = Command::new(OPERATOR);
        c.args(["box-run", &format!("{no:032x}")])
            .env("HARKROOM_BOX_SOCKET", self.root.join("s"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, no: usize) -> (Option<i32>, String, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = self.shell(no).output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        (status.code(), text(stdout), text(stderr))
    }

    /// 상자의 명령이 적어 둔 번호.
    fn pid(&self) -> i32 {
        until(|| {
            std::fs::read_to_string(self.ws.join("pid"))
                .ok()
                .and_then(|t| t.trim().parse().ok())
        })
    }
}

fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: 숫자 인자뿐이고, 0 은 있는지만 묻는다.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// 떨어져 나가 번호를 적고 오래 도는 것.
const STAYS: &str = "perl -MPOSIX -e 'fork and exit; setsid; open F, \">pid\"; print F $$; close F; sleep 600' & sleep 600";

#[test]
fn a_ticket_runs_once_in_the_box() {
    let t = turn(
        "a",
        &["echo hi; echo bad >&2; pwd; exit 3", "nc -z 127.0.0.1 9"],
    );
    let (code, out, err) = t.run(0);
    assert_eq!(
        (code, out, err.as_str()),
        (Some(3), format!("hi\n{}\n", t.ws.display()), "bad\n")
    );
    let (code, out, err) = t.run(0);
    assert_eq!((code, out.as_str()), (Some(126), ""));
    assert!(err.contains("bad_ticket"), "{err}");
}

#[test]
fn a_command_the_box_stopped_is_told_why() {
    let t = turn(
        "h",
        &[
            "git init -q new",
            "exec 3<>/dev/tcp/127.0.0.1/9",
            "echo no >&2; false",
        ],
    );
    for no in [0, 1] {
        let (code, _, err) = t.run(no);
        assert!(
            code != Some(0) && err.contains("샌드박스"),
            "{code:?} {err}"
        );
    }
    assert_eq!(t.run(2), (Some(1), String::new(), "no\n".into()));
}

#[test]
fn leaving_the_shell_or_closing_the_helper_ends_the_box() {
    let mut t = turn("l", &[STAYS, STAYS]);
    let mut shell = t.shell(0).spawn().unwrap();
    let pid = t.pid();
    assert!(alive(pid));
    shell.kill().unwrap();
    shell.wait().unwrap();
    until(|| (!alive(pid)).then_some(()));

    std::fs::remove_file(t.ws.join("pid")).unwrap();
    let mut shell = t.shell(1).spawn().unwrap();
    let pid = t.pid();
    // 러너가 끝내는 차례: 입력을 닫는다. 답하는 스레드가 입력을 쥐고 있어 신호로 대신하지 않고, 도우미를 강제로 끝낸다.
    t.helper.kill().unwrap();
    t.helper.wait().unwrap();
    until(|| (!alive(pid)).then_some(()));
    assert_eq!(shell.wait().unwrap().code(), Some(126));
}

#[test]
fn a_bad_setup_is_refused_with_a_reason() {
    for (setup, why) in [
        (json!({}), "bad_setup"),
        (
            json!({
                "workspace": Path::new("/usr/bin"), "user": "", "home": "/usr", "socket": "/tmp/none/s",
                "readOnly": false, "tools": [], "env": [],
            }),
            "bad_plan",
        ),
    ] {
        let mut h = helper();
        writeln!(h.stdin.take().unwrap(), "{setup}").unwrap();
        let out = h.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(text, format!("{}\n", json!({ "failed": why })));
    }
}

#[test]
fn a_turn_that_wants_the_network_is_refused() {
    let root = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("tn{}", std::process::id()));
    let ws = root.join("home/ws");
    std::fs::create_dir_all(&ws).unwrap();
    let setup = json!({
        "workspace": ws, "user": "", "home": root.join("home"), "socket": root.join("s"),
        "readOnly": false, "tools": [], "env": [], "net": true,
    });
    let mut h = helper();
    writeln!(h.stdin.take().unwrap(), "{setup}").unwrap();
    let out = h.wait_with_output().unwrap();
    let left = root.join("s").exists();
    std::fs::remove_dir_all(&root).unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text, format!("{}\n", json!({ "failed": "no_gate" })));
    assert!(!left);
}
