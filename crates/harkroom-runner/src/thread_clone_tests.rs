//! 스레드별 복제 — 원본은 그대로 두고, 가져온 것이 원본과 같고, 정리가 지울 수 있는 폴더가 선다.
use super::*;
use crate::clone_cleanup::{Kind, kind_of};
use crate::workspace_git::{Made, thread_folder};
use std::process::Command;

struct Fx {
    top: PathBuf,
    src: PathBuf,
    dir: PathBuf,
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
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// 브랜치·원격 추적 브랜치·태그·stash 가 있는 원본.
fn fx(tag: &str) -> Fx {
    // 같은 시험을 두 길로 돌릴 때도 자리가 겹치지 않게 번호를 붙인다.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let top = std::env::temp_dir().join(format!("hk-tclone-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&top);
    let src = top.join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    sh(&src, &["init", "-q", "-b", "main"]);
    fs::write(src.join("a.txt"), "one").unwrap();
    fs::write(src.join("sub/b.txt"), "b").unwrap();
    sh(&src, &["add", "."]);
    sh(&src, &["commit", "-qm", "one"]);
    sh(&src, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let to = "refs/remotes/origin/main";
    sh(&src, &["symbolic-ref", "refs/remotes/origin/HEAD", to]);
    sh(&src, &["tag", "-a", "v1", "-m", "v1"]);
    sh(&src, &["commit", "-q", "--allow-empty", "-m", "two"]);
    sh(&src, &["branch", "side"]);
    fs::write(src.join("a.txt"), "stash").unwrap();
    sh(&src, &["stash", "-q"]);
    let dir = top.join("state/ws/harkroom-a-00000000-git");
    Fx { top, src, dir }
}

impl Fx {
    fn folder(&self, repo: &Path, clone: bool) -> Result<PathBuf, String> {
        match thread_folder(repo, &self.dir, clone)? {
            Made::Dir(d) => Ok(d),
            Made::NotIsolable => Err("나눌 수 없다".into()),
        }
    }
    fn beside(&self, end: &str) -> PathBuf {
        let mut p = self.dir.as_os_str().to_owned();
        p.push(end);
        p.into()
    }
    fn left(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.dir.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

const ALL: [&str; 2] = [
    "for-each-ref",
    "--format=%(refname) %(objectname) %(symref)",
];

/// 폴더 안 파일의 이름과 내용.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap().map(|e| e.unwrap()) {
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            } else {
                all.insert(e.path(), fs::read(e.path()).unwrap());
            }
        }
    }
    all
}

#[test]
fn the_clone_has_the_same_branches_and_the_source_is_untouched() {
    let f = fx("same");
    sh(&f.src, &["config", "user.name", "사람 하나"]);
    let url = "https://u:p@example.com/o/r.git";
    sh(&f.src, &["config", "remote.origin.url", url]);
    sh(&f.src, &["config", "alias.x", "!true"]);
    let before = files(&f.src.join(".git"));
    let sub = f.folder(&f.src.join("sub"), true).unwrap();
    assert_eq!(files(&f.src.join(".git")), before);
    assert_eq!(sub, f.dir.join("sub/"));

    assert!(f.dir.join(".git").is_dir());
    assert!(!f.dir.join(".git/objects/info/alternates").exists());
    assert_eq!(fs::read_to_string(f.dir.join("a.txt")).unwrap(), "one");
    assert_eq!(sh(&f.dir, &["status", "--porcelain"]), "");
    let head = |d: &Path| sh(d, &["rev-parse", "HEAD", "--abbrev-ref", "HEAD"]);
    assert!(head(&f.dir).ends_with("\nHEAD"), "{}", head(&f.dir));
    assert_eq!(head(&f.dir).lines().next(), head(&f.src).lines().next());
    let want: Vec<String> = sh(&f.src, &ALL)
        .lines()
        .filter(|l| !l.starts_with("refs/stash "))
        .map(str::to_string)
        .collect();
    assert_eq!(sh(&f.dir, &ALL).lines().collect::<Vec<_>>(), want);

    let config = fs::read_to_string(f.dir.join(".git/config")).unwrap();
    assert!(config.contains("https://example.com/o/r.git"), "{config}");
    assert!(config.contains("사람 하나"), "{config}");
    assert!(!config.contains("u:p") && !config.contains("alias"));
    assert_eq!(kind_of(&f.dir), Kind::Clone);
    assert_eq!(f.left().len(), 1, "{:?}", f.left());

    // 원본이 보이지 않아도 이 폴더만으로 일할 수 있다.
    fs::rename(&f.src, f.top.join("away")).unwrap();
    fs::write(f.dir.join("a.txt"), "new").unwrap();
    sh(&f.dir, &["switch", "-qc", "work"]);
    sh(&f.dir, &["commit", "-qam", "work"]);
    assert_eq!(sh(&f.dir, &["status", "--porcelain"]), "");
    sh(&f.dir, &["fsck", "--full"]);
}

/// 만든 그대로면 정리가 지우고, 새 커밋이 있으면 남긴다.
#[test]
fn cleanup_understands_a_new_clone() {
    use crate::clone_cleanup::delete_clone;
    for sha256 in [false, true] {
        let f = fx(if sha256 { "clean256" } else { "clean" });
        if sha256 {
            fs::remove_dir_all(f.src.join(".git")).unwrap();
            sh(&f.src, &["init", "-q", "--object-format=sha256"]);
            sh(&f.src, &["add", "."]);
            sh(&f.src, &["commit", "-qm", "one"]);
        }
        sh(
            &f.src,
            &["config", "remote.origin.url", "git@example.com:o/r.git"],
        );
        f.folder(&f.src, true).unwrap();
        let refs = refs_file(&f.dir).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
        let age = || {
            let w = fs::File::options().write(true).open(&refs).unwrap();
            w.set_modified(old).unwrap();
        };
        sh(&f.dir, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        age();
        let kept = delete_clone(&f.dir, &|| false, &|| {});
        assert_eq!(kept, Err("push 하지 않은 커밋이 있다"));
        sh(&f.dir, &["reset", "-q", "--hard", "HEAD~1"]);
        age();
        assert_eq!(delete_clone(&f.dir, &|| false, &|| {}), Ok(()));
        assert!(!f.dir.exists() && !refs.exists());
    }
}

#[test]
fn a_linked_or_shallow_source_works() {
    let f = fx("linked");
    let linked = f.top.join("linked");
    let at = linked.to_string_lossy().into_owned();
    sh(&f.src, &["worktree", "add", "-q", "--detach", &at, "v1"]);
    f.folder(&linked, true).unwrap();
    let head = |d: &Path| sh(d, &["rev-parse", "HEAD"]);
    assert_eq!(head(&f.dir), head(&linked));
    assert_ne!(head(&f.dir), head(&f.src));

    let g = fx("shallow");
    let shallow = g.top.join("shallow");
    let to = shallow.to_string_lossy().into_owned();
    let from = g.src.to_string_lossy().into_owned();
    sh(
        &g.top,
        &["clone", "-q", "--no-local", "--depth=1", &from, &to],
    );
    g.folder(&shallow, true).unwrap();
    assert_eq!(head(&g.dir), head(&g.src));
    assert_eq!(sh(&g.dir, &["rev-list", "--count", "HEAD"]), "1");
}

/// 부분 복제는 worktree 로, 그 밖에 옮기지 못하는 것은 오류로.
#[test]
fn only_a_partial_source_falls_back() {
    let f = fx("partial");
    sh(&f.src, &["config", "remote.origin.promisor", "false"]);
    assert_eq!(partial(&f.src), Ok(false));
    sh(&f.src, &["config", "remote.origin.promisor", "true"]);
    assert_eq!(partial(&f.src), Ok(true));
    f.folder(&f.src, true).unwrap();
    assert!(f.dir.join(".git").is_file());
    assert_eq!(kind_of(&f.dir), Kind::Other);

    let g = fx("hidden");
    sh(&g.src, &["config", "uploadpack.hideRefs", "refs/remotes"]);
    let e = g.folder(&g.src, true).unwrap_err();
    assert!(e.contains("원본과 다르다"), "{e}");
    assert!(g.left().is_empty(), "{:?}", g.left());
    assert!(!refs_file(&g.dir).unwrap().exists());
    sh(&g.src, &["config", "--unset", "uploadpack.hideRefs"]);
    g.folder(&g.src, true).unwrap();
}

/// 원본 설정에 적힌 명령은 돌지 않는다.
#[cfg(unix)]
#[test]
fn commands_in_the_source_do_not_run() {
    use std::os::unix::fs::PermissionsExt;
    let f = fx("planted");
    fs::write(f.src.join(".gitattributes"), "a.txt filter=x\n").unwrap();
    sh(&f.src, &["add", ".gitattributes"]);
    sh(&f.src, &["commit", "-qm", "attr"]);
    let hit = f.top.join("hit");
    let tool = f.top.join("tool.sh");
    fs::write(&tool, format!("#!/bin/sh\ntouch '{}'\n", hit.display())).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let run = tool.to_string_lossy().into_owned();
    for key in [
        "core.fsmonitor",
        "core.sshCommand",
        "filter.x.smudge",
        "remote.origin.uploadpack",
        "uploadpack.packObjectsHook",
    ] {
        sh(&f.src, &["config", key, &run]);
    }
    for hook in ["post-checkout", "reference-transaction"] {
        fs::create_dir_all(f.src.join(".git/hooks")).unwrap();
        fs::copy(&tool, f.src.join(".git/hooks").join(hook)).unwrap();
    }
    let plain = f.top.join("plain").to_string_lossy().into_owned();
    sh(&f.src, &["worktree", "add", "-q", "--detach", &plain]);
    assert!(hit.exists(), "이빨");
    fs::remove_file(&hit).unwrap();
    f.folder(&f.src, true).unwrap();
    assert!(!hit.exists());
}

/// 도중에 죽은 자리는 다음 턴이 치우고, 이미 선 폴더는 스위치가 바뀌어도 그대로 쓴다.
#[test]
fn leftovers_are_cleared_and_a_standing_folder_is_kept() {
    let f = fx("left");
    fs::create_dir_all(f.beside(PARTIAL).join("half")).unwrap();
    fs::create_dir_all(&f.dir).unwrap();
    fs::write(f.beside(".making"), "").unwrap();
    f.folder(&f.src, true).unwrap();
    assert_eq!(f.left().len(), 1, "{:?}", f.left());
    fs::write(f.dir.join("mine"), "x").unwrap();
    for clone in [false, true] {
        f.folder(&f.src, clone).unwrap();
        assert!(f.dir.join("mine").exists() && f.dir.join(".git").is_dir());
    }
    // 폴더만 사라지고 목록이 남은 자리에 worktree 를 만든다.
    fs::remove_dir_all(&f.dir).unwrap();
    assert!(refs_file(&f.dir).unwrap().exists());
    f.folder(&f.src, false).unwrap();
    assert_eq!(kind_of(&f.dir), Kind::Other);
}

/// 기다리는 사이 다른 러너가 만든 복제와 그 목록을 건드리지 않는다.
#[test]
fn a_clone_made_meanwhile_is_kept() {
    let f = fx("meanwhile");
    f.folder(&f.src, true).unwrap();
    fs::write(f.dir.join("mine"), "x").unwrap();
    make(&f.src, &f.dir).unwrap();
    assert!(f.dir.join("mine").exists());
    assert_eq!(kind_of(&f.dir), Kind::Clone);
}

/// 뿌리를 링크로 적은 러너도 같은 목록을 본다.
#[cfg(unix)]
#[test]
fn a_linked_root_shares_the_records() {
    let f = fx("rootlink");
    f.folder(&f.src, true).unwrap();
    let link = f.top.join("else/ws");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(f.dir.parent().unwrap(), &link).unwrap();
    let other = link.join(f.dir.file_name().unwrap());
    assert_eq!(refs_file(&other), refs_file(&f.dir));
    assert_eq!(kind_of(&other), Kind::Clone);
}

#[test]
fn only_plain_remote_addresses_are_kept() {
    for (from, to) in [
        ("https://example.com/o/r.git", "https://example.com/o/r.git"),
        (
            "https://u:p@example.com:8443/r",
            "https://example.com:8443/r",
        ),
        ("https://a@b@example.com/r", "https://example.com/r"),
        ("ssh://git@example.com:22/r", "ssh://git@example.com:22/r"),
        ("ssh://git:p@example.com/r", "ssh://git@example.com/r"),
        ("ssh://me@example.com/r", "ssh://example.com/r"),
        ("git@example.com:o/r.git", "git@example.com:o/r.git"),
    ] {
        assert_eq!(clean_url(from).as_deref(), Some(to), "{from}");
    }
    for bad in [
        "",
        "/home/me/r",
        "file:///home/me/r",
        "http://example.com/r",
        "ext::sh -c x",
        "https:///r",
        "https://example.com",
        "https://example.com/r?token=x",
        "https://example.com/r#x",
        "https://example.com/r\n",
        "https://example.com\\@x/r",
        "ssh://-oProxyCommand=x/r",
        "git@-oProxyCommand=x:r",
        "git@example.com:-x",
        "me@example.com:r",
    ] {
        assert_eq!(clean_url(bad), None, "{bad}");
    }
}

/// 한 스레드의 폴더를 만드는 동안 다른 스레드는 제 폴더를 바로 받는다.
#[test]
fn another_thread_does_not_wait_for_a_clone() {
    let f = fx("apart");
    f.folder(&f.src, true).unwrap();
    let busy = f.dir.with_file_name("harkroom-a-11111111-git");
    let making = crate::workspace_git::making(&busy);
    let one = lock_records(&busy).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| tx.send(f.folder(&f.src, true)));
        let got = rx.recv_timeout(Duration::from_secs(20));
        drop((making, one));
        assert!(got.expect("기다렸다").is_ok());
    });
}

/// 같은 폴더는 먼저 만들던 쪽이 끝난 뒤에 받는다.
#[test]
fn the_same_folder_is_handed_out_one_at_a_time() {
    let f = fx("same-one");
    let making = crate::workspace_git::making(&f.dir);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| tx.send(f.folder(&f.src, true)));
        let early = rx.recv_timeout(Duration::from_millis(500)).is_ok();
        drop(making);
        let got = rx.recv_timeout(Duration::from_secs(60));
        assert!(!early && got.is_ok_and(|g| g.is_ok()));
    });
}

/// 푼 잠금은 그때 막 띄운 자식이 같은 파일을 아직 열고 있어도 풀린다. `try_clone` 은 자식이 물려받은 것과 같은 꼴이다.
#[test]
fn a_released_lock_is_free_even_if_a_child_still_has_the_file_open() {
    let f = fx("inherited");
    f.folder(&f.src, true).unwrap();
    let left = f.beside(PARTIAL);
    fs::create_dir_all(&left).unwrap();
    let one = lock_records(&f.dir).unwrap();
    let _child = one.try_clone().unwrap();
    drop(one);
    crate::clone_cleanup::sweep(f.dir.parent().unwrap());
    assert!(!left.exists());
}

/// 만들다 만 폴더는 그 스레드의 턴이 다시 오지 않아도 치워진다. 지금 만드는 중인 것과 비슷한 이름은 둔다.
#[test]
fn unfinished_clones_are_swept_unless_someone_is_making_them() {
    let f = fx("sweep");
    f.folder(&f.src, true).unwrap();
    let base = f.dir.parent().unwrap();
    let left = f.beside(PARTIAL);
    for d in [&left, &base.join("mine.cloning")] {
        fs::create_dir_all(d.join("x")).unwrap();
    }
    let one = lock_records(&f.dir).unwrap();
    crate::clone_cleanup::sweep(base);
    assert!(left.join("x").exists());
    drop(one);
    crate::clone_cleanup::sweep(base);
    let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(f.left(), [name(&f.dir), "mine.cloning".into()]);
}

/// 폴더 없이 남은 시작 목록은 치운다. 폴더가 있는 것, 만드는 중인 것, 같은 자리를 쓰는 다른 뿌리의 것은 둔다.
#[test]
fn a_start_list_without_its_folder_is_swept() {
    let f = fx("lists");
    f.folder(&f.src, true).unwrap();
    let base = f.dir.parent().unwrap();
    let list = |name: &str| {
        let root = base.join(name);
        let at = refs_file(&root).unwrap();
        fs::write(&at, "").unwrap();
        (root, at)
    };
    let (_, lone) = list("harkroom-a-11111111-git");
    let (making, busy) = list("harkroom-a-22222222-git");
    let (_, beside) = list("harkroom-a-33333333-git");
    let other = base.with_file_name("other-base");
    fs::create_dir_all(other.join("harkroom-a-33333333-git")).unwrap();
    // 목록을 적고 제 이름을 얻기 전에 멈춘 것은 폴더와 함께 치워진다.
    let (half, cut) = list("harkroom-a-44444444-git");
    let mut tmp = half.into_os_string();
    tmp.push(PARTIAL);
    fs::create_dir_all(&tmp).unwrap();

    let one = lock_records(&making).unwrap();
    crate::clone_cleanup::sweep(base);
    assert!(!lone.exists() && !cut.exists() && !Path::new(&tmp).exists());
    assert!(busy.exists() && beside.exists());
    assert!(refs_file(&f.dir).unwrap().exists());
    drop(one);
    crate::clone_cleanup::sweep(base);
    assert!(!busy.exists() && beside.exists());
}

/// 시한은 폴더 하나를 만드는 일 전체의 것이다. 넘으면 남는 것이 없다.
#[test]
fn the_time_limit_covers_the_whole_clone() {
    let f = fx("limit");
    fs::create_dir_all(f.dir.parent().unwrap()).unwrap();
    assert!(make_within(&f.src, &f.dir, Duration::ZERO).is_err());
    assert!(f.left().is_empty(), "{:?}", f.left());
    make_within(&f.src, &f.dir, LIMIT).unwrap();
}

/// 로컬 브랜치를 가리키는 원격 추적 ref 는 옮기지 않고 이름을 로그에 적는다.
#[test]
fn a_remote_ref_that_points_at_a_local_branch_is_named() {
    let f = fx("pointer");
    let name = "refs/remotes/origin/mine";
    sh(&f.src, &["symbolic-ref", name, "refs/heads/side"]);
    f.folder(&f.src, true).unwrap();
    assert!(!sh(&f.dir, &ALL).contains(name));
    let line = not_copied(name, "refs/heads/side");
    assert!(line.contains(name) && line.contains("refs/heads/side"));
}

/// 샌드박스를 쓰는 기기에서는 원본을 읽는 것도 만드는 것도 오퍼레이터가 한다. 오퍼레이터가 못 하면 남는 것 없이 오류다.
#[cfg(unix)]
#[test]
fn nothing_is_made_outside_where_boxes_are_used() {
    use crate::box_git::FORCED;
    let f = fx("noop");
    FORCED.set(Some("/dev/null".into()));
    assert!(thread_folder(&f.src, &f.dir, true).is_err());
    fs::create_dir_all(f.dir.parent().unwrap()).unwrap();
    assert!(make(&f.src, &f.dir).is_err());
    FORCED.set(None);
    assert!(!f.dir.exists() && !f.beside(PARTIAL).exists());
    f.folder(&f.src, true).unwrap();
}

/// 진짜 오퍼레이터로 만든다(`HARKROOM_TEST_OPERATOR`). 없으면 건너뛴다.
#[cfg(unix)]
fn with_operator(f: impl FnOnce()) {
    use crate::box_git::FORCED;
    let Some(p) = std::env::var_os("HARKROOM_TEST_OPERATOR") else {
        return eprintln!("건너뜀: HARKROOM_TEST_OPERATOR 가 없다");
    };
    FORCED.set(Some(p.into()));
    f();
    FORCED.set(None);
}

#[cfg(unix)]
#[test]
fn a_clone_made_in_the_box_is_the_same() {
    with_operator(|| {
        the_clone_has_the_same_branches_and_the_source_is_untouched();
        a_linked_or_shallow_source_works();
        commands_in_the_source_do_not_run();
        leftovers_are_cleared_and_a_standing_folder_is_kept();
        the_time_limit_covers_the_whole_clone();
        // 커밋이 없거나 커밋에 없는 폴더는 나눌 수 없는 것이다.
        let f = fx("absent");
        fs::create_dir(f.src.join("new")).unwrap();
        for d in [f.src.join("new"), f.top.join("empty")] {
            if !d.exists() {
                fs::create_dir(&d).unwrap();
                sh(&d, &["init", "-q"]);
            }
            let made = thread_folder(&d, &f.dir, true).unwrap();
            assert_eq!(made, Made::NotIsolable, "{d:?}");
        }
        // 지금 브랜치를 읽지 못하면 오류다.
        let f = fx("branch");
        sh(&f.src, &["checkout", "-q", "-B", "main"]);
        let branch = f.src.join(".git/refs/heads/main");
        for broken in ["zzz\n", ""] {
            fs::write(&branch, broken).unwrap();
            let why = thread_folder(&f.src, &f.dir, true).unwrap_err();
            assert!(why.contains("지금 커밋을"), "{why}");
        }
        fs::remove_file(&branch).unwrap();
        assert!(thread_folder(&f.src, &f.dir, true).is_err());
        assert!(!f.dir.exists() && !f.beside(PARTIAL).exists());
    });
}

/// 제 `.git` 안에 다 들어 있지 않은 원본은 오류다. worktree 나 지정한 폴더로 넘어가지 않는다.
#[cfg(unix)]
#[test]
fn a_source_that_is_not_whole_is_refused_in_the_box() {
    use std::os::unix::fs::symlink;
    with_operator(|| {
        let f = fx("whole");
        fs::create_dir_all(f.dir.parent().unwrap()).unwrap();
        let git = f.src.join(".git");
        let own = |name: &str| {
            let d = f.top.join(name);
            fs::create_dir_all(d.join("sub")).unwrap();
            d
        };
        let file = own("file");
        fs::write(file.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        let link = own("link");
        symlink(&git, link.join(".git")).unwrap();
        // 객체만 다른 저장소의 것이다.
        let with_head = |d: &Path| {
            sh(d, &["init", "-q", "-b", "main"]);
            let head = sh(&f.src, &["rev-parse", "HEAD"]);
            fs::write(d.join(".git/refs/heads/main"), format!("{head}\n")).unwrap();
        };
        let objects = own("objects");
        with_head(&objects);
        fs::remove_dir_all(objects.join(".git/objects")).unwrap();
        symlink(git.join("objects"), objects.join(".git/objects")).unwrap();
        let borrowed = own("borrowed");
        with_head(&borrowed);
        let list = borrowed.join(".git/objects/info/alternates");
        fs::write(list, format!("{}\n", git.join("objects").display())).unwrap();
        for d in [&file, &link, &objects, &borrowed] {
            sh(d, &["rev-parse", "HEAD:./"]);
            for at in [d.clone(), d.join("sub")] {
                assert!(thread_folder(&at, &f.dir, true).is_err(), "{at:?}");
                assert!(make(&at, &f.dir).is_err(), "{at:?}");
                assert!(!f.dir.exists() && !f.beside(PARTIAL).exists(), "{at:?}");
                assert!(!refs_file(&f.dir).unwrap().exists());
            }
        }
    });
}

/// 폴더가 커밋에 있는지 읽지 못하면 오류다. 시험용 오퍼레이터는 첫 답만 오류로 끝내고 나머지는 git 에 넘긴다.
#[cfg(unix)]
#[test]
fn an_answer_that_could_not_be_read_is_an_error() {
    use crate::box_git::FORCED;
    use std::os::unix::fs::PermissionsExt;
    let f = fx("once");
    let op = f.top.join("operator");
    let script = format!(
        r#"#!/bin/sh
case "$*" in *HEAD:./) [ -e '{0}/asked' ] || {{ : >'{0}/asked'; exit 125; }};; esac
[ "$1" = box-git ] || exit 125
cd "$3" && shift 3 && exec git "$@"
"#,
        f.top.display()
    );
    fs::write(&op, script).unwrap();
    fs::set_permissions(&op, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(f.src.join("new")).unwrap();
    let ask = |at: &Path| {
        let _ = fs::remove_file(f.top.join("asked"));
        FORCED.set(Some(op.clone()));
        let made = thread_folder(at, &f.dir, true);
        FORCED.set(None);
        assert!(f.top.join("asked").exists());
        assert!(!f.dir.exists() && !f.beside(PARTIAL).exists());
        made
    };
    for at in [f.src.clone(), f.src.join("sub")] {
        let why = ask(&at).unwrap_err();
        assert!(why.contains("커밋에 있는지"), "{why}");
    }
    assert_eq!(ask(&f.src.join("new")).unwrap(), Made::NotIsolable);
}

/// 만들 폴더의 이름이 링크여도 풀지 않는다. 윗폴더의 링크만 푼다.
#[cfg(unix)]
#[test]
fn only_the_parent_of_the_new_folder_is_resolved() {
    use crate::box_git::FORCED;
    use std::os::unix::fs::symlink;
    let f = fx("place");
    let real = fs::canonicalize(&f.top).unwrap();
    fs::create_dir(real.join("up")).unwrap();
    symlink(real.join("up"), real.join("alias")).unwrap();
    symlink(&f.src, real.join("up/new")).unwrap();
    FORCED.set(Some("/dev/null".into()));
    let got = real_place(&real.join("alias/new"));
    FORCED.set(None);
    assert_eq!(got.unwrap(), real.join("up/new"));
}
