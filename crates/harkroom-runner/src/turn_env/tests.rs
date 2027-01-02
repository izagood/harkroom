use super::*;
use AgentHarness::*;

/// `Path::join` 과 같은 꼴의 기대값 — Windows 는 붙이는 자리에 `\\` 가 들어간다.
fn jp(base: &str, rel: &str) -> String {
    Path::new(base).join(rel).to_string_lossy().into_owned()
}

fn parent(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

const HOME: &str = "/h";

#[test]
fn inherits_parent_and_strips_denylist() {
    let p = parent(&[
        ("PATH", "/usr/bin"),
        ("FOO", "1"),
        ("CLAUDE_CODE_CHILD_SESSION", "1"),
        ("ANTHROPIC_API_KEY", "k"),
    ]);
    let env = child_env(&ChildEnvInput::new(ClaudeCode), &p, Path::new(HOME)).unwrap();
    assert_eq!(env.get("FOO").map(String::as_str), Some("1"));
    assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
    for k in HARNESS_ENV_DENYLIST {
        assert!(!env.contains_key(k), "{k}");
    }
}

#[test]
fn per_turn_names_are_overwritten_or_removed() {
    let p = parent(&[
        (RUNNER_TURN_ID_ENV, "old-turn"),
        (RUNNER_TURN_CAUSE_ENV, "old-cause"),
        (RUNNER_GATE_FILE_ENV, "/old/gate"),
        (CODEX_HOOK_SPEC_ENV, "old-spec"),
        (RUNNER_TURN_KEY_SHELL_ENV, "old-shell"),
        (RUNNER_TURN_KEY_BRIDGE_ENV, "old-bridge"),
    ]);
    let mut ci = ChildEnvInput::new(Codex);
    ci.codex_home = Some(Path::new(CODEX_ISO));
    let env = child_env(&ci, &p, Path::new(HOME)).unwrap();
    assert_eq!(env[RUNNER_TURN_ID_ENV], "");
    assert_eq!(env[RUNNER_TURN_CAUSE_ENV], "");
    for k in [
        RUNNER_GATE_FILE_ENV,
        CODEX_HOOK_SPEC_ENV,
        RUNNER_TURN_KEY_SHELL_ENV,
        RUNNER_TURN_KEY_BRIDGE_ENV,
    ] {
        assert!(!env.contains_key(k), "{k}");
    }

    let mut i = ChildEnvInput::new(Codex);
    i.codex_home = Some(Path::new(CODEX_ISO));
    i.turn_id = Some("t1");
    i.cause_message_id = Some("m1");
    i.gate_file = Some(Path::new("/new/gate"));
    i.codex_hook_spec = Some("spec");
    let env = child_env(&i, &p, Path::new(HOME)).unwrap();
    assert_eq!(env[RUNNER_TURN_ID_ENV], "t1");
    assert_eq!(env[RUNNER_TURN_CAUSE_ENV], "m1");
    assert_eq!(env[RUNNER_GATE_FILE_ENV], "/new/gate");
    assert_eq!(env[CODEX_HOOK_SPEC_ENV], "spec");
}

#[test]
fn lane_turn_builds_from_allow_list() {
    let p = parent(&[
        ("PATH", "/usr/bin"),
        ("GITHUB_TOKEN", "g"),
        ("LC_CTYPE", "x"),
        ("XDG_RUNTIME_DIR", "/r"),
        ("HARKROOM_RUNNER_SECRET", "s"),
    ]);
    let lane = BTreeMap::from([
        ("HARKROOM_LANE_API_KEY".to_owned(), "k".to_owned()),
        ("HARKROOM_LANE_BASE_URL".to_owned(), "https://g".to_owned()),
    ]);
    let mut i = ChildEnvInput::new(Codex);
    i.codex_home = Some(Path::new(CODEX_ISO));
    i.provider_env = Some(&lane);
    let env = child_env(&i, &p, Path::new(HOME)).unwrap();
    assert!(!env.contains_key("GITHUB_TOKEN"));
    assert!(env.contains_key("LC_CTYPE") && env.contains_key("XDG_RUNTIME_DIR"));
    assert_eq!(env["HARKROOM_LANE_API_KEY"], "k");
    // 주소는 argv 조립에만 쓴다.
    assert!(!env.contains_key("HARKROOM_LANE_BASE_URL"));
    // security #2095 nit: 부모 env 에 링크 열쇠가 있어도 lane 자식에게는 닿지 않는다(값으로도 없다).
    assert!(!env.contains_key("HARKROOM_RUNNER_SECRET"));
    assert!(!env.values().any(|v| v == "s"));
}

#[test]
fn claude_lane_takes_custom_line_env_but_not_names_harkroom_fills() {
    let lane = BTreeMap::from([
        (
            "ANTHROPIC_BASE_URL".to_owned(),
            "https://gw.example.com".to_owned(),
        ),
        ("ANTHROPIC_AUTH_TOKEN".to_owned(), "k".to_owned()),
        ("ANTHROPIC_MODEL".to_owned(), "vendor/m".to_owned()),
        ("MAX_THINKING_TOKENS".to_owned(), "16000".to_owned()),
    ]);
    let mut i = ChildEnvInput::new(ClaudeCode);
    i.provider_env = Some(&lane);
    let env = child_env(&i, &BTreeMap::new(), Path::new(HOME)).unwrap();
    assert_eq!(env["ANTHROPIC_MODEL"], "vendor/m");
    assert_eq!(env["MAX_THINKING_TOKENS"], "16000");
    assert_eq!(env["CLAUDE_CODE_SUBPROCESS_ENV_SCRUB"], "1");
    // harkroom 이 턴마다 채우는 이름은 조용히 덮지 않고 막는다.
    let bad = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), "/x".to_owned())]);
    i.provider_env = Some(&bad);
    assert!(child_env(&i, &BTreeMap::new(), Path::new(HOME)).is_err());
}

#[test]
fn lane_rejects_unknown_key_and_names_only_the_key() {
    let lane = BTreeMap::from([("OPENAI_API_KEY".to_owned(), "sk-secret".to_owned())]);
    let mut i = ChildEnvInput::new(Pi);
    i.provider_env = Some(&lane);
    let err = child_env(&i, &BTreeMap::new(), Path::new(HOME)).unwrap_err();
    assert_eq!(
        err,
        ChildEnvError::LaneKeyNotAllowed {
            harness: Pi,
            key: "OPENAI_API_KEY".into()
        }
    );
    assert!(!err.to_string().contains("sk-secret"));
    let mut g = ChildEnvInput::new(Gemini);
    g.provider_env = Some(&lane);
    assert!(child_env(&g, &BTreeMap::new(), Path::new(HOME)).is_err());
}

#[test]
fn lane_fixed_env_wins_over_parent() {
    let p = parent(&[("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", "0")]);
    let lane = BTreeMap::from([("ANTHROPIC_AUTH_TOKEN".to_owned(), "t".to_owned())]);
    let mut i = ChildEnvInput::new(ClaudeCode);
    i.provider_env = Some(&lane);
    let env = child_env(&i, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["CLAUDE_CODE_SUBPROCESS_ENV_SCRUB"], "1");
    // 인증 주입 키는 부모에서는 지워도 lane 이 준 값은 얹힌다.
    assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "t");
}

#[test]
fn opencode_lane_sets_xdg_test_home_and_gh() {
    let lane = BTreeMap::from([("OPENCODE_CONFIG".to_owned(), "/t/turn.json".to_owned())]);
    let mut i = ChildEnvInput::new(Opencode);
    i.provider_env = Some(&lane);
    i.opencode_home = Some(Path::new("/oc"));
    i.gh_config_dir = Some(Path::new("/h/.config/gh"));
    let env = child_env(&i, &BTreeMap::new(), Path::new(HOME)).unwrap();
    assert_eq!(env["XDG_CONFIG_HOME"], jp("/oc", "config"));
    assert_eq!(env["XDG_DATA_HOME"], jp("/oc", "data"));
    assert_eq!(env["XDG_STATE_HOME"], jp("/oc", "state"));
    assert_eq!(env["OPENCODE_TEST_HOME"], jp("/oc", "lane-home"));
    assert_eq!(env["OPENCODE_DISABLE_PROJECT_CONFIG"], "1");
    assert_eq!(env[GH_CONFIG_DIR_ENV], "/h/.config/gh");
    assert_eq!(env["PATH"], jp("/h", ".opencode/bin"));
}

#[test]
fn pi_and_omp_homes() {
    let p = parent(&[
        ("PI_CODING_AGENT_SESSION_DIR", "/x"),
        ("OMP_PROFILE", "p"),
        ("HOME", "/h"),
        ("PATH", "/usr/bin"),
    ]);
    let mut i = ChildEnvInput::new(Pi);
    i.pi_home = Some(Path::new("/pi"));
    let env = child_env(&i, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["PI_CODING_AGENT_DIR"], "/pi");
    assert!(!env.contains_key("PI_CODING_AGENT_SESSION_DIR"));
    assert_eq!(
        env["PATH"],
        format!("/usr/bin{PATH_LIST_SEP}{}", jp("/h", ".pi/agent/bin"))
    );

    let mut o = ChildEnvInput::new(Omp);
    o.omp_home = Some(Path::new("/omp"));
    let env = child_env(&o, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["HOME"], jp("/omp", "home"));
    assert_eq!(env["PI_CODING_AGENT_DIR"], jp("/omp", "agent"));
    assert!(!env.contains_key("OMP_PROFILE"));
    // PATH 뒤 자리는 러너의 홈 기준이다(omp 가 옮긴 HOME 이 아니다).
    assert_eq!(
        env["PATH"],
        format!("/usr/bin{PATH_LIST_SEP}{}", jp("/h", ".local/bin"))
    );
    o.omp_agent_dir = Some(Path::new("/omp/thread/agent"));
    assert_eq!(
        child_env(&o, &p, Path::new(HOME)).unwrap()["PI_CODING_AGENT_DIR"],
        "/omp/thread/agent"
    );
}

#[test]
fn claude_and_codex_homes_absent_when_none() {
    let env = child_env(
        &ChildEnvInput::new(ClaudeCode),
        &BTreeMap::new(),
        Path::new(HOME),
    )
    .unwrap();
    assert!(!env.contains_key("CLAUDE_CONFIG_DIR") && !env.contains_key("CODEX_HOME"));
    assert!(!env.contains_key("PATH"));
    let mut i = ChildEnvInput::new(ClaudeCode);
    i.claude_config_dir = Some(Path::new("/acct"));
    assert_eq!(
        child_env(&i, &BTreeMap::new(), Path::new(HOME)).unwrap()["CLAUDE_CONFIG_DIR"],
        "/acct"
    );
    let mut c = ChildEnvInput::new(Codex);
    c.codex_home = Some(Path::new("/cx"));
    assert_eq!(
        child_env(&c, &BTreeMap::new(), Path::new(HOME)).unwrap()["CODEX_HOME"],
        "/cx"
    );
}

#[test]
fn turn_keys_by_delivery() {
    let p = parent(&[(RUNNER_LINK_SECRET_ENV, "s")]);
    let keys = TurnKeys {
        shell: "sh".into(),
        bridge: "br".into(),
    };
    let mut c = ChildEnvInput::new(Codex);
    c.codex_home = Some(Path::new(CODEX_ISO));
    c.turn_keys = Some(&keys);
    let env = child_env(&c, &p, Path::new(HOME)).unwrap();
    assert!(!env.contains_key(RUNNER_LINK_SECRET_ENV));
    assert_eq!(env[RUNNER_TURN_KEY_SHELL_ENV], "sh");
    assert_eq!(env[RUNNER_TURN_KEY_BRIDGE_ENV], "br");

    let mut cl = ChildEnvInput::new(ClaudeCode);
    cl.turn_keys = Some(&keys);
    let env = child_env(&cl, &p, Path::new(HOME)).unwrap();
    assert!(!env.contains_key(RUNNER_TURN_KEY_BRIDGE_ENV));

    let mut oc = ChildEnvInput::new(Opencode);
    oc.opencode_home = Some(Path::new("/oc"));
    oc.turn_keys = Some(&keys);
    oc.opencode_turn_config = Some(Path::new("/t/oc.json"));
    let env = child_env(&oc, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["OPENCODE_CONFIG"], "/t/oc.json");
    assert!(!env.contains_key(RUNNER_TURN_KEY_BRIDGE_ENV));

    // kilo 는 같은 턴 설정을 `KILO_CONFIG` 로 받는다(7.8.17 실측) — `OPENCODE_CONFIG` 이름은 싣지 않는다.
    let mut ki = ChildEnvInput::new(crate::adapter::AgentHarness::Kilo);
    ki.opencode_home = Some(Path::new("/oc"));
    ki.turn_keys = Some(&keys);
    ki.opencode_turn_config = Some(Path::new("/t/oc.json"));
    let env = child_env(&ki, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["KILO_CONFIG"], "/t/oc.json");
    assert!(!env.contains_key("OPENCODE_CONFIG"));
    assert!(!env.contains_key(RUNNER_LINK_SECRET_ENV));

    // pi 는 stdio MCP 자식에 env 를 통째로 넘긴다 — 다리 열쇠를 env 로 받고 링크 secret 은 없다.
    let mut pi = ChildEnvInput::new(crate::adapter::AgentHarness::Pi);
    pi.pi_home = Some(Path::new("/pi"));
    pi.turn_keys = Some(&keys);
    let env = child_env(&pi, &p, Path::new(HOME)).unwrap();
    assert_eq!(env[RUNNER_TURN_KEY_BRIDGE_ENV], "br");
    assert_eq!(env[RUNNER_TURN_KEY_SHELL_ENV], "sh");
    assert!(!env.contains_key(RUNNER_LINK_SECRET_ENV));

    // omp 도 env 로 받는다(HOME 을 옮기는 하네스) — 링크 secret 은 없다.
    let mut om = ChildEnvInput::new(crate::adapter::AgentHarness::Omp);
    om.omp_home = Some(Path::new("/omp"));
    om.turn_keys = Some(&keys);
    if let Ok(env) = child_env(&om, &p, Path::new(HOME)) {
        assert_eq!(env[RUNNER_TURN_KEY_BRIDGE_ENV], "br");
        assert!(!env.contains_key(RUNNER_LINK_SECRET_ENV));
    } else {
        panic!("omp child env");
    }

    // 열쇠가 없는 턴은 링크 secret 을 그대로 둔다.
    let mut plain = ChildEnvInput::new(Codex);
    plain.codex_home = Some(Path::new(CODEX_ISO));
    let env = child_env(&plain, &p, Path::new(HOME)).unwrap();
    assert_eq!(env[RUNNER_LINK_SECRET_ENV], "s");
}

#[test]
fn gh_config_dir_rules() {
    let h = Path::new(HOME);
    let r = |s: &str| vec![s.to_owned()];
    assert_eq!(
        lane_gh_config_dir(Opencode, true, &r("Bash(gh pr view:*)"), None, h),
        Some(PathBuf::from("/h/.config/gh"))
    );
    assert_eq!(
        lane_gh_config_dir(Opencode, true, &r("Bash(gh:*)"), Some("/x"), h),
        Some(PathBuf::from("/x/gh"))
    );
    assert_eq!(
        lane_gh_config_dir(Opencode, true, &r("Bash(gh)"), Some("rel"), h),
        Some(PathBuf::from("/h/.config/gh"))
    );
    assert_eq!(
        lane_gh_config_dir(Opencode, true, &r("Bash(ghx:*)"), None, h),
        None
    );
    assert_eq!(
        lane_gh_config_dir(Opencode, true, &r("Bash(gh:*) x"), None, h),
        None
    );
    assert_eq!(
        lane_gh_config_dir(Opencode, false, &r("Bash(gh:*)"), None, h),
        None
    );
    assert_eq!(
        lane_gh_config_dir(Kilo, true, &r("Bash(gh:*)"), None, h),
        None
    );
}

#[test]
fn harness_path_appends_after() {
    let h = Path::new(HOME);
    assert_eq!(harness_path(ClaudeCode, Some("/a"), h), "/a");
    assert_eq!(harness_path(ClaudeCode, None, h), "");
    let kilo = jp("/h", ".kilo/bin");
    assert_eq!(
        harness_path(Kilo, Some("/a"), h),
        format!("/a{PATH_LIST_SEP}{kilo}")
    );
    assert_eq!(harness_path(Kilo, None, h), kilo);
    // 하크룸이 받은 grok 만 앞이다 — 사람 PATH 의 옛 1.x 가 이기지 않게.
    let own = jp("/h", ".harkroom-agent/tools/grok/bin");
    let official = jp("/h", ".grok/bin");
    assert_eq!(
        harness_path(Grok, Some("/a"), h),
        format!("{own}{PATH_LIST_SEP}/a{PATH_LIST_SEP}{official}")
    );
}

#[test]
fn harness_parent_env_passes_only_allowed_names() {
    let runner: BTreeMap<String, String> = [
        ("PATH", "/usr/bin"),
        ("HOME", "/h"),
        ("LC_ALL", "C"),
        ("XDG_CONFIG_HOME", "/h/.config"),
        ("CODEX_HOME", "/h/.codex"),
        ("SSH_AUTH_SOCK", "/tmp/ssh"),
        ("HARKROOM_OPERATOR_SOCKET", "/tmp/op.sock"),
        ("HARKROOM_RUNNER_ID", "r1"),
        ("HARKROOM_RUNNER_SECRET", "link-secret-x"),
        ("HARKROOM_PAT", "hk_pat_x"),
        ("HARKROOM_TURN_SECRETS_DIR", "/s"),
        ("HARKROOM_MCP_CONFIG", "/tmp/mcp.json"),
        ("GITHUB_TOKEN", "ghp_x"),
        ("ANTHROPIC_API_KEY", "sk-x"),
        ("AWS_SECRET_ACCESS_KEY", "aws-x"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let got = harness_parent_env(&runner);
    let keys: Vec<&str> = got.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "HARKROOM_OPERATOR_SOCKET",
            "HARKROOM_RUNNER_ID",
            "HOME",
            "LC_ALL",
            "PATH",
            "SSH_AUTH_SOCK",
            "XDG_CONFIG_HOME",
        ]
    );
    assert_eq!(got["PATH"], "/usr/bin");
    for v in got.values() {
        for bad in ["link-secret-x", "hk_pat_x", "ghp_x", "sk-x", "aws-x"] {
            assert!(!v.contains(bad));
        }
    }
    // 자식 env 끝까지: 턴 열쇠가 없는 턴에도 링크 열쇠·PAT 가 실리지 않는다.
    let env = child_env(&ChildEnvInput::new(ClaudeCode), &got, Path::new(HOME)).unwrap();
    assert!(!env.contains_key("HARKROOM_RUNNER_SECRET"));
    assert!(!env.contains_key("HARKROOM_PAT"));
    assert!(!env.contains_key("GITHUB_TOKEN"));
}

/// 러너가 정한 codex 격리 홈(시험용 자리).
const CODEX_ISO: &str = "/state/codex-home";

/// c1: codex 자식은 러너가 정한 격리 홈만 쓴다 — 부모(러너) env 의 `CODEX_HOME`(사람 `~/.codex`)은 어느 하네스에도 안 간다.
#[test]
fn codex_child_uses_only_isolated_home() {
    let p = parent(&[("CODEX_HOME", "/h/.codex"), ("PATH", "/usr/bin")]);
    let mut ci = ChildEnvInput::new(Codex);
    ci.codex_home = Some(Path::new(CODEX_ISO));
    let env = child_env(&ci, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["CODEX_HOME"], CODEX_ISO);
    // 다른 하네스에는 부모 값이 실리지 않는다(물려받으면 그 안에서 codex 를 부를 때 사람 홈이 된다).
    for h in [ClaudeCode, crate::adapter::AgentHarness::Opencode] {
        let mut i = ChildEnvInput::new(h);
        i.opencode_home = Some(Path::new("/state/opencode-home"));
        let env = child_env(&i, &p, Path::new(HOME)).unwrap();
        assert!(!env.contains_key("CODEX_HOME"), "{h:?}");
    }
    // 러너 env 를 고를 때부터 빠진다.
    let runner: BTreeMap<String, String> =
        [("CODEX_HOME".to_owned(), "/h/.codex".to_owned())].into();
    assert!(harness_parent_env(&runner).is_empty());
}

/// c1: codex 턴인데 격리 홈이 없으면 env 를 만들지 않는다 — 띄우면 codex 가 `$HOME/.codex` 를 쓴다.
#[test]
fn codex_without_isolated_home_is_refused() {
    let p = parent(&[("CODEX_HOME", "/h/.codex")]);
    let e = child_env(&ChildEnvInput::new(Codex), &p, Path::new(HOME)).unwrap_err();
    assert!(matches!(e, ChildEnvError::CodexHomeMissing));
    assert!(e.to_string().starts_with("codex_home_missing"));
}

/// o1: opencode·kilo 자식은 러너가 정한 격리 XDG 홈만 쓴다 — 부모(러너) env 의 사람 XDG 자리는 덮인다. 홈이 없으면 env 를 짓지 않는다.
#[test]
fn opencode_child_uses_only_isolated_xdg_home() {
    let p = parent(&[
        ("XDG_CONFIG_HOME", "/h/.config"),
        ("XDG_DATA_HOME", "/h/.local/share"),
        ("XDG_STATE_HOME", "/h/.local/state"),
    ]);
    for h in [Opencode, crate::adapter::AgentHarness::Kilo] {
        let mut i = ChildEnvInput::new(h);
        i.opencode_home = Some(Path::new("/state/opencode-home"));
        let env = child_env(&i, &p, Path::new(HOME)).unwrap();
        assert_eq!(
            env["XDG_CONFIG_HOME"],
            jp("/state/opencode-home", "config"),
            "{h:?}"
        );
        assert_eq!(
            env["XDG_DATA_HOME"],
            jp("/state/opencode-home", "data"),
            "{h:?}"
        );
        assert_eq!(
            env["XDG_STATE_HOME"],
            jp("/state/opencode-home", "state"),
            "{h:?}"
        );
        let e = child_env(&ChildEnvInput::new(h), &p, Path::new(HOME)).unwrap_err();
        assert!(matches!(e, ChildEnvError::OpencodeHomeMissing), "{h:?}");
    }
}

fn git_keys() -> TurnKeys {
    TurnKeys {
        shell: "sh".into(),
        bridge: "br".into(),
    }
}

#[test]
fn git_credential_env_is_added_after_existing_entries() {
    let keys = git_keys();
    let p = parent(&[
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "someone"),
    ]);
    let mut c = ChildEnvInput::new(ClaudeCode);
    c.turn_keys = Some(&keys);
    c.git_credential_bin = Some("/Apps/Hark room/it's/op");
    let env = child_env(&c, &p, Path::new(HOME)).unwrap();
    assert_eq!(env["GIT_CONFIG_COUNT"], "4");
    assert_eq!(env[GIT_CREDENTIAL_AT_ENV], "1");
    // 있던 줄은 그대로.
    assert_eq!(env["GIT_CONFIG_KEY_0"], "user.name");
    assert_eq!(env["GIT_CONFIG_VALUE_0"], "someone");
    // github.com 에만: 비우기 → 우리 도우미 → 경로 넘기기.
    let helper = "credential.https://github.com.helper";
    assert_eq!(env["GIT_CONFIG_KEY_1"], helper);
    assert_eq!(env["GIT_CONFIG_VALUE_1"], "");
    assert_eq!(env["GIT_CONFIG_KEY_2"], helper);
    assert_eq!(
        env["GIT_CONFIG_VALUE_2"],
        r#"!'/Apps/Hark room/it'\''s/op' git-credential"#
    );
    assert_eq!(
        env["GIT_CONFIG_KEY_3"],
        "credential.https://github.com.useHttpPath"
    );
    assert_eq!(env["GIT_CONFIG_VALUE_3"], "true");
    // 토큰·계정 이름은 env 에 없다 — 도우미 경로뿐이다.
    assert!(!env.contains_key("GH_TOKEN") && !env.contains_key("GITHUB_TOKEN"));
}

#[test]
fn git_credential_env_needs_a_turn_key_and_skips_lane_turns() {
    let keys = git_keys();
    let none = |env: &BTreeMap<String, String>| {
        !env.contains_key("GIT_CONFIG_COUNT") && !env.contains_key(GIT_CREDENTIAL_AT_ENV)
    };
    // 턴 열쇠가 없으면 도우미가 오퍼레이터에 물을 수 없다.
    let mut c = ChildEnvInput::new(ClaudeCode);
    c.git_credential_bin = Some("/op");
    assert!(none(
        &child_env(&c, &BTreeMap::new(), Path::new(HOME)).unwrap()
    ));
    // 오퍼레이터 실행 파일을 모르면 얹지 않는다.
    let mut c = ChildEnvInput::new(ClaudeCode);
    c.turn_keys = Some(&keys);
    assert!(none(
        &child_env(&c, &BTreeMap::new(), Path::new(HOME)).unwrap()
    ));
    c.git_credential_bin = Some("");
    assert!(none(
        &child_env(&c, &BTreeMap::new(), Path::new(HOME)).unwrap()
    ));
    // lane 턴은 사람 자격과 떼어 둔 턴이다.
    let lane = BTreeMap::new();
    let mut c = ChildEnvInput::new(ClaudeCode);
    c.turn_keys = Some(&keys);
    c.git_credential_bin = Some("/op");
    c.provider_env = Some(&lane);
    assert!(none(
        &child_env(&c, &BTreeMap::new(), Path::new(HOME)).unwrap()
    ));
}

#[test]
fn git_credential_env_does_not_stack_on_its_own_entries() {
    let mut env = BTreeMap::new();
    add_git_credential_env(&mut env, "/old/op");
    let first = env.clone();
    add_git_credential_env(&mut env, "/old/op");
    assert_eq!(env, first);
    add_git_credential_env(&mut env, "/new/op");
    assert_eq!(env["GIT_CONFIG_COUNT"], "3");
    assert_eq!(env["GIT_CONFIG_VALUE_1"], "!'/new/op' git-credential");
    // 그 뒤에 누가 줄을 더 얹었으면 걷지 않고 뒤에 잇는다(남의 줄을 지우지 않는다).
    env.insert("GIT_CONFIG_COUNT".into(), "4".into());
    env.insert("GIT_CONFIG_KEY_3".into(), "user.name".into());
    env.insert("GIT_CONFIG_VALUE_3".into(), "x".into());
    add_git_credential_env(&mut env, "/new/op");
    assert_eq!(env["GIT_CONFIG_COUNT"], "7");
    assert_eq!(env[GIT_CREDENTIAL_AT_ENV], "4");
    assert_eq!(env["GIT_CONFIG_KEY_3"], "user.name");
}

#[test]
fn a_local_lane_address_is_reached_directly() {
    let lane = |local: bool| {
        let mut m = BTreeMap::from([("ANTHROPIC_AUTH_TOKEN".to_owned(), "k".to_owned())]);
        if local {
            m.insert(LANE_LOCAL_ENV.to_owned(), "1".to_owned());
        }
        m
    };
    let run = |lane: &BTreeMap<String, String>, p: &[(&str, &str)]| {
        let mut i = ChildEnvInput::new(ClaudeCode);
        i.provider_env = Some(lane);
        let env = child_env(&i, &parent(p), Path::new(HOME)).unwrap();
        assert!(!env.contains_key(LANE_LOCAL_ENV));
        (
            env.get("NO_PROXY").cloned(),
            env.get("no_proxy").cloned(),
            env.get("HTTP_PROXY").cloned(),
        )
    };
    let s = |v: &str| Some(v.to_owned());
    let proxy = ("HTTP_PROXY", "http://p.example:1");
    let both = "127.0.0.1,localhost";
    let on = lane(true);
    assert_eq!(run(&on, &[proxy]), (s(both), s(both), s(proxy.1)));
    // 있던 값은 두 이름 모두에서 지킨다.
    let kept = s("a.example,127.0.0.1,localhost");
    for name in ["NO_PROXY", "no_proxy"] {
        let r = run(&on, &[proxy, (name, "a.example")]);
        assert_eq!((r.0, r.1), (kept.clone(), kept.clone()), "{name}");
    }
    let r = run(
        &on,
        &[
            ("NO_PROXY", "a.example"),
            ("no_proxy", "b.example, LOCALHOST"),
        ],
    );
    assert_eq!(r.0, kept);
    assert_eq!(r.1, s("b.example, LOCALHOST,127.0.0.1"));
    assert_eq!(run(&on, &[("NO_PROXY", "*")]).0, s("*"));
    // 이 기기 안 주소가 아니면 손대지 않는다.
    let r = run(&lane(false), &[proxy, ("NO_PROXY", "a.example")]);
    assert_eq!(r, (s("a.example"), None, s(proxy.1)));
}

#[test]
fn a_boxed_turn_finds_its_own_git_first_and_has_no_git_credential() {
    let keys = git_keys();
    let mut p = parent(&[("PATH", "/usr/bin")]);
    add_git_credential_env(&mut p, "/op");
    let lane = BTreeMap::new();
    for provider_env in [None, Some(&lane)] {
        let mut c = ChildEnvInput::new(ClaudeCode);
        c.turn_keys = Some(&keys);
        c.git_credential_bin = Some("/op");
        c.provider_env = provider_env;
        let plain = child_env(&c, &p, Path::new(HOME)).unwrap();
        c.git_dir = Some("/state/git");
        let env = child_env(&c, &p, Path::new(HOME)).unwrap();
        assert_eq!(
            env["PATH"],
            format!("/state/git{PATH_LIST_SEP}{}", plain["PATH"])
        );
        assert!(
            !env.iter()
                .any(|(k, v)| k.contains("CREDENTIAL") || v.contains("credential")),
            "{:?}",
            EnvNames(&env)
        );
    }
}
