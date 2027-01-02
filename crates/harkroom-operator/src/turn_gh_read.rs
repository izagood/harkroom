//! 샌드박스의 명령이 부탁한 `gh` 읽기를 오퍼레이터가 대신 한다. **아직 부르는 곳이 없다** — 어느 턴에서도 켜져 있지 않다.
//!
//! 흐름: ① [`gh_read::parse`] 가 정한 읽기인지 보고 인자를 새로 조립한다 ② 턴 임대 ③ 서버 `POST /agent/pr-status-checks` —
//! `pr.status` 와 같은 저장소 허락이다. 200 이 아니면 `gh` 를 부르지 않는다 ④ 머지와 같은 `gh` 계정
//! ⑤ 그 저장소의 그 PR·이슈가 맞는지, 누가 썼는지 먼저 읽는다 ⑥ 읽고 정리해서 돌려준다.
//!
//! 지키는 것:
//! - `gh` 는 부를 때마다 새로 만든 빈 폴더에서, 빈 설정으로 돈다. 작업 폴더도, 이 기기의 `gh` 설정도 읽지 않는다.
//! - 허락 목록에 없는 저장소는 공개 저장소여도 읽지 않는다.
//! - 토큰은 답·오류·로그에 싣지 않는다. 오류는 코드와 고정된 글이다.
//! - 시간([`RUN_MAX`])·답의 크기([`OUT_MAX`])·한꺼번에 도는 수([`AT_ONCE`])에 상한이 있다.
//!
//! `associations` 는 답에 든 글을 쓴 사람과 저장소의 관계다(GitHub 의 `author_association`). 알 수 없는 글이 섞이면
//! [`UNKNOWN`] 이 든다. 저장소의 파일은 세지 않는다.
use crate::gh_read::{self, Read, Shape};
use crate::local_merge::gh_env;
use crate::pr_gate::GhTokens;
use crate::turn_leases::TurnLease;
use crate::turn_merge::Post;
use crate::turn_pr_status::{Out, TurnPrStatus, fail_with, message};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// 답 하나의 상한. 넘으면 글은 자르고 JSON 은 거절한다.
pub const OUT_MAX: usize = 1024 * 1024;
/// `gh` 한 번이 도는 시간의 상한.
pub const RUN_MAX: Duration = Duration::from_secs(60);
/// 한꺼번에 도는 읽기.
pub const AT_ONCE: usize = 4;
pub const UNKNOWN: &str = "UNKNOWN";

const ASSOCIATIONS: &[&str] = &[
    "COLLABORATOR",
    "CONTRIBUTOR",
    "FIRST_TIMER",
    "FIRST_TIME_CONTRIBUTOR",
    "MANNEQUIN",
    "MEMBER",
    "NONE",
    "OWNER",
];

/// `gh` 를 한 번 부를 것.
pub struct Call<'a> {
    pub args: &'a [String],
    /// 이 밖의 환경 변수는 없다.
    pub env: &'a [(String, String)],
    /// 방금 만든 빈 폴더.
    pub dir: &'a Path,
    /// 상한을 넘을 때 앞이 아니라 끝을 남긴다.
    pub keep_end: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Done {
    /// 시한을 넘겨 끝냈으면 None.
    pub code: Option<i32>,
    pub out: Vec<u8>,
    /// 상한에 걸려 일부만 남았다.
    pub cut: bool,
    pub err: String,
}

pub type RunGh = Arc<dyn Fn(&Call<'_>) -> Done + Send + Sync>;

/// 상한까지만 쥐고 끝까지 읽는다 — 관이 막히면 `gh` 가 끝나지 않는다.
pub(crate) fn drain(mut from: impl std::io::Read, max: usize, keep_end: bool) -> (Vec<u8>, bool) {
    let (mut kept, mut cut) = (Vec::new(), false);
    let mut buf = vec![0u8; 64 * 1024];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            break;
        }
        if keep_end {
            kept.extend_from_slice(&buf[..n]);
            if kept.len() > 2 * max {
                kept.drain(..kept.len() - max);
                cut = true;
            }
        } else {
            let room = (max - kept.len()).min(n);
            kept.extend_from_slice(&buf[..room]);
            cut |= room < n;
        }
    }
    if kept.len() > max {
        kept.drain(..kept.len() - max);
        cut = true;
    }
    (kept, cut)
}

/// 실제 `gh`.
pub fn real_gh(gh_path: String) -> RunGh {
    Arc::new(move |c: &Call<'_>| {
        let spawned = Command::new(&gh_path)
            .args(c.args)
            .env_clear()
            .envs(c.env.iter().map(|(k, v)| (k, v)))
            .current_dir(c.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut child) = spawned else {
            return Done {
                code: Some(127),
                ..Done::default()
            };
        };
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let keep_end = c.keep_end;
        let out = std::thread::spawn(move || {
            out.map(|o| drain(o, OUT_MAX, keep_end)).unwrap_or_default()
        });
        let err = std::thread::spawn(move || {
            err.map(|e| drain(e, 8 * 1024, false).0).unwrap_or_default()
        });
        let end = Instant::now() + RUN_MAX;
        let code = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s.code().unwrap_or(1)),
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let (out, cut) = out.join().unwrap_or_default();
        Done {
            code,
            out,
            cut,
            err: String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned(),
        }
    })
}

/// 한 번 쓰고 지우는 빈 폴더. 이 사용자만 연다.
pub(crate) struct EmptyDir(pub(crate) PathBuf);

impl EmptyDir {
    pub(crate) fn new() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = crate::runners::new_incarnation_id().map_err(|_| std::io::ErrorKind::Other)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let at = std::env::temp_dir().join(format!("harkroom-gh-{id}-{n}"));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        // 이미 있으면 실패한다.
        b.create(&at)?;
        Ok(Self(at))
    }
}

impl Drop for EmptyDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `gh` 의 환경. 홈과 설정도 빈 폴더다.
fn env_in(dir: &Path, token: &str) -> Vec<(String, String)> {
    let dir = dir.to_string_lossy();
    let mut env = gh_env(&dir, Some(token));
    env.push(("GH_CONFIG_DIR".into(), dir.into_owned()));
    env
}

pub(crate) struct Slot<'a>(pub(crate) &'a AtomicUsize);
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone)]
pub struct TurnGhRead {
    pub tokens: GhTokens,
    pub run: RunGh,
    busy: Arc<AtomicUsize>,
}

fn say(code: &str) -> &'static str {
    match code {
        "bad_request" => "the server did not accept this read",
        "not_granted" => {
            "this agent has no permission for that repository, so it cannot be read here (public repositories included)"
        }
        "no_lease" => "reading GitHub is not available in this turn (no turn lease)",
        "unavailable" => {
            "the server could not be reached or gave no clear answer, so nothing was read"
        }
        "no_repo_access" => "the GitHub account set for this repository cannot read it",
        "not_found" => "GitHub has no such item in this repository",
        "moved" => "that item or repository has moved to another repository, so it was not read",
        "busy" => "too many reads are running at once — try again in a moment",
        "too_large" => "the answer is too large — ask for fewer fields or a smaller page",
        "timed_out" => "GitHub took too long to answer",
        "rate_limited" => "GitHub's rate limit was reached — try again later",
        "gh_failed" => "gh could not read this",
        other => message(other),
    }
}

/// `gh` 의 오류 글 → 코드. 글은 밖으로 내지 않는다.
fn code_of(err: &str) -> &'static str {
    let e = err.to_ascii_lowercase();
    let any = |xs: &[&str]| xs.iter().any(|x| e.contains(x));
    if any(&["rate limit"]) {
        "rate_limited"
    } else if any(&["http 401", "http 403", "bad credentials", "saml"]) {
        "no_repo_access"
    } else if any(&["http 404", "could not resolve to", "http 410"]) {
        "not_found"
    } else {
        "gh_failed"
    }
}

/// 답에서 빼는 칸 — GitHub 이 비공개 저장소의 답에 넣는 짧은 열쇠가 든다.
const DROPPED: &[&str] = &["temp_clone_token", "download_url"];
/// 사람이 쓴 글이 드는 칸. 이 칸이 있는데 쓴 사람의 관계가 없으면 모르는 글이다.
const WRITTEN: &[&str] = &[
    "body",
    "title",
    "displayTitle",
    "display_title",
    "message",
    "messageHeadline",
    "description",
    "summary",
];

/// 뺄 칸을 빼면서 글쓴이의 관계를 모은다. `known` 은 이 자리의 글쓴이를 이미 아는가.
fn tidy(v: &mut Value, known: bool, seen: &mut BTreeSet<&'static str>) {
    match v {
        Value::Array(items) => items.iter_mut().for_each(|i| tidy(i, known, seen)),
        Value::Object(o) => {
            for k in DROPPED {
                o.remove(*k);
            }
            let by = ["authorAssociation", "author_association"]
                .iter()
                .find_map(|k| o.get(*k))
                .map(|a| association(a.as_str()));
            let written = WRITTEN.iter().any(|k| {
                o.get(*k)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            });
            match by {
                Some(a) => drop(seen.insert(a)),
                None if written && !known => drop(seen.insert(UNKNOWN)),
                None => {}
            }
            for (k, v) in o.iter_mut() {
                // 저장소를 관리하는 사람이 적는 것과 저장소의 소개는 세지 않는다.
                let kept_by_repo = matches!(k.as_str(), "labels" | "milestone" | "repo");
                tidy(v, kept_by_repo, seen);
            }
        }
        _ => {}
    }
}

fn association(a: Option<&str>) -> &'static str {
    a.and_then(|a| ASSOCIATIONS.iter().find(|k| **k == a))
        .copied()
        .unwrap_or(UNKNOWN)
}

fn text<'a>(v: &'a Value, at: &str) -> &'a str {
    v.pointer(at).and_then(Value::as_str).unwrap_or_default()
}

/// 터미널 제어 글자(색 등)를 지운다. 줄바꿈과 탭은 둔다.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.next_if_eq(&'[').is_some() {
                // 마지막 글자(`@`~`~`)까지가 한 묶음이다. 줄을 넘지 않는다.
                while let Some(c) = it.next_if(|c| (' '..='~').contains(c)) {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else if !c.is_control() || matches!(c, '\n' | '\t') {
            out.push(c);
        }
    }
    out
}

/// `gh pr view` 처럼 읽히는 글.
fn view(v: &Value, comments: bool) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let labels: Vec<&str> = v["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| text(l, "/name"))
        .collect();
    let state = if v["isDraft"] == true {
        "DRAFT"
    } else {
        text(v, "/state")
    };
    for (k, val) in [
        ("title", text(v, "/title")),
        ("state", state),
        ("author", text(v, "/author/login")),
        ("labels", &labels.join(", ")),
        ("number", &v["number"].to_string()),
        ("url", text(v, "/url")),
    ] {
        let _ = writeln!(s, "{k}:\t{val}");
    }
    if let Some(head) = v["headRefName"].as_str() {
        let _ = writeln!(s, "head:\t{head}\nbase:\t{}", text(v, "/baseRefName"));
        let _ = writeln!(
            s,
            "additions:\t{}\ndeletions:\t{}",
            v["additions"], v["deletions"]
        );
    }
    let _ = writeln!(s, "--\n{}", text(v, "/body"));
    if comments {
        for (key, when) in [("reviews", "/submittedAt"), ("comments", "/createdAt")] {
            for c in v[key].as_array().into_iter().flatten() {
                let _ = writeln!(
                    s,
                    "--\nauthor:\t{}\nassociation:\t{}\nat:\t{}",
                    text(c, "/author/login"),
                    text(c, "/authorAssociation"),
                    text(c, when),
                );
                if let Some(state) = c["state"].as_str() {
                    let _ = writeln!(s, "review:\t{state}");
                }
                let _ = writeln!(s, "{}", text(c, "/body"));
            }
        }
    }
    s
}

impl TurnGhRead {
    pub fn new(tokens: GhTokens, run: RunGh) -> Self {
        Self {
            tokens,
            run,
            busy: Arc::default(),
        }
    }

    /// `gh` 뒤의 인자로 부탁한 읽기 하나. 되면 `{repo, exit, out, cut, associations}`, 안 되면 `{error: {code, message}}`.
    pub fn handle(
        &self,
        agent_id: &str,
        args: &[String],
        lease: Option<&TurnLease>,
        post: Post<'_>,
        log: &dyn Fn(&str),
    ) -> Out {
        let read = gh_read::parse(args)
            .map_err(|why| json!({"error": {"code": "unsupported", "message": why}}))?;
        let r = self.read(agent_id, &read, lease, post);
        let end = match &r {
            Ok(_) => "ok",
            Err(code) => code,
        };
        log(&format!(
            "gh.read: {} {} {end} agent={agent_id}",
            read.repo, read.kind
        ));
        r.or_else(|code| fail_with(code, say(code)))
    }

    fn read(
        &self,
        agent_id: &str,
        read: &Read,
        lease: Option<&TurnLease>,
        post: Post<'_>,
    ) -> Result<Value, &'static str> {
        let lease = lease.filter(|l| l.agent_id == agent_id).ok_or("no_lease")?;
        let _slot = Slot(&self.busy);
        if self.busy.fetch_add(1, Ordering::SeqCst) >= AT_ONCE {
            return Err("busy");
        }
        // 인자는 물어본 이름으로 이미 조립돼 있다. 서버가 다른 이름을 답하면 그 답은 이 읽기의 허락이 아니다.
        let allowed = TurnPrStatus::ask_read(lease, &read.repo, read.number, read.kind, post)?;
        if allowed != read.repo {
            return Err("unavailable");
        }
        let token = self.tokens.token_for(&read.repo).map_err(|f| f.code)?.token;
        let mut seen = BTreeSet::new();
        self.look_first(read, &token, &mut seen)?;

        let done = if read.shape == Shape::Log {
            self.log_of(read, &token)?
        } else {
            self.gh(&read.args, &token, false)?
        };
        let code = done.code.ok_or("timed_out")?;
        if code != 0 && !(read.shape == Shape::Checks && !done.out.is_empty()) {
            return Err(code_of(&done.err));
        }
        let raw = String::from_utf8_lossy(&done.out).into_owned();
        let out = match &read.shape {
            Shape::Json | Shape::View { .. } => {
                if done.cut {
                    return Err("too_large");
                }
                let mut v: Value = serde_json::from_str(&raw).map_err(|_| "gh_failed")?;
                tidy(&mut v, read.number.is_some(), &mut seen);
                match read.shape {
                    Shape::View { comments } => view(&v, comments),
                    _ => format!("{v}\n"),
                }
            }
            Shape::Text | Shape::Log => {
                if read.number.is_none() {
                    seen.insert(UNKNOWN);
                }
                plain(&raw)
            }
            Shape::Checks => plain(&raw),
        };
        Ok(json!({
            "repo": read.repo,
            "exit": code,
            "out": out.replace(&token, "[redacted]"),
            "cut": done.cut,
            "associations": seen,
        }))
    }

    /// 새 `gh` 는 터미널 제어 글자가 든 답을 따로 허락해야 내주고, 옛 `gh` 는 그 옵션을 모른다. 그 글자는 [`plain`] 이 지운다.
    fn log_of(&self, read: &Read, token: &str) -> Result<Done, &'static str> {
        let mut args = read.args.clone();
        args.push("--allow-escape-sequences".into());
        let done = self.gh(&args, token, true)?;
        if done.code != Some(0) && done.err.contains("unknown flag") {
            return self.gh(&read.args, token, true);
        }
        Ok(done)
    }

    /// 읽을 것이 정말 이 저장소에 있는지 본다 — GitHub 은 옮겨 간 이슈와 저장소의 주소를 새 자리로 이어 준다.
    /// PR·이슈 하나면 그 글쓴이의 관계도 여기서 안다.
    fn look_first(
        &self,
        read: &Read,
        token: &str,
        seen: &mut BTreeSet<&'static str>,
    ) -> Result<(), &'static str> {
        let Some(n) = read.number else {
            return repo_is_here(&self.run, &read.repo, token);
        };
        let v = api_once(&self.run, &format!("repos/{}/issues/{n}", read.repo), token)?;
        let here = text(&v, "/repository_url")
            .strip_prefix("https://api.github.com/repos/")
            .is_some_and(|r| r.eq_ignore_ascii_case(&read.repo));
        if !here || v["number"].as_u64() != Some(n) {
            return Err("moved");
        }
        seen.insert(association(v["author_association"].as_str()));
        Ok(())
    }

    fn gh(&self, args: &[String], token: &str, keep_end: bool) -> Result<Done, &'static str> {
        gh_once(&self.run, args, token, keep_end)
    }
}

/// 새 빈 폴더에서 `gh` 를 한 번 부른다.
fn gh_once(
    run: &RunGh,
    args: &[String],
    token: &str,
    keep_end: bool,
) -> Result<Done, &'static str> {
    let dir = EmptyDir::new().map_err(|_| "gh_failed")?;
    Ok((run)(&Call {
        args,
        env: &env_in(&dir.0, token),
        dir: &dir.0,
        keep_end,
    }))
}

/// 이 이름의 저장소가 지금도 그 이름인가. 이름이 바뀌었거나 옮겨 갔으면 `moved` 다.
pub(crate) fn repo_is_here(run: &RunGh, repo: &str, token: &str) -> Result<(), &'static str> {
    let v = api_once(run, &format!("repos/{repo}"), token)?;
    if text(&v, "/full_name").eq_ignore_ascii_case(repo) {
        Ok(())
    } else {
        Err("moved")
    }
}

fn api_once(run: &RunGh, path: &str, token: &str) -> Result<Value, &'static str> {
    let done = gh_once(
        run,
        &["api", "--method=GET", path].map(str::to_string),
        token,
        false,
    )?;
    match done.code {
        None => Err("timed_out"),
        Some(0) => serde_json::from_slice(&done.out).map_err(|_| "gh_failed"),
        Some(_) => Err(code_of(&done.err)),
    }
}

#[cfg(test)]
#[path = "turn_gh_read_tests.rs"]
mod tests;
