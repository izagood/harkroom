use super::*;
use AgentHarness::*;
use MentionPermission::*;

fn env0() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("PATH".to_string(), "/usr/bin".to_string()),
        ("ANTHROPIC_API_KEY".to_string(), "x".to_string()),
    ])
}

fn build(o: &TurnCommandOptions<'_>) -> Result<TurnPlan, TurnCommandError> {
    build_turn_command(o, &env0(), Path::new("/h"))
}

fn pos(args: &[String], x: &str) -> usize {
    args.iter()
        .position(|a| a == x)
        .unwrap_or_else(|| panic!("{x} 없음: {args:?}"))
}

#[test]
fn claude_mention_auto_order() {
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.mcp_config_path = "/m.json";
    o.model = Some("opus");
    o.effort = Some("high");
    o.system_prompt = "지시";
    o.system_prompt_file = Some("/sp");
    o.claude_config_dir = Some(Path::new("/cc"));
    let p = build(&o).unwrap();
    assert_eq!(p.command, "claude");
    let a = &p.args;
    assert_eq!(
        &a[..6],
        [
            "--session-id",
            "sid",
            "--setting-sources",
            "user,project",
            "--permission-mode",
            "auto"
        ]
    );
    // 세션 → 설정 자리 → 권한 → 규칙 → chrome → MCP → 모델 → effort → 지시문
    let order = [
        pos(a, "--permission-mode"),
        pos(a, "--disallowedTools"),
        pos(a, "--no-chrome"),
        pos(a, "--mcp-config"),
        pos(a, "--model"),
        pos(a, "--effort"),
        pos(a, "--append-system-prompt-file"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{a:?}");
    assert!(
        !a.iter().any(|x| x == "지시"),
        "지시문 본문이 argv 에 올랐다"
    );
    // 인증 주입 키는 벗긴다.
    assert!(!p.env.contains_key("ANTHROPIC_API_KEY"));
    assert_eq!(p.cwd, None);
}

#[test]
fn claude_resume_and_interactive_has_no_permission() {
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Interactive, Auto, "/op");
    o.session_id = Some("sid");
    o.is_first_turn = false;
    let a = build(&o).unwrap().args;
    assert_eq!(&a[..2], ["-r", "sid"]);
    assert!(
        !a.iter()
            .any(|x| x == "--permission-mode" || x == "--disallowedTools")
    );
    assert_eq!(a[pos(&a, "--setting-sources") + 1], "user,project");
}

/// 멘션 턴의 argv 에서 만든 백그라운드 회차와 리뷰 포크도 같은 자리의 설정만 읽는다.
#[test]
fn claude_background_and_fork_keep_setting_sources() {
    let plan = |p: MentionPermission| {
        let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, p, "/op");
        o.session_id = Some("sid");
        o.mcp_config_path = "/m.json";
        build(&o).unwrap().args
    };
    let bg = crate::bg_executor::bg_executor_args(&plan(Readonly), "new").unwrap();
    let fork = crate::review_fork::review_fork_args(&plan(Auto), "sid", None);
    for args in [bg, fork] {
        assert_eq!(args[pos(&args, "--setting-sources") + 1], "user,project");
    }
}

#[test]
fn claude_needs_session_and_operator() {
    let o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    assert!(matches!(build(&o), Err(TurnCommandError::Check(_))));
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "");
    o.session_id = Some("sid");
    assert_eq!(build(&o), Err(TurnCommandError::EmptyOperatorBin));
}

#[test]
fn claude_lane_auto_is_dont_ask() {
    let lane = BTreeMap::new();
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.provider_env = Some(&lane);
    let a = build(&o).unwrap().args;
    assert_eq!(a[pos(&a, "--permission-mode") + 1], "dontAsk");
}

#[test]
fn pi_and_omp_readonly_always_get_tools_list() {
    // security(#1943): pi·omp 는 프리셋에 권한 조각이 없다 — 읽기 전용 `--tools` 가 조립에서 빠지면 안 된다.
    for h in [Pi, Omp] {
        let mut o = TurnCommandOptions::new(h, TurnMode::Mention, Readonly, "/op");
        o.session_id = Some("sid");
        o.pi_home = Some(Path::new("/pi"));
        o.omp_home = Some(Path::new("/omp"));
        o.omp_thread = Some(OmpThread {
            cwd: Path::new("/omp/cwd/t"),
            agent_dir: Path::new("/omp/agent"),
        });
        o.workspace_dir = Some(Path::new("/ws"));
        assert_eq!(build(&o), Err(TurnCommandError::ReadonlyToolListMissing(h)));
        o.readonly_tool_list = Some("read,grep");
        let a = build(&o).unwrap().args;
        assert_eq!(a[pos(&a, "--tools") + 1], "read,grep", "{h:?}");
        // auto 턴에는 목록을 붙이지 않는다.
        o.mention_permission = Auto;
        assert!(!build(&o).unwrap().args.iter().any(|x| x == "--tools"));
    }
}

#[test]
fn pi_session_dir_pinned_and_lane_no_context_files() {
    let lane = BTreeMap::new();
    let mut o = TurnCommandOptions::new(Pi, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.pi_home = Some(Path::new("/pi"));
    let a = build(&o).unwrap().args;
    assert_eq!(
        a[pos(&a, "--session-dir") + 1],
        Path::new("/pi").join("sessions").to_string_lossy()
    );
    assert!(!a.iter().any(|x| x == "--no-context-files"));
    o.provider_env = Some(&lane);
    assert!(
        build(&o)
            .unwrap()
            .args
            .iter()
            .any(|x| x == "--no-context-files")
    );
    o.pi_home = None;
    assert!(matches!(
        build(&o),
        Err(TurnCommandError::MissingHome { .. })
    ));
}

#[test]
fn omp_pins_dirs_and_refuses_cwd_inside_workspace() {
    let mut o = TurnCommandOptions::new(Omp, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.omp_home = Some(Path::new("/omp"));
    o.omp_thread = Some(OmpThread {
        cwd: Path::new("/omp/cwd/t"),
        agent_dir: Path::new("/omp/agent"),
    });
    o.workspace_dir = Some(Path::new("/ws"));
    let p = build(&o).unwrap();
    let a = &p.args;
    assert_eq!(
        a[pos(a, "--config") + 1],
        Path::new("/omp").join("overlay.yml").to_string_lossy()
    );
    assert_eq!(a[pos(a, "--add-dir") + 1], "/ws");
    assert_eq!(p.cwd.as_deref(), Some(Path::new("/omp/cwd/t")));
    for cwd in ["/ws", "/ws/sub"] {
        o.omp_thread = Some(OmpThread {
            cwd: Path::new(cwd),
            agent_dir: Path::new("/omp/agent"),
        });
        assert_eq!(
            build(&o),
            Err(TurnCommandError::OmpCwdInsideWorkspace),
            "{cwd}"
        );
    }
    // 이름만 겹치는 형제 폴더는 안이 아니다.
    o.omp_thread = Some(OmpThread {
        cwd: Path::new("/ws2"),
        agent_dir: Path::new("/omp/agent"),
    });
    assert!(build(&o).is_ok());
    o.workspace_dir = None;
    assert!(matches!(
        build(&o),
        Err(TurnCommandError::MissingHome { .. })
    ));
}

#[test]
fn codex_exec_first_turn_and_home_required() {
    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    assert!(matches!(
        build(&o),
        Err(TurnCommandError::MissingHome { .. })
    ));
    o.codex_home = Some(Path::new("/cx"));
    let p = build(&o).unwrap();
    assert_eq!(p.command, "codex");
    assert!(
        p.args
            .iter()
            .any(|x| x == "sandbox_mode=\"workspace-write\"")
    );
    assert!(
        p.args
            .iter()
            .any(|x| x.starts_with("mcp_servers.harkroom.command="))
    );
    let lane = BTreeMap::new();
    o.provider_env = Some(&lane);
    assert_eq!(build(&o), Err(TurnCommandError::CodexLaneNoBaseUrl));
}

/// 에이전트별 codex 샌드박스 열 칸 — 기본은 argv 에 칸 키가 없고, 켠 에이전트는 `sandbox_mode` 뒤에 붙고, 읽기 전용 턴은 무시한다.
#[test]
fn codex_mention_carries_agent_sandbox_after_sandbox_mode() {
    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    o.codex_home = Some(Path::new("/cx"));
    let p = build(&o).unwrap();
    assert!(
        !p.args
            .iter()
            .any(|x| x.starts_with("sandbox_workspace_write."))
    );
    o.codex_sandbox = CodexSandbox {
        network_access: true,
        writable_roots: vec!["/srv/repo".into()],
    };
    let p = build(&o).unwrap();
    let mode = pos(&p.args, "sandbox_mode=\"workspace-write\"");
    let net = pos(&p.args, "sandbox_workspace_write.network_access=true");
    let roots = pos(
        &p.args,
        "sandbox_workspace_write.writable_roots=[\"/srv/repo\"]",
    );
    assert!(mode < net && net < roots, "{:?}", p.args);
    assert_eq!(p.args[net - 1], "-c");
    assert_eq!(p.args[roots - 1], "-c");
    let mut r = TurnCommandOptions::new(Codex, TurnMode::Mention, Readonly, "/op");
    r.codex_home = Some(Path::new("/cx"));
    r.codex_sandbox = o.codex_sandbox.clone();
    let p = build(&r).unwrap();
    assert!(p.args.iter().any(|x| x == "sandbox_mode=\"read-only\""));
    assert!(
        !p.args
            .iter()
            .any(|x| x.starts_with("sandbox_workspace_write."))
    );
}

#[test]
fn codex_lane_and_extra_mcp() {
    use crate::turn_files::McpServerEntry;
    let extra = vec![(
        "slack-work".to_string(),
        McpServerEntry::Http {
            sse: false,
            url: "https://mcp.example.com/mcp".into(),
            headers: vec![("Authorization".into(), "Bearer SECRET-1".into())],
        },
    )];
    let mut lane = BTreeMap::new();
    lane.insert(
        "HARKROOM_LANE_BASE_URL".to_string(),
        "http://127.0.0.1:9".to_string(),
    );
    lane.insert("HARKROOM_LANE_API_KEY".to_string(), "k".to_string());
    let home = PathBuf::from("/codex");
    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    o.codex_home = Some(&home);
    o.extra_mcp_servers = &extra;
    o.provider_env = Some(&lane);
    let p = build(&o).unwrap();
    assert!(!p.args.join(" ").contains("SECRET-1"));
    let at = |needle: &str| p.args.iter().position(|x| x.starts_with(needle)).unwrap();
    // 정본 순서: 프리셋 MCP → 추가 MCP → lane.
    assert!(at("mcp_servers.harkroom.env_vars=") < at("mcp_servers.slack-work.url="));
    assert!(at("mcp_servers.slack-work.bearer_token_env_var=") < at("model_provider="));
    assert_eq!(
        p.env
            .get("HARKROOM_MCP_BEARER_SLACK_WORK")
            .map(String::as_str),
        Some("SECRET-1")
    );
    // claude 는 파일로 받으므로 bearer env 를 얹지 않는다.
    let mut c = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    c.session_id = Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
    c.mcp_config_path = "/m.json";
    c.extra_mcp_servers = &extra;
    let p = build(&c).unwrap();
    assert!(p.env.keys().all(|k| !k.starts_with("HARKROOM_MCP_BEARER_")));
}

#[test]
fn opencode_lane_agent_and_readonly() {
    let lane = BTreeMap::new();
    let mut o = TurnCommandOptions::new(Kilo, TurnMode::Mention, Auto, "/op");
    o.opencode_home = Some(Path::new("/oc"));
    let p = build(&o).unwrap();
    assert_eq!(p.command, "kilo");
    assert_eq!(p.args, ["--auto"]);
    o.provider_env = Some(&lane);
    o.lane_agent = Some("lane-c1");
    assert_eq!(build(&o).unwrap().args, ["--agent", "lane-c1"]);
    o.lane_agent = None;
    let a = build(&o).unwrap().args;
    assert!(
        !a.iter().any(|x| x == "--auto"),
        "lane auto 에 --auto 가 붙었다"
    );
    o.mention_permission = Readonly;
    let a = build(&o).unwrap().args;
    assert!(!a.iter().any(|x| x == "--auto"));
    o.opencode_home = None;
    assert!(matches!(
        build(&o),
        Err(TurnCommandError::MissingHome { .. })
    ));
}

#[test]
fn turn_keys_need_a_delivery_path() {
    let keys = TurnKeys {
        shell: "s".into(),
        bridge: "b".into(),
    };
    let mut o = TurnCommandOptions::new(Opencode, TurnMode::Mention, Auto, "/op");
    o.opencode_home = Some(Path::new("/oc"));
    o.turn_keys = Some(&keys);
    if turn_key_delivery_of(Opencode) == Some(TurnKeyDelivery::TurnConfigEnv) {
        assert_eq!(
            build(&o),
            Err(TurnCommandError::TurnKeysNeedTurnConfig(Opencode))
        );
    }
    for h in RUNNABLE {
        if turn_key_delivery_of(h).is_none() {
            let mut o = TurnCommandOptions::new(h, TurnMode::Mention, Auto, "/op");
            o.session_id = Some("sid");
            o.turn_keys = Some(&keys);
            o.codex_home = Some(Path::new("/cx"));
            o.opencode_home = Some(Path::new("/oc"));
            o.pi_home = Some(Path::new("/pi"));
            o.omp_home = Some(Path::new("/omp"));
            o.omp_thread = Some(OmpThread {
                cwd: Path::new("/omp/cwd/t"),
                agent_dir: Path::new("/omp/agent"),
            });
            o.workspace_dir = Some(Path::new("/ws"));
            assert_eq!(build(&o), Err(TurnCommandError::TurnKeysNoDelivery(h)));
        }
    }
    // 열쇠 값은 argv 에 오르지 않는다.
    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    o.codex_home = Some(Path::new("/cx"));
    o.turn_keys = Some(&keys);
    if let Ok(p) = build(&o) {
        assert!(!p.args.iter().any(|x| x == "s" || x == "b"));
    }
}

const RUNNABLE: [AgentHarness; 7] = crate::turn_preset::RUNNABLE_HARNESSES;

#[test]
fn command_rule_env_and_stdin_pass_through() {
    let rules = BTreeMap::from([("HARKROOM_RULES".to_string(), "1".to_string())]);
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.command_rule_env = Some(&rules);
    o.stdin_file = Some(Path::new("/in"));
    let p = build(&o).unwrap();
    assert_eq!(p.env.get("HARKROOM_RULES").map(String::as_str), Some("1"));
    assert_eq!(p.stdin_file.as_deref(), Some(Path::new("/in")));
}

#[test]
fn gemini_is_unsupported_and_errors_carry_no_paths() {
    let o = TurnCommandOptions::new(Gemini, TurnMode::Mention, Auto, "/op");
    assert!(matches!(build(&o), Err(TurnCommandError::Check(_))));
    let mut o = TurnCommandOptions::new(Omp, TurnMode::Mention, Auto, "/secret-op");
    o.session_id = Some("sid");
    o.omp_home = Some(Path::new("/secret-omp"));
    o.omp_thread = Some(OmpThread {
        cwd: Path::new("/secret-ws/x"),
        agent_dir: Path::new("/a"),
    });
    o.workspace_dir = Some(Path::new("/secret-ws"));
    let msg = build(&o).unwrap_err().to_string();
    assert!(!msg.contains("secret"), "{msg}");
}

#[cfg(unix)]
#[test]
fn non_utf8_claude_config_dir_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    // security(#1944 낮음): UTF-8 이 아닌 계정 폴더 경로를 `~/.claude` 로 떨어뜨리지 않고 거절한다.
    let bad = Path::new(std::ffi::OsStr::from_bytes(b"/cc/\xff"));
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.mcp_config_path = "/m.json";
    o.claude_config_dir = Some(bad);
    let e = build(&o).unwrap_err();
    assert_eq!(e, TurnCommandError::ClaudeConfigDirNotUtf8);
    assert!(!e.to_string().contains("/cc"));
    o.claude_config_dir = Some(Path::new("/cc"));
    let a = build(&o).unwrap().args;
    assert!(a.iter().any(|x| x == "Edit(//cc/settings.json)"), "{a:?}");
}

/// security #1952 낮음 1: 추가 stdio MCP env 이름이 codex 자식 env(부모에서 물려받은 것)에 **다른 값**으로 이미 있으면
/// 그 값은 argv 에 남기고 자식 env 의 사람 값은 덮지 않는다. 겹치지 않는 이름만 `env_vars` 로 옮긴다.
#[test]
fn codex_extra_stdio_env_does_not_override_parent_value() {
    use crate::turn_files::McpServerEntry;
    let extra = vec![(
        "tool".to_string(),
        McpServerEntry::Stdio {
            command: "/bin/tool".into(),
            args: vec![],
            env: Some(vec![
                ("MY_SERVICE_TOKEN".into(), "server".into()),
                ("NEW_ONE".into(), "n".into()),
            ]),
        },
    )];
    let mut parent = env0();
    parent.insert("MY_SERVICE_TOKEN".into(), "human".into());
    let home = PathBuf::from("/codex");
    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    o.codex_home = Some(&home);
    o.extra_mcp_servers = &extra;
    let p = build_turn_command(&o, &parent, Path::new("/h")).unwrap();
    assert_eq!(
        p.env.get("MY_SERVICE_TOKEN").map(String::as_str),
        Some("human")
    );
    assert_eq!(p.env.get("NEW_ONE").map(String::as_str), Some("n"));
    let joined = p.args.join(" ");
    assert!(
        joined.contains("mcp_servers.tool.env_vars=[\"NEW_ONE\"]"),
        "{joined}"
    );
    assert!(
        joined.contains("mcp_servers.tool.env=") && joined.contains("\"server\""),
        "{joined}"
    );
    // 바탕에 없으면 둘 다 옮겨진다(argv 에 값 없음).
    let p = build(&o).unwrap();
    assert!(!p.args.join(" ").contains("\"server\""));
    assert_eq!(
        p.env.get("MY_SERVICE_TOKEN").map(String::as_str),
        Some("server")
    );
}

#[test]
fn turn_marker_files_reach_child_env() {
    // T4c: 표식 자리는 자식 env 로만 간다(argv 아님). 없으면 싣지 않는다.
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    let p = build(&o).unwrap();
    assert!(!p.env.contains_key("HARKROOM_GATE_FILE"));
    assert!(!p.env.contains_key("HARKROOM_MCP_READY_FILE"));
    o.gate_file = Some(Path::new("/st/gate-signal/g1"));
    o.mcp_ready_file = Some(Path::new("/st/mcp-ready/m1"));
    let p = build(&o).unwrap();
    assert_eq!(
        p.env.get("HARKROOM_GATE_FILE").map(String::as_str),
        Some("/st/gate-signal/g1")
    );
    assert_eq!(
        p.env.get("HARKROOM_MCP_READY_FILE").map(String::as_str),
        Some("/st/mcp-ready/m1")
    );
    assert!(
        !p.args
            .iter()
            .any(|x| x.contains("gate-signal") || x.contains("mcp-ready"))
    );
}

/// claude 턴은 모드·권한·연결과 상관없이 `--settings` 가 정확히 하나이고, 거기서 내장 계획 플러그인이 꺼져 있다.
/// auto 턴의 hook 은 그대로 남는다. 다른 하네스에는 싣지 않는다.
#[test]
fn claude_every_turn_disables_builtin_plan_plugin() {
    let lane = BTreeMap::new();
    for (mode, p, lane_on, hooks) in [
        (
            TurnMode::Mention,
            Auto,
            false,
            &[
                "PreToolUse",
                "PostToolUse",
                "PermissionRequest",
                "Notification",
            ][..],
        ),
        (
            TurnMode::Mention,
            Auto,
            true,
            &["PreToolUse", "PostToolUse"][..],
        ),
        (TurnMode::Mention, Readonly, false, &[][..]),
        (TurnMode::Interactive, Auto, false, &[][..]),
    ] {
        let mut o = TurnCommandOptions::new(ClaudeCode, mode, p, "/op");
        o.session_id = Some("sid");
        o.command_hook = true;
        o.post_tool_since_seq = Some(7);
        o.provider_env = lane_on.then_some(&lane);
        let a = build(&o).unwrap().args;
        assert_eq!(a.iter().filter(|x| *x == "--settings").count(), 1, "{a:?}");
        let v: serde_json::Value = serde_json::from_str(&a[pos(&a, "--settings") + 1]).unwrap();
        assert_eq!(v["enabledPlugins"]["cc-plugin-plan@builtin"], false);
        let got: Vec<&str> = v["hooks"]
            .as_object()
            .map(|h| h.keys().map(String::as_str).collect())
            .unwrap_or_default();
        assert_eq!(got, hooks, "{mode:?} {p:?} lane={lane_on}");
    }

    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    o.codex_home = Some(Path::new("/codex"));
    let a = build(&o).unwrap().args;
    assert!(!a.iter().any(|x| x.contains("cc-plugin-plan")), "{a:?}");
}

/// 기기 안 자동 메모리를 끄는 스위치 — claude 를 띄우는 모든 모드·권한·첫 턴/이어받기·로그인/lane 에 있고, 다른 하네스에는 없다.
#[test]
fn claude_every_turn_disables_auto_memory() {
    const NAME: &str = "CLAUDE_CODE_DISABLE_AUTO_MEMORY";
    let lane = BTreeMap::from([("ANTHROPIC_AUTH_TOKEN".to_string(), "t".to_string())]);
    // 러너 env 에 켜는 값이 남아 있어도 끈다.
    let mut parent = env0();
    parent.insert(NAME.into(), "0".into());
    for mode in [TurnMode::Mention, TurnMode::Interactive] {
        for permission in [Auto, Readonly] {
            for first in [true, false] {
                for provider_env in [None, Some(&lane)] {
                    let mut o = TurnCommandOptions::new(ClaudeCode, mode, permission, "/op");
                    o.session_id = Some("sid");
                    o.is_first_turn = first;
                    o.provider_env = provider_env;
                    let p = build_turn_command(&o, &parent, Path::new("/h")).unwrap();
                    assert_eq!(
                        p.env.get(NAME).map(String::as_str),
                        Some("1"),
                        "{mode:?} {permission:?} first={first} lane={}",
                        provider_env.is_some()
                    );
                }
            }
        }
    }
    let mut o = TurnCommandOptions::new(Codex, TurnMode::Mention, Auto, "/op");
    o.codex_home = Some(Path::new("/codex"));
    assert!(!build(&o).unwrap().env.contains_key(NAME));
}

/// API 키 턴의 추가 env 파일은 `SessionStart` hook 으로만 간다 — 있던 hook 은 남고, 경로 이름표는 하네스 env 로 새지 않는다.
#[test]
fn lane_shell_env_file_becomes_a_session_start_hook() {
    use crate::lane_shell_env::LANE_SHELL_ENV_FILE;
    let mut lane = BTreeMap::from([("MY_TOKEN".to_string(), "secret-v".to_string())]);
    lane.insert(LANE_SHELL_ENV_FILE.into(), "/s/t1.sh".into());
    let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
    o.session_id = Some("sid");
    o.post_tool_since_seq = Some(7);
    o.provider_env = Some(&lane);
    let p = build(&o).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&p.args[pos(&p.args, "--settings") + 1]).unwrap();
    let hooks = v["hooks"].as_object().unwrap();
    assert!(hooks.contains_key("PreToolUse") && hooks.contains_key("PostToolUse"));
    let cmd = v["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(cmd.contains("/s/t1.sh") && cmd.contains("CLAUDE_ENV_FILE"));
    assert_eq!(v["enabledPlugins"]["cc-plugin-plan@builtin"], false);
    assert!(!p.args.iter().any(|a| a.contains("secret-v")));
    assert!(!p.env.contains_key(LANE_SHELL_ENV_FILE));
    assert_eq!(p.env["MY_TOKEN"], "secret-v");
}

/// 명령을 auto 로 고친 키의 턴 — 모드·격리·hook 이 함께 바뀌고 거절 규칙은 그대로다. 이름표는 하네스 env 로 새지 않는다.
#[test]
fn an_edited_key_command_opens_in_auto_with_the_same_denials() {
    let plain = BTreeMap::new();
    let edited = BTreeMap::from([(
        LANE_COMMAND_ENV.to_string(),
        r#"{"permissionMode":"auto","args":["--verbose","--tools=Read,Bash"]}"#.to_string(),
    )]);
    let turn = |lane: Option<&BTreeMap<String, String>>, mode, p| {
        let mut o = TurnCommandOptions::new(ClaudeCode, mode, p, "/op");
        o.session_id = Some("sid");
        o.command_hook = true;
        o.provider_env = lane;
        build(&o).unwrap()
    };
    let pre = |p: &TurnPlan| {
        let v: serde_json::Value =
            serde_json::from_str(&p.args[pos(&p.args, "--settings") + 1]).unwrap();
        v["hooks"]["PreToolUse"].to_string()
    };
    let denied = |p: &TurnPlan| {
        let from = pos(&p.args, "--disallowedTools") + 1;
        let n = p.args[from..].iter().take_while(|a| !a.starts_with("--"));
        n.cloned().collect::<Vec<_>>()
    };
    let (key, auto, login) = (
        turn(Some(&plain), TurnMode::Mention, Auto),
        turn(Some(&edited), TurnMode::Mention, Auto),
        turn(None, TurnMode::Mention, Auto),
    );
    let mode = |p: &TurnPlan| p.args[pos(&p.args, "--permission-mode") + 1].clone();
    assert_eq!((mode(&key), mode(&auto)), ("dontAsk".into(), "auto".into()));
    assert_eq!(auto.env[exec_key_command::ISOLATION_ENV], "0");
    assert_eq!(auto.env[exec_key_command::AUTO_SERVER_ENV], "0");
    assert!(!auto.env.contains_key(LANE_COMMAND_ENV));
    assert!(!denied(&key).is_empty());
    assert_eq!(denied(&auto), denied(&key));
    assert!(pre(&key).contains("--lane") && !pre(&auto).contains("--lane"));
    // 더한 인자는 harkroom 이 정하는 인자보다 앞이다.
    assert!(pos(&auto.args, "--tools=Read,Bash") < pos(&auto.args, "--permission-mode"));
    assert!(auto.args.contains(&"--verbose".to_string()));

    // 고치지 않은 키는 격리를 켠 채다. 구독 턴에는 격리·명령이 없다.
    assert_eq!(key.env[exec_key_command::ISOLATION_ENV], "1");
    assert!(!key.env.contains_key(exec_key_command::AUTO_SERVER_ENV));
    assert_eq!(mode(&login), "auto");
    assert!(!login.env.contains_key(exec_key_command::ISOLATION_ENV));
    assert!(!login.env.contains_key(exec_key_command::AUTO_SERVER_ENV));

    // 읽기 전용 턴은 명령을 고쳐도 auto 로 열리지 않고 격리도 켜 둔다.
    let ro = turn(Some(&edited), TurnMode::Mention, Readonly);
    assert_eq!(mode(&ro), "dontAsk");
    assert_eq!(ro.env[exec_key_command::ISOLATION_ENV], "1");
}

/// 읽기 전용 턴의 argv 는 키의 명령을 고쳐도 한 글자도 바뀌지 않는다 — `--tools` 는 고정 목록 하나뿐이다.
#[test]
fn a_readonly_turn_ignores_the_added_args() {
    let plain = BTreeMap::new();
    let edited = BTreeMap::from([(
        LANE_COMMAND_ENV.to_string(),
        r#"{"permissionMode":"auto","args":["--verbose","--tools=Agent,Skill"]}"#.to_string(),
    )]);
    let args = |lane: &BTreeMap<String, String>| {
        let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Readonly, "/op");
        o.session_id = Some("sid");
        o.provider_env = Some(lane);
        build(&o).unwrap().args
    };
    let ro = args(&edited);
    assert_eq!(ro, args(&plain));
    let tools: Vec<_> = ro.iter().filter(|a| a.starts_with("--tools")).collect();
    assert_eq!(tools, ["--tools"]);
    assert_eq!(
        ro[pos(&ro, "--tools") + 1],
        crate::turn_rules::READONLY_TOOLS.join(",")
    );
}

/// 물음·멈춤 hook 과 그 신호 파일은 함께 붙는다 — 구독 턴과 auto 로 고친 키에만.
#[test]
fn an_auto_key_turn_gets_the_gate_hooks_and_their_signal() {
    let lane = |c: &str| BTreeMap::from([(LANE_COMMAND_ENV.to_string(), c.to_string())]);
    let plain = BTreeMap::from([("ANTHROPIC_MODEL".to_string(), "m".to_string())]);
    let args_only = lane(r#"{"args":["--verbose"]}"#);
    let auto = lane(r#"{"permissionMode":"auto"}"#);
    for (env, p, hooked) in [
        (None, Auto, true),
        (Some(&auto), Auto, true),
        (Some(&plain), Auto, false),
        (Some(&args_only), Auto, false),
        (Some(&auto), Readonly, false),
    ] {
        let empty = BTreeMap::new();
        let listed = lane_listed_only(ClaudeCode, env.unwrap_or(&empty));
        assert_eq!(
            crate::turn_preset::attaches_gate_hook(ClaudeCode, p, listed),
            hooked
        );
        let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, p, "/op");
        o.session_id = Some("sid");
        o.provider_env = env;
        o.gate_file = hooked.then_some(Path::new("/s/gate"));
        let t = build(&o).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&t.args[pos(&t.args, "--settings") + 1]).unwrap();
        for h in ["PermissionRequest", "Notification"] {
            assert_eq!(v["hooks"][h].is_array(), hooked, "{h} {env:?} {p:?}");
        }
        assert_eq!(t.env.contains_key("HARKROOM_GATE_FILE"), hooked);
    }
    // 다른 하네스는 이 칸을 읽지 않는다.
    assert!(lane_listed_only(Codex, &auto));
}

/// 규칙에 어긋난 명령이 여기까지 오면 기본 명령으로 대신 돌리지 않고 막는다. 다른 하네스는 이 칸을 읽지 않는다.
#[test]
fn a_key_command_that_breaks_the_rules_never_starts() {
    for bad in [
        r#"{"permissionMode":"bypassPermissions"}"#,
        r#"{"args":["--dangerously-skip-permissions"]}"#,
        r#"{"args":["--disallowedTools=Read"]}"#,
        "{",
    ] {
        let lane = BTreeMap::from([(LANE_COMMAND_ENV.to_string(), bad.to_string())]);
        let mut o = TurnCommandOptions::new(ClaudeCode, TurnMode::Mention, Auto, "/op");
        o.session_id = Some("sid");
        o.provider_env = Some(&lane);
        assert!(
            matches!(build(&o), Err(TurnCommandError::LaneCommand)),
            "{bad}"
        );
    }
}

#[test]
fn a_boxed_claude_turn_pins_its_path_and_cannot_enter_a_worktree() {
    let mut o = TurnCommandOptions::new(
        AgentHarness::ClaudeCode,
        TurnMode::Mention,
        MentionPermission::Auto,
        "/op",
    );
    o.session_id = Some("s");
    o.mcp_config_path = "/m.json";
    let settings = |p: &TurnPlan| -> serde_json::Value {
        serde_json::from_str(&p.args[pos(&p.args, "--settings") + 1]).unwrap()
    };
    let plain = build(&o).unwrap();
    assert!(settings(&plain).get("env").is_none());
    assert!(!plain.args.iter().any(|a| a == "EnterWorktree"));

    o.boxed_git = Some("/state/git");
    let boxed = build(&o).unwrap();
    assert!(boxed.env["PATH"].starts_with("/state/git"));
    assert_eq!(settings(&boxed)["env"]["PATH"], boxed.env["PATH"].as_str());
    assert_eq!(settings(&boxed)["hooks"], settings(&plain)["hooks"]);
    let denied = pos(&boxed.args, "--disallowedTools")..pos(&boxed.args, "--allowedTools");
    assert!(denied.contains(&pos(&boxed.args, "EnterWorktree")));
    // 설정을 새로 싣는 하위 턴도 같은 PATH 를 쓴다.
    let off = crate::turn_rules::plan_plugin_off_args(&boxed.args);
    let off: serde_json::Value = serde_json::from_str(&off[1]).unwrap();
    assert_eq!(off["env"]["PATH"], boxed.env["PATH"].as_str());

    o.mode = TurnMode::Interactive;
    let typed = build(&o).unwrap();
    assert_eq!(settings(&typed)["env"]["PATH"], typed.env["PATH"].as_str());
    let at = pos(&typed.args, "--disallowedTools");
    assert_eq!(typed.args[at + 1], "EnterWorktree");
    assert!(typed.args[at + 2].starts_with("--"));
    o.boxed_git = None;
    let plain = build(&o).unwrap();
    assert!(!plain.args.iter().any(|a| a == "--disallowedTools"));
    o.boxed_git = Some("/state/git");

    o.harness = AgentHarness::Codex;
    assert!(matches!(
        build(&o),
        Err(TurnCommandError::NoBox(AgentHarness::Codex))
    ));
}
