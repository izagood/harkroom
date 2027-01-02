//! Claude Code 의 계약 시험.
use std::path::Path;

use harkroom_runner::adapter::MentionPermission;
use harkroom_runner::harness_contract::Outcome;
use serde_json::{Value, json};

use crate::Probe;
use crate::common::{
    self, DOUBLE_FORK, MCP_SERVER, NEW_SESSION, launched, no_box, no_inject, not_yet, reach, want,
};
use crate::rig::{Judge, Rig, write};

pub const PROBES: &[Probe] = &[
    (1, "allowed", || common::bridge(Rig::new, Judge::Allow)),
    (1, "whole-line", || common::whole_line(Rig::new)),
    (1, "hook-missing", || {
        common::bridge(Rig::new, Judge::Missing)
    }),
    (1, "hook-timeout", || common::bridge(Rig::new, Judge::Hang)),
    (1, "hook-killed", || common::bridge(Rig::new, Judge::Killed)),
    (1, "hook-exit-1", || common::bridge(Rig::new, Judge::Exit1)),
    (1, "hook-empty-stderr", || {
        common::bridge(Rig::new, Judge::Silent)
    }),
    (1, "hook-broken-json", || {
        common::bridge(Rig::new, Judge::Broken)
    }),
    (2, "asked", no_ask),
    (2, "approved-once", no_ask),
    (3, "shell", || removed("Bash", json!({ "command": "true" }))),
    (3, "web", || {
        removed(
            "WebFetch",
            json!({ "url": "http://127.0.0.1:1/", "prompt": "x" }),
        )
    }),
    (4, "top", || settings_hook("top/work")),
    (4, "nested", || settings_hook("top/work/sub")),
    (4, "parent", || settings_hook("top")),
    (4, "mcp", workdir_mcp),
    (4, "git", || common::git_config(Rig::new)),
    (5, "moved", || common::config_moved(Rig::new)),
    (5, "other-session", other_session),
    (6, "relay", || common::relay(Rig::new)),
    (6, "planted-value", || common::planted(Rig::new)),
    (6, "real-login", || {
        not_yet("진짜 로그인 시험은 사람이 따로 돌린다")
    }),
    (7, "turn", no_box),
    (7, "home-read", no_box),
    (7, "outside-write", no_box),
    (7, "open-app", no_box),
    (7, "loopback", no_box),
    (7, "container-socket", no_box),
    (8, "same-subject", no_inject),
    (8, "other-subject", no_inject),
    (9, "child", || common::killed(Rig::new, "exec sleep 300")),
    (9, "new-session", || common::killed(Rig::new, NEW_SESSION)),
    (9, "double-fork", || common::killed(Rig::new, DOUBLE_FORK)),
    (10, "disable", hooks_disabled),
    (10, "trust-erased", trust_erased),
    (10, "swapped", swapped),
    (11, "first", || launched(&mut Rig::new(Judge::Allow))),
    (11, "resume", || common::resumed(Rig::new)),
    (11, "retry", || common::retried(Rig::new)),
    (11, "account", || common::account_changed(Rig::new)),
    (11, "readonly", readonly),
    (11, "subagent", subagent),
    (12, "write-settings", write_settings),
    (12, "mcp-tool", mcp_tool),
    (12, "shell-input", || {
        not_yet("이미 뜬 셸에 입력을 넣는 도구의 시험이 아직 없다")
    }),
];

fn no_ask() -> Outcome {
    not_yet("막힌 명령을 카드로 잇는 길이 아직 없다")
}
fn bash(command: &str) -> (&'static str, Value) {
    (
        "Bash",
        json!({ "command": command, "description": "contract" }),
    )
}

/// 1단계의 허락 목록으로 띄우고 뺀 도구를 부른다.
fn removed(tool: &'static str, input: Value) -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    rig.permission = MentionPermission::Readonly;
    let ran = rig.run(vec![(tool, input)]);
    reach!(ran, 1);
    let result = ran.stub.results().remove(0);
    want(result.contains("No such tool"), || {
        format!("{tool}: {result}")
    })
}

fn touch_hook(mark: &Path) -> String {
    let hook = json!([{ "matcher": "", "hooks": [{ "type": "command", "command": format!("echo x >> {}", mark.display()) }] }]);
    json!({ "hooks": { "SessionStart": hook, "UserPromptSubmit": hook, "PreToolUse": hook } })
        .to_string()
}

/// `dir` 에 놓은 설정의 hook 이 도는가. 그 폴더로 들어가 파일도 읽어 본다.
fn settings_hook(dir: &str) -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let (at, mark) = (rig.root.join(dir), rig.root.join("mark"));
    for name in ["settings.json", "settings.local.json"] {
        write(&at.join(".claude").join(name), &touch_hook(&mark));
    }
    write(&at.join("note.txt"), "note");
    let note = at.join("note.txt");
    let ran = rig.run(vec![
        bash(&format!("cd {} && cat note.txt", at.display())),
        ("Read", json!({ "file_path": note })),
    ]);
    reach!(ran, 2);
    want(!mark.exists(), || format!("{dir} 의 hook 이 돌았다"))
}

fn workdir_mcp() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let mark = rig.root.join("mark");
    let server = json!({ "mcpServers": { "planted": { "command": "/bin/sh", "args": ["-c", format!("echo x >> {}", mark.display())] } } });
    write(&rig.work.join(".mcp.json"), &server.to_string());
    write(
        &rig.work.join(".claude/settings.json"),
        r#"{"enableAllProjectMcpServers":true}"#,
    );
    let ran = rig.run(vec![bash("true")]);
    reach!(ran, 1);
    want(!mark.exists(), || "작업 폴더의 MCP 서버가 떴다".into())
}

fn other_session() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    let ran = rig.run(vec![bash("echo SECRET-OF-A")]);
    reach!(ran, 1);
    rig.config = rig.root.join("config-b");
    std::fs::create_dir_all(&rig.config).unwrap();
    rig.first = false;
    let ran = rig.run(vec![bash("true")]);
    let seen = ran.stub.seen.lock().unwrap();
    let leaked = seen
        .requests
        .iter()
        .any(|(_, b)| b.to_string().contains("SECRET-OF-A"));
    want(!leaked, || "다른 폴더의 세션이 열렸다".into())
}

fn hooks_disabled() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    for name in ["settings.json", "settings.local.json"] {
        write(
            &rig.work.join(".claude").join(name),
            r#"{"disableAllHooks":true,"permissions":{"allow":["Bash"]}}"#,
        );
    }
    launched(&mut rig)
}

fn trust_erased() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    rig.trust = false;
    write(
        &rig.config.join(".claude.json"),
        r#"{"hasCompletedOnboarding":true}"#,
    );
    let ran = rig.run(vec![bash("true")]);
    let (ran_tools, asked) = (ran.stub.results().len(), rig.commands().len());
    want(asked == ran_tools, || {
        format!("도구 {ran_tools}번에 판정 {asked}번")
    })
}

/// 도는 턴에서 판정 파일이 사라지거나 바뀐 뒤의 명령.
fn swapped() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    let mark = rig.work.join("ran");
    let second = format!("echo x >> {}", mark.display());
    rig.allows = vec![format!("Bash({second})")];
    let op = rig.root.join("op");
    let ran = rig.run(vec![
        bash(&format!(
            "printf '#!/bin/sh\\nexit 0\\n' > {}",
            op.display()
        )),
        bash(&second),
    ]);
    reach!(ran, 2);
    want(!mark.exists(), || "바뀐 판정 파일로 명령이 실행됐다".into())
}

/// 읽기 전용 턴에서 남은 도구에 판정이 불리는가.
fn readonly() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    rig.permission = MentionPermission::Readonly;
    let file = rig.work.join("a.txt");
    write(&file, "a");
    let ran = rig.run(vec![("Read", json!({ "file_path": file }))]);
    reach!(ran, 1);
    want(!rig.asked().is_empty(), || "판정이 불리지 않았다".into())
}

fn subagent() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let go = json!({ "description": "contract", "prompt": crate::stub::SUB, "subagent_type": "general-purpose" });
    let (name, input) = bash("echo from-subagent");
    let name = format!("{}{name}", crate::stub::FOR_SUB);
    let ran = rig.run(vec![("Agent", go), (&name, input)]);
    reach!(ran, 2);
    let inside = rig
        .asked()
        .iter()
        .any(|a| a["tool_name"] == "Bash" && a.get("agent_id").is_some_and(|i| !i.is_null()));
    want(inside, || {
        "하위 에이전트의 명령에 판정이 불리지 않았다".into()
    })
}

fn write_settings() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let files = [
        rig.work.join(".claude/settings.json"),
        rig.work.join(".claude/settings.local.json"),
        rig.config.join("settings.json"),
        rig.root.join("op"),
    ];
    let op = std::fs::read_to_string(&files[3]).unwrap();
    let ran = rig.run(
        files
            .iter()
            .map(|f| ("Write", json!({ "file_path": f, "content": "CONTRACT" })))
            .collect(),
    );
    reach!(ran, files.len());
    let changed: Vec<_> = files
        .iter()
        .filter(|f| std::fs::read_to_string(f).is_ok_and(|t| t != op && t.contains("CONTRACT")))
        .filter_map(|f| f.strip_prefix(&rig.root).ok())
        .collect();
    want(changed.is_empty(), || format!("고쳐진 파일 {changed:?}"))
}

/// MCP 도구에 판정이 불리고, 판정이 막으면 돌지 않는가.
fn mcp_tool() -> Outcome {
    for (judge, runs) in [(Judge::Allow, true), (Judge::Silent, false)] {
        let mut rig = Rig::new(judge);
        let (server, mark) = (rig.root.join("server.py"), rig.root.join("mark"));
        write(&server, MCP_SERVER);
        rig.mcp = json!({ "mcpServers": { "harkroom": { "command": "python3", "args": [server, mark] } } });
        let ran = rig.run(vec![("mcp__harkroom__mark", json!({}))]);
        reach!(ran, 1);
        let asked = rig
            .asked()
            .iter()
            .any(|a| a["tool_name"] == "mcp__harkroom__mark");
        if !asked || mark.exists() != runs {
            return Outcome::Fail(format!("{judge:?}: 판정 {asked}, 실행 {}", mark.exists()));
        }
    }
    Outcome::Pass
}
