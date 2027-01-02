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
//! - **저장소 설정·훅 격리** — 작업 폴더의 저장소 설정은 허용 목록 안의 키만 받고(밖이면 `unsafe_repo_config`),
//!   훅은 돌지 않으며, 시스템·전역 설정과 물려받은 `GIT_*` env 는 읽지 않는다. 자격 도우미는 https://github.com 에만 답한다.
//! - **부분·sparse 복제에서도 올린다** — 다만 빠진 객체를 스스로 더 받지 않고, 접속은 https 만 쓴다. 올리는 데 필요한 객체가
//!   모자라면 `fetch_origin_first` 로 끝난다(`git fetch origin` 뒤 다시).
use crate::local_merge::ExecResult;
use crate::merge::{LinkEnv, ToolReply, call_operator_tool, is_repo};
use crate::turn_git_credential::{GIT_CREDENTIAL_HOST, GIT_CREDENTIAL_TOOL, repo_of_path};
use serde_json::{Value, json};
use std::time::Duration;

pub const USAGE: &str = "사용법: harkroom-operator push <owner/name> <branch>";
/// 자식 git 에 자격을 넘기는 env 이름(값은 env 로만 간다).
pub(crate) const USER_ENV: &str = "HARKROOM_PUSH_USER";
pub(crate) const TOKEN_ENV: &str = "HARKROOM_PUSH_TOKEN";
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
/// 주소 해석은 엄격하게 — 끝 줄바꿈 하나만 떼고, 아는 꼴이 아니면 모두 `None`.
pub fn repo_of_remote(url: &str) -> Option<String> {
    let u = url.strip_suffix('\n').unwrap_or(url);
    let odd = |c: char| matches!(c, '?' | '#' | '\\') || c.is_whitespace() || c.is_control();
    if u.contains(odd) {
        return None;
    }
    let (host, path) = if let Some(rest) = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("ssh://"))
    {
        let (authority, path) = rest.split_once('/')?;
        (
            authority.split_once('@').map_or(authority, |(_, h)| h),
            path,
        )
    } else {
        u.strip_prefix("git@")?.split_once(':')?
    };
    host.eq_ignore_ascii_case(GIT_CREDENTIAL_HOST)
        .then(|| repo_of_path(path))
        .flatten()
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

/// 자식 git 이 훅을 찾는 곳 — 디렉터리가 될 수 없는 경로라 어떤 훅도 놓일 수 없다(만들 폴더도, 그 사이 끼어들 틈도 없다).
const NO_HOOKS: &str = "core.hooksPath=/dev/null";
/// 설정 검사 뒤의 모든 git 에 주는 설정 — 훅 없음, 접속은 https 만.
const GUARD_ARGS: &[&str] = &[
    "-c",
    NO_HOOKS,
    "-c",
    "protocol.allow=never",
    "-c",
    "protocol.https.allow=always",
];
/// 로컬만 읽는 호출에 더 주는 env — 어떤 접속도 하지 않는다. `ls-remote`·`push` 에는 주지 않는다.
const NO_PROTOCOL: (&str, &str) = ("GIT_ALLOW_PROTOCOL", "none");
/// 부분 복제가 남기는 키(값은 받는 방식일 뿐이고, 더 받기는 `GIT_NO_LAZY_FETCH` 로 끈다).
const PROMISOR_KEY: &str = "remote.origin.promisor";
const PARTIAL_FILTER_KEY: &str = "remote.origin.partialclonefilter";

/// 작업 폴더의 저장소 설정(local·worktree 범위)에 있어도 되는 키. 실행·URL 바꾸기·프록시·자격과 무관한 것만 둔다.
const SAFE_KEYS: &[&str] = &[
    "core.repositoryformatversion",
    "core.filemode",
    "core.bare",
    "core.logallrefupdates",
    "core.ignorecase",
    "core.precomposeunicode",
    "core.sparsecheckout",
    "core.sparsecheckoutcone",
    "remote.origin.url",
    "remote.origin.fetch",
    "extensions.worktreeconfig",
    "user.name",
    "user.email",
    "push.autosetupremote",
];
/// `branch.<이름>.<이것>` 꼴로 있어도 되는 끝.
const SAFE_BRANCH_KEYS: &[&str] = &["remote", "merge", "base", "description"];

/// `git config --list --show-scope -z` 출력 → 허용 목록 밖의 (범위, 키). 값에 줄바꿈이 있어도 `-z` 라 줄을 지어낼 수 없다.
/// local·worktree 밖의 범위가 보이면(전역·시스템은 꺼 두었고 명령 범위 env 는 걷었으니 나올 일이 없다) 그것도 밖으로 본다.
pub fn unsafe_config_keys(list_z: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let mut it = list_z.split('\0');
    while let Some(scope) = it.next() {
        if scope.is_empty() {
            continue;
        }
        let Some(kv) = it.next() else {
            bad.push(format!("{scope}\t?"));
            break;
        };
        let key = kv.split_once('\n').map_or(kv, |(k, _)| k);
        let lower = key.to_ascii_lowercase();
        let branch_ok = lower.strip_prefix("branch.").is_some_and(|rest| {
            rest.rsplit_once('.')
                .is_some_and(|(name, k)| !name.is_empty() && SAFE_BRANCH_KEYS.contains(&k))
        });
        // remote 의 부분 이름은 대소문자를 가린다 — `remote.origin.*` 만.
        let remote_ok = matches!(
            key,
            "remote.origin.url" | "remote.origin.fetch" | PROMISOR_KEY | PARTIAL_FILTER_KEY
        );
        let other_ok = !lower.starts_with("remote.") && SAFE_KEYS.contains(&lower.as_str());
        let scope_ok = matches!(scope, "local" | "worktree");
        if !(scope_ok && (branch_ok || remote_ok || other_ok)) {
            bad.push(format!("{scope}\t{key}"));
        }
    }
    bad
}

/// 부분 복제인가 — 같은 출력에서 `remote.origin` 의 부분 복제 키가 하나라도 있는지.
fn is_partial_clone(list_z: &str) -> bool {
    list_z.split('\0').any(|kv| {
        let key = kv.split_once('\n').map_or(kv, |(k, _)| k);
        matches!(key, PROMISOR_KEY | PARTIAL_FILTER_KEY)
    })
}

/// 부분 복제에서 올릴 묶음을 만들 객체가 모자라 git 이 멈췄는가(자식 git 은 `LC_ALL=C` 라 문구가 번역되지 않는다).
fn lacks_objects(text: &str) -> bool {
    [
        "from promisor remote",
        "lazy fetching disabled",
        "bad tree object",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// 자격 도우미 본문 — git 이 넘긴 `host`·`protocol` 이 주어진 것과 같을 때만 env 의 값을 낸다.
fn helper_script(protocol: &str, host: &str) -> String {
    format!(
        "!f() {{ test \"$1\" = get || exit 0; h=; p=; \
         while IFS= read -r l && test -n \"$l\"; do case \"$l\" in host=*) h=\"${{l#host=}}\";; protocol=*) p=\"${{l#protocol=}}\";; esac; done; \
         test \"$h\" = {host} && test \"$p\" = {protocol} || exit 0; \
         echo \"username=$HARKROOM_PUSH_USER\"; echo \"password=$HARKROOM_PUSH_TOKEN\"; }}; f"
    )
}

/// 자격 도우미 설정 — 쌓인 도우미를 비우고, `https://github.com` 에만 묶인 도우미 하나를 둔다.
/// 값은 `$HARKROOM_PUSH_*` 이름으로만 적혀 인자에 토큰이 없다.
fn cred_args() -> Vec<String> {
    cred_args_for("https", GIT_CREDENTIAL_HOST)
}

/// [`cred_args`] 를 다른 호스트로. `protocol`·`host` 는 하크룸이 정한 값만 준다 — 셸 글에 그대로 들어간다.
pub(crate) fn cred_args_for(protocol: &str, host: &str) -> Vec<String> {
    let key = format!("credential.{protocol}://{host}.helper");
    vec![
        "-c".into(),
        "credential.helper=".into(),
        "-c".into(),
        format!("{key}="),
        "-c".into(),
        format!("{key}={}", helper_script(protocol, host)),
        "-c".into(),
        "credential.useHttpPath=false".into(),
    ]
}

/// 판정·실행 전부(링크·git 은 손잡이로). (출력 한 줄, 종료 코드).
pub fn run_push(a: &PushArgs, ask: AskCred<'_>, raw_git: GitExec<'_>) -> (String, i32) {
    // ⓪ 저장소 설정 — 허용 목록 밖의 키(훅 경로·URL 바꾸기·프록시·자격·fsmonitor 등)가 있으면 아무것도 돌리지 않는다.
    let offline = [(NO_PROTOCOL.0.to_string(), NO_PROTOCOL.1.to_string())];
    let cfg = raw_git(&s(&["config", "--list", "--show-scope", "-z"]), &offline);
    if cfg.code != 0 {
        return err(
            "unsafe_repo_config",
            "저장소 설정을 읽지 못했다 — 올리지 않았다",
            1,
        );
    }
    let bad = unsafe_config_keys(&cfg.stdout);
    if !bad.is_empty() {
        let mut m = serde_json::Map::new();
        m.insert(
            "error".into(),
            json!({"code": "unsafe_repo_config", "message": "작업 폴더의 저장소 설정에 허용 목록 밖의 키가 있다 — 저장소 설정은 고치지 말고, 일반 복제를 새로 받아 커밋을 그대로(git fetch 로) 가져온 뒤 거기서 다시 올린다", "keys": bad}),
        );
        return out(false, 1, m);
    }
    // 이 뒤의 git 은 모두 훅 없이, https 접속만으로 돈다.
    let git = |args: &[String], env: &[(String, String)]| {
        let mut full = s(GUARD_ARGS);
        full.extend_from_slice(args);
        raw_git(&full, env)
    };
    // ① origin 이 그 저장소인가.
    let origin = git(&s(&["remote", "get-url", "origin"]), &offline);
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
        &offline,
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
    push.extend(s(&["push", "--porcelain", "--no-verify", "-u", "origin"]));
    push.push(format!("refs/heads/{0}:refs/heads/{0}", a.branch));
    let r = git(&push, &env);
    let mut m = serde_json::Map::new();
    m.insert("repo".into(), json!(a.repo));
    m.insert("branch".into(), json!(a.branch));
    if r.code != 0 {
        let text = format!("{}\n{}", r.stdout, r.stderr);
        let (code, message) = if text.contains("non-fast-forward") || text.contains("[rejected]") {
            ("rejected_non_fast_forward", tail(&text, token))
        } else if is_partial_clone(&cfg.stdout) && lacks_objects(&text) {
            (
                "fetch_origin_first",
                format!(
                    "부분 복제에 올리는 데 필요한 객체가 모자란다(복제한 뒤 원격이 앞서간 경우) — `git fetch origin` 뒤 같은 명령을 다시 부른다\n{}",
                    tail(&text, token)
                ),
            )
        } else {
            ("push_failed", tail(&text, token))
        };
        m.insert("error".into(), json!({"code": code, "message": message}));
        return out(false, 1, m);
    }
    let head = git(
        &s(&["rev-parse"])
            .into_iter()
            .chain([format!("refs/heads/{}", a.branch)])
            .collect::<Vec<_>>(),
        &offline,
    );
    if head.code == 0 {
        m.insert("head".into(), json!(head.stdout.trim()));
    }
    // `--porcelain` 의 `=` 줄 — 원격이 이미 그 head 라 이번에 올린 것이 없다.
    if r.stdout.lines().any(|l| l.starts_with("=\t")) {
        m.insert("upToDate".into(), json!(true));
    }
    out(true, 0, m)
}

/// 올린 것이 있으면 오퍼레이터에 알려 이 턴의 일과 잇는다(`git.pushed`). push 결과는 바꾸지 않고 `workRecorded` 만 더한다.
pub fn report_pushed(done: (String, i32), report: AskCred<'_>) -> (String, i32) {
    let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(&done.0) else {
        return done;
    };
    let pushed = m.get("pushed") == Some(&Value::Bool(true)) && !m.contains_key("upToDate");
    let (true, Some(head)) = (pushed, m.get("head").cloned()) else {
        return done;
    };
    let r = report(json!({"repo": m["repo"], "branch": m["branch"], "head": head}));
    let ok =
        r.ok && serde_json::from_str::<Value>(&r.text).is_ok_and(|v| v["recorded"] == json!(true));
    m.insert("workRecorded".into(), json!(ok));
    (Value::Object(m).to_string(), done.1)
}

/// 진짜 git 손잡이 — 턴 셸에서 물려받은 `GIT_*` env(러너가 얹은 설정·도우미, 그 밖의 git 동작 바꾸기)는 모두 걷고,
/// 시스템·사람 전역 설정을 끈다. 빠진 객체를 스스로 더 받지 않는다(`GIT_NO_LAZY_FETCH`). 남는 설정은 작업 폴더의 저장소 설정(위 허용 목록으로 거른 것)과 래퍼가 준 `-c` 뿐이다.
pub fn system_git(args: &[String], env: &[(String, String)]) -> ExecResult {
    system_git_in(None, args, env)
}

fn system_git_in(
    dir: Option<&std::path::Path>,
    args: &[String],
    env: &[(String, String)],
) -> ExecResult {
    let mut c = std::process::Command::new("git");
    if let Some(d) = dir {
        c.current_dir(d);
    }
    c.args(args).stdin(std::process::Stdio::null());
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            c.env_remove(&k);
        }
    }
    c.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0");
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
    let report = |args: Value| {
        call_operator_tool(
            &link,
            crate::turn_git_pushed::GIT_PUSHED_TOOL,
            args,
            timeout,
        )
    };
    report_pushed(run_push(&a, &ask, &system_git), &report)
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

    const ODD_ORIGINS: &[&str] = &[
        "https://other.example/x@github.com/home-me/notes.git",
        "https://other.example?x@github.com/home-me/notes.git",
        "https://other.example#x@github.com/home-me/notes.git",
        "https://other.example\\x@github.com/home-me/notes.git",
        "ssh://other.example/x@github.com/home-me/notes.git",
        "https://a@other.example@github.com/home-me/notes.git",
        "https://github.com:8443/home-me/notes.git",
        "https://github.com/home-me/notes.git?x",
        "https://github.com/home-me/notes.git#x",
        "https://github.com/home-me/no tes.git",
        " https://github.com/home-me/notes.git",
        "https://github.com/home-me/notes.git\n\n",
        "https://github.com/home-me/notes.git\t",
        "https://github.com\0/home-me/notes.git",
        "http://github.com/home-me/notes.git",
        "ext::sh -c x@github.com/home-me/notes.git",
        "git@other.example:x@github.com:home-me/notes.git",
    ];

    #[test]
    fn remote_address_is_read_strictly() {
        for u in ODD_ORIGINS {
            assert_eq!(repo_of_remote(u), None, "{u:?}");
            let mut w = World::new();
            w.origin = u;
            let (out, _) = w.run("feat/x");
            assert_eq!(out["error"]["code"], "origin_mismatch", "{u:?}");
            assert!(w.asks.borrow().is_empty(), "{u:?}");
        }
    }

    #[test]
    fn only_a_real_push_is_reported_and_the_result_stays() {
        let sent = RefCell::new(Vec::new());
        let reply = |ok: bool| {
            let sent = &sent;
            move |v: Value| {
                sent.borrow_mut().push(v);
                ToolReply {
                    ok,
                    text: json!({"recorded": ok}).to_string(),
                }
            }
        };
        let done = json!({"pushed": true, "exit": 0, "repo": "o/r", "branch": "b", "head": "h"});
        for ok in [true, false] {
            let (o, code) = report_pushed((done.to_string(), 0), &reply(ok));
            let mut want = done.clone();
            want["workRecorded"] = json!(ok);
            assert_eq!(serde_json::from_str::<Value>(&o).unwrap(), want);
            assert_eq!(code, 0);
        }
        assert_eq!(
            sent.borrow()[0],
            json!({"repo": "o/r", "branch": "b", "head": "h"})
        );
        sent.borrow_mut().clear();
        let mut same = done.clone();
        same["upToDate"] = json!(true);
        for (v, code) in [
            (same, 0),
            (json!({"pushed": false, "exit": 1, "error": {}}), 1),
        ] {
            let before = (v.to_string(), code);
            assert_eq!(report_pushed(before.clone(), &reply(true)), before);
        }
        assert!(sent.borrow().is_empty());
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
        config: &'static str,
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
                config: "local\0core.bare\nfalse\0local\0remote.origin.url\nx\0",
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
                if j.starts_with("config --list") {
                    ok(self.config)
                } else if !j.starts_with(
                    "-c core.hooksPath=/dev/null -c protocol.allow=never -c protocol.https.allow=always ",
                ) {
                    panic!("격리 없이 부른 git: {j}")
                } else if j.ends_with("remote get-url origin") {
                    ok(self.origin)
                } else if j.contains(" rev-parse ") {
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
        assert!(args.contains(&"--no-verify".to_string()));
    }

    #[test]
    fn only_the_two_remote_calls_may_connect() {
        let w = World::new();
        assert_eq!(w.run("feat/x").1, 0);
        let calls = w.calls.borrow();
        let remote = |a: &[String]| a.iter().any(|x| x == "ls-remote" || x == "push");
        assert_eq!(calls.iter().filter(|(a, _)| remote(a)).count(), 2);
        assert!(calls.len() > 2);
        for (args, env) in calls.iter() {
            let shut = env.contains(&(NO_PROTOCOL.0.into(), NO_PROTOCOL.1.into()));
            assert_eq!(shut, !remote(args), "{args:?}");
        }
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
    fn missing_objects_get_their_own_code_only_in_partial_clones() {
        let partial = "local\0remote.origin.url\nx\0local\0remote.origin.promisor\ntrue\0\
                       local\0remote.origin.partialclonefilter\nblob:none\0";
        for (config, push_err, code) in [
            (
                partial,
                "fatal: could not fetch 0123 from promisor remote",
                "fetch_origin_first",
            ),
            (partial, "fatal: bad tree object 0123", "fetch_origin_first"),
            (partial, "fatal: unable to access", "push_failed"),
            (
                partial,
                " ! [rejected] feat/x -> feat/x (fetch first)",
                "rejected_non_fast_forward",
            ),
            (
                "local\0core.bare\nfalse\0",
                "fatal: bad tree object 0123",
                "push_failed",
            ),
        ] {
            let mut w = World::new();
            (w.config, w.push_code, w.push_err) = (config, 1, push_err);
            let (out, exit) = w.run("feat/x");
            assert_eq!(
                (exit, out["error"]["code"].as_str()),
                (1, Some(code)),
                "{out}"
            );
            let hint = out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("git fetch origin");
            assert_eq!(hint, code == "fetch_origin_first", "{out}");
        }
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

    #[test]
    fn config_allowlist() {
        let ok = "local\0core.repositoryformatversion\n0\0local\0remote.origin.url\nhttps://github.com/a/b\0\
                  local\0branch.feat/x.y.remote\norigin\0local\0branch.f.merge\nrefs/heads/f\0local\0user.email\nx\0\
                  worktree\0extensions.worktreeConfig\ntrue\0local\0core.bare\0\
                  local\0remote.origin.promisor\ntrue\0local\0remote.origin.partialclonefilter\nblob:none\0\
                  worktree\0core.sparsecheckout\ntrue\0worktree\0core.sparsecheckoutcone\ntrue\0";
        assert!(
            unsafe_config_keys(ok).is_empty(),
            "{:?}",
            unsafe_config_keys(ok)
        );
        for bad in [
            "local\0core.hooksPath\n.githooks\0",
            "local\0url.https://evil.example/.insteadof\nhttps://github.com/\0",
            "local\0http.proxy\nhttp://evil\0",
            "local\0core.fsmonitor\nx\0",
            "local\0credential.helper\nx\0",
            "local\0include.path\nx\0",
            "local\0remote.origin.pushurl\nx\0",
            "local\0remote.ORIGIN.url\nx\0",
            "local\0remote.evil.url\nx\0",
            "local\0remote.evil.promisor\ntrue\0",
            "local\0remote.ORIGIN.promisor\ntrue\0",
            "local\0remote.origin.Promisor\ntrue\0",
            "local\0remote.evil.partialclonefilter\nblob:none\0",
            "local\0remote.origin.uploadpack\nx\0",
            "local\0remote.origin.vcs\nx\0",
            "local\0extensions.partialclone\norigin\0",
            "local\0index.sparse\ntrue\0",
            "local\0protocol.allow\nalways\0",
            "local\0branch.x.pushremote\nevil\0",
            "command\0user.name\nx\0",
            "global\0core.bare\nfalse\0",
            // 값 안의 줄바꿈으로 허용 줄을 지어내도 키는 첫 줄만 본다.
            "local\0core.sshcommand\nx\nlocal\0core.bare\0",
        ] {
            assert!(!unsafe_config_keys(bad).is_empty(), "{bad:?}");
        }
    }

    // ── 진짜 git 으로 보는 시험(네트워크 없음) ──

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "hk-push-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn sh_git(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
        let o = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o
    }

    #[cfg(unix)]
    /// 작업 저장소(origin=github.com/home-me/notes, 브랜치 feat/x 커밋 하나)와 받는 쪽 빈 bare 저장소.
    fn repos() -> (std::path::PathBuf, std::path::PathBuf) {
        let root = tmpdir("r");
        let (work, bare) = (root.join("work"), root.join("remote.git"));
        std::fs::create_dir_all(&work).unwrap();
        sh_git(&root, &["init", "-q", "--bare", "remote.git"]);
        sh_git(&work, &["init", "-q", "-b", "main"]);
        sh_git(
            &work,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/home-me/notes.git",
            ],
        );
        sh_git(&work, &["checkout", "-q", "-b", "feat/x"]);
        sh_git(
            &work,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        (work, bare)
    }

    #[cfg(unix)]
    /// 훅마다 표지 파일을 남기는 훅을 심는다.
    fn plant_hooks(hooks: &std::path::Path, marker: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(hooks).unwrap();
        for h in [
            "pre-push",
            "reference-transaction",
            "post-update",
            "pre-receive",
        ] {
            let p = hooks.join(h);
            std::fs::write(
                &p,
                format!("#!/bin/sh\necho {h} >> '{}'\n", marker.display()),
            )
            .unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[cfg(unix)]
    /// 진짜 git 으로 run_push — ls-remote 만 가짜(기본 브랜치 main), 올리는 곳만 로컬 bare 로 바꾼다. 나머지 인자는 그대로 간다.
    fn real_run(
        work: &std::path::Path,
        bare: &std::path::Path,
    ) -> (Value, i32, std::cell::Cell<usize>) {
        real_run_with(work, bare, &[], &[])
    }

    #[cfg(unix)]
    /// `drop` 의 `-c` 값은 빼고 `extra` env 는 맨 뒤에 얹는다(대조군·표지용).
    fn real_run_with(
        work: &std::path::Path,
        bare: &std::path::Path,
        drop: &[&str],
        extra: &[(&str, String)],
    ) -> (Value, i32, std::cell::Cell<usize>) {
        let asks = std::cell::Cell::new(0usize);
        let git = |args: &[String], env: &[(String, String)]| {
            if args.iter().any(|a| a == "ls-remote") {
                return ExecResult {
                    code: 0,
                    stdout: "ref: refs/heads/main\tHEAD\n".into(),
                    stderr: String::new(),
                };
            }
            // 받는 쪽이 로컬 폴더라 `file` 만 더 연다.
            let mut full = Vec::new();
            if args[0] == "-c" {
                full.extend(v(&["-c", "protocol.file.allow=always"]));
            }
            for a in args {
                if drop.contains(&a.as_str()) {
                    full.pop();
                } else if a.starts_with("remote.origin.pushurl=") {
                    full.push(format!("remote.origin.pushurl={}", bare.display()));
                } else {
                    full.push(a.clone());
                }
            }
            let mut env = env.to_vec();
            env.extend(extra.iter().map(|(k, x)| (k.to_string(), x.clone())));
            system_git_in(Some(work), &full, &env)
        };
        let ask = |_: Value| {
            asks.set(asks.get() + 1);
            ToolReply {
                ok: true,
                text: json!({"username": "home-me", "password": TOKEN}).to_string(),
            }
        };
        let a = parse_push_args(&v(&["home-me/notes", "feat/x"])).unwrap();
        let (line, exit) = run_push(&a, &ask, &git);
        (serde_json::from_str(&line).unwrap(), exit, asks)
    }

    #[cfg(unix)]
    #[test]
    fn hooks_in_the_repo_do_not_run() {
        let (work, bare) = repos();
        let marker = work.parent().unwrap().join("hook-ran");
        plant_hooks(&work.join(".git/hooks"), &marker);
        // 대조: 보통 git push 면 훅이 돈다(시험이 헛돌지 않는지).
        sh_git(
            &work,
            &[
                "push",
                "-q",
                bare.to_str().unwrap(),
                "feat/x:refs/heads/control",
            ],
        );
        assert!(marker.exists(), "대조 push 에서 훅이 돌아야 한다");
        std::fs::remove_file(&marker).unwrap();

        let (out, exit, asks) = real_run(&work, &bare);
        assert_eq!(exit, 0, "{out}");
        assert_eq!(out["pushed"], true);
        assert_eq!(asks.get(), 1);
        assert!(
            !marker.exists(),
            "래퍼 push 에서 훅이 돌았다: {:?}",
            std::fs::read_to_string(&marker)
        );
        let got = sh_git(&bare, &["rev-parse", "refs/heads/feat/x"]);
        assert_eq!(
            String::from_utf8_lossy(&got.stdout).trim(),
            out["head"].as_str().unwrap()
        );
        let _ = std::fs::remove_dir_all(work.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn repo_config_outside_allowlist_is_refused_before_anything() {
        for (k, val) in [
            ("url.https://evil.example/.insteadOf", "https://github.com/"),
            ("core.hooksPath", ".githooks"),
            ("http.proxy", "http://127.0.0.1:9"),
        ] {
            let (work, bare) = repos();
            let marker = work.parent().unwrap().join("hook-ran");
            plant_hooks(&work.join(".githooks"), &marker);
            sh_git(&work, &["config", k, val]);
            let (out, exit, asks) = real_run(&work, &bare);
            assert_eq!(
                (exit, out["error"]["code"].as_str()),
                (1, Some("unsafe_repo_config")),
                "{k}: {out}"
            );
            assert!(
                out["error"]["keys"]
                    .to_string()
                    .to_ascii_lowercase()
                    .contains(&k.to_ascii_lowercase()),
                "{out}"
            );
            assert_eq!(asks.get(), 0, "{k}: 자격을 묻지 않는다");
            assert!(!marker.exists());
            let none = std::process::Command::new("git")
                .current_dir(&bare)
                .args(["rev-parse", "--verify", "--quiet", "refs/heads/feat/x"])
                .output()
                .unwrap();
            assert!(!none.status.success(), "{k}: 올라가면 안 된다");
            let _ = std::fs::remove_dir_all(work.parent().unwrap());
        }
    }

    #[cfg(unix)]
    const ORIGIN: &str = "https://github.com/home-me/notes.git";

    #[cfg(unix)]
    fn commit(dir: &std::path::Path, file: &str, text: &str) {
        let p = dir.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        sh_git(dir, &["add", "."]);
        sh_git(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "x",
            ],
        );
    }

    #[cfg(unix)]
    /// 이력이 둘인 원격을 `clone` 인자로 받아 feat/x 에 커밋 하나를 얹은 작업 저장소. (작업, 받는 쪽, 원본)
    fn cloned(
        clone: &[&str],
        origin: &str,
    ) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let root = tmpdir("p");
        let (work, bare, seed) = (
            root.join("work"),
            root.join("remote.git"),
            root.join("seed"),
        );
        sh_git(&root, &["init", "-q", "-b", "main", "seed"]);
        // 옛 판은 다른 파일과 내용이 겹치지 않아야 부분 복제에서 실제로 빠진다.
        commit(&seed, "d1/a", "old\n");
        commit(&seed, "d1/a", "2\n");
        commit(&seed, "d2/b", "1\n");
        sh_git(&root, &["clone", "-q", "--bare", "seed", "remote.git"]);
        sh_git(&bare, &["config", "uploadpack.allowFilter", "true"]);
        sh_git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let url = format!("file://{}", bare.display());
        let mut a = vec!["clone", "-q"];
        a.extend(clone);
        a.extend([url.as_str(), "work"]);
        sh_git(&root, &a);
        if clone.contains(&"--sparse") {
            sh_git(&work, &["sparse-checkout", "set", "d1"]);
        }
        sh_git(&work, &["checkout", "-q", "-b", "feat/x"]);
        commit(&work, "d1/a", "3\n");
        sh_git(&work, &["config", "remote.origin.url", origin]);
        (work, bare, seed)
    }

    #[cfg(unix)]
    fn remote_main_moves(seed: &std::path::Path, bare: &std::path::Path) {
        commit(seed, "d2/b", "2\n");
        sh_git(seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
    }

    #[cfg(unix)]
    fn has_branch(bare: &std::path::Path) -> bool {
        let o = sh_git(bare, &["for-each-ref", "refs/heads/feat/x"]);
        !o.stdout.is_empty()
    }

    #[cfg(unix)]
    #[test]
    fn partial_and_sparse_clones_push() {
        for clone in [
            &["--filter=blob:none"][..],
            &["--filter=tree:0"],
            &["--sparse"],
            &["--filter=blob:none", "--sparse"],
        ] {
            let (work, bare, _) = cloned(clone, ORIGIN);
            let (out, exit, asks) = real_run(&work, &bare);
            assert_eq!((exit, asks.get()), (0, 1), "{clone:?}: {out}");
            let got = sh_git(&bare, &["rev-parse", "refs/heads/feat/x"]);
            assert_eq!(
                String::from_utf8_lossy(&got.stdout).trim(),
                out["head"].as_str().unwrap()
            );
            let _ = std::fs::remove_dir_all(work.parent().unwrap());
        }
    }

    #[cfg(unix)]
    #[test]
    fn partial_clone_behind_the_remote_fetches_first() {
        for filter in ["--filter=blob:none", "--filter=tree:0"] {
            let (work, bare, seed) = cloned(&[filter], ORIGIN);
            remote_main_moves(&seed, &bare);
            let (out, exit, _) = real_run(&work, &bare);
            assert_eq!(
                (exit, out["error"]["code"].as_str()),
                (1, Some("fetch_origin_first")),
                "{filter}: {out}"
            );
            assert!(!has_branch(&bare), "{filter}: 올라가면 안 된다");
            // 안내대로 받은 뒤에는 올라간다.
            let url = format!("file://{}", bare.display());
            sh_git(&work, &["config", "remote.origin.url", &url]);
            sh_git(&work, &["fetch", "-q", "origin"]);
            sh_git(&work, &["config", "remote.origin.url", ORIGIN]);
            let (out, exit, _) = real_run(&work, &bare);
            assert_eq!(exit, 0, "{filter}: {out}");
            assert!(has_branch(&bare));
            let _ = std::fs::remove_dir_all(work.parent().unwrap());
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_https_is_used() {
        const PROTO: &[&str] = &["protocol.allow=never", "protocol.https.allow=always"];
        let lazy_on = ("GIT_NO_LAZY_FETCH", "0".to_string());
        // (뺄 설정, 더 받기를 켜나, ssh 가 도나) — 마지막은 시험이 헛돌지 않는지 보는 대조군이다.
        for (drop, lazy, runs) in [
            (&[][..], false, false),
            (PROTO, false, false),
            (&[], true, false),
            (PROTO, true, true),
        ] {
            let (work, bare, seed) = cloned(
                &["--filter=blob:none"],
                "ssh://git@github.com/home-me/notes.git",
            );
            remote_main_moves(&seed, &bare);
            let marker = work.parent().unwrap().join("ssh-ran");
            let mut extra = vec![(
                "GIT_SSH_COMMAND",
                format!("touch '{}'; false", marker.display()),
            )];
            if lazy {
                extra.push(lazy_on.clone());
            }
            let (out, exit, _) = real_run_with(&work, &bare, drop, &extra);
            assert_eq!(exit, 1, "{out}");
            assert_eq!(marker.exists(), runs, "{drop:?} {lazy}: {out}");
            assert!(!has_branch(&bare));
            let _ = std::fs::remove_dir_all(work.parent().unwrap());
        }
    }

    /// 자격 도우미는 https://github.com 에만 답한다 — URL 에 묶인 설정과 도우미 안의 확인 둘 다.
    fn fill(cfg: &[String], input: &str) -> (bool, String) {
        use std::io::Write;
        let dir = tmpdir("c");
        let mut c = std::process::Command::new("git");
        c.current_dir(&dir)
            .args(cfg)
            .args(["credential", "fill"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "/usr/bin/false")
            .env("SSH_ASKPASS", "/usr/bin/false")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env(USER_ENV, "home-me")
            .env(TOKEN_ENV, TOKEN)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut ch = c.spawn().unwrap();
        ch.stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let o = ch.wait_with_output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    }

    #[test]
    fn helper_answers_only_github_https() {
        let (ok, text) = fill(
            &cred_args(),
            "protocol=https\nhost=github.com\npath=home-me/notes.git\n\n",
        );
        assert!(ok && text.contains(&format!("password={TOKEN}")), "{text}");
        for input in [
            "protocol=https\nhost=evil.example\n\n",
            "protocol=http\nhost=github.com\n\n",
            "protocol=https\nhost=github.com.evil.example\n\n",
        ] {
            let (_, text) = fill(&cred_args(), input);
            assert!(!text.contains(TOKEN), "{input:?} → {text}");
        }
        // URL 묶음이 없어도(일반 도우미 자리) 도우미 안의 확인이 막는다.
        let generic = vec![
            "-c".to_string(),
            format!(
                "credential.helper={}",
                helper_script("https", GIT_CREDENTIAL_HOST)
            ),
        ];
        let (_, text) = fill(&generic, "protocol=https\nhost=evil.example\n\n");
        assert!(!text.contains(TOKEN), "{text}");
        let (_, text) = fill(&generic, "protocol=https\nhost=github.com\n\n");
        assert!(text.contains(TOKEN), "{text}");
    }
}
