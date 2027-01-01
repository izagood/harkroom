//! 읽기용 git 을 진짜 `bwrap` 으로 돌리는 시험.

use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::git::{self, GitError, LIMIT};
use super::tests::{Room, room};
use crate::workspace_cleanup::ports::GitPorts;
use crate::workspace_cleanup::scan::{self, BOX_FAILED, ScanDeps};
use crate::workspace_cleanup::{CleanupItem, CleanupKind, CleanupPorts, CleanupPr, PrState};

fn out(dir: &Path, a: &[&str]) -> String {
    let o = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(a)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(o.status.success(), "{a:?}: {o:?}");
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

/// 커밋 하나짜리 저장소. 커밋 제목이 `title` 이다.
fn repo(at: &Path, title: &str) -> PathBuf {
    std::fs::create_dir_all(at.join("sub")).unwrap();
    out(at, &["init", "-q", "-b", "main"]);
    std::fs::write(at.join("sub/a"), "a").unwrap();
    out(at, &["add", "."]);
    out(at, &["commit", "-qm", title]);
    at.to_path_buf()
}

fn worktree(of: &Path, at: &Path, branch: &str) -> PathBuf {
    out(
        of,
        &["worktree", "add", "-q", "-b", branch, at.to_str().unwrap()],
    );
    at.to_path_buf()
}

fn read(dir: &Path, a: &[&str]) -> Result<(i32, String), GitError> {
    let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
    git::read(dir, &a, &[], LIMIT).map(|s| (s.code, String::from_utf8(s.stdout).unwrap()))
}

const TITLE: &[&str] = &["log", "-1", "--format=%s"];

fn refused(dir: &Path) {
    match read(dir, TITLE) {
        Err(GitError::Refused) => {}
        other => panic!("{dir:?}: {other:?}"),
    }
}

#[test]
fn repositories_and_their_worktrees_are_read() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    let wt = worktree(&main, &r.root.join("wt"), "b");
    let inside = worktree(&main, &main.join("trees/in"), "c");
    for d in [&main, &main.join("sub"), &wt, &wt.join("sub"), &inside] {
        assert_eq!(read(d, TITLE).unwrap(), (0, "mine\n".into()), "{d:?}");
        assert_eq!(
            read(d, &["rev-parse", "--show-toplevel"]).unwrap().1,
            format!("{}\n", out(d, &["rev-parse", "--show-toplevel"]))
        );
    }
    std::fs::write(wt.join("new"), "x").unwrap();
    assert_eq!(
        read(&wt, &["status", "--porcelain"]).unwrap(),
        (0, "?? new\n".into())
    );
    // 서로를 상대 경로로 가리켜도 된다.
    std::fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
    std::fs::write(
        main.join(".git/worktrees/wt/gitdir"),
        "../../../../wt/.git\n",
    )
    .unwrap();
    assert_eq!(read(&wt, TITLE).unwrap(), (0, "mine\n".into()));
    // 저장소가 아니면 git 의 답과 같다.
    assert_eq!(read(&r.home, TITLE).unwrap().0, 128);
    let given = git::read(
        &main,
        &["rev-list", "--stdin"].map(String::from),
        b"HEAD\n",
        LIMIT,
    );
    assert_eq!(given.unwrap().stdout.len(), 41);
}

#[test]
fn a_git_entry_that_is_not_its_own_is_refused() {
    let Some(r) = room() else { return };
    let other = repo(&r.root.join("other"), "theirs");
    let other_wt = worktree(&other, &r.root.join("other-wt"), "b");
    let made = |name: &str, body: &str| {
        let d = r.root.join(name);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join(".git"), body).unwrap();
        d
    };
    let o = other.display();
    refused(&made("file", &format!("gitdir: {o}/.git\n")));
    refused(&made("up", "gitdir: ../other/.git\n"));
    refused(&made("odd", "what\n"));
    refused(&made(
        "copied",
        &std::fs::read_to_string(other_wt.join(".git")).unwrap(),
    ));
    let d = r.root.join("link");
    std::fs::create_dir(&d).unwrap();
    symlink(other.join(".git"), d.join(".git")).unwrap();
    refused(&d);
    // 본체로 가는 길에 링크가 끼었다.
    symlink(&other, r.root.join("alias")).unwrap();
    std::fs::write(
        other_wt.join(".git"),
        format!(
            "gitdir: {}/alias/.git/worktrees/other-wt\n",
            r.root.display()
        ),
    )
    .unwrap();
    refused(&other_wt);
}

#[test]
fn what_the_command_says_does_not_change_what_is_visible() {
    let Some(r) = room() else { return };
    let other = repo(&r.root.join("other"), "theirs");
    let mine = repo(&r.root.join("mine"), "mine");
    let o = other.to_str().unwrap();
    let dot = format!("--git-dir={o}/.git");
    for first in [&["-C", o][..], &[dot.as_str()]] {
        let (code, text) = read(&mine, &[first, TITLE].concat()).unwrap();
        assert!(code != 0 && !text.contains("theirs"), "{first:?} {text}");
    }
    // 저장소가 다른 곳의 객체와 설정을 가리켜도 보이지 않는다.
    std::fs::write(
        mine.join(".git/objects/info/alternates"),
        format!("{o}/.git/objects\n"),
    )
    .unwrap();
    let theirs = out(&other, &["rev-parse", "HEAD"]);
    assert_ne!(read(&mine, &["cat-file", "-e", &theirs]).unwrap().0, 0);
}

#[test]
fn the_opened_folder_is_the_one_that_is_read() {
    let Some(r) = room() else { return };
    repo(&r.root.join("other"), "theirs");
    let mine = repo(&r.root.join("mine"), "mine");
    let found = git::find(&mine).unwrap();
    std::fs::rename(&mine, r.root.join("moved")).unwrap();
    std::fs::rename(r.root.join("other"), &mine).unwrap();
    let a = TITLE.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let s = git::read_repo(found, &a, &[], LIMIT).unwrap();
    assert_eq!(s.stdout, b"mine\n");
}

fn sh(dir: &Path, c: &str) -> String {
    let end = Instant::now() + LIMIT;
    let argv = ["/bin/bash", "-c", c];
    let s = git::run_in(git::find(dir).unwrap(), &argv, &[], end).unwrap();
    String::from_utf8(s.stdout).unwrap()
}

#[test]
fn inside_there_is_no_way_out() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    let wt = worktree(&main, &r.root.join("wt"), "b");
    std::fs::write(r.root.join("secret"), "FAKE-SECRET").unwrap();
    // 시험 프로세스의 환경에 늘 있는 이름.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let text = sh(
        &wt,
        &format!(
            "cat /proc/[0-9]*/environ | tr '\\0' '\\n'; echo; \
             cat {}/secret; ls {}/main",
            r.root.display(),
            r.root.display()
        ),
    );
    assert!(!text.contains("CARGO_"), "{text}");
    assert!(
        !text.contains("FAKE-SECRET") && !text.contains("sub"),
        "{text}"
    );
    // 이 기기에서 듣는 포트에도 닿지 않는다.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let met = sh(
        &wt,
        &format!(
            "(: </dev/tcp/127.0.0.1/{port}) 2>/dev/null && echo met; (: </dev/tcp/1.1.1.1/443) 2>/dev/null && echo met; echo end"
        ),
    );
    assert_eq!(met, "end\n");
    let before = out(&main, &["rev-parse", "main", "b"]);
    let wrote = sh(
        &wt,
        &format!(
            "for f in {0}/wt/x {0}/wt/.git {0}/main/.git/x {0}/main/.git/config {0}/main/.git/refs/heads/x {0}/x; \
             do (echo bad >>$f) 2>/dev/null && echo wrote $f; done; /usr/bin/git update-ref refs/heads/z HEAD && echo wrote ref",
            r.root.display()
        ),
    );
    // 바깥 폴더 자리는 상자만의 빈 폴더라 써져도 사라진다.
    assert_eq!(
        wrote.replace(&format!("wrote {}/x\n", r.root.display()), ""),
        ""
    );
    assert!(!r.root.join("x").exists());
    assert_eq!(out(&main, &["rev-parse", "main", "b"]), before);
}

/// 명령이 볼 수 있는 fd 는 표준 셋뿐이다.
#[test]
fn no_opened_folder_is_left_to_the_command() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    let text = sh(&main, "exec /usr/bin/ls -l /proc/self/fd | grep -e '->'");
    // `/proc/` 로 시작하는 것은 `ls` 가 이 폴더를 읽느라 연 것이다.
    let extra: Vec<&str> = text
        .lines()
        .filter(|l| {
            !["0", "1", "2"]
                .iter()
                .any(|n| l.contains(&format!(" {n} -> ")))
        })
        .filter(|l| !l.contains(" -> /proc/"))
        .collect();
    assert!(text.lines().count() >= 3, "{text}");
    assert!(extra.is_empty(), "{text}");
}

fn fifo(p: &Path) {
    let _ = std::fs::remove_file(p);
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: NUL 로 끝나는 경로다.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[test]
fn a_repository_that_never_answers_ends_in_time() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    fifo(&main.join(".git/config"));
    let at = Instant::now();
    let a = TITLE.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let got = git::read(&main, &a, &[], Duration::from_secs(1));
    assert!(matches!(got, Err(GitError::TimedOut)));
    assert!(at.elapsed() < Duration::from_secs(10));
    // `.git` 자리의 것은 열다가 멈추지 않는다.
    let d = r.root.join("d");
    std::fs::create_dir(&d).unwrap();
    fifo(&d.join(".git"));
    refused(&d);
}

fn ports(r: &Room, boxed: fn() -> bool) -> GitPorts {
    GitPorts {
        deps: Arc::new(ScanDeps {
            exec: crate::local_merge::default_exec(),
            git_path: "/usr/bin/git".into(),
            gh_path: "/nonexistent".into(),
            gh_env: vec![],
            home: r.home.to_str().unwrap().into(),
            protected: vec![],
            boxed,
        }),
        deny_inside: vec![],
    }
}

#[test]
fn the_cleaner_sees_the_same_in_the_box() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    let wt = worktree(&main, &r.root.join("wt"), "b");
    let locked = worktree(&main, &r.root.join("locked"), "c");
    out(&main, &["worktree", "lock", locked.to_str().unwrap()]);
    let gone = worktree(&main, &r.root.join("gone"), "d");
    std::fs::remove_dir_all(gone).unwrap();
    std::fs::write(wt.join("ignored"), "").unwrap();
    std::fs::write(main.join(".git/info/exclude"), "ignored\n").unwrap();
    let head = out(&wt, &["rev-parse", "HEAD"]);
    let item = CleanupItem {
        repo: Some(main.to_str().unwrap().into()),
        branch: Some("b".into()),
        head_sha: Some(head.clone()),
        pr: Some(CleanupPr {
            number: 1,
            state: PrState::Merged,
            head_sha: Some(head),
        }),
        ..CleanupItem::blank(wt.to_str().unwrap(), CleanupKind::Worktree)
    };
    let look = |boxed: fn() -> bool| {
        let p = ports(&r, boxed);
        let w = wt.to_str().unwrap();
        let first = (
            scan::scan_repo(&p.deps, main.to_str().unwrap(), &HashMap::new())
                .into_iter()
                .map(|w| (w.path, w.repo, w.branch, w.head_sha))
                .collect::<Vec<_>>(),
            scan::repo_of_worktree(&p.deps, w),
            scan::last_activity_at(&p.deps, w),
            scan::only_rebuildable_ignored(&p.deps, w),
            p.removal_guard(&item),
            p.check(&item, &HashSet::new()),
        );
        std::fs::write(wt.join("new"), "").unwrap();
        let dirty = p.check(&item, &HashSet::new());
        std::fs::remove_file(wt.join("new")).unwrap();
        (first, dirty)
    };
    let plain = look(|| false);
    assert_eq!(plain.0.0.len(), 1, "{plain:?}");
    assert!(plain.0.5.is_none() && plain.1.is_some(), "{plain:?}");
    assert_eq!(look(|| true), plain);
}

/// 샌드박스로 읽어야 하는데 못 읽으면 밖의 git 을 부르지 않는다.
#[test]
fn nothing_runs_outside_when_the_box_cannot_start() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    let p = ports(&r, || true);
    let deps = ScanDeps {
        exec: Arc::new(|f: &str, a: &[String], _: &[(String, String)]| panic!("{f} {a:?}")),
        git_path: "/usr/bin/git".into(),
        gh_path: "/nonexistent".into(),
        gh_env: vec![],
        home: p.deps.home.clone(),
        protected: vec![],
        boxed: || true,
    };
    let m = main.to_str().unwrap();
    assert_eq!(deps.read(m, TITLE).code, 0);
    // 넘길 수 없는 인자라 상자를 띄우지 못한다.
    assert_eq!(deps.read(m, &["log", "a\0b"]).code, BOX_FAILED);
    // 묶을 수 없는 저장소다.
    std::fs::remove_dir_all(main.join(".git")).unwrap();
    std::fs::write(main.join(".git"), "gitdir: /nonexistent\n").unwrap();
    assert!(scan::has_runnable_git_config(&deps, m));
    assert!(scan::scan_repo(&deps, m, &HashMap::new()).is_empty());
    assert_eq!(scan::repo_of_worktree(&deps, m), None);
    assert!(!scan::only_rebuildable_ignored(&deps, m));
}
