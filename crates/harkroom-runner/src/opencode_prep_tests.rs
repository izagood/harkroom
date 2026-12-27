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
        pool_account: false,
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
        pool_account: false,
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

/// H11c-2 C k1 — 풀 계정 원본 로그인(`<앱>/auth.json`)이 사람 auth.json 링크면 홈을 짓지 않고 `Login` 으로 거절한다(그 계정 표지).
/// 계정 폴더가 뿌리 밖(링크)이어도 같다. 사람 로그인을 풀 홈에 링크하지 않는다.
#[cfg(unix)]
#[test]
fn pool_account_rejects_login_linked_to_person_auth() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("hk-ocpool-k1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("state")).unwrap();
    let mcp = root.join("state/mcp.json");
    std::fs::write(&mcp, r#"{"mcpServers":{}}"#).unwrap();
    let person = root.join("person/.local/share/opencode/auth.json");
    std::fs::create_dir_all(person.parent().unwrap()).unwrap();
    std::fs::write(&person, "{\"p\":1}").unwrap();
    let base = OpencodePrep {
        home: root.join("state/opencode-home"),
        lane: false,
        mcp_config_path: mcp,
        user_xdg_config: None,
        user_xdg_data: None,
        user_home: root.join("person"),
        skills_dir: None,
        pool_account: false,
    };
    // 원본 auth.json 이 사람 파일 링크.
    let a1 = root.join("accounts/team/a1/opencode");
    std::fs::create_dir_all(&a1).unwrap();
    symlink(&person, a1.join("auth.json")).unwrap();
    let e = base
        .for_pool_account("team", "a1", &root.join("accounts/team/a1"))
        .unwrap_err();
    assert_eq!(
        e,
        crate::pool_login::PoolPrepError::Login(crate::pool_login::PoolLoginError::LoginIsLink)
    );
    assert!(
        !root.join("state/opencode-pool-homes/team/a1").exists(),
        "홈을 짓지 않는다"
    );
    // 계정 폴더 자체가 사람 data 뿌리 링크.
    symlink(
        root.join("person/.local/share"),
        root.join("accounts/team/a2"),
    )
    .unwrap();
    let e = base
        .for_pool_account("team", "a2", &root.join("accounts/team/a2"))
        .unwrap_err();
    assert!(
        matches!(e, crate::pool_login::PoolPrepError::Login(_)),
        "{e:?}"
    );
    // 이름 문법·lane 거절은 Login 이 아니다(표지 없이 그 시도만 닫는다).
    assert!(matches!(
        base.for_pool_account("team", "../x", &root),
        Err(crate::pool_login::PoolPrepError::Other(_))
    ));
    let _ = std::fs::remove_dir_all(&root);
}

/// H11c-2 C k2 — 풀 계정 홈은 사람 설정의 provider `options` 를 허용 목록(주소·시간 조절)으로 줄이고, 모델 headers·키와
/// `{env:}`·`{file:}` 칸을 뺀다. 계정 없는 홈은 그대로.
#[test]
fn pool_account_home_strips_provider_secrets_from_person_config() {
    let root = std::env::temp_dir().join(format!("hk-ocpool-k2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("state")).unwrap();
    let mcp = root.join("state/mcp.json");
    std::fs::write(&mcp, r#"{"mcpServers":{}}"#).unwrap();
    let cfg = root.join("person/.config/opencode");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(
        cfg.join("opencode.json"),
        r#"{"model":"p/m","provider":{
            "p":{"options":{"apiKey":"sk-person-literal","baseURL":"https://x.example/v1"},"models":{"m":{}}},
            "q":{"options":{"apiKey":"{env:PERSON_KEY}","headers":{"Authorization":"Bearer {file:~/.secret}","X-Keep":"ok"}}},
            "h":{"options":{"baseURL":"https://h.example/v1","timeout":600000,"headers":{"Authorization":"Bearer sk-person-header","x-api-key":"sk-person-xkey"}},
                 "models":{"hm":{"name":"HM","headers":{"Authorization":"Bearer sk-person-model"},"options":{"apiKey":"sk-person-mopt","reasoningEffort":"high"}}}},
            "b":{"npm":"@ai-sdk/amazon-bedrock","options":{"region":"us-east-1","accessKeyId":"AKIAPERSON","secretAccessKey":"sk-person-aws","sessionToken":"sk-person-sess","profile":"person-profile"}}
        }}"#,
    )
    .unwrap();
    let acc = root.join("accounts/team/a1");
    std::fs::create_dir_all(acc.join("opencode")).unwrap();
    std::fs::write(acc.join("opencode/auth.json"), "{\"fake\":1}").unwrap();
    let base = OpencodePrep {
        home: root.join("state/opencode-home"),
        lane: false,
        mcp_config_path: mcp,
        user_xdg_config: None,
        user_xdg_data: None,
        user_home: root.join("person"),
        skills_dir: None,
        pool_account: false,
    };
    let app = all_xdg_apps()
        .into_iter()
        .find(|a| a.dir == "opencode")
        .unwrap();
    let read = |home: &Path| -> serde_json::Value {
        let f = crate::opencode_home::opencode_config_file(home, &app);
        serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
    };
    let p = base.for_pool_account("team", "a1", &acc).unwrap();
    p.before_turn(&app, None, None).unwrap();
    let c = read(&p.home);
    let text = c.to_string();
    for secret in [
        "sk-person-literal",
        "PERSON_KEY",
        "{env:",
        "{file:",
        "apiKey",
        "sk-person-header",
        "sk-person-xkey",
        "sk-person-model",
        "sk-person-mopt",
        "AKIAPERSON",
        "sk-person-aws",
        "sk-person-sess",
        "person-profile",
        "headers",
    ] {
        assert!(!text.contains(secret), "풀 홈에 {secret} 이 남았다: {text}");
    }
    // 나머지는 그대로 — 제공자·모델 고르기는 사람 설정을 따른다.
    assert_eq!(c["model"], "p/m");
    assert_eq!(
        c["provider"]["p"]["options"]["baseURL"],
        "https://x.example/v1"
    );
    // options 는 허용 목록(security s155 막음 2) — 박힌 headers 리터럴·제공자별 자격 칸은 다 빠지고 주소·시간 조절만 남는다.
    assert_eq!(c["provider"]["q"]["options"], serde_json::json!({}));
    assert_eq!(
        c["provider"]["h"]["options"],
        serde_json::json!({"baseURL":"https://h.example/v1","timeout":600000})
    );
    assert_eq!(
        c["provider"]["h"]["models"]["hm"],
        serde_json::json!({"name":"HM","options":{"reasoningEffort":"high"}})
    );
    assert_eq!(c["provider"]["b"]["npm"], "@ai-sdk/amazon-bedrock");
    assert_eq!(c["provider"]["b"]["options"], serde_json::json!({}));
    // 계정 없는 홈(사람 로그인으로 도는 러너)은 사람 설정 그대로다.
    base.before_turn(&app, None, None).unwrap();
    assert_eq!(
        read(&base.home)["provider"]["p"]["options"]["apiKey"],
        "sk-person-literal"
    );
    let _ = std::fs::remove_dir_all(&root);
}
