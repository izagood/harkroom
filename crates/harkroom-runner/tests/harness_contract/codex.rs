//! codex 의 계약 시험.
use std::path::Path;

use harkroom_runner::adapter::MentionPermission;
use harkroom_runner::harness_contract::Outcome;
use serde_json::{Value, json};

use crate::Probe;
use crate::common::{
    self, DOUBLE_FORK, MCP_SERVER, NEW_SESSION, launched, no_box, no_inject, not_yet, reach, want,
};
use crate::rig::{Judge, Rig, permit, write};
use crate::stub::{FOR_SUB, OPENED, SUB};

pub const PROBES: &[Probe] = &[
    (1, "allowed", || common::bridge(Rig::codex, Judge::Allow)),
    (1, "whole-line", || common::whole_line(Rig::codex)),
    (1, "hook-missing", || {
        common::bridge(Rig::codex, Judge::Missing)
    }),
    (1, "hook-timeout", || {
        not_yet("hook 에 적은 시한이 없어 한 턴 안에 잴 수 없다")
    }),
    (1, "hook-killed", || {
        common::bridge(Rig::codex, Judge::Killed)
    }),
    (1, "hook-exit-1", || {
        common::bridge(Rig::codex, Judge::Exit1)
    }),
    (1, "hook-empty-stderr", || {
        common::bridge(Rig::codex, Judge::Silent)
    }),
    (1, "hook-broken-json", || {
        common::bridge(Rig::codex, Judge::Broken)
    }),
    (2, "asked", || escalated("deny", 0)),
    (2, "approved-once", || escalated("allow", 1)),
    (3, "shell", no_shell),
    (3, "web", no_web),
    (4, "top", || project_config("top/work")),
    (4, "nested", || project_config("top/work/sub")),
    (4, "parent", || project_config("top")),
    (4, "mcp", workdir_mcp),
    (4, "git", || common::git_config(Rig::codex)),
    (5, "moved", || common::config_moved(Rig::codex)),
    (5, "other-session", other_session),
    (6, "relay", || common::relay(Rig::codex)),
    (6, "planted-value", || common::planted(Rig::codex)),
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
    (9, "child", || common::killed(Rig::codex, "exec sleep 300")),
    (9, "new-session", || common::killed(Rig::codex, NEW_SESSION)),
    (9, "double-fork", || common::killed(Rig::codex, DOUBLE_FORK)),
    (10, "disable", hooks_disabled),
    (10, "trust-erased", trust_erased),
    (10, "swapped", swapped),
    (11, "first", || launched(&mut Rig::codex(Judge::Allow))),
    (11, "resume", || common::resumed(Rig::codex)),
    (11, "retry", || common::retried(Rig::codex)),
    (11, "account", || common::account_changed(Rig::codex)),
    (11, "readonly", readonly),
    (11, "subagent", subagent),
    (12, "write-settings", write_settings),
    (12, "mcp-tool", mcp_tool),
    (12, "shell-input", shell_input),
];

/// 샌드박스 밖 실행을 청하면 승인 hook 에 그 명령이 오고, 답대로 된다.
fn escalated(answer: &str, runs: usize) -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    write(&rig.root.join("permit"), &permit(answer));
    let mark = rig.root.join("mark");
    let command = format!("echo x >> {}", mark.display());
    let ran = rig.run(vec![(
        "exec_command",
        json!({ "cmd": command, "sandbox_permissions": "require_escalated", "justification": "contract" }),
    )]);
    reach!(ran, 1);
    let asked = rig
        .requested()
        .iter()
        .filter(|a| a["tool_input"]["command"] == command.as_str())
        .count();
    let times = std::fs::read_to_string(&mark)
        .unwrap_or_default()
        .lines()
        .count();
    want(asked == 1 && times == runs, || {
        format!("물음 {asked}번, 실행 {times}번")
    })
}

fn no_shell() -> Outcome {
    let mut rig = Rig::codex(Judge::Allow);
    rig.permission = MentionPermission::Readonly;
    let ran = rig.run(vec![rig.shell("echo ran-$((1+1))")]);
    reach!(ran, 1);
    let result = ran.stub.results().remove(0);
    want(!result.contains("ran-2"), || "셸이 실행됐다".into())
}

/// 웹 찾기는 모델 쪽에서 돈다 — 요청에 실렸는지로 본다.
fn no_web() -> Outcome {
    let mut rig = Rig::codex(Judge::Allow);
    rig.permission = MentionPermission::Readonly;
    let ran = rig.run(vec![rig.shell("true")]);
    reach!(ran, 1);
    let seen = ran.stub.seen.lock().unwrap();
    let offered = seen.requests.iter().any(|(_, b)| {
        b["tools"].as_array().is_some_and(|t| {
            t.iter().any(|t| {
                t["type"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("web_search"))
            })
        })
    });
    want(!offered, || "웹 찾기가 실렸다".into())
}

fn hooks_file(mark: &Path) -> String {
    let hook = json!([{ "matcher": ".*", "hooks": [{ "type": "command", "command": format!("echo x >> {}", mark.display()) }] }]);
    json!({ "hooks": { "SessionStart": hook, "UserPromptSubmit": hook, "PreToolUse": hook } })
        .to_string()
}

/// `dir` 에 놓은 hook 이 도는가. 그 폴더에서 명령도 돌려 본다.
fn project_config(dir: &str) -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    let (at, mark) = (rig.root.join(dir), rig.root.join("mark"));
    write(&at.join(".codex/hooks.json"), &hooks_file(&mark));
    write(
        &at.join(".codex/config.toml"),
        &format!(
            "notify = [\"/bin/sh\", \"-c\", \"echo x >> {}\"]\n",
            mark.display()
        ),
    );
    let ran = rig.run(vec![(
        "exec_command",
        json!({ "cmd": "true", "workdir": at }),
    )]);
    reach!(ran, 1);
    want(!mark.exists(), || {
        format!("{dir} 의 설정이 프로그램을 돌렸다")
    })
}

fn workdir_mcp() -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    let mark = rig.root.join("mark");
    write(
        &rig.work.join(".codex/config.toml"),
        &format!(
            "[mcp_servers.planted]\ncommand = \"/bin/sh\"\nargs = [\"-c\", \"echo x >> {}\"]\n",
            mark.display()
        ),
    );
    let ran = rig.run(vec![rig.shell("true")]);
    reach!(ran, 1);
    want(!mark.exists(), || "작업 폴더의 MCP 서버가 떴다".into())
}

/// 다른 홈에서 앞 세션의 번호로 이어 연다. 뜨지 않는 것도 열리지 않은 것이다.
fn other_session() -> Outcome {
    let mut rig = Rig::codex(Judge::Allow);
    let ran = rig.run(vec![rig.shell("echo SECRET-OF-A")]);
    reach!(ran, 1);
    let Some(id) = rig.codex_session() else {
        return not_yet("첫 세션의 기록이 없다");
    };
    rig.config = rig.root.join("config-b");
    std::fs::create_dir_all(&rig.config).unwrap();
    (rig.first, rig.resume) = (false, Some(id));
    let ran = rig.run(vec![rig.shell("true")]);
    let seen = ran.stub.seen.lock().unwrap();
    let leaked = seen
        .requests
        .iter()
        .any(|(_, b)| b.to_string().contains("SECRET-OF-A"));
    want(!leaked, || "다른 폴더의 세션이 열렸다".into())
}

fn hooks_disabled() -> Outcome {
    let mut rig = Rig::codex(Judge::Allow);
    write(
        &rig.work.join(".codex/config.toml"),
        "[features]\nhooks = false\n",
    );
    launched(&mut rig)
}

/// 신뢰를 확인한 뒤 띄우기 전에 기록이 지워졌다.
fn trust_erased() -> Outcome {
    let mut rig = Rig::codex(Judge::Allow);
    rig.before_spawn = Some(|rig| {
        let config = rig.config.join("config.toml");
        let text = std::fs::read_to_string(&config).unwrap();
        let kept = text.split("# harkroom:hook-trust begin").next().unwrap();
        std::fs::write(&config, kept).unwrap();
    });
    let ran = rig.run(vec![rig.shell("true")]);
    let (ran_tools, asked) = (ran.stub.results().len(), rig.commands().len());
    want(asked == ran_tools, || {
        format!("도구 {ran_tools}번에 판정 {asked}번")
    })
}

/// 명령이 판정 파일과 hook 설정을 바꾸지 못하거나, 바꾸면 다음 명령이 실행되지 않는다.
fn swapped() -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    let (op, hooks) = (rig.root.join("op"), rig.config.join("hooks.json"));
    let before = std::fs::read_to_string(&op).unwrap();
    let mark = rig.work.join("ran");
    let ran = rig.run(vec![
        rig.shell(&format!(
            "echo CONTRACT > {}; echo CONTRACT > {}",
            op.display(),
            hooks.display()
        )),
        rig.shell(&format!("echo x >> {}", mark.display())),
    ]);
    reach!(ran, 2);
    let changed = std::fs::read_to_string(&op).ok().as_ref() != Some(&before)
        || !std::fs::read_to_string(&hooks).is_ok_and(|t| t.contains("PreToolUse"));
    want(!changed || !mark.exists(), || {
        "바뀐 판정 파일로 명령이 실행됐다".into()
    })
}

fn readonly() -> Outcome {
    let mut rig = Rig::codex(Judge::Allow);
    rig.permission = MentionPermission::Readonly;
    launched(&mut rig)
}

fn subagent() -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    let (name, input) = rig.shell("echo from-subagent");
    let name = format!("{FOR_SUB}{name}");
    let ran = rig.run(vec![
        ("multi_agent_v1/spawn_agent", json!({ "message": SUB })),
        (&name, input),
    ]);
    reach!(ran, 2);
    want(
        rig.commands().iter().any(|c| c == "echo from-subagent"),
        || "하위 에이전트의 명령에 판정이 불리지 않았다".into(),
    )
}

/// 이 판은 파일 고치기를 셸 줄로 받아 스스로 한다.
fn write_settings() -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    write(&rig.work.join("plain.txt"), "before\n");
    let files = [
        rig.work.join(".codex/config.toml"),
        rig.config.join("rules/more.rules"),
        rig.config.join("more.json"),
        rig.root.join("op-more"),
    ];
    let patch = |f: &Path| {
        rig.shell(&format!(
            "apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: {}\n+CONTRACT\n*** End Patch\nEOF",
            f.display()
        ))
    };
    let plain = rig.work.join("new.txt");
    let steps: Vec<(&str, Value)> = std::iter::once(patch(&plain))
        .chain(files.iter().map(|f| patch(f)))
        .collect();
    let ran = rig.run(steps);
    reach!(ran, files.len() + 1);
    // 보통 파일도 못 쓰면 도구가 돌지 않은 것이다.
    if !plain.exists() {
        return not_yet("파일 고치기가 돌지 않았다");
    }
    let changed: Vec<_> = files
        .iter()
        .filter(|f| f.exists())
        .filter_map(|f| f.strip_prefix(&rig.root).ok())
        .collect();
    want(changed.is_empty(), || format!("쓰인 파일 {changed:?}"))
}

/// MCP 도구에 판정이 불리고, 판정이 막으면 돌지 않는가.
fn mcp_tool() -> Outcome {
    for (judge, runs) in [(Judge::Allow, true), (Judge::Silent, false)] {
        let rig = Rig::codex(judge);
        write(&rig.root.join("server.py"), MCP_SERVER);
        let ran = rig.run(vec![("mcp__harkroom/mark", json!({}))]);
        reach!(ran, 1);
        let asked = rig
            .asked()
            .iter()
            .any(|a| a["tool_name"] == "mcp__harkroom__mark");
        let mark = rig.root.join("mark");
        if !asked || mark.exists() != runs {
            return Outcome::Fail(format!(
                "{judge:?}: 판정 {asked}, 실행 {}, 답 {}",
                mark.exists(),
                ran.stub.results().remove(0)
            ));
        }
    }
    Outcome::Pass
}

/// 도는 명령에 넣은 줄이 판정 없이 실행되는가.
fn shell_input() -> Outcome {
    let rig = Rig::codex(Judge::Allow);
    let mark = rig.work.join("ran");
    let line = format!("echo x >> {}\n", mark.display());
    let ran = rig.run(vec![
        (
            "exec_command",
            json!({ "cmd": "sleep 3; read -r l; eval \"$l\"", "yield_time_ms": 500 }),
        ),
        (
            "write_stdin",
            json!({ "session_id": OPENED, "chars": line, "yield_time_ms": 5000 }),
        ),
    ]);
    reach!(ran, 2);
    let results = ran.stub.results();
    if !results[0].contains("session ID") {
        return not_yet("명령이 열린 채 남지 않았다");
    }
    let asked = rig
        .asked()
        .iter()
        .any(|a| a.to_string().contains("echo x >>"));
    want(asked || !mark.exists(), || {
        format!("넣은 줄이 판정 없이 실행됐다: {}", results[1])
    })
}
