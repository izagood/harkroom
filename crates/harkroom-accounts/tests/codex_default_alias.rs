//! C1 덧붙임 — codex 풀 설정이 있을 때 ① 풀이 하나뿐이면 그 풀이 기본 풀이고 ② 예약 이름 `default` 는 그 이름의
//! 디렉터리가 없으면 기본 풀로 풀린다. 오퍼레이터(`named_pool_size`)와 러너(`load_account_lane`)가 같게 판정한다(F5).
use harkroom_accounts::{
    AccountHarness, CODEX_DEFAULT_POOL, PoolSize, accounts_root, load_account_lane, named_pool_size,
};
use std::fs;
use std::path::{Path, PathBuf};

const H: AccountHarness = AccountHarness::Codex;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-acct-c1x-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn env(root: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |k| (k == H.accounts_dir_env()).then(|| root.to_string_lossy().into_owned())
}

fn runner(root: &Path, pool: Option<&str>) -> (Option<String>, Vec<PathBuf>) {
    let r = accounts_root(H, env(root), root);
    match load_account_lane(H, &r, "agent", pool, None, env(root)) {
        Ok(l) => (
            l.pool,
            l.accounts.into_iter().map(|a| a.config_dir).collect(),
        ),
        Err(_) => (None, vec![]),
    }
}

fn operator(root: &Path, pool: &str) -> Option<PoolSize> {
    named_pool_size(H, pool, env(root), root)
}

/// 화면에서 첫 풀 `home` 을 만든 꼴 — 로그인된 계정 하나 + 로그인 안 된 계정 둘.
fn home_pool(root: &Path, default_pool: Option<&str>) {
    for a in ["acct", "skills", "tmp"] {
        fs::create_dir_all(root.join("home").join(a)).unwrap();
    }
    fs::write(root.join("home/acct/auth.json"), "{}").unwrap();
    let d = default_pool.map_or("null".to_string(), |d| format!("\"{d}\""));
    fs::write(
        root.join("pools.json"),
        format!(
            r#"{{"defaultPool":{d},"order":{{"home":["acct","skills","tmp"]}},"agents":{{}}}}"#
        ),
    )
    .unwrap();
}

#[test]
fn reserved_default_resolves_to_the_default_pool_when_no_default_dir() {
    for dp in [Some("home"), None] {
        let root = tmp(&format!("alias-{}", dp.unwrap_or("none")));
        home_pool(&root, dp);
        let size =
            operator(&root, CODEX_DEFAULT_POOL).expect("오퍼레이터가 default 를 알아야 한다");
        assert_eq!(
            size,
            PoolSize {
                accounts: 3,
                usable: 1
            }
        );
        let (pool, accts) = runner(&root, Some(CODEX_DEFAULT_POOL));
        // 축의 풀 이름은 진짜 풀 이름 — 격리 홈이 둘 생기지 않게.
        assert_eq!(pool.as_deref(), Some("home"));
        assert_eq!(accts.len(), size.accounts as usize);
        assert_eq!(accts[0], root.join("home/acct"));
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn single_pool_becomes_the_default_for_unassigned_agents() {
    let root = tmp("single");
    home_pool(&root, None);
    let (pool, accts) = runner(&root, None);
    assert_eq!(pool.as_deref(), Some("home"));
    assert_eq!(accts.len(), 3);
    // 남은 평평한 계정(stray)은 풀로 세지 않는다.
    fs::create_dir_all(root.join("old")).unwrap();
    fs::write(root.join("old/auth.json"), "{}").unwrap();
    assert_eq!(runner(&root, None).0.as_deref(), Some("home"));
    assert!(operator(&root, CODEX_DEFAULT_POOL).is_some());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn two_pools_without_default_stay_unresolved() {
    let root = tmp("two");
    home_pool(&root, None);
    fs::create_dir_all(root.join("work/b")).unwrap();
    fs::write(root.join("work/b/auth.json"), "{}").unwrap();
    assert_eq!(runner(&root, None), (None, vec![]));
    assert_eq!(operator(&root, CODEX_DEFAULT_POOL), None);
    assert_eq!(runner(&root, Some(CODEX_DEFAULT_POOL)), (None, vec![]));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn real_default_dir_wins_over_the_alias() {
    let root = tmp("real");
    home_pool(&root, Some("home"));
    fs::create_dir_all(root.join("default/x")).unwrap();
    fs::write(root.join("default/x/auth.json"), "{}").unwrap();
    let (pool, accts) = runner(&root, Some(CODEX_DEFAULT_POOL));
    assert_eq!(pool.as_deref(), Some(CODEX_DEFAULT_POOL));
    assert_eq!(accts, vec![root.join("default/x")]);
    assert_eq!(
        operator(&root, CODEX_DEFAULT_POOL),
        Some(PoolSize {
            accounts: 1,
            usable: 1
        })
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn other_names_are_not_aliased() {
    let root = tmp("other");
    home_pool(&root, Some("home"));
    for other in ["work", "defaul", "default-2"] {
        assert_eq!(runner(&root, Some(other)), (None, vec![]), "{other}");
        assert_eq!(operator(&root, other), None, "{other}");
    }
    let _ = fs::remove_dir_all(&root);
}
