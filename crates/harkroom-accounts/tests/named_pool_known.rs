//! `claude_named_pool_known` — 서버가 준 풀 이름은 이 기기에 **설정된 이름 있는 풀**일 때만 받는다(s34 J2c-2, security J1·B1).
//! 실제 디렉터리로 잰다: `pools.json` 이 없으면 해석이 강제 풀 이름을 보지 않으므로, 가짜 판정으로는 이 경우가 안 잡힌다.
use harkroom_accounts::{ClaudeAccountUse, claude_account_use, claude_named_pool_known};
use std::fs;
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-acct-known-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn env(root: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |k| (k == "HARKROOM_CLAUDE_ACCOUNTS_DIR").then(|| root.to_string_lossy().into_owned())
}

#[test]
fn flat_accounts_without_pools_json_know_no_pool_name() {
    let root = tmp("flat");
    fs::create_dir_all(root.join("acct-a")).unwrap();
    // 넓은 판정은 어떤 이름이든 「풀로 돈다」고 답한다 — 이것이 B1 이다.
    assert_eq!(
        claude_account_use("agent-1", Some("team"), env(&root), &root),
        ClaudeAccountUse::Pool
    );
    assert!(!claude_named_pool_known("team", env(&root), &root));
    // 평평한 계정 이름을 풀 이름으로 줘도 받지 않는다.
    assert!(!claude_named_pool_known("acct-a", env(&root), &root));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn only_configured_named_pools_with_accounts_are_known() {
    let root = tmp("named");
    fs::create_dir_all(root.join("team/acct-a")).unwrap();
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::write(root.join("pools.json"), r#"{"defaultPool":"team"}"#).unwrap();
    assert!(claude_named_pool_known("team", env(&root), &root));
    // 풀 목록에 없는 이름 — 기본 풀이 있어도 대신 받지 않는다.
    assert!(!claude_named_pool_known("other", env(&root), &root));
    // 풀은 있는데 계정이 없다.
    assert!(!claude_named_pool_known("empty", env(&root), &root));
    // 문법 밖 이름·빈 이름.
    assert!(!claude_named_pool_known("", env(&root), &root));
    assert!(!claude_named_pool_known("../team", env(&root), &root));
    assert!(!claude_named_pool_known("Team", env(&root), &root));
    // 해석이 거절하는 이름.
    fs::create_dir_all(root.join("constructor/acct-a")).unwrap();
    assert!(!claude_named_pool_known("constructor", env(&root), &root));
    // `pools.json` 이 깨졌으면 닫힌 쪽.
    fs::write(root.join("pools.json"), "{").unwrap();
    assert!(!claude_named_pool_known("team", env(&root), &root));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn known_pool_names_lists_only_names_the_gate_would_accept() {
    use harkroom_accounts::{AccountHarness, known_pool_names, named_pool_known};
    let root = tmp("names");
    let get = |k: &str| {
        (k == "HARKROOM_CLAUDE_ACCOUNTS_DIR" || k == "HARKROOM_CODEX_ACCOUNTS_DIR")
            .then(|| root.to_string_lossy().into_owned())
    };
    // 풀 설정이 없으면 claude 는 아무 이름도 없다(평평한 계정은 풀이 아니다).
    fs::create_dir_all(root.join("team/acct-a")).unwrap();
    assert!(known_pool_names(AccountHarness::Claude, get, &root).is_empty());
    fs::create_dir_all(root.join("side/acct-b")).unwrap();
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join("constructor/acct-a")).unwrap();
    fs::create_dir_all(root.join("Bad_Name/acct-a")).unwrap();
    fs::write(root.join("pools.json"), "{}").unwrap();
    let names = known_pool_names(AccountHarness::Claude, get, &root);
    assert_eq!(names, vec!["side".to_string(), "team".to_string()]);
    for n in &names {
        assert!(named_pool_known(AccountHarness::Claude, n, get, &root));
    }
    // 깨진 설정이면 닫힌 쪽 — 빈 목록.
    fs::write(root.join("pools.json"), "{").unwrap();
    assert!(known_pool_names(AccountHarness::Claude, get, &root).is_empty());
    assert!(known_pool_names(AccountHarness::Codex, get, &root).is_empty());
    // codex: 풀 설정이 없고 active.json 이 로그인 있는 계정을 가리키면 예약된 기본 풀 하나.
    fs::remove_file(root.join("pools.json")).unwrap();
    fs::create_dir_all(root.join("acct-c")).unwrap();
    fs::write(root.join("acct-c/auth.json"), "{}").unwrap();
    fs::write(root.join("active.json"), r#"{"active":"acct-c"}"#).unwrap();
    assert_eq!(
        known_pool_names(AccountHarness::Codex, get, &root),
        vec!["default".to_string()]
    );
    // 상한.
    fs::write(root.join("pools.json"), "{}").unwrap();
    for i in 0..20 {
        fs::create_dir_all(root.join(format!("p{i:02}/acct"))).unwrap();
    }
    assert_eq!(
        known_pool_names(AccountHarness::Claude, get, &root).len(),
        harkroom_accounts::MAX_REPORTED_POOLS
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn pool_sizes_count_accounts_and_login_traces_only() {
    use harkroom_accounts::{AccountHarness, PoolSize, known_pool_sizes, named_pool_size};
    let root = tmp("sizes");
    for a in ["acct-a", "acct-b", "acct-c"] {
        fs::create_dir_all(root.join("team").join(a)).unwrap();
    }
    fs::write(root.join("pools.json"), "{}").unwrap();
    // a: 자격 파일 · b: oauthAccount 객체 · c: 흔적 없음(oauthAccount 가 객체가 아님).
    fs::write(root.join("team/acct-a/.credentials.json"), "{}").unwrap();
    fs::write(
        root.join("team/acct-b/.claude.json"),
        r#"{"oauthAccount":{"emailAddress":"x"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("team/acct-c/.claude.json"),
        r#"{"oauthAccount":null}"#,
    )
    .unwrap();
    let want = PoolSize {
        accounts: 3,
        usable: 2,
    };
    assert_eq!(
        named_pool_size(AccountHarness::Claude, "team", env(&root), &root),
        Some(want)
    );
    assert_eq!(
        known_pool_sizes(AccountHarness::Claude, env(&root), &root),
        vec![("team".to_string(), want)]
    );
    // 모르는 풀은 크기가 없다(판정은 named_pool_known 과 같다).
    assert_eq!(
        named_pool_size(AccountHarness::Claude, "other", env(&root), &root),
        None
    );
    let _ = fs::remove_dir_all(&root);
}

/// 「끝까지 읽음」 — 빠진 이름을 「없음」으로 봐도 되는 때만 참이다.
#[test]
fn scan_is_complete_only_when_the_rest_is_known_to_be_absent() {
    use harkroom_accounts::{AccountHarness, MAX_REPORTED_POOLS, scan_pools};
    let root = tmp("complete");
    let scan = || {
        let s = scan_pools(AccountHarness::Claude, env(&root), &root);
        let names: Vec<String> = s.pools.into_iter().map(|(n, _)| n).collect();
        (names, s.complete)
    };
    // 폴더 없음 — 풀이 없는 것이다.
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(scan(), (vec![], true));
    // 풀이 아님 — 풀 설정이 없는 평평한 계정, 계정이 없는 풀, 문법 밖 이름, 파일.
    fs::create_dir_all(root.join("team/acct-a")).unwrap();
    assert_eq!(scan(), (vec![], true));
    fs::write(root.join("pools.json"), "{}").unwrap();
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join(".terminal/x")).unwrap();
    assert_eq!(scan(), (vec!["team".into()], true));
    // 판정 실패 — 계정이 있는데 풀로 풀리지 않는다.
    fs::create_dir_all(root.join("constructor/acct-a")).unwrap();
    assert_eq!(scan(), (vec!["team".into()], false));
    fs::remove_dir_all(root.join("constructor")).unwrap();
    // 깨진 풀 설정.
    fs::write(root.join("pools.json"), "{").unwrap();
    assert_eq!(scan(), (vec![], false));
    fs::write(root.join("pools.json"), "{}").unwrap();
    // 상한에서 잘림.
    for i in 0..MAX_REPORTED_POOLS {
        fs::create_dir_all(root.join(format!("p{i:02}/acct-a"))).unwrap();
    }
    let (names, complete) = scan();
    assert_eq!((names.len(), complete), (MAX_REPORTED_POOLS, false));
    let _ = fs::remove_dir_all(&root);
}

/// 못 읽음 — 뿌리나 풀 폴더 하나라도 열지 못하면 끝까지 읽은 것이 아니다.
#[cfg(unix)]
#[test]
fn scan_is_incomplete_when_a_folder_cannot_be_read() {
    use harkroom_accounts::{AccountHarness, scan_pools};
    use std::os::unix::fs::PermissionsExt;
    let root = tmp("unreadable");
    fs::write(root.join("pools.json"), "{}").unwrap();
    fs::create_dir_all(root.join("side/acct-b")).unwrap();
    fs::create_dir_all(root.join("team/acct-a")).unwrap();
    let mode = |p: &Path, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    for dir in [root.join("team"), root.clone()] {
        mode(&dir, 0o000);
        // root 로 도는 CI 는 권한을 보지 않는다 — 그때는 잴 수 없다.
        let blocked = fs::read_dir(&dir).is_err();
        let s = scan_pools(AccountHarness::Claude, env(&root), &root);
        mode(&dir, 0o755);
        if blocked {
            assert!(!s.complete, "못 읽은 폴더가 있는데 끝까지 읽었다고 했다");
        }
    }
    assert!(scan_pools(AccountHarness::Claude, env(&root), &root).complete);
    let _ = fs::remove_dir_all(&root);
}

/// codex 는 풀 설정이 없어도 `active.json` 에서 기본 풀이 온다 — 그 파일이 깨졌으면 모르는 것이다.
#[test]
fn codex_scan_is_incomplete_when_active_json_is_broken() {
    use harkroom_accounts::{AccountHarness, scan_pools};
    let root = tmp("codex-active");
    let get =
        |k: &str| (k == "HARKROOM_CODEX_ACCOUNTS_DIR").then(|| root.to_string_lossy().into_owned());
    assert!(scan_pools(AccountHarness::Codex, get, &root).complete);
    fs::write(root.join("active.json"), "{").unwrap();
    assert!(!scan_pools(AccountHarness::Codex, get, &root).complete);
    fs::create_dir_all(root.join("acct-a")).unwrap();
    fs::write(root.join("acct-a/auth.json"), "{}").unwrap();
    fs::write(root.join("active.json"), r#"{"active":"acct-a"}"#).unwrap();
    let s = scan_pools(AccountHarness::Codex, get, &root);
    assert_eq!((s.pools.len(), s.complete), (1, true));
    let _ = fs::remove_dir_all(&root);
}

/// 끊긴 링크는 「없음」이 아니다(빠진 외장 디스크 등) — 풀 폴더·풀 안 계정·계정 뿌리·뿌리의 윗자리·설정 파일.
#[cfg(unix)]
#[test]
fn scan_is_incomplete_when_a_link_is_broken() {
    use harkroom_accounts::{AccountHarness, scan_pools};
    use std::os::unix::fs::symlink;
    let base = tmp("broken-link");
    let gone = base.join("gone");
    let complete = |root: &Path| scan_pools(AccountHarness::Claude, env(root), root).complete;
    let root = base.join("root");
    fs::create_dir_all(root.join("team/acct-a")).unwrap();
    fs::write(root.join("pools.json"), "{}").unwrap();
    assert!(complete(&root));
    // 풀 폴더. 링크까지 지우면 정말 없는 것이다.
    symlink(&gone, root.join("side")).unwrap();
    assert!(!complete(&root), "풀 폴더");
    fs::remove_file(root.join("side")).unwrap();
    assert!(complete(&root));
    // 풀 안의 계정.
    fs::create_dir_all(root.join("side")).unwrap();
    symlink(&gone, root.join("side/acct-b")).unwrap();
    assert!(!complete(&root), "풀 안 계정");
    fs::remove_file(root.join("side/acct-b")).unwrap();
    assert!(complete(&root));
    // 계정 뿌리와 그 윗자리.
    let link = base.join("link");
    symlink(&gone, &link).unwrap();
    assert!(!complete(&link), "계정 뿌리");
    assert!(!complete(&link.join("accounts")), "뿌리의 윗자리");
    // 링크가 살아 있으면 그 아래에 없는 것은 정말 없다.
    fs::remove_file(&link).unwrap();
    symlink(&root, &link).unwrap();
    assert!(complete(&link));
    assert!(complete(&link.join("accounts")));
    // 풀 설정 파일.
    fs::remove_file(root.join("pools.json")).unwrap();
    symlink(&gone, root.join("pools.json")).unwrap();
    assert!(!complete(&root), "풀 설정 파일");
    let _ = fs::remove_dir_all(&base);
}

/// codex 에 풀 설정이 없고 `active.json` 이 가리키는 계정을 못 읽으면 기본 풀이 없는 것이 아니라 모르는 것이다.
#[cfg(unix)]
#[test]
fn codex_scan_is_incomplete_when_the_active_account_cannot_be_read() {
    use harkroom_accounts::{AccountHarness, scan_pools};
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tmp("codex-unreadable");
    let get =
        |k: &str| (k == "HARKROOM_CODEX_ACCOUNTS_DIR").then(|| root.to_string_lossy().into_owned());
    let scan = || {
        let s = scan_pools(AccountHarness::Codex, get, &root);
        (s.pools.len(), s.complete)
    };
    fs::write(root.join("active.json"), r#"{"active":"acct-a"}"#).unwrap();
    // 계정 폴더나 로그인이 정말 없으면 기본 풀도 없다.
    assert_eq!(scan(), (0, true));
    fs::create_dir_all(root.join("acct-a")).unwrap();
    assert_eq!(scan(), (0, true));
    // 로그인은 있는데 폴더를 못 연다 — 평평한 자리와 옮기는 중의 `default/` 자리 둘 다.
    for dir in [root.join("acct-a"), root.join("default/acct-a")] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("auth.json"), "{}").unwrap();
        assert_eq!(scan(), (1, true));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
        // root 로 도는 CI 는 권한을 보지 않는다 — 그때는 잴 수 없다.
        let blocked = fs::read_dir(&dir).is_err();
        let got = scan();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if blocked {
            assert_eq!(
                got,
                (0, false),
                "못 읽은 계정이 있는데 끝까지 읽었다고 했다"
            );
        }
        fs::remove_file(dir.join("auth.json")).unwrap();
    }
    // 끊긴 링크.
    fs::remove_dir_all(root.join("acct-a")).unwrap();
    symlink(root.join("gone"), root.join("acct-a")).unwrap();
    assert_eq!(scan(), (0, false));
    let _ = fs::remove_dir_all(&root);
}

/// 사람이 지운 풀만 「지움」으로 읽는다 — 다시 생기면 표식을 거두고, 계정이 남아 모르면 싣지 않는다.
#[test]
fn removed_pools_follow_the_marker_not_the_missing_folder() {
    use harkroom_accounts::{AccountHarness, mark_pool_removed, removed_pools};
    let home = std::env::temp_dir().join(format!("hk-removed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let root = home.join("accts");
    std::fs::create_dir_all(root.join("team/acct-a")).unwrap();
    std::fs::write(root.join("pools.json"), "{}").unwrap();
    let dir = root.to_string_lossy().into_owned();
    let get = move |k: &str| (k == "HARKROOM_CLAUDE_ACCOUNTS_DIR").then(|| dir.clone());
    let read = || removed_pools(AccountHarness::Claude, &get, &home);
    // 폴더만 사라진 것은 지운 것이 아니다.
    std::fs::remove_dir_all(root.join("team")).unwrap();
    assert!(read().is_empty());
    // 지웠다고 적으면 되풀이해 읽힌다. 설정이 빈 폴더를 다시 만들어도 그대로다.
    mark_pool_removed(&root, "team").unwrap();
    assert_eq!(read(), vec!["team".to_string()]);
    std::fs::create_dir_all(root.join("team")).unwrap();
    assert_eq!(read(), vec!["team".to_string()]);
    // 같은 이름의 풀이 다시 생기면 거둔다 — 그 뒤 폴더가 사라져도 지운 것이 아니다.
    std::fs::create_dir_all(root.join("team/acct-b")).unwrap();
    assert!(read().is_empty());
    std::fs::remove_dir_all(root.join("team")).unwrap();
    assert!(read().is_empty());
    assert!(mark_pool_removed(&root, "../x").is_err());
    let _ = std::fs::remove_dir_all(&home);
}
