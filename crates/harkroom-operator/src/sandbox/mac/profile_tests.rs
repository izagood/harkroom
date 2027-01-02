//! 진짜 `sandbox-exec` 로 도는 시험.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use harkroom_proto::protected_names::PROTECTED_LITERALS;

use super::procs::Mark;
use super::profile::{Profile, ProfileError};

pub(super) struct Room {
    root: PathBuf,
    home: PathBuf,
    ws: PathBuf,
    pub(super) scratch: PathBuf,
    pub(super) mark: Mark,
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 이 기기의 개발 도구. `/usr/bin` 의 git 은 이것을 찾아 부르는 껍데기라 PATH 앞에 둔다.
fn developer() -> PathBuf {
    let out = Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .output()
        .unwrap();
    std::fs::canonicalize(String::from_utf8(out.stdout).unwrap().trim()).unwrap()
}

/// 가짜 홈 안에 작업 폴더가 있는 방. 작업 폴더에는 저장소가 하나 있다.
pub(super) fn room() -> Room {
    let mut raw = [0u8; 8];
    harkroom_os::rand::fill(&mut raw).unwrap();
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let root = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("box+test.{name}"));
    let home = root.join("home");
    std::fs::create_dir_all(&root).unwrap();
    let r = Room {
        ws: home.join(".agent/ws"),
        scratch: root.join("scratch"),
        home,
        mark: Mark::new(&root).unwrap(),
        root,
    };
    for d in [r.ws.clone(), r.scratch.join("home"), r.scratch.join("tmp")] {
        std::fs::create_dir_all(d).unwrap();
    }
    r.outside("git init -q . && git init -q sub");
    r
}

impl Room {
    fn profile(&self, read_only: bool) -> String {
        Profile {
            workspace: &self.ws,
            scratch: &self.scratch,
            home: &self.home,
            read_only,
            tools: &[developer()],
            mark: &self.mark,
        }
        .text()
        .unwrap()
    }

    fn command(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env(
                "PATH",
                format!(
                    "{}/usr/bin:/usr/bin:/bin:/usr/sbin:/sbin",
                    developer().display()
                ),
            )
            .env("HOME", self.scratch.join("home"))
            .env("TMPDIR", self.scratch.join("tmp"))
            .envs(["AUTHOR", "COMMITTER"].map(|w| (format!("GIT_{w}_NAME"), "box")))
            .envs(["AUTHOR", "COMMITTER"].map(|w| (format!("GIT_{w}_EMAIL"), "box@example.com")))
            .current_dir(&self.ws)
            .stdin(Stdio::null());
        c
    }

    fn outside(&self, script: &str) {
        let ok = self.command("/bin/bash").args(["-c", script]).status();
        assert!(ok.unwrap().success(), "{script}");
    }

    pub(super) fn boxed(&self, read_only: bool, script: &str) -> Command {
        let mut c = self.command("/usr/bin/sandbox-exec");
        c.args(["-p", &self.profile(read_only), "/bin/bash", "-c", script]);
        c
    }

    fn run(&self, read_only: bool, script: &str) -> (bool, String) {
        let out = self.boxed(read_only, script).output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }

    fn works(&self, script: &str) -> String {
        let (ok, text) = self.run(false, script);
        assert!(ok, "{script}: {text}");
        text
    }

    fn fails(&self, script: &str) {
        let (ok, text) = self.run(false, script);
        assert!(!ok, "{script}: {text}");
    }
}

#[test]
fn work_happens_in_the_folder() {
    let r = room();
    r.works("echo a > a && mkdir d && mv a d/b && cat d/b && rm -r d");
    r.works("echo a > \"$TMPDIR/a\" && echo b > ~/b && cat \"$TMPDIR/a\" ~/b");
    r.works("echo 'echo ran' > t && chmod +x t && ./t");
}

#[test]
fn the_rest_of_the_home_and_machine_is_not_there() {
    let r = room();
    std::fs::write(r.home.join(".secret"), "x").unwrap();
    let home = r.home.display();
    for c in [
        format!("cat {home}/.secret"),
        format!("ls {home}"),
        format!("stat {home}/.secret"),
        format!("echo x > {home}/new"),
        format!("ln {home}/.secret s"),
        format!("ln -s {home}/.secret l && cat l"),
        "ls /Users".into(),
        "ls /private/tmp".into(),
        "cat /private/etc/passwd".into(),
    ] {
        r.fails(&c);
    }
}

#[test]
fn protected_names_cannot_be_made_changed_or_moved_in() {
    let r = room();
    std::fs::write(r.ws.join("CLAUDE.md"), "keep").unwrap();
    std::fs::create_dir(r.ws.join(".claude")).unwrap();
    std::fs::write(r.ws.join(".claude/settings.json"), "keep").unwrap();
    for (name, is_dir) in PROTECTED_LITERALS {
        for n in [
            name.to_string(),
            name.to_uppercase(),
            name.replace('s', "\u{17f}"),
            name.replace('k', "\u{212a}"),
        ] {
            r.fails(&format!("echo x > '{n}'"));
            r.fails(&format!("echo x > y && mv y '{n}' && test ! -e y"));
            r.fails(&format!("ln -s /bin '{n}'"));
            if *is_dir {
                r.fails(&format!("mkdir '{n}'"));
                r.fails(&format!("mkdir -p '{n}' && echo x > '{n}/x'"));
            }
        }
    }
    for c in [
        "rm CLAUDE.md",
        "mv CLAUDE.md other",
        "ln CLAUDE.md other && echo x > other",
        "ln -s CLAUDE.md s && echo x > s",
        "chmod 777 CLAUDE.md",
        "echo x > .claude/settings.json",
        "mv .claude other",
    ] {
        r.fails(c);
    }
    assert_eq!(r.works("cat CLAUDE.md .claude/settings.json"), "keepkeep");
    // 이름이 비슷할 뿐인 것은 그대로 쓴다.
    r.works("echo x > AGENTS.md.txt && echo x > xclaude.md && mkdir -p d && echo x > d/notes.md");
}

#[test]
fn git_works_but_its_settings_stay() {
    let r = room();
    r.works("echo a > a && git add a && git commit -qm one && git status && git gc -q");
    r.works("cd sub && echo a > a && git add a && git commit -qm one && git branch config");
    r.works("git checkout -qb x && echo b > a && git commit -qam two && git rebase -q --force-rebase HEAD~1");
    r.outside("mkdir -p .git/modules/m/hooks && touch .git/modules/m/config");
    for g in [".git", "sub/.git", ".git/modules/m", "SUB/.GIT"] {
        for c in [
            format!("echo x >> {g}/config"),
            format!("rm {g}/config"),
            format!("echo x > n && mv n {g}/config"),
            format!("echo x > {g}/config.worktree"),
            format!("echo x > {g}/commondir"),
            format!("echo x > {g}/hooks/pre-commit"),
            format!("mv {g}/hooks h"),
            format!("mv {g} away"),
            format!("ln {g}/config c && echo x > c"),
        ] {
            r.fails(&c);
        }
    }
    r.fails("git config user.name x");
    r.fails("mkdir new && cd new && git init -q");
    r.fails("mkdir w && echo 'gitdir: ../other' > w/.git");
    r.fails("mv .git/modules away");
    // 위 폴더의 이름이 바뀌어도 그대로다.
    r.fails("mv sub moved && echo x >> moved/.git/config");
}

#[test]
fn git_settings_stay_in_the_scratch_folder_too() {
    let r = room();
    r.outside("git init -q \"$TMPDIR/t\"");
    for c in [
        "git init -q \"$TMPDIR/new\"",
        "git init -q ~/new",
        "git clone -q . \"$TMPDIR/new\"",
        "mkdir \"$TMPDIR/.GIT\"",
        "mkdir g && mv g \"$TMPDIR/.git\"",
        "echo 'gitdir: x' > \"$TMPDIR/.git\"",
        "echo x >> \"$TMPDIR/t/.git/config\"",
        "echo x > \"$TMPDIR/t/.git/hooks/h\"",
        "mv \"$TMPDIR/t/.git\" \"$TMPDIR/g\"",
        "ln \"$TMPDIR/t/.git/config\" c",
    ] {
        r.fails(c);
    }
    // 저장소를 폴더째 옮겨도 설정은 그대로다.
    r.works("mv sub \"$TMPDIR/sub\"");
    for c in [
        "echo x >> \"$TMPDIR/sub/.git/config\"",
        "echo x > \"$TMPDIR/sub/.git/hooks/h\"",
        "cd \"$TMPDIR/sub\" && git config user.name x",
    ] {
        r.fails(c);
    }
    r.works("cd \"$TMPDIR/sub\" && echo a > a && git add a && git commit -qm one");
    r.works("mv \"$TMPDIR/sub\" sub && git -C sub status");
}

#[test]
fn nothing_new_appears_where_git_keeps_submodules_and_worktrees() {
    let r = room();
    r.fails("mkdir .git/modules");
    r.fails("mkdir -p m/x && mv m .git/modules");
    r.fails("ln -s ../m .git/modules");
    r.outside(
        "rm -r m && git -C sub commit -q --allow-empty -m one && \
         git -c protocol.file.allow=always submodule --quiet add \"$PWD/sub\" m && git commit -qm two && \
         git worktree add -q wt && mkdir -p .git/modules/group",
    );
    for d in [
        ".git/modules",
        ".git/worktrees",
        ".git/modules/group",
        ".GIT/MODULES",
    ] {
        for c in [
            format!("mkdir {d}/new"),
            format!("mkdir -p x && echo x > x/config && mv x {d}/new"),
            format!("ln -s /bin {d}/new"),
            format!("ln -s /bin y; mv y {d}/new"),
            format!("cp -cR sub {d}/new"),
        ] {
            r.fails(&c);
        }
    }
    for n in [
        "rebase-merge",
        "group/rebase-apply",
        "group/sequencer",
        "logs/x",
    ] {
        r.fails(&format!("mkdir -p .git/modules/{n}"));
    }
    r.outside("mkdir .git/modules/logs");
    r.fails("mkdir .git/modules/logs/x");
    // 있던 것에서는 git 이 그대로 일한다.
    for d in ["m", "wt"] {
        r.works(&format!(
            "cd {d} && git checkout -qb feat/{d} && echo a > a && git add a && git commit -qm one && \
             echo b > a && git commit -qam two && echo c > a && git stash -q && git stash pop -q && \
             git commit -qam three && git gc -q"
        ));
    }
    let rebase = "git rebase -q --force-rebase HEAD~1";
    r.works(&format!("cd wt && {rebase}"));
    r.fails(&format!("cd m && {rebase}"));
}

#[test]
fn a_read_only_box_changes_nothing() {
    let r = room();
    std::fs::write(r.ws.join("a"), "a").unwrap();
    assert_eq!(r.run(true, "cat a"), (true, "a".into()));
    for c in ["echo x > a", "echo x > b", "rm a", "mkdir d"] {
        assert!(!r.run(true, c).0, "{c}");
    }
}

#[test]
fn the_network_and_outside_sockets_are_closed() {
    let r = room();
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = tcp.local_addr().unwrap().port();
    let outside = r.home.join("s");
    let _unix = std::os::unix::net::UnixListener::bind(&outside).unwrap();
    r.outside(&format!("exec 3<>/dev/tcp/127.0.0.1/{port}"));
    r.fails(&format!("exec 3<>/dev/tcp/127.0.0.1/{port}"));
    r.fails(&format!("nc -z -w 2 127.0.0.1 {port}"));
    r.fails("nc -zu -w 2 192.0.2.1 53 && echo sent");
    r.fails("nc -l 127.0.0.1 0 & sleep 0.3; kill %1");
    let connect = format!(
        "perl -MIO::Socket::UNIX -e 'exit !IO::Socket::UNIX->new(Peer => shift)' '{}'",
        outside.display()
    );
    r.outside(&connect);
    r.fails(&connect);
    // 상자 안의 것끼리는 된다.
    r.works("cd \"$TMPDIR\" && (nc -lU s > got & echo hi | nc -w 1 -U s || (sleep 0.5; echo hi | nc -w 1 -U s); wait; grep -q hi got)");
}

#[test]
fn nothing_about_other_processes_is_visible() {
    let r = room();
    let me = std::process::id();
    for c in [
        format!("kill -0 {me}"),
        format!("kill -9 {me}"),
        "/bin/ps -p 1".into(),
        "pgrep -a -x launchd".into(),
        "sysctl -n kern.boottime".into(),
        // 이름 하나만 열려도 드러난다.
        "uptime | grep ' up '".into(),
        "sudo -n true".into(),
    ] {
        r.fails(&c);
    }
    r.outside(&format!(
        "kill -0 {me} && pgrep -a -x launchd && sysctl -n kern.boottime && uptime | grep ' up '"
    ));
    r.works("sleep 5 & kill $!");
}

#[test]
fn services_of_the_machine_are_closed() {
    let r = room();
    for c in [
        "launchctl print-disabled system",
        "launchctl setenv HARKROOM_BOX_TEST 1",
        "open -a TextEdit",
        "security list-keychains",
        "osascript -e 'tell application \"Finder\" to count windows'",
        "echo x | pbcopy",
    ] {
        r.fails(c);
    }
}

#[test]
fn folders_that_would_open_too_much_are_refused() {
    let r = room();
    let text = |ws: &Path, scratch: &Path, tools: &[PathBuf]| {
        Profile {
            workspace: ws,
            scratch,
            home: &r.home,
            read_only: false,
            tools,
            mark: &r.mark,
        }
        .text()
        .map(|_| ())
    };
    assert_eq!(text(&r.ws, &r.scratch, &[]), Ok(()));
    let quoted = r.home.join("a\"b");
    std::fs::create_dir(&quoted).unwrap();
    for ws in [
        &r.home,
        &r.root,
        Path::new("/"),
        Path::new("/usr/bin"),
        &quoted,
    ] {
        assert_eq!(text(ws, &r.scratch, &[]), Err(ProfileError::Workspace));
    }
    for s in [&r.ws, &r.home, &r.root, &r.ws.join("sub")] {
        assert_eq!(text(&r.ws, s, &[]), Err(ProfileError::Scratch));
    }
    for t in [r.home.join(".ssh"), r.home.clone(), r.home.join(".cargo")] {
        std::fs::create_dir_all(&t).unwrap();
        assert_eq!(
            text(&r.ws, &r.scratch, std::slice::from_ref(&t)),
            Err(ProfileError::Tool(t))
        );
    }
    let inside = Profile {
        workspace: &r.ws,
        scratch: &r.scratch,
        home: &r.home,
        read_only: false,
        tools: &[],
        mark: &Mark::new(&r.ws).unwrap(),
    };
    assert_eq!(inside.text(), Err(ProfileError::Mark));
    let bin = r.home.join(".cargo/bin");
    std::fs::create_dir_all(&bin).unwrap();
    assert_eq!(text(&r.ws, &r.scratch, &[bin]), Ok(()));
}

#[test]
fn a_box_has_its_own_terminal_and_no_other() {
    let r = room();
    let (mut main, mut other) = (0, 0);
    let mut name = [0 as libc::c_char; 128];
    // SAFETY: 살아 있는 지역 값들이고, 이름은 이 크기보다 짧다.
    let ok = unsafe {
        libc::openpty(
            &mut main,
            &mut other,
            name.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(ok, 0);
    // SAFETY: 방금 받은, NUL 로 끝나는 글자다.
    let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
        .to_str()
        .unwrap();
    r.outside(&format!("echo x > {name}"));
    r.fails(&format!("echo x > {name}"));
    r.fails(&format!("cat < {name}"));
    let text = r.works("script -q /dev/null /bin/sh -c 'tty; echo in'");
    assert!(text.contains("/dev/ttys") && text.contains("in"), "{text}");
    // SAFETY: 위에서 연 번호들이다.
    unsafe { (libc::close(main), libc::close(other)) };
}
