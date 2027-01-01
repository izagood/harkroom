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
    assert_eq!(
        std::fs::read_link(p.home.join("auth.json")).unwrap(),
        acct.join("auth.json")
    );
    let trust = std::fs::read_to_string(p.home.join("trusted_folders.toml")).unwrap();
    assert_eq!(trust.matches("trusted = true").count(), 2);
}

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
