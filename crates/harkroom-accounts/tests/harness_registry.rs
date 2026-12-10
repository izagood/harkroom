//! 하네스 등록부(H11a) + codex 옛 꼴 → `default` 풀 옮기기. 실제 디렉터리로 잰다.
use harkroom_accounts::{
    AccountHarness, CODEX_DEFAULT_POOL, HARNESS_REGISTRY, LegacyLayout, MigrateOutcome,
    account_harness_of_server, is_account_name, known_pool_names, known_pool_sizes,
    migrate_legacy_layout, named_pool_known, pools_file_path,
};
use std::fs;
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-acct-reg-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn env(root: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |k| {
        (k == AccountHarness::Codex.accounts_dir_env()).then(|| root.to_string_lossy().into_owned())
    }
}

/// 옛 꼴: `<뿌리>/<계정>/auth.json` + `active.json`.
fn flat(root: &Path, accounts: &[&str], active: &str) {
    for a in accounts {
        fs::create_dir_all(root.join(a)).unwrap();
        fs::write(root.join(a).join("auth.json"), b"{}").unwrap();
    }
    fs::write(
        root.join("active.json"),
        format!("{{\"active\":\"{active}\"}}"),
    )
    .unwrap();
}

#[test]
fn registry_rows_are_unique_and_cover_all() {
    assert_eq!(HARNESS_REGISTRY.len(), AccountHarness::ALL.len());
    for (row, h) in HARNESS_REGISTRY.iter().zip(AccountHarness::ALL) {
        assert_eq!(row.harness, h, "ALL 은 등록부 순서");
        assert_eq!(h.spec(), row);
        assert!(is_account_name(row.id));
        assert_eq!(AccountHarness::parse(row.id), Some(h));
        assert_eq!(AccountHarness::from_runner_id(row.runner_id), Some(h));
        assert_eq!(account_harness_of_server(row.runner_id), Some(h));
        assert!(
            row.accounts_dir.ends_with("-accounts"),
            "K1: <dir>-accounts"
        );
        let n = HARNESS_REGISTRY
            .iter()
            .filter(|r| {
                r.id == row.id
                    || r.runner_id == row.runner_id
                    || r.accounts_dir == row.accounts_dir
                    || r.accounts_dir_env == row.accounts_dir_env
            })
            .count();
        assert_eq!(n, 1, "등록부 키가 겹친다: {}", row.id);
        let j = row.to_json();
        assert_eq!(j["harness"], row.id);
        assert!(j.get("accountsDir").is_none(), "경로·env 는 싣지 않는다");
    }
    // 러너 id 와 저장 이름은 섞지 않는다.
    assert_eq!(AccountHarness::from_runner_id("claude"), None);
    assert_eq!(AccountHarness::parse("claude-code"), None);
    assert_eq!(AccountHarness::from_runner_id("gemini"), None);
}

#[test]
fn only_codex_has_legacy_flat_layout() {
    assert_eq!(AccountHarness::Claude.spec().legacy, LegacyLayout::None);
    assert_eq!(
        AccountHarness::Codex.spec().legacy,
        LegacyLayout::FlatActive
    );
    let home = tmp("claude-skip");
    assert_eq!(
        migrate_legacy_layout(AccountHarness::Claude, |_| None, &home),
        Ok(MigrateOutcome::NotNeeded)
    );
}

/// 운영 꼴: 평평한 활성 계정 하나 → 서버가 본 풀 이름은 옮기기 전후 모두 `default`(정체 보존).
#[test]
fn codex_flat_migrates_to_default_pool_and_name_stays_default() {
    let root = tmp("one");
    flat(&root, &["acct-a"], "acct-a");
    let h = AccountHarness::Codex;
    assert_eq!(
        known_pool_names(h, env(&root), &root),
        vec![CODEX_DEFAULT_POOL]
    );

    let out = migrate_legacy_layout(h, env(&root), &root).unwrap();
    assert_eq!(out, MigrateOutcome::Migrated { accounts: 1 });
    assert!(root.join("default/acct-a/auth.json").is_file());
    assert!(!root.join("acct-a").exists());
    assert!(!root.join(".pool-migrate.lock").exists());
    assert!(pools_file_path(h, &root, env(&root)).unwrap().is_file());

    let sizes = known_pool_sizes(h, env(&root), &root);
    assert_eq!(sizes.len(), 1);
    assert_eq!(sizes[0].0, CODEX_DEFAULT_POOL);
    assert_eq!((sizes[0].1.accounts, sizes[0].1.usable), (1, 1));
    // 다시 불러도 같다.
    assert_eq!(
        migrate_legacy_layout(h, env(&root), &root),
        Ok(MigrateOutcome::NotNeeded)
    );
}

#[test]
fn codex_migration_puts_active_first_in_order() {
    let root = tmp("many");
    flat(&root, &["a1", "b2", "c3"], "b2");
    let h = AccountHarness::Codex;
    assert_eq!(
        migrate_legacy_layout(h, env(&root), &root),
        Ok(MigrateOutcome::Migrated { accounts: 3 })
    );
    let cfg: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("pools.json")).unwrap()).unwrap();
    assert_eq!(cfg["defaultPool"], "default");
    assert_eq!(
        cfg["order"]["default"],
        serde_json::json!(["b2", "a1", "c3"])
    );
    assert!(cfg.get("agents").is_none(), "K3: agents 맵은 쓰지 않는다");
}

/// 확정점(풀 설정 쓰기) 앞에서 죽은 꼴: 일부는 `default/` 로, 활성은 이미 옮겨졌고 풀 설정은 없다.
/// 그 사이에도 `default` 풀은 보이고, 다시 돌리면 끝까지 간다.
#[test]
fn codex_crash_before_commit_point_keeps_pool_and_resumes() {
    let root = tmp("crash");
    flat(&root, &["a1", "b2"], "b2");
    fs::create_dir_all(root.join("default")).unwrap();
    fs::rename(root.join("a1"), root.join("default/a1")).unwrap();
    fs::rename(root.join("b2"), root.join("default/b2")).unwrap();
    let h = AccountHarness::Codex;
    assert!(
        named_pool_known(h, CODEX_DEFAULT_POOL, env(&root), &root),
        "옮기는 중에도 default 풀"
    );

    assert_eq!(
        migrate_legacy_layout(h, env(&root), &root),
        Ok(MigrateOutcome::Migrated { accounts: 2 })
    );
    assert_eq!(
        known_pool_names(h, env(&root), &root),
        vec![CODEX_DEFAULT_POOL]
    );
}

/// 활성 계정을 옮기기 전에 죽은 꼴 — 활성 계정은 제자리에 있어 물러섬이 찾는다.
#[test]
fn codex_crash_before_active_moves() {
    let root = tmp("crash2");
    flat(&root, &["a1", "b2"], "b2");
    fs::create_dir_all(root.join("default")).unwrap();
    fs::rename(root.join("a1"), root.join("default/a1")).unwrap();
    let h = AccountHarness::Codex;
    assert!(named_pool_known(h, CODEX_DEFAULT_POOL, env(&root), &root));
    assert_eq!(
        migrate_legacy_layout(h, env(&root), &root),
        Ok(MigrateOutcome::Migrated { accounts: 2 })
    );
    assert!(root.join("default/b2/auth.json").is_file());
}

#[test]
fn codex_lock_held_by_other_process_skips() {
    let root = tmp("lock");
    flat(&root, &["a1"], "a1");
    fs::write(root.join(".pool-migrate.lock"), b"1").unwrap();
    let h = AccountHarness::Codex;
    assert_eq!(
        migrate_legacy_layout(h, env(&root), &root),
        Ok(MigrateOutcome::Locked)
    );
    assert!(root.join("a1").is_dir(), "손대지 않는다");
}

#[test]
fn codex_empty_or_missing_root_writes_nothing() {
    let home = tmp("empty");
    let root = home.join("nope");
    let h = AccountHarness::Codex;
    assert_eq!(
        migrate_legacy_layout(h, env(&root), &home),
        Ok(MigrateOutcome::Empty)
    );
    fs::create_dir_all(&root).unwrap();
    assert_eq!(
        migrate_legacy_layout(h, env(&root), &home),
        Ok(MigrateOutcome::Empty)
    );
    assert!(!root.join("pools.json").exists());
}

#[test]
fn codex_flat_account_named_default_is_refused() {
    let root = tmp("named-default");
    flat(&root, &["default"], "default");
    let h = AccountHarness::Codex;
    assert!(migrate_legacy_layout(h, env(&root), &root).is_err());
    assert!(root.join("default/auth.json").is_file(), "손대지 않는다");
}

#[test]
fn codex_per_community_is_skipped() {
    let root = tmp("percomm");
    flat(&root, &["a1"], "a1");
    let get = |k: &str| match k {
        "HARKROOM_OPERATOR_PER_COMMUNITY" => Some("1".to_string()),
        "HARKROOM_OPERATOR_ROOT" => Some("/x".to_string()),
        k if k == AccountHarness::Codex.accounts_dir_env() => {
            Some(root.to_string_lossy().into_owned())
        }
        _ => None,
    };
    assert_eq!(
        migrate_legacy_layout(AccountHarness::Codex, get, &root),
        Ok(MigrateOutcome::SkippedPerCommunity)
    );
}

#[cfg(unix)]
#[test]
fn codex_default_slot_that_is_a_symlink_is_refused() {
    let root = tmp("default-link");
    let elsewhere = tmp("default-link-target");
    flat(&root, &["a1"], "a1");
    std::os::unix::fs::symlink(&elsewhere, root.join(CODEX_DEFAULT_POOL)).unwrap();
    assert!(migrate_legacy_layout(AccountHarness::Codex, env(&root), &root).is_err());
    assert!(
        root.join("a1/auth.json").is_file(),
        "링크 너머로 옮기지 않는다"
    );
    assert!(!elsewhere.join("a1").exists());
    assert!(!root.join("pools.json").exists());
}

#[test]
fn codex_default_slot_that_is_a_file_is_refused() {
    let root = tmp("default-file");
    flat(&root, &["a1"], "a1");
    fs::write(root.join(CODEX_DEFAULT_POOL), b"x").unwrap();
    assert!(migrate_legacy_layout(AccountHarness::Codex, env(&root), &root).is_err());
    assert!(root.join("a1/auth.json").is_file());
}

#[test]
fn legacy_store_dir_uses_root_in_per_community_mode() {
    let root = tmp("legacy-percomm");
    flat(&root, &["a1"], "a1");
    let h = AccountHarness::Codex;
    assert!(matches!(
        migrate_legacy_layout(h, env(&root), &root),
        Ok(MigrateOutcome::Migrated { .. })
    ));
    assert_eq!(
        harkroom_accounts::legacy_store_dir(h, &root, env(&root)),
        root.join(CODEX_DEFAULT_POOL)
    );
    let per = |k: &str| match k {
        "HARKROOM_OPERATOR_PER_COMMUNITY" => Some("1".to_string()),
        k if k == AccountHarness::Codex.accounts_dir_env() => {
            Some(root.to_string_lossy().into_owned())
        }
        _ => None,
    };
    assert_eq!(harkroom_accounts::legacy_store_dir(h, &root, per), root);
}

/// H11c — opencode·kilo·pi·omp 줄. 12-10 실측의 흔적 규칙과 「풀 설정 없으면 빈 축」, 러너 연결 전 `pool_turns` 거짓.
#[test]
fn h11c_rows_markers_and_closed_lane() {
    use harkroom_accounts::{
        HomeKind, LoggedInMarker, UsageKind, account_logged_in, load_account_lane,
    };
    for h in [
        AccountHarness::Opencode,
        AccountHarness::Kilo,
        AccountHarness::Pi,
        AccountHarness::Omp,
    ] {
        let s = h.spec();
        assert_eq!(s.usage, UsageKind::Unknown, "K4: {}", s.id);
        assert_eq!(s.legacy, LegacyLayout::None, "{}", s.id);
        // H11c-2 C — opencode·kilo·pi 는 러너 연결을 켰다. omp 는 D(s148)까지 꺼져 있다.
        assert_eq!(s.pool_turns, h != AccountHarness::Omp, "{}", s.id);
        assert_eq!(s.runner_id, s.id);
    }
    assert_eq!(
        AccountHarness::Opencode.spec().home,
        HomeKind::Env("XDG_DATA_HOME")
    );
    assert_eq!(
        AccountHarness::Omp.spec().home,
        HomeKind::Env("PI_CODING_AGENT_DIR")
    );
    assert_eq!(
        AccountHarness::Omp.spec().logged_in,
        LoggedInMarker::Unknown
    );
    assert!(AccountHarness::Claude.spec().pool_turns && AccountHarness::Codex.spec().pool_turns);

    let d = tmp("h11c-markers");
    // opencode·kilo: `<계정>/<app>/auth.json`.
    let oc = d.join("oc");
    fs::create_dir_all(oc.join("opencode")).unwrap();
    assert!(!account_logged_in(AccountHarness::Opencode, &oc));
    fs::write(oc.join("opencode/auth.json"), b"{\"x\":{}}").unwrap();
    assert!(account_logged_in(AccountHarness::Opencode, &oc));
    assert!(!account_logged_in(AccountHarness::Kilo, &oc));
    // pi: 저절로 생기는 `{}` 는 로그인이 아니다.
    let pi = d.join("pi");
    fs::create_dir_all(&pi).unwrap();
    assert!(!account_logged_in(AccountHarness::Pi, &pi));
    fs::write(pi.join("auth.json"), b"{}").unwrap();
    assert!(!account_logged_in(AccountHarness::Pi, &pi));
    fs::write(pi.join("auth.json"), b"[1]").unwrap();
    assert!(!account_logged_in(AccountHarness::Pi, &pi));
    fs::write(pi.join("auth.json"), b"{\"anthropic\":{}}").unwrap();
    assert!(account_logged_in(AccountHarness::Pi, &pi));
    // omp: 가릴 수 없다 — 계정 폴더가 있으면 센다.
    assert!(account_logged_in(AccountHarness::Omp, &pi));
    assert!(!account_logged_in(AccountHarness::Omp, &d.join("nope")));

    // 풀 설정 파일이 없으면 평평한 계정이 있어도 빈 축(닫힌 쪽) — 있으면 claude 와 같은 풀 해석.
    let root = d.join("opencode-accounts");
    fs::create_dir_all(root.join("team").join("a1")).unwrap();
    let none = |_: &str| None;
    let lane = load_account_lane(
        AccountHarness::Opencode,
        &root,
        "",
        Some("team"),
        None,
        none,
    )
    .unwrap();
    assert!(lane.pool.is_none() && lane.accounts.is_empty());
    fs::write(root.join("pools.json"), b"{\"defaultPool\":\"team\"}").unwrap();
    let lane = load_account_lane(
        AccountHarness::Opencode,
        &root,
        "",
        Some("team"),
        None,
        none,
    )
    .unwrap();
    assert_eq!(lane.pool.as_deref(), Some("team"));
    assert_eq!(lane.accounts.len(), 1);
    assert_eq!(lane.accounts[0].config_dir, root.join("team").join("a1"));
    let env = |k: &str| {
        (k == "HARKROOM_OPENCODE_ACCOUNTS_DIR").then(|| root.to_string_lossy().into_owned())
    };
    assert!(named_pool_known(
        AccountHarness::Opencode,
        "team",
        env,
        Path::new("/nonexistent")
    ));
    let sizes = known_pool_sizes(AccountHarness::Opencode, env, Path::new("/nonexistent"));
    assert_eq!(sizes.len(), 1);
    assert_eq!((sizes[0].1.accounts, sizes[0].1.usable), (1, 0));
    let _ = fs::remove_dir_all(&d);
}
