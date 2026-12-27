//! push 보고 `git.pushed` — push 래퍼가 브랜치를 올린 뒤 부른다. 그 push 를 이 턴의 일과 잇는 줄을 서버가 적는다(`POST /agent/pushes`).
//!
//! 흐름: ① 셸 열쇠 연결(`wrapper`)만 ② 인자 모양(`repo`·`branch`·`head` 셋뿐) ③ 턴 임대 ④ 줄(`merge.byScope`)에 맞은 저장소
//! ⑤ GitHub 에서 그 브랜치의 지금 head 를 읽어 보고와 같을 때만 ⑥ 서버에 적는다.
//!
//! - **기록일 뿐이다** — 실패해도 push 결과는 그대로이고, 래퍼는 출력에 `workRecorded` 만 싣는다.
//! - ⑤ 가 말하는 것은 「그 브랜치가 지금 그 head 다」까지다. 누가 올렸는지는 말하지 않는다.
//! - 시킨 일·사람은 보내지 않는다. 서버가 임대에서 읽는다.
use crate::local_merge::{gh_env, is_merge_scope};
use crate::merge::is_repo;
use crate::push::is_branch;
use crate::turn_leases::TurnLease;
use crate::turn_merge::Post;
use crate::turn_pr_status::{Out, TurnPrStatus, fail_with};
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};

/// 도구 이름. MCP 도구 목록에는 싣지 않는다 — push 래퍼만 부른다.
pub const GIT_PUSHED_TOOL: &str = "git.pushed";
pub const PUSHES_PATH: &str = "/agent/pushes";

pub fn is_git_pushed_call(req: &RunnerLinkRequest) -> bool {
    let RunnerLinkRequest::McpRequest { payload, .. } = req else {
        return false;
    };
    payload.get("method").and_then(Value::as_str) == Some("tools/call")
        && payload.pointer("/params/name").and_then(Value::as_str) == Some(GIT_PUSHED_TOOL)
}

pub(crate) fn is_sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn args_of(payload: &Value) -> Option<(String, String, String)> {
    let a = payload.pointer("/params/arguments")?.as_object()?;
    if a.len() != 3 {
        return None;
    }
    let s = |k: &str| a.get(k).and_then(Value::as_str);
    let repo = s("repo").filter(|r| is_repo(r))?.to_ascii_lowercase();
    let branch = s("branch").filter(|b| is_branch(b))?;
    let head = s("head").filter(|h| is_sha(h))?;
    Some((repo, branch.into(), head.into()))
}

fn run(
    st: &TurnPrStatus,
    agent_id: &str,
    payload: &Value,
    kind: RunnerLinkKind,
    lease: Option<&TurnLease>,
    post: Post<'_>,
) -> Out {
    let fail = |code: &str| fail_with(code, "the push was not linked to this turn's work");
    if kind != RunnerLinkKind::Wrapper {
        return fail("forbidden");
    }
    let Some((repo, branch, head)) = args_of(payload) else {
        return fail("bad_request");
    };
    let Some(lease) = lease.filter(|l| l.agent_id == agent_id) else {
        return fail("no_lease");
    };
    // `git.credential` 과 같은 줄 — 옛 기기 기본값(계정 하나)은 쓰지 않는다.
    if !(st.tokens.gh_user_for)(&repo).is_some_and(|(_, scope)| is_merge_scope(&scope)) {
        return fail("no_gh_user");
    }
    let tok = match st.tokens.token_for(&repo) {
        Ok(t) => t,
        Err(f) => return fail(f.code),
    };
    let args = [
        "api".to_string(),
        format!("repos/{repo}/git/ref/heads/{branch}"),
    ];
    let r = (st.gate.gh)(&args, &gh_env(&st.home, Some(&tok.token)));
    let seen = (r.code == 0)
        .then(|| serde_json::from_str::<Value>(&r.stdout).ok())
        .flatten();
    match seen
        .as_ref()
        .and_then(|v| v.pointer("/object/sha"))
        .and_then(Value::as_str)
    {
        Some(s) if s == head => {}
        Some(_) => return fail("head_moved"),
        None => return fail("gh_failed"),
    }
    let body = json!({
        "leaseId": lease.lease_id, "token": lease.token, "repo": repo, "branch": branch, "headSha": head,
    });
    match post(PUSHES_PATH, body.to_string()) {
        Ok((200 | 201, _)) => Ok(json!({"recorded": true})),
        Ok((s, _)) if (400..500).contains(&s) => fail("refused"),
        _ => fail("unavailable"),
    }
}

/// `git.pushed` 이면 답하고 아니면 None.
pub fn maybe_handle(
    st: &TurnPrStatus,
    agent_id: &str,
    req: &RunnerLinkRequest,
    kind: RunnerLinkKind,
    lease: Option<&TurnLease>,
    post: Post<'_>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if !is_git_pushed_call(req) {
        return None;
    }
    let RunnerLinkRequest::McpRequest { id, payload, .. } = req else {
        return None;
    };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(st, agent_id, payload, kind, lease, post)
    }))
    .unwrap_or_else(|_| fail_with("internal", "git.pushed hit an internal error"));
    if let Err(v) = &r {
        let code = v.pointer("/error/code").and_then(Value::as_str);
        log(&format!(
            "git.pushed: 적지 않음 {} agent={agent_id}",
            code.unwrap_or_default()
        ));
    }
    let (v, is_error) = match r {
        Ok(v) => (v, false),
        Err(v) => (v, true),
    };
    let mut result = json!({"content": [{"type": "text", "text": v.to_string()}]});
    if is_error {
        result["isError"] = Value::Bool(true);
    }
    Some(RunnerLinkResponse::McpResponse {
        id: id.clone(),
        messages: vec![
            json!({"jsonrpc": "2.0", "id": payload.get("id").cloned().unwrap_or(Value::Null), "result": result}),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_merge::ExecResult;
    use crate::pr_gate::{GhTokens, PrGate};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    const AGENT: &str = "11111111-2222-4333-8444-555555555555";
    const H: &str = "0123456789012345678901234567890123456789";

    fn st(remote: &str, scope: &'static str) -> TurnPrStatus {
        let ok = |s: String| ExecResult {
            code: 0,
            stdout: s,
            stderr: String::new(),
        };
        let out = json!({"object": {"sha": remote}}).to_string();
        TurnPrStatus {
            gate: PrGate {
                gh: Arc::new(move |a: &[String], _: &[(String, String)]| {
                    assert_eq!(a, ["api", "repos/o/r/git/ref/heads/feat/x"]);
                    ok(out.clone())
                }),
                now: Arc::new(|| 1),
                first_seen: Arc::new(Mutex::new(HashMap::new())),
                sleep: Arc::new(|_| {}),
            },
            tokens: GhTokens {
                exec: Arc::new(move |_: &str, _: &[String], _: &[(String, String)]| {
                    ok("tok".into())
                }),
                gh_path: "/usr/bin/gh".into(),
                home: "/h".into(),
                gh_user_for: Arc::new(move |_: &str| Some(("bot".into(), scope.into()))),
            },
            home: "/h".into(),
        }
    }

    fn call(
        st: &TurnPrStatus,
        args: Value,
        kind: RunnerLinkKind,
        leased: bool,
        status: u16,
    ) -> (Value, Vec<Value>) {
        let sent = RefCell::new(Vec::new());
        let post = |p: &str, b: String| {
            assert_eq!(p, PUSHES_PATH);
            sent.borrow_mut().push(serde_json::from_str(&b).unwrap());
            Ok((status, "{}".to_string()))
        };
        let req = serde_json::from_value(json!({"type": "mcp.request", "id": "w1", "cause": "c1",
            "payload": {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": GIT_PUSHED_TOOL, "arguments": args}}}))
        .unwrap();
        let lease = TurnLease {
            lease_id: "l1".into(),
            token: "lt".into(),
            agent_id: AGENT.into(),
        };
        let r = maybe_handle(
            st,
            AGENT,
            &req,
            kind,
            leased.then_some(&lease),
            &post,
            &|_| {},
        );
        let Some(RunnerLinkResponse::McpResponse { messages, .. }) = r else {
            panic!("답이 없다");
        };
        let text = messages[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        (serde_json::from_str(text).unwrap(), sent.into_inner())
    }

    #[test]
    fn a_push_is_reported_only_when_the_branch_has_that_head() {
        let good = json!({"repo": "O/R", "branch": "feat/x", "head": H});
        let w = RunnerLinkKind::Wrapper;
        let (v, sent) = call(&st(H, "o/*"), good.clone(), w, true, 201);
        assert_eq!(v["recorded"], true);
        assert_eq!(
            sent,
            [
                json!({"leaseId": "l1", "token": "lt", "repo": "o/r", "branch": "feat/x", "headSha": H})
            ]
        );
        let other = "f".repeat(40);
        let mut extra = good.clone();
        extra["requester"] = json!("x");
        let mut short = good.clone();
        short["head"] = json!("abc");
        for (s, args, kind, leased, code) in [
            (st(&other, "o/*"), &good, w, true, "head_moved"),
            (st(H, ""), &good, w, true, "no_gh_user"),
            (st(H, "o/*"), &good, w, false, "no_lease"),
            (
                st(H, "o/*"),
                &good,
                RunnerLinkKind::Bridge,
                true,
                "forbidden",
            ),
            (st(H, "o/*"), &extra, w, true, "bad_request"),
            (st(H, "o/*"), &short, w, true, "bad_request"),
        ] {
            let (v, sent) = call(&s, args.clone(), kind, leased, 201);
            assert_eq!(v["error"]["code"], code);
            assert!(sent.is_empty(), "{code}");
        }
        for (status, code) in [(403, "refused"), (404, "refused"), (500, "unavailable")] {
            let (v, _) = call(&st(H, "o/*"), good.clone(), w, true, status);
            assert_eq!(v["error"]["code"], code);
        }
    }
}
