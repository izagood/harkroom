use super::*;
use std::os::unix::fs::PermissionsExt;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hk-codexhome-{name}-{}-{}",
        std::process::id(),
        tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn login(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("auth.json"), "{}").unwrap();
}

#[test]
fn account_name_grammar_matches_ts() {
    assert!(is_account_name("work-1"));
    for bad in ["", "Work", "a/b", "..", "a_b", &"a".repeat(33)] {
        assert!(!is_account_name(bad), "{bad:?}");
    }
}

#[test]
fn roots_follow_env() {
    let e = env(&[("HOME", "/h")]);
    assert_eq!(source_codex_home(&e), PathBuf::from("/h/.codex"));
    assert_eq!(
        codex_accounts_root(&e),
        PathBuf::from("/h/.harkroom-agent/codex-accounts")
    );
    let e = env(&[
        ("HOME", "/h"),
        ("CODEX_HOME", "/x/./c/"),
        ("HARKROOM_CODEX_ACCOUNTS_DIR", "/a/../acc"),
    ]);
    assert_eq!(source_codex_home(&e), PathBuf::from("/x/c"));
    assert_eq!(codex_accounts_root(&e), PathBuf::from("/acc"));
}

#[test]
fn active_file_per_community() {
    let root = Path::new("/acc");
    assert_eq!(
        codex_active_file_path(root, &env(&[])).unwrap(),
        PathBuf::from("/acc/active.json")
    );
    let on = env(&[(PER_COMMUNITY_ENV, "1"), (OPERATOR_ROOT_ENV, "/r/x/")]);
    assert_eq!(
        codex_active_file_path(root, &on).unwrap(),
        PathBuf::from("/r/x/codex-active.json")
    );
    let bad = env(&[(PER_COMMUNITY_ENV, "1"), (OPERATOR_ROOT_ENV, "rel")]);
    assert!(codex_active_file_path(root, &bad).is_err());
}

#[test]
fn auth_source_falls_back_to_system() {
    let d = tmp("src");
    let acc = d.join("acc");
    let e = env(&[
        ("HOME", "/h"),
        ("CODEX_HOME", "/sys"),
        ("HARKROOM_CODEX_ACCOUNTS_DIR", acc.to_str().unwrap()),
    ]);
    let system = AuthSource {
        home: PathBuf::from("/sys"),
        account: None,
    };
    // 파일 없음
    assert_eq!(codex_auth_source(&e), system);
    fs::create_dir_all(&acc).unwrap();
    // 깨진 파일
    fs::write(acc.join("active.json"), "{").unwrap();
    assert_eq!(codex_auth_source(&e), system);
    // 문법 밖 이름(경로 칸)
    fs::write(acc.join("active.json"), r#"{"active":"../x"}"#).unwrap();
    assert_eq!(codex_auth_source(&e), system);
    // 계정은 있는데 로그인 없음
    fs::write(acc.join("active.json"), r#"{"active":"work"}"#).unwrap();
    assert_eq!(codex_auth_source(&e), system);
    login(&acc.join("work"));
    assert_eq!(
        codex_auth_source(&e),
        AuthSource {
            home: acc.join("work"),
            account: Some("work".into())
        }
    );
    // 스위치가 켜졌는데 뿌리가 틀리면 던지지 않고 시스템
    let mut e2 = e.clone();
    e2.insert(PER_COMMUNITY_ENV.into(), "1".into());
    assert_eq!(codex_auth_source(&e2), system);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn ensure_home_links_only_when_login_exists() {
    let d = tmp("ensure");
    let home = d.join("agent/codex-home");
    let src = d.join("sys");
    ensure_codex_home(&home, &src, &KnownHomes::default()).unwrap();
    assert_eq!(
        fs::metadata(&home).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(
        fs::symlink_metadata(home.join("auth.json")).is_err(),
        "원본이 없으면 만들지 않는다"
    );
    login(&src);
    ensure_codex_home(&home, &src, &KnownHomes::default()).unwrap();
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        src.join("auth.json")
    );
    // 같은 자리면 그대로
    ensure_codex_home(&home, &src, &KnownHomes::default()).unwrap();
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn ensure_home_keeps_dedicated_login_file() {
    let d = tmp("file");
    let home = d.join("h");
    let src = d.join("sys");
    login(&src);
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("auth.json"), "mine").unwrap();
    ensure_codex_home(&home, &src, &KnownHomes::default()).unwrap();
    assert_eq!(fs::read_to_string(home.join("auth.json")).unwrap(), "mine");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn ensure_home_switches_between_known_places_only() {
    let d = tmp("switch");
    let home = d.join("h");
    let sys = d.join("sys");
    let acc = d.join("acc");
    login(&sys);
    login(&acc.join("a"));
    login(&acc.join("b"));
    let known = KnownHomes {
        homes: vec![sys.clone()],
        accounts_root: Some(acc.clone()),
    };
    ensure_codex_home(&home, &sys, &known).unwrap();
    ensure_codex_home(&home, &acc.join("a"), &known).unwrap();
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        acc.join("a/auth.json")
    );
    ensure_codex_home(&home, &acc.join("b"), &known).unwrap();
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        acc.join("b/auth.json")
    );
    ensure_codex_home(&home, &sys, &known).unwrap();
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        sys.join("auth.json")
    );
    // 임시 링크가 남지 않는다
    let left: Vec<_> = fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    // 모르는 자리를 가리키면 고치지 않고 실패
    let stranger = d.join("stranger");
    login(&stranger);
    fs::remove_file(home.join("auth.json")).unwrap();
    symlink(stranger.join("auth.json"), home.join("auth.json")).unwrap();
    let err = ensure_codex_home(&home, &sys, &known).unwrap_err();
    assert!(
        matches!(err, CodexHomeError::UnexpectedAuthLink { .. }),
        "{err}"
    );
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        stranger.join("auth.json")
    );
    // 계정 뿌리 아래라도 한 단계 더 깊으면 모르는 자리
    login(&acc.join("a/deep"));
    fs::remove_file(home.join("auth.json")).unwrap();
    symlink(acc.join("a/deep/auth.json"), home.join("auth.json")).unwrap();
    assert!(ensure_codex_home(&home, &sys, &known).is_err());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn sync_follows_active_account() {
    let d = tmp("sync");
    let home = d.join("h");
    let sys = d.join("sys");
    let acc = d.join("acc");
    login(&sys);
    login(&acc.join("work"));
    let e = env(&[
        ("HOME", "/h"),
        ("CODEX_HOME", sys.to_str().unwrap()),
        ("HARKROOM_CODEX_ACCOUNTS_DIR", acc.to_str().unwrap()),
    ]);
    assert_eq!(sync_codex_auth(&home, &e).unwrap(), None);
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        sys.join("auth.json")
    );
    fs::write(acc.join("active.json"), r#"{"active":"work"}"#).unwrap();
    assert_eq!(sync_codex_auth(&home, &e).unwrap(), Some("work".into()));
    assert_eq!(
        fs::read_link(home.join("auth.json")).unwrap(),
        acc.join("work/auth.json")
    );
    assert_eq!(codex_sessions_dir(&home), home.join("sessions"));
    let _ = fs::remove_dir_all(&d);
}

/// 계정 둘 + 시스템 로그인이 있는 자리. (뿌리, 계정 없는 홈, env)
fn two_accounts(name: &str) -> (PathBuf, PathBuf, Env) {
    let d = tmp(name);
    let sys = d.join("sys");
    let acc = d.join("acc");
    login(&sys);
    login(&acc.join("aa"));
    login(&acc.join("bb"));
    let e = env(&[
        ("HOME", "/h"),
        ("CODEX_HOME", sys.to_str().unwrap()),
        ("HARKROOM_CODEX_ACCOUNTS_DIR", acc.to_str().unwrap()),
    ]);
    let base = d.join("state/codex-home");
    (d, base, e)
}

#[test]
fn account_homes_are_separate_and_never_repointed() {
    let (d, base, e) = two_accounts("acct-two");
    let (ha, ra) = ensure_codex_account_home(&base, "aa", &e).unwrap();
    assert!(!ra);
    assert_eq!(ha, d.join("state/codex-homes/aa"));
    let link_a = fs::read_link(ha.join("auth.json")).unwrap();
    assert_eq!(link_a, d.join("acc/aa/auth.json"));
    // B 를 준비해도 A 의 링크는 그대로다.
    let (hb, _) = ensure_codex_account_home(&base, "bb", &e).unwrap();
    assert_ne!(ha, hb);
    assert_eq!(
        fs::read_link(hb.join("auth.json")).unwrap(),
        d.join("acc/bb/auth.json")
    );
    assert_eq!(fs::read_link(ha.join("auth.json")).unwrap(), link_a);
    assert_eq!(
        fs::metadata(&ha).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // 계정 없는 홈에는 계정 링크가 생기지 않는다.
    assert!(fs::symlink_metadata(base.join("auth.json")).is_err());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn account_home_repairs_wrong_link_and_regular_file() {
    let (d, base, e) = two_accounts("acct-repair");
    let (ha, _) = ensure_codex_account_home(&base, "aa", &e).unwrap();
    let auth = ha.join("auth.json");
    // 다른 계정을 가리키는 링크 → 제 계정으로 고친다.
    fs::remove_file(&auth).unwrap();
    symlink(d.join("acc/bb/auth.json"), &auth).unwrap();
    assert!(!ensure_codex_account_home(&base, "aa", &e).unwrap().1);
    assert_eq!(fs::read_link(&auth).unwrap(), d.join("acc/aa/auth.json"));
    // 일반 파일(codex 가 링크를 파일로 바꿔 쓴 것) → 링크로 되돌리고 알린다.
    fs::remove_file(&auth).unwrap();
    fs::write(&auth, "{}").unwrap();
    assert!(ensure_codex_account_home(&base, "aa", &e).unwrap().1);
    assert_eq!(fs::read_link(&auth).unwrap(), d.join("acc/aa/auth.json"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn account_homes_share_one_sessions_dir() {
    let (d, base, e) = two_accounts("acct-sessions");
    let (ha, _) = ensure_codex_account_home(&base, "aa", &e).unwrap();
    let (hb, _) = ensure_codex_account_home(&base, "bb", &e).unwrap();
    let shared = codex_sessions_dir(&base);
    assert_eq!(fs::read_link(codex_sessions_dir(&ha)).unwrap(), shared);
    assert_eq!(fs::read_link(codex_sessions_dir(&hb)).unwrap(), shared);
    fs::write(codex_sessions_dir(&ha).join("rollout-x.jsonl"), "{}").unwrap();
    assert!(codex_sessions_dir(&hb).join("rollout-x.jsonl").exists());
    assert!(shared.join("rollout-x.jsonl").exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn account_home_rejects_invalid_names() {
    let (d, base, e) = two_accounts("acct-name");
    for bad in ["", "..", "a/b", "../aa", "Aa", "a.b"] {
        assert!(
            matches!(
                ensure_codex_account_home(&base, bad, &e),
                Err(CodexHomeError::InvalidAccountName)
            ),
            "{bad}"
        );
    }
    assert!(!d.join("state/codex-homes").exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn system_home_keeps_legacy_rules_and_never_follows_accounts() {
    let (d, base, e) = two_accounts("acct-legacy");
    fs::write(d.join("acc/active.json"), r#"{"active":"aa"}"#).unwrap();
    // 활성 계정이 있어도 계정 없는 홈은 시스템 로그인만 가리킨다.
    sync_codex_system_auth(&base, &e).unwrap();
    let auth = base.join("auth.json");
    assert_eq!(fs::read_link(&auth).unwrap(), d.join("sys/auth.json"));
    // 예전 러너가 남긴 계정 링크는 시스템으로 돌린다.
    fs::remove_file(&auth).unwrap();
    symlink(d.join("acc/aa/auth.json"), &auth).unwrap();
    sync_codex_system_auth(&base, &e).unwrap();
    assert_eq!(fs::read_link(&auth).unwrap(), d.join("sys/auth.json"));
    // 일반 파일(Harkroom 전용 로그인)은 예전대로 보존한다.
    fs::remove_file(&auth).unwrap();
    fs::write(&auth, "dedicated").unwrap();
    sync_codex_system_auth(&base, &e).unwrap();
    assert_eq!(fs::read_to_string(&auth).unwrap(), "dedicated");
    // 시스템 로그인이 없으면 묵은 계정 링크를 지운다.
    fs::remove_file(&auth).unwrap();
    symlink(d.join("acc/aa/auth.json"), &auth).unwrap();
    fs::remove_file(d.join("sys/auth.json")).unwrap();
    sync_codex_system_auth(&base, &e).unwrap();
    assert!(fs::symlink_metadata(&auth).is_err());
    let _ = fs::remove_dir_all(&d);
}
