//! `harkroom-operator push <owner/name> <branch>` — 턴 셸의 지금 폴더(git 저장소)에서 브랜치 하나를 origin 에 올리는 래퍼.
//!
//! 왜: 에이전트가 `git -C <작업 폴더> -c include.path=<세션 임시 자격 파일> push …` 를 쳤다. 경로가 작업·세션마다 바뀌어
//! 허용 규칙(글자 그대로 맞춤)을 한 번 받아도 다음 작업에서 다시 권한 카드가 섰다. 래퍼는 명령에 경로가 없어서
//! `Bash(<operator> push:*)` 규칙 하나로 끝난다.
//!
//! 지키는 것:
//! - **저장소 범위 = 머지 줄(`merge.byScope`)** — 자격은 `git.credential`(머지와 같은 줄·같은 gh 계정)에서만 받는다.
//!   줄이 없는 저장소는 `no_gh_user` 로 끝나고 사람의 다른 자격으로 넘어가지 않는다.
//! - **자격은 래퍼가 쥔다** — 토큰은 자식 git 의 env 로만 넘기고 명령 인자·출력에 싣지 않는다.
//! - **기본 브랜치·`main`·`master` 로는 올리지 않는다.** 기본 브랜치를 못 읽으면 올리지 않는다(fail-closed).
//! - **force 는 없다** — 인자를 둘만 받고, refspec 에 `+` 를 붙이지 않는다(되감기는 원격이 거절한다).
//! - origin 이 그 저장소(github.com/<owner/name>)를 가리킬 때만 — 다른 저장소의 폴더에서 이름만 바꿔 부르지 못한다.
use crate::local_merge::ExecResult;
use crate::merge::{LinkEnv, ToolReply, call_operator_tool, is_repo};
use crate::turn_git_credential::{GIT_CREDENTIAL_HOST, GIT_CREDENTIAL_TOOL, repo_of_path};
use serde_json::{Value, json};
use std::time::Duration;

pub const USAGE: &str = "사용법: harkroom-operator push <owner/name> <branch>";
/// 자식 git 에 자격을 넘기는 env 이름(값은 env 로만 간다).
const USER_ENV: &str = "HARKROOM_PUSH_USER";
const TOKEN_ENV: &str = "HARKROOM_PUSH_TOKEN";
/// 지금 저장소의 기본 브랜치가 아니어도 막는 이름.
const ALWAYS_PROTECTED: &[&str] = &["main", "master"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushArgs {
    pub repo: String,
    pub branch: String,
}

/// 브랜치 이름 — git check-ref-format 의 보수적 부분집합. `-` 로 시작(옵션 주입)·`..`·`@{`·`.lock` 끝·`/` 앞뒤는 받지 않는다.
pub fn is_branch(s: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/');
    !s.is_empty()
        && s.len() <= 200
        && s.chars().all(ok)
        && !s.starts_with(['-', '.', '/'])
        && !s.ends_with(['/', '.'])
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("//")
        && !s.contains("/.")
        && s != "HEAD"
}

pub fn parse_push_args(argv: &[String]) -> Result<PushArgs, String> {
    let [repo, branch] = argv else {
        return Err(format!(
            "{USAGE} — 인자는 둘뿐이다(--force·-f·refspec 없음)"
        ));
    };
    if !is_repo(repo) {
        return Err(format!("저장소 이름이 아니다: {repo}"));
    }
    if !is_branch(branch) {
        return Err(format!("브랜치 이름이 아니다: {branch}"));
    }
    Ok(PushArgs {
        repo: repo.to_lowercase(),
        branch: branch.clone(),
    })
}

/// origin URL → 소문자 `owner/name`(github.com 만). https·ssh(`git@github.com:o/n.git`·`ssh://git@github.com/o/n`) 꼴.
pub fn repo_of_remote(url: &str) -> Option<String> {
    let u = url.trim();
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("ssh://"))
        .map(|r| r.rsplit_once('@').map_or(r, |(_, h)| h))
        .and_then(|r| r.split_once('/'))
        .filter(|(h, _)| h.eq_ignore_ascii_case(GIT_CREDENTIAL_HOST))
        .map(|(_, p)| p.to_string())
        .or_else(|| {
            let (h, p) = u.strip_prefix("git@")?.split_once(':')?;
            h.eq_ignore_ascii_case(GIT_CREDENTIAL_HOST)
                .then(|| p.to_string())
        })?;
    repo_of_path(&rest)
}

/// `git ls-remote --symref <url> HEAD` 출력의 `ref: refs/heads/<b>\tHEAD` → `<b>`.
pub fn default_branch_of(ls_remote: &str) -> Option<String> {
    ls_remote.lines().find_map(|l| {
        let (r, name) = l.strip_prefix("ref: ")?.split_once('\t')?;
        (name.trim() == "HEAD")
            .then(|| r.strip_prefix("refs/heads/").map(str::to_string))
            .flatten()
            .filter(|b| !b.is_empty())
    })
}

/// 자식 git 을 부르는 손잡이 — (인자, 더할 env) → 결과. 시험이 바꿔 낀다.
pub type GitExec<'a> = &'a dyn Fn(&[String], &[(String, String)]) -> ExecResult;
/// 오퍼레이터에 `git.credential` 을 묻는 손잡이.
pub type AskCred<'a> = &'a dyn Fn(Value) -> ToolReply;

fn out(pushed: bool, exit: i32, mut extra: serde_json::Map<String, Value>) -> (String, i32) {
    extra.insert("pushed".into(), json!(pushed));
    extra.insert("exit".into(), json!(exit));
    (Value::Object(extra).to_string(), exit)
}

fn err(code: &str, message: &str, exit: i32) -> (String, i32) {
    let mut m = serde_json::Map::new();
    m.insert("error".into(), json!({"code": code, "message": message}));
    out(false, exit, m)
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// git 출력 끝 몇 줄 — 토큰은 env 로만 넘겼으니 git 이 찍을 일이 없지만, 그래도 그 값이 보이면 지운다.
fn tail(text: &str, token: &str) -> String {
    let t: Vec<&str> = text.lines().rev().take(6).collect();
    let joined = t.into_iter().rev().collect::<Vec<_>>().join("\n");
    if token.is_empty() {
        joined
    } else {
        joined.replace(token, "***")
    }
}

/// 자격 도우미 설정 — 앞서 쌓인 도우미(사람의 전역 도우미·러너가 얹은 턴 도우미)를 비우고, env 의 값만 내는 도우미 하나를 둔다.
/// 값은 `$HARKROOM_PUSH_*` 이름으로만 적혀 인자에 토큰이 없다.
fn cred_args() -> Vec<String> {
    s(&[
        "-c",
        "credential.helper=",
        "-c",
        "credential.helper=!f() { test \"$1\" = get || exit 0; echo \"username=$HARKROOM_PUSH_USER\"; echo \"password=$HARKROOM_PUSH_TOKEN\"; }; f",
        "-c",
        "credential.useHttpPath=false",
    ])
}

/// 판정·실행 전부(링크·git 은 손잡이로). (출력 한 줄, 종료 코드).
pub fn run_push(a: &PushArgs, ask: AskCred<'_>, git: GitExec<'_>) -> (String, i32) {
    // ① origin 이 그 저장소인가.
    let origin = git(&s(&["remote", "get-url", "origin"]), &[]);
    if origin.code != 0 {
        return err(
            "not_a_repo",
            "지금 폴더가 origin 이 있는 git 저장소가 아니다 — 작업 폴더로 cd 한 뒤 다시 불러라",
            1,
        );
    }
    if repo_of_remote(&origin.stdout).as_deref() != Some(a.repo.as_str()) {
        return err(
            "origin_mismatch",
            &format!("지금 폴더의 origin 이 {} 가 아니다", a.repo),
            1,
        );
    }
    // ② 로컬 브랜치가 있는가.
    let local = git(
        &s(&["rev-parse", "--verify", "--quiet"])
            .into_iter()
            .chain([format!("refs/heads/{}", a.branch)])
            .collect::<Vec<_>>(),
        &[],
    );
    if local.code != 0 {
        return err(
            "no_local_branch",
            &format!("로컬 브랜치가 없다: {}", a.branch),
            1,
        );
    }
    if ALWAYS_PROTECTED.contains(&a.branch.as_str()) {
        return err(
            "protected_branch",
            &format!(
                "{} 로는 올리지 않는다 — 작업 브랜치로 올리고 PR 을 연다",
                a.branch
            ),
            1,
        );
    }
    // ③ 자격 — 머지 줄의 계정.
    let reply = ask(json!({"host": GIT_CREDENTIAL_HOST, "path": a.repo}));
    let cred: Value = serde_json::from_str(&reply.text).unwrap_or(Value::Null);
    let (Some(user), Some(token)) = (
        cred["username"].as_str().filter(|_| reply.ok),
        cred["password"].as_str().filter(|_| reply.ok),
    ) else {
        let code = cred["error"]["code"].as_str().unwrap_or("no_credential");
        let message = cred["error"]["message"]
            .as_str()
            .unwrap_or("이 저장소의 머지 줄 자격을 받지 못했다");
        return err(code, message, 1);
    };
    let env = vec![
        (USER_ENV.to_string(), user.to_string()),
        (TOKEN_ENV.to_string(), token.to_string()),
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
    ];
    let url = format!("https://{GIT_CREDENTIAL_HOST}/{}.git", a.repo);
    // ④ 기본 브랜치 — 못 읽으면 올리지 않는다.
    let mut ls = cred_args();
    ls.extend(s(&["ls-remote", "--symref"]));
    ls.push(url.clone());
    ls.push("HEAD".into());
    let ls = git(&ls, &env);
    let Some(default) = (ls.code == 0)
        .then(|| default_branch_of(&ls.stdout))
        .flatten()
    else {
        return err(
            "no_default_branch",
            "원격 기본 브랜치를 읽지 못했다 — 올리지 않았다",
            1,
        );
    };
    if a.branch == default {
        return err(
            "protected_branch",
            &format!("기본 브랜치({default})로는 올리지 않는다 — 작업 브랜치로 올리고 PR 을 연다"),
            1,
        );
    }
    // ⑤ push — `+` 없는 refspec 하나, 올리는 곳은 이 URL(pushurl 덮기), -u 로 origin/<branch> 를 잇는다.
    let mut push = cred_args();
    push.extend(["-c".to_string(), format!("remote.origin.pushurl={url}")]);
    push.extend(s(&["push", "--porcelain", "-u", "origin"]));
    push.push(format!("refs/heads/{0}:refs/heads/{0}", a.branch));
    let r = git(&push, &env);
    let mut m = serde_json::Map::new();
    m.insert("repo".into(), json!(a.repo));
    m.insert("branch".into(), json!(a.branch));
    if r.code != 0 {
        let text = format!("{}\n{}", r.stdout, r.stderr);
        let code = if text.contains("non-fast-forward") || text.contains("[rejected]") {
            "rejected_non_fast_forward"
        } else {
            "push_failed"
        };
        m.insert(
            "error".into(),
            json!({"code": code, "message": tail(&text, token)}),
        );
        return out(false, 1, m);
    }
    let head = git(
        &s(&["rev-parse"])
            .into_iter()
            .chain([format!("refs/heads/{}", a.branch)])
            .collect::<Vec<_>>(),
        &[],
    );
    if head.code == 0 {
        m.insert("head".into(), json!(head.stdout.trim()));
    }
    out(true, 0, m)
}

/// 진짜 git 손잡이 — 러너가 얹은 git 설정 env(`GIT_CONFIG_*`)는 걷어 낸다(그 도우미가 우리 도우미 앞에 서지 않게).
pub fn system_git(args: &[String], env: &[(String, String)]) -> ExecResult {
    let mut c = std::process::Command::new("git");
    c.args(args).stdin(std::process::Stdio::null());
    for (k, _) in std::env::vars() {
        if k.starts_with("GIT_CONFIG_") || k == "GIT_CONFIG_COUNT" {
            c.env_remove(&k);
        }
    }
    for (k, v) in env {
        c.env(k, v);
    }
    match c.output() {
        Ok(o) => ExecResult {
            code: o.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        },
        Err(e) => ExecResult {
            code: 127,
            stdout: String::new(),
            stderr: format!("git 을 실행하지 못했다: {e}"),
        },
    }
}

/// `push` 진입점: (출력 한 줄, 종료 코드).
pub fn push_main(argv: &[String], link: Option<LinkEnv>, timeout: Duration) -> (String, i32) {
    let a = match parse_push_args(argv) {
        Ok(a) => a,
        Err(m) => return err("bad_request", &m, 2),
    };
    let Some(link) = link else {
        return err(
            "not_in_turn",
            "the wrapper only runs inside a runner-launched turn shell",
            2,
        );
    };
    let ask = |args: Value| call_operator_tool(&link, GIT_CREDENTIAL_TOOL, args, timeout);
    run_push(&a, &ask, &system_git)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    // 시험용 가짜 값이다.
    const TOKEN: &str = "tok-fake-push";

    #[test]
    fn args_are_two_and_no_force() {
        assert_eq!(
            parse_push_args(&v(&["Home-Me/Notes", "feat/x"])).unwrap(),
            PushArgs {
                repo: "home-me/notes".into(),
                branch: "feat/x".into()
            }
        );
        for bad in [
            v(&["a/b"]),
            v(&["a/b", "feat/x", "--force"]),
            v(&["a/b", "--force"]),
            v(&["a/b", "-f"]),
            v(&["a/b", "+feat/x"]),
            v(&["a/b", "feat/x:main"]),
            v(&["a/b", "a..b"]),
            v(&["a/b", "HEAD"]),
            v(&["ab", "feat/x"]),
        ] {
            assert!(parse_push_args(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn remote_forms() {
        for u in [
            "https://github.com/Home-Me/notes.git",
            "https://x-access-token@github.com/home-me/notes",
            "git@github.com:home-me/notes.git",
            "ssh://git@github.com/home-me/notes.git\n",
        ] {
            assert_eq!(repo_of_remote(u).as_deref(), Some("home-me/notes"), "{u}");
        }
        assert_eq!(repo_of_remote("https://gitlab.com/home-me/notes"), None);
        assert_eq!(repo_of_remote("/local/path"), None);
    }

    #[test]
    fn default_branch_parse() {
        assert_eq!(
            default_branch_of("ref: refs/heads/trunk\tHEAD\nabc\tHEAD\n").as_deref(),
            Some("trunk")
        );
        assert_eq!(default_branch_of("abc\tHEAD\n"), None);
    }

    type Call = (Vec<String>, Vec<(String, String)>);

    struct World {
        origin: &'static str,
        default: &'static str,
        push_code: i32,
        push_err: &'static str,
        calls: RefCell<Vec<Call>>,
        asks: RefCell<Vec<Value>>,
        cred: ToolReply,
    }

    impl World {
        fn new() -> Self {
            World {
                origin: "git@github.com:home-me/notes.git",
                default: "main",
                push_code: 0,
                push_err: "",
                calls: RefCell::new(Vec::new()),
                asks: RefCell::new(Vec::new()),
                cred: ToolReply {
                    ok: true,
                    text:
                        json!({"repo": "home-me/notes", "username": "home-me", "password": TOKEN})
                            .to_string(),
                },
            }
        }
        fn run(&self, branch: &str) -> (Value, i32) {
            let git = |args: &[String], env: &[(String, String)]| {
                self.calls.borrow_mut().push((args.to_vec(), env.to_vec()));
                let j = args.join(" ");
                let ok = |o: &str| ExecResult {
                    code: 0,
                    stdout: o.into(),
                    stderr: String::new(),
                };
                if j == "remote get-url origin" {
                    ok(self.origin)
                } else if j.starts_with("rev-parse") {
                    ok("0123456789012345678901234567890123456789\n")
                } else if j.contains("ls-remote") {
                    ok(&format!(
                        "ref: refs/heads/{}\tHEAD\nabc\tHEAD\n",
                        self.default
                    ))
                } else if j.contains(" push ") {
                    ExecResult {
                        code: self.push_code,
                        stdout: String::new(),
                        stderr: self.push_err.into(),
                    }
                } else {
                    panic!("예상 밖 git 호출: {j}")
                }
            };
            let ask = |a: Value| {
                self.asks.borrow_mut().push(a);
                self.cred.clone()
            };
            let a = parse_push_args(&v(&["home-me/notes", branch])).unwrap();
            let (line, exit) = run_push(&a, &ask, &git);
            (serde_json::from_str(&line).unwrap(), exit)
        }
        fn push_call(&self) -> Option<Call> {
            self.calls
                .borrow()
                .iter()
                .find(|(a, _)| a.contains(&"push".to_string()))
                .cloned()
        }
    }

    #[test]
    fn happy_push_uses_line_credential_via_env_only() {
        let w = World::new();
        let (out, exit) = w.run("feat/x");
        assert_eq!(exit, 0, "{out}");
        assert_eq!(out["pushed"], true);
        assert_eq!(out["head"], "0123456789012345678901234567890123456789");
        assert_eq!(
            *w.asks.borrow(),
            [json!({"host": "github.com", "path": "home-me/notes"})]
        );
        let (args, env) = w.push_call().unwrap();
        // 토큰은 인자에 없고 env 로만 간다. refspec 에 + 가 없고 --force 도 없다.
        assert!(!args.join(" ").contains(TOKEN));
        assert!(env.contains(&(TOKEN_ENV.into(), TOKEN.into())));
        assert!(args.contains(&"refs/heads/feat/x:refs/heads/feat/x".to_string()));
        assert!(
            !args
                .iter()
                .any(|a| a.starts_with('+') || a.contains("force") || a == "-f")
        );
        assert!(
            args.contains(
                &"remote.origin.pushurl=https://github.com/home-me/notes.git".to_string()
            )
        );
        assert!(!out.to_string().contains(TOKEN));
    }

    #[test]
    fn default_and_main_are_refused_before_pushing() {
        let w = World::new();
        let (out, exit) = w.run("main");
        assert_eq!(
            (exit, out["error"]["code"].as_str()),
            (1, Some("protected_branch"))
        );
        assert!(w.asks.borrow().is_empty(), "main 은 자격도 묻지 않는다");
        let mut w = World::new();
        w.default = "trunk";
        let (out, _) = w.run("trunk");
        assert_eq!(out["error"]["code"], "protected_branch");
        assert!(w.push_call().is_none());
        assert_eq!(out["pushed"], false);
    }

    #[test]
    fn no_line_means_no_push() {
        let mut w = World::new();
        w.cred = ToolReply {
            ok: false,
            text: json!({"error": {"code": "no_gh_user", "message": "no line"}}).to_string(),
        };
        let (out, exit) = w.run("feat/x");
        assert_eq!(
            (exit, out["error"]["code"].as_str()),
            (1, Some("no_gh_user"))
        );
        assert!(w.push_call().is_none());
        assert!(
            w.calls
                .borrow()
                .iter()
                .all(|(a, _)| !a.join(" ").contains("ls-remote"))
        );
    }

    #[test]
    fn origin_must_be_that_repo() {
        let mut w = World::new();
        w.origin = "https://github.com/other/repo.git";
        let (out, _) = w.run("feat/x");
        assert_eq!(out["error"]["code"], "origin_mismatch");
        assert!(w.asks.borrow().is_empty());
    }

    #[test]
    fn unreadable_default_branch_is_fail_closed() {
        let mut w = World::new();
        w.default = "";
        // `ref: refs/heads/\tHEAD` 는 빈 이름 — 기본 브랜치로 보지 않고 막는다.
        let (out, _) = w.run("feat/x");
        assert_eq!(out["pushed"], false);
        assert_eq!(out["error"]["code"], "no_default_branch");
        assert!(w.push_call().is_none());
    }

    #[test]
    fn non_fast_forward_is_reported_and_token_masked() {
        let mut w = World::new();
        w.push_code = 1;
        w.push_err = " ! [rejected] feat/x -> feat/x (non-fast-forward)\nerror: tok-fake-push";
        let (out, exit) = w.run("feat/x");
        assert_eq!(exit, 1);
        assert_eq!(out["error"]["code"], "rejected_non_fast_forward");
        assert!(!out.to_string().contains(TOKEN));
    }

    #[test]
    fn outside_a_turn_or_bad_args() {
        let (l, e) = push_main(&v(&["a/b", "feat/x"]), None, Duration::from_secs(1));
        assert_eq!(e, 2);
        assert!(l.contains("not_in_turn"));
        let (l, e) = push_main(
            &v(&["a/b", "feat/x", "--force"]),
            None,
            Duration::from_secs(1),
        );
        assert_eq!(e, 2);
        assert!(l.contains("bad_request"));
    }
}
