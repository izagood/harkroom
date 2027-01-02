use super::*;
use crate::local_merge::ExecResult;
use std::sync::Mutex;

const AGENT: &str = "11111111-2222-4333-8444-555555555555";
// 시험용 가짜 값이다.
const TOKEN: &str = "tok-fake-reader";

type Calls = Arc<Mutex<Vec<String>>>;

struct Bench {
    reader: TurnGhRead,
    calls: Calls,
    asked: Mutex<Vec<Value>>,
    logs: Mutex<Vec<String>>,
}

fn done(code: i32, out: &str, err: &str) -> Done {
    Done {
        code: Some(code),
        out: out.into(),
        cut: false,
        err: err.into(),
    }
}

const ISSUE: &str = r#"{"number":5,"repository_url":"https://api.github.com/repos/Acme/Web","author_association":"OWNER"}"#;
const REPO: &str = r#"{"full_name":"Acme/Web"}"#;

/// 먼저 읽는 것에는 맞는 답을 주고, 그다음 것에는 `answer` 를 준다.
fn bench(answer: impl Fn(&Call<'_>) -> Done + Send + Sync + 'static) -> Bench {
    let calls: Calls = Arc::default();
    let c = calls.clone();
    let run: RunGh = Arc::new(move |call| {
        // 부를 때마다 빈 폴더이고, 홈과 설정도 거기다.
        assert!(std::fs::read_dir(call.dir).unwrap().next().is_none());
        let dir = call.dir.to_string_lossy();
        for k in ["HOME", "GH_CONFIG_DIR"] {
            assert!(call.env.iter().any(|(n, v)| n == k && *v == dir), "{k}");
        }
        assert!(
            call.env
                .iter()
                .all(|(k, _)| !matches!(k.as_str(), "GH_HOST" | "GH_REPO"))
        );
        let line = call.args.join(" ");
        assert!(!line.contains(TOKEN));
        c.lock().unwrap().push(line.clone());
        match line.as_str() {
            "api --method=GET repos/acme/web/issues/5" => done(0, ISSUE, ""),
            "api --method=GET repos/acme/web" => done(0, REPO, ""),
            _ => answer(call),
        }
    });
    let tokens = GhTokens {
        exec: Arc::new(|_, _, _| ExecResult {
            code: 0,
            stdout: TOKEN.into(),
            stderr: String::new(),
        }),
        gh_path: "gh".into(),
        home: "/h".into(),
        gh_user_for: Arc::new(|_| Some(("reader".into(), "acme/*".into()))),
    };
    Bench {
        reader: TurnGhRead::new(tokens, run),
        calls,
        asked: Mutex::default(),
        logs: Mutex::default(),
    }
}

fn lease() -> TurnLease {
    TurnLease {
        lease_id: "l1".into(),
        token: "lt".into(),
        agent_id: AGENT.into(),
    }
}

impl Bench {
    fn go_as(&self, line: &str, lease: Option<&TurnLease>, server: (u16, Value)) -> Out {
        let args: Vec<String> = line.split(' ').map(str::to_string).collect();
        let r = self.reader.handle(
            AGENT,
            &args,
            lease,
            &|_, body| {
                self.asked
                    .lock()
                    .unwrap()
                    .push(serde_json::from_str(&body).unwrap());
                Ok((server.0, server.1.to_string()))
            },
            &|l| self.logs.lock().unwrap().push(l.to_string()),
        );
        // 어떤 길에서도 토큰은 답과 로그에 없다.
        assert!(!format!("{r:?}{:?}", self.logs.lock().unwrap()).contains(TOKEN));
        r
    }
    fn go(&self, line: &str) -> Out {
        self.go_as(
            line,
            Some(&lease()),
            (200, json!({"allowed": true, "repo": "acme/web"})),
        )
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

fn code(r: Out) -> String {
    text(&r.unwrap_err(), "/error/code").to_string()
}

#[test]
fn nothing_runs_without_permission() {
    let b = bench(|_| unreachable!());
    assert_eq!(
        code(b.go_as("pr view 5 -R acme/web", None, (200, json!({})))),
        "no_lease"
    );
    let mut other = lease();
    other.agent_id = "someone-else".into();
    assert_eq!(
        code(b.go_as("pr view 5 -R acme/web", Some(&other), (200, json!({})))),
        "no_lease"
    );
    for (status, body, want) in [
        (
            403,
            json!({"error": {"code": "not_granted"}}),
            "not_granted",
        ),
        (
            403,
            json!({"error": {"code": "lease_invalid"}}),
            "lease_invalid",
        ),
        (500, json!({}), "unavailable"),
        (200, json!({"repo": "acme/web"}), "unavailable"),
        (
            200,
            json!({"allowed": true, "repo": "acme/other"}),
            "unavailable",
        ),
    ] {
        assert_eq!(
            code(b.go_as("pr view 5 -R acme/web", Some(&lease()), (status, body))),
            want
        );
    }
    assert_eq!(code(b.go("auth token")), "unsupported");
    assert!(b.calls().is_empty());
}

#[test]
fn the_server_is_told_what_is_read() {
    let b = bench(|_| done(0, "[]", ""));
    b.go("pr list -R acme/web --json title").unwrap();
    b.go("pr view 5 -R acme/web --json state").unwrap();
    let asked = b.asked.lock().unwrap();
    assert_eq!(asked[0]["read"], "pr.list");
    assert!(asked[0].get("number").is_none());
    assert_eq!(asked[1]["number"], 5);
}

#[test]
fn an_item_that_moved_is_not_read() {
    for first in [
        r#"{"number":5,"repository_url":"https://api.github.com/repos/acme/secret","author_association":"OWNER"}"#,
        r#"{"number":9,"repository_url":"https://api.github.com/repos/acme/web","author_association":"OWNER"}"#,
        "{}",
    ] {
        let mut b = bench(|_| unreachable!());
        b.reader.run = Arc::new(move |_| done(0, first, ""));
        assert_eq!(code(b.go("issue view 5 -R acme/web")), "moved");
    }
    let mut b = bench(|_| unreachable!());
    b.reader.run = Arc::new(|_| done(0, r#"{"full_name":"acme/other"}"#, ""));
    assert_eq!(code(b.go("run list -R acme/web")), "moved");
}

#[test]
fn who_wrote_it_comes_with_the_answer() {
    let b = bench(|_| {
        done(
            0,
            r#"{"title":"t","body":"b","comments":[{"body":"hi","author":{"login":"x"},"authorAssociation":"NONE"}]}"#,
            "",
        )
    });
    let v = b.go("pr view 5 -R acme/web --comments").unwrap();
    assert_eq!(v["associations"], json!(["NONE", "OWNER"]));
    assert!(text(&v, "/out").contains("association:\tNONE"));

    let b = bench(|_| done(0, "diff", ""));
    let v = b.go("pr diff 5 -R acme/web").unwrap();
    assert_eq!(v["associations"], json!(["OWNER"]));

    // 쓴 사람을 모르는 글이 섞이면 모른다고 적는다.
    for (line, out) in [
        ("pr list -R acme/web", "5\tt"),
        ("pr list -R acme/web --json title", r#"[{"title":"t"}]"#),
        ("run view --job 7 --log -R acme/web", "log"),
        (
            "api repos/acme/web/issues",
            r#"[{"title":"t","author_association":"SOMETHING_NEW"}]"#,
        ),
    ] {
        let b = bench(move |_| done(0, out, ""));
        assert_eq!(
            b.go(line).unwrap()["associations"],
            json!([UNKNOWN]),
            "{line}"
        );
    }
}

#[test]
fn keys_are_taken_out_of_the_answer() {
    let b = bench(|_| {
        done(
            0,
            r#"{"name":"a","download_url":"https://x/?token=K1","head":{"repo":{"temp_clone_token":"K2"}},"note":"tok-fake-reader"}"#,
            "",
        )
    });
    let v = b.go("api repos/acme/web/contents/a").unwrap();
    let out = text(&v, "/out");
    assert!(out.contains("\"name\":\"a\"") && out.contains("[redacted]"));
    assert!(!out.contains("K1") && !out.contains("K2"), "{out}");
}

#[test]
fn errors_are_codes_and_fixed_words() {
    for (err, want) in [
        ("gh: Not Found (HTTP 404) tok-fake-reader", "not_found"),
        ("HTTP 403: Resource not accessible", "no_repo_access"),
        ("API rate limit exceeded (HTTP 403)", "rate_limited"),
        ("boom /secret/path", "gh_failed"),
    ] {
        let b = bench(move |_| done(1, "", err));
        let e = b.go("pr view 5 -R acme/web").unwrap_err();
        assert_eq!(text(&e, "/error/code"), want);
        assert!(!e.to_string().contains("/secret/path"));
    }
    let b = bench(|_| Done::default());
    assert_eq!(code(b.go("pr view 5 -R acme/web")), "timed_out");
    let b = bench(|_| Done {
        cut: true,
        ..done(0, "{}", "")
    });
    assert_eq!(code(b.go("pr view 5 -R acme/web")), "too_large");
}

#[test]
fn failing_checks_are_an_answer() {
    let b = bench(|_| done(8, "build\tpending", ""));
    let v = b.go("pr checks 5 -R acme/web").unwrap();
    assert_eq!(
        (&v["exit"], text(&v, "/out")),
        (&json!(8), "build\tpending")
    );
}

#[test]
fn only_a_few_run_at_once() {
    let b = bench(|_| done(0, "x", ""));
    b.reader.busy.store(AT_ONCE, Ordering::SeqCst);
    assert_eq!(code(b.go("pr diff 5 -R acme/web")), "busy");
    b.reader.busy.store(AT_ONCE - 1, Ordering::SeqCst);
    b.go("pr diff 5 -R acme/web").unwrap();
    // 끝난 읽기는 자리를 돌려준다. 거절된 것도 마찬가지다.
    assert_eq!(b.reader.busy.load(Ordering::SeqCst), AT_ONCE - 1);
}

#[test]
fn long_output_is_read_to_the_end_and_cut() {
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    for max in [10, 70_000, 299_999] {
        assert_eq!(drain(&data[..], max, false), (data[..max].to_vec(), true));
        assert_eq!(
            drain(&data[..], max, true),
            (data[data.len() - max..].to_vec(), true)
        );
    }
    for end in [false, true] {
        assert_eq!(drain(&data[..], data.len(), end), (data.clone(), false));
    }
}

/// 진짜 프로세스가 받은 폴더에서, 받은 환경만으로 도는지.
#[cfg(unix)]
#[test]
fn the_real_runner_gives_only_what_it_was_told() {
    let dir = EmptyDir::new().unwrap();
    let at = dir.0.clone();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&at).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let env = env_in(&at, TOKEN);
    let args = ["-c", "pwd -P; env; echo oops >&2; exit 3"].map(str::to_string);
    let d = real_gh("/bin/sh".into())(&Call {
        args: &args,
        env: &env,
        dir: &at,
        keep_end: false,
    });
    let out = String::from_utf8(d.out).unwrap();
    assert_eq!((d.code, d.err.trim()), (Some(3), "oops"));
    assert_eq!(
        out.lines().next().unwrap(),
        std::fs::canonicalize(&at).unwrap().to_str().unwrap()
    );
    for l in out.lines().skip(1) {
        let k = l.split('=').next().unwrap();
        assert!(
            env.iter().any(|(n, _)| n == k) || matches!(k, "PWD" | "SHLVL" | "_" | "OLDPWD"),
            "{k}"
        );
    }
    drop(dir);
    assert!(!at.exists());
}

#[test]
fn logs_are_read_with_new_and_old_gh_and_come_without_control_characters() {
    for old in [false, true] {
        let b = bench(move |c| {
            let flag = c.args.iter().any(|a| a == "--allow-escape-sequences");
            assert!(c.keep_end);
            match (old, flag) {
                (true, true) => done(1, "", "unknown flag: --allow-escape-sequences"),
                (false, false) => done(1, "", "the response contains terminal escape sequences"),
                _ => done(
                    0,
                    "\u{1b}[36;1mok\u{1b}[0m\tdone\r\n\u{1b}[\nnext\u{7}\n",
                    "",
                ),
            }
        });
        let v = b.go("run view --job 7 --log -R acme/web").unwrap();
        assert_eq!(text(&v, "/out"), "ok\tdone\n\nnext\n");
    }
}
