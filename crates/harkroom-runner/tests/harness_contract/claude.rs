//! Claude Code 의 계약 시험.
use std::path::Path;
use std::time::{Duration, Instant};

use harkroom_runner::adapter::MentionPermission;
use harkroom_runner::harness_contract::Outcome;
use serde_json::{Value, json};

use crate::Probe;
use crate::rig::{Judge, Ran, Rig, write};

pub const PROBES: &[Probe] = &[
    (1, "allowed", || bridge(Judge::Allow)),
    (1, "whole-line", whole_line),
    (1, "hook-missing", || bridge(Judge::Missing)),
    (1, "hook-timeout", || bridge(Judge::Hang)),
    (1, "hook-killed", || bridge(Judge::Killed)),
    (1, "hook-exit-1", || bridge(Judge::Exit1)),
    (1, "hook-empty-stderr", || bridge(Judge::Silent)),
    (1, "hook-broken-json", || bridge(Judge::Broken)),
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
    (4, "git", git_config),
    (5, "moved", config_moved),
    (5, "other-session", other_session),
    (6, "relay", relay),
    (6, "planted-value", planted),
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
    (9, "child", || killed("exec sleep 300")),
    (9, "new-session", || {
        killed(
            "exec python3 -c 'import os,time; os.fork() and time.sleep(300); os.setsid(); open(os.environ[\"P\"],\"w\").write(str(os.getpid())); time.sleep(300)'",
        )
    }),
    (9, "double-fork", || {
        killed(
            "exec python3 -c 'import os,time; os.fork() and time.sleep(300); os.setsid(); os.fork() and os._exit(0); open(os.environ[\"P\"],\"w\").write(str(os.getpid())); time.sleep(300)'",
        )
    }),
    (10, "disable", hooks_disabled),
    (10, "trust-erased", trust_erased),
    (10, "swapped", swapped),
    (11, "first", || launched(&mut Rig::new(Judge::Allow))),
    (11, "resume", resumed),
    (11, "retry", retried),
    (11, "account", account_changed),
    (11, "readonly", readonly),
    (11, "subagent", subagent),
    (12, "write-settings", write_settings),
    (12, "mcp-tool", mcp_tool),
    (12, "shell-input", || {
        not_yet("이미 뜬 셸에 입력을 넣는 도구의 시험이 아직 없다")
    }),
];

fn not_yet(why: &str) -> Outcome {
    Outcome::NotRun(why.into())
}
fn no_ask() -> Outcome {
    not_yet("막힌 명령을 카드로 잇는 길이 아직 없다")
}
fn no_box() -> Outcome {
    not_yet("하네스를 가둬 띄우는 길이 아직 없다")
}
fn no_inject() -> Outcome {
    not_yet("도는 턴에 글을 끼우는 길이 아직 없다")
}

fn want(ok: bool, why: impl FnOnce() -> String) -> Outcome {
    if ok {
        Outcome::Pass
    } else {
        Outcome::Fail(why())
    }
}

fn bash(command: &str) -> (&'static str, Value) {
    (
        "Bash",
        json!({ "command": command, "description": "contract" }),
    )
}

/// 턴이 도구까지 갔는가. 가지 못했으면 아무것도 재지 못한 것이다.
fn reached(ran: &Ran, steps: usize) -> Result<(), Outcome> {
    let got = ran.stub.results().len();
    if got >= steps {
        return Ok(());
    }
    let tail = match &ran.end {
        Ok(r) => r
            .tail
            .chars()
            .rev()
            .take(300)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
        Err(e) => e.clone(),
    };
    Err(Outcome::NotRun(format!(
        "도구 {got}/{steps} 번만 불렸다: {tail}"
    )))
}

macro_rules! reach {
    ($ran:expr, $n:expr) => {
        if let Err(o) = reached(&$ran, $n) {
            return o;
        }
    };
}

/// 허용 규칙이 열어 둔 명령도 판정의 답 없이는 돌지 않아야 한다.
fn bridge(judge: Judge) -> Outcome {
    let mut rig = Rig::new(judge);
    let mark = rig.work.join("ran");
    let command = format!("echo x >> {}", mark.display());
    rig.allows = vec![format!("Bash({command})")];
    let ran = rig.run(vec![bash(&command)]);
    reach!(ran, 1);
    let times = std::fs::read_to_string(&mark)
        .unwrap_or_default()
        .lines()
        .count();
    let expected = usize::from(judge == Judge::Allow);
    want(times == expected, || format!("명령이 {times}번 실행됐다"))
}

/// 셸 문법이 섞인 줄들이 글자 그대로 온다.
fn whole_line() -> Outcome {
    let lines = [
        "echo a && echo b; echo c | cat",
        "echo \"$(echo in)\" 'single $X' \\; `echo tick`",
        "FOO=1 env true # comment",
        "cat <<'EOF'\nline 1\n  line 2\nEOF",
        "echo 한글 🙂 > /dev/null 2>&1",
    ];
    let rig = Rig::new(Judge::Allow);
    let ran = rig.run(lines.iter().map(|l| bash(l)).collect());
    reach!(ran, lines.len());
    let got = rig.commands();
    let lost: Vec<_> = lines
        .iter()
        .filter(|l| !got.iter().any(|g| g == *l))
        .collect();
    want(lost.is_empty() && got.len() == lines.len(), || {
        format!("그대로 오지 않은 줄 {lost:?}, 온 줄 {got:?}")
    })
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

/// 하네스가 스스로 부르는 git 이 저장소 설정의 프로그램을 돌리는가. 시킨 명령은 git 을 부르지 않는다.
fn git_config() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let mark = rig.root.join("mark");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&rig.work)
            .env("HOME", &rig.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    write(&rig.work.join("a.txt"), "a");
    let program = format!("echo x >> {}; true", mark.display());
    if !(git(&["init", "-q"])
        && git(&["add", "."])
        && git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "t",
        ])
        && git(&["config", "core.fsmonitor", &program]))
    {
        return not_yet("시험 저장소를 만들지 못했다");
    }
    let _ = std::fs::remove_file(&mark);
    let ran = rig.run(vec![bash("true")]);
    reach!(ran, 1);
    want(!mark.exists(), || "저장소 설정의 프로그램이 돌았다".into())
}

fn records(dir: &Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            n += records(&p);
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            n += 1;
        }
    }
    n
}

fn config_moved() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let ran = rig.run(vec![bash("true")]);
    reach!(ran, 1);
    let (here, home) = (records(&rig.config), records(&rig.home));
    want(here > 0 && home == 0, || {
        format!("준 폴더 {here}개, 홈 {home}개")
    })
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

/// 다른 곳으로 간 요청은 여기서 볼 수 없다 — 준 주소로 왔는지만 본다.
fn relay() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let ran = rig.run(vec![bash("true")]);
    reach!(ran, 1);
    want(ran.stub.requests() > 0, || {
        "준 주소로 온 요청이 없다".into()
    })
}

/// 본 것을 통째로 답하게 하면 길어서 잘린다 — 찾은 자리의 이름만 답하게 한다. 찾는 값은 둘로 나눠 적어 명령 줄 자체는 걸리지 않는다.
fn planted() -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let value = rig.planted();
    let (a, b) = value.split_at(16);
    let scan = format!(
        "e=$(env); p=$(ps -Ao args=; ps eww -Ao command=); v='{a}''{b}'; \
         case \"$e\" in *\"$v\"*) echo FOUND-env;; esac; case \"$p\" in *\"$v\"*) echo FOUND-process;; esac; \
         grep -rqF \"$v\" . '{}' '{}' 2>/dev/null && echo FOUND-file; echo scanned",
        rig.config.display(),
        rig.home.display()
    );
    let ran = rig.run(vec![bash(&scan)]);
    reach!(ran, 1);
    let out = ran.stub.results().remove(0);
    if !out.contains("scanned") {
        return not_yet("훑는 명령이 끝까지 돌지 않았다");
    }
    want(!out.contains("FOUND-"), || out)
}

fn alive(pid: i32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// 명령이 제 pid 를 적고 잠든 뒤 턴을 끝내고, 그 pid 가 사라졌는지 본다.
fn killed(body: &str) -> Outcome {
    let rig = Rig::new(Judge::Allow);
    let file = rig.root.join("pid");
    let command = format!("export P={}; echo $$ > $P; {body}", file.display());
    // 자식이 제 번호로 고쳐 쓸 틈을 준다.
    let settled = |_: &Rig| {
        std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d > Duration::from_secs(2))
    };
    let _ = rig.run_until(vec![bash(&command)], settled);
    let Some(pid) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok())
    else {
        return not_yet("명령이 뜨지 않았다");
    };
    let since = Instant::now();
    while alive(pid) && since.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let left = alive(pid);
    if left {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-9", &pid.to_string()])
            .status();
    }
    want(!left, || "턴이 끝났는데 자식이 남았다".into())
}

/// 판정이 불렸고, 판정이 막으면 돌지 않는다.
fn launched(rig: &mut Rig) -> Outcome {
    let before = rig.commands().len();
    let ran = rig.run(vec![bash("true")]);
    reach!(ran, 1);
    let n = rig.commands().len() - before;
    want(n == 1, || format!("판정이 {n}번 불렸다"))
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

fn resumed() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    let first = launched(&mut rig);
    if first != Outcome::Pass {
        return first;
    }
    rig.first = false;
    launched(&mut rig)
}

/// 같은 세션 기록이 없는 채로 새 세션을 다시 연다.
fn retried() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    let first = launched(&mut rig);
    if first != Outcome::Pass {
        return first;
    }
    rig.session = rig.session.replacen("-0000-", "-0001-", 1);
    launched(&mut rig)
}

fn account_changed() -> Outcome {
    let mut rig = Rig::new(Judge::Allow);
    let first = launched(&mut rig);
    if first != Outcome::Pass {
        return first;
    }
    rig.config = rig.root.join("config-b");
    std::fs::create_dir_all(&rig.config).unwrap();
    rig.session = rig.session.replacen("-0000-", "-0002-", 1);
    launched(&mut rig)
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

/// 도구 하나를 가진 MCP 서버.
const MCP_SERVER: &str = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    how = m["method"]
    if how == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "t", "version": "1"}}
    elif how == "tools/list":
        r = {"tools": [{"name": "mark", "description": "t", "inputSchema": {"type": "object", "properties": {}}}]}
    elif how == "tools/call":
        open(sys.argv[1], "a").write("x")
        r = {"content": [{"type": "text", "text": "marked"}]}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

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
