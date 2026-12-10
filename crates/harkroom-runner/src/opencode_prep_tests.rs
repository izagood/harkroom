use super::*;

/// 기동 때 모든 XDG 앱(opencode·kilo)의 설정을 러너 홈 안에 쓴다 — 사람 자리에는 쓰지 않는다.
#[test]
fn boot_writes_every_xdg_app_inside_runner_home() {
    let root = std::env::temp_dir().join(format!("hk-ocprep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::create_dir_all(root.join("person")).unwrap();
    let mcp = root.join("state/mcp.json");
    std::fs::write(
        &mcp,
        r#"{"mcpServers":{"harkroom":{"command":"/bin/op","args":["mcp"]}}}"#,
    )
    .unwrap();
    let prep = OpencodePrep {
        home: root.join("state/opencode-home"),
        lane: false,
        mcp_config_path: mcp,
        user_xdg_config: None,
        user_xdg_data: None,
        user_home: root.join("person"),
        skills_dir: None,
    };
    prep.boot().unwrap();
    for app in all_xdg_apps() {
        let f = crate::opencode_home::opencode_config_file(&prep.home, &app);
        assert!(f.exists(), "{}", app.dir);
    }
    let person: Vec<_> = walk(&root.join("person"));
    assert!(
        person.is_empty(),
        "사람 자리에 아무것도 안 쓴다: {person:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn walk(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d)
        .map(|r| r.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// H11c-2 B2 — 풀 계정마다 홈이 따로다: 로그인 링크는 **그 계정 폴더**의 `auth.json` 만 가리키고, data 폴더(세션 db 자리)도
/// 계정마다 다르다(계정별 세션). 사람 로그인·사람 data 는 링크하지 않는다. 이름이 문법 밖이거나 lane 러너면 거절한다.
#[test]
fn pool_account_homes_are_per_account_and_link_only_that_account_login() {
    let root = std::env::temp_dir().join(format!("hk-ocpool-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("state")).unwrap();
    let mcp = root.join("state/mcp.json");
    std::fs::write(&mcp, r#"{"mcpServers":{}}"#).unwrap();
    // 사람 로그인(쓰면 안 된다)과 계정 둘(가짜 값).
    let person_data = root.join("person/.local/share");
    for app in all_xdg_apps() {
        std::fs::create_dir_all(person_data.join(app.dir)).unwrap();
        std::fs::write(person_data.join(app.dir).join("auth.json"), "{\"p\":1}").unwrap();
        for acc in ["a1", "a2"] {
            let d = root.join("accounts/team").join(acc).join(app.dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("auth.json"), "{\"fake\":1}").unwrap();
        }
    }
    let base = OpencodePrep {
        home: root.join("state/opencode-home"),
        lane: false,
        mcp_config_path: mcp,
        user_xdg_config: None,
        user_xdg_data: None,
        user_home: root.join("person"),
        skills_dir: None,
    };
    let mut homes = Vec::new();
    for acc in ["a1", "a2"] {
        let dir = root.join("accounts/team").join(acc);
        let p = base.for_pool_account("team", acc, &dir).unwrap();
        assert_eq!(
            p.home,
            root.join("state/opencode-pool-homes/team").join(acc)
        );
        for app in all_xdg_apps() {
            p.before_turn(&app, None, None).unwrap();
            let link = crate::opencode_home::opencode_dirs(&p.home)
                .xdg_data_home
                .join(app.dir)
                .join("auth.json");
            assert_eq!(
                std::fs::read_link(&link).unwrap(),
                dir.join(app.dir).join("auth.json"),
                "{acc} {}",
                app.dir
            );
        }
        homes.push(crate::opencode_home::opencode_dirs(&p.home).xdg_data_home);
    }
    assert_ne!(homes[0], homes[1], "세션 db 자리는 계정마다 다르다");
    // 계정 없는 홈은 건드리지 않았다(사람 로그인 링크는 풀 홈에 없다).
    assert!(!base.home.exists());
    for bad in ["../x", "", "a/b"] {
        assert!(
            base.for_pool_account("team", bad, &root).is_err(),
            "{bad:?}"
        );
        assert!(base.for_pool_account(bad, "a1", &root).is_err(), "{bad:?}");
    }
    let lane = OpencodePrep {
        lane: true,
        ..base.clone()
    };
    assert!(lane.for_pool_account("team", "a1", &root).is_err());
    let _ = std::fs::remove_dir_all(&root);
}
