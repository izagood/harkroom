//! `hook permission-request --codex` — codex 의 `PermissionRequest` hook(샌드박스에 막힌 명령의 승인 요청)을 harkroom 의
//! 「이번 한 번」 카드로 넘긴다.
//!
//! 흐름: stdin(`tool_input.command`·`description`·`cwd`) → 정확한 명령 판정 → hook 링크로 `permission.request`(kind=command,
//! 오퍼레이터가 `bindTurn` 을 넣어 그 턴 임대에 묶는다) → 5초마다 `command.state` → `granted` 면 allow, 그 밖은 deny.
//! 이미 허락된 grant 가 있으면 `command.check` 로 그 턴에서 쓸 수 있는지 확인한다.
//!
//! 어떤 실패도 deny 다(fail-closed) — codex 는 hook 이 답하지 않으면 TUI 승인 창에 멈추고, 사람이 보지 않는 턴에서는 그대로
//! 무발화로 끝난다(12-10 homelab). 채널·스레드는 codex 입력에 없어 러너가 턴 env(`ENV_TURN_CHANNEL`·`ENV_TURN_THREAD`)로 넣는다.

use serde_json::{Value, json};

use crate::merge::ToolReply;
use crate::tool_rules::{ExactCommandVerdict, validate_exact_command};
use crate::turn_command::{COMMAND_CHECK_TOOL, COMMAND_STATE_TOOL};

pub const EVENT: &str = "permission-request";
pub const ENV_TURN_CHANNEL: &str = "HARKROOM_TURN_CHANNEL";
pub const ENV_TURN_THREAD: &str = "HARKROOM_TURN_THREAD";
/// 카드 답을 묻는 간격.
pub const POLL_MS: u64 = 5_000;
/// 이 갈래의 전체 시한 — 러너가 hooks.json 에 주는 codex `timeout`(1800초)보다 조금 짧게 끝내 deny 를 우리가 낸다.
pub const WAIT_MS: u64 = 1_790_000;
/// 카드를 세우는 데 쓰는 시간을 빼고 남은 폴링 횟수.
const POLLS: u64 = (WAIT_MS - 20_000) / POLL_MS;
const REASON_MAX: usize = 300;

pub const DENY_SHELL: &str = "harkroom: this command has shell characters (> | & ; $ ` ( ) { } \\ or a line break), so it cannot be sent to the owner for a one-time approval. Run the plain command without redirection, pipes, chaining or substitution.";
pub const DENY_HEAD: &str = "harkroom: only kubectl and helm commands (with --kubeconfig <absolute file> and --context, or --kube-context for helm) can be sent to the owner for a one-time approval. Do not retry it outside the sandbox; report with message.fail which command was blocked and why it is needed.";
pub const DENY_KUBECONFIG: &str = "harkroom: a kubectl or helm command needs --kubeconfig <absolute file path> and --context <name> (helm: --kube-context <name>) before it can be sent to the owner for a one-time approval. Run it again with both flags.";
pub const DENY_FILE_ARG: &str = "harkroom: file arguments must be clean absolute paths given as a separate flag and value (for example --kubeconfig /abs/path). Run it again in that form.";
pub const DENY_ENV_PREFIX: &str = "harkroom: put no VAR=value before the command; pass settings as flags (for example --kubeconfig <file>). Run it again in that form.";
pub const DENY_PATH_HEAD: &str = "harkroom: start the command with the program name (kubectl or helm), not a path. Run it again in that form.";
pub const DENY_INTERPRETER: &str = "harkroom: interpreters, shells and the harkroom operator itself cannot be sent to the owner for a one-time approval. Do not retry; report with message.fail which command was blocked and why it is needed.";
pub const DENY_SUBCOMMAND: &str = "harkroom: this kubectl/helm subcommand or flag cannot be sent to the owner for a one-time approval (helm install/upgrade needs an oci:// chart with --version). Do not retry; report with message.fail which command was blocked and why it is needed.";
pub const DENY_OTHER: &str = "harkroom: this command cannot be sent to the owner for a one-time approval. Do not retry; report with message.fail which command was blocked and why it is needed.";

/// `validate_exact_command` 의 거절 코드마다 맞는 문구(12-10: 사유가 무엇이든 「셸 문자」로 나가 모델이 엉뚱하게 고쳐 다시 쳤다).
/// 끝에 그 코드를 붙인다 — 문구 묶음이 넓어도 어느 갈래였는지 남는다.
pub fn refused_reason(code: &str) -> String {
    let text = match code {
        "shell_syntax" | "bad_chars" => DENY_SHELL,
        "unsupported_head" | "unsupported_tool" => DENY_HEAD,
        "needs_kubeconfig" => DENY_KUBECONFIG,
        "relative_path" | "glued_flag" => DENY_FILE_ARG,
        "env_prefix" => DENY_ENV_PREFIX,
        "path_head" => DENY_PATH_HEAD,
        "interpreter" | "operator_wrapper" => DENY_INTERPRETER,
        "unsupported_subcommand" | "unsupported_flag" | "chart_not_pinned" => DENY_SUBCOMMAND,
        _ => DENY_OTHER,
    };
    format!("{text} (code: {code})")
}

pub const DENY_NO_TURN: &str = "harkroom: could not ask the owner for approval from this turn (no harkroom turn link). Do not retry; report with message.fail which command was blocked by the sandbox.";
pub const DENY_ASK_FAILED: &str = "harkroom: could not raise an approval card for this command. Do not retry; report with message.fail which command was blocked and why it is needed.";
pub const DENY_DENIED: &str = "harkroom: the owner declined this command. Do not retry it; report with message.fail what you could not do.";
pub const DENY_TIMEOUT: &str = "harkroom: the owner did not answer the approval card in time (30 minutes). Do not retry; report with message.fail which command is waiting for approval.";
pub const DENY_CHANGED: &str = "harkroom: a file this command reads is not the one the owner approved, so the approval was not used. Run the same command once more to ask the owner again.";
pub const DENY_LOST: &str = "harkroom: the approval for this command is no longer usable from this turn. Do not retry; report with message.fail which command was blocked.";

/// codex `PermissionRequest` hook 의 답 한 줄.
pub fn decision(allow: bool, message: Option<&str>) -> Value {
    let mut d = json!({"behavior": if allow { "allow" } else { "deny" }});
    if let Some(m) = message.filter(|_| !allow) {
        d["message"] = json!(m);
    }
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": d}})
}

fn deny(m: &str) -> Value {
    decision(false, Some(m))
}

fn reply_json(r: Option<ToolReply>) -> Option<Value> {
    let r = r?;
    if !r.ok {
        return None;
    }
    serde_json::from_str(&r.text).ok()
}

/// 한 줄로 접고 `REASON_MAX` 글자로 자른 이유. 비면 기본 문구.
fn one_line(s: Option<&str>) -> String {
    let flat: String = s
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(REASON_MAX)
        .collect();
    if flat.is_empty() {
        "codex asks to run this command outside its sandbox".into()
    } else {
        flat
    }
}

/// 판정 본체. `ask` 는 hook 링크 도구 한 번, `sleep` 은 폴링 사이 쉬기(시험에서 바꿔 끼운다).
pub fn decide(
    raw: &str,
    env: &dyn Fn(&str) -> Option<String>,
    ask: &dyn Fn(&str, Value) -> Option<ToolReply>,
    sleep: &dyn Fn(u64),
) -> Value {
    let input: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let ti = &input["tool_input"];
    let command = ti["command"].as_str().unwrap_or("");
    let command = match validate_exact_command(command) {
        ExactCommandVerdict::Ok { command, .. } => command,
        ExactCommandVerdict::Refused(code) => return deny(&refused_reason(code)),
    };
    let nonempty = |k: &str| env(k).filter(|v| !v.is_empty());
    let (Some(channel), Some(thread)) = (nonempty(ENV_TURN_CHANNEL), nonempty(ENV_TURN_THREAD))
    else {
        return deny(DENY_NO_TURN);
    };
    let cwd = input["cwd"].as_str().filter(|c| !c.is_empty());
    let created = reply_json(ask(
        "permission.request",
        json!({
            "kind": "command",
            "command": command,
            "reason": one_line(ti["description"].as_str()),
            "channelId": channel,
            "threadRootId": thread,
        }),
    ));
    let Some(created) = created else {
        return deny(DENY_ASK_FAILED);
    };
    if created["alreadyGranted"] == json!(true) {
        // 이미 이 턴이 쓸 수 있는 1회 grant 가 있으면 command.check 가 그것을 쓰고 allow 를 준다.
        let mut a = json!({"command": command});
        if let Some(c) = cwd {
            a["cwd"] = json!(c);
        }
        let ok = reply_json(ask(COMMAND_CHECK_TOOL, a)).is_some_and(|v| v["allow"] == json!(true));
        return if ok {
            decision(true, None)
        } else {
            deny(DENY_LOST)
        };
    }
    let Some(request_id) = created["requestId"].as_str().filter(|r| !r.is_empty()) else {
        return deny(DENY_ASK_FAILED);
    };
    for _ in 0..POLLS {
        sleep(POLL_MS);
        let st = reply_json(ask(
            COMMAND_STATE_TOOL,
            json!({"requestId": request_id, "command": command}),
        ));
        match st.as_ref().and_then(|v| v["state"].as_str()) {
            Some("pending") => continue,
            Some("granted") => return decision(true, None),
            Some("denied") => return deny(DENY_DENIED),
            Some("expired") => return deny(DENY_TIMEOUT),
            Some("changed") => return deny(DENY_CHANGED),
            // used·unknown·링크 실패 — 다른 턴이 차지했거나 임대가 끝났다.
            _ => return deny(DENY_LOST),
        }
    }
    deny(DENY_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const K: &str = "kubectl --kubeconfig /x --context rc get pods";

    fn input(cmd: &str) -> String {
        json!({"tool_name": "Bash", "tool_input": {"command": cmd, "description": "need\nto list pods"}, "cwd": "/w"})
            .to_string()
    }

    fn env_ok(k: &str) -> Option<String> {
        match k {
            ENV_TURN_CHANNEL => Some("C1".into()),
            ENV_TURN_THREAD => Some("T1".into()),
            _ => None,
        }
    }

    fn ok(v: Value) -> Option<ToolReply> {
        Some(ToolReply {
            ok: true,
            text: v.to_string(),
        })
    }

    /// `answers` 를 차례로 돌려주고 물은 것을 모은다.
    fn run(
        raw: &str,
        env: &dyn Fn(&str) -> Option<String>,
        answers: Vec<Option<ToolReply>>,
    ) -> (Value, Vec<(String, Value)>, u64) {
        let asked = RefCell::new(Vec::new());
        let answers = RefCell::new(answers.into_iter());
        let slept = RefCell::new(0u64);
        let ask = |n: &str, a: Value| {
            asked.borrow_mut().push((n.to_string(), a));
            answers.borrow_mut().next().flatten()
        };
        let sleep = |ms: u64| *slept.borrow_mut() += ms;
        let d = decide(raw, env, &ask, &sleep);
        (d, asked.into_inner(), slept.into_inner())
    }

    fn behavior(d: &Value) -> &str {
        d["hookSpecificOutput"]["decision"]["behavior"]
            .as_str()
            .unwrap()
    }

    fn message(d: &Value) -> &str {
        d["hookSpecificOutput"]["decision"]["message"]
            .as_str()
            .unwrap_or("")
    }

    #[test]
    fn granted_card_allows_after_polling() {
        let (d, asked, slept) = run(
            &input(K),
            &env_ok,
            vec![
                ok(json!({"requestId": "R1", "cardMessageId": "M", "expiresAt": "x"})),
                ok(json!({"state": "pending"})),
                ok(json!({"state": "granted"})),
            ],
        );
        assert_eq!(
            d,
            json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}})
        );
        assert_eq!(asked[0].0, "permission.request");
        assert_eq!(
            asked[0].1,
            json!({"kind": "command", "command": K, "reason": "need to list pods", "channelId": "C1", "threadRootId": "T1"})
        );
        assert!(
            asked[0].1.get("bindTurn").is_none(),
            "묶기는 오퍼레이터가 넣는다"
        );
        assert_eq!(
            asked[1],
            (
                COMMAND_STATE_TOOL.into(),
                json!({"requestId": "R1", "command": K})
            )
        );
        assert_eq!(asked.len(), 3);
        assert_eq!(slept, 2 * POLL_MS);
    }

    #[test]
    fn every_other_answer_denies() {
        let created = || ok(json!({"requestId": "R1"}));
        for (state, want) in [
            (Some("denied"), DENY_DENIED),
            (Some("expired"), DENY_TIMEOUT),
            (Some("changed"), DENY_CHANGED),
            (Some("used"), DENY_LOST),
            (Some("unknown"), DENY_LOST),
            (Some("weird"), DENY_LOST),
            (None, DENY_LOST),
        ] {
            let st = state.map(|s| ok(json!({"state": s}))).unwrap_or(None);
            let (d, _, _) = run(&input(K), &env_ok, vec![created(), st]);
            assert_eq!((behavior(&d), message(&d)), ("deny", want), "{state:?}");
        }
        // 카드를 못 세움(링크 실패·오류 답·requestId 없음).
        for c in [
            None,
            Some(ToolReply {
                ok: false,
                text: json!({"requestId": "R1"}).to_string(),
            }),
            ok(json!({"error": {"code": "rate_limited"}})),
        ] {
            let (d, asked, _) = run(&input(K), &env_ok, vec![c]);
            assert_eq!(message(&d), DENY_ASK_FAILED);
            assert_eq!(asked.len(), 1);
        }
    }

    #[test]
    fn shell_characters_and_missing_turn_deny_without_asking() {
        let (d, asked, _) = run(&input(&format!("{K} | head")), &env_ok, vec![]);
        assert_eq!(message(&d), format!("{DENY_SHELL} (code: shell_syntax)"));
        assert!(asked.is_empty());
        let (d, asked, _) = run(&input(K), &|_| None, vec![]);
        assert_eq!(message(&d), DENY_NO_TURN);
        assert!(asked.is_empty());
        let (d, _, _) = run("not json", &env_ok, vec![]);
        assert_eq!(behavior(&d), "deny");
    }

    /// 12-10 homelab 실측 꼴 — 셸 문자가 없는 명령이 「셸 문자」로 거절되지 않고 제 사유로 거절된다. 카드는 세우지 않는다.
    #[test]
    fn refusals_name_their_own_reason() {
        for (cmd, code, text) in [
            (
                "kubectl --context homelab -n x get pods",
                "needs_kubeconfig",
                DENY_KUBECONFIG,
            ),
            (
                "curl -sS https://h.example.com/healthz",
                "unsupported_head",
                DENY_HEAD,
            ),
            ("ls -la", "unsupported_head", DENY_HEAD),
            ("python3 x.py", "interpreter", DENY_INTERPRETER),
            (
                "/usr/local/bin/kubectl --kubeconfig /x --context c get pods",
                "path_head",
                DENY_PATH_HEAD,
            ),
            (
                "KUBECONFIG=/x kubectl --context c get pods",
                "env_prefix",
                DENY_ENV_PREFIX,
            ),
            (
                "kubectl --kubeconfig x --context c get pods",
                "relative_path",
                DENY_FILE_ARG,
            ),
            (
                "kubectl --kubeconfig /x --context c frobnicate pods",
                "unsupported_subcommand",
                DENY_SUBCOMMAND,
            ),
            ("kubectl get pods > out", "shell_syntax", DENY_SHELL),
            ("kubectl:*", "wildcard", DENY_OTHER),
        ] {
            let (d, asked, _) = run(&input(cmd), &env_ok, vec![]);
            assert_eq!(behavior(&d), "deny", "{cmd}");
            assert_eq!(message(&d), format!("{text} (code: {code})"), "{cmd}");
            assert!(asked.is_empty(), "{cmd}");
        }
        // 「셸 문자」 문구는 셸 문법·글자 거절에만 쓴다.
        for code in [
            "needs_kubeconfig",
            "unsupported_head",
            "interpreter",
            "path_head",
            "empty",
        ] {
            assert!(!refused_reason(code).contains("shell characters"), "{code}");
        }
        assert!(refused_reason("bad_chars").starts_with(DENY_SHELL));
    }

    #[test]
    fn already_granted_goes_through_command_check() {
        let (d, asked, _) = run(
            &input(K),
            &env_ok,
            vec![
                ok(json!({"alreadyGranted": true})),
                ok(json!({"allow": true, "grantId": "g"})),
            ],
        );
        assert_eq!(behavior(&d), "allow");
        assert_eq!(
            asked[1],
            (
                COMMAND_CHECK_TOOL.into(),
                json!({"command": K, "cwd": "/w"})
            )
        );
        let (d, _, _) = run(
            &input(K),
            &env_ok,
            vec![
                ok(json!({"alreadyGranted": true})),
                ok(json!({"allow": false})),
            ],
        );
        assert_eq!(message(&d), DENY_LOST);
    }

    #[test]
    fn pending_forever_times_out_within_the_codex_timeout() {
        let mut answers = vec![ok(json!({"requestId": "R1"}))];
        answers.extend((0..POLLS).map(|_| ok(json!({"state": "pending"}))));
        let (d, asked, slept) = run(&input(K), &env_ok, answers);
        assert_eq!(message(&d), DENY_TIMEOUT);
        assert_eq!(asked.len() as u64, POLLS + 1);
        assert!((1_700_000..1_800_000).contains(&slept), "{slept}");
    }
}
