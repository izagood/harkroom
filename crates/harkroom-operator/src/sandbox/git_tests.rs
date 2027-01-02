//! 읽기용 git 을 진짜 `bwrap` 으로 돌리는 시험.

use std::collections::{HashMap, HashSet};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::git::{self, GitError, LIMIT};
use super::tests::{Room, room};
use crate::workspace_cleanup::ports::GitPorts;
use crate::workspace_cleanup::scan::{self, BOX_FAILED, ScanDeps};
use crate::workspace_cleanup::{CleanupItem, CleanupKind, CleanupPorts, CleanupPr, PrState};

pub(super) fn out(dir: &Path, a: &[&str]) -> String {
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
pub(super) fn repo(at: &Path, title: &str) -> PathBuf {
    std::fs::create_dir_all(at.join("sub")).unwrap();
    out(at, &["init", "-q", "-b", "main"]);
    std::fs::write(at.join("sub/a"), "a").unwrap();
    out(at, &["add", "."]);
    out(at, &["commit", "-qm", title]);
    at.to_path_buf()
}

pub(super) fn worktree(of: &Path, at: &Path, branch: &str) -> PathBuf {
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

fn swap(a: &Path, b: &Path) {
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    let (a, b) = (c(a), c(b));
    // SAFETY: NUL 로 끝나는 경로 둘이다.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    assert_eq!(r, 0, "{}", std::io::Error::last_os_error());
}

/// 뜨는 동안 이름이 계속 바뀌어도 읽히는 것은 연 저장소이거나, 아무것도 아니다.
#[test]
fn names_that_keep_changing_do_not_change_what_is_read() {
    let Some(r) = room() else { return };
    let other = repo(&r.root.join("other"), "theirs");
    let mine = repo(&r.root.join("mine"), "mine");
    std::fs::create_dir(r.root.join("far")).unwrap();
    worktree(&other, &r.root.join("far/wt"), "b");
    let wt = worktree(&mine, &r.root.join("wt"), "b");
    let a = TITLE.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    for dir in [&mine, &wt] {
        let mut read = 0;
        for _ in 0..60 {
            let found = git::find(dir).unwrap();
            let stop = AtomicBool::new(false);
            let got = std::thread::scope(|s| {
                s.spawn(|| {
                    while !stop.load(Ordering::SeqCst) {
                        swap(&mine, &other);
                        swap(&mine, &other);
                    }
                });
                let got = git::read_repo(found, &a, &[], LIMIT);
                stop.store(true, Ordering::SeqCst);
                got
            });
            if let Ok(s) = got {
                let text = String::from_utf8(s.stdout).unwrap();
                assert!(text.is_empty() || text == "mine\n", "{dir:?}: {text}");
                read += usize::from(!text.is_empty());
            }
        }
        assert!(read > 0, "{dir:?}");
    }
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
    // 이 프로세스가 물려받은 것처럼, 자식에게 넘어가는 fd 하나를 열어 둔다.
    let null = std::fs::File::open("/dev/null").unwrap();
    // SAFETY: 살아 있는 fd 를 베끼고, 아래에서 한 번 닫는다.
    let given = unsafe { libc::fcntl(null.as_raw_fd(), libc::F_DUPFD, 100) };
    assert!(given >= 100);
    let text = sh(&main, "exec /usr/bin/ls -l /proc/self/fd | grep -e '->'");
    // SAFETY: 위에서 연 것이고 다른 주인이 없다.
    unsafe { libc::close(given) };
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

pub(super) fn fifo(p: &Path) {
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

pub(super) fn ports(r: &Room, boxed: fn() -> bool) -> GitPorts {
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

/// `filter` 속성이 걸린 저장소와 worktree, 그 worktree 를 지우는 항목, 그 `filter` 를 정한 설정.
pub(super) fn filtered(r: &Room) -> (PathBuf, PathBuf, CleanupItem, String) {
    let main = repo(&r.root.join("main"), "mine");
    std::fs::write(main.join(".gitattributes"), "* filter=x\n").unwrap();
    out(&main, &["add", "."]);
    out(&main, &["commit", "-qm", "attributes"]);
    let wt = worktree(&main, &r.root.join("wt"), "b");
    let ran = r.root.join("ran");
    let body = format!("[filter \"x\"]\n\tclean = touch {}; cat\n", ran.display());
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
    (main, wt, item, body)
}

/// 다른 파일을 부르는 설정은 샌드박스에서 보이는 것까지만 읽힌다. 밖에서 읽을 때는 그 안의 `filter` 도 보고 남긴다.
#[test]
fn a_config_that_names_other_files_runs_nothing() {
    let Some(r) = room() else { return };
    let (main, wt, item, body) = filtered(&r);
    std::fs::write(main.join("shared.cfg"), &body).unwrap();
    std::fs::write(r.root.join("far.cfg"), &body).unwrap();
    let config = main.join(".git/config");
    let before = std::fs::read_to_string(&config).unwrap();
    let far = r.root.join("far.cfg");
    let far = far.to_str().unwrap();
    for boxed in [(|| false) as fn() -> bool, || true] {
        let p = ports(&r, boxed);
        assert_eq!(p.check(&item, &HashSet::new()), None);
        for (section, path) in [
            ("include", "../shared.cfg"),
            ("include", far),
            ("includeIf \"gitdir:/**\"", far),
        ] {
            std::fs::write(&config, format!("{before}[{section}]\n\tpath = {path}\n")).unwrap();
            let got = p.check(&item, &HashSet::new());
            assert_eq!(got.is_none(), boxed(), "{section} {path}");
            assert_eq!(scan::only_rebuildable_ignored(&p.deps, &item.path), boxed());
        }
        // `.git` 안의 것은 샌드박스에서도 보인다.
        std::fs::write(main.join(".git/near.cfg"), &body).unwrap();
        std::fs::write(&config, format!("{before}[include]\n\tpath = near.cfg\n")).unwrap();
        assert!(p.check(&item, &HashSet::new()).is_some());
        std::fs::write(&config, &before).unwrap();
    }
    std::fs::write(&config, format!("{before}[include]\n\tpath = {far}\n")).unwrap();
    std::fs::write(wt.join("sub/a"), "a").unwrap();
    let p = ports(&r, || true);
    assert_eq!(p.check(&item, &HashSet::new()), None);
    p.remove(&item).unwrap();
    assert!(!wt.exists());
    assert!(!r.root.join("ran").exists());
}

/// 설정 파일이 링크여도 샌드박스에서는 안에 보이는 것만 읽힌다. 파일도 링크도 아니면 남긴다.
#[test]
fn a_config_that_is_a_link_runs_nothing() {
    let Some(r) = room() else { return };
    let (main, wt, item, body) = filtered(&r);
    out(&main, &["config", "extensions.worktreeConfig", "true"]);
    let store = main.join(".git");
    let config = store.join("config");
    let before = std::fs::read_to_string(&config).unwrap();
    let far = r.root.join("far.cfg");
    for to in [&far, &main.join("shared.cfg")] {
        std::fs::write(to, format!("{before}{body}")).unwrap();
    }
    let own = store.join("worktrees/wt/config.worktree");
    for boxed in [(|| false) as fn() -> bool, || true] {
        let p = ports(&r, boxed);
        assert_eq!(p.check(&item, &HashSet::new()), None);
        let kept = |what: &str| {
            let got = p.check(&item, &HashSet::new());
            assert_eq!(got.is_none(), boxed(), "{what}");
            assert_eq!(scan::only_rebuildable_ignored(&p.deps, &item.path), boxed());
        };
        for to in [far.as_path(), Path::new("../shared.cfg")] {
            std::fs::remove_file(&config).unwrap();
            symlink(to, &config).unwrap();
            kept("config");
            std::fs::remove_file(&config).unwrap();
            std::fs::write(&config, &before).unwrap();
        }
        symlink(&far, &own).unwrap();
        kept("config.worktree");
        std::fs::remove_file(&own).unwrap();
        // 보통 파일이면 있어도 된다.
        std::fs::write(&own, "[core]\n\tbare = false\n").unwrap();
        assert_eq!(p.check(&item, &HashSet::new()), None);
        std::fs::remove_file(&own).unwrap();
    }
    let p = ports(&r, || true);
    for f in [&config, &store.join("config.worktree"), &own] {
        fifo(f);
        assert!(p.check(&item, &HashSet::new()).is_some(), "{f:?}");
        std::fs::remove_file(f).unwrap();
        std::fs::write(&config, &before).unwrap();
    }
    std::fs::remove_file(&config).unwrap();
    symlink(&far, &config).unwrap();
    symlink(&far, store.join("config.worktree")).unwrap();
    std::fs::write(wt.join("sub/a"), "a").unwrap();
    assert_eq!(p.check(&item, &HashSet::new()), None);
    p.remove(&item).unwrap();
    assert!(!wt.exists());
    assert!(!r.root.join("ran").exists());
}

/// worktree 의 `commondir` 가 `git worktree add` 가 적은 그대로가 아니면 읽지 않고, 청소기도 남긴다.
#[test]
fn a_worktree_with_another_common_folder_is_kept() {
    let Some(r) = room() else { return };
    let (main, wt, item, body) = filtered(&r);
    let store = main.join(".git");
    let entry = store.join("worktrees/wt");
    let common = entry.join("commondir");
    let config = std::fs::read_to_string(store.join("config")).unwrap();
    let far = r.root.join("far.cfg");
    std::fs::write(&far, format!("{config}{body}")).unwrap();
    for at in [store.join("alt"), entry.join("alt")] {
        std::fs::create_dir_all(at.join("a/b/c")).unwrap();
        std::fs::copy(store.join("HEAD"), at.join("HEAD")).unwrap();
        for name in ["objects", "refs"] {
            symlink(store.join(name), at.join(name)).unwrap();
        }
        symlink(&far, at.join("config")).unwrap();
    }
    symlink("../../alt/a/b/c", entry.join("hop")).unwrap();
    let ran = r.root.join("ran");
    for boxed in [(|| true) as fn() -> bool, || false] {
        let p = ports(&r, boxed);
        for to in ["../../alt", "alt", "hop/../../.."] {
            std::fs::write(&common, format!("{to}\n")).unwrap();
            std::fs::write(wt.join("sub/a"), "a").unwrap();
            let got = p.check(&item, &HashSet::new());
            if got.is_none() {
                let _ = p.remove(&item);
            }
            // 지우기의 답과 따로 본다.
            assert!(!ran.exists(), "{} {to}", boxed());
            assert!(got.is_some(), "{} {to}", boxed());
        }
    }
    let same = store.display().to_string();
    for to in ["../../", "./../..", "../..\n\n", "", &same] {
        std::fs::write(&common, to).unwrap();
        refused(&wt);
    }
    std::fs::remove_file(&common).unwrap();
    refused(&wt);
    std::fs::write(entry.join("same"), "../..\n").unwrap();
    symlink("same", &common).unwrap();
    refused(&wt);
    std::fs::remove_file(&common).unwrap();
    std::fs::write(&common, "../..\n").unwrap();
    let p = ports(&r, || true);
    assert_eq!(p.check(&item, &HashSet::new()), None);
    p.remove(&item).unwrap();
    assert!(!wt.exists() && !ran.exists());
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

/// 새 폴더를 만드는 git 은 그 폴더에만 쓰고, 원본은 `.git` 만 읽는다.
#[test]
fn a_new_folder_is_the_only_place_that_is_written() {
    let Some(r) = room() else { return };
    let main = repo(&r.root.join("main"), "mine");
    std::fs::write(main.join("secret"), "FAKE-SECRET").unwrap();
    let new = r.root.join("new");
    std::fs::create_dir(&new).unwrap();
    let go = |from: Option<&Path>, a: &[&str]| {
        let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        git::build(&new, from, &a, LIMIT)
    };
    assert_eq!(go(None, &["init", "-q"]).unwrap().code, 0);
    let store = main.join(".git");
    let from = store.to_str().unwrap();
    let fetch = ["fetch", "-q", "--no-write-fetch-head", from, "main:got"];
    // 원본을 주지 않으면 보이지 않는다.
    assert_ne!(go(None, &fetch).unwrap().code, 0);
    let before = std::fs::read(store.join("HEAD")).unwrap();
    let said = go(Some(&main), &fetch).unwrap();
    assert_eq!(said.code, 0, "{}", String::from_utf8_lossy(&said.stderr));
    assert_eq!(out(&new, &["log", "-1", "--format=%s", "got"]), "mine");
    let script = format!(
        "alias.x=!cat {0}/main/secret; for f in {0}/main/x {0}/main/.git/HEAD {0}/main/.git/x {0}/x; \
         do echo bad >>$f; done; echo ok >{0}/new/mark",
        r.root.display()
    );
    let said = go(Some(&main), &["-c", &script, "x"]).unwrap();
    assert!(!String::from_utf8_lossy(&said.stdout).contains("FAKE-SECRET"));
    assert!(new.join("mark").exists());
    assert!(!main.join("x").exists() && !store.join("x").exists() && !r.root.join("x").exists());
    assert_eq!(std::fs::read(store.join("HEAD")).unwrap(), before);
    // 링크로 적은 폴더와 원본 안의 폴더는 받지 않는다.
    symlink(&new, r.root.join("alias")).unwrap();
    let a = ["status".to_string()];
    assert!(git::build(&r.root.join("alias"), None, &a, LIMIT).is_err());
    let inside = store.join("objects");
    let got = git::build(&inside, Some(&main), &a, LIMIT);
    assert!(matches!(got, Err(GitError::Refused)));
}

#[test]
fn what_git_says_is_marked_line_by_line_and_cut() {
    assert_eq!(
        git::log_lines(b"fatal: a\n[x] b\r\tc\x1b[0m\n\n"),
        "git: fatal: a\ngit: [x] b\ngit: ?c?[0m\n"
    );
    assert_eq!(git::log_lines(b""), "");
    let long = [&vec![b'a'; 2 * git::MAX_LOG][..], b"\nlast\n"].concat();
    let said = git::log_lines(&long);
    assert!(said.ends_with("a\ngit: last\n") && said.len() < git::MAX_LOG + 20);
}

/// 하네스가 부르는 것처럼 이 시험 프로그램을 `dir` 에서 다시 띄운다. 기다리지 않는 표준 입력은 열어 둔다.
fn here(dir: &Path, args: &[&str], stdin: Option<&str>) -> (i32, String) {
    use std::io::{Read, Write};
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "sandbox::git_tests::here_child", "--nocapture"])
        .args(["--test-threads", "1"])
        .env("HK_HERE_ARGS", args.join("\n"))
        .env("GIT_DIR", "/nowhere")
        .env("HARKROOM_TURN_KEY", "turn-key-value")
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut input = c.stdin.take();
    if let Some(s) = stdin {
        input.take().unwrap().write_all(s.as_bytes()).unwrap();
    }
    let mut out = String::new();
    c.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    let code = c.wait().unwrap().code().unwrap();
    drop(input);
    (code, out)
}

/// 혼자 돌면 아무것도 하지 않는다.
#[test]
fn here_child() {
    let Ok(args) = std::env::var("HK_HERE_ARGS") else {
        return;
    };
    std::process::exit(git::here_main(args.split('\n').map(Into::into).collect()));
}

#[test]
fn a_harness_reads_the_folder_it_stands_in() {
    let Some(r) = room() else { return };
    let mine = repo(&r.home.join("mine"), "mine title");
    let other = repo(&r.home.join("other"), "other title");
    let tree = worktree(&mine, &r.home.join("tree"), "side");
    for dir in [&mine, &mine.join("sub"), &tree] {
        let (code, text) = here(dir, TITLE, None);
        assert!(code == 0 && text.contains("mine title"), "{text}");
    }
    let (_, text) = here(&mine, &["rev-parse", "--show-toplevel"], None);
    assert!(text.contains(mine.to_str().unwrap()), "{text}");
    let (code, text) = here(
        &mine,
        &["check-ignore", "--stdin", "-v", "-n"],
        Some("sub/a\n"),
    );
    assert!(code == 1 && text.contains("sub/a"), "{code} {text}");
    // 다른 저장소를 가리켜도 보이지 않는다.
    let git_dir = format!("--git-dir={}/.git", other.display());
    for a in [vec!["-C", other.to_str().unwrap()], vec![git_dir.as_str()]] {
        let (code, text) = here(&mine, &[a.as_slice(), TITLE].concat(), None);
        assert!(code != 0 && !text.contains("other title"), "{text}");
    }
    assert_eq!(here(&r.home, TITLE, None).0, 128);
    std::fs::create_dir(r.home.join("fake")).unwrap();
    symlink(other.join(".git"), r.home.join("fake/.git")).unwrap();
    let (code, text) = here(&r.home.join("fake"), TITLE, None);
    assert!(code == BOX_FAILED && !text.contains("title"), "{text}");
}

#[test]
fn a_harness_cannot_add_a_worktree_and_leaves_nothing() {
    let Some(r) = room() else { return };
    let mine = repo(&r.home.join("mine"), "mine title");
    let before = out(&mine, &["status", "--porcelain", "--ignored"]);
    let at = mine.join(".claude/worktrees/x");
    for at in [at.as_path(), &r.home.join("beside")] {
        let (code, text) = here(
            &mine,
            &["worktree", "add", "-b", "x", at.to_str().unwrap()],
            None,
        );
        assert_ne!(code, 0, "{text}");
        assert!(!at.exists());
    }
    assert!(!mine.join(".git/worktrees").exists());
    assert_eq!(out(&mine, &["branch", "--list", "x"]), "");
    assert_eq!(out(&mine, &["status", "--porcelain", "--ignored"]), before);
}

#[test]
fn what_a_harness_holds_is_not_inside() {
    let Some(r) = room() else { return };
    let mine = repo(&r.home.join("mine"), "mine title");
    // 저장소의 설정이 부르는 명령이 안에서 보는 것을 적게 한다.
    let look = "cat /proc/*/environ 2>/dev/null | tr '\\0' '\\n'; echo looked; ls /proc/self/fd";
    out(&mine, &["config", "alias.look", &format!("!{look}")]);
    let (code, text) = here(&mine, &["look"], None);
    assert!(code == 0 && text.contains("looked"), "{code} {text}");
    assert!(!text.contains("turn-key-value"), "{text}");
}
