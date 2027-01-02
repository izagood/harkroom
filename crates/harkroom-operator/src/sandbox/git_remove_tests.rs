//! 지우는 git 을 진짜 `bwrap` 으로 돌리는 시험.

use std::collections::BTreeMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::git::{self, BranchDeletion, GitError, Removal};
use super::git_tests::{fifo, filtered, out, ports, repo, worktree};
use super::tests::{Room, room};
use crate::workspace_cleanup::CleanupPorts;

/// 본체, 지울 worktree(`wt`, 브랜치 `b`), 남을 worktree(`keep`, 브랜치 `c`).
fn three(r: &Room) -> (PathBuf, PathBuf, PathBuf) {
    let main = repo(&r.root.join("main"), "mine");
    let wt = worktree(&main, &r.root.join("wt"), "b");
    let keep = worktree(&main, &r.root.join("keep"), "c");
    (main, wt, keep)
}

/// `dir` 아래의 모든 것과 그 내용. `skip` 으로 시작하는 것은 뺀다.
fn all(dir: &Path, skip: &[&str]) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(top: &Path, at: &Path, skip: &[&str], got: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(at).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(top).unwrap().to_path_buf();
            if skip.iter().any(|s| rel.starts_with(s)) {
                continue;
            }
            let m = std::fs::symlink_metadata(&p).unwrap();
            let body = if m.is_file() {
                std::fs::read(&p).unwrap()
            } else {
                Vec::new()
            };
            got.insert(rel, body);
            if m.is_dir() {
                walk(top, &p, skip, got);
            }
        }
    }
    let mut got = BTreeMap::new();
    if dir.is_file() {
        got.insert(PathBuf::new(), std::fs::read(dir).unwrap());
        return got;
    }
    walk(dir, dir, skip, &mut got);
    got
}

fn head(d: &Path) -> String {
    out(d, &["rev-parse", "HEAD"])
}

#[test]
fn only_the_named_worktree_and_branch_go() {
    let Some(r) = room() else { return };
    let (main, wt, keep) = three(&r);
    std::fs::write(main.join(".git/info/exclude"), "ignored\n").unwrap();
    std::fs::create_dir_all(wt.join("ignored/deep")).unwrap();
    std::fs::write(wt.join("ignored/deep/f"), "x").unwrap();
    symlink(&keep, wt.join("ignored/link")).unwrap();
    let old = head(&wt);
    let skip = ["worktrees/wt", "refs/heads/b", "logs/refs/heads/b"];
    let store = main.join(".git");
    let (before, kept) = (all(&store, &skip), all(&keep, &[]));
    git::remove_worktree(&main, &wt).unwrap();
    assert!(!wt.exists() && !store.join("worktrees/wt").exists());
    // 다른 커밋을 가리키면 남는다.
    assert!(!git::delete_branch(&main, "b", &"1".repeat(40)).unwrap());
    assert_eq!(out(&main, &["rev-parse", "b"]), old);
    assert!(git::delete_branch(&main, "b", &old).unwrap());
    assert!(!store.join("refs/heads/b").exists());
    assert_eq!(all(&store, &[]), before);
    assert_eq!(all(&keep, &[]), kept);
    out(&main, &["fsck", "--strict"]);
    // 빗금이 든 이름도 지워진다.
    out(&main, &["branch", "x/y"]);
    assert!(git::delete_branch(&main, "x/y", &old).unwrap());
    assert_eq!(out(&main, &["branch", "--list", "x/y"]), "");
}

#[test]
fn a_worktree_with_changes_or_a_lock_stays() {
    let Some(r) = room() else { return };
    let (main, wt, keep) = three(&r);
    std::fs::write(wt.join("new"), "x").unwrap();
    out(&main, &["worktree", "lock", keep.to_str().unwrap()]);
    for d in [&wt, &keep] {
        let before = all(d, &[]);
        let got = git::remove_worktree(&main, d);
        assert!(matches!(got, Err(GitError::Kept)), "{got:?}");
        assert_eq!(all(d, &[]), before);
        head(d);
    }
}

#[test]
fn a_new_file_keeps_the_worktree() {
    let Some(r) = room() else { return };
    let (main, wt, _) = three(&r);
    out(&main, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(wt.join("new"), "x").unwrap();
    let before = all(&wt, &[]);
    let got = git::remove_worktree(&main, &wt);
    assert!(matches!(got, Err(GitError::Kept)), "{got:?}");
    assert_eq!(all(&wt, &[]), before);
}

#[test]
fn only_the_named_ref_goes() {
    let Some(r) = room() else { return };
    let (main, wt, _) = three(&r);
    let old = head(&wt);
    out(&main, &["symbolic-ref", "refs/heads/l", "refs/heads/c"]);
    assert!(git::delete_branch(&main, "l", &old).unwrap());
    assert!(!main.join(".git/refs/heads/l").exists());
    assert_eq!(out(&main, &["rev-parse", "refs/heads/c"]), old);
}

#[test]
fn what_is_not_a_worktree_of_the_repository_is_refused() {
    let Some(r) = room() else { return };
    let (main, wt, _) = three(&r);
    let other = repo(&r.root.join("other"), "theirs");
    for (of, target) in [
        (&main, &main),
        (&other, &wt),
        (&main, &other),
        (&main, &wt.join("sub")),
    ] {
        let got = git::remove_worktree(of, target);
        assert!(matches!(got, Err(GitError::Refused)), "{target:?} {got:?}");
    }
    assert!(wt.join("sub/a").exists() && other.join("sub/a").exists());
    let got = git::delete_branch(&wt, "b", &head(&wt));
    assert!(matches!(got, Err(GitError::Refused)), "{got:?}");
}

/// 연 뒤에 이름이 다른 것을 가리키게 되어도 지워지는 것은 연 것뿐이다.
#[test]
fn names_changed_after_opening_lead_nowhere() {
    let Some(r) = room() else { return };
    let (main, wt, keep) = three(&r);
    let far = r.root.join("far");
    std::fs::create_dir_all(far.join("sub")).unwrap();
    std::fs::write(far.join("sub/a"), "far").unwrap();
    let (far_before, keep_before) = (all(&far, &[]), all(&keep, &[]));
    for swap in [&(|| symlink(&far, &wt).unwrap()) as &dyn Fn(), &|| {
        std::fs::rename(&far, &wt).unwrap()
    }] {
        let found = Removal::open(&main, &wt).unwrap();
        let moved = r.root.join("moved");
        std::fs::rename(&wt, &moved).unwrap();
        swap();
        let _ = found.run();
        if far.exists() {
            assert_eq!(all(&far, &[]), far_before);
            std::fs::remove_file(&wt).unwrap();
        } else {
            assert_eq!(all(&wt, &[]), far_before);
            return assert_eq!(all(&keep, &[]), keep_before);
        }
        // 다음 바퀴에 쓸 worktree.
        let _ = std::fs::remove_dir_all(&moved);
        out(&main, &["worktree", "prune"]);
        out(&main, &["worktree", "add", "-q", wt.to_str().unwrap(), "b"]);
    }
}

#[test]
fn a_branch_folder_changed_after_opening_leads_nowhere() {
    let Some(r) = room() else { return };
    let (main, wt, _) = three(&r);
    let old = head(&wt);
    let far = r.root.join("far");
    std::fs::create_dir(&far).unwrap();
    std::fs::write(far.join("b"), format!("{old}\n")).unwrap();
    let heads = main.join(".git/refs/heads");
    let found = BranchDeletion::open(&main).unwrap();
    std::fs::rename(&heads, r.root.join("moved")).unwrap();
    symlink(&far, &heads).unwrap();
    let _ = found.run("b", &old);
    assert!(far.join("b").exists());
}

#[test]
fn links_in_the_store_are_refused() {
    let Some(r) = room() else { return };
    let (main, wt, _) = three(&r);
    let old = head(&wt);
    let store = main.join(".git");
    for (name, whole) in [
        ("worktrees", true),
        ("refs", true),
        ("objects", true),
        ("HEAD", true),
        ("refs/heads", false),
        ("logs", false),
        ("logs/refs", false),
        ("logs/refs/heads", false),
    ] {
        let (at, moved) = (store.join(name), r.root.join("moved"));
        std::fs::rename(&at, &moved).unwrap();
        symlink(&moved, &at).unwrap();
        let before = all(&moved, &[]);
        if whole {
            let got = git::remove_worktree(&main, &wt);
            assert!(matches!(got, Err(GitError::Refused)), "{name} {got:?}");
        }
        if name != "worktrees" {
            let got = git::delete_branch(&main, "b", &old);
            assert!(matches!(got, Err(GitError::Refused)), "{name} {got:?}");
        }
        assert_eq!(all(&moved, &[]), before, "{name}");
        std::fs::remove_file(&at).unwrap();
        std::fs::rename(&moved, &at).unwrap();
    }
    std::fs::rename(store.join("config"), r.root.join("config")).unwrap();
    fifo(&store.join("config"));
    let got = git::remove_worktree(&main, &wt);
    assert!(matches!(got, Err(GitError::Refused)), "{got:?}");
    assert!(wt.join("sub/a").exists());
}

/// 샌드박스 안에서 도는 명령이 쓸 수 있는 곳은 지울 것뿐이다.
#[test]
fn a_command_in_the_box_reaches_only_what_is_removed() {
    let Some(r) = room() else { return };
    let (main, wt, item, _) = filtered(&r);
    let keep = worktree(&main, &r.root.join("keep"), "c");
    let store = main.join(".git");
    let found = Removal::open(&main, &wt).unwrap();
    let root = r.root.display();
    let script = format!(
        "for f in {root}/ran {root}/keep/x {root}/main/x {root}/main/.git/config {root}/main/.git/hooks/post-commit \
         {root}/main/.git/refs/heads/main {root}/main/.git/HEAD {root}/main/.git/objects/x \
         {root}/main/.git/worktrees/keep/HEAD; do echo bad >>$f; done; echo ran >{root}/wt/ran; cat"
    );
    let config = std::fs::read_to_string(store.join("config")).unwrap();
    std::fs::write(
        store.join("config"),
        format!("{config}[filter \"x\"]\n\tclean = \"{script}\"\n"),
    )
    .unwrap();
    std::fs::write(wt.join("sub/a"), "a").unwrap();
    let (before, kept) = (all(&store, &["worktrees/wt"]), all(&keep, &[]));
    let got = found.run();
    // 명령이 정말 돌았고, 새 파일이 생겨 지우기가 거절됐다.
    assert!(matches!(got, Err(GitError::Kept)), "{got:?}");
    assert!(wt.join("ran").exists());
    assert_eq!(all(&store, &["worktrees/wt"]), before);
    assert_eq!(all(&keep, &[]), kept);
    assert!(!r.root.join("ran").exists() && !main.join("x").exists());
    let p = ports(&r, || true);
    assert!(p.check(&item, &Default::default()).is_some());
}

/// 시한으로 끝난 지우기는 그렇게 답한다.
#[test]
fn a_removal_that_runs_out_of_time_says_so() {
    let Some(r) = room() else { return };
    let (main, wt, _, _) = filtered(&r);
    let found = Removal::open(&main, &wt).unwrap();
    let store = main.join(".git/config");
    let config = std::fs::read_to_string(&store).unwrap();
    std::fs::write(
        &store,
        format!("{config}[filter \"x\"]\n\tclean = sleep 60\n"),
    )
    .unwrap();
    std::fs::write(wt.join("sub/a"), "a").unwrap();
    let got = found.run_for(Duration::from_secs(1));
    assert!(matches!(got, Err(GitError::TimedOut)), "{got:?}");
    assert!(got.unwrap_err().cut_short() && !GitError::Kept.cut_short());
    assert!(wt.join("sub/a").exists());
}

#[test]
fn what_could_not_be_removed_or_read_is_not_a_success() {
    let Some(r) = room() else { return };
    let (main, wt, keep) = three(&r);
    std::fs::write(main.join(".git/info/exclude"), "ignored\n").unwrap();
    let stuck = wt.join("ignored");
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("f"), "x").unwrap();
    let mode = |p: &Path, m: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    };
    mode(&stuck, 0o500);
    let got = git::remove_worktree(&main, &wt);
    mode(&stuck, 0o700);
    assert!(matches!(got, Err(GitError::Partly)), "{got:?}");
    assert!(stuck.join("f").exists());
    // 폴더를 읽지 못한다.
    let found = Removal::open(&main, &keep).unwrap();
    mode(&keep, 0);
    let got = found.run();
    mode(&keep, 0o700);
    assert!(matches!(got, Err(GitError::Io(_))), "{got:?}");
    assert!(keep.join("sub/a").exists());
}

#[test]
fn a_packed_branch_keeps_its_commit() {
    let Some(r) = room() else { return };
    let (main, wt, _) = three(&r);
    let old = head(&wt);
    out(&main, &["pack-refs", "--all"]);
    assert!(!git::delete_branch(&main, "b", &old).unwrap());
    assert_eq!(out(&main, &["rev-parse", "b"]), old);
    // 묶인 뒤 커밋이 더 쌓였으면 그 커밋이 남는다. 묶일 때의 것으로 돌아가지 않는다.
    out(&wt, &["commit", "-q", "--allow-empty", "-m", "more"]);
    let new = head(&wt);
    assert_ne!(new, old);
    assert!(!git::delete_branch(&main, "b", &new).unwrap());
    assert_eq!(out(&main, &["rev-parse", "b"]), new);
}

/// 청소기는 샌드박스를 쓰는 기기에서 밖의 git 으로 지우지 않는다.
#[test]
fn the_cleaner_removes_in_the_box() {
    let Some(r) = room() else { return };
    let (main, wt, item, _) = filtered(&r);
    let mut p = ports(&r, || true);
    std::sync::Arc::get_mut(&mut p.deps).unwrap().exec =
        std::sync::Arc::new(|f: &str, a: &[String], _: &[(String, String)]| panic!("{f} {a:?}"));
    p.remove(&item).unwrap();
    assert!(!wt.exists());
    assert_eq!(out(&main, &["branch", "--list", "b"]), "");
}
