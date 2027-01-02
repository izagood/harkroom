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

use super::place::{Place, PlaceError, books_dir};
use super::plan::{Plan, PlanError};
use super::run::{self, BoxError, What};
use super::{client, guard, helper};

pub(super) struct Room {
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
    pub(super) ws: PathBuf,
    state: PathBuf,
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 가짜 홈 안에 작업 폴더가 있는 방.
pub(super) fn room() -> Option<Room> {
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
    if let Err(e) = run::probe() {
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
    pub(super) fn place(&self) -> Arc<Place> {
        Arc::new(Place::open(&self.ws, &self.state).unwrap())
    }
    pub(super) fn plan(&self) -> Plan {
        Plan::new(&self.ws, &self.home, false, &[], &[]).unwrap()
    }
    fn sh(&self, c: &str) -> (i32, String) {
        sh_in(&self.plan(), &self.place(), &self.ws, c).unwrap()
    }
    fn write(&self, rel: &str, body: &str) {
        let p = self.home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    fn names(&self) -> Vec<String> {
        names_in(&self.ws)
    }
    fn books(&self) -> Vec<String> {
        names_in(&self.state)
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    n.sort();
    n
}

pub(super) fn sh_in(
    plan: &Plan,
    place: &Arc<Place>,
    cwd: &Path,
    c: &str,
) -> Result<(i32, String), BoxError> {
    let mut r = run::start(
        plan,
        place,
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

/// 다음 도우미가 뜨며 하는 정리. 다른 시험이 막 띄우던 자식이 죽은 상자의 잠금을 잠깐 물려받을 수 있어 다시 해 본다.
fn clean_after_crash(r: &Room) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        guard::clean_leftovers(&r.place()).unwrap();
        if !r.ws.join("AGENTS.md").exists() || Instant::now() > end {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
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
         | grep -cE 'CARGO|XDG_|INVOCATION'; tr '\\0' ' ' < /proc/1/cmdline; ls /proc/self/fd | wc -l",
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
fn a_command_uses_the_git_of_the_machine() {
    let Some(r) = room() else { return };
    // 하네스가 만나는 읽기용 `git` 이 아니다.
    let (code, out) =
        r.sh("command -v git; git init -q new && git -C new config a.b c && echo wrote");
    assert_eq!((code, out.as_str()), (0, "/usr/bin/git\nwrote\n"));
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
    let e = sh_in(&r.plan(), &r.place(), &r.ws, "true").unwrap_err();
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
    let sh = |c: &str| sh_in(&plan, &r.place(), &r.ws, c).unwrap();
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
            &r.place(),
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
fn every_sub_repo_that_is_not_pinned_is_reported() {
    let Some(r) = room() else { return };
    let partial = || {
        let b = run::start(&r.plan(), &r.place(), &r.ws, What::Shell("true"), &[]).unwrap();
        let p = b.partial();
        assert_eq!(b.wait().unwrap(), 0);
        p
    };
    for i in 0..20 {
        r.write(&format!(".agent/ws/.git/modules/{i}/HEAD"), "x");
    }
    assert!(!partial(), "모두 묶었다");
    for i in 20..120 {
        r.write(&format!(".agent/ws/.git/modules/{i}/HEAD"), "x");
    }
    assert!(partial(), "모듈이 너무 많다");
    std::fs::remove_dir_all(r.ws.join(".git/modules")).unwrap();
    r.write(".agent/ws/.git/modules/a/b/c/d/e/f/g/HEAD", "x");
    assert!(partial(), "모듈이 너무 깊다");
    std::fs::remove_dir_all(r.ws.join(".git/modules")).unwrap();
    assert!(!partial());
    r.write(".agent/ws/sub/.git/HEAD", "x");
    symlink("/etc/hostname", r.ws.join("sub/.git/config")).unwrap();
    assert!(partial(), "묶을 수 없는 하위 저장소");
    std::fs::remove_dir_all(r.ws.join("sub")).unwrap();
    assert!(!partial());
}

#[test]
fn a_repo_with_an_unusual_name_is_pinned() {
    use std::os::unix::ffi::OsStrExt;
    let Some(r) = room() else { return };
    let sub = r.ws.join(std::ffi::OsStr::from_bytes(b"a\xff\nb"));
    std::fs::create_dir_all(sub.join(".git")).unwrap();
    std::fs::write(sub.join(".git/config"), "keep").unwrap();
    r.sh("exec 2>/dev/null; for d in a*; do echo bad > \"$d/.git/config\"; echo bad > \"$d/.git/commondir\"; done");
    assert_eq!(
        std::fs::read_to_string(sub.join(".git/config")).unwrap(),
        "keep"
    );
    assert!(!sub.join(".git/commondir").exists());
}

#[test]
fn a_pinned_folder_stays_read_only_all_the_way_down() {
    let Some(r) = room() else { return };
    for d in [".claude/skills/x", "sub/.claude/y"] {
        r.write(&format!(".agent/ws/{d}/.git/config"), "keep");
        r.write(&format!(".agent/ws/{d}/.git/HEAD"), "keep");
    }
    r.sh(
        "for d in .claude/skills/x sub/.claude/y; do echo bad > $d/.git/config; echo bad > $d/.git/HEAD; \
         echo bad > $d/.git/new; done",
    );
    let read = |p: &str| std::fs::read_to_string(r.ws.join(p)).unwrap();
    assert_eq!(read(".claude/skills/x/.git/config"), "keep");
    assert_eq!(read(".claude/skills/x/.git/HEAD"), "keep");
    assert!(!r.ws.join(".claude/skills/x/.git/new").exists());
    // 묶지 않은 폴더 안의 저장소는 전처럼 설정만 묶는다.
    assert_eq!(read("sub/.claude/y/.git/config"), "keep");
    assert_eq!(read("sub/.claude/y/.git/HEAD"), "bad\n");
}

/// 상자가 만든 git 설정 파일 둘.
const EXTRA: [&str; 2] = [".git/commondir", ".git/config.worktree"];
const MAKE_EXTRA: &str = "echo x > .git/commondir; echo x > .git/config.worktree";

#[test]
fn overlapping_boxes_leave_no_git_settings_behind() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/.git/HEAD", "x");
    let plan = r.plan();
    let left = || EXTRA.iter().any(|f| r.ws.join(f).exists());
    let start = |c: &str| run::start(&plan, &r.place(), &r.ws, What::Shell(c), &[]).unwrap();
    let wait_for = |f: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        while !r.ws.join(f).exists() {
            assert!(Instant::now() < end, "{f}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let first = start(&format!(
        "{MAKE_EXTRA}; touch one; until [ -e go ]; do sleep 0.02; done"
    ));
    wait_for("one");
    let second = start(&format!(
        "until [ -e end ]; do sleep 0.02; done; {MAKE_EXTRA}"
    ));
    std::fs::write(r.ws.join("go"), "").unwrap();
    first.wait().unwrap();
    assert!(!left(), "다른 상자가 돌고 있어도 치운다");
    std::fs::write(r.ws.join("end"), "").unwrap();
    second.wait().unwrap();
    assert!(!left(), "마지막 상자 뒤에 남지 않는다");

    // 원래 있던 것은 그대로다.
    r.write(".agent/ws/.git/config.worktree", "mine");
    r.sh(MAKE_EXTRA);
    assert_eq!(
        std::fs::read_to_string(r.ws.join(".git/config.worktree")).unwrap(),
        "mine"
    );
    assert!(!r.ws.join(".git/commondir").exists());
}

#[test]
fn git_settings_left_by_a_crash_are_cleaned_later() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/sub/.git/HEAD", "x");
    for lock_up in ["true", "chmod 555 sub/.git", "chmod 000 sub/.git sub"] {
        let mut b = run::start(
            &r.plan(),
            &r.place(),
            &r.ws,
            What::Shell(&format!(
                "echo x > sub/.git/commondir; {lock_up}; touch made; sleep 30"
            )),
            &[],
        )
        .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !r.ws.join("made").exists() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        b.child.kill().unwrap();
        b.child.wait().unwrap();
        drop(b);
        clean_after_crash(&r);
        assert_eq!(r.names(), ["made", "sub"], "{lock_up}");
        assert!(r.ws.join("sub/.git/HEAD").exists(), "{lock_up}");
        assert!(!r.ws.join("sub/.git/commondir").exists(), "{lock_up}");
        std::fs::remove_file(r.ws.join("made")).unwrap();
    }
}

#[test]
fn placeholders_stay_until_the_last_box_and_a_crash_is_cleaned_later() {
    let Some(r) = room() else { return };
    let plan = r.plan();
    let slow = run::start(&plan, &r.place(), &r.ws, What::Shell("sleep 30"), &[]).unwrap();
    r.sh("true");
    assert!(r.ws.join("AGENTS.md").exists(), "아직 도는 상자가 있다");
    guard::clean_leftovers(&r.place()).unwrap();
    assert!(r.ws.join("AGENTS.md").exists());
    // 도우미가 강제로 죽은 꼴: 정리 없이 잠금만 풀린다.
    let mut slow = slow;
    slow.child.kill().unwrap();
    slow.child.wait().unwrap();
    drop(slow);
    assert!(r.ws.join("AGENTS.md").exists());
    // 그 사이 내용이 생긴 것은 사람의 것이다.
    std::fs::write(r.ws.join("CONTEXT.md"), "mine").unwrap();
    clean_after_crash(&r);
    assert_eq!(r.names(), ["CONTEXT.md"]);
}

#[test]
fn names_that_differ_only_in_case_are_moved_only_when_new() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/claude.MD", "old");
    let known = guard::case_variants(&r.ws).unwrap();
    assert_eq!(known, BTreeSet::from(["claude.MD".to_string()]));
    r.sh("echo new > agents.md; echo taken > agents.md.moved-by-harkroom; ln -s /etc Context.md");
    let mut moved = run::move_case_variants(&r.plan(), &r.place(), &known, &false.into()).unwrap();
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
fn a_box_killed_while_it_starts_is_gone() {
    let Some(r) = room() else { return };
    for i in 0..40 {
        let mut b = run::start(
            &r.plan(),
            &r.place(),
            &r.ws,
            What::Shell("sleep 0.5; touch late"),
            &[],
        )
        .unwrap();
        // 뜨는 중의 여러 순간을 고루 친다.
        std::thread::sleep(Duration::from_micros(i * 250));
        b.kill();
        let _ = b.wait();
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(r.names().is_empty(), "{:?}", r.names());
}

/// `root` 안의 것을 열어 둔 다른 프로세스의 수.
fn holders(root: &Path) -> usize {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|p| p.file_name() != *me)
        .filter_map(|p| std::fs::read_dir(p.path().join("fd")).ok())
        .filter_map(|mut fds| {
            fds.find(|f| {
                let link = f
                    .as_ref()
                    .ok()
                    .and_then(|f| std::fs::read_link(f.path()).ok());
                link.is_some_and(|l| l.starts_with(root))
            })
        })
        .count()
}

/// 이 스레드와 그 자식에 아무것도 막지 않는 거르개를 하나 더 건다.
fn add_filter() {
    let allow = [libc::sock_filter {
        code: (libc::BPF_RET | libc::BPF_K) as u16,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_ALLOW,
    }];
    let prog = libc::sock_fprog {
        len: 1,
        filter: allow.as_ptr().cast_mut(),
    };
    // SAFETY: 살아 있는 지역 값을 넘긴다. 부른 스레드에만 걸린다.
    unsafe {
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        let on = libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog);
        assert_eq!(on, 0);
    }
}

fn status_line(text: &str, key: &str) -> Option<u32> {
    text.lines()
        .find_map(|l| l.strip_prefix(key))
        .and_then(|v| v.trim().parse().ok())
}

/// 이미 거르개가 걸린 기기에서도 상자가 뜨고, 1번까지 준비된 뒤에 알린다.
#[test]
fn the_box_waits_for_its_first_process_under_any_number_of_filters() {
    let Some(r) = room() else { return };
    let fake = r.root.join("first");
    // 1번 대신 `fake` 를 보게 한 시작 글을, 거르개 `more` 개를 더 건 스레드에서 돌린다.
    type Say<'a> = &'a (dyn Fn(u32) -> String + Sync);
    let enter = |more: usize, first: Say, then: Say| {
        std::thread::scope(|s| {
            s.spawn(|| {
                (0..more).for_each(|_| add_filter());
                let me = std::fs::read_to_string("/proc/thread-self/status").unwrap();
                let mine = status_line(&me, "Seccomp_filters:").unwrap();
                std::fs::write(&fake, first(mine)).unwrap();
                let (mut gate, inside) = UnixStream::pair().unwrap();
                let n = std::os::fd::AsRawFd::as_raw_fd(&inside);
                let text = run::ENTER.replace("/proc/1/status", fake.to_str().unwrap());
                let mut c = std::process::Command::new("/bin/bash");
                c.args(["--noprofile", "--norc", "-c", &text, "box"]).args([
                    &n.to_string(),
                    "0",
                    "/bin/true",
                ]);
                // 묶음 목록이 비었다.
                c.stdin(std::process::Stdio::null());
                // SAFETY: 자식에서 async-signal-safe 한 부름만 한다.
                unsafe {
                    std::os::unix::process::CommandExt::pre_exec(&mut c, move || {
                        libc::fcntl(n, libc::F_SETFD, 0);
                        Ok(())
                    });
                }
                let mut child = c.spawn().unwrap();
                drop(inside);
                let mut b = [0u8; 1];
                let wait = |g: &UnixStream, ms| g.set_read_timeout(Some(Duration::from_millis(ms)));
                wait(&gate, 300).unwrap();
                let early = gate.read_exact(&mut b).is_ok();
                std::fs::write(&fake, then(mine)).unwrap();
                wait(&gate, 5000).unwrap();
                let told = early || gate.read_exact(&mut b).is_ok();
                let _ = gate.write_all(b"go\n");
                (early, told, child.wait().unwrap().code())
            })
            .join()
            .unwrap()
        })
    };
    let line = |n: u32| format!("Name:\tbwrap\nSeccomp:\t2\nSeccomp_filters:\t{n}\nx:\t9\n");
    for more in [1, 2] {
        let got = enter(more, &|n| line(n - 1), &line);
        assert_eq!(got, (false, true, Some(0)), "{more}");
        // 수를 모르면 알리지 않는다.
        let bare = |_| "Seccomp:\t2\n".to_string();
        let (early, _, _) = enter(more, &bare, &line);
        assert!(!early, "{more}");
    }
    // 진짜 상자도 거르개가 있든 없든 뜬다.
    for more in [0, 1] {
        std::thread::scope(|s| {
            s.spawn(|| {
                (0..more).for_each(|_| add_filter());
                assert_eq!(r.sh("echo ok"), (0, "ok\n".into()), "{more}");
            });
        });
    }
}

/// 묶음을 한 번에 끝내지 못하는 커널에서도 띄운 쪽이 손을 떼면 안에 남는 것이 없다.
#[test]
fn nothing_is_left_when_the_group_is_ended_one_by_one() {
    use super::limits::{SLICE, user_systemd};
    let Some(r) = room() else { return };
    let path = |n: &str| r.root.join(n).to_str().unwrap().to_string();
    let inner = format!(
        "for i in 1 2 3 4 5; do setsid sleep 300 9<{0} & done; exec sleep 300 9<{0}",
        path("mark")
    );
    std::fs::write(path("mark"), "").unwrap();
    std::fs::write(path("args"), format!("/bin/bash\0-c\0{inner}\0")).unwrap();
    let text = run::LAUNCH
        .replace("cgroup.kill", "cgroup.no-such-file")
        .replace("ARGS", "10")
        .replace("HOLD", "11")
        .replace("SLICE", SLICE)
        .replace("SELF", "12");
    std::fs::write(path("script"), text).unwrap();
    let mut c = user_systemd("systemd-run").unwrap();
    c.args(r.plan().limits.scope_args())
        .args(["/bin/bash", "--noprofile", "--norc", "-c"])
        .arg(format!(
            "exec 10<{} 11<&0 12</dev/null 0</dev/null; exec /bin/bash --noprofile --norc {}",
            path("args"),
            path("script")
        ))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().unwrap();
    let hold = child.stdin.take();
    let mark = r.root.join("mark");
    let wait_for = |n: usize| {
        let end = Instant::now() + Duration::from_secs(5);
        while holders(&mark) != n && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        holders(&mark)
    };
    let before = wait_for(6);
    drop(hold);
    let after = wait_for(0);
    let _ = child.wait();
    assert_eq!((before, after), (6, 0));
}

/// 명령은 띄운 프로세스가 있는 동안에만 돈다. 이 시험 파일을 다시 띄워 그 프로세스로 쓴다.
#[test]
fn a_command_runs_only_while_its_starter_is_there() {
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from);
    if let (Some(ws), Some(root)) = (var("BOX_TEST_WS"), var("BOX_TEST_ROOT")) {
        let plan = Plan::new(&ws, &root.join("home"), false, &[], &[]).unwrap();
        let place = Arc::new(Place::open(&ws, &root.join("state")).unwrap());
        std::fs::write(root.join("starting"), "").unwrap();
        let what = What::Shell("sleep 0.5; touch late");
        let b = run::start(&plan, &place, &ws, what, &[]).unwrap();
        let _ = b.wait();
        return;
    }
    let Some(r) = room() else { return };
    let starting = r.root.join("starting");
    for i in 0..60 {
        let _ = std::fs::remove_file(&starting);
        let mut c = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sandbox::tests::a_command_runs_only_while_its_starter_is_there",
            ])
            .env("BOX_TEST_WS", &r.ws)
            .env("BOX_TEST_ROOT", &r.root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !starting.exists() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_micros(50));
        }
        std::thread::sleep(Duration::from_micros(i * 250));
        c.kill().unwrap();
        c.wait().unwrap();
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(!r.ws.join("late").exists());
    // 뜨다 만 것도 남지 않는다.
    let end = Instant::now() + Duration::from_secs(5);
    while holders(&r.root) > 0 {
        assert!(Instant::now() < end, "{}", holders(&r.root));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 메모리를 `mib` 만큼 쥐는 명령.
fn take(mib: u64) -> String {
    format!(
        "x=$(head -c {} /dev/zero | tr '\\0' a); echo ${{#x}}",
        mib << 20
    )
}

#[test]
fn a_box_over_its_memory_ends_alone_and_says_why() {
    let Some(r) = room() else { return };
    let mut small = r.plan();
    small.limits.memory = 96 << 20;
    let place = r.place();
    std::thread::scope(|t| {
        let other = t.spawn(|| r.sh("sleep 2; echo fine"));
        std::thread::sleep(Duration::from_millis(500));
        let e = sh_in(&small, &place, &r.ws, &take(200)).unwrap_err();
        assert_eq!(e.code(), "over_memory");
        assert!(!other.is_finished(), "겹쳐 돌아야 한다");
        assert_eq!(other.join().unwrap(), (0, "fine\n".into()));
    });
    let (code, out) = sh_in(&small, &place, &r.ws, "echo next").unwrap();
    assert_eq!((code, out.as_str()), (0, "next\n"));
}

#[test]
fn what_is_in_the_temporary_folders_counts_as_memory() {
    let Some(r) = room() else { return };
    let mut small = r.plan();
    small.limits.memory = 128 << 20;
    let place = r.place();
    let run = |c: &str| sh_in(&small, &place, &r.ws, c);
    // 하나하나는 상한 안이다.
    let (_, out) = run(&take(20)).unwrap();
    assert_eq!(out, format!("{}\n", 20 << 20));
    let fill = "for d in /tmp /var/tmp ~; do head -c 31M /dev/zero > $d/f || echo full; done";
    assert_eq!(run(fill).unwrap(), (0, String::new()));
    assert_eq!(
        run("head -c 40M /dev/zero > /tmp/f || echo full")
            .unwrap()
            .1
            .lines()
            .last(),
        Some("full"),
        "폴더마다 상한의 1/4"
    );
    // 함께면 넘는다.
    let e = run(&format!("{fill}; {}", take(20))).unwrap_err();
    assert_eq!(e.code(), "over_memory");
}

#[test]
fn a_box_over_its_task_count_ends_and_says_why() {
    let Some(r) = room() else { return };
    let mut small = r.plan();
    small.limits.tasks = 40;
    let run = |n: u32| {
        let c = format!("for i in $(seq {n}); do sleep 0.3 & done; wait");
        sh_in(&small, &r.place(), &r.ws, &c)
    };
    assert_eq!(run(10).unwrap(), (0, String::new()));
    assert_eq!(run(60).unwrap_err().code(), "over_tasks");
}

#[test]
fn a_box_whose_limits_are_not_in_place_does_not_run() {
    let Some(r) = room() else { return };
    let mut odd = r.plan();
    // 전체 상한이 기기에 걸린 값과 다르다.
    odd.limits.all += 1 << 20;
    let e = sh_in(&odd, &r.place(), &r.ws, "touch ran").unwrap_err();
    assert_eq!(e.code(), "no_limits");
    assert!(r.names().is_empty(), "{:?}", r.names());
}

#[test]
fn the_box_cannot_see_or_change_its_limits() {
    let Some(r) = room() else { return };
    let (_, out) = r.sh("grep -c cgroup /proc/self/mounts; ls -d /sys; cat /proc/self/cgroup");
    assert!(out.starts_with("0\n") && out.ends_with("0::/\n"), "{out}");
    assert!(!out.lines().any(|l| l == "/sys"), "{out}");
}

#[test]
fn a_read_only_box_changes_nothing() {
    let Some(r) = room() else { return };
    let plan = Plan::new(&r.ws, &r.home, true, &[], &[]).unwrap();
    let (code, _) = sh_in(&plan, &r.place(), &r.ws, "touch a").unwrap();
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
pub(super) struct Shared(Arc<Mutex<Vec<u8>>>);
impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Shared {
    pub(super) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

pub(super) const GOOD: &str = "00112233445566778899aabbccddeeff";

/// 도우미를 띄우고 러너 노릇을 한다: `GOOD` 이면 `command` 를 주고 아니면 없다고 답한다.
pub(super) struct Helped {
    pub(super) socket: PathBuf,
    pub(super) input: UnixStream,
    pub(super) done: std::thread::JoinHandle<Result<(), &'static str>>,
}

fn help(r: &Room, command: &str) -> Helped {
    help_with(r, command, None)
}

/// `open` 이 있으면 네트워크를 켜고, 그 이름에만 이어도 된다고 답한다.
pub(super) fn help_with(r: &Room, command: &str, open: Option<&'static str>) -> Helped {
    help_all(r, command, open, None)
}

/// `repos` 는 받아 둔 저장소들의 폴더와 그 명령에 보일 이름이다.
pub(super) fn help_all(
    r: &Room,
    command: &str,
    open: Option<&'static str>,
    repos: Option<(&Path, &[&str])>,
) -> Helped {
    let socket = r.root.join("s");
    let (mine, theirs) = UnixStream::pair().unwrap();
    let (out_r, out_w) = UnixStream::pair().unwrap();
    let mut input = mine.try_clone().unwrap();
    let mut setup = json!({"workspace": r.ws, "user": "", "home": r.home, "socket": socket,
        "readOnly": false, "tools": [], "env": []});
    if open.is_some() {
        setup["net"] = true.into();
    }
    let mut job = json!({"command": command, "cwd": r.ws});
    if let Some((dir, names)) = repos {
        setup["repos"] = json!(dir);
        job["repos"] = json!(names);
    }
    writeln!(input, "{setup}").unwrap();
    let books = r.state.clone();
    let done =
        std::thread::spawn(move || helper::serve(theirs, Box::new(out_w), |_| Ok(books.clone())));
    let (ready_tx, ready) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::BufReader::new(out_r).lines().map_while(Result::ok) {
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["ready"] == true {
                ready_tx.send(()).unwrap();
            } else if let Some(no) = v["ticket"].as_str() {
                let job = if no == GOOD { job.clone() } else { Value::Null };
                writeln!(input, "{}", json!({"id": v["id"], "job": job})).unwrap();
            } else if let Some(name) = v["host"]["name"].as_str() {
                let open = open == Some(name);
                writeln!(input, "{}", json!({"id": v["id"], "open": open})).unwrap();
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
        r.books(),
        ["all", crate::turn_mix::BOXED_FILE, "version"],
        "작업 폴더의 표시는 남지 않고, 안의 턴이 시작했다는 것만 남는다"
    );
    assert_eq!(
        client::run(GOOD, &h.socket, &mut out, &mut err),
        client::FAILED
    );
}

#[test]
fn the_helper_ends_a_box_over_its_limit_and_keeps_going() {
    let Some(r) = room() else { return };
    let h = help(
        &r,
        "[ -e again ] && exit 5; touch again; for i in $(seq 1100); do sleep 20 & done 2>/dev/null; wait; touch late",
    );
    let (mut out, mut err) = (Shared::default(), Shared::default());
    let at = Instant::now();
    assert_eq!(
        client::run(GOOD, &h.socket, &mut out, &mut err),
        client::ENDED
    );
    assert!(at.elapsed() < Duration::from_secs(15), "{:?}", at.elapsed());
    assert_eq!(client::run(GOOD, &h.socket, &mut out, &mut err), 5);
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
    assert_eq!(r.names(), ["again"]);
}

/// 시작한 때를 적지 못해도 턴은 돈다.
#[test]
fn a_turn_runs_even_when_its_start_cannot_be_noted() {
    let Some(r) = room() else { return };
    drop(r.place());
    std::fs::create_dir(r.state.join(crate::turn_mix::BOXED_FILE)).unwrap();
    let h = help(&r, "echo ok");
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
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

#[test]
fn a_stopping_helper_ends_its_boxes_and_tidies_up_first() {
    let Some(r) = room() else { return };
    r.write(".agent/ws/.git/HEAD", "x");
    // 이 셸은 출력을 읽지 않는다.
    let h = help(
        &r,
        &format!("{MAKE_EXTRA}; touch made; (sleep 3; touch late) & cat /dev/zero"),
    );
    let mut s = UnixStream::connect(&h.socket).unwrap();
    writeln!(s, "{}", json!({"ticket": GOOD})).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !r.ws.join("made").exists() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(300));
    let at = Instant::now();
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
    assert!(at.elapsed() < Duration::from_secs(3), "{:?}", at.elapsed());
    // 도우미가 돌아온 그 순간 이미 깨끗하다.
    assert_eq!(r.names(), [".git", "made"]);
    for f in EXTRA {
        assert!(!r.ws.join(f).exists(), "{f}");
    }
    std::thread::sleep(Duration::from_secs(3));
    assert!(!r.ws.join("late").exists());
}

#[test]
fn every_helper_of_this_user_keeps_its_books_in_one_place() {
    let dir = books_dir(&std::env::var("USER").unwrap_or_default()).unwrap();
    assert_eq!(dir.file_name().unwrap(), ".harkroom-box");
    assert!(dir.parent().unwrap().is_dir());
    // 띄운 쪽은 자리를 정할 수 없다.
    let Some(r) = room() else { return };
    let setup = json!({"workspace": r.ws, "user": "", "home": r.home, "state": r.root, "socket": r.root.join("s"),
        "readOnly": false, "tools": [], "env": []});
    let out = Box::new(Shared::default());
    assert_eq!(
        helper::serve(format!("{setup}\n").as_bytes(), out, |_| Ok(r
            .state
            .clone())),
        Err("bad_setup")
    );
    assert!(!r.state.join(crate::turn_mix::BOXED_FILE).exists());
}

#[test]
fn a_turn_that_ends_first_leaves_the_other_turns_protection_alone() {
    let Some(r) = room() else { return };
    let wait_for = |f: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        while !r.ws.join(f).exists() {
            assert!(Instant::now() < end, "{f}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // 먼저 뜬 에이전트의 도우미가 빈 자리를 만든다.
    let h = help(&r, "touch one; until [ -e go ]; do sleep 0.02; done");
    let socket = h.socket.clone();
    let first = std::thread::spawn(move || {
        client::run(
            GOOD,
            &socket,
            &mut Shared::default(),
            &mut Shared::default(),
        )
    });
    wait_for("one");
    // 다른 에이전트가 같은 폴더에서 이어 뜨고, 더 늦게 끝난다.
    let late = "touch two; until [ -e end ]; do sleep 0.02; done; echo bad > AGENTS.md; echo bad > CLAUDE.md";
    let second = run::start(&r.plan(), &r.place(), &r.ws, What::Shell(late), &[]).unwrap();
    wait_for("two");
    std::fs::write(r.ws.join("go"), "").unwrap();
    assert_eq!(first.join().unwrap(), 0);
    h.input.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(h.done.join().unwrap(), Ok(()));
    assert!(r.ws.join("AGENTS.md").exists(), "아직 도는 상자가 있다");
    std::fs::write(r.ws.join("end"), "").unwrap();
    second.wait().unwrap();
    assert_eq!(r.names(), ["end", "go", "one", "two"]);
}

#[test]
fn a_folder_inside_or_above_one_in_use_is_refused() {
    let Some(r) = room() else { return };
    let inner = r.ws.join("a");
    let beside = r.home.join(".agent/ws-2");
    for d in [&inner, &beside] {
        std::fs::create_dir_all(d).unwrap();
    }
    let open = |p: &Path| Place::open(p, &r.state);
    let first = open(&r.ws).unwrap();
    let second = open(&r.ws).unwrap();
    assert!(open(&beside).is_ok(), "이름의 앞부분만 같은 폴더");
    assert!(matches!(open(&inner), Err(PlaceError::Overlaps)));
    drop(first);
    assert!(
        matches!(open(&inner), Err(PlaceError::Overlaps)),
        "아직 쓰는 쪽이 있다"
    );
    drop(second);
    let first = open(&inner).unwrap();
    assert!(matches!(open(&r.ws), Err(PlaceError::Overlaps)));
    drop(first);
    // 끝나면 판 번호와 잠금 하나만 남는다.
    assert_eq!(r.books(), ["all", "version"]);
    // 도우미가 죽어 남은 표시는 막지 않는다.
    std::fs::write(r.state.join("00.use"), r.ws.to_str().unwrap()).unwrap();
    assert!(open(&inner).is_ok());
    assert!(!r.state.join("00.use").exists());
}

/// `docs/operations.md` 의 명령은 다른 작업 폴더의 도우미가 뜬 뒤에도 어느 폴더의 어느 파일인지 말한다.
#[test]
fn the_documented_command_names_the_folder_and_its_files() {
    let Some(r) = room() else { return };
    let doc = include_str!("../../../../docs/operations.md");
    let at = doc.find("for f in *.absent;").unwrap();
    let command = doc[at..].split('`').next().unwrap();
    r.write(".agent/ws/.git/HEAD", "x");
    let mut b = run::start(&r.plan(), &r.place(), &r.ws, What::Shell("sleep 30"), &[]).unwrap();
    // 도우미가 강제로 죽은 꼴.
    b.child.kill().unwrap();
    b.child.wait().unwrap();
    drop(b);
    let other = r.home.join(".agent/other");
    std::fs::create_dir_all(&other).unwrap();
    drop(Place::open(&other, &r.state).unwrap());

    let said = std::process::Command::new("sh")
        .args(["-c", command])
        .current_dir(&r.state)
        .output()
        .unwrap();
    let text = String::from_utf8(said.stdout).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some(&*format!("== {}", r.ws.display())),
        "{text}"
    );
    assert!(lines.any(|l| l == ".git/commondir"), "{text}");

    // 그 폴더의 다음 도우미가 치우면 표시도 함께 사라진다.
    clean_after_crash(&r);
    assert_eq!(r.books(), ["all", "version"]);
}

#[test]
fn books_of_an_unknown_version_are_refused_and_left_alone() {
    let Some(r) = room() else { return };
    let slow = run::start(&r.plan(), &r.place(), &r.ws, What::Shell("sleep 30"), &[]).unwrap();
    // 도우미가 강제로 죽은 꼴.
    let mut slow = slow;
    slow.child.kill().unwrap();
    slow.child.wait().unwrap();
    drop(slow);
    let books = || {
        let mut all: Vec<_> = std::fs::read_dir(&r.state)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap() != "version")
            .map(|p| (p.clone(), std::fs::read(&p).unwrap()))
            .collect();
        all.sort();
        all
    };
    let before = books();
    assert!(
        before
            .iter()
            .any(|(p, _)| p.extension().is_some_and(|e| e == "made"))
    );
    let version = r.state.join("version");
    std::fs::write(&version, "2\n").unwrap();
    let refused = || matches!(Place::open(&r.ws, &r.state), Err(PlaceError::Version));
    assert!(refused());
    std::fs::remove_file(&version).unwrap();
    assert!(refused(), "번호 없는 장부");
    assert_eq!(books(), before);
    assert!(r.ws.join("AGENTS.md").exists());
    std::fs::write(&version, "1\n").unwrap();
    clean_after_crash(&r);
    assert!(r.names().is_empty(), "{:?}", r.names());
}

#[test]
fn books_must_be_private_and_apart_from_the_workspace() {
    use std::os::unix::fs::PermissionsExt;
    let Some(r) = room() else { return };
    let open = |dir: &Path| Place::open(&r.ws, dir);
    for bad in [r.ws.join("books"), r.ws.clone(), r.home.join(".agent")] {
        assert!(matches!(open(&bad), Err(PlaceError::HoldsBooks)), "{bad:?}");
    }
    let shared = r.root.join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&r.home, r.root.join("link")).unwrap();
    for bad in ["shared", "link"] {
        assert!(
            matches!(open(&r.root.join(bad)), Err(PlaceError::NotOurs)),
            "{bad}"
        );
    }
}
