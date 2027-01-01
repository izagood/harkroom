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
    // 기록 읽기(`cleanup_report::worktree_add_paths`)는 `/` 로 시작하는 경로만 안다 — 어느 OS 에서든 같은 꼴로 준다.
    // 폴더는 실제로 없어도 된다: 목록 읽기를 갈아 끼웠고, 없는 폴더는 지문에 「없음」으로 든다.
    let wt_s = format!("/hk-workdir-mark-wt-new-{}", std::process::id());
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
            "input": { "command": format!("git worktree add -b x {wt_s} HEAD") } }] }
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

#[test]
fn every_git_call_carries_the_safe_args_and_env() {
    let c = git_cmd(Path::new("/d"), &["status"]);
    let args: Vec<String> = c
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(&args[..SAFE_GIT_ARGS.len()], &SAFE_GIT_ARGS[..], "{args:?}");
    assert_eq!(&args[SAFE_GIT_ARGS.len()..], ["-C", "/d", "status"]);
    for (k, v) in git_env() {
        assert!(
            c.get_envs()
                .any(|(ek, ev)| ek == k && ev.is_some_and(|ev| ev == v)),
            "{k}"
        );
    }
    assert!(git_env().contains(&("GIT_CONFIG_NOSYSTEM", "1")));
    assert!(git_env().contains(&("GIT_CONFIG_GLOBAL", "/dev/null")));
    assert!(git_env().contains(&("GIT_NO_LAZY_FETCH", "1")));
    assert!(git_env().contains(&("GIT_ALLOW_PROTOCOL", "none")));
}

/// 실행되면 `mark` 파일을 남기는 스크립트.
#[cfg(unix)]
fn probe(dir: &Path, name: &str, mark: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n: > '{}'\ncat\n", mark.display())).expect("probe");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    p
}

#[cfg(unix)]
#[test]
fn a_repo_whose_config_has_a_runnable_entry_is_not_marked() {
    let d = repo("runnable");
    assert!(!has_runnable_git_config(&d));
    let out = tmp("runnable-out");
    let ran = out.join("ran");
    let script = probe(&out, "f.sh", &ran);
    std::fs::write(d.join(".gitattributes"), "*.txt filter=probe\n").expect("attrs");
    sh(
        &d,
        &["config", "filter.probe.clean", &script.to_string_lossy()],
    );
    assert!(has_runnable_git_config(&d));

    // 시작부터 실행 칸이 있다 — 고친 파일이 있어도 모름이고, 그 칸은 돌지 않는다.
    let s = scope(&[&d]).start();
    std::fs::write(d.join("a.txt"), "2").expect("edit"); // 크기는 그대로 — 내용을 다시 읽어야 알 수 있는 고침
    assert_eq!(s.finish(&[]), None);
    assert_eq!(mark(std::slice::from_ref(&d)), None);
    // 다른 폴더가 멀쩡해도 지문 전체가 모름이다.
    let clean = repo("runnable-clean");
    assert_eq!(mark(&[clean, d.clone()]), None);
    assert!(!ran.exists(), "저장소 설정의 실행 칸이 돌았다");
}

#[cfg(unix)]
#[test]
fn a_runnable_entry_added_during_the_turn_makes_the_end_unknown() {
    let d = repo("runnable-late");
    let out = tmp("runnable-late-out");
    let ran = out.join("ran");
    let script = probe(&out, "f.sh", &ran);
    let s = scope(&[&d]).start();
    std::fs::write(d.join(".gitattributes"), "*.txt filter=probe\n").expect("attrs");
    sh(
        &d,
        &["config", "filter.probe.clean", &script.to_string_lossy()],
    );
    std::fs::write(d.join("a.txt"), "2").expect("edit"); // 크기는 그대로 — 내용을 다시 읽어야 알 수 있는 고침
    assert_eq!(s.finish(&[]), None);
    assert!(!ran.exists(), "저장소 설정의 실행 칸이 돌았다");
}

#[cfg(unix)]
#[test]
fn entries_the_safe_args_cover_do_not_run_and_the_mark_still_works() {
    let d = repo("covered");
    let out = tmp("covered-out");
    let ran = out.join("ran");
    let script = probe(&out, "m.sh", &ran);
    sh(&d, &["config", "core.fsmonitor", &script.to_string_lossy()]);
    assert!(!has_runnable_git_config(&d));
    let s = scope(&[&d]).start();
    assert_eq!(s.finish(&[]), Some(false));
    std::fs::write(d.join("a.txt"), "changed").expect("edit");
    assert_eq!(s.finish(&[]), Some(true));
    assert!(!ran.exists(), "덮은 칸이 돌았다");
}

/// 일부만 받은 저장소(partial clone) 꼴 — `HEAD` 의 tree 가 이 기기에 없고, 원격에 물으면 `asked` 가 생긴다.
#[cfg(unix)]
fn partial(name: &str) -> (PathBuf, PathBuf) {
    let d = repo(name);
    let out = tmp(&format!("{name}-out"));
    let asked = out.join("asked");
    let remote = out.join("remote.sh");
    // 답하지 않고 바로 끝난다 — 입력을 기다리면 git 과 서로 기다린다.
    std::fs::write(
        &remote,
        format!("#!/bin/sh\n: > '{}'\nexit 1\n", asked.display()),
    )
    .expect("remote");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&remote, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    for (k, v) in [
        ("core.repositoryformatversion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.url", &*out.to_string_lossy()),
        ("remote.origin.uploadpack", &*remote.to_string_lossy()),
    ] {
        sh(&d, &["config", k, v]);
    }
    let tree = git(&d, &["rev-parse", "HEAD^{tree}"]).expect("tree");
    let tree = String::from_utf8_lossy(&tree).trim().to_string();
    let (a, b) = tree.split_at(2);
    std::fs::remove_file(d.join(".git/objects").join(a).join(b)).expect("drop the tree");
    (d, asked)
}

#[cfg(unix)]
#[test]
fn a_partial_clone_is_read_locally_and_is_unknown_when_an_object_is_missing() {
    let (d, asked) = partial("partial");
    let s = scope(&[&d]).start();
    assert_eq!(
        s.finish(&[]),
        None,
        "못 읽은 상태를 「그대로」로 치지 않는다"
    );
    assert!(!asked.exists(), "원격에 물었다");
}

/// `GIT_ALLOW_PROTOCOL` 혼자서도 원격에 묻지 않는다. 둘 다 없으면 묻는다 — 그래야 이 시험이 무엇을 재는지 확실하다.
/// (`GIT_NO_LAZY_FETCH` 를 모르는 옛 git 이 있어 그것만 둔 경우는 재지 않는다.)
#[cfg(unix)]
#[test]
fn the_protocol_setting_alone_keeps_reads_local() {
    let ask = |name: &str, drop: &[&str]| {
        let (d, asked) = partial(name);
        let mut c = git_cmd(&d, &["status", "--porcelain"]);
        for k in drop {
            c.env_remove(k);
        }
        let ok = c.output().expect("git").status.success();
        (ok, asked.exists())
    };
    assert_eq!(
        ask("ask-none", &["GIT_NO_LAZY_FETCH", "GIT_ALLOW_PROTOCOL"]),
        (false, true)
    );
    assert_eq!(ask("ask-protocol", &["GIT_NO_LAZY_FETCH"]), (false, false));
}
