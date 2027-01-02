//! `harkroom-operator git-credential <get|store|erase>` — 턴 셸의 git 이 부르는 자격 도우미.
//!
//! 러너가 턴 env 에 얹은 git 설정(`GIT_CONFIG_*`)이 `https://github.com` 의 도우미를 이 명령 하나로 바꾼다.
//! `get` 이면 git 이 준 `host`·`path` 를 오퍼레이터에 묻고(`turn_git_credential`), 줄(`merge.byScope`)이 고른 계정의 토큰을 돌려준다.
//!
//! 갈래:
//! - **줄이 고른 계정의 토큰을 받았다** → `username`·`password` 를 낸다.
//! - **줄은 있는데 그 계정 토큰을 못 꺼냈다**(로그인 풀림 등) → `quit=true` 로 끝낸다. git 은 다른 도우미도 묻지 않고 실패한다 —
//!   다른 계정으로 조용히 넘어가지 않는다.
//! - **그 밖**(줄 없는 저장소·github.com 아님·턴 밖·오퍼레이터에 못 닿음·옛 오퍼레이터) → 이 변경 전과 같게, 사람이 원래
//!   설정해 둔 도우미에 묻는다(`fallback`). 우리가 얹은 설정 세 줄만 걷어 낸 env 로 `git credential fill` 을 한 번 부른다.
//!
//! 토큰은 stdout(=git)으로만 나간다. stderr 에는 거절 코드와 저장소 이름만 적는다.
use crate::merge::{LinkEnv, ToolReply};
use crate::turn_git_credential::{GIT_CREDENTIAL_HOST, repo_of_path};
use serde_json::Value;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

/// 러너가 얹은 설정의 첫 번호(`GIT_CONFIG_KEY_<n>`) — `harkroom-runner` `turn_env::GIT_CREDENTIAL_AT_ENV` 와 같은 이름.
pub const GIT_CREDENTIAL_AT_ENV: &str = "HARKROOM_GIT_CREDENTIAL_AT";
/// 러너가 얹는 설정 줄 수 — `harkroom-runner` `turn_env::GIT_CREDENTIAL_ENTRIES` 와 같은 값.
pub const GIT_CREDENTIAL_ENTRIES: usize = 3;
/// 원래 도우미에 묻는 중이라는 표지 — 그 안에서 다시 이 명령이 불리면 아무것도 내지 않는다(돌고 돌지 않게).
const FALLBACK_GUARD_ENV: &str = "HARKROOM_GIT_CREDENTIAL_FALLBACK";
/// 오퍼레이터 한 번의 시간 제한. `gh auth token` 한 번이라 짧다.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(20);
const STDIN_MAX: u64 = 64 * 1024;

/// git 자격 입력(`key=value` 줄들)에서 값 하나. 같은 키가 여러 번이면 마지막 것(git 과 같다).
fn field<'a>(input: &'a str, key: &str) -> Option<&'a str> {
    input
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| *k == key)
        .map(|(_, v)| v)
        .next_back()
}

/// 오퍼레이터에 물을 것(`host`, `path`). https 의 github.com 저장소 꼴일 때만.
pub fn question(input: &str) -> Option<(String, String)> {
    let (proto, host, path) = (
        field(input, "protocol")?,
        field(input, "host")?,
        field(input, "path")?,
    );
    (proto == "https" && host.eq_ignore_ascii_case(GIT_CREDENTIAL_HOST))
        .then(|| repo_of_path(path))
        .flatten()
        .map(|_| (host.to_string(), path.to_string()))
}

/// 답 하나를 어떻게 끝낼지.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// git 에 줄 두 줄.
    Fill { username: String, password: String },
    /// 줄이 고른 계정이 토큰을 못 줬다 — 다른 도우미로 넘어가지 않고 끝낸다. 값은 거절 코드.
    Quit(String),
    /// 이 변경 전처럼 원래 도우미에 묻는다.
    Fallback,
}

/// 값에 줄바꿈·NUL 이 있으면 git 자격 프로토콜을 깨뜨린다(줄 주입) — 그런 답은 쓰지 않는다.
fn clean(s: &str) -> bool {
    !s.is_empty() && !s.bytes().any(|b| b == b'\n' || b == b'\r' || b == 0)
}

pub fn decide(reply: &ToolReply) -> Answer {
    let body: Value = serde_json::from_str(&reply.text).unwrap_or(Value::Null);
    if reply.ok {
        return match (
            body.get("username").and_then(Value::as_str),
            body.get("password").and_then(Value::as_str),
        ) {
            (Some(u), Some(p)) if clean(u) && clean(p) => Answer::Fill {
                username: u.to_string(),
                password: p.to_string(),
            },
            _ => Answer::Quit("bad_reply".into()),
        };
    }
    match body.pointer("/error/code").and_then(Value::as_str) {
        // 줄은 있는데 그 계정의 토큰을 못 꺼냈다.
        Some(c @ ("gh_user_not_logged_in" | "gh_token_failed")) => Answer::Quit(c.to_string()),
        // 샌드박스 턴에는 사람의 도우미도 묻지 않는다.
        Some(c @ crate::turn_git_credential::BOXED_CODE) => Answer::Quit(c.to_string()),
        // 줄 없음(`no_gh_user`)·임대 없음·연결 실패·모르는 도구(옛 오퍼레이터) — 전과 같게.
        _ => Answer::Fallback,
    }
}

/// 원래 도우미에 물을 때의 env 손질 — 우리가 얹은 설정 줄만 걷는다. 걷을 수 없으면 None(되묻지 않는다).
///
/// 러너는 `GIT_CONFIG_COUNT` 의 **끝**에 세 줄을 얹고 그 첫 번호를 `HARKROOM_GIT_CREDENTIAL_AT` 에 적는다. 그 뒤에 누가 줄을
/// 더 얹었으면(번호가 안 맞으면) 어느 줄이 우리 것인지 확신할 수 없으므로 손대지 않는다.
/// 답: (지울 이름들, 새 `GIT_CONFIG_COUNT` — 0 이면 그것도 지운다).
pub fn fallback_env(get: &dyn Fn(&str) -> Option<String>) -> Option<(Vec<String>, usize)> {
    if get(FALLBACK_GUARD_ENV).is_some() {
        return None;
    }
    let at: usize = get(GIT_CREDENTIAL_AT_ENV)?.parse().ok()?;
    let count: usize = get("GIT_CONFIG_COUNT")?.parse().ok()?;
    if count != at + GIT_CREDENTIAL_ENTRIES {
        return None;
    }
    let mut drop = Vec::new();
    for i in at..count {
        if !get(&format!("GIT_CONFIG_KEY_{i}"))?.starts_with("credential.https://github.com.") {
            return None;
        }
        drop.push(format!("GIT_CONFIG_KEY_{i}"));
        drop.push(format!("GIT_CONFIG_VALUE_{i}"));
    }
    Some((drop, at))
}

/// 사람의 원래 git 설정에 한 번 묻는다. 답이 없거나 실패면 빈 값 — git 이 평소처럼 실패한다(터미널로 묻지 않는다).
fn fallback(input: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    let Some((drop, count)) = fallback_env(get) else {
        return String::new();
    };
    let mut cmd = Command::new("git");
    cmd.args(["credential", "fill"]);
    for k in &drop {
        cmd.env_remove(k);
    }
    if count == 0 {
        cmd.env_remove("GIT_CONFIG_COUNT");
    } else {
        cmd.env("GIT_CONFIG_COUNT", count.to_string());
    }
    cmd.env_remove(GIT_CREDENTIAL_AT_ENV)
        .env(FALLBACK_GUARD_ENV, "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return String::new();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let Ok(out) = child.wait_with_output() else {
        return String::new();
    };
    if !out.status.success() {
        return String::new();
    }
    // 자격 두 줄만 넘긴다 — 나머지 칸(protocol·host·path)은 git 이 이미 안다.
    let text = String::from_utf8_lossy(&out.stdout);
    match (field(&text, "username"), field(&text, "password")) {
        (Some(u), Some(p)) if clean(u) && clean(p) => format!("username={u}\npassword={p}\n"),
        _ => String::new(),
    }
}

/// `git-credential` 전체: (stdout, stderr, 종료 코드). `ask` 는 오퍼레이터에 묻는 길(시험에서 바꾼다).
pub fn git_credential_main(
    argv: &[String],
    stdin: &mut dyn Read,
    get: &dyn Fn(&str) -> Option<String>,
    cwd: Option<String>,
    ask: &dyn Fn(&LinkEnv, Value) -> ToolReply,
    fallback: &dyn Fn(&str) -> String,
) -> (String, String, i32) {
    // 저장·지우기는 할 것이 없다 — 토큰을 어디에도 적어 두지 않는다.
    if argv.first().map(String::as_str) != Some("get") {
        return (String::new(), String::new(), 0);
    }
    let mut input = String::new();
    let _ = stdin.take(STDIN_MAX).read_to_string(&mut input);
    // 원래 도우미에 묻는 중에 다시 불렸다 — 아무것도 내지 않는다.
    if get(FALLBACK_GUARD_ENV).is_some() {
        return (String::new(), String::new(), 0);
    }
    let asked = question(&input)
        .and_then(|q| LinkEnv::from_env(get, cwd).map(|l| (q, l)))
        .map(|((host, path), link)| {
            (
                path.clone(),
                decide(&ask(&link, serde_json::json!({"host": host, "path": path}))),
            )
        });
    match asked {
        Some((_, Answer::Fill { username, password })) => (
            format!("username={username}\npassword={password}\n"),
            String::new(),
            0,
        ),
        Some((path, Answer::Quit(code))) => {
            let repo = repo_of_path(&path).unwrap_or_default();
            (
                "quit=true\n".into(),
                format!(
                    "harkroom: no git credential for {repo} ({code}) — the GitHub account set for this repository could not give a token; a person checks Settings › Agents › Permissions › PR merge\n"
                ),
                0,
            )
        }
        Some((_, Answer::Fallback)) | None => (fallback(&input), String::new(), 0),
    }
}

/// `main` 이 부르는 꼴 — 진짜 소켓과 진짜 `git credential fill`.
pub fn git_credential_entry(argv: &[String]) -> i32 {
    let get = |k: &str| std::env::var(k).ok();
    let cwd = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let (out, err, code) = git_credential_main(
        argv,
        &mut std::io::stdin().lock(),
        &get,
        cwd,
        &|link, args| {
            crate::merge::call_operator_tool(
                link,
                crate::turn_git_credential::GIT_CREDENTIAL_TOOL,
                args,
                ASK_TIMEOUT,
            )
        },
        &|input| fallback(input, &get),
    );
    if !out.is_empty() {
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(out.as_bytes());
        let _ = o.flush();
    }
    if !err.is_empty() {
        let _ = std::io::stderr().lock().write_all(err.as_bytes());
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| m.get(k).cloned()
    }

    const TURN: [(&str, &str); 4] = [
        ("HARKROOM_OPERATOR_SOCKET", "/s"),
        ("HARKROOM_RUNNER_ID", "r1"),
        ("HARKROOM_TURN_GRANT", "k"),
        ("HARKROOM_TURN_CAUSE", "c1"),
    ];

    fn ok(v: Value) -> ToolReply {
        ToolReply {
            ok: true,
            text: v.to_string(),
        }
    }
    fn err(code: &str) -> ToolReply {
        ToolReply {
            ok: false,
            text: json!({"error": {"code": code, "message": "m"}}).to_string(),
        }
    }

    /// (stdout, stderr, 오퍼레이터에 물은 것들, 원래 도우미에 물은 횟수).
    fn run(
        argv: &[&str],
        input: &str,
        vars: &[(&str, &str)],
        reply: ToolReply,
    ) -> (String, String, Vec<Value>, usize) {
        let asked = RefCell::new(Vec::new());
        let fell = RefCell::new(0usize);
        let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        let (out, e, code) = git_credential_main(
            &argv,
            &mut input.as_bytes(),
            &env(vars),
            None,
            &|_l, a| {
                asked.borrow_mut().push(a);
                reply.clone()
            },
            &|_i| {
                *fell.borrow_mut() += 1;
                "username=orig\npassword=orig-secret\n".into()
            },
        );
        assert_eq!(code, 0);
        (out, e, asked.into_inner(), fell.into_inner())
    }

    const INPUT: &str = "protocol=https\nhost=github.com\npath=home-me/notes.git\n";

    #[test]
    fn fills_from_the_operator_answer() {
        let (out, e, asked, fell) = run(
            &["get"],
            INPUT,
            &TURN,
            ok(json!({"repo": "home-me/notes", "username": "home-me", "password": "tok-home"})),
        );
        assert_eq!(out, "username=home-me\npassword=tok-home\n");
        assert_eq!(e, "");
        assert_eq!(
            asked,
            [json!({"host": "github.com", "path": "home-me/notes.git"})]
        );
        assert_eq!(fell, 0);
    }

    #[test]
    fn a_line_whose_account_failed_quits_without_asking_anyone_else() {
        for code in ["gh_user_not_logged_in", "gh_token_failed"] {
            let (out, e, _, fell) = run(&["get"], INPUT, &TURN, err(code));
            assert_eq!(out, "quit=true\n", "{code}");
            assert!(e.contains(code) && e.contains("home-me/notes"), "{e}");
            assert_eq!(fell, 0, "{code}: 다른 계정으로 넘어가지 않는다");
        }
    }

    #[test]
    fn no_line_or_no_operator_answer_falls_back_to_the_original_helpers() {
        for code in [
            "no_gh_user",
            "no_lease",
            "link_error",
            "forbidden",
            "tool_not_found",
        ] {
            let (out, _, asked, fell) = run(&["get"], INPUT, &TURN, err(code));
            assert_eq!(out, "username=orig\npassword=orig-secret\n", "{code}");
            assert_eq!((asked.len(), fell), (1, 1), "{code}");
        }
    }

    #[test]
    fn outside_a_turn_or_for_other_hosts_the_operator_is_not_asked() {
        // 턴 밖(링크 env 없음).
        let (_, _, asked, fell) = run(&["get"], INPUT, &[], ok(json!({})));
        assert_eq!((asked.len(), fell), (0, 1));
        for input in [
            "protocol=https\nhost=gitlab.com\npath=home-me/notes.git\n",
            "protocol=http\nhost=github.com\npath=home-me/notes.git\n",
            "protocol=https\nhost=github.com\n",
            "protocol=https\nhost=github.com\npath=home-me\n",
            "protocol=https\nhost=github.com.evil.example\npath=home-me/notes\n",
        ] {
            let (_, _, asked, fell) = run(&["get"], input, &TURN, ok(json!({})));
            assert_eq!((asked.len(), fell), (0, 1), "{input}");
        }
    }

    #[test]
    fn store_and_erase_do_nothing() {
        for op in ["store", "erase", "unknown"] {
            let (out, e, asked, fell) = run(&[op], INPUT, &TURN, ok(json!({})));
            assert_eq!(
                (out.as_str(), e.as_str(), asked.len(), fell),
                ("", "", 0, 0)
            );
        }
        let (out, _, asked, fell) = run(&[], INPUT, &TURN, ok(json!({})));
        assert_eq!((out.as_str(), asked.len(), fell), ("", 0, 0));
    }

    #[test]
    fn inside_the_fallback_it_answers_nothing() {
        let mut vars = TURN.to_vec();
        vars.push((FALLBACK_GUARD_ENV, "1"));
        let (out, _, asked, fell) = run(&["get"], INPUT, &vars, ok(json!({})));
        assert_eq!((out.as_str(), asked.len(), fell), ("", 0, 0));
    }

    #[test]
    fn an_answer_that_would_inject_lines_is_not_used() {
        for (u, p) in [
            ("home-me\nquit=true", "t"),
            ("home-me", "t\nhost=evil.example"),
            ("", "t"),
            ("home-me", ""),
        ] {
            assert_eq!(
                decide(&ok(json!({"username": u, "password": p}))),
                Answer::Quit("bad_reply".into())
            );
        }
        assert_eq!(decide(&ok(json!({}))), Answer::Quit("bad_reply".into()));
        assert_eq!(
            decide(&ToolReply {
                ok: false,
                text: "not json".into()
            }),
            Answer::Fallback
        );
    }

    #[test]
    fn the_last_duplicate_field_wins_like_git() {
        let input = "protocol=https\nhost=gitlab.com\nhost=github.com\npath=a/b\n";
        assert_eq!(question(input), Some(("github.com".into(), "a/b".into())));
    }

    #[test]
    fn fallback_env_strips_only_our_trailing_entries() {
        let k = "credential.https://github.com.helper";
        let ours = [
            ("HARKROOM_GIT_CREDENTIAL_AT", "1"),
            ("GIT_CONFIG_COUNT", "4"),
            ("GIT_CONFIG_KEY_0", "user.name"),
            ("GIT_CONFIG_VALUE_0", "someone"),
            ("GIT_CONFIG_KEY_1", k),
            ("GIT_CONFIG_VALUE_1", ""),
            ("GIT_CONFIG_KEY_2", k),
            ("GIT_CONFIG_VALUE_2", "!x"),
            (
                "GIT_CONFIG_KEY_3",
                "credential.https://github.com.useHttpPath",
            ),
            ("GIT_CONFIG_VALUE_3", "true"),
        ];
        let (drop, count) = fallback_env(&env(&ours)).unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            drop,
            [
                "GIT_CONFIG_KEY_1",
                "GIT_CONFIG_VALUE_1",
                "GIT_CONFIG_KEY_2",
                "GIT_CONFIG_VALUE_2",
                "GIT_CONFIG_KEY_3",
                "GIT_CONFIG_VALUE_3"
            ]
        );
        // 뒤에 누가 줄을 더 얹었다 — 어느 줄이 우리 것인지 모르니 손대지 않는다.
        let mut more = ours.to_vec();
        more[1] = ("GIT_CONFIG_COUNT", "5");
        assert!(fallback_env(&env(&more)).is_none());
        // 그 자리의 줄이 우리 것이 아니다.
        let mut other = ours.to_vec();
        other[4] = ("GIT_CONFIG_KEY_1", "core.editor");
        assert!(fallback_env(&env(&other)).is_none());
        // 표지가 없으면(러너가 얹지 않았다) 되묻지 않는다.
        assert!(fallback_env(&env(&ours[1..])).is_none());
        // 되묻는 중이면 다시 되묻지 않는다.
        let mut guarded = ours.to_vec();
        guarded.push((FALLBACK_GUARD_ENV, "1"));
        assert!(fallback_env(&env(&guarded)).is_none());
    }
}
