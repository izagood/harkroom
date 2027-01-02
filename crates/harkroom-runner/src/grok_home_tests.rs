use super::*;
use serde_json::json;

struct Dir(PathBuf);
impl Dir {
    fn new(n: &str) -> Self {
        let d = std::env::temp_dir().join(format!("grok-home-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("ws")).unwrap();
        std::fs::write(
            d.join("mcp.json"),
            json!({"mcpServers": {
                "harkroom": {"command": "/op", "args": ["mcp"], "env": {"A": "1"}},
                "we\"b": {"url": "https://x.test/mcp", "headers": {"H": "v"}},
            }})
            .to_string(),
        )
        .unwrap();
        Dir(std::fs::canonicalize(d).unwrap())
    }
    fn prep(&self, lane: bool) -> GrokPrep {
        GrokPrep {
            home: self.0.join("state/grok-home"),
            lane,
            mcp_config_path: self.0.join("mcp.json"),
            login_dir: self.0.join("login"),
            base_path: Some(self.0.join("bin").to_string_lossy().into_owned()),
            user_home: self.0.join("home"),
            operator_bin: "/op dir/op".into(),
        }
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn config_closes_other_vendors_and_models_in_every_home() {
    let lane = GrokLane {
        base_url: "https://api.x.ai",
        model: "grok-4.6",
    };
    for l in [None, Some(&lane)] {
        let t = config_toml(&Map::new(), l);
        for v in ["claude", "cursor"] {
            assert!(
                t.contains(&format!(
                    "[compat.{v}]\nskills = false\nrules = false\nagents = false\nmcps = false\nhooks = false\n"
                )),
                "{v}"
            );
        }
        assert!(t.contains("allowed_models = [\"grok-*\"]"));
        assert!(t.contains("prompt_suggestions = false"));
        assert!(t.contains("[claude_compat]\nimported = true\n"));
        assert_eq!(
            t.contains("env_key = \"HARKROOM_GROK_LANE_KEY\""),
            l.is_some()
        );
    }
    assert!(config_toml(&Map::new(), Some(&lane)).contains("base_url = \"https://api.x.ai/v1\""));
}

#[test]
fn turn_values_are_names_not_values_and_only_for_our_bridge() {
    let d = Dir::new("mcp");
    let mcp = crate::turn_files::read_mcp_servers(&d.0.join("mcp.json")).unwrap();
    let t = config_toml(&mcp, None);
    assert!(t.contains("[mcp_servers.\"harkroom\"]"));
    assert!(t.contains("\"HARKROOM_TURN_BRIDGE_KEY\" = \"${HARKROOM_TURN_BRIDGE_KEY}\""));
    let web = t.split("[mcp_servers.\"we\\\"b\"]").nth(1).unwrap();
    assert!(!web.contains("HARKROOM_") && web.contains("headers = { \"H\" = \"v\" }"));
}

#[cfg(not(windows))]
#[test]
fn account_home_links_only_that_login_and_keeps_other_trusted_folders() {
    let d = Dir::new("pool");
    let acct = d.0.join("accounts/main/a1");
    std::fs::create_dir_all(&acct).unwrap();
    std::fs::write(acct.join("auth.json"), "{}").unwrap();
    let p = d.prep(false).for_pool_account("main", "a1", &acct).unwrap();
    assert_eq!(p.home, d.0.join("state/grok-pool-homes/main/a1"));
    p.ensure(&p.home, &d.0.join("ws"), None).unwrap();
    std::fs::create_dir_all(d.0.join("ws2")).unwrap();
    p.ensure(&p.home, &d.0.join("ws2"), None).unwrap();
    p.ensure(&p.home, &d.0.join("ws"), None).unwrap();
    // Windows 의 `read_link` 는 앞머리(`\\?\`)를 떼고 준다 — 가리키는 파일로 견준다.
    let link = p.home.join("auth.json");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(
        std::fs::canonicalize(&link).unwrap(),
        std::fs::canonicalize(acct.join("auth.json")).unwrap()
    );
    let trust = std::fs::read_to_string(p.home.join("trusted_folders.toml")).unwrap();
    assert_eq!(trust.matches("trusted = true").count(), 2);
}

#[cfg(not(windows))]
#[test]
fn key_home_refuses_a_login_and_pool_accounts() {
    let d = Dir::new("lane");
    let p = d.prep(true);
    let (a, b) = (p.turn_home("t1"), p.turn_home("t2"));
    assert_ne!(a, b);
    let lane = GrokLane {
        base_url: "https://api.x.ai",
        model: "grok-4.6",
    };
    p.ensure(&a, &d.0.join("ws"), Some(&lane)).unwrap();
    assert!(!a.join("auth.json").exists());
    std::fs::write(a.join("auth.json"), "{}").unwrap();
    assert_eq!(
        p.ensure(&a, &d.0.join("ws"), Some(&lane)).unwrap_err(),
        "harness_login_present"
    );
    assert!(p.for_pool_account("main", "a1", &d.0).is_err());
}

#[test]
fn only_xai_models_pass() {
    assert!(grok_model_ok("grok-4.6"));
    for m in [
        "claude-opus-4-6",
        "gpt-5",
        "grok",
        "",
        "grok-4\n",
        "x/grok-4",
    ] {
        assert!(!grok_model_ok(m), "{m:?}");
    }
}

/// 진짜 실행 파일로 묻는다 — PATH 의 다른 판은 막고, 하크룸이 받은 판이 있으면 그것이 먼저다.
#[cfg(unix)]
#[test]
fn an_old_grok_is_refused_unless_harkroom_installed_a_new_one() {
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new("version");
    let put = |dir: PathBuf, says: &str| {
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("grok");
        std::fs::write(&p, format!("#!/bin/sh\necho '{says}'\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    for lane in [false, true] {
        let g = d.prep(lane);
        let own = d.0.join("home").join(harkroom_accounts::GROK_BIN_DIR);
        let _ = std::fs::remove_dir_all(&own);
        for says in ["grok 1.4.2 (abc)", "grok 2.4.0 (abc)", "모르는 말"] {
            put(d.0.join("bin"), says);
            assert_eq!(g.check_version(), Err(GROK_VERSION_REFUSED.to_string()));
        }
        put(own, "grok 2.0.31 (abc) [unified]");
        assert_eq!(g.check_version(), Ok(()));
    }
    assert!(version_gate(None).is_err(), "못 읽었으면 막는다");
    assert!(GROK_VERSION_REFUSED.contains(harkroom_accounts::GROK_VERSION));
}

#[test]
fn project_config_stops_every_home_before_anything_is_written() {
    let d = Dir::new("proj");
    let repo = d.0.join("repo");
    let ws = repo.join("sub");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let home = d.0.join("home");
    assert!(!has_project_config(&ws, &home));
    for at in [&ws, &repo] {
        let g = at.join(".grok");
        std::fs::create_dir_all(&g).unwrap();
        assert!(!has_project_config(&ws, &home), "빈 폴더");
        std::fs::write(g.join("config.toml"), "").unwrap();
        for lane in [false, true] {
            let p = d.prep(lane);
            let e = p.ensure(&p.home, &ws, None).unwrap_err();
            assert_eq!(e, PROJECT_CONFIG_CODE);
            assert!(!p.home.exists());
        }
        std::fs::remove_dir_all(&g).unwrap();
        // 폴더가 아니어도(링크·파일) 걸린다.
        std::fs::write(&g, "").unwrap();
        assert!(has_project_config(&ws, &home));
        std::fs::remove_file(&g).unwrap();
    }
    assert!(has_project_config(&d.0.join("gone"), &home));
}

#[test]
fn person_home_counts_only_when_it_is_the_project() {
    let d = Dir::new("homeproj");
    let home = d.0.join("home");
    let ws = home.join("a/ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(home.join(".grok/runtime")).unwrap();
    std::fs::create_dir_all(home.join(".git")).unwrap();
    assert!(!has_project_config(&ws, &home), "runtime 만 있다");
    std::fs::write(home.join(".grok/config.toml"), "").unwrap();
    assert!(has_project_config(&ws, &home), "git 뿌리가 홈이다");
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    assert!(!has_project_config(&ws, &home), "git 뿌리가 홈 아래다");
    std::fs::remove_dir_all(home.join(".git")).unwrap();
    std::fs::remove_dir_all(ws.join(".git")).unwrap();
    assert!(!has_project_config(&ws, &home), "git 이 없다");
    assert!(has_project_config(&home, &home), "홈이 작업 폴더다");
}

#[cfg(not(windows))]
#[test]
fn trust_covers_the_git_root_and_the_main_checkout() {
    let d = Dir::new("trust");
    let ws = d.0.join("repo/sub");
    std::fs::create_dir_all(&ws).unwrap();
    let link = d.0.join("main/.git/worktrees/repo");
    std::fs::create_dir_all(&link).unwrap();
    std::fs::write(link.join("commondir"), "../..\n").unwrap();
    let text = format!("gitdir: {}\n", link.display());
    std::fs::write(d.0.join("repo/.git"), text).unwrap();
    let p = d.prep(false);
    for _ in 0..2 {
        p.ensure(&p.home, &ws, None).unwrap();
    }
    let trust = std::fs::read_to_string(p.home.join("trusted_folders.toml")).unwrap();
    assert_eq!(trust.matches("trusted = true").count(), 3);
    for f in [ws.clone(), d.0.join("repo"), d.0.join("main")] {
        assert!(trust.contains(&format!("[folders.{}]\n", q(f.to_str().unwrap()))));
    }
}

/// 판정을 이루는 자리는 턴마다 러너가 쓴 것만 남는다. 구독과 API 키의 홈이 같다.
#[cfg(not(windows))]
#[test]
fn every_home_keeps_only_our_hook_and_turns_the_sandbox_on() {
    let d = Dir::new("judge");
    let lane = GrokLane {
        base_url: "https://api.x.ai",
        model: "grok-4.6",
    };
    for key in [true, false] {
        let p = d.prep(key);
        let home = d.0.join(format!("state/h-{key}"));
        for name in STEERING_NAMES {
            let at = home.join(name);
            if name.contains('.') || name.starts_with("hooks-") || name.starts_with("disabled") {
                std::fs::create_dir_all(&home).unwrap();
                std::fs::write(at, "planted").unwrap();
            } else {
                std::fs::create_dir_all(&at).unwrap();
                std::fs::write(at.join("planted.json"), "planted").unwrap();
            }
        }
        for dir in ["sessions", "hooks"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join("hooks/planted.json"), "planted").unwrap();
        p.ensure(&home, &d.0.join("ws"), key.then_some(&lane))
            .unwrap();
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert_eq!(
            config
                .matches("[sandbox]\nprofile = \"workspace\"\n")
                .count(),
            1
        );
        assert!(config.contains("\"Edit(/op dir/op)\""));
        assert!(home.join("sessions").is_dir());
        for name in STEERING_NAMES {
            assert!(!home.join(name).exists(), "{name}");
        }
        let hooks: Vec<_> = std::fs::read_dir(home.join("hooks")).unwrap().collect();
        assert_eq!(hooks.len(), 1);
        let hook: Value = serde_json::from_str(
            &std::fs::read_to_string(home.join("hooks").join(HOOK_FILE)).unwrap(),
        )
        .unwrap();
        let entry = &hook["hooks"]["PreToolUse"][0];
        // 골라 거는 칸(matcher)이 없어야 모든 도구에 걸린다.
        assert!(entry.get("matcher").is_none());
        assert_eq!(entry["hooks"][0]["failClosed"], true);
        assert_eq!(
            entry["hooks"][0]["command"],
            "\"/op dir/op\" hook pretool --grok || exit 2"
        );
    }
    let mut bad = d.prep(true);
    bad.operator_bin = "/op$(x)".into();
    assert!(
        bad.ensure(&d.0.join("state/bad"), &d.0.join("ws"), Some(&lane))
            .is_err()
    );
}

/// 한 홈을 두 턴이 쓸 때 — 다음 턴이 홈을 맞추는 동안에도 우리 hook 은 한순간도 비지 않고, 신뢰 장부의 줄도 잃지 않는다.
#[cfg(not(windows))]
#[test]
fn a_shared_home_never_loses_the_hook_while_another_turn_starts() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let d = Dir::new("shared");
    let p = d.prep(false);
    for i in 0..8 {
        std::fs::create_dir_all(d.0.join(format!("w{i}"))).unwrap();
    }
    p.ensure(&p.home, &d.0.join("ws"), None).unwrap();
    let hook = p.home.join("hooks").join(HOOK_FILE);
    let want = std::fs::read_to_string(&hook).unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let watch = s.spawn(|| {
            let mut seen = 0;
            while !done.load(Ordering::Relaxed) || seen == 0 {
                assert_eq!(std::fs::read_to_string(&hook).unwrap(), want);
                seen += 1;
            }
        });
        let turns: Vec<_> = (0..8)
            .map(|i| {
                let (p, ws) = (&p, d.0.join(format!("w{i}")));
                s.spawn(move || {
                    for _ in 0..5 {
                        p.ensure(&p.home, &ws, None).unwrap();
                    }
                })
            })
            .collect();
        let ok = turns.into_iter().all(|t| t.join().is_ok());
        done.store(true, Ordering::Relaxed);
        watch.join().unwrap();
        assert!(ok);
    });
    let trust = std::fs::read_to_string(p.home.join("trusted_folders.toml")).unwrap();
    assert_eq!(trust.matches("trusted = true").count(), 9);
}

/// Windows 에서는 샌드박스가 걸리지 않으므로 어떤 연결로도 띄우지 않는다.
#[cfg(windows)]
#[test]
fn every_home_is_refused_where_the_sandbox_is_not_enforced() {
    let d = Dir::new("nosandbox");
    let p = d.prep(true);
    let home = p.turn_home("t1");
    let lane = GrokLane {
        base_url: "https://api.x.ai",
        model: "grok-4.6",
    };
    assert_eq!(
        p.ensure(&home, &d.0.join("ws"), Some(&lane)).unwrap_err(),
        "grok_sandbox_unsupported"
    );
    assert!(!home.join("config.toml").exists());
}
