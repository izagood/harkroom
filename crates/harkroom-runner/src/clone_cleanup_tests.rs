//! 스레드별 복제 폴더 정리 — 남길 것이 있으면 폴더·세션 레코드를 그대로 두고, 없으면 통째로 지운다.
use super::*;
use crate::cleanup_report::{DeleteOutcome, delete_thread};
use crate::session_store::{SessionRecord, SessionStore};
use std::cell::Cell;

const KEY: &str = "c/t";

struct Fx {
    top: PathBuf,
    base: PathBuf,
    root: PathBuf,
    refs: PathBuf,
    store: SessionStore,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

fn sh(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        // 기기의 설정(Windows git 의 줄바꿈 바꾸기 등)이 섞이지 않게 한다.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn age(refs: &Path, by: Duration) {
    let f = File::options().write(true).open(refs).unwrap();
    f.set_modified(SystemTime::now() - by).unwrap();
}

/// 커밋 하나를 원본에서 받아 온, 이틀 쉰 복제 폴더.
fn fx(tag: &str) -> Fx {
    let top = std::env::temp_dir().join(format!("hk-clone-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&top);
    let base = top.join("workspaces");
    let (src, root) = (top.join("src"), base.join("harkroom-a-00000000-git"));
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::create_dir_all(&root).unwrap();
    sh(&src, &["init", "-q", "-b", "main"]);
    fs::write(src.join("a.txt"), "a").unwrap();
    fs::write(src.join("sub/b.txt"), "b").unwrap();
    fs::write(src.join(".gitignore"), "skip/\n").unwrap();
    sh(&src, &["add", "."]);
    sh(&src, &["commit", "-qm", "one"]);
    sh(&root, &["init", "-q", "--template=", "-b", "main"]);
    let from = src.to_string_lossy().into_owned();
    sh(
        &root,
        &[
            "fetch",
            "-q",
            &from,
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    sh(&root, &["checkout", "-q", "--detach", "origin/main"]);
    sh(
        &root,
        &["config", "remote.origin.url", "https://example.com/r.git"],
    );
    let _ = fs::remove_file(root.join(".git/FETCH_HEAD"));
    let refs = refs_file(&root).unwrap();
    fs::create_dir_all(refs.parent().unwrap()).unwrap();
    fs::write(&refs, format!("^{}\n", sh(&root, &["rev-parse", "HEAD"]))).unwrap();
    age(&refs, IDLE * 2);
    let store = SessionStore::new(top.join("sessions.json"));
    let f = Fx {
        top,
        base,
        root,
        refs,
        store,
    };
    f.record(&f.root);
    f
}

impl Fx {
    fn record(&self, ws: &Path) {
        let rec = SessionRecord {
            workspace_dir: ws.to_str().unwrap().into(),
            session_id: None,
            harness: crate::adapter::AgentHarness::ClaudeCode,
            last_fed_seq: 0,
            turns_run: 0,
            claude_account: None,
            claude_pool: None,
            unseen_own_after_seq: None,
            canceled_by: None,
            parked: Default::default(),
            asker: None,
            sandboxed: false,
        };
        self.store.put(KEY, rec).unwrap();
    }
    fn delete(&self, busy: &dyn Fn() -> bool) -> DeleteOutcome {
        delete_thread(&self.store, &self.base, &[], KEY, busy)
    }
    /// 남겼는가 — 폴더·세션 레코드·시작 목록이 모두 그대로다.
    fn keeps(&self, why: Why) {
        assert_eq!(self.delete(&|| false), DeleteOutcome::Kept(why));
        assert!(self.root.join("a.txt").exists());
        assert!(self.store.get(KEY).is_some());
        assert!(self.refs.exists());
    }
    fn deletes(&self) {
        assert_eq!(self.delete(&|| false), DeleteOutcome::Deleted);
        assert!(!self.root.exists());
        assert!(self.store.get(KEY).is_none());
        assert!(!self.refs.exists());
        assert_eq!(fs::read_dir(&self.base).unwrap().count(), 0);
    }
    fn commit(&self, dir: &Path) -> String {
        sh(dir, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        sh(dir, &["rev-parse", "HEAD"])
    }
}

#[test]
fn a_clean_folder_goes_whole_even_from_a_subfolder() {
    let f = fx("clean");
    fs::create_dir_all(f.root.join("skip")).unwrap();
    fs::write(f.root.join("skip/x"), "무시되는 파일").unwrap();
    f.record(&f.root.join("sub"));
    f.deletes();
}

#[test]
fn a_pushed_commit_goes() {
    let f = fx("pushed");
    let c = f.commit(&f.root);
    sh(&f.root, &["update-ref", "refs/remotes/origin/mine", &c]);
    f.deletes();
}

#[test]
fn keeps_changes() {
    let f = fx("changes");
    fs::write(f.root.join("new.txt"), "x").unwrap();
    f.keeps("커밋하지 않은 변경이 있다");
}

#[cfg(unix)]
#[test]
fn the_same_folder_is_checked_however_it_is_written() {
    let f = fx("spelling");
    let link = f.top.join("link");
    std::os::unix::fs::symlink(&f.base, &link).unwrap();
    let name = f.root.file_name().unwrap();
    let dots = f.base.join("..").join(f.base.file_name().unwrap());
    fs::write(f.root.join("new.txt"), "x").unwrap();
    for written in [link.join(name), dots.join(name), f.root.join("sub/..")] {
        f.record(&written);
        f.keeps("커밋하지 않은 변경이 있다");
        note_use(&f.base, &written).unwrap();
        f.keeps("최근에 쓴 폴더다");
        age(&f.refs, IDLE * 2);
    }
    // 뿌리를 링크로 적었을 때.
    f.record(&f.root);
    assert_eq!(
        delete_thread(&f.store, &link, &[], KEY, &|| false),
        DeleteOutcome::Kept("커밋하지 않은 변경이 있다")
    );
    // 폴더 자체가 링크면 손대지 않는다.
    let alias = f.base.join("harkroom-a-22222222-git");
    std::os::unix::fs::symlink(&f.root, &alias).unwrap();
    f.record(&alias);
    assert_eq!(f.delete(&|| false), DeleteOutcome::Refused);
    fs::remove_file(&alias).unwrap();
    fs::remove_file(f.root.join("new.txt")).unwrap();
    f.record(&link.join(name));
    f.deletes();
}

#[test]
fn keeps_submodule_changes() {
    let why = "서브모듈 자리에 변경이 있다";
    let f = fx("submodule");
    let start = sh(&f.root, &["rev-parse", "HEAD"]);
    let link = format!("160000,{start},m");
    sh(&f.root, &["update-index", "--add", "--cacheinfo", &link]);
    f.keeps(why);
    let c = f.commit(&f.root);
    sh(&f.root, &["update-ref", "refs/remotes/origin/mine", &c]);
    fs::create_dir_all(f.root.join("m")).unwrap();
    fs::write(f.root.join("m/x"), "x").unwrap();
    f.keeps(why);
    fs::remove_file(f.root.join("m/x")).unwrap();
    f.deletes();
}

#[test]
fn keeps_commits_wherever_they_are_named() {
    let why = "push 하지 않은 커밋이 있다";
    let f = fx("commits");
    let start = sh(&f.root, &["rev-parse", "HEAD"]);
    let c = f.commit(&f.root);
    f.keeps(why);
    sh(&f.root, &["checkout", "-q", "--detach", &start]);
    for name in [
        "refs/heads/x",
        "refs/tags/x",
        "refs/stash",
        "refs/remotes/other/x",
    ] {
        sh(&f.root, &["update-ref", name, &c]);
        f.keeps(why);
        sh(&f.root, &["update-ref", "-d", name]);
    }
    f.deletes();
}

#[test]
fn keeps_a_folder_with_attached_checkouts() {
    let why = "딸린 저장소나 따로 둔 규칙이 있다";
    let f = fx("attached");
    let wt = f.top.join("wt");
    sh(
        &f.root,
        &["worktree", "add", "-q", "--detach", &wt.to_string_lossy()],
    );
    f.keeps(why);
    fs::remove_dir_all(f.root.join(".git/worktrees")).unwrap();
    fs::create_dir_all(f.root.join(".git/modules/m")).unwrap();
    f.keeps(why);
}

#[test]
fn keeps_a_folder_with_another_repo_inside() {
    let why = "안에 다른 저장소가 있다";
    let f = fx("inside");
    let other = f.root.join("skip/deep/other");
    fs::create_dir_all(&other).unwrap();
    sh(&other, &["init", "-q"]);
    f.keeps(why);
    fs::remove_dir_all(&other).unwrap();
    fs::create_dir_all(&other).unwrap();
    sh(&other, &["init", "-q", "--bare"]);
    f.keeps(why);
}

#[test]
fn keeps_marked_files() {
    let f = fx("marked");
    for (on, off) in [
        ("--assume-unchanged", "--no-assume-unchanged"),
        ("--skip-worktree", "--no-skip-worktree"),
    ] {
        sh(&f.root, &["update-index", on, "a.txt"]);
        f.keeps("따로 표시한 파일이 있다");
        sh(&f.root, &["update-index", off, "a.txt"]);
    }
    fs::create_dir_all(f.root.join(".git/info")).unwrap();
    fs::write(f.root.join(".git/info/exclude"), "new.txt\n").unwrap();
    f.keeps("딸린 저장소나 따로 둔 규칙이 있다");
}

#[test]
fn keeps_a_folder_with_unknown_settings() {
    let f = fx("settings");
    for (k, v) in [
        ("core.worktree", "/tmp"),
        ("include.path", "x"),
        ("filter.x.clean", "cat"),
        ("remote.origin.url", "/some/where"),
        (
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/x/*",
        ),
    ] {
        let config = f.root.join(".git/config");
        let was = fs::read(&config).unwrap();
        sh(
            &f.root,
            &["config", "--file", &config.to_string_lossy(), k, v],
        );
        f.keeps("모르는 저장소 설정이 있다");
        fs::write(&config, was).unwrap();
    }
    f.deletes();
}

#[test]
fn settings_written_by_gh_are_known() {
    let f = fx("gh");
    for (k, v) in [
        ("remote.origin.gh-resolved", "base"),
        ("branch.mine.gh-merge-base", "main"),
    ] {
        sh(&f.root, &["config", k, v]);
    }
    f.deletes();
}

#[cfg(unix)]
#[test]
fn keeps_when_git_does_not_finish() {
    let f = fx("slow");
    let index = f.root.join(".git/index");
    fs::remove_file(&index).unwrap();
    let c = std::ffi::CString::new(index.to_str().unwrap()).unwrap();
    // SAFETY: 방금 지은 NUL 로 끝나는 경로다.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let t = Instant::now();
    assert!(inspect(&f.root, &f.refs, Duration::from_secs(1)).is_err());
    assert!(t.elapsed() < Duration::from_secs(20));
}

#[test]
fn keeps_when_a_turn_is_or_was_there() {
    let f = fx("turn");
    assert_eq!(f.delete(&|| true), DeleteOutcome::Kept("최근에 쓴 폴더다"));
    // 살피는 사이 턴이 시작됐다.
    let asked = Cell::new(0);
    let busy = || asked.replace(asked.get() + 1) > 0;
    let started = DeleteOutcome::Kept("살피는 사이 턴이 시작됐다");
    assert_eq!(f.delete(&busy), started);
    // 다른 러너가 그 사이 내줬다(이미 끝났어도).
    let first = Cell::new(true);
    let other = || {
        if !first.replace(false) {
            age(&f.refs, Duration::ZERO);
        }
        false
    };
    assert_eq!(f.delete(&other), started);
    f.keeps("최근에 쓴 폴더다");
    // 폴더를 내줄 때 쓴 때가 적힌다.
    age(&f.refs, IDLE * 2);
    note_use(&f.base, &f.root.join("sub")).unwrap();
    f.keeps("최근에 쓴 폴더다");
}

#[test]
fn keeps_without_a_readable_start_list() {
    let f = fx("list");
    fs::write(&f.refs, "HEAD\n").unwrap();
    age(&f.refs, IDLE * 2);
    f.keeps("시작 목록을 읽지 못했다");
    fs::remove_file(&f.refs).unwrap();
    assert_eq!(
        f.delete(&|| false),
        DeleteOutcome::Kept("시작 목록이 없는 저장소다")
    );
    assert!(f.root.exists() && f.store.get(KEY).is_some());
    // worktree(`.git` 이 파일)는 지금처럼 지운다.
    fs::remove_dir_all(f.root.join(".git")).unwrap();
    fs::write(f.root.join(".git"), "gitdir: /x\n").unwrap();
    assert_eq!(f.delete(&|| false), DeleteOutcome::Deleted);
    assert!(!f.root.exists());
}

#[test]
fn a_half_removed_folder_is_finished_later() {
    let f = fx("half");
    fs::create_dir_all(f.base.join("harkroom-a-11111111-git.removing/x")).unwrap();
    f.deletes();
}

/// 샌드박스로 읽는 기기에서 못 읽으면 남긴다. 진짜 오퍼레이터가 있으면 그것으로도 본다(`HARKROOM_TEST_OPERATOR`).
#[cfg(unix)]
#[test]
fn clones_are_inspected_through_the_operator_where_boxes_are_used() {
    use crate::box_git::FORCED;
    let f = fx("boxed");
    FORCED.set(Some("/dev/null".into()));
    assert!(inspect(&f.root, &f.refs, LIMIT).is_err());
    if let Some(p) = std::env::var_os("HARKROOM_TEST_OPERATOR") {
        FORCED.set(Some(p.into()));
        assert_eq!(inspect(&f.root, &f.refs, LIMIT), Ok(()));
        let clean = crate::workdir_mark::mark(std::slice::from_ref(&f.root));
        fs::write(f.root.join("new"), "x").unwrap();
        assert_eq!(
            inspect(&f.root, &f.refs, LIMIT),
            Err("커밋하지 않은 변경이 있다")
        );
        let dirty = crate::workdir_mark::mark(std::slice::from_ref(&f.root));
        FORCED.set(None);
        assert_eq!(
            dirty,
            crate::workdir_mark::mark(std::slice::from_ref(&f.root))
        );
        assert!(clean.is_some() && clean != dirty);
        fs::remove_file(f.root.join("new")).unwrap();
        assert_eq!(
            clean,
            crate::workdir_mark::mark(std::slice::from_ref(&f.root))
        );
    }
    FORCED.set(None);
}
