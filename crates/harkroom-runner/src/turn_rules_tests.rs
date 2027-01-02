use super::*;

const OP: &str = "/Applications/Harkroom.app/Contents/MacOS/harkroom-operator";

#[test]
fn readonly_rules_are_single_tokens() {
    assert_eq!(READONLY_ALLOW.len(), 25);
    assert_eq!(READONLY_ALLOW[0], "ToolSearch");
    assert_eq!(READONLY_ALLOW[1], "mcp__harkroom__message_post");
    assert_eq!(READONLY_RULES.len(), 6);
    assert_eq!(READONLY_RULES[0], "--disallowedTools");
    assert_eq!(READONLY_RULES[1], "Bash,WebFetch,WebSearch");
    assert_eq!(READONLY_RULES[3], READONLY_ALLOW.join(","));
    assert_eq!(READONLY_RULES[5], "ToolSearch,Read,Grep,Glob");
    // 상태를 바꾸는 도구는 열지 않는다.
    for t in [
        "grant_delegate",
        "permission_request",
        "secret_mount",
        "agent_call",
        "skill_propose",
    ] {
        assert!(!READONLY_ALLOW.iter().any(|a| a.ends_with(t)), "{t}");
    }
}

#[test]
fn lane_base_allow_has_no_bare_write_or_read() {
    for bare in ["Edit", "Write", "Read", "Bash", "WebFetch"] {
        assert!(!LANE_BASE_ALLOW.contains(&bare), "{bare}");
    }
}

#[test]
fn config_settings_deny() {
    assert_eq!(
        config_settings_deny_rules(None),
        vec![
            "Edit(~/.claude/settings.json)",
            "Edit(~/.claude/settings.local.json)"
        ]
    );
    assert_eq!(
        config_settings_deny_rules(Some("/Users/x/.cfg//")),
        vec![
            "Edit(//Users/x/.cfg/settings.json)",
            "Edit(//Users/x/.cfg/settings.local.json)"
        ]
    );
}

#[test]
fn safe_tool_allows_keeps_canonical_only() {
    let kept = safe_tool_allows(&[
        "Bash(git status)",
        "Bash(*)",
        "WebFetch(domain:example.com)",
        "",
        "Bash(rm -rf /)",
    ]);
    assert!(kept.contains(&"Bash(git status)".to_string()));
    assert!(!kept.contains(&"Bash(*)".to_string()));
    assert!(!kept.contains(&String::new()));
    for k in &kept {
        assert!(matches!(validate_tool_rule(k), ToolRuleVerdict::Ok { rule, .. } if &rule == k));
    }
}

#[test]
fn lane_hook_rules_roundtrip_shape() {
    let enc = encode_lane_hook_rules(&["Bash(git status)", "bad rule", "WebFetch", "Bash(a\nb)"]);
    assert!(
        enc.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(enc)
        .unwrap();
    // TS `/s` 와 같이 괄호 안 개행은 꼴로 받는다(오퍼레이터가 다시 판정한다).
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        r#"["Bash(git status)","WebFetch","Bash(a\nb)"]"#
    );
    assert_eq!(encode_lane_hook_rules::<&str>(&[]), "W10");
}

#[test]
fn command_hook_settings_matches_ts() {
    assert_eq!(
        command_hook_settings(OP).unwrap(),
        format!(
            r#"{{"disableAllHooks":false,"hooks":{{"PreToolUse":[{{"matcher":"Bash","hooks":[{{"type":"command","command":"\"{OP}\" hook pretool","timeout":15}}]}}]}}}}"#
        )
    );
}

#[test]
fn lane_hook_settings_matches_ts() {
    let enc = encode_lane_hook_rules(&["Bash(git status)"]);
    assert_eq!(
        lane_hook_settings(OP, &["Bash(git status)"]).unwrap(),
        format!(
            r#"{{"disableAllHooks":false,"hooks":{{"PreToolUse":[{{"matcher":"*","hooks":[{{"type":"command","command":"\"{OP}\" hook pretool --lane {enc} || exit 2","timeout":15,"onFailure":"block"}}]}}]}}}}"#
        )
    );
}

#[test]
fn secret_hook_only_with_prefix_shell_rules() {
    let none: Option<String> = None;
    assert_eq!(
        secret_hook_settings(OP, &["Bash(git status)", "WebFetch"], true).unwrap(),
        none
    );
    let allows = ["Bash(git log:*)", "mcp__a", "Bash(git status)"];
    let enc = encode_lane_hook_rules(&["Bash(git log:*)", "Bash(git status)"]);
    for (exact, tail) in [(false, ""), (true, " --exact")] {
        let v: serde_json::Value =
            serde_json::from_str(&secret_hook_settings(OP, &allows, exact).unwrap().unwrap())
                .unwrap();
        let hook = &v["hooks"]["PreToolUse"][0];
        assert_eq!(v["disableAllHooks"], false);
        assert_eq!(hook["matcher"], "Bash|Monitor");
        assert_eq!(hook["hooks"][0]["onFailure"], "block");
        assert_eq!(
            hook["hooks"][0]["command"],
            format!("\"{OP}\" hook pretool --secrets {enc}{tail} || exit 2")
        );
    }
}

#[test]
fn unsafe_operator_path_refused_without_value() {
    for bad in [
        "",
        "/a/$HOME/op",
        "/a/`id`/op",
        "/a\"/op",
        "/a\\op",
        "/a\nop",
        "/a\rop",
        "/a\0op",
    ] {
        assert_eq!(
            command_hook_settings(bad),
            Err(TurnRulesError::UnsafeOperatorPath),
            "{bad:?}"
        );
        assert!(lane_hook_settings::<&str>(bad, &[]).is_err());
        assert!(settings_args(None, bad, Some(1), false).is_err());
        assert!(settings_args(None, bad, None, true).is_err());
    }
    // 공백·한글 경로는 받는다(큰따옴표 안).
    assert!(command_hook_settings("/Users/a b/앱/harkroom-operator").is_ok());
    let e = command_hook_settings("/x/$SECRET").unwrap_err().to_string();
    assert!(!e.contains("SECRET"));
}

#[test]
fn post_tool_since_clamped() {
    let v = post_tool_hook_entry("/op", -5).unwrap();
    assert_eq!(v["hooks"][0]["command"], "\"/op\" hook posttool --since 0");
    let v = post_tool_hook_entry("/op", 42).unwrap();
    assert_eq!(v["hooks"][0]["command"], "\"/op\" hook posttool --since 42");
}

#[test]
fn settings_args_cases() {
    // 아무것도 없으면 빈 배열, 앞 설정만 있으면 그대로.
    assert!(settings_args(None, "/op", None, false).unwrap().is_empty());
    assert_eq!(
        settings_args(Some("{\"a\":1}"), "/op", None, false).unwrap(),
        vec!["--settings", "{\"a\":1}"]
    );

    // 새 글 hook 만.
    let pre = command_hook_settings("/op").unwrap();
    let out = settings_args(Some(&pre), "/op", Some(7), false).unwrap();
    assert_eq!(out[0], "--settings");
    assert_eq!(
        out[1],
        r#"{"disableAllHooks":false,"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"\"/op\" hook pretool","timeout":15}]}],"PostToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"\"/op\" hook posttool --since 7","timeout":15}]}]}}"#
    );

    // 물음 hook 만(앞 설정 없음).
    let out = settings_args(None, "/op", None, true).unwrap();
    assert_eq!(
        out[1],
        r#"{"hooks":{"PermissionRequest":[{"matcher":"*","hooks":[{"type":"command","command":"\"/op\" hook permission","timeout":15}]}],"Notification":[{"matcher":"*","hooks":[{"type":"command","command":"\"/op\" hook notify","timeout":15}]}]}}"#
    );

    // 둘 다 — 순서 PreToolUse·PostToolUse·PermissionRequest·Notification, 다른 키 자리 유지.
    let out = settings_args(
        Some(r#"{"x":1,"hooks":{"PreToolUse":[]},"y":2}"#),
        "/op",
        Some(0),
        true,
    )
    .unwrap();
    let v: Value = serde_json::from_str(&out[1]).unwrap();
    let top: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    assert_eq!(top, vec!["x", "hooks", "y"]);
    let hooks: Vec<_> = v["hooks"].as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        hooks,
        vec![
            "PreToolUse",
            "PostToolUse",
            "PermissionRequest",
            "Notification"
        ]
    );
}

#[test]
fn bad_pre_settings_refused() {
    assert_eq!(
        settings_args(Some("[1]"), "/op", Some(1), false),
        Err(TurnRulesError::BadPreSettings)
    );
    assert_eq!(
        settings_args(Some("nope"), "/op", None, true),
        Err(TurnRulesError::BadPreSettings)
    );
}

#[test]
fn the_look_hook_is_added_after_the_hooks_already_there() {
    let pre = command_hook_settings("/op").unwrap();
    for (pre, n) in [(None, 0), (Some(pre.as_str()), 1)] {
        let v: Value =
            serde_json::from_str(&with_look_hook(pre, "/op", LookHook::Record).unwrap()).unwrap();
        let hooks = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(hooks.len(), n + 1);
        assert_eq!(hooks[n]["matcher"], "Bash|Monitor");
        assert_eq!(hooks[n]["hooks"][0]["command"], "\"/op\" hook look");
        if n == 1 {
            assert_eq!(hooks[0]["hooks"][0]["command"], "\"/op\" hook pretool");
        }
    }
    assert!(with_look_hook(None, "/x/$SECRET", LookHook::Record).is_err());
    let checked = crate::turn_guard::Checked {
        skills: vec!["demo".into()],
        agents: true,
    };
    let closed = close_judged_tools(&mut Vec::new());
    // 막는 hook 은 뜨지 못해도 차단 종료 2 이고, 하네스의 시한이 hook 의 것보다 길다.
    let v: Value = serde_json::from_str(
        &with_look_hook(
            Some(r#"{"disableAllHooks":true}"#),
            "/op",
            LookHook::Guard(&checked, &closed),
        )
        .unwrap(),
    )
    .unwrap();
    let entry = &v["hooks"]["PreToolUse"][0];
    assert_eq!(entry["matcher"], "Bash|Monitor|PowerShell|Skill");
    let hook = &entry["hooks"][0];
    assert_eq!(
        hook["command"],
        "\"/op\" hook look --guard --skills WyJkZW1vIl0 || exit 2"
    );
    assert_eq!(hook["timeout"], 15);
    assert_eq!(hook["onFailure"], "block");
    assert_eq!(v["disableAllHooks"], false);
    assert_eq!(v["disableSkillShellExecution"], true);
    let change = &v["hooks"]["ConfigChange"][0];
    assert_eq!(change["matcher"], "");
    assert_eq!(change["hooks"][0]["command"], "exit 2");
    let none = crate::turn_guard::Checked::default();
    let v: Value = serde_json::from_str(
        &with_look_hook(None, "/op", LookHook::Guard(&none, &closed)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        v["hooks"]["PreToolUse"][0]["matcher"],
        "Bash|Monitor|PowerShell|Skill|Agent|Task"
    );
    // 적기만 하는 hook 은 설정을 건드리지 않는다.
    let v: Value =
        serde_json::from_str(&with_look_hook(None, "/op", LookHook::Record).unwrap()).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 1);
    assert_eq!(v["hooks"].as_object().unwrap().len(), 1);
}

#[test]
fn plan_plugin_off_keeps_existing_settings() {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // 이미 있는 설정: 다른 키·hook·다른 플러그인 칸은 그대로, `--settings` 는 하나.
    let before = r#"{"x":1,"hooks":{"PreToolUse":[{"matcher":"Bash"}]},"enabledPlugins":{"other@m":true,"cc-plugin-plan@builtin":true},"y":2}"#;
    let out = turn_off_plan_plugin(v(&["--allowedTools", "A", "--settings", before])).unwrap();
    assert_eq!(out[..3], v(&["--allowedTools", "A", "--settings"])[..]);
    assert_eq!(out.len(), 4);
    let mut want: Value = serde_json::from_str(before).unwrap();
    want["enabledPlugins"][PLAN_PLUGIN_ID] = json!(false);
    assert_eq!(serde_json::from_str::<Value>(&out[3]).unwrap(), want);

    // 없으면 새로 하나.
    let only = r#"{"enabledPlugins":{"cc-plugin-plan@builtin":false}}"#;
    assert_eq!(
        turn_off_plan_plugin(Vec::new()).unwrap(),
        v(&["--settings", only])
    );
    assert!(turn_off_plan_plugin(v(&["--settings", "[1]"])).is_err());
}
