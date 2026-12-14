use super::*;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hk-workdir-mark-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&d).expect("tmp dir");
    d
}

fn sh(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("git")
        .success();
    assert!(ok, "git {args:?}");
}

fn repo(name: &str) -> PathBuf {
    let d = tmp(name);
    sh(&d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "1").expect("write");
    sh(&d, &["add", "a.txt"]);
    sh(&d, &["commit", "-q", "-m", "one"]);
    d
}

fn scope(base: &[&Path]) -> Scope {
    Scope {
        base: base.iter().map(|p| p.to_path_buf()).collect(),
        store: None,
        home: "/nonexistent-home".into(),
    }
}

#[test]
fn status_paths_reads_names_and_the_old_name_of_a_rename() {
    let z = b" M a.txt\0?? new dir/\0R  b.txt\0old.txt\0";
    assert_eq!(
        status_paths(z),
        vec!["a.txt", "new dir/", "b.txt", "old.txt"]
    );
    assert!(status_paths(b"").is_empty());
}

#[test]
fn nothing_to_watch_is_unknown() {
    assert_eq!(scope(&[]).start().finish(&[]), None);
}

#[test]
fn store_file_is_per_thread_and_carries_no_key_text() {
    let a = store_file(Path::new("/s"), "chan/thread-a");
    let b = store_file(Path::new("/s"), "chan/thread-b");
    assert_ne!(a, b);
    assert!(a.starts_with("/s/workdir-marks"));
    assert!(!a.to_string_lossy().contains("thread-a"));
}

#[test]
fn an_untouched_repo_is_unchanged() {
    let d = repo("same");
    let s = scope(&[&d]).start();
    assert_eq!(s.finish(&[]), Some(false));
}

#[test]
fn an_edit_a_new_file_and_a_commit_each_change_the_mark() {
    let d = repo("edit");
    let s = scope(&[&d]).start();
    std::fs::write(d.join("a.txt"), "22").expect("edit");
    assert_eq!(s.finish(&[]), Some(true), "고친 파일");

    let s = scope(&[&d]).start();
    // 이미 고친 파일을 또 고쳐도(목록은 같다) 크기·수정 시각으로 보인다.
    std::fs::write(d.join("a.txt"), "333").expect("edit again");
    assert_eq!(s.finish(&[]), Some(true), "같은 목록의 다른 내용");

    let s = scope(&[&d]).start();
    std::fs::write(d.join("b.txt"), "x").expect("new");
    assert_eq!(s.finish(&[]), Some(true), "새 파일");

    let s = scope(&[&d]).start();
    sh(&d, &["add", "-A"]);
    sh(&d, &["commit", "-q", "-m", "two"]);
    assert_eq!(s.finish(&[]), Some(true), "커밋");

    let s = scope(&[&d]).start();
    assert_eq!(s.finish(&[]), Some(false), "그 뒤로는 그대로");
}

#[test]
fn a_folder_that_is_not_a_repo_changes_only_when_it_becomes_one() {
    let d = tmp("plain");
    let s = scope(&[&d]).start();
    std::fs::write(d.join("note.txt"), "x").expect("write");
    assert_eq!(
        s.finish(&[]),
        Some(false),
        "저장소가 아닌 폴더의 파일은 보지 않는다"
    );
    sh(&d, &["init", "-q"]);
    assert_eq!(s.finish(&[]), Some(true), "저장소가 됐다");
}

#[test]
fn a_worktree_made_by_this_turn_is_a_change_and_is_remembered() {
    let d = repo("wt");
    let wt = tmp("wt-new");
    let wt_s = wt.to_string_lossy().into_owned();
    let store = tmp("store").join("k.txt");
    let sc = Scope {
        base: vec![d.clone()],
        store: Some(store.clone()),
        home: "/nonexistent-home".into(),
    };
    let s = sc.clone().start();
    // 그 턴의 기록 — 실행한 명령에 `worktree add <경로>` 가 있다.
    let t = tmp("tr").join("s.jsonl");
    let line = serde_json::json!({
        "type": "assistant",
        "message": { "content": [{ "type": "tool_use", "name": "Bash",
            "input": { "command": format!("git -C {} worktree add -b x {wt_s} HEAD", d.display()) } }] }
    });
    std::fs::write(&t, format!("{line}\n")).expect("transcript");
    let list = |_: &Path| vec![wt_s.clone()];
    assert_eq!(s.finish_with(std::slice::from_ref(&t), &list), Some(true));
    assert_eq!(remembered(&store), vec![PathBuf::from(&wt_s)]);

    // 다음 턴은 그 worktree 까지 뜬다 — 새로 만든 것이 없고 바뀐 것도 없으면 그대로다.
    let s2 = sc.start();
    assert_eq!(s2.finish_with(&[t], &list), Some(false));
}

#[test]
fn dirs_are_sorted_deduped_and_capped() {
    let many: Vec<PathBuf> = (0..MAX_DIRS + 5)
        .map(|i| PathBuf::from(format!("/d/{i:03}")))
        .collect();
    let got = dirs_of(&many, &[PathBuf::from("/d/000")]);
    assert_eq!(got.len(), MAX_DIRS);
    assert_eq!(got[0], PathBuf::from("/d/000"));
    assert_eq!(got[1], PathBuf::from("/d/001"));
}
