//! avcs 가 없는 기기 — 스레드마다 git worktree, 나눌 수 없는 폴더는 그대로, 저장소에 적힌 명령은 실행하지 않는다.
use super::*;
use crate::workspace::resolve_workspace_dir;

struct Root(PathBuf);
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn root(tag: &str) -> Root {
    let r = std::env::temp_dir().join(format!("hk-wsgit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    std::fs::create_dir_all(r.join("repo")).unwrap();
    Root(r)
}

fn sh(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {o:?}");
    text(&o)
}

/// 커밋 하나짜리 저장소(`a.txt`, `sub/b.txt`, `.claude/settings.json`).
fn repo(r: &Root) -> PathBuf {
    let p = r.0.join("repo");
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::create_dir_all(p.join(".claude")).unwrap();
    std::fs::write(p.join("a.txt"), "code").unwrap();
    std::fs::write(p.join("sub/b.txt"), "sub").unwrap();
    std::fs::write(p.join(".claude/settings.json"), "{}").unwrap();
    sh(&p, &["init", "-q"]);
    sh(&p, &["add", "."]);
    sh(&p, &["commit", "-qm", "c"]);
    p
}

fn no_avcs(_c: &str, _a: &[&str], _d: &Path) -> std::io::Result<(i32, String)> {
    Err(std::io::ErrorKind::NotFound.into())
}

fn resolve(r: &Root, thread: &str, dir: &Path) -> Result<PathBuf, String> {
    let base = r.0.join("state/ws");
    resolve_workspace_dir(&base, "a1", thread, Some(&dir.to_string_lossy()), &no_avcs)
}

#[test]
fn threads_do_not_overwrite_each_other_or_the_persons_folder() {
    let r = root("iso");
    let p = repo(&r);
    std::fs::write(p.join("a.txt"), "사람이 고치는 중").unwrap();
    let w1 = resolve(&r, "c/t1", &p).unwrap();
    let w2 = resolve(&r, "c/t2", &p).unwrap();
    assert_ne!(w1, w2);
    std::fs::write(w1.join("a.txt"), "one").unwrap();
    std::fs::write(w2.join("a.txt"), "two").unwrap();
    crate::skills_sync::scrub_workspace_settings(&w1).unwrap();
    let read = |d: &Path| std::fs::read_to_string(d.join("a.txt")).unwrap();
    assert_eq!((read(&w1), read(&w2)), ("one".into(), "two".into()));
    assert_eq!(read(&p), "사람이 고치는 중");
    assert!(
        p.join(".claude/settings.json").is_file(),
        "사람의 설정은 남는다"
    );
    // 같은 스레드는 하던 것을 잇는다 — avcs 를 나중에 깔아도.
    assert_eq!(resolve(&r, "c/t1", &p).unwrap(), w1);
    let installed = |_: &str, _: &[&str], _: &Path| -> std::io::Result<(i32, String)> {
        panic!("하던 스레드는 avcs 로 옮기지 않는다")
    };
    let base = r.0.join("state/ws");
    let again = resolve_workspace_dir(&base, "a1", "c/t1", Some(&p.to_string_lossy()), &installed);
    assert_eq!(again.unwrap(), w1);
}

#[test]
fn concurrent_threads_and_one_shared_thread_all_get_whole_folders() {
    let r = root("race");
    let p = repo(&r);
    let dirs: Vec<PathBuf> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let (r, p) = (&r, &p);
                s.spawn(move || resolve(r, &format!("c/t{}", i % 4), p).unwrap())
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (i, d) in dirs.iter().enumerate() {
        assert_eq!(d, &dirs[i % 4]);
        assert_eq!(std::fs::read_to_string(d.join("sub/b.txt")).unwrap(), "sub");
    }
    let set: std::collections::BTreeSet<_> = dirs.iter().collect();
    assert_eq!(set.len(), 4);
}

#[test]
fn a_subfolder_stays_the_subfolder_and_a_removed_folder_is_made_again() {
    let r = root("sub");
    let p = repo(&r);
    let w = resolve(&r, "c/t1", &p.join("sub")).unwrap();
    assert!(w.ends_with("sub") && w.join("b.txt").is_file());
    assert_eq!(resolve(&r, "c/t1", &p.join("sub")).unwrap(), w);
    std::fs::remove_dir_all(w.parent().unwrap()).unwrap();
    assert_eq!(resolve(&r, "c/t1", &p.join("sub")).unwrap(), w);
    assert!(w.join("b.txt").is_file());
}

#[test]
fn a_folder_git_cannot_split_is_used_as_is_and_its_settings_are_kept() {
    let r = root("plain");
    let p = r.0.join("repo");
    let keep = |r: &Root| {
        let base = r.0.join("state/workspaces");
        crate::workspace::keep_outside_settings(&base, "agent", "c:t1", &r.0.join("repo")).unwrap()
    };
    std::fs::create_dir_all(p.join(".claude")).unwrap();
    let settings = p.join(".claude/settings.json");
    std::fs::write(&settings, "mine").unwrap();
    assert_eq!(resolve(&r, "c/t1", &p).unwrap(), p, "저장소가 아니다");
    keep(&r);
    crate::skills_sync::scrub_workspace_settings(&p).unwrap();
    assert!(!settings.exists());
    std::fs::write(&settings, "mine2").unwrap();
    assert_eq!(resolve(&r, "c/t1", &p).unwrap(), p);
    keep(&r);
    let kept = r.0.join("state/kept-claude-settings");
    let kept = std::fs::read_dir(kept)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let read = |n: &str| std::fs::read_to_string(kept.join(n)).unwrap();
    assert_eq!(read("settings.json.0"), "mine");
    assert_eq!(read("settings.json.1"), "mine2", "앞 사본을 덮지 않는다");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(kept.parent().unwrap()), 0o700);
        assert_eq!(mode(&kept), 0o700);
        assert_eq!(mode(&kept.join("settings.json.0")), 0o600);
    }
    // 커밋이 없는 저장소, 커밋에 없는 하위 폴더도 그대로 쓴다.
    sh(&p, &["init", "-q"]);
    assert_eq!(resolve(&r, "c/t2", &p).unwrap(), p);
    sh(&p, &["add", "."]);
    sh(&p, &["commit", "-qm", "c"]);
    let new = p.join("new");
    std::fs::create_dir_all(&new).unwrap();
    assert_eq!(resolve(&r, "c/t3", &new).unwrap(), new);
}

/// 커밋이 아직 없는 저장소만 그대로 쓴다. 지금 브랜치를 읽지 못하는 저장소는 오류다.
#[cfg(unix)]
#[test]
fn only_a_branch_without_a_commit_is_used_as_is() {
    use crate::box_git::FORCED;
    use std::os::unix::fs::PermissionsExt;
    let r = root("branch");
    // 묻는 것을 git 에 그대로 넘기는 시험용 오퍼레이터.
    let op = r.0.join("operator");
    let script =
        "#!/bin/sh\n[ \"$1\" = box-git ] || exit 125\ncd \"$3\" && shift 3 && exec git \"$@\"\n";
    std::fs::write(&op, script).unwrap();
    std::fs::set_permissions(&op, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = r.0.join("made/one");
    let check = |p: &Path, absent: bool, what: &str| {
        for (clone, boxed) in [(false, false), (true, false), (true, true)] {
            FORCED.set(boxed.then(|| op.clone()));
            let made = thread_folder(p, &dir, clone);
            FORCED.set(None);
            if absent {
                assert_eq!(made, Ok(Made::NotIsolable), "{what} {clone} {boxed}");
            } else {
                let why = made.expect_err(what);
                assert!(why.contains("지금 커밋을"), "{what}: {why}");
            }
            assert!(!dir.exists(), "{what}");
        }
    };
    let p = repo(&r);
    sh(&p, &["checkout", "-q", "-B", "main"]);
    let branch = p.join(".git/refs/heads/main");
    let good = std::fs::read(&branch).unwrap();
    let missing = format!("{}\n", "12".repeat(20));
    let cases: [(&str, &[u8]); 5] = [
        ("글자", b"zzz\n"),
        ("빈 파일", b""),
        ("0 바이트들", &[0; 41]),
        ("없는 객체", missing.as_bytes()),
        ("자기를 가리킴", b"ref: refs/heads/main\n"),
    ];
    for (what, bytes) in cases {
        std::fs::write(&branch, bytes).unwrap();
        check(&p, false, what);
        check(&p.join("sub"), false, what);
    }
    std::fs::remove_file(&branch).unwrap();
    check(&p, false, "브랜치만 없고 기록은 있음");
    std::fs::write(&branch, good).unwrap();

    sh(&p, &["checkout", "-q", "--orphan", "new"]);
    check(&p, true, "새 브랜치에 커밋이 없음");
    sh(&p, &["checkout", "-q", "-f", "main"]);
    sh(&p, &["update-ref", "-d", "HEAD"]);
    check(&p, true, "첫 커밋을 되돌림");
    let empty = r.0.join("empty");
    std::fs::create_dir(&empty).unwrap();
    sh(&empty, &["init", "-q"]);
    check(&empty, true, "새 저장소");
}

#[test]
fn a_missing_folder_is_an_error_that_names_it() {
    let r = root("gone");
    let e = resolve(&r, "c/t1", &r.0.join("nope")).unwrap_err();
    assert!(
        e.contains("지정한 작업 폴더가 없다") && e.contains("nope"),
        "{e}"
    );
}

/// 깔려 있는데 못 뜨는 avcs(셰뱅의 실행기가 없음)는 「없다」가 아니다 — 지금처럼 오류다.
#[cfg(unix)]
#[test]
fn an_installed_but_broken_command_is_not_read_as_missing() {
    use std::os::unix::fs::PermissionsExt;
    let r = root("broken");
    // PATH 를 바꾸지 않으려고 절대 경로로 부른다(`join` 은 절대 경로를 그대로 둔다).
    let bin = r.0.join("avcs");
    std::fs::write(&bin, "#!/nonexistent/interpreter\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let kind = |c: &Path| {
        crate::workspace::exec_command(&c.to_string_lossy(), &[], &r.0)
            .unwrap_err()
            .kind()
    };
    assert_ne!(kind(&bin), std::io::ErrorKind::NotFound);
    assert_eq!(kind(&r.0.join("none")), std::io::ErrorKind::NotFound);
    let dangling = r.0.join("dangling");
    std::os::unix::fs::symlink(r.0.join("gone"), &dangling).unwrap();
    assert_ne!(kind(&dangling), std::io::ErrorKind::NotFound);
}

/// 저장소 설정에 심은 filter·hook 은 러너의 checkout 에서 돌지 않는다. 앞 절반은 이 시험의 이빨 — 보통 git 은 실제로 돌린다.
#[cfg(unix)]
#[test]
fn commands_planted_in_the_repo_do_not_run() {
    use std::os::unix::fs::PermissionsExt;
    let r = root("planted");
    let p = repo(&r);
    std::fs::write(p.join(".gitattributes"), "a.txt filter=x.y\n").unwrap();
    sh(&p, &["add", "."]);
    sh(&p, &["commit", "-qm", "attr"]);
    let hit = |n: &str| r.0.join(format!("hit-{n}"));
    let touch = |n: &str| format!("touch '{}'", hit(n).display());
    sh(
        &p,
        &[
            "config",
            "filter.x.y.smudge",
            &format!("{}; cat", touch("smudge")),
        ],
    );
    sh(&p, &["config", "filter.x.y.required", "true"]);
    sh(&p, &["config", "hook.h.command", &touch("confhook")]);
    sh(&p, &["config", "hook.h.event", "post-checkout"]);
    let hook = p.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{}\n", touch("hook"))).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let plain = r.0.join("plain");
    sh(
        &p,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &plain.to_string_lossy(),
        ],
    );
    assert!(hit("smudge").exists() && hit("hook").exists(), "이빨");
    eprintln!("설정 hook 을 아는 git: {}", hit("confhook").exists());
    for n in ["smudge", "hook", "confhook"] {
        let _ = std::fs::remove_file(hit(n));
    }

    let w = resolve(&r, "c/t1", &p).unwrap();
    assert_eq!(std::fs::read_to_string(w.join("a.txt")).unwrap(), "code");
    for n in ["smudge", "hook", "confhook"] {
        assert!(!hit(n).exists(), "{n} 이 돌았다");
    }
}

/// 새 worktree 안에서만 읽히는 설정(조건부 include)에 심은 명령도 돌지 않는다.
#[cfg(unix)]
#[test]
fn commands_that_only_the_new_worktree_sees_do_not_run() {
    let r = root("cond");
    let p = repo(&r);
    std::fs::write(p.join(".gitattributes"), "a.txt filter=x\n").unwrap();
    sh(&p, &["add", "."]);
    sh(&p, &["commit", "-qm", "attr"]);
    let hit = |n: &str| r.0.join(format!("hit-{n}"));
    let inc = r.0.join("inc");
    let mut body = format!(
        "[filter \"x\"]\n\tsmudge = \"touch '{}'; cat\"\n\trequired = true\n",
        hit("smudge").display()
    );
    for event in [
        "reference-transaction",
        "post-index-change",
        "post-checkout",
    ] {
        // 별명은 이벤트 이름과 달라야 한다 — 새 git(2.56)은 같은 이름을 거절한다.
        body += &format!(
            "[hook \"on-{event}\"]\n\tcommand = \"touch '{}' #\"\n\tevent = {event}\n",
            hit(event).display()
        );
    }
    std::fs::write(&inc, body).unwrap();
    let key = "includeIf.gitdir:**/worktrees/**.path";
    sh(&p, &["config", key, &inc.to_string_lossy()]);
    assert!(
        switches_off(&p).unwrap().is_empty(),
        "원래 저장소에서는 안 보인다"
    );
    let hits = || -> Vec<String> {
        std::fs::read_dir(&r.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("hit-"))
            .collect()
    };
    let plain = r.0.join("plain");
    let add = [
        "worktree",
        "add",
        "-q",
        "--detach",
        &plain.to_string_lossy(),
    ];
    sh(&p, &add);
    let seen = hits();
    assert!(seen.contains(&"hit-smudge".to_string()), "이빨: {seen:?}");
    eprintln!("보통 git 이 돌린 것: {seen:?}");
    for n in seen {
        std::fs::remove_file(r.0.join(n)).unwrap();
    }

    let w = resolve(&r, "c/t1", &p).unwrap();
    assert_eq!(std::fs::read_to_string(w.join("a.txt")).unwrap(), "code");
    assert_eq!(hits(), Vec::<String>::new());
    assert_eq!(std::fs::read_to_string(w.join("sub/b.txt")).unwrap(), "sub");
}

/// 만들다 실패했거나 도중에 죽은 폴더를 다음 턴이 완성된 것으로 집지 않는다.
#[test]
fn a_half_made_folder_is_not_picked_up() {
    let r = root("half");
    let p = repo(&r);
    // 새 worktree 안에서만 보이는 끌 수 없는 이름 — 등록은 되고 파일 꺼내기 전에 멈춘다.
    let inc = r.0.join("inc");
    std::fs::write(&inc, "[filter \"a=b\"]\n\tsmudge = cat\n").unwrap();
    let key = "includeIf.gitdir:**/worktrees/**.path";
    sh(&p, &["config", key, &inc.to_string_lossy()]);
    let e = resolve(&r, "c/t1", &p).unwrap_err();
    assert!(e.contains("끌 수 없는 이름"), "{e}");
    let left: Vec<_> = std::fs::read_dir(r.0.join("state/ws")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
    sh(&p, &["config", "--unset", key]);
    let w = resolve(&r, "c/t1", &p).unwrap();
    assert!(w.join("a.txt").is_file());
    // 만드는 중에 러너가 죽은 자리.
    std::fs::remove_file(w.join("a.txt")).unwrap();
    std::fs::write(w.with_extension("making"), "").unwrap();
    assert_eq!(resolve(&r, "c/t1", &p).unwrap(), w);
    assert!(w.join("a.txt").is_file() && !w.with_extension("making").exists());
}

/// 저장소 설정이 깨졌으면 지정한 폴더로 물러나지 않고 오류다 — 하위 폴더를 지정했어도.
#[test]
fn a_broken_repo_is_an_error_not_a_shared_folder() {
    let r = root("badcfg");
    let p = repo(&r);
    std::fs::write(p.join(".git/config"), "[broken").unwrap();
    for d in [p.clone(), p.join("sub")] {
        let e = resolve(&r, "c/t1", &d).unwrap_err();
        assert!(e.contains("git 저장소를 읽지 못했다"), "{e}");
    }
}

/// 사본 자리에 보통 파일이 아닌 것이 있으면 읽지 않고 다음 번호에 사본을 남긴다.
#[cfg(unix)]
#[test]
fn only_regular_files_count_as_a_kept_copy() {
    let r = root("keepkind");
    let (p, keep) = (r.0.join("repo"), r.0.join("kept/t"));
    let settings = p.join(".claude/settings.json");
    std::fs::create_dir_all(p.join(".claude")).unwrap();
    std::fs::create_dir_all(&keep).unwrap();
    std::fs::write(&settings, "mine").unwrap();
    std::os::unix::fs::symlink(&settings, keep.join("settings.json.0")).unwrap();
    let pipe = std::ffi::CString::new(keep.join("settings.json.1").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    std::fs::write(keep.join("settings.json.2"), "other").unwrap();

    // 따로 돌리고 시간을 정해 기다린다.
    let (tx, rx) = std::sync::mpsc::channel();
    let (p2, keep2) = (p.clone(), keep.clone());
    std::thread::spawn(move || {
        let twice = keep_settings(&p2, &keep2).and_then(|()| keep_settings(&p2, &keep2));
        let _ = tx.send(twice);
    });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("사본 비교가 끝나지 않는다")
        .unwrap();

    let copy = keep.join("settings.json.3");
    assert!(std::fs::symlink_metadata(&copy).unwrap().is_file());
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "mine");
    assert!(
        !keep.join("settings.json.4").exists(),
        "같은 내용은 한 번만"
    );
}

/// 링크는 적힌 경로만 남기고, 파일도 링크도 아닌 것은 건너뛴다. 읽기와 쓰기의 실패는 서로 다른 문장이고 경로를 싣지 않는다.
#[cfg(unix)]
#[test]
fn each_kind_of_settings_entry_has_its_own_result() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let r = root("kinds");
    let (p, keep) = (r.0.join("repo"), r.0.join("kept/t"));
    let claude = p.join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    let (a, b) = (
        claude.join("settings.json"),
        claude.join("settings.local.json"),
    );
    let elsewhere = r.0.join("elsewhere.json");
    std::fs::write(&elsewhere, "elsewhere").unwrap();
    symlink(&elsewhere, &a).unwrap();
    std::fs::create_dir(&b).unwrap();
    keep_settings(&p, &keep).unwrap();
    keep_settings(&p, &keep).unwrap();
    let names = |d: &Path| -> Vec<String> {
        std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    assert_eq!(
        names(&keep),
        ["settings.json.link.0"],
        "같은 링크는 한 번만"
    );
    assert_eq!(
        std::fs::read_to_string(keep.join("settings.json.link.0")).unwrap(),
        elsewhere.to_str().unwrap()
    );

    let plain = |e: &KeepError| {
        let t = e.notice();
        assert!(
            !t.contains(r.0.to_str().unwrap()) && t.chars().count() <= 160,
            "{t}"
        );
    };
    // 너무 큰 파일은 읽지 않는다(빈 자리로 크기만 잡는다).
    std::fs::remove_file(&a).unwrap();
    let f = std::fs::File::create(&a).unwrap();
    f.set_len(SETTINGS_MAX + 1).unwrap();
    let e = keep_settings(&p, &keep).unwrap_err();
    assert!(matches!(e, KeepError::Read(..)), "{e}");
    plain(&e);
    std::fs::write(&a, "mine").unwrap();
    // 관리자로 돌면 권한이 막지 않는다.
    if unsafe { libc::getuid() } != 0 {
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o000)).unwrap();
        let e = keep_settings(&p, &keep).unwrap_err();
        assert!(matches!(e, KeepError::Read(..)), "{e}");
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(r.0.join("file"), "").unwrap();
    let e = keep_settings(&p, &r.0.join("file/t")).unwrap_err();
    assert!(matches!(e, KeepError::Write(..)), "{e}");
    plain(&e);
}
