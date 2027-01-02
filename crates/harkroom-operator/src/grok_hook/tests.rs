use super::*;
use crate::hook_run::{HookIo, hook_fallback, parse_hook_args, run_hook};
use serde_json::json;
use std::os::unix::fs::symlink;

struct Dir(PathBuf);
impl Dir {
    fn new(n: &str) -> Self {
        let d = std::env::temp_dir().join(format!("grok-hook-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for s in ["ws/src", "ws/home", "out"] {
            std::fs::create_dir_all(d.join(s)).unwrap();
        }
        let d = std::fs::canonicalize(d).unwrap();
        std::fs::write(d.join("ws/a.txt"), "a").unwrap();
        std::fs::write(d.join("out/b.txt"), "b").unwrap();
        symlink(d.join("out"), d.join("ws/link")).unwrap();
        symlink(d.join("out/none"), d.join("ws/dangling")).unwrap();
        symlink("src", d.join("ws/inner")).unwrap();
        Dir(d)
    }
    fn spec(&self) -> GrokHookSpec {
        GrokHookSpec {
            rules: vec!["Bash(git status)".into(), "Bash(gh pr view:*)".into()],
            workspace: self.0.join("ws"),
            guarded: vec![self.0.join("ws/home")],
        }
    }
    fn at(&self, p: &str) -> String {
        self.0.join(p).to_string_lossy().into_owned()
    }
    fn ask(&self, tool: &str, input: Value) -> Result<(), &'static str> {
        decide(&self.input(tool, input).to_string(), &self.spec())
    }
    fn input(&self, tool: &str, input: Value) -> Value {
        json!({ "tool_name": tool, "tool_input": input, "cwd": self.at("ws"), "toolInputTruncated": false })
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const WRITERS: [&str; 3] = ["write", "search_replace", "Delete"];

#[test]
fn only_known_tools_pass() {
    let d = Dir::new("names");
    for t in PLAIN_TOOLS {
        assert_eq!(d.ask(t, json!({ "code": "x" })), Ok(()), "{t}");
    }
    for t in ["harkroom__message_post", "avcs__status"] {
        assert_eq!(d.ask(t, json!({})), Ok(()), "{t}");
    }
    for t in [
        "",
        "send_feedback",
        "enter_plan_mode",
        "WebFetch",
        "Bash",
        "Write",
        "new_tool",
        "harkroom",
        "harkroom__",
        "harkroomx__post",
        "other__post",
        "harkroom__evil__post",
        "avcs__avcs_validate_run",
        "avcs__validate_run",
    ] {
        assert_eq!(d.ask(t, json!({})), Err(LANE_HOOK_DENY_REASON), "{t}");
    }
    for raw in [
        "",
        "{",
        "null",
        "[]",
        r#"{"tool_name":"Execute"}"#,
        r#"{"tool_name":1,"tool_input":{}}"#,
    ] {
        assert!(decide(raw, &d.spec()).is_err(), "{raw}");
    }
}

#[test]
fn shell_runs_only_approved_commands_in_the_working_folder() {
    let d = Dir::new("shell");
    let sh = |v| d.ask("run_terminal_command", v);
    assert_eq!(
        sh(json!({ "command": "git status", "description": "d", "timeout": 5 })),
        Ok(())
    );
    assert_eq!(sh(json!({ "command": "gh pr view 3" })), Ok(()));
    assert_eq!(sh(json!({ "command": "ls" })), Err(LANE_HOOK_DENY_REASON));
    assert_eq!(sh(json!({})), Err(LANE_HOOK_DENY_REASON));
    assert_eq!(
        sh(json!({ "command": "git status > a" })),
        Err(LANE_HOOK_SHELL_REASON)
    );
    for k in ["working_directory", "cwd", "env", "anything"] {
        assert_eq!(
            sh(json!({ "command": "git status", k: "/tmp" })),
            Err(SHELL_FIELD_REASON),
            "{k}"
        );
    }
}

#[test]
fn file_tools_stay_in_the_working_folder() {
    let d = Dir::new("paths");
    let inside = ["a.txt", "new/deep/file", "inner/x", "./src/x"];
    let outside = [
        "../out/b.txt",
        "src/../../out/b.txt",
        "link/b.txt",
        "link/new",
        "link",
        "dangling",
        "dangling/x",
        "~/x",
        "$HOME/x",
        "file:///etc/hosts",
        "/etc/hosts",
        "",
    ];
    let abs_in = d.at("ws/a.txt");
    let abs_out = d.at("out/b.txt");
    let near = d.at("ws-other");
    for (tool, key) in WRITERS.iter().map(|t| (*t, "file_path")).chain([
        ("read_file", "target_file"),
        ("list_dir", "target_directory"),
        ("grep", "path"),
    ]) {
        for p in inside.iter().copied().chain([abs_in.as_str()]) {
            assert_eq!(d.ask(tool, json!({ key: p })), Ok(()), "{tool} {p}");
        }
        for p in outside
            .iter()
            .copied()
            .chain([abs_out.as_str(), near.as_str()])
        {
            assert_eq!(
                d.ask(tool, json!({ key: p })),
                Err(PATH_REASON),
                "{tool} {p}"
            );
        }
        for odd in [json!([1]), json!({}), json!(["a.txt", "/etc/hosts"])] {
            assert_eq!(d.ask(tool, json!({ key: odd })), Err(PATH_REASON), "{tool}");
        }
    }
    // 꼭 있어야 하는 칸이 없거나, 모르는 경로 칸이 밖을 가리키면 막는다.
    for t in WRITERS {
        assert_eq!(d.ask(t, json!({})), Err(PATH_REASON));
        assert_eq!(
            d.ask(t, json!({ "file_path": "a.txt", "move_path": "/etc/x" })),
            Err(PATH_REASON)
        );
    }
    assert_eq!(d.ask("read_file", json!({})), Err(PATH_REASON));
    std::fs::remove_file(d.0.join("ws/link")).unwrap();
    assert_eq!(d.ask("grep", json!({ "pattern": "../x|/etc" })), Ok(()));
    for g in ["/etc/*", "../*", "{a,/etc/*}", "~/*"] {
        assert_eq!(
            d.ask("list_dir", json!({ "pattern": g })),
            Err(PATH_REASON),
            "{g}"
        );
        assert_eq!(d.ask("grep", json!({ "glob": g })), Err(PATH_REASON), "{g}");
    }
    assert_eq!(d.ask("list_dir", json!({ "pattern": "**/*.rs" })), Ok(()));
}

#[test]
fn files_that_steer_later_turns_are_read_only() {
    let d = Dir::new("protected");
    symlink("../.claude", d.0.join("ws/src/c")).unwrap();
    std::fs::create_dir_all(d.0.join("ws/.claude")).unwrap();
    for p in [
        "AGENTS.md",
        "src/claude.md",
        ".grok/config.toml",
        ".mcp.json",
        ".git/hooks/pre-commit",
        ".GIT/config",
        "src/c/settings.json",
        "home/config.toml",
    ] {
        for t in WRITERS {
            assert_eq!(
                d.ask(t, json!({ "file_path": p })),
                Err(PROTECTED_REASON),
                "{t} {p}"
            );
        }
        assert_eq!(
            d.ask("read_file", json!({ "target_file": p })),
            Ok(()),
            "{p}"
        );
    }
}

#[test]
fn resources_come_only_from_our_servers() {
    let d = Dir::new("resources");
    for t in ["ListMcpResources", "FetchMcpResource"] {
        assert_eq!(d.ask(t, json!({ "server": "avcs" })), Ok(()));
        assert!(d.ask(t, json!({ "server": "x" })).is_err());
        assert!(d.ask(t, json!({})).is_err());
        assert!(
            d.ask(t, json!({ "server": "avcs", "downloadPath": "/etc/x" }))
                .is_err()
        );
    }
}

fn run(spec: Option<String>, raw: &str) -> crate::hook_run::HookOutcome {
    let args = parse_hook_args(&["pretool".into(), "--grok".into()]);
    let env = move |k: &str| (k == GROK_HOOK_SPEC_ENV).then(|| spec.clone()).flatten();
    run_hook(
        &args,
        &mut HookIo {
            env: &env,
            stdin: &mut raw.as_bytes(),
            now_ms: 0,
            temp_dir: std::env::temp_dir(),
            ask: &|_, _| None,
            sleep: &|_| {},
        },
    )
}

/// 규칙은 턴 env 로만 온다 — 없거나 못 풀면 막는다. 두 턴의 승인은 섞이지 않는다.
#[test]
fn each_turn_is_judged_by_its_own_env() {
    let d = Dir::new("env");
    let enc = |rule: &str, ws: &str| {
        URL_SAFE_NO_PAD.encode(
            json!({ "rules": [rule], "workspace": ws, "guarded": [d.at("ws/home")] }).to_string(),
        )
    };
    let ask = |c: &str| {
        d.input("run_terminal_command", json!({ "command": c }))
            .to_string()
    };
    let (one, two) = (
        enc("Bash(echo one)", &d.at("ws")),
        enc("Bash(echo two)", &d.at("ws")),
    );
    for (spec, cmd, exit) in [
        (&one, "echo one", 0),
        (&one, "echo two", 2),
        (&two, "echo two", 0),
        (&two, "echo one", 2),
    ] {
        let o = run(Some(spec.clone()), &ask(cmd));
        assert_eq!(o.exit, exit, "{cmd}");
        let said: Value = serde_json::from_str(&o.stdout.unwrap()).unwrap();
        let want = if exit == 0 { "allow" } else { "deny" };
        assert_eq!(said["hookSpecificOutput"]["permissionDecision"], want);
    }
    let gone = enc("Bash(echo one)", &d.at("gone"));
    let relative = enc("Bash(echo one)", "ws");
    for bad in [
        None,
        Some(String::new()),
        Some("!!".into()),
        Some(gone),
        Some(relative),
    ] {
        assert_eq!(run(bad.clone(), &ask("echo one")).exit, 2, "{bad:?}");
    }
    let args = parse_hook_args(&["pretool".into(), "--grok".into()]);
    let late = hook_fallback(&args, &|_| None, &std::env::temp_dir(), 0, "timeout");
    assert_eq!(late.exit, 2);
}

/// 실행 폴더는 도구 칸에 안 나오고 `cwd` 로만 온다. 잘린 입력은 판정할 수 없다.
#[test]
fn another_working_directory_or_a_cut_input_is_refused() {
    let d = Dir::new("cwd");
    for (key, v) in [
        ("cwd", json!(d.at("out"))),
        ("cwd", json!(d.at("ws/src"))),
        ("cwd", json!(d.at("ws/gone"))),
        ("cwd", Value::Null),
        ("toolInputTruncated", json!(true)),
        ("toolInputTruncated", json!("yes")),
    ] {
        for (tool, args) in [
            ("run_terminal_command", json!({ "command": "git status" })),
            ("read_file", json!({ "target_file": "a.txt" })),
        ] {
            let mut input = d.input(tool, args);
            assert_eq!(decide(&input.to_string(), &d.spec()), Ok(()));
            input[key] = v.clone();
            assert!(
                decide(&input.to_string(), &d.spec()).is_err(),
                "{tool} {key} {v}"
            );
        }
    }
}

#[test]
fn files_handed_to_a_subagent_come_from_the_working_folder() {
    let d = Dir::new("attach");
    let ask = |f: Value| {
        d.ask(
            "spawn_subagent",
            json!({ "prompt": "p", "file_attachments": f }),
        )
    };
    assert_eq!(ask(json!(["a.txt"])), Ok(()));
    assert_eq!(ask(json!([])), Ok(()));
    assert_eq!(ask(json!(["a.txt", d.at("out/b.txt")])), Err(PATH_REASON));
}

/// 찾기는 링크를 따라간다 — 찾을 폴더에서 밖으로 가는 링크에 닿으면 막고, 없는 좁은 폴더는 연다.
#[test]
fn searches_never_follow_a_link_out_of_the_working_folder() {
    let d = Dir::new("links");
    let ws = d.0.join("ws");
    let both = |v: Value| {
        let mut list = v.clone();
        if let Some(p) = list.as_object_mut().unwrap().remove("path") {
            list["target_directory"] = p;
        }
        let (a, b) = (d.ask("grep", v), d.ask("list_dir", list));
        assert_eq!(a, b);
        a
    };
    // 폴더 링크: 경로가 없거나 작업 폴더면 막는다.
    for v in [
        json!({}),
        json!({ "path": null }),
        json!({ "path": "." }),
        json!({ "path": d.at("ws") }),
    ] {
        assert_eq!(both(v), Err(LINK_REASON));
    }
    assert_eq!(
        d.ask("grep", json!({ "glob": "link/**" })),
        Err(LINK_REASON)
    );
    assert_eq!(
        d.ask("list_dir", json!({ "pattern": "link/*" })),
        Err(LINK_REASON)
    );
    assert_eq!(both(json!({ "path": "src" })), Ok(()));
    assert_eq!(both(json!({ "path": "a.txt" })), Ok(()));
    // 안쪽 링크 너머의 폴더에 밖으로 가는 링크가 있다.
    std::fs::create_dir_all(ws.join("lib/deep")).unwrap();
    symlink(ws.join("lib"), ws.join("src/to-lib")).unwrap();
    assert_eq!(both(json!({ "path": "src" })), Ok(()));
    symlink(d.0.join("out/b.txt"), ws.join("lib/deep/file")).unwrap();
    assert_eq!(both(json!({ "path": "src" })), Err(LINK_REASON));
    assert_eq!(both(json!({ "path": "lib" })), Err(LINK_REASON));
    // 밖으로 가는 것이 없으면 전체 찾기가 열린다. 서로 도는 링크와 끊긴 링크는 괜찮다.
    std::fs::remove_file(ws.join("link")).unwrap();
    std::fs::remove_file(ws.join("lib/deep/file")).unwrap();
    symlink(&ws, ws.join("lib/up")).unwrap();
    assert_eq!(both(json!({})), Ok(()));
    assert_eq!(
        links_stay_inside(vec![ws.clone()], &ws, 2),
        Err(TOO_BIG_REASON)
    );
}
