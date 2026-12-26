//! 「정확한 명령」 승인의 오퍼레이터 쪽 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/turnCommand.ts` 의 `createTurnCommand` 이식(s21b-3b).
//!
//! 1. `permission.request`(kind=command) — 서버로 넘기기 전에 그 명령이 읽는 파일을 **이 프로세스가** 재서(`measure_command_files`)
//!    `command_files`(→ `COMMAND_FILES_HEADER`)에 싣는다. 링크에서 들어온 `command_files` 는 브릿지가 어떤 처리보다 먼저 지운다
//!    (`strip_link_only_fields`). 파일을 못 재면 서버로 넘기지 않고 거절을 돌려준다.
//! 2. `command.check` — PreToolUse hook 이 hook 소켓으로 묻는다. 그 턴의 임대·지금 잰 해시·cwd 로 서버
//!    `POST /agent/command-grants/match` 를 부르고 `{allow}` 만 돌려준다. 임대가 없거나 서버에 닿지 않거나 파일을 못 재면
//!    `allow:false`(닫힌 쪽 실패).
//!
//! hook 소켓은 `command.check` 하나만 한다(`thread.peek` 은 앞 처리기가 먼저 답한다) — 그 밖은 403, 서버로 나가지 않는다.
use crate::tool_rules::{ExactCommandVerdict, measure_command_files, validate_exact_command};
use crate::turn_leases::TurnLease;
use crate::turn_peek::{tool_call, tool_result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Map, Value, json};

pub const COMMAND_CHECK_TOOL: &str = "command.check";
/// codex PermissionRequest hook 이 자기가 세운 카드의 답을 묻는 도구 — 오퍼레이터가 그 턴 임대로 서버 `STATE_PATH` 에 묻는다.
pub const COMMAND_STATE_TOOL: &str = "command.state";
pub const MATCH_PATH: &str = "/agent/command-grants/match";
pub const STATE_PATH: &str = "/agent/command-requests/state";
const HOOK_ONLY_BODY: &str =
    "the hook link only answers command.check, command.state and permission.request(kind=command)";

/// hook 링크가 부를 수 있는 것: `command.check`·`command.state`·`permission.request`(kind=command 만).
fn hook_allowed(name: Option<&str>, args: Option<&Map<String, Value>>) -> bool {
    match name {
        Some(COMMAND_CHECK_TOOL) | Some(COMMAND_STATE_TOOL) => true,
        Some("permission.request") => {
            args.and_then(|a| a.get("kind")).and_then(Value::as_str) == Some("command")
        }
        _ => false,
    }
}

/// `command.state` — 그 턴 임대로 `{leaseId, token, requestId}` 를 서버에 묻고 `{state}` 만 돌려준다. 어느 단계든 실패면 `unknown`.
/// hook 이 준 명령의 파일을 물을 때마다 여기서 다시 재서 `command`·`files` 로 싣는다. 못 재면 두 칸을 빼고 묻는다 — 서버는 두 칸이 없으면
/// 허락된 승인을 쓰지 않는다(`changed`).
fn state(
    args: &Map<String, Value>,
    agent_id: &str,
    lease: Option<&TurnLease>,
    post: MatchPost<'_>,
    log: &dyn Fn(&str),
) -> Value {
    let unknown = json!({"state": "unknown"});
    let Some(req) = args
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty() && r.len() <= 64)
    else {
        return unknown;
    };
    let Some(lease) = lease.filter(|l| l.agent_id == agent_id) else {
        return unknown;
    };
    let mut body = json!({"leaseId": lease.lease_id, "token": lease.token, "requestId": req});
    if let Some(ExactCommandVerdict::Ok { command, files, .. }) = args
        .get("command")
        .and_then(Value::as_str)
        .map(validate_exact_command)
        && let Ok(digests) = measure_command_files(&files, false)
    {
        body["command"] = json!(command);
        body["files"] = digests
            .iter()
            .map(|d| json!({"path": d.path, "sha256": d.sha256}))
            .collect();
    }
    let (status, text) = match post(agent_id, STATE_PATH, body.to_string()) {
        Ok(r) => r,
        Err(e) => {
            log(&format!("command.state: 상태 읽기 실패 — {e}"));
            return unknown;
        }
    };
    if status != 200 {
        return unknown;
    }
    let r: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match r.get("state").and_then(Value::as_str) {
        Some(
            s @ ("pending" | "granted" | "used" | "changed" | "denied" | "expired" | "unknown"),
        ) => {
            json!({"state": s})
        }
        _ => unknown,
    }
}

/// hook 링크의 `permission.request` 인자에 `bindTurn: true` 를 넣는다(hook_allowed 가 kind=command 만 들인다).
fn bind_turn(req: RunnerLinkRequest) -> RunnerLinkRequest {
    match req {
        RunnerLinkRequest::McpRequest {
            id,
            mut payload,
            cause,
            cwd,
            turn_id,
            command_files,
        } => {
            if let Some(a) = payload
                .get_mut("params")
                .and_then(|p| p.get_mut("arguments"))
                .and_then(Value::as_object_mut)
            {
                a.insert("bindTurn".into(), Value::Bool(true));
            }
            RunnerLinkRequest::McpRequest {
                id,
                payload,
                cause,
                cwd,
                turn_id,
                command_files,
            }
        }
        other => other,
    }
}

/// 명령이 실행할 코드가 적힌 파일(`Makefile`·`package.json`)을 이 연결의 작업 폴더에서 잰다. 서버는 표시에만 쓴다 — 못 재면 빈 목록이고
/// 요청은 그대로 간다. 파일 자리를 바꾸는 옵션이 있으면 어느 파일인지 모르니 재지 않는다.
fn noted_files(command: &str, cwd: Option<&str>) -> Vec<Value> {
    use harkroom_proto::command_line::read_line;
    use harkroom_proto::readonly_command::Os;
    const MOVES: &[&str] = &[
        "-C",
        "-f",
        "-w",
        "-F",
        "-r",
        "--directory",
        "--file",
        "--makefile",
        "--prefix",
        "--dir",
        "--cwd",
        "--filter",
        "--workspace",
        "--recursive",
    ];
    let Some(dir) = cwd.map(std::path::Path::new).filter(|d| d.is_absolute()) else {
        return vec![];
    };
    let os = if cfg!(target_os = "macos") {
        Os::Mac
    } else {
        Os::Linux
    };
    let Some(line) = read_line(command, os) else {
        return vec![];
    };
    let words: Vec<&str> = line
        .segments
        .first()
        .map(|s| s.split_ascii_whitespace().collect())
        .unwrap_or_default();
    let names: &[&str] = match words.first().copied() {
        Some("make") => &["GNUmakefile", "makefile", "Makefile"],
        Some("npm" | "pnpm" | "yarn") => &["package.json"],
        _ => return vec![],
    };
    if words[1..]
        .iter()
        .any(|w| MOVES.iter().any(|m| w.starts_with(m)))
    {
        return vec![];
    }
    let Some(path) = names
        .iter()
        .find_map(|n| std::fs::canonicalize(dir.join(n)).ok())
        .and_then(|p| p.to_str().map(str::to_owned))
    else {
        return vec![];
    };
    let arg = harkroom_proto::tool_rules::CommandFileArg {
        path,
        flag: String::new(),
        secret: true,
    };
    measure_command_files(&[arg], false)
        .unwrap_or_default()
        .iter()
        .map(|d| json!({"path": d.path, "sha256": d.sha256}))
        .collect()
}

/// `permission.request`(kind=command) 인자의 `notedFiles` 를 **이 프로세스가 잰 값으로** 덮는다 — 부른 쪽이 적은 값은 언제나 지운다.
fn put_noted_files(mut req: RunnerLinkRequest) -> RunnerLinkRequest {
    if let RunnerLinkRequest::McpRequest { payload, cwd, .. } = &mut req
        && let Some(a) = payload
            .get_mut("params")
            .and_then(|p| p.get_mut("arguments"))
            .and_then(Value::as_object_mut)
    {
        a.remove("notedFiles");
        let noted = a
            .get("command")
            .and_then(Value::as_str)
            .map(|c| noted_files(c, cwd.as_deref()))
            .unwrap_or_default();
        if !noted.is_empty() {
            a.insert("notedFiles".into(), Value::Array(noted));
        }
    }
    req
}

/// 처리 결과 — 바로 답하거나, (파일 해시를 실어) 서버로 넘기거나, 다음 처리기로.
#[derive(Debug)]
pub enum CommandStep {
    Reply(RunnerLinkResponse),
    Forward(RunnerLinkRequest),
    Pass(RunnerLinkRequest),
}

/// `POST <path>`(`MATCH_PATH`·`STATE_PATH`) — 에이전트 자격의 오퍼레이터 자체 요청 `(agent, path, body)`. `(status, body)` 또는 닿지 못함.
pub type MatchPost<'a> = &'a dyn Fn(&str, &str, String) -> Result<(u16, String), String>;

fn tool_reply(id: &str, rpc: Value, value: &Value, is_error: bool) -> RunnerLinkResponse {
    let mut m = tool_result(rpc, value);
    if is_error && let Some(r) = m.get_mut("result").and_then(Value::as_object_mut) {
        r.insert("isError".into(), Value::Bool(true));
    }
    RunnerLinkResponse::McpResponse {
        id: id.to_string(),
        messages: vec![m],
    }
}

/// TS `check` — 판정 → 임대 → 재기(미리 보기 없음) → match. 어느 단계든 실패면 `{allow:false}`.
fn check(
    args: &Map<String, Value>,
    agent_id: &str,
    lease: Option<&TurnLease>,
    post: MatchPost<'_>,
    log: &dyn Fn(&str),
) -> Value {
    let deny = json!({"allow": false});
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    let ExactCommandVerdict::Ok { command, files, .. } =
        validate_exact_command(s("command").unwrap_or(""))
    else {
        return deny;
    };
    // lookup_for 가 이미 그 에이전트의 임대만 돌려주지만 TS 와 같은 자리에서 한 번 더 본다.
    let Some(lease) = lease.filter(|l| l.agent_id == agent_id) else {
        return deny;
    };
    let Ok(digests) = measure_command_files(&files, false) else {
        return deny;
    };
    let mut body = json!({
        "leaseId": lease.lease_id,
        "token": lease.token,
        "command": command,
        "files": digests.iter().map(|d| json!({"path": d.path, "sha256": d.sha256})).collect::<Vec<_>>(),
    });
    if let Some(cwd) = s("cwd").filter(|c| !c.is_empty()) {
        body["cwd"] = json!(cwd);
    }
    // TS `slice(0, 200)` 은 UTF-16 단위 — 200 단위를 넘기지 않되 서로게이트 쌍은 가르지 않는다.
    if let Some(t) = s("toolUseId").filter(|t| !t.is_empty()) {
        let mut units = 0;
        let cut: String = t
            .chars()
            .take_while(|c| {
                units += c.len_utf16();
                units <= 200
            })
            .collect();
        if !cut.is_empty() {
            body["toolUseId"] = json!(cut);
        }
    }
    let (status, text) = match post(agent_id, MATCH_PATH, body.to_string()) {
        Ok(r) => r,
        Err(e) => {
            log(&format!("command.check: match 실패 — {e}"));
            return deny;
        }
    };
    if status != 200 {
        return deny;
    }
    let r: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match (r.get("allow"), r.get("grantId").and_then(Value::as_str)) {
        (Some(Value::Bool(true)), Some(g)) => json!({"allow": true, "grantId": g}),
        _ => deny,
    }
}

/// TS `maybeHandle`. `req` 는 이미 `strip_link_only_fields` 를 지난 것이어야 한다. `lease` 는 그 요청의 cause·에이전트로 찾은 임대.
pub fn maybe_handle(
    req: RunnerLinkRequest,
    kind: RunnerLinkKind,
    agent_id: &str,
    lease: Option<&TurnLease>,
    post: MatchPost<'_>,
    log: &dyn Fn(&str),
) -> CommandStep {
    let name = match &req {
        RunnerLinkRequest::McpRequest { payload, .. } => tool_call(payload)
            .and_then(|c| c.get("params")?.get("name")?.as_str())
            .map(str::to_string),
        _ => None,
    };
    let hook_args = match &req {
        RunnerLinkRequest::McpRequest { payload, .. } => payload
            .get("params")
            .and_then(|p| p.get("arguments"))
            .and_then(Value::as_object)
            .cloned(),
        _ => None,
    };
    if kind == RunnerLinkKind::Hook && !hook_allowed(name.as_deref(), hook_args.as_ref()) {
        return CommandStep::Reply(match req {
            RunnerLinkRequest::McpRequest { id, .. } => RunnerLinkResponse::McpError {
                id,
                status: 403,
                message: HOOK_ONLY_BODY.into(),
            },
            RunnerLinkRequest::HttpForward { id, .. } => RunnerLinkResponse::HttpResponse {
                id,
                status: 403,
                body: HOOK_ONLY_BODY.into(),
            },
        });
    }
    // hook 링크가 세우는 카드는 그 턴 임대에 묶는다(서버 `bindTurn`) — 승인이 첫 상태 읽기보다 먼저 와도 grant 가 스레드 범위로 새지 않게.
    let req = if kind == RunnerLinkKind::Hook && name.as_deref() == Some("permission.request") {
        bind_turn(req)
    } else {
        req
    };
    let RunnerLinkRequest::McpRequest { id, payload, .. } = &req else {
        return CommandStep::Pass(req);
    };
    let Some(name) = name else {
        return CommandStep::Pass(req);
    };
    let rpc = payload.get("id").cloned().unwrap_or(Value::Null);
    let args = payload
        .get("params")
        .and_then(|p| p.get("arguments"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if name == COMMAND_CHECK_TOOL {
        // hook 소켓에서만 받는다(security) — 에이전트가 MCP 로 불러 1회 grant 를 미리 써 버리지 못하게. 서버로도 넘기지 않는다.
        if kind != RunnerLinkKind::Hook {
            let v = json!({"allow": false, "error": {"code": "hook_only", "message": "command.check is answered only on the hook link"}});
            return CommandStep::Reply(tool_reply(id, rpc, &v, true));
        }
        let v = check(&args, agent_id, lease, post, log);
        return CommandStep::Reply(tool_reply(id, rpc, &v, false));
    }

    if name == COMMAND_STATE_TOOL {
        // command.check 와 같은 까닭으로 hook 소켓에서만 — 상태 읽기가 허락된 1회 grant 를 쓰므로 모델이 MCP 로 먼저 쓰지 못하게.
        if kind != RunnerLinkKind::Hook {
            let v = json!({"state": "unknown", "error": {"code": "hook_only", "message": "command.state is answered only on the hook link"}});
            return CommandStep::Reply(tool_reply(id, rpc, &v, true));
        }
        let v = state(&args, agent_id, lease, post, log);
        return CommandStep::Reply(tool_reply(id, rpc, &v, false));
    }

    if name == "permission.request"
        && args.get("kind").and_then(Value::as_str) == Some("command")
        && let Some(cmd) = args.get("command").and_then(Value::as_str)
    {
        // 판정에 걸리는 명령·파일 없는 명령은 서버가 정확한 거절 코드로 답한다 — 재지 않고 그대로 넘긴다(헤더 없음).
        let ExactCommandVerdict::Ok { files, .. } = validate_exact_command(cmd) else {
            return CommandStep::Forward(put_noted_files(req));
        };
        if files.is_empty() {
            return CommandStep::Forward(put_noted_files(req));
        }
        let digests = match measure_command_files(&files, true) {
            Ok(d) => d,
            Err(e) => {
                let v = json!({"error": {"code": e.code, "message": e.message, "path": e.path}});
                return CommandStep::Reply(tool_reply(id, rpc, &v, true));
            }
        };
        // 서버로 가는 `notedFiles` 는 이 프로세스가 잰 것뿐이다.
        let req = put_noted_files(req);
        let encoded = STANDARD.encode(serde_json::to_vec(&digests).unwrap_or_default());
        let RunnerLinkRequest::McpRequest {
            id,
            payload,
            cause,
            cwd,
            turn_id,
            ..
        } = req
        else {
            unreachable!("위에서 McpRequest 로 확인했다")
        };
        return CommandStep::Forward(RunnerLinkRequest::McpRequest {
            id,
            payload,
            cause,
            cwd,
            turn_id,
            command_files: Some(encoded),
        });
    }
    CommandStep::Pass(req)
}

#[cfg(test)]
mod tests {
    //! TS 옛 Node 오퍼레이터(P3 에서 지움)의 `test/turnCommand.test.ts` 의 `describe('turnCommand')` 사례를 옮겼다(재기·비밀 사례는 tool_rules 시험).
    use super::*;
    use crate::forward::strip_link_only_fields;
    use std::cell::RefCell;

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cmdf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(d).unwrap()
    }

    #[test]
    fn noted_files_are_measured_here_and_only_where_the_file_is_certain() {
        let d = tmp();
        let dir = d.to_str().unwrap();
        std::fs::write(d.join("Makefile"), "test:\n\ttrue\n").unwrap();
        std::fs::write(d.join("package.json"), "{}").unwrap();
        for c in ["make test", "npm run build", "make test | tail -5"] {
            let v = noted_files(c, Some(dir));
            assert_eq!(v.len(), 1, "{c}");
            assert!(v[0]["path"].as_str().unwrap().starts_with(dir), "{c}");
            assert_eq!(v[0]["sha256"].as_str().unwrap().len(), 64);
        }
        for c in [
            "make -C /w test",
            "make -f/w/M test",
            "npm --prefix=/w run build",
            "cd /w && make test",
            "cargo test",
        ] {
            assert!(noted_files(c, Some(dir)).is_empty(), "{c}");
        }
        assert!(noted_files("make test", None).is_empty());
        assert!(noted_files("make test", Some("rel")).is_empty());
        // 부른 쪽이 적은 값은 남지 않는다.
        let req = call(
            "permission.request",
            json!({"kind": "command", "command": "cargo test", "notedFiles": [{"path": "/x"}]}),
            "c",
            None,
        );
        let RunnerLinkRequest::McpRequest { payload, .. } = put_noted_files(req) else {
            panic!()
        };
        assert!(payload["params"]["arguments"].get("notedFiles").is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    fn call(name: &str, args: Value, cause: &str, files: Option<&str>) -> RunnerLinkRequest {
        RunnerLinkRequest::McpRequest {
            id: "r1".into(),
            payload: json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": args}}),
            cause: Some(cause.into()),
            cwd: None,
            turn_id: None,
            command_files: files.map(str::to_string),
        }
    }

    fn lease() -> TurnLease {
        TurnLease {
            lease_id: "L1".into(),
            token: "T1".into(),
            agent_id: "agent-1".into(),
        }
    }

    fn text(s: &CommandStep) -> String {
        match s {
            CommandStep::Reply(r) => serde_json::to_string(r).unwrap(),
            other => panic!("Reply 가 아니다: {other:?}"),
        }
    }

    fn no_post(_: &str, _: &str, _: String) -> Result<(u16, String), String> {
        panic!("서버에 묻지 않아야 한다")
    }

    // 명령 파일은 `/` 절대 경로만 받는다(proto `is_clean_absolute_path`) — Windows 경로는 `relative_path` 로 거절돼
    // 해시 없이 서버로 가고 서버가 같은 판정으로 거절한다(닫힌 쪽). Windows 는 아래 `windows_command_file_paths_fail_closed`.
    #[cfg(unix)]
    #[test]
    fn link_command_files_are_stripped_and_only_measured_digests_go_out() {
        let d = tmp();
        let pf = d.join("p.json");
        std::fs::write(&pf, "{\"real\":1}").unwrap();
        let pf = pf.to_str().unwrap();
        let cmd = format!("kubectl --kubeconfig {pf} --context rc apply -f {pf}");
        let forged =
            STANDARD.encode(json!([{"path": pf, "sha256": "f".repeat(64), "size": 1}]).to_string());
        let req = strip_link_only_fields(call(
            "permission.request",
            json!({"kind": "command", "command": cmd, "channelId": "c", "threadRootId": "t", "reason": "r"}),
            "cause-1",
            Some(&forged),
        ));
        let RunnerLinkRequest::McpRequest { command_files, .. } = &req else {
            panic!()
        };
        assert!(command_files.is_none());
        let step = maybe_handle(
            req,
            RunnerLinkKind::Bridge,
            "agent-1",
            Some(&lease()),
            &no_post,
            &|_| {},
        );
        let CommandStep::Forward(RunnerLinkRequest::McpRequest {
            command_files: Some(h),
            ..
        }) = step
        else {
            panic!("파일 해시를 실어 넘겨야 한다: {step:?}")
        };
        let digests: Value = serde_json::from_slice(&STANDARD.decode(h).unwrap()).unwrap();
        let a = digests.as_array().unwrap();
        assert_eq!(a.len(), 1);
        assert_ne!(a[0]["sha256"], json!("f".repeat(64)));
        assert_eq!(a[0]["path"], json!(pf));
        assert_eq!(a[0]["size"], json!(10));
        // --kubeconfig 자리(secret)가 먼저 나와 같은 파일 하나 — 비밀 자리는 미리 보기 없음.
        assert!(a[0].get("preview").is_none());
    }

    #[test]
    fn unmeasurable_files_are_refused_locally_and_refused_commands_go_out_bare() {
        let bad = maybe_handle(
            call(
                "permission.request",
                json!({"kind": "command", "command": "kubectl --kubeconfig /nope/k --context rc get pods"}),
                "cause-1",
                None,
            ),
            RunnerLinkKind::Bridge,
            "agent-1",
            Some(&lease()),
            &no_post,
            &|_| {},
        );
        let t = text(&bad);
        assert!(t.contains("file_missing") && t.contains("isError"), "{t}");
        let plain = maybe_handle(
            call(
                "permission.request",
                json!({"kind": "command", "command": "ls -la /tmp"}),
                "cause-1",
                None,
            ),
            RunnerLinkKind::Bridge,
            "agent-1",
            Some(&lease()),
            &no_post,
            &|_| {},
        );
        assert!(matches!(
            plain,
            CommandStep::Forward(RunnerLinkRequest::McpRequest {
                command_files: None,
                ..
            })
        ));
        // 다른 도구·kind 는 건드리지 않는다.
        for (n, a) in [
            (
                "permission.request",
                json!({"kind": "tool", "rule": "Bash(a b:*)"}),
            ),
            ("message.post", json!({})),
        ] {
            let s = maybe_handle(
                call(n, a, "cause-1", None),
                RunnerLinkKind::Bridge,
                "agent-1",
                Some(&lease()),
                &no_post,
                &|_| {},
            );
            assert!(matches!(s, CommandStep::Pass(_)), "{n}");
        }
    }

    // 명령 파일은 `/` 절대 경로만 받는다(proto `is_clean_absolute_path`) — Windows 경로는 `relative_path` 로 거절돼
    // 해시 없이 서버로 가고 서버가 같은 판정으로 거절한다(닫힌 쪽). Windows 는 아래 `windows_command_file_paths_fail_closed`.
    #[cfg(unix)]
    #[test]
    fn command_check_uses_held_lease_measured_hash_and_cwd_and_returns_only_allow() {
        let d = tmp();
        let k = d.join("k");
        std::fs::write(&k, "kubeconfig").unwrap();
        let k = k.to_str().unwrap();
        let cmd = format!("kubectl --kubeconfig {k} --context rc get pods");
        let bodies = RefCell::new(Vec::<(String, Value)>::new());
        let post = |agent: &str, p: &str, b: String| {
            assert_eq!(p, MATCH_PATH);
            bodies
                .borrow_mut()
                .push((agent.to_string(), serde_json::from_str(&b).unwrap()));
            Ok((
                200,
                json!({"allow": true, "grantId": "g1", "singleUse": true}).to_string(),
            ))
        };
        let l = lease();
        let res = maybe_handle(
            call(
                COMMAND_CHECK_TOOL,
                json!({"command": cmd, "cwd": "/srv/ws", "toolUseId": "tu", "leaseId": "FORGED", "token": "FORGED"}),
                "cause-1",
                None,
            ),
            RunnerLinkKind::Hook,
            "agent-1",
            Some(&l),
            &post,
            &|_| {},
        );
        let t = text(&res);
        assert!(
            t.contains(r#"\"allow\":true"#) && t.contains("g1") && !t.contains("singleUse"),
            "{t}"
        );
        let b = &bodies.borrow()[0];
        assert_eq!(b.0, "agent-1");
        assert_eq!(b.1["leaseId"], json!("L1"));
        assert_eq!(b.1["token"], json!("T1"));
        assert_eq!(b.1["cwd"], json!("/srv/ws"));
        assert_eq!(b.1["toolUseId"], json!("tu"));
        assert_eq!(b.1["files"][0]["path"], json!(k));
        assert!(b.1["files"][0].get("preview").is_none());

        // 임대 없음·남의 에이전트·셸 문법이면 서버에 묻지도 않는다.
        let other = TurnLease {
            agent_id: "agent-2".into(),
            ..lease()
        };
        for (lz, c) in [
            (None, cmd.clone()),
            (Some(&other), cmd.clone()),
            (Some(&l), "ls /tmp; rm -rf /".to_string()),
        ] {
            let r = maybe_handle(
                call(COMMAND_CHECK_TOOL, json!({"command": c}), "cause-1", None),
                RunnerLinkKind::Hook,
                "agent-1",
                lz,
                &post,
                &|_| {},
            );
            assert!(text(&r).contains(r#"\"allow\":false"#));
        }
        // 브릿지(에이전트 MCP)에서 온 command.check 는 서버에 묻지 않고 거절한다 — 1회 grant 를 미리 쓰지 못하게.
        let via = maybe_handle(
            call(COMMAND_CHECK_TOOL, json!({"command": cmd}), "cause-1", None),
            RunnerLinkKind::Bridge,
            "agent-1",
            Some(&l),
            &post,
            &|_| {},
        );
        assert!(text(&via).contains("hook_only"));
        // hook 소켓은 command.check 말고는 아무것도 못 한다.
        let m = maybe_handle(
            call("message.post", json!({"body": "x"}), "cause-1", None),
            RunnerLinkKind::Hook,
            "agent-1",
            Some(&l),
            &post,
            &|_| {},
        );
        assert!(matches!(
            m,
            CommandStep::Reply(RunnerLinkResponse::McpError { status: 403, .. })
        ));
        let h = maybe_handle(
            serde_json::from_value(json!({"type": "http.forward", "id": "h", "method": "GET", "path": "/agent/config"})).unwrap(),
            RunnerLinkKind::Hook, "agent-1", Some(&l), &post, &|_| {},
        );
        assert!(matches!(
            h,
            CommandStep::Reply(RunnerLinkResponse::HttpResponse { status: 403, .. })
        ));
        assert_eq!(bodies.borrow().len(), 1);
    }

    #[test]
    fn match_failures_close_the_gate() {
        let d = tmp();
        let k = d.join("k");
        std::fs::write(&k, "x").unwrap();
        let cmd = format!(
            "kubectl --kubeconfig {} --context rc get pods",
            k.to_str().unwrap()
        );
        let cases: Vec<Result<(u16, String), String>> = vec![
            Err("down".into()),
            Ok((500, "{}".into())),
            Ok((200, "not json".into())),
            Ok((200, json!({"allow": true}).to_string())),
            Ok((200, json!({"allow": "true", "grantId": "g"}).to_string())),
            Ok((200, json!({"allow": true, "grantId": 3}).to_string())),
        ];
        for c in cases {
            let post = |_: &str, _: &str, _: String| c.clone();
            let r = maybe_handle(
                call(COMMAND_CHECK_TOOL, json!({"command": cmd}), "c", None),
                RunnerLinkKind::Hook,
                "agent-1",
                Some(&lease()),
                &post,
                &|_| {},
            );
            assert!(text(&r).contains(r#"\"allow\":false"#), "{c:?}");
        }
    }

    // 명령 파일은 `/` 절대 경로만 받는다(proto `is_clean_absolute_path`) — Windows 경로는 `relative_path` 로 거절돼
    // 해시 없이 서버로 가고 서버가 같은 판정으로 거절한다(닫힌 쪽). Windows 는 아래 `windows_command_file_paths_fail_closed`.
    #[cfg(unix)]
    #[test]
    fn tool_use_id_is_cut_at_200_utf16_units_without_splitting_pairs() {
        let d = tmp();
        let k = d.join("k");
        std::fs::write(&k, "x").unwrap();
        let cmd = format!(
            "kubectl --kubeconfig {} --context rc get pods",
            k.to_str().unwrap()
        );
        let got = RefCell::new(String::new());
        let post = |_: &str, _: &str, b: String| {
            let v: Value = serde_json::from_str(&b).unwrap();
            *got.borrow_mut() = v["toolUseId"].as_str().unwrap().to_string();
            Ok((200, "{}".into()))
        };
        let id = format!("{}😀tail", "a".repeat(199));
        maybe_handle(
            call(
                COMMAND_CHECK_TOOL,
                json!({"command": cmd, "toolUseId": id}),
                "c",
                None,
            ),
            RunnerLinkKind::Hook,
            "agent-1",
            Some(&lease()),
            &post,
            &|_| {},
        );
        assert_eq!(*got.borrow(), "a".repeat(199));
    }

    #[test]
    fn hook_link_allows_state_and_command_requests_only() {
        let hook = |name: &str, args: Value| {
            maybe_handle(
                call(name, args, "c", None),
                RunnerLinkKind::Hook,
                "agent-1",
                None,
                &no_post,
                &|_| {},
            )
        };
        // kind=command 가 아닌 permission.request·다른 도구는 hook 링크에서 403.
        for (n, a) in [
            (
                "permission.request",
                json!({"kind": "tool", "rule": "Bash(ls:*)"}),
            ),
            ("permission.request", json!({})),
            ("message.post", json!({})),
        ] {
            assert!(
                matches!(
                    hook(n, a),
                    CommandStep::Reply(RunnerLinkResponse::McpError { status: 403, .. })
                ),
                "{n}"
            );
        }
        // kind=command 는 서버로 넘기되 bindTurn:true 를 싣는다(모델이 false 를 실어도 덮는다).
        match hook(
            "permission.request",
            json!({"kind": "command", "command": "kubectl get pods", "reason": "r", "bindTurn": false}),
        ) {
            CommandStep::Forward(RunnerLinkRequest::McpRequest { payload, cause, .. }) => {
                assert_eq!(payload["params"]["arguments"]["bindTurn"], json!(true));
                assert_eq!(cause.as_deref(), Some("c"));
            }
            other => panic!("{other:?}"),
        }
        // 브릿지(모델) 링크의 permission.request 에는 넣지 않는다.
        match maybe_handle(
            call(
                "permission.request",
                json!({"kind": "command", "command": "kubectl get pods"}),
                "c",
                None,
            ),
            RunnerLinkKind::Bridge,
            "agent-1",
            None,
            &no_post,
            &|_| {},
        ) {
            CommandStep::Forward(RunnerLinkRequest::McpRequest { payload, .. }) => {
                assert!(payload["params"]["arguments"].get("bindTurn").is_none());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn command_state_is_hook_only_and_returns_only_the_state_word() {
        let l = lease();
        let bodies = RefCell::new(Vec::<(String, String, Value)>::new());
        let answer = RefCell::new(
            json!({"state": "granted", "grantId": "g1", "decidedBy": "x"}).to_string(),
        );
        let post = |agent: &str, p: &str, b: String| {
            bodies.borrow_mut().push((
                agent.to_string(),
                p.to_string(),
                serde_json::from_str(&b).unwrap(),
            ));
            Ok((200, answer.borrow().clone()))
        };
        let run = |args: Value, kind: RunnerLinkKind, lease: Option<&TurnLease>| {
            text(&maybe_handle(
                call(COMMAND_STATE_TOOL, args, "c", None),
                kind,
                "agent-1",
                lease,
                &post,
                &|_| {},
            ))
        };
        let t = run(
            json!({"requestId": "R1", "leaseId": "FORGED"}),
            RunnerLinkKind::Hook,
            Some(&l),
        );
        assert!(t.contains(r#"{\"state\":\"granted\"}"#), "{t}");
        assert!(!t.contains("g1") && !t.contains("decidedBy"), "{t}");
        let b = bodies.borrow()[0].clone();
        assert_eq!((b.0.as_str(), b.1.as_str()), ("agent-1", STATE_PATH));
        assert_eq!(
            b.2,
            json!({"leaseId": "L1", "token": "T1", "requestId": "R1"})
        );
        *answer.borrow_mut() = json!({"state": "changed"}).to_string();
        let t = run(json!({"requestId": "R1"}), RunnerLinkKind::Hook, Some(&l));
        assert!(t.contains(r#"{\"state\":\"changed\"}"#), "{t}");
        // 브릿지에서는 hook_only, 서버로 안 나간다.
        let n = bodies.borrow().len();
        assert!(
            run(json!({"requestId": "R1"}), RunnerLinkKind::Bridge, Some(&l)).contains("hook_only")
        );
        // 임대 없음·requestId 없음·모르는 낱말 → unknown(서버로 안 나가거나 낱말을 거른다).
        assert!(
            run(json!({"requestId": "R1"}), RunnerLinkKind::Hook, None).contains(r#"\"unknown\""#)
        );
        assert!(run(json!({}), RunnerLinkKind::Hook, Some(&l)).contains(r#"\"unknown\""#));
        assert_eq!(bodies.borrow().len(), n);
        *answer.borrow_mut() = json!({"state": "allow-everything"}).to_string();
        assert!(
            run(json!({"requestId": "R1"}), RunnerLinkKind::Hook, Some(&l))
                .contains(r#"\"unknown\""#)
        );
    }

    // 명령 파일은 `/` 절대 경로만 잰다 — Windows 에서는 못 재고 두 칸이 빠진다(닫힌 쪽).
    #[cfg(unix)]
    #[test]
    fn command_state_measures_the_command_files_on_every_ask() {
        let l = lease();
        let bodies = RefCell::new(Vec::<Value>::new());
        let post = |_: &str, _: &str, b: String| {
            bodies.borrow_mut().push(serde_json::from_str(&b).unwrap());
            Ok((200, json!({"state": "pending"}).to_string()))
        };
        let run = |args: Value| {
            maybe_handle(
                call(COMMAND_STATE_TOOL, args, "c", None),
                RunnerLinkKind::Hook,
                "agent-1",
                Some(&l),
                &post,
                &|_| {},
            )
        };
        // 명령을 주면 물을 때마다 파일을 다시 잰다. 부른 쪽이 적은 `files` 는 쓰지 않는다. 못 재면 두 칸이 빠진다.
        let d = tmp();
        let f = d.join("k");
        let cmd = format!("kubectl --kubeconfig {} --context rc get pods", f.display());
        let mut seen = Vec::new();
        for text in ["one", "two"] {
            std::fs::write(&f, text).unwrap();
            run(
                json!({"requestId": "R1", "command": cmd, "files": [{"path": "/x", "sha256": "0"}]}),
            );
            let b = bodies.borrow().last().unwrap().clone();
            assert_eq!(b["command"], json!(cmd));
            assert_eq!(b["files"].as_array().unwrap().len(), 1);
            assert_eq!(b["files"][0]["path"], json!(f.to_str().unwrap()));
            seen.push(b["files"][0]["sha256"].clone());
        }
        assert_ne!(seen[0], seen[1]);
        std::fs::remove_dir_all(&d).unwrap();
        run(json!({"requestId": "R1", "command": cmd}));
        let b = bodies.borrow().last().unwrap().clone();
        assert!(b.get("command").is_none() && b.get("files").is_none());
    }

    /// Windows 경로(드라이브·`\\?\` verbatim·`C:/`)의 명령 파일은 판정에서 거절된다 — 확인은 서버에 묻지 않고 막고,
    /// 요청은 해시 없이 넘겨 서버가 같은 판정(`relative_path`)으로 거절한다. Windows 명령 파일 승인은 아직 없다(닫힌 쪽).
    #[test]
    fn windows_command_file_paths_fail_closed() {
        for k in [r"C:\Users\x\k", r"\\?\C:\Users\x\k", "C:/Users/x/k"] {
            let cmd = format!("kubectl --kubeconfig {k} --context rc get pods");
            assert!(
                !matches!(validate_exact_command(&cmd), ExactCommandVerdict::Ok { .. }),
                "{cmd}"
            );
            let posted = RefCell::new(0);
            let post = |_: &str, _: &str, _: String| {
                *posted.borrow_mut() += 1;
                Ok((200, json!({"allow": true, "grantId": "g1"}).to_string()))
            };
            let l = lease();
            let res = maybe_handle(
                call(COMMAND_CHECK_TOOL, json!({"command": cmd}), "cause-1", None),
                RunnerLinkKind::Hook,
                "agent-1",
                Some(&l),
                &post,
                &|_| {},
            );
            assert!(
                text(&res).contains(r#"{\"allow\":false}"#),
                "{}",
                text(&res)
            );
            assert_eq!(*posted.borrow(), 0);
            let res = maybe_handle(
                call(
                    "permission.request",
                    json!({"kind": "command", "command": cmd}),
                    "cause-1",
                    None,
                ),
                RunnerLinkKind::Bridge,
                "agent-1",
                None,
                &no_post,
                &|_| {},
            );
            assert!(
                matches!(
                    &res,
                    CommandStep::Forward(RunnerLinkRequest::McpRequest {
                        command_files: None,
                        ..
                    })
                ),
                "{res:?}"
            );
        }
    }
}
