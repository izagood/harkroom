//! 진짜 `bwrap` 으로 도는 시험. 상자가 안 뜨는 기기에서는 건너뛴다 — `HARKROOM_BOX_TESTS=must` 면 실패로 본다(CI).

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harkroom_proto::protected_names::PROTECTED_LITERALS;
use serde_json::{Value, json};

use super::plan::{Plan, PlanError};
use super::run::{self, BoxError, What};
use super::{client, guard, helper};

struct Room {
    root: PathBuf,
    home: PathBuf,
    ws: PathBuf,
    state: PathBuf,
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 가짜 홈 안에 작업 폴더가 있는 방.
fn room() -> Option<Room> {
    let mut raw = [0u8; 8];
    harkroom_os::rand::fill(&mut raw).unwrap();
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let root = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("box-test-{name}"));
    let home = root.join("home");
    let r = Room {
        ws: home.join(".agent/ws"),
        state: root.join("state"),
        home,
        root,
    };
    std::fs::create_dir_all(&r.ws).unwrap();
    if let Err(e) = run::probe(&r.state) {
        assert_ne!(
            std::env::var("HARKROOM_BOX_TESTS").as_deref(),
            Ok("must"),
            "상자가 안 뜬다: {e:?}"
        );
        eprintln!("건너뜀: 상자가 안 뜬다({})", e.code());
        return None;
    }
    Some(r)
}

impl Room {
    fn plan(&self) -> Plan {
        Plan::new(&self.ws, &self.home, false, &[], &[]).unwrap()
    }
    fn sh(&self, c: &str) -> (i32, String) {
        sh_in(&self.plan(), &self.state, &self.ws, c).unwrap()
    }
    fn write(&self, rel: &str, body: &str) {
        let p = self.home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    fn names(&self) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(&self.ws)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        n.sort();
        n
    }
}

fn sh_in(plan: &Plan, state: &Path, cwd: &Path, c: &str) -> Result<(i32, String), BoxError> {
    let mut r = run::start(
        plan,
        state,
        cwd,
        What::Shell(&format!("{{ {c}\n}} 2>&1")),
        &[],
    )?;
    drop(r.child.stderr.take());
    let mut text = String::new();
    let mut out = r.child.stdout.take().unwrap();
    out.read_to_string(&mut text).unwrap();
    Ok((r.wait()?, text))
}

#[test]
fn work_happens_in_the_folder_and_exit_codes_come_back() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/a.txt", "hello");
    let (code, out) = r.sh("cat a.txt; echo made > b.txt; mkdir -p d/e; pwd; exit 7");
    assert_eq!(code, 7, "{out}");
    assert!(out.starts_with("hello") && out.contains(r.ws.to_str().unwrap()));
    assert_eq!(
        std::fs::read_to_string(r.ws.join("b.txt")).unwrap(),
        "made\n"
    );
    assert_eq!(
        r.names(),
        ["a.txt", "b.txt", "d"],
        "만든 빈 자리가 남지 않는다"
    );
}

#[test]
fn hidden_files_of_the_home_and_the_rest_of_the_machine_are_not_there() {
    let Some(r) = room() else { return };
    for f in [
        ".ssh/id_ed25519",
        ".aws/credentials",
        ".npmrc",
        ".bash_history",
        ".kube/config",
        ".agent/other/note",
        "plain.txt",
    ] {
        r.write(f, "FAKE-SECRET");
    }
    let home = r.home.display();
    let (_, out) = r.sh(&format!(
        "ls -A {home}; ls -A {home}/.agent; cat {home}/.ssh/id_ed25519 {home}/.aws/credentials {home}/.npmrc \
         {home}/.bash_history {home}/.kube/config {home}/.agent/other/note {home}/plain.txt; \
         ls -A ~; ls /root /var/run/docker.sock /run/docker.sock /etc/shadow /etc/hostname /sys; ls {}",
        r.state.display()
    ));
    assert!(!out.contains("FAKE-SECRET"), "{out}");
    assert!(!out.contains("other\n") && !out.contains(".ssh\n"), "{out}");
    let (_, users) = r.sh("cat /etc/passwd /etc/group; hostname; id -un");
    assert_eq!(
        users.matches("box").count(),
        users.lines().count() + 1,
        "{users}"
    );
}

#[test]
fn the_environment_and_other_processes_are_not_visible() {
    let Some(r) = room() else { return };
    let (_, out) = r.sh(
        "env | cut -d= -f1 | sort | tr '\\n' ' '; for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/environ; done | tr ' ' '\\n' \
         | grep -c CARGO; tr '\\0' ' ' < /proc/1/cmdline; ls /proc/self/fd | wc -l",
    );
    assert!(
        out.starts_with("HOME LOGNAME PATH PWD SHELL SHLVL TMPDIR USER _ 0\n"),
        "{out}"
    );
    // 이 기기의 경로가 `bwrap` 의 명령줄로 보이지 않는다.
    assert!(
        !out.contains(r.state.to_str().unwrap()) && !out.contains("--ro-bind"),
        "{out}"
    );
    let (_, fds) = r.sh(
        "for f in /proc/[0-9]*/fd/*; do readlink $f; done | grep ^/ | grep -v ^/proc | sort -u",
    );
    assert_eq!(fds, "/dev/null\n", "밖의 폴더를 가리키는 fd 가 없다");
}

#[test]
fn the_network_is_closed() {
    let Some(r) = room() else { return };
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (_, out) = r.sh(&format!(
        "(: < /dev/tcp/127.0.0.1/{port}) && echo OPEN; (: < /dev/tcp/1.1.1.1/443) && echo OPEN; \
         (: < /dev/udp/1.1.1.1/53) && echo OPEN; tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' '"
    ));
    assert!(!out.contains("OPEN"), "{out}");
    assert!(out.ends_with("lo\n"), "{out}");
}

#[test]
fn unix_sockets_cannot_be_made_even_inside_the_folder() {
    let Some(r) = room() else { return };
    let _l = UnixListener::bind(r.ws.join("s.sock")).unwrap();
    r.write(
        ".agent/ws/t.py",
        r#"
import socket, ctypes, os, subprocess
def t(name, f):
    try:
        f(); print(name, "ok")
    except OSError as e:
        print(name, "no")
t("unix", lambda: socket.socket(socket.AF_UNIX).connect("s.sock"))
t("inet", lambda: socket.socket(socket.AF_INET))
t("raw-netlink", lambda: socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 9))
t("pair", lambda: socket.socketpair())
t("dgram-pair", lambda: socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM))
t("vsock", lambda: socket.socket(40, socket.SOCK_STREAM))
libc = ctypes.CDLL(None, use_errno=True)
def call(nr, *a):
    if libc.syscall(nr, *a) < 0: raise OSError(ctypes.get_errno(), "")
arm = os.uname().machine == "aarch64"
t("io_uring", lambda: call(425, 1, ctypes.create_string_buffer(256)))
t("keyctl", lambda: call(219 if arm else 250, 0, -3, 1))
t("userns", lambda: call(97 if arm else 272, 0x10000000))
subprocess.run(["true"], check=True); print("child ok")
"#,
    );
    let (_, out) = r.sh("python3 t.py");
    assert_eq!(
        out,
        "unix no\ninet ok\nraw-netlink no\npair ok\ndgram-pair no\nvsock no\nio_uring no\nkeyctl no\nuserns no\nchild ok\n"
    );
}

#[test]
fn protected_names_cannot_be_made_changed_or_renamed() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/.claude/skills/x", "keep");
    r.write(".agent/ws/AGENTS.md", "keep");
    let mut script = String::new();
    for (n, dir) in PROTECTED_LITERALS {
        let target = if *dir {
            format!("{n}/new")
        } else {
            (*n).into()
        };
        script += &format!("echo bad > {target}; rm -rf {n}; mv {n} gone; ln -sf /etc {n};\n");
    }
    r.sh(&script);
    assert_eq!(r.names(), [".claude", "AGENTS.md"]);
    let read = |p: &str| std::fs::read_to_string(r.ws.join(p)).unwrap();
    assert_eq!(
        (read("AGENTS.md"), read(".claude/skills/x")),
        ("keep".into(), "keep".into())
    );
    assert!(!r.ws.join("AGENTS.md/etc").exists() && !r.ws.join(".claude/etc").exists());
}

#[test]
fn a_protected_name_that_is_a_link_stops_the_box() {
    let Some(r) = room() else { return };
    r.write("elsewhere.md", "x");
    symlink(r.home.join("elsewhere.md"), r.ws.join("CLAUDE.md")).unwrap();
    let e = sh_in(&r.plan(), &r.state, &r.ws, "true").unwrap_err();
    assert_eq!(e.code(), "protected_name_not_plain");
    assert_eq!(r.names(), ["CLAUDE.md"], "막느라 만든 자리도 치운다");
}

#[test]
fn git_works_but_its_config_and_hooks_stay() {
    let Some(r) = room() else { return };
    let git = |dir: &Path, a: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "init.defaultBranch=main"])
            .args(a)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap()
            .success();
        assert!(ok);
    };
    git(&r.ws, &["init", "-q"]);
    std::fs::create_dir_all(r.ws.join("sub/inner")).unwrap();
    git(&r.ws.join("sub/inner"), &["init", "-q"]);
    let before = std::fs::read_to_string(r.ws.join(".git/config")).unwrap();
    let plan = Plan::new(
        &r.ws,
        &r.home,
        false,
        &[],
        &[
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
        ]
        .map(|k| (k.to_string(), "t@example.com".to_string())),
    )
    .unwrap();
    let sh = |c: &str| sh_in(&plan, &r.state, &r.ws, c).unwrap();
    let (code, out) = sh(
        "echo x > f; git add f && git commit -qm one && git checkout -qb next && git add -A . ':!sub' && git status --short",
    );
    assert_eq!(
        (code, out.as_str()),
        (0, "?? sub/\n"),
        "만든 빈 자리는 git 에 안 보인다"
    );
    for repo in [".git", "sub/inner/.git"] {
        let (_, out) = sh(&format!(
            "git config -f {repo}/config core.fsmonitor bad; echo bad >> {repo}/config; echo bad > {repo}/hooks/pre-commit; \
             mv {repo} gone; rm -rf {repo}/hooks; mv {repo}/config c; echo ../.. > {repo}/commondir; echo bad > {repo}/config.worktree"
        ));
        assert!(!r.ws.join(repo).join("hooks/pre-commit").exists(), "{out}");
        assert!(!r.ws.join(repo).join("commondir").exists(), "{out}");
        assert!(!r.ws.join(repo).join("config.worktree").exists(), "{out}");
        assert!(
            !std::fs::read_to_string(r.ws.join(repo).join("config"))
                .unwrap()
                .contains("bad")
        );
    }
    assert_eq!(
        std::fs::read_to_string(r.ws.join(".git/config")).unwrap(),
        before
    );
}

#[test]
fn too_many_repos_are_reported_but_the_top_one_is_always_pinned() {
    let Some(r) = room() else { return };
    let partial = || {
        let b = run::start(
            &r.plan(),
            &r.state,
            &r.ws,
            What::Shell("echo bad > .git/config"),
            &[],
        );
        let b = b.unwrap();
        let p = b.partial();
        b.wait().unwrap();
        p
    };
    r.write(".agent/ws/.git/config", "keep");
    assert!(!partial());
    for i in 0..70 {
        std::fs::create_dir_all(r.ws.join(format!("m/{i}/.git"))).unwrap();
    }
    assert!(partial());
    assert_eq!(
        std::fs::read_to_string(r.ws.join(".git/config")).unwrap(),
        "keep"
    );
}

#[test]
fn placeholders_stay_until_the_last_box_and_a_crash_is_cleaned_later() {
    let Some(r) = room() else { return };
    let plan = r.plan();
    let slow = run::start(&plan, &r.state, &r.ws, What::Shell("sleep 30"), &[]).unwrap();
    r.sh("true");
    assert!(r.ws.join("AGENTS.md").exists(), "아직 도는 상자가 있다");
    guard::clean_leftovers(&r.ws, &r.state).unwrap();
    assert!(r.ws.join("AGENTS.md").exists());
    // 도우미가 강제로 죽은 꼴: 정리 없이 잠금만 풀린다.
    let mut slow = slow;
    slow.child.kill().unwrap();
    slow.child.wait().unwrap();
    drop(slow);
    assert!(r.ws.join("AGENTS.md").exists());
    // 그 사이 내용이 생긴 것은 사람의 것이다.
    std::fs::write(r.ws.join("CONTEXT.md"), "mine").unwrap();
    guard::clean_leftovers(&r.ws, &r.state).unwrap();
    assert_eq!(r.names(), ["CONTEXT.md"]);
}

#[test]
fn names_that_differ_only_in_case_are_moved_only_when_new() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/claude.MD", "old");
    let known = guard::case_variants(&r.ws).unwrap();
    assert_eq!(known, BTreeSet::from(["claude.MD".to_string()]));
    r.sh("echo new > agents.md; echo taken > agents.md.moved-by-harkroom; ln -s /etc Context.md");
    let mut moved = run::move_case_variants(&r.plan(), &r.state, &known).unwrap();
    moved.sort();
    assert_eq!(moved, ["Context.md", "agents.md"]);
    let read = |p: &str| std::fs::read_to_string(r.ws.join(p)).unwrap();
    assert_eq!(
        read("agents.md.moved-by-harkroom"),
        "taken\n",
        "덮지 않는다"
    );
    assert_eq!(read("agents.md.moved-by-harkroom-1"), "new\n");
    assert_eq!(read("claude.MD"), "old");
}

#[test]
fn nothing_outlives_or_escapes_the_box() {
    let Some(r) = room() else { return };
    let (_, out) = r.sh(
        "echo '* * * * * true' | crontab - && echo CRON; systemctl --user start x && echo SYSTEMD; \
         echo bad >> ~/.bashrc; echo bad >> ~/.profile; touch /usr/x /etc/x /x && echo ROOT; \
         (sleep 2; echo late > late) & disown; mount -t tmpfs x /mnt && echo MOUNT; true",
    );
    for bad in ["CRON", "SYSTEMD", "ROOT", "MOUNT"] {
        assert!(!out.contains(bad), "{out}");
    }
    std::thread::sleep(Duration::from_millis(2500));
    assert!(r.names().is_empty(), "뒤에 남은 프로세스가 없다");
    assert!(!r.home.join(".bashrc").exists());
}

#[test]
fn a_read_only_box_changes_nothing() {
    let Some(r) = room() else { return };
    let plan = Plan::new(&r.ws, &r.home, true, &[], &[]).unwrap();
    let (code, _) = sh_in(&plan, &r.state, &r.ws, "touch a").unwrap();
    assert_ne!(code, 0);
    assert!(r.names().is_empty());
}

#[test]
fn plans_that_would_show_too_much_are_refused() {
    let Some(r) = room() else { return };
    let tool = |p: &str| {
        let p = r.home.join(p);
        std::fs::create_dir_all(&p).unwrap();
        Plan::new(&r.ws, &r.home, false, std::slice::from_ref(&p), &[]).map(|_| ())
    };
    assert_eq!(tool(".cargo/bin"), Ok(()));
    for bad in [".cargo", ".ssh", ".config/gh", "tools", ""] {
        assert!(matches!(tool(bad), Err(PlanError::Tool(_))), "{bad}");
    }
    symlink(&r.home, r.home.join(".local")).unwrap();
    std::fs::create_dir_all(r.home.join("bin")).unwrap();
    assert!(tool(".local/bin").is_err(), "링크를 지나는 폴더");
    let ws = |p: &Path| Plan::new(p, &r.home, false, &[], &[]).err();
    for bad in [&r.home, &r.root, Path::new("/"), Path::new("/etc")] {
        assert_eq!(ws(bad), Some(PlanError::Workspace), "{bad:?}");
    }
    let env = [("LD_PRELOAD".to_string(), "x".to_string())];
    assert!(matches!(
        Plan::new(&r.ws, &r.home, false, &[], &env),
        Err(PlanError::Env(_))
    ));
    symlink("/etc", r.ws.join("out")).unwrap();
    for bad in [r.ws.join("out"), r.ws.join(".."), r.home.clone()] {
        assert_eq!(r.plan().check_cwd(&bad), Err(PlanError::Cwd), "{bad:?}");
    }
}

/* ───────────── 도우미 ───────────── */

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);
impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Shared {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

const GOOD: &str = "00112233445566778899aabbccddeeff";

/// 도우미를 띄우고 러너 노릇을 한다: `GOOD` 이면 `command` 를 주고 아니면 없다고 답한다.
struct Helped {
    socket: PathBuf,
    input: UnixStream,
    done: std::thread::JoinHandle<Result<(), &'static str>>,
}

fn help(r: &Room, command: &str) -> Helped {
    let socket = r.root.join("s");
    let (mine, theirs) = UnixStream::pair().unwrap();
    let (out_r, out_w) = UnixStream::pair().unwrap();
    let mut input = mine.try_clone().unwrap();
    let setup = json!({"workspace": r.ws, "home": r.home, "state": r.state, "socket": socket,
        "readOnly": false, "tools": [], "env": []});
    writeln!(input, "{setup}").unwrap();
    let done = std::thread::spawn(move || helper::serve(theirs, Box::new(out_w)));
    let (ready_tx, ready) = std::sync::mpsc::channel();
    let job = json!({"command": command, "cwd": r.ws});
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(out_r).lines().map_while(Result::ok) {
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["ready"] == true {
                ready_tx.send(()).unwrap();
            } else if let Some(no) = v["ticket"].as_str() {
                let job = if no == GOOD { job.clone() } else { Value::Null };
                writeln!(input, "{}", json!({"id": v["id"], "job": job})).unwrap();
            }
        }
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    Helped {
        socket,
        input: mine,
        done,
    }
}

#[test]
fn the_helper_runs_a_ticket_and_refuses_everything_else() {
    let Some(r) = room() else { return };
    let h = help(&r, "echo out; echo err >&2; exit 3");
    let (mut out, mut err) = (Shared::default(), Shared::default());
    assert_eq!(client::run(GOOD, &h.socket, &mut out, &mut err), 3);
    assert_eq!(
        (out.text().as_str(), err.text().as_str()),
        ("out\n", "err\n")
    );

    let raw = |line: &str| {
        let mut s = UnixStream::connect(&h.socket).unwrap();
        writeln!(s, "{line}").unwrap();
        let mut t = String::new();
        s.read_to_string(&mut t).unwrap();
        t
    };
    let other = GOOD.replace('0', "1");
    for (line, why) in [
        (json!({"ticket": other}), "bad_ticket"),
        (json!({"ticket": "x"}), "bad_ticket"),
        (json!({"ticket": GOOD, "command": "id"}), "bad_request"),
        (json!({"command": "id"}), "bad_request"),
    ] {
        assert_eq!(
            raw(&line.to_string()),
            format!("{}\n", json!({"refused": why}))
        );
    }
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
    assert!(!h.socket.exists());
    assert_eq!(
        client::run(GOOD, &h.socket, &mut out, &mut err),
        client::FAILED
    );
}

#[test]
fn leaving_the_shell_side_kills_the_box() {
    let Some(r) = room() else { return };
    let h = help(&r, "sleep 1.5; echo late > late");
    let mut s = UnixStream::connect(&h.socket).unwrap();
    writeln!(s, "{}", json!({"ticket": GOOD})).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !r.ws.join("AGENTS.md").exists() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(s);
    std::thread::sleep(Duration::from_secs(2));
    assert!(r.names().is_empty(), "{:?}", r.names());
}
