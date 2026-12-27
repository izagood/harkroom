//! F4·F5 — 풀 설정이 없는 codex 의 예약된 기본 풀(`default`)을 오퍼레이터(`named_pool_size`)와
//! 러너(`load_account_lane`)가 **같게** 판정한다. 옮기기(H11a) 전·중간·후 셋 다 축이 계정 하나다.
use harkroom_accounts::{
    AccountHarness, CODEX_DEFAULT_POOL, MigrateOutcome, PoolSize, accounts_root, load_account_lane,
    migrate_legacy_layout, named_pool_size,
};
use std::fs;
use std::path::{Path, PathBuf};

const H: AccountHarness = AccountHarness::Codex;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-acct-f4-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn env(root: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |k| (k == H.accounts_dir_env()).then(|| root.to_string_lossy().into_owned())
}

/// 러너 판정 — 그 턴의 강제 풀로 축을 푼다(`account_lane.rs` `lane_for_turn` 과 같은 부름). `Err` 는 러너가
/// 그 턴을 빈 축으로 닫는 것과 같으므로 「풀 없음」으로 읽는다.
fn runner(root: &Path, pool: &str) -> (Option<String>, Vec<PathBuf>) {
    let r = accounts_root(H, env(root), root);
    match load_account_lane(H, &r, "agent", Some(pool), None, env(root)) {
        Ok(l) => (
            l.pool,
            l.accounts.into_iter().map(|a| a.config_dir).collect(),
        ),
        Err(_) => (None, vec![]),
    }
}

/// 오퍼레이터 판정 — 서버에 「있음」으로 알리는 크기.
fn operator(root: &Path, pool: &str) -> Option<PoolSize> {
    named_pool_size(H, pool, env(root), root)
}

/// 두 판정이 같다: 오퍼레이터가 있다고 하면 러너도 그 풀로 계정 수만큼 풀고, 없다고 하면 러너도 못 푼다.
fn agree(root: &Path, pool: &str) -> usize {
    let (p, accts) = runner(root, pool);
    match operator(root, pool) {
        Some(size) => {
            assert_eq!(p.as_deref(), Some(pool), "러너가 그 풀로 풀어야 한다");
            assert_eq!(size.accounts as usize, accts.len());
            accts.len()
        }
        None => {
            assert!(
                p.as_deref() != Some(pool) || accts.is_empty(),
                "오퍼레이터가 없다고 한 풀을 러너가 풀었다"
            );
            0
        }
    }
}

fn one_flat_account(root: &Path) {
    fs::create_dir_all(root.join("work")).unwrap();
    fs::write(root.join("work/auth.json"), "{}").unwrap();
    fs::write(root.join("active.json"), r#"{"active":"work"}"#).unwrap();
}

#[test]
fn before_migration_flat_active_account_is_the_default_pool() {
    let root = tmp("before");
    one_flat_account(&root);
    assert!(!root.join("pools.json").exists());

    assert_eq!(
        operator(&root, CODEX_DEFAULT_POOL),
        Some(PoolSize {
            accounts: 1,
            usable: 1
        })
    );
    let (pool, accts) = runner(&root, CODEX_DEFAULT_POOL);
    assert_eq!(pool.as_deref(), Some(CODEX_DEFAULT_POOL));
    assert_eq!(accts, vec![root.join("work")]);
    assert_eq!(agree(&root, CODEX_DEFAULT_POOL), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mid_migration_account_already_under_default_without_pools_json() {
    let root = tmp("mid");
    fs::create_dir_all(root.join("default/work")).unwrap();
    fs::write(root.join("default/work/auth.json"), "{}").unwrap();
    fs::write(root.join("active.json"), r#"{"active":"work"}"#).unwrap();

    let (pool, accts) = runner(&root, CODEX_DEFAULT_POOL);
    assert_eq!(pool.as_deref(), Some(CODEX_DEFAULT_POOL));
    assert_eq!(accts, vec![root.join("default/work")]);
    assert_eq!(agree(&root, CODEX_DEFAULT_POOL), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn after_migration_pools_json_resolves_the_same_account() {
    let root = tmp("after");
    one_flat_account(&root);
    assert!(matches!(
        migrate_legacy_layout(H, env(&root), &root),
        Ok(MigrateOutcome::Migrated { accounts: 1 })
    ));
    assert!(root.join("pools.json").exists());

    let (pool, accts) = runner(&root, CODEX_DEFAULT_POOL);
    assert_eq!(pool.as_deref(), Some(CODEX_DEFAULT_POOL));
    assert_eq!(accts, vec![root.join("default/work")]);
    assert_eq!(agree(&root, CODEX_DEFAULT_POOL), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fallback_is_only_for_the_forced_reserved_name() {
    let root = tmp("only-default");
    one_flat_account(&root);
    // 강제 풀이 없으면 지금 길 그대로 — 빈 축(부르는 쪽이 `active.json` 길로 돈다).
    let r = accounts_root(H, env(&root), &root);
    let l = load_account_lane(H, &r, "agent", None, None, env(&root)).unwrap();
    assert_eq!(l.pool, None);
    assert!(l.accounts.is_empty());
    // 다른 이름은 `active.json` 에 닿지 않는다 — 두 판정 다 없음.
    for other in ["work", "team", "defaul", "default-2"] {
        assert_eq!(runner(&root, other), (None, vec![]), "{other}");
        assert_eq!(operator(&root, other), None, "{other}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn no_login_or_bad_active_means_both_say_no() {
    let root = tmp("nologin");
    fs::create_dir_all(root.join("nologin")).unwrap();
    for body in [
        r#"{"active":"nologin"}"#,
        r#"{"active":"gone"}"#,
        r#"{"active":"../work"}"#,
        r#"{}"#,
        "{",
    ] {
        fs::write(root.join("active.json"), body).unwrap();
        assert_eq!(runner(&root, CODEX_DEFAULT_POOL), (None, vec![]), "{body}");
        assert_eq!(agree(&root, CODEX_DEFAULT_POOL), 0, "{body}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn broken_pools_json_turns_the_fallback_off_for_both() {
    let root = tmp("broken");
    one_flat_account(&root);
    fs::write(root.join("pools.json"), "{").unwrap();
    assert_eq!(operator(&root, CODEX_DEFAULT_POOL), None);
    assert_eq!(agree(&root, CODEX_DEFAULT_POOL), 0);
    let _ = fs::remove_dir_all(&root);
}
