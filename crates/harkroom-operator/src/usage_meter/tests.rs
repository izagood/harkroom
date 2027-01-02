use super::*;
use crate::claude_accounts::AccountDir;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

fn ok(at: f64) -> Measured {
    Measured {
        fetched_at_ms: at,
        session: Some(crate::provider_usage::UsageWindow {
            used_percent: 12.0,
            resets_at_ms: None,
            window_minutes: None,
        }),
        weekly: None,
        extra: None,
        plan: None,
        error: None,
        source: Some("cli"),
    }
}

/// 잰 경로를 적는 가짜 측정기. 시계는 1000 으로 고정.
fn meters(log: Arc<Mutex<Vec<String>>>) -> UsageMeters {
    let (l1, l2) = (log.clone(), log);
    UsageMeters::with(
        UsageCache::new(120_000.0, || 1000.0),
        UsageCache::new(120_000.0, || 1000.0),
        Arc::new(move |d: &Path, at| {
            l1.lock().unwrap().push(d.display().to_string());
            ok(at)
        }),
        Arc::new(move |d: &Path, at| {
            l2.lock().unwrap().push(d.display().to_string());
            ok(at)
        }),
        Arc::new(|| 1000.0),
    )
}

fn layout(pools: &[(&str, &[&str])]) -> Layout {
    Layout {
        root: PathBuf::from("/r"),
        pools_mode: true,
        default_pool: None,
        agents: Default::default(),
        assign: Default::default(),
        order: Default::default(),
        strays: vec![],
        pools: pools
            .iter()
            .map(|(p, accts)| {
                (
                    p.to_string(),
                    accts
                        .iter()
                        .map(|a| AccountDir {
                            name: a.to_string(),
                            dir: PathBuf::from(format!("/r/{p}/{a}")),
                        })
                        .collect(),
                )
            })
            .collect(),
    }
}

#[test]
fn read_usage_request_matches_ts() {
    assert_eq!(read_usage_request(None), Ok(UsageRequest::default()));
    assert_eq!(
        read_usage_request(Some(&json!("x"))),
        Ok(UsageRequest::default())
    );
    assert_eq!(
        read_usage_request(Some(&json!({"force": true, "pool": "p", "account": "a"}))),
        Ok(UsageRequest {
            force: true,
            pool: Some("p".into()),
            account: Some("a".into())
        })
    );
    assert!(read_usage_request(Some(&json!({"force": "yes"}))).is_err());
    assert!(read_usage_request(Some(&json!({"pool": 1}))).is_err());
    assert!(read_usage_request(Some(&json!({"account": null}))).is_err());
}

#[test]
fn claude_snapshot_shape_and_order() {
    let log = Arc::new(Mutex::new(vec![]));
    let m = meters(log);
    let snap = m.claude_snapshot(
        &layout(&[("p1", &["a", "b", "c", "d", "e"]), ("p2", &["a"])]),
        &UsageRequest::default(),
    );
    assert_eq!(snap["measuredAtMs"], json!(1000));
    let accts = snap["accounts"].as_array().unwrap();
    let keys: Vec<String> = accts
        .iter()
        .map(|a| {
            format!(
                "{}/{}",
                a["pool"].as_str().unwrap(),
                a["account"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(keys, ["p1/a", "p1/b", "p1/c", "p1/d", "p1/e", "p2/a"]);
    // 잰 결과만 — 토큰·URL 칸은 없다.
    let first = accts[0].as_object().unwrap();
    let mut names: Vec<&str> = first.keys().map(String::as_str).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "account",
            "fetchedAtMs",
            "pool",
            "session",
            "source",
            "weekly"
        ]
    );
}

#[test]
fn force_with_account_remeasures_only_that_account() {
    let log = Arc::new(Mutex::new(vec![]));
    let m = meters(log.clone());
    let l = layout(&[("p1", &["a", "b"]), ("p2", &["a"])]);
    m.claude_snapshot(&l, &UsageRequest::default());
    assert_eq!(log.lock().unwrap().len(), 3);
    log.lock().unwrap().clear();
    // 캐시가 살아 있다 — 다시 물어도 재지 않는다.
    m.claude_snapshot(&l, &UsageRequest::default());
    assert!(log.lock().unwrap().is_empty());
    // p2/a 만 새로 잰다(이름이 같은 p1/a 는 아니다).
    m.claude_snapshot(
        &l,
        &UsageRequest {
            force: true,
            pool: Some("p2".into()),
            account: Some("a".into()),
        },
    );
    assert_eq!(*log.lock().unwrap(), ["/r/p2/a"]);
    log.lock().unwrap().clear();
    // 계정 없이 force 면 전부.
    m.claude_snapshot(
        &l,
        &UsageRequest {
            force: true,
            ..Default::default()
        },
    );
    assert_eq!(log.lock().unwrap().len(), 3);
}

/// 임시 뿌리에 codex 계정을 세운다 — `(풀/계정, 로그인됨)`.
fn codex_root(name: &str, accounts: &[(&str, bool)]) -> PathBuf {
    let base = std::env::temp_dir().join(format!("hk-usage-codex-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    for (path, signed_in) in accounts {
        let dir = base.join("accounts").join(path);
        std::fs::create_dir_all(&dir).unwrap();
        if *signed_in {
            std::fs::write(dir.join("auth.json"), "{}").unwrap();
        }
    }
    base
}

/// 진짜 codex 처럼 `CODEX_HOME` 으로 받은 폴더에 `skills/`·`tmp/` 를 만드는 측정기. 받은 폴더를 적는다.
fn littering_meters(log: Arc<Mutex<Vec<PathBuf>>>) -> UsageMeters {
    UsageMeters::with(
        UsageCache::new(120_000.0, || 1000.0),
        UsageCache::new(120_000.0, || 1000.0),
        Arc::new(|_: &Path, at| ok(at)),
        Arc::new(move |home: &Path, at| {
            for d in ["skills", "tmp"] {
                std::fs::create_dir_all(home.join(d)).unwrap();
            }
            log.lock().unwrap().push(home.to_path_buf());
            ok(at)
        }),
        Arc::new(|| 1000.0),
    )
}

/// 뿌리에서 읽어 잰다 — 돌려주는 것은 `(풀, 계정, 오류)` 줄과 codex 를 띄운 폴더(뿌리 기준, 사전순).
type Row = (Option<String>, String, Option<String>);
fn run_codex(base: &Path, req: &UsageRequest) -> (Vec<Row>, Vec<String>) {
    let log = Arc::new(Mutex::new(vec![]));
    let m = littering_meters(log.clone());
    let root = base.join("accounts");
    let layout = crate::claude_accounts::read_layout(&root, &root.join("pools.json"));
    let snap = m.codex_snapshot(&base.join("sys"), &layout, req);
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let rows = snap["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                text(a, "pool"),
                text(a, "account").unwrap(),
                text(a, "error"),
            )
        })
        .collect();
    let mut homes: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .map(|p| {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy();
            rel.replace('\\', "/")
        })
        .collect();
    homes.sort();
    (rows, homes)
}

fn row(pool: &str, account: &str, error: Option<&str>) -> Row {
    (Some(pool.into()), account.into(), error.map(Into::into))
}

fn system_row() -> Row {
    (None, String::new(), None)
}

#[test]
fn codex_snapshot_measures_accounts_inside_pools_and_leaves_the_pool_dir_clean() {
    let base = codex_root(
        "pools",
        &[
            ("default/a", true),
            ("default/new", false),
            ("team/a", true),
        ],
    );
    let root = base.join("accounts");
    std::fs::write(root.join("pools.json"), r#"{"defaultPool":"default"}"#).unwrap();
    // 두 번 돌린다 — 첫 조회가 남긴 것이 다음 조회의 계정이 되지 않는다.
    for _ in 0..2 {
        let (rows, homes) = run_codex(&base, &UsageRequest::default());
        assert_eq!(
            rows,
            [
                system_row(),
                row("default", "a", None),
                row("default", "new", Some("no-credentials")),
                row("team", "a", None),
            ]
        );
        assert_eq!(homes, ["accounts/default/a", "accounts/team/a", "sys"]);
    }
    assert_eq!(crate::claude_accounts::subdirs(&root), ["default", "team"]);
    assert_eq!(
        crate::claude_accounts::subdirs(&root.join("default")),
        ["a", "new"]
    );
    assert_eq!(crate::claude_accounts::subdirs(&root.join("team")), ["a"]);
    let _ = std::fs::remove_dir_all(&base);
}

/// 풀 설정 파일이 없는 뿌리(옛 꼴·풀 설정을 아직 안 쓴 커뮤니티) — 평평한 계정은 재고, 풀 모양 폴더에서는 띄우지 않는다.
#[test]
fn codex_snapshot_without_a_pools_file_never_runs_in_a_pool_dir() {
    let base = codex_root(
        "flat",
        &[("old", true), ("signed/a", true), ("fresh/new", false)],
    );
    let root = base.join("accounts");
    let (rows, homes) = run_codex(&base, &UsageRequest::default());
    assert_eq!(homes, ["accounts/old", "sys"]);
    assert_eq!(
        rows,
        [
            system_row(),
            row("", "fresh", Some("no-credentials")),
            row("", "old", None),
        ]
    );
    assert_eq!(crate::claude_accounts::subdirs(&root.join("signed")), ["a"]);
    assert_eq!(
        crate::claude_accounts::subdirs(&root.join("fresh")),
        ["new"]
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// 풀 설정이 있는데 뿌리에 평평한 옛 계정이 남은 기기 — 풀 밖 계정은 재지 않고(claude 와 같다) 풀 안은 그대로 잰다.
#[test]
fn codex_snapshot_with_a_leftover_flat_account_measures_only_pooled_accounts() {
    let base = codex_root("stray", &[("old", true), ("default/a", true)]);
    std::fs::write(
        base.join("accounts/pools.json"),
        r#"{"defaultPool":"default"}"#,
    )
    .unwrap();
    let (rows, homes) = run_codex(&base, &UsageRequest::default());
    assert_eq!(rows, [system_row(), row("default", "a", None)]);
    assert_eq!(homes, ["accounts/default/a", "sys"]);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn codex_force_picks_by_account_and_pool() {
    let base = codex_root(
        "force",
        &[("default/a", true), ("default/b", true), ("team/a", true)],
    );
    let root = base.join("accounts");
    std::fs::write(root.join("pools.json"), "{}").unwrap();
    let log = Arc::new(Mutex::new(vec![]));
    let m = littering_meters(log.clone());
    let layout = crate::claude_accounts::read_layout(&root, &root.join("pools.json"));
    let sys = base.join("sys");
    let ask = |pool: Option<&str>, account: &str| {
        log.lock().unwrap().clear();
        let req = UsageRequest {
            force: true,
            pool: pool.map(Into::into),
            account: Some(account.into()),
        };
        m.codex_snapshot(&sys, &layout, &req);
        let mut v = log.lock().unwrap().clone();
        v.sort();
        v
    };
    m.codex_snapshot(&sys, &layout, &UsageRequest::default());
    assert_eq!(ask(None, ""), std::slice::from_ref(&sys));
    assert_eq!(ask(Some("team"), "a"), [root.join("team/a")]);
    // 풀을 안 싣는 앱 — 이름이 같은 계정을 다 잰다.
    assert_eq!(
        ask(None, "a"),
        [root.join("default/a"), root.join("team/a")]
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn batches_cap_concurrency_and_keep_order() {
    let live = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let items: Vec<usize> = (0..10).collect();
    let out = in_batches(&items, |i| {
        let n = live.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(n, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(20));
        live.fetch_sub(1, Ordering::SeqCst);
        Measured::failed(*i as f64, "x")
    });
    assert!(peak.load(Ordering::SeqCst) <= MAX_PARALLEL);
    let ats: Vec<f64> = out.iter().map(|m| m.fetched_at_ms).collect();
    assert_eq!(ats, (0..10).map(|i| i as f64).collect::<Vec<_>>());
}

#[test]
fn panicking_measure_becomes_network_failure() {
    let out = in_batches(&[1], |_| panic!("boom"));
    assert_eq!(out[0].error.as_deref(), Some("network"));
}

/// 같은 폴더에 다른 계정이 로그인하면 캐시(2분) 안이라도 앞 계정에서 잰 값을 돌려주지 않는다. 잊기는 로그인과 상관없이 듣는다.
#[test]
fn another_sign_in_does_not_get_the_cached_reading() {
    let dir = std::env::temp_dir().join(format!("hk-usage-signin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sign_in = |who: &str| {
        let v = json!({ "oauthAccount": { "organizationUuid": "o", "accountUuid": who } });
        std::fs::write(dir.join(".claude.json"), v.to_string()).unwrap();
    };
    let log = Arc::new(Mutex::new(vec![]));
    let m = meters(log.clone());
    let count = || {
        m.poller_measure(&dir, false);
        log.lock().unwrap().len()
    };
    sign_in("a");
    assert_eq!((count(), count()), (1, 1));
    sign_in("b");
    assert_eq!((count(), count()), (2, 2));
    m.claude_cache.forget(&dir.to_string_lossy());
    assert_eq!(count(), 3);
    m.claude_cache.forget_under(&dir);
    assert_eq!(count(), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

/// grok — 로그인 파일이 있는 계정만 재고, 다시 로그인하면 앞 값을 쓰지 않는다. 실행 파일이 없으면 「모름」으로 남을 실패다.
#[test]
fn grok_snapshot_measures_signed_in_accounts_and_forgets_on_new_sign_in() {
    let root = std::env::temp_dir().join(format!("hk-grok-usage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = |a: &str| root.join("g").join(a);
    for a in ["in", "out"] {
        std::fs::create_dir_all(dir(a)).unwrap();
    }
    let auth = dir("in").join("auth.json");
    std::fs::write(&auth, "{}").unwrap();
    let mut l = layout(&[("g", &["in", "out"])]);
    for a in &mut l.pools[0].1 {
        a.dir = dir(&a.name);
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let m = meters(Arc::default()).with_grok(
        UsageCache::new(120_000.0, || 1000.0),
        Arc::new(move |exe: &Path, home: &Path, at| {
            log.lock()
                .unwrap()
                .push((exe.to_path_buf(), home.to_path_buf()));
            ok(at)
        }),
    );
    let exe: GrokExe = Arc::new(|| Some(PathBuf::from("/t/grok")));
    let snap = m.grok_snapshot(&l, &UsageRequest::default(), exe.clone());
    assert_eq!(snap["accounts"][0]["pool"], "g");
    assert_eq!(snap["accounts"][0]["session"]["usedPercent"], 12.0);
    assert_eq!(snap["accounts"][1]["error"], "no-credentials");
    assert_eq!(
        *seen.lock().unwrap(),
        [(PathBuf::from("/t/grok"), dir("in"))]
    );
    // 캐시 안에서는 다시 재지 않고, 사람이 누르면 다시 잰다.
    m.grok_snapshot(&l, &UsageRequest::default(), exe.clone());
    assert_eq!(seen.lock().unwrap().len(), 1);
    let force = |account: &str| UsageRequest {
        force: true,
        pool: Some("g".into()),
        account: Some(account.into()),
    };
    m.grok_snapshot(&l, &force("out"), exe.clone());
    assert_eq!(seen.lock().unwrap().len(), 1);
    m.grok_snapshot(&l, &force("in"), exe.clone());
    assert_eq!(seen.lock().unwrap().len(), 2);
    // 다시 로그인했다.
    std::fs::File::options()
        .write(true)
        .open(&auth)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(5))
        .unwrap();
    let none: GrokExe = Arc::new(|| None);
    let snap = m.grok_snapshot(&l, &UsageRequest::default(), none);
    assert_eq!(snap["accounts"][0]["error"], "cli-unavailable");
    assert_eq!(snap["accounts"][0]["weekly"], Value::Null);
    assert_eq!(seen.lock().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}
