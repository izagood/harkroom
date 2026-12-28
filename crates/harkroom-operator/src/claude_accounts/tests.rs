use super::*;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hk-c3a-{tag}-{}",
        crate::endpoint::random_hex(6).unwrap()
    ));
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn pool_name_grammar_matches_ts() {
    assert!(is_pool_name("work-1"));
    for bad in ["", ".", "..", "A", "a/b", "a b", &"x".repeat(33)] {
        assert!(!is_pool_name(bad), "{bad:?}");
    }
}

#[test]
fn under_rejects_grammar_and_escape() {
    let root = Path::new("/r/acc");
    assert_eq!(
        under(root, &["p", "a"]).unwrap(),
        PathBuf::from("/r/acc/p/a")
    );
    assert!(under(root, &[".."]).is_err());
    assert!(under(root, &["p/../.."]).is_err());
    assert!(under(root, &["Work"]).is_err());
}

#[test]
fn parse_drops_bad_fields_like_ts() {
    let cfg = parse_pools_config(&json!({
        "defaultPool": "BAD",
        "order": { "work": ["a", "B", "b"], "X": ["a"], "solo": "a" },
        "agents": { "ag1": "work", "ag2": ["work", "work", "x!"], "__proto__": ["work"], "ag3": [] },
        "assign": { "work": { "newSessionPct": 80, "newWeeklyPct": 0, "junk": 5 }, "p2": { "x": 1 } }
    }));
    assert_eq!(cfg.default_pool, None);
    assert_eq!(
        cfg.order.get("work").unwrap(),
        &vec!["a".to_string(), "b".to_string()]
    );
    assert_eq!(cfg.order.len(), 1);
    assert_eq!(cfg.agents.get("ag1").unwrap(), &vec!["work".to_string()]);
    assert_eq!(cfg.agents.get("ag2").unwrap(), &vec!["work".to_string()]);
    assert!(!cfg.agents.contains_key("__proto__") && !cfg.agents.contains_key("ag3"));
    assert_eq!(
        map_json(&cfg.assign),
        json!({ "work": { "newSessionPct": 80 } })
    );
}

#[test]
fn pools_path_follows_community_mode() {
    let acc = Path::new("/h/acc");
    let none = |_: &str| None;
    assert_eq!(
        pools_file_path(acc, none).unwrap(),
        PathBuf::from("/h/acc/pools.json")
    );
    let per = |k: &str| match k {
        "HARKROOM_OPERATOR_PER_COMMUNITY" => Some("1".to_string()),
        "HARKROOM_OPERATOR_ROOT" => Some("/c/root/../r2".to_string()),
        _ => None,
    };
    assert_eq!(
        pools_file_path(acc, per).unwrap(),
        PathBuf::from("/c/r2/claude-pools.json")
    );
    let bad = |k: &str| (k == "HARKROOM_OPERATOR_PER_COMMUNITY").then(|| "1".to_string());
    assert!(pools_file_path(acc, bad).is_err());
}

#[cfg(unix)]
#[test]
fn write_is_atomic_0600_and_omits_empty_assign() {
    let d = tmpdir("w");
    let p = d.join("pools.json");
    let mut cfg = parse_pools_config(
        &json!({ "defaultPool": "work", "order": { "work": ["a"] }, "agents": {} }),
    );
    write_pools_config(&p, &cfg).unwrap();
    let text = fs::read_to_string(&p).unwrap();
    assert_eq!(
        text,
        "{\n  \"defaultPool\": \"work\",\n  \"order\": {\n    \"work\": [\n      \"a\"\n    ]\n  },\n  \"agents\": {}\n}\n"
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
    cfg.assign.insert(
        "work".into(),
        json!({ "newSessionPct": 70 }).as_object().unwrap().clone(),
    );
    write_pools_config(&p, &cfg).unwrap();
    assert!(fs::read_to_string(&p).unwrap().contains("\"assign\""));
    assert_eq!(
        fs::read_dir(&d).unwrap().count(),
        1,
        "임시 파일이 남지 않는다"
    );
    fs::remove_dir_all(d).ok();
}

#[cfg(unix)]
#[test]
fn layout_flat_vs_pools_with_strays_and_symlinks() {
    let d = tmpdir("l");
    let pp = d.join("pools.json");
    fs::create_dir_all(d.join("a1")).unwrap();
    fs::create_dir_all(d.join("Bad")).unwrap();
    let flat = read_layout(&d, &pp);
    assert!(!flat.pools_mode);
    assert_eq!(flat.pools.len(), 1);
    assert_eq!(flat.pools[0].0, "");
    assert_eq!(flat.pools[0].1[0].name, "a1");

    fs::write(d.join("a1/.claude.json"), "{}").unwrap();
    fs::create_dir_all(d.join("work/x")).unwrap();
    fs::create_dir_all(d.join("empty")).unwrap();
    let other = tmpdir("l-target");
    std::os::unix::fs::symlink(&other, d.join("work/y")).unwrap();
    fs::write(&pp, "{\"defaultPool\":\"work\",\"order\":{},\"agents\":{}}").unwrap();
    let l = read_layout(&d, &pp);
    assert!(l.pools_mode);
    assert_eq!(l.strays, vec!["a1".to_string()]);
    let names: Vec<_> = l.pools.iter().map(|(n, a)| (n.as_str(), a.len())).collect();
    assert_eq!(names, vec![("empty", 0), ("work", 2)]);
    fs::remove_dir_all(d).ok();
    fs::remove_dir_all(other).ok();
}

#[test]
fn reconcile_appends_and_drops_but_never_overwrites_broken() {
    let d = tmpdir("r");
    let pp = d.join("pools.json");
    fs::create_dir_all(d.join("work/a")).unwrap();
    fs::create_dir_all(d.join("work/c")).unwrap();
    fs::write(&pp, "{\"defaultPool\":\"work\",\"order\":{\"work\":[\"b\",\"a\"],\"gone\":[\"z\"]},\"agents\":{}}").unwrap();
    let (added, removed) = reconcile_order(&d, &pp).unwrap();
    assert_eq!(added, vec!["work/c".to_string()]);
    assert_eq!(removed, vec!["work/b".to_string()]);
    let cfg = read_pools_config(&pp).unwrap();
    assert_eq!(
        cfg.order.get("work").unwrap(),
        &vec!["a".to_string(), "c".to_string()]
    );
    assert_eq!(cfg.order.get("gone").unwrap(), &vec!["z".to_string()]);
    // 두 번째는 바뀐 것이 없다.
    assert_eq!(reconcile_order(&d, &pp).unwrap(), (vec![], vec![]));
    // 깨진 파일은 덮지 않는다.
    fs::write(&pp, "{broken").unwrap();
    assert_eq!(reconcile_order(&d, &pp).unwrap(), (vec![], vec![]));
    assert_eq!(fs::read_to_string(&pp).unwrap(), "{broken");
    fs::remove_dir_all(d).ok();
}

fn port(
    root: &Path,
    kc: bool,
) -> (
    ClaudeAccounts,
    std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>,
) {
    let deleted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let d2 = deleted.clone();
    let p = ClaudeAccounts::with(
        root.to_path_buf(),
        root.join("pools.json"),
        Box::new(move |_| kc),
        Box::new(move |d| d2.lock().unwrap().push(d.to_path_buf())),
        || 1_000_000.0,
    );
    (p, deleted)
}

#[test]
fn status_needs_identity_and_credential_presence() {
    let d = tmpdir("s");
    let none = |_: &Path| false;
    let yes = |_: &Path| true;
    assert_eq!(
        account_status_from_disk(&d, &yes),
        json!({ "loggedIn": false })
    );
    fs::write(
        d.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"e@x","organizationUuid":"o","accountUuid":"a","n":1}}"#,
    )
    .unwrap();
    assert_eq!(
        account_status_from_disk(&d, &none),
        json!({ "loggedIn": false })
    );
    assert_eq!(
        account_status_from_disk(&d, &yes),
        json!({ "loggedIn": true, "email": "e@x", "orgId": "o", "accountId": "a" })
    );
    fs::write(d.join(".credentials.json"), "{}").unwrap();
    assert_eq!(account_status_from_disk(&d, &none)["loggedIn"], json!(true));
    fs::remove_dir_all(d).ok();
}

#[test]
fn keychain_service_matches_ts_rule() {
    // node: sha256('/a/b').hex.slice(0,8)
    let d = ring::digest::digest(&ring::digest::SHA256, b"/a/b");
    let hex: String = d.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        keychain_service(Path::new("/a/b")),
        format!("Claude Code-credentials-{}", &hex[..8])
    );
}

#[test]
fn list_marks_attention_and_auth_failure_only_when_active() {
    let d = tmpdir("list");
    fs::create_dir_all(d.join("work/a")).unwrap();
    fs::create_dir_all(d.join("work/b")).unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"work","order":{"work":["a"]},"agents":{"ag":["work"]}}"#,
    )
    .unwrap();
    fs::write(
        d.join("work/a/.harkroom-attention.json"),
        r#"{"kind":"gate","atMs":5}"#,
    )
    .unwrap();
    fs::write(
        d.join("work/a/.harkroom-auth.json"),
        r#"{"kind":"credential","atMs":9000000}"#,
    )
    .unwrap();
    fs::write(
        d.join("work/b/.harkroom-auth.json"),
        r#"{"kind":"credential","atMs":7}"#,
    )
    .unwrap();
    let (p, _) = port(&d, false);
    let v = p.list();
    assert_eq!(v["mode"], json!("pools"));
    assert_eq!(v["defaultPool"], json!("work"));
    assert_eq!(v["agents"], json!({ "ag": ["work"] }));
    // 칩 ②: 화면이 러너와 같은 계정 순서로 순번을 다시 찾도록 `order` 를 그대로 싣는다.
    assert_eq!(v["order"], json!({ "work": ["a"] }));
    let a = &v["pools"][0]["accounts"][0];
    assert_eq!(a["attention"], json!({ "atMs": 5 }));
    assert!(
        a.get("authFailure").is_none(),
        "미래 1분 넘은 표식은 깨진 것"
    );
    assert_eq!(
        v["pools"][0]["accounts"][1]["authFailure"],
        json!({ "atMs": 7 })
    );
    let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "root",
            "mode",
            "defaultPool",
            "agents",
            "assign",
            "order",
            "pools",
            "strays"
        ]
    );
    fs::remove_dir_all(d).ok();
}

#[test]
fn configure_rejects_dropped_names_and_keeps_assign() {
    let d = tmpdir("cfg");
    let (p, _) = port(&d, false);
    let ok = read_configure_payload(Some(&json!({
        "defaultPool": "work", "order": { "work": [] }, "agents": { "ag": "home" },
        "assign": { "work": { "newSessionPct": 70 } }
    })))
    .unwrap();
    p.configure(&ok).unwrap();
    assert!(d.join("work").is_dir() && d.join("home").is_dir());
    // assign 이 빠진 옛 UI 는 있던 assign 을 지우지 않는다.
    let old_ui = read_configure_payload(Some(
        &json!({ "defaultPool": null, "order": {}, "agents": {} }),
    ))
    .unwrap();
    p.configure(&old_ui).unwrap();
    assert!(
        !read_pools_config(&d.join("pools.json"))
            .unwrap()
            .assign
            .is_empty()
    );
    for bad in [
        json!({ "defaultPool": "BAD", "order": {}, "agents": {} }),
        json!({ "defaultPool": null, "order": { "..": [] }, "agents": {} }),
        json!({ "defaultPool": null, "order": { "w": ["a", "A"] }, "agents": {} }),
        json!({ "defaultPool": null, "order": {}, "agents": { "ag": ["w", "w"] } }),
    ] {
        let raw = read_configure_payload(Some(&bad)).unwrap();
        assert!(p.configure(&raw).is_err(), "{bad}");
    }
    assert!(!d.join("..").join("BAD").exists());
    fs::remove_dir_all(d).ok();
}

#[test]
fn configure_payload_shape_like_ts() {
    let e = |v: Value| read_configure_payload(Some(&v)).unwrap_err();
    assert_eq!(
        e(json!({ "order": {}, "agents": {} })),
        "defaultPool 이 문자열도 null 도 아니다"
    );
    assert_eq!(
        e(json!({ "defaultPool": null, "order": [], "agents": {} })),
        "order 가 객체가 아니다"
    );
    assert_eq!(
        e(json!({ "defaultPool": null, "order": { "w": [1] }, "agents": {} })),
        "order.w 가 문자열 배열이 아니다"
    );
    assert_eq!(
        e(json!({ "defaultPool": null, "order": { "__proto__": [] }, "agents": {} })),
        "order 에 쓸 수 없는 키가 있다: __proto__"
    );
    let many: Vec<String> = (0..17).map(|i| format!("p{i}")).collect();
    assert_eq!(
        e(json!({ "defaultPool": null, "order": {}, "agents": { "ag": many } })),
        "agents.ag 풀이 16개를 넘는다"
    );
    assert_eq!(
        e(json!({ "defaultPool": null, "order": {}, "agents": {}, "assign": 1 })),
        "assign 이 객체가 아니다"
    );
    assert_eq!(
        read_configure_payload(None).unwrap_err(),
        "payload 가 객체가 아니다"
    );
}

#[test]
fn remove_account_deletes_dir_keychain_and_order() {
    let d = tmpdir("rm");
    fs::create_dir_all(d.join("work/a")).unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"work","order":{"work":["a","b"]},"agents":{}}"#,
    )
    .unwrap();
    let (p, deleted) = port(&d, false);
    assert!(p.remove_account("work", "..").is_err());
    assert_eq!(
        p.remove_account("work", "zz").unwrap_err(),
        "계정이 없다: work/zz"
    );
    p.remove_account("work", "a").unwrap();
    assert!(!d.join("work/a").exists());
    assert_eq!(*deleted.lock().unwrap(), vec![d.join("work/a")]);
    assert_eq!(
        read_pools_config(&d.join("pools.json")).unwrap().order["work"],
        vec!["b".to_string()]
    );
    assert_eq!(p.remove_pool("nope").unwrap_err(), "풀이 없다: nope");
    assert!(!d.join(".removed-pools/nope").exists());
    p.remove_pool("work").unwrap();
    assert!(!d.join("work").exists());
    // 서버가 에이전트 할당까지 거두도록 「사람이 지움」이 남는다.
    assert!(d.join(".removed-pools/work").exists());
    fs::remove_dir_all(d).ok();
}

#[test]
fn remove_pool_keeps_the_marker_when_a_scan_lands_mid_delete() {
    let d = tmpdir("rm-scan");
    fs::create_dir_all(d.join("work/a")).unwrap();
    let (p, _) = port(&d, false);
    let marker = d.join(".removed-pools/work");
    p.remove_pool_with("work", |dir| {
        // 폴더가 남아 있을 때 낀 풀 훑기가 하는 일.
        assert!(marker.exists());
        harkroom_accounts::unmark_pool_removed(&d, "work");
        fs::remove_dir_all(dir)
    })
    .unwrap();
    assert!(marker.exists());

    // 못 지웠으면 표식도 남지 않는다.
    fs::create_dir_all(d.join("work/a")).unwrap();
    p.remove_pool_with("work", |_| Err(std::io::Error::other("x")))
        .unwrap_err();
    assert!(!marker.exists());
    fs::remove_dir_all(d).ok();
}

#[test]
fn move_flat_account_into_pool() {
    let d = tmpdir("mv");
    fs::create_dir_all(d.join("a")).unwrap();
    fs::write(d.join("a/.claude.json"), r#"{"oauthAccount":{}}"#).unwrap();
    fs::create_dir_all(d.join("work")).unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"work","order":{"x":["a"]},"agents":{}}"#,
    )
    .unwrap();
    let (p, _) = port(&d, true);
    assert_eq!(
        p.move_account("a", "none").unwrap_err(),
        "대상 풀이 없다: none"
    );
    assert_eq!(
        p.move_account("a", "work").unwrap(),
        json!({ "loggedIn": true })
    );
    assert!(d.join("work/a/.claude.json").exists());
    let order = read_pools_config(&d.join("pools.json")).unwrap().order;
    assert_eq!(order["x"], Vec::<String>::new());
    assert_eq!(order["work"], vec!["a".to_string()]);
    fs::create_dir_all(d.join("a")).unwrap();
    assert_eq!(
        p.move_account("a", "work").unwrap_err(),
        "대상에 같은 이름이 이미 있다: work/a"
    );
    fs::remove_dir_all(d).ok();
}

#[test]
fn refs_like_ts() {
    assert_eq!(
        read_account_ref(Some(&json!({ "pool": "", "account": "a" }))).unwrap_err(),
        "pool 이 없다"
    );
    assert_eq!(
        read_account_ref(Some(&json!({ "pool": "p" }))).unwrap_err(),
        "account 가 없다"
    );
    assert_eq!(read_pool_ref(Some(&json!({}))).unwrap_err(), "pool 이 없다");
    assert_eq!(
        read_account_move(Some(&json!({ "account": "a" }))).unwrap_err(),
        "toPool 이 없다"
    );
}

#[cfg(unix)]
#[test]
fn remove_and_move_refuse_symlinked_components() {
    let base = std::env::temp_dir().join(format!("hk-acct-sym-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let outside = base.join("outside");
    fs::create_dir_all(outside.join("a")).unwrap();
    fs::write(outside.join("a/keep"), "k").unwrap();
    fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("p")).unwrap();
    // 글자로는 뿌리 아래다.
    assert!(under(&root, &["p", "a"]).is_ok());
    assert!(
        under_no_symlink(&root, &["p", "a"])
            .unwrap_err()
            .contains("심링크")
    );
    let acc = ClaudeAccounts::with(
        root.clone(),
        root.join("pools.json"),
        Box::new(|_| false),
        Box::new(|_| {}),
        || 0.0,
    );
    assert!(acc.remove_account("p", "a").is_err());
    assert!(acc.remove_pool("p").is_err());
    fs::create_dir_all(root.join("flat")).unwrap();
    assert!(acc.move_account("flat", "p").is_err());
    assert!(outside.join("a/keep").exists(), "뿌리 밖은 그대로여야 한다");
    assert!(root.join("flat").exists());
    let _ = fs::remove_dir_all(&base);
}

/// 사용량 조회가 풀 루트에 `.claude.json` 을 남긴 뒤의 디스크 모양 — 풀은 「풀 밖의 계정」이 아니다.
#[test]
fn pool_with_stray_marker_is_not_an_account() {
    let d = tmpdir("pool-marker");
    for (pool, acct) in [("p1", "a"), ("p2", "b")] {
        fs::create_dir_all(d.join(pool).join(acct)).unwrap();
        fs::write(d.join(pool).join(acct).join(".claude.json"), "{}").unwrap();
    }
    // p1: 설정에 나오는 풀 · p2: 설정엔 없지만 계정을 품은 디렉터리 · p3: 설정에만 있는 빈 풀.
    fs::write(d.join("p1/.claude.json"), "{}").unwrap();
    fs::write(d.join("p2/.claude.json"), "{}").unwrap();
    fs::create_dir_all(d.join("p3")).unwrap();
    fs::write(d.join("p3/.claude.json"), "{}").unwrap();
    fs::create_dir_all(d.join("loose")).unwrap();
    fs::write(d.join("loose/.claude.json"), "{}").unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"p1","order":{"p3":[]},"agents":{}}"#,
    )
    .unwrap();
    let l = read_layout(&d, &d.join("pools.json"));
    assert_eq!(l.strays, vec!["loose".to_string()]);
    let names: Vec<&str> = l.pools.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["p1", "p2", "p3"]);
    // 평평한 구조로 읽혀도(pools.json 없음) 계정을 품은 디렉터리는 계정으로 세지 않는다.
    fs::remove_file(d.join("pools.json")).unwrap();
    let flat = read_layout(&d, &d.join("pools.json"));
    let accts: Vec<&str> = flat.pools[0].1.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(accts, ["loose", "p3"]);
    fs::remove_dir_all(d).ok();
}

/// 풀 안에 풀이 들어간 모양(`p1/p2/b`)도 `order` 에 계정으로 들어가지 않는다.
#[test]
fn reconcile_skips_nested_pool() {
    let d = tmpdir("nested");
    fs::create_dir_all(d.join("p1/a")).unwrap();
    fs::create_dir_all(d.join("p1/p2/b")).unwrap();
    fs::write(d.join("p1/p2/b/.claude.json"), "{}").unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"p1","order":{"p1":[]},"agents":{}}"#,
    )
    .unwrap();
    reconcile_order(&d, &d.join("pools.json")).unwrap();
    let order = read_pools_config(&d.join("pools.json")).unwrap().order;
    assert_eq!(order["p1"], vec!["a".to_string()]);
    fs::remove_dir_all(d).ok();
}

#[test]
fn move_refuses_pools() {
    let d = tmpdir("mv-pool");
    fs::create_dir_all(d.join("p1/a")).unwrap();
    fs::write(d.join("p1/a/.claude.json"), "{}").unwrap();
    fs::write(d.join("p1/.claude.json"), "{}").unwrap();
    fs::create_dir_all(d.join("p2")).unwrap();
    fs::create_dir_all(d.join("p3")).unwrap();
    fs::create_dir_all(d.join("q/b")).unwrap();
    fs::write(d.join("q/b/.credentials.json"), "{}").unwrap();
    fs::write(
        d.join("pools.json"),
        r#"{"defaultPool":"p1","order":{"p2":[],"p3":[]},"agents":{}}"#,
    )
    .unwrap();
    let (p, _) = port(&d, true);
    // 설정에 나오는 풀(계정 유무 무관) · 설정엔 없지만 계정을 품은 디렉터리 — 모두 거절.
    for (from, to) in [("p1", "p2"), ("p3", "p2"), ("q", "p2")] {
        assert_eq!(
            p.move_account(from, to).unwrap_err(),
            format!("풀은 계정으로 옮길 수 없다: {from}")
        );
        assert!(d.join(from).is_dir());
        assert!(!d.join(to).join(from).exists());
    }
    let order = read_pools_config(&d.join("pools.json")).unwrap().order;
    assert_eq!(order["p2"], Vec::<String>::new());
    assert!(
        !order
            .values()
            .flatten()
            .any(|n| n == "p1" || n == "p3" || n == "q")
    );
    fs::remove_dir_all(d).ok();
}

/// H11b — codex 뿌리에 같은 풀 포트를 씌운다: 상태는 끼운 함수로, 계정 표식 `auth.json` 도 계정으로 본다.
#[test]
fn pooled_port_lists_codex_pools_with_injected_status() {
    let root = std::env::temp_dir().join(format!("hk-codex-pooled-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("default/a1")).unwrap();
    fs::write(root.join("default/a1/auth.json"), b"{}").unwrap();
    fs::write(root.join("active.json"), b"{\"active\":\"a1\"}").unwrap();
    let pools = root.join("pools.json");
    fs::write(
        &pools,
        br#"{"defaultPool":"default","order":{"default":["a1"]}}"#,
    )
    .unwrap();
    // 평평하게 남은 계정 하나 — 풀 밖(strays)으로 보여야 옮길 수 있다.
    fs::create_dir_all(root.join("b2")).unwrap();
    fs::write(root.join("b2/auth.json"), b"{}").unwrap();
    let port = ClaudeAccounts::pooled(
        root.clone(),
        pools.clone(),
        Box::new(|d: &Path| json!({ "loggedIn": d.join("auth.json").is_file() })),
    );
    let snap = port.list();
    assert_eq!(snap["mode"], "pools");
    assert_eq!(snap["defaultPool"], "default");
    assert_eq!(snap["pools"][0]["name"], "default");
    assert_eq!(snap["pools"][0]["accounts"][0]["name"], "a1");
    assert_eq!(snap["pools"][0]["accounts"][0]["status"]["loggedIn"], true);
    assert_eq!(snap["strays"], json!(["b2"]));
    port.configure(
        &json!({ "defaultPool": "default", "order": { "default": ["a1"], "team": [] } }),
    )
    .unwrap();
    assert!(root.join("team").is_dir());
    assert_eq!(port.move_account("b2", "team").unwrap()["loggedIn"], true);
    assert!(root.join("team/b2/auth.json").is_file());
    port.remove_account("team", "b2").unwrap();
    assert!(!root.join("team/b2").exists());
    let _ = fs::remove_dir_all(&root);
}

/// C1 — 운영 앱 꼴(커뮤니티마다 모드: 풀 설정·활성 파일은 커뮤니티 뿌리, 계정은 codex 뿌리)을 그대로 세운다.
struct CodexSeedFixture {
    base: PathBuf,
    root: PathBuf,
    pools: PathBuf,
}

impl CodexSeedFixture {
    fn new(tag: &str, active_account: Option<&str>) -> Self {
        let base = tmpdir(tag);
        let root = base.join("codex-accounts");
        let app = base.join("app");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&app).unwrap();
        if let Some(a) = active_account {
            fs::create_dir_all(root.join(a)).unwrap();
            fs::write(root.join(a).join("auth.json"), b"{}").unwrap();
            fs::write(
                app.join("codex-active.json"),
                format!("{{\"active\":\"{a}\"}}"),
            )
            .unwrap();
        }
        let pools = app.join("codex-pools.json");
        Self { base, root, pools }
    }

    fn get(&self) -> impl Fn(&str) -> Option<String> + Clone + Send + Sync + 'static {
        let root = self.root.to_string_lossy().into_owned();
        let app = self.base.join("app").to_string_lossy().into_owned();
        move |k: &str| match k {
            "HARKROOM_OPERATOR_PER_COMMUNITY" => Some("1".into()),
            "HARKROOM_OPERATOR_ROOT" => Some(app.clone()),
            "HARKROOM_CODEX_ACCOUNTS_DIR" => Some(root.clone()),
            _ => None,
        }
    }

    fn port(&self) -> ClaudeAccounts {
        let get = self.get();
        let home = self.base.clone();
        ClaudeAccounts::pooled(
            self.root.clone(),
            self.pools.clone(),
            Box::new(|d: &Path| json!({ "loggedIn": d.join("auth.json").is_file() })),
        )
        .with_first_write_seed(Box::new(move || {
            harkroom_accounts::legacy_default_pool_seed(
                harkroom_accounts::AccountHarness::Codex,
                &get,
                &home,
            )
        }))
    }
}

impl Drop for CodexSeedFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// 풀 설정이 없고 대신 풀리던 계정이 있을 때 화면이 첫 풀을 만들면 `default` 풀과 새 풀이 같이 남는다.
#[test]
fn first_codex_pool_write_seeds_default_pool_with_legacy_account() {
    use harkroom_accounts::{AccountHarness, named_pool_size};
    let fx = CodexSeedFixture::new("seed", Some("a1"));
    let get = fx.get();
    // 앞: 파일 없음 → 대신 풀기로 `default` 가 풀린다(서버 d9d513 자격이 가리키는 풀).
    assert!(named_pool_size(AccountHarness::Codex, "default", &get, &fx.base).is_some());

    fx.port()
        .configure(&json!({ "defaultPool": null, "order": { "work": [] }, "agents": {} }))
        .unwrap();

    assert!(fx.root.join("default/a1/auth.json").is_file());
    assert!(!fx.root.join("a1").exists());
    assert!(fx.root.join("work").is_dir());
    let cfg: Value = serde_json::from_slice(&fs::read(&fx.pools).unwrap()).unwrap();
    assert_eq!(cfg["order"]["default"], json!(["a1"]));
    assert_eq!(cfg["order"]["work"], json!([]));
    // 뒤: 파일이 생겨 대신 풀기는 끝났지만 `default` 는 진짜 풀로 그 계정을 찾는다.
    let size = named_pool_size(AccountHarness::Codex, "default", &get, &fx.base).unwrap();
    assert_eq!((size.accounts, size.usable), (1, 1));
    let snap = fx.port().list();
    assert_eq!(snap["mode"], "pools");
    assert_eq!(snap["strays"], json!([]));
}

/// 두 번째 쓰기(파일이 이미 있음)는 아무것도 다시 세우지 않는다 — 사람이 `default` 를 빼면 빠진 채로 둔다.
#[test]
fn later_codex_pool_writes_do_not_reseed_default() {
    let fx = CodexSeedFixture::new("reseed", Some("a1"));
    let port = fx.port();
    port.configure(&json!({ "defaultPool": null, "order": { "work": [] }, "agents": {} }))
        .unwrap();
    port.configure(&json!({ "defaultPool": "work", "order": { "work": [] }, "agents": {} }))
        .unwrap();
    let cfg: Value = serde_json::from_slice(&fs::read(&fx.pools).unwrap()).unwrap();
    assert_eq!(cfg["order"].get("default"), None);
    assert_eq!(cfg["defaultPool"], "work");
}

/// 화면이 `default` 를 이미 보내면 그 목록 맨 앞에 계정을 더하기만 한다(겹쳐 넣지 않는다).
#[test]
fn first_codex_pool_write_merges_into_sent_default_order() {
    let fx = CodexSeedFixture::new("merge", Some("a1"));
    fx.port()
        .configure(
            &json!({ "defaultPool": "default", "order": { "default": ["b2"] }, "agents": {} }),
        )
        .unwrap();
    let cfg: Value = serde_json::from_slice(&fs::read(&fx.pools).unwrap()).unwrap();
    assert_eq!(cfg["order"]["default"], json!(["a1", "b2"]));
}

/// 대신 풀리던 계정이 없으면(활성 파일 없음) `default` 를 세우지 않는다.
#[test]
fn first_codex_pool_write_without_legacy_account_does_not_seed() {
    let fx = CodexSeedFixture::new("noseed", None);
    fx.port()
        .configure(&json!({ "defaultPool": null, "order": { "work": [] }, "agents": {} }))
        .unwrap();
    assert!(!fx.root.join("default").exists());
    let cfg: Value = serde_json::from_slice(&fs::read(&fx.pools).unwrap()).unwrap();
    assert_eq!(cfg["order"].get("default"), None);
    assert!(
        harkroom_accounts::named_pool_size(
            harkroom_accounts::AccountHarness::Codex,
            "default",
            fx.get(),
            &fx.base
        )
        .is_none()
    );
}

/// 활성 계정에 로그인 흔적이 없으면 대신 풀기도 없었다 — 세우지 않는다.
#[test]
fn first_codex_pool_write_skips_logged_out_legacy_account() {
    let fx = CodexSeedFixture::new("loggedout", Some("a1"));
    fs::remove_file(fx.root.join("a1/auth.json")).unwrap();
    fx.port()
        .configure(&json!({ "defaultPool": null, "order": { "work": [] }, "agents": {} }))
        .unwrap();
    assert!(fx.root.join("a1").is_dir());
    assert!(!fx.root.join("default").exists());
}
