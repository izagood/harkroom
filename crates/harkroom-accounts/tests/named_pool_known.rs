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
