//! 턴 git 자격 `git.credential` — 턴 셸의 `git push`·`git fetch` 가 머지와 **같은 줄**(`merge.byScope`)의 gh 계정을 쓰게 한다.
//!
//! 머지 래퍼는 저장소마다 고른 계정의 토큰을 쓰는데, 턴 셸의 git 은 기기의 **활성** gh 계정 토큰만 받았다(`gh auth git-credential`).
//! 그래서 줄이 가리키는 계정과 활성 계정이 다르면 push 가 403 이었고, 기기 전역의 활성 계정을 바꾸는 것 말고는 길이 없었다.
//! 전역을 바꾸면 같은 기기에서 동시에 도는 다른 턴의 계정도 같이 바뀐다.
//!
//! 흐름: 러너가 턴 env 에 git 자격 도우미 설정을 얹는다(`harkroom-runner` `turn_env::add_git_credential_env`) →
//! git 이 `harkroom-operator git-credential get` 을 부른다(`git_credential_cli`) → 그 명령이 턴 열쇠로 이 손잡이를 부른다 →
//! ① 셸 열쇠 연결(`wrapper`)만 ② 턴 임대 ③ `github.com` 의 `owner/name` ④ 머지와 같은 `GhTokens::token_for`.
//!
//! 지키는 것:
//! - **활성 gh 계정으로 넘어가지 않는다.** 줄이 없으면 `no_gh_user` 로 답하고, 그 뒤는 명령 쪽이 사람의 원래 git 설정에 맡긴다.
//! - **모델의 MCP 길(`bridge`)·hook·relay 로는 답하지 않는다** — 답에 토큰이 실리므로 도구 결과로 모델 문맥에 들어가면 안 된다.
//!   서버로도 넘기지 않는다(이 손잡이에서 끝난다).
//! - 토큰은 답에만 싣는다. 로그에는 저장소·계정 이름·거절 코드만 적는다.
use crate::merge::is_repo;
use crate::pr_gate::GhTokens;
use crate::turn_leases::TurnLease;
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};

/// 도구 이름. MCP 도구 목록에는 싣지 않는다 — 셸 명령(`git-credential`)만 부른다.
pub const GIT_CREDENTIAL_TOOL: &str = "git.credential";
/// 이 손잡이가 답하는 호스트. 줄(`owner/name`)은 github.com 의 저장소다.
pub const GIT_CREDENTIAL_HOST: &str = "github.com";

type Out = Result<Value, Value>;

fn fail(code: &str, message: &str) -> Out {
    Err(json!({"error": {"code": code, "message": message}}))
}

pub fn is_git_credential_call(req: &RunnerLinkRequest) -> bool {
    let RunnerLinkRequest::McpRequest { payload, .. } = req else {
        return false;
    };
    payload.get("method").and_then(Value::as_str) == Some("tools/call")
        && payload.get("params").is_some_and(Value::is_object)
        && payload.pointer("/params/name").and_then(Value::as_str) == Some(GIT_CREDENTIAL_TOOL)
}

/// git 이 준 `path`(`owner/name.git`, 앞뒤 `/` 가 붙을 수 있다) → 소문자 `owner/name`. 저장소 꼴이 아니면 None.
/// 세 조각 이상(`owner/name/extra`)은 받지 않는다 — 어느 저장소인지 짐작하지 않는다.
pub fn repo_of_path(path: &str) -> Option<String> {
    let p = path.trim_matches('/');
    let p = p.strip_suffix(".git").unwrap_or(p);
    (p.matches('/').count() == 1 && is_repo(p)).then(|| p.to_ascii_lowercase())
}

/// `host`·`path` 둘뿐. 호스트는 포트 없이 정확히 `github.com`(대소문자 무시).
fn args_of(payload: &Value) -> Result<String, &'static str> {
    let Some(a) = payload
        .pointer("/params/arguments")
        .and_then(Value::as_object)
    else {
        return Err("arguments are required: host, path");
    };
    if a.keys().any(|k| !matches!(k.as_str(), "host" | "path")) {
        return Err("unknown arguments");
    }
    match a.get("host").and_then(Value::as_str) {
        Some(h) if h.eq_ignore_ascii_case(GIT_CREDENTIAL_HOST) => {}
        _ => return Err("host must be github.com"),
    }
    a.get("path")
        .and_then(Value::as_str)
        .and_then(repo_of_path)
        .ok_or("path must be owner/name")
}

fn run(
    tokens: &GhTokens,
    agent_id: &str,
    payload: &Value,
    kind: RunnerLinkKind,
    lease: Option<&TurnLease>,
    log: &dyn Fn(&str),
) -> Out {
    if kind != RunnerLinkKind::Wrapper {
        return fail(
            "forbidden",
            "git.credential is only answered to the git credential helper of a turn shell",
        );
    }
    let repo = match args_of(payload) {
        Ok(r) => r,
        Err(e) => return fail("bad_request", e),
    };
    if lease.filter(|l| l.agent_id == agent_id).is_none() {
        return fail(
            "no_lease",
            "git.credential is not available in this turn (no turn lease)",
        );
    }
    // **줄(`byScope`)에 맞은 저장소만** 답한다. 옛 기기 기본값(`ghUser` 하나)은 머지에서는 PR 하나를 짚어 부를 때 쓰이지만,
    // 여기서 쓰면 턴이 닿는 모든 github.com 저장소에 그 한 계정의 토큰이 조용히 간다 — 줄 없음으로 답해 원래 도우미에 맡긴다.
    let on_a_line = (tokens.gh_user_for)(&repo)
        .is_some_and(|(_, scope)| crate::local_merge::is_merge_scope(&scope));
    let Some((login, why)) = tokens.login_for(&repo).ok().filter(|_| on_a_line) else {
        // 줄이 없는 저장소는 흔하다(턴이 닿는 모든 github 저장소가 묻는다) — 적지 않는다.
        return fail("no_gh_user", crate::turn_pr_status::message("no_gh_user"));
    };
    match tokens.token_for_login(&login, &why) {
        Ok(t) => {
            log(&format!(
                "git.credential: {repo} → {} agent={agent_id}",
                t.login
            ));
            Ok(json!({"repo": repo, "username": t.login, "password": t.token}))
        }
        Err(f) => {
            log(&format!(
                "git.credential: {repo} 거절 {} agent={agent_id}",
                f.code
            ));
            // 문구는 고정 문장으로 — 토큰 실패의 stderr·계정 이름은 싣지 않는다.
            fail(f.code, crate::turn_pr_status::message(f.code))
        }
    }
}

fn reply(req: &RunnerLinkRequest, r: Out) -> Option<RunnerLinkResponse> {
    let RunnerLinkRequest::McpRequest { id, payload, .. } = req else {
        return None;
    };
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

/// 셸 명령이 샌드박스에서 도는 턴의 거절 코드.
pub const BOXED_CODE: &str = "boxed_turn";

/// 셸 명령이 샌드박스에서 도는 턴과 장부에 없는 턴에는 자격을 주지 않는다. `boxed` 는 오퍼레이터의 장부(`TurnKeyLedger::boxed`)에서 온 값이다.
pub fn refuse_boxed(req: &RunnerLinkRequest, boxed: bool) -> Option<RunnerLinkResponse> {
    if !boxed || !is_git_credential_call(req) {
        return None;
    }
    reply(
        req,
        fail(
            BOXED_CODE,
            "git.credential is not available in a sandboxed turn or a turn that has ended",
        ),
    )
}

/// 머지 손잡이가 없는 오퍼레이터(gh 길이 없다)에서도 `git.credential` 은 **여기서 끝낸다** — 서버로 넘기지 않는다.
/// 명령 쪽은 이 답을 받아 사람의 원래 도우미에 되묻는다.
pub fn refuse_unavailable(req: &RunnerLinkRequest) -> Option<RunnerLinkResponse> {
    if !is_git_credential_call(req) {
        return None;
    }
    reply(
        req,
        fail(
            "unavailable",
            "git.credential is not available on this operator",
        ),
    )
}

/// `git.credential` 이면 답하고 아니면 None. `lease` 는 `lookup_for(runner, agent, cause)` 결과.
pub fn maybe_handle(
    tokens: &GhTokens,
    agent_id: &str,
    req: &RunnerLinkRequest,
    kind: RunnerLinkKind,
    lease: Option<&TurnLease>,
    log: &dyn Fn(&str),
) -> Option<RunnerLinkResponse> {
    if !is_git_credential_call(req) {
        return None;
    }
    let RunnerLinkRequest::McpRequest { payload, .. } = req else {
        return None;
    };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(tokens, agent_id, payload, kind, lease, log)
    }))
    .unwrap_or_else(|_| {
        log("git.credential: 실패 — 내부 오류(panic)");
        fail("internal", "git.credential hit an internal error")
    });
    reply(req, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_merge::{ExecResult, pick_merge_gh_user};
    use std::sync::{Arc, Mutex};

    const AGENT: &str = "11111111-2222-4333-8444-555555555555";
    // 시험용 가짜 값이다 — 진짜 토큰 꼴이 아니다.
    const WORK_TOKEN: &str = "tok-work-bot";
    const HOME_TOKEN: &str = "tok-home-me";

    type Calls = Arc<Mutex<Vec<String>>>;

    /// 일터 조직 둘은 `work-bot`, 개인 계정 저장소는 `home-me` — 줄은 진짜 `pick_merge_gh_user` 가 고른다.
    fn tokens() -> (GhTokens, Calls) {
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        let merge = json!({"ghUser": "legacy-user", "byScope": {
            "work-org/*": "work-bot", "work-sw/*": "work-bot", "home-me/*": "home-me", "gone-org/*": "gone-user", "broken-org/*": "broken-user"}});
        let t = GhTokens {
            exec: Arc::new(move |_f: &str, args: &[String], env: &[(String, String)]| {
                // 토큰을 꺼낼 때 물려받은 토큰·대상 변수가 끼어들 자리가 없다.
                assert!(
                    !env.iter()
                        .any(|(k, _)| matches!(k.as_str(), "GH_TOKEN" | "GH_REPO" | "GH_HOST"))
                );
                let j = args.join(" ");
                c.lock().unwrap().push(j.clone());
                let (code, out, err) = match j.as_str() {
                    "auth token -u work-bot" => (0, WORK_TOKEN, ""),
                    "auth token -u home-me" => (0, HOME_TOKEN, ""),
                    "auth token -u gone-user" => (1, "", "no oauth token found for gone-user"),
                    _ => (1, "", "boom ghp_should_never_surface"),
                };
                ExecResult {
                    code,
                    stdout: out.into(),
                    stderr: err.into(),
                }
            }),
            gh_path: "/usr/bin/gh".into(),
            home: "/h".into(),
            gh_user_for: Arc::new(move |r: &str| pick_merge_gh_user(Some(&merge), r)),
        };
        (t, calls)
    }

    fn lease() -> TurnLease {
        TurnLease {
            lease_id: "l1".into(),
            token: "lt".into(),
            agent_id: AGENT.into(),
        }
    }

    fn req(args: Value) -> RunnerLinkRequest {
        serde_json::from_value(json!({"type": "mcp.request", "id": "w1", "cause": "c1",
            "payload": {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": GIT_CREDENTIAL_TOOL, "arguments": args}}}))
        .unwrap()
    }

    /// (답 본문, isError, 로그).
    fn call_as(
        t: &GhTokens,
        args: Value,
        kind: RunnerLinkKind,
        lease: Option<&TurnLease>,
    ) -> (Value, bool, Vec<String>) {
        let logs = Mutex::new(Vec::new());
        let r = maybe_handle(t, AGENT, &req(args), kind, lease, &|l| {
            logs.lock().unwrap().push(l.to_string())
        })
        .expect("git.credential 은 여기서 끝난다");
        let RunnerLinkResponse::McpResponse { messages, .. } = r else {
            panic!("mcp.response 가 아니다");
        };
        let result = &messages[0]["result"];
        let body: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        (
            body,
            result["isError"] == json!(true),
            logs.into_inner().unwrap(),
        )
    }

    fn call(t: &GhTokens, host: &str, path: &str) -> (Value, bool, Vec<String>) {
        call_as(
            t,
            json!({"host": host, "path": path}),
            RunnerLinkKind::Wrapper,
            Some(&lease()),
        )
    }

    #[test]
    fn each_owner_gets_only_its_own_account_token() {
        let (t, calls) = tokens();
        for (path, login, token) in [
            ("work-org/app.git", "work-bot", WORK_TOKEN),
            ("Work-SW/Tools", "work-bot", WORK_TOKEN),
            ("/home-me/notes.git/", "home-me", HOME_TOKEN),
        ] {
            let (body, is_error, _) = call(&t, "github.com", path);
            assert!(!is_error, "{path}: {body}");
            assert_eq!(body["username"], login, "{path}");
            assert_eq!(body["password"], token, "{path}");
        }
        // 일터 저장소에 개인 토큰이, 개인 저장소에 일터 토큰이 간 적이 없다 — 꺼낸 계정이 줄과 하나씩 맞는다.
        assert_eq!(
            *calls.lock().unwrap(),
            [
                "auth token -u work-bot",
                "auth token -u work-bot",
                "auth token -u home-me"
            ]
        );
    }

    #[test]
    fn a_repo_without_a_line_gets_no_token_and_no_fallback_account() {
        let (t, calls) = tokens();
        // byScope 가 있으면 옛 기기 기본값(`ghUser`)도 쓰지 않는다 — 머지와 같다.
        let (body, is_error, logs) = call(&t, "github.com", "stranger/repo.git");
        assert!(is_error);
        assert_eq!(body["error"]["code"], "no_gh_user");
        assert!(body.get("password").is_none());
        assert!(calls.lock().unwrap().is_empty(), "gh 를 부르지 않는다");
        assert!(logs.is_empty(), "줄 없는 저장소는 적지 않는다");
    }

    #[test]
    fn a_line_whose_account_cannot_give_a_token_fails_without_another_account() {
        let (t, calls) = tokens();
        let (body, is_error, _) = call(&t, "github.com", "gone-org/app");
        assert!(is_error);
        assert_eq!(body["error"]["code"], "gh_user_not_logged_in");
        let (body, is_error, logs) = call(&t, "github.com", "broken-org/app");
        assert!(is_error);
        assert_eq!(body["error"]["code"], "gh_token_failed");
        // gh 의 stderr 는 답에도 로그에도 실리지 않는다.
        assert!(!body.to_string().contains("ghp_should_never_surface"));
        assert!(!logs.join("\n").contains("ghp_should_never_surface"));
        assert_eq!(
            *calls.lock().unwrap(),
            ["auth token -u gone-user", "auth token -u broken-user"]
        );
    }

    /// 옛 기기 기본값(`ghUser` 하나, byScope 없음)만 있는 기기 — 머지는 그 계정을 쓰지만 git 자격은 쓰지 않는다.
    #[test]
    fn a_device_default_account_is_never_used_for_git() {
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        let merge = json!({"ghUser": "work-bot"});
        let t = GhTokens {
            exec: Arc::new(move |_f: &str, args: &[String], _e: &[(String, String)]| {
                c.lock().unwrap().push(args.join(" "));
                ExecResult {
                    code: 0,
                    stdout: WORK_TOKEN.into(),
                    stderr: String::new(),
                }
            }),
            gh_path: "/usr/bin/gh".into(),
            home: "/h".into(),
            gh_user_for: Arc::new(move |r: &str| pick_merge_gh_user(Some(&merge), r)),
        };
        // 머지 길은 이 기기에서 그 계정을 고른다(전제 확인) — 그래서 여기서 따로 막아야 한다.
        assert_eq!(t.login_for("home-me/notes").unwrap().0, "work-bot");
        for path in ["home-me/notes", "work-org/app"] {
            let (body, is_error, logs) = call(&t, "github.com", path);
            assert!(is_error, "{path}");
            assert_eq!(body["error"]["code"], "no_gh_user", "{path}");
            assert!(body.get("password").is_none());
            assert!(logs.is_empty());
        }
        assert!(calls.lock().unwrap().is_empty(), "gh 를 부르지 않는다");
    }

    #[test]
    fn without_merge_handlers_it_still_ends_here() {
        let r = refuse_unavailable(&req(json!({"host": "github.com", "path": "home-me/notes"})))
            .expect("서버로 넘기지 않는다");
        let RunnerLinkResponse::McpResponse { messages, .. } = r else {
            panic!("mcp.response 가 아니다");
        };
        assert_eq!(messages[0]["result"]["isError"], json!(true));
        let text = messages[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("unavailable"));
        let other: RunnerLinkRequest = serde_json::from_value(json!({"type": "mcp.request", "id": "w1",
            "payload": {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "pr.status", "arguments": {}}}}))
        .unwrap();
        assert!(refuse_unavailable(&other).is_none());
    }

    #[test]
    fn only_the_turn_shell_link_is_answered() {
        let (t, calls) = tokens();
        for kind in [
            RunnerLinkKind::Bridge,
            RunnerLinkKind::Hook,
            RunnerLinkKind::Relay,
        ] {
            let (body, is_error, _) = call_as(
                &t,
                json!({"host": "github.com", "path": "home-me/notes"}),
                kind,
                Some(&lease()),
            );
            assert!(is_error, "{kind:?}");
            assert_eq!(body["error"]["code"], "forbidden", "{kind:?}");
            assert!(body.get("password").is_none());
        }
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn needs_the_lease_of_this_agent() {
        let (t, calls) = tokens();
        let args = json!({"host": "github.com", "path": "home-me/notes"});
        let (body, _, _) = call_as(&t, args.clone(), RunnerLinkKind::Wrapper, None);
        assert_eq!(body["error"]["code"], "no_lease");
        let other = TurnLease {
            agent_id: "someone-else".into(),
            ..lease()
        };
        let (body, _, _) = call_as(&t, args, RunnerLinkKind::Wrapper, Some(&other));
        assert_eq!(body["error"]["code"], "no_lease");
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn other_hosts_and_odd_paths_are_refused() {
        let (t, calls) = tokens();
        for (host, path) in [
            ("gitlab.com", "home-me/notes"),
            ("github.com:8443", "home-me/notes"),
            ("github.com.evil.example", "home-me/notes"),
            ("github.com", "home-me"),
            ("github.com", "home-me/notes/extra"),
            ("github.com", "home-me/../work-org"),
            ("github.com", ""),
        ] {
            let (body, is_error, _) = call(&t, host, path);
            assert!(is_error, "{host} {path}");
            assert_eq!(body["error"]["code"], "bad_request", "{host} {path}");
        }
        let (body, _, _) = call_as(
            &t,
            json!({"host": "github.com", "path": "home-me/notes", "username": "work-bot"}),
            RunnerLinkKind::Wrapper,
            Some(&lease()),
        );
        assert_eq!(body["error"]["code"], "bad_request");
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_log_names_the_repo_and_account_but_never_the_token() {
        let (t, _) = tokens();
        let (_, _, logs) = call(&t, "github.com", "home-me/notes");
        assert_eq!(
            logs,
            [format!(
                "git.credential: home-me/notes → home-me agent={AGENT}"
            )]
        );
        assert!(!logs.join("\n").contains(HOME_TOKEN));
    }

    #[test]
    fn other_tools_pass_through() {
        let (t, _) = tokens();
        let other: RunnerLinkRequest = serde_json::from_value(json!({"type": "mcp.request", "id": "w1",
            "payload": {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "pr.status", "arguments": {}}}}))
        .unwrap();
        assert!(maybe_handle(&t, AGENT, &other, RunnerLinkKind::Wrapper, None, &|_| {}).is_none());
    }

    #[test]
    fn repo_of_path_shapes() {
        assert_eq!(
            repo_of_path("Owner/Name.git").as_deref(),
            Some("owner/name")
        );
        assert_eq!(repo_of_path("/o/n/").as_deref(), Some("o/n"));
        assert_eq!(repo_of_path("o/n.git.git").as_deref(), Some("o/n.git"));
        for bad in ["o", "o/", "/n", "o/n/x", "o n/x", ""] {
            assert_eq!(repo_of_path(bad), None, "{bad}");
        }
    }
}
