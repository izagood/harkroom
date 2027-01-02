//! 스레드별 복제 폴더 만들기 — `HARKROOM_THREAD_CLONE=1` 일 때만 쓴다(기본 끔 = [`crate::workspace_git`] 의 worktree).
//!
//! - 복제는 제 `.git` 을 가진다. 원본의 저장소 설정·hooks 는 옮기지 않고 원격 주소와 커밋 이름·메일만 새로 쓴다.
//! - 로컬 브랜치·원격 추적 브랜치·태그를 **같은 이름으로** 가져온다(`git clone` 은 원본의 로컬 브랜치를 `origin/*` 로 바꾼다).
//!   stash 와 reflog 는 가져오지 않는다. 시작 커밋은 원본의 지금 커밋(`HEAD`, detached)이다.
//! - 옆 이름([`PARTIAL`])에서 만들고, 시작 목록을 적은 뒤([`crate::clone_cleanup`]), 제 이름으로 옮긴다. 도중에 죽으면 다음 턴이
//!   치우고 다시 만든다. 그 턴이 오지 않으면 [`crate::clone_cleanup::sweep`] 이 치운다.
//! - 원본이 부분 복제(`git clone --filter`)면 빠진 객체가 있어 옮길 수 없다 — [`partial`] 로 먼저 가려 worktree 를 쓴다. 그 밖의
//!   실패는 오류다.
//! - 부르는 쪽([`crate::workspace_git::thread_folder`])이 이 폴더의 만들기 잠금을 쥐고 있다. 다른 스레드의 폴더는 기다리지 않는다. git 2.29 이상이 필요하다.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::clone_cleanup::{EXTRA, lock_records, records_dir, refs_file, safe_command};

/// 만드는 동안의 폴더 이름 끝. worktree 의 `.making` 표와 다른 이름이다.
pub(crate) const PARTIAL: &str = ".cloning";
/// 폴더 하나를 만드는 데 쓰는 시한. 다시 해 보는 것까지 모두 이 안이다.
const LIMIT: Duration = Duration::from_secs(10 * 60);
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
/// 가져오는 사이 원본이 바뀌었을 때 처음부터 다시 하는 횟수.
const TRIES: usize = 3;

pub fn enabled() -> bool {
    std::env::var("HARKROOM_THREAD_CLONE").is_ok_and(|v| v == "1")
}

const NO_UPKEEP: [&str; 4] = ["-c", "gc.auto=0", "-c", "maintenance.auto=false"];

/// git 이 도는 자리.
#[derive(Clone, Copy)]
enum At<'a> {
    /// 원본. 읽기만 한다.
    Source(&'a Path),
    /// 만드는 중인 폴더.
    New(&'a Path),
    /// 만드는 중인 폴더(앞)로 원본(뒤)에서 가져온다.
    Fetch(&'a Path, &'a Path),
}

/// git 을 `until` 까지 돌려 종료 코드와 출력을 받는다. git 의 오류 글은 러너 로그로 간다.
///
/// 샌드박스를 쓰는 기기에서는 샌드박스에서 돌고, 거기서 안 되면 오류다([`crate::box_git`]).
fn git(until: Instant, at: At<'_>, args: &[&str]) -> Result<(Option<i32>, Vec<u8>), String> {
    let left = until.saturating_duration_since(Instant::now());
    let all = EXTRA.iter().chain(&NO_UPKEEP).chain(args);
    let boxed = match at {
        At::Source(dir) => crate::box_git::command(dir, left, all),
        At::New(dir) => crate::box_git::build(dir, None, left, all),
        At::Fetch(dir, from) => crate::box_git::build(dir, Some(from), left, all),
    };
    let mut c = boxed.unwrap_or_else(|| {
        let (At::Source(dir) | At::New(dir) | At::Fetch(dir, _)) = at;
        let mut c = safe_command();
        c.args(NO_UPKEEP)
            .arg("-C")
            .arg(dir)
            .args(args)
            .stderr(Stdio::inherit());
        if matches!(at, At::Fetch(..)) {
            c.env("GIT_ALLOW_PROTOCOL", "file");
        }
        c
    });
    crate::pi_home::run_tree(&mut c, MAX_OUTPUT, left)
        .map(|(s, out)| (s.code(), out))
        .map_err(|e| format!("git {} 를 끝내지 못했다: {e}", args[0]))
}

fn must(until: Instant, at: At<'_>, args: &[&str]) -> Result<String, String> {
    done(args[0], git(until, at, args)?)
}

fn done(what: &str, (code, out): (Option<i32>, Vec<u8>)) -> Result<String, String> {
    if code != Some(0) {
        return Err(format!("git {what} 실패(까닭은 러너 로그)"));
    }
    String::from_utf8(out).map_err(|_| format!("git {what} 의 답을 읽지 못했다"))
}

/// 설정을 (이름, 값)으로. 값 없이 이름만 적힌 것은 `None`.
fn settings(
    until: Instant,
    repo: &Path,
    pattern: &str,
) -> Result<Vec<(String, Option<String>)>, String> {
    let ran = git(
        until,
        At::Source(repo),
        &["config", "-z", "--get-regexp", pattern],
    )?;
    if ran.0 == Some(1) {
        return Ok(Vec::new());
    }
    let out = done("config", ran)?;
    Ok(out
        .split('\0')
        .filter(|l| !l.is_empty())
        .map(|l| match l.split_once('\n') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (l.to_string(), None),
        })
        .collect())
}

/// 원본이 부분 복제인가 — 설정만 보고 정한다.
pub fn partial(repo: &Path) -> Result<bool, String> {
    let until = Instant::now() + LIMIT;
    let found = settings(
        until,
        repo,
        r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$",
    )?;
    Ok(found.iter().any(|(k, v)| {
        let off = v.as_deref().is_some_and(|v| {
            ["false", "no", "off", "0", ""]
                .iter()
                .any(|n| v.eq_ignore_ascii_case(n))
        });
        !(k.ends_with(".promisor") && off)
    }))
}

/// 복제에 적을 원격 주소. `https`·`ssh`·`git@host:` 꼴만 받고 아이디·비밀번호는 뺀다(ssh 의 `git` 은 남긴다). 그 밖은 `None`.
fn clean_url(url: &str) -> Option<String> {
    if url
        .chars()
        .any(|c| matches!(c, '?' | '#' | '\\') || c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let host_ok = |h: &str, more: &str| {
        !h.is_empty()
            && !h.starts_with('-')
            && h.chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c) || more.contains(c))
    };
    if let Some(rest) = url.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        return (host_ok(host, "") && !path.is_empty() && !path.starts_with('-'))
            .then(|| url.to_string());
    }
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "https" | "ssh") {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    let (user, host) = authority.rsplit_once('@').unwrap_or(("", authority));
    if !host_ok(host, ":[]") || path.is_empty() {
        return None;
    }
    let keep = scheme == "ssh" && user.split(':').next() == Some("git");
    let at = if keep { "git@" } else { "" };
    Some(format!("{scheme}://{at}{host}/{path}"))
}

/// ref 하나 — 가리키는 객체, 그 종류, 다른 ref 를 가리키면 그 이름.
#[derive(Debug, PartialEq, Eq)]
struct Ref {
    id: String,
    kind: String,
    to: String,
}

/// 옮길 ref 목록 — 로컬 브랜치·원격 추적 브랜치·태그.
fn refs_of(until: Instant, at: At<'_>) -> Result<BTreeMap<String, Ref>, String> {
    let out = must(
        until,
        at,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname) %(objecttype) %(symref)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let mut all = BTreeMap::new();
    for line in out.lines() {
        let mut part = line.split(' ').map(str::to_string);
        let (Some(name), Some(id), Some(kind), Some(to)) =
            (part.next(), part.next(), part.next(), part.next())
        else {
            return Err("원본의 브랜치 목록을 읽지 못했다".into());
        };
        all.insert(name, Ref { id, kind, to });
    }
    Ok(all)
}

/// 지운다. 없으면 성공이다.
fn clear(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!(
            "만들다 만 {} 를 치우지 못했다: {e}",
            path.display()
        )),
        _ => Ok(()),
    }
}

/// `repo` 의 지금 커밋에서 `dir` 에 복제를 만든다. `dir` 은 아직 없다.
pub(crate) fn make(repo: &Path, dir: &Path) -> Result<(), String> {
    make_within(repo, dir, LIMIT)
}

fn make_within(repo: &Path, dir: &Path, limit: Duration) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("복제를 준비하지 못했다: {e}");
    let (Some(list), Some(records)) = (refs_file(dir), records_dir(dir)) else {
        return Err("복제를 적어 둘 자리를 정하지 못했다".into());
    };
    crate::workspace_git::private_dir(&records).map_err(fail)?;
    let _one = lock_records(dir).map_err(fail)?;
    if fs::symlink_metadata(dir).is_ok() {
        return Ok(()); // 기다리는 사이 다른 러너가 만들었다.
    }
    let mut tmp = dir.as_os_str().to_owned();
    tmp.push(PARTIAL);
    let tmp = PathBuf::from(tmp);
    let until = Instant::now() + limit;
    let made = (|| {
        for _ in 0..TRIES {
            clear(&tmp)?;
            if let Some(start) = copy(until, repo, &tmp)? {
                // 목록이 먼저다 — 목록 없는 복제 폴더가 제 이름으로 서지 않는다.
                fs::write(&list, start).map_err(fail)?;
                return fs::rename(&tmp, dir).map_err(fail);
            }
        }
        Err(
            "가져온 브랜치가 원본과 다르다 — 원본이 계속 바뀌거나 일부 브랜치를 내주지 않는다"
                .into(),
        )
    })();
    if made.is_err() {
        let _ = clear(&tmp);
        let _ = fs::remove_file(&list);
    }
    made
}

/// 가리키는 곳이 원격 추적 브랜치가 아닌 원격 추적 ref 는 옮기지 않는다 — 옮기면 복제의 로컬 커밋이 원격에 있는 것으로 읽힌다.
fn not_copied(name: &str, to: &str) -> String {
    format!("[workspace] {name} 은 {to} 를 가리켜 복제에 옮기지 않았다(커밋은 그대로 있다)")
}

/// 만들 폴더의 경로. 샌드박스는 링크가 끼지 않은 경로만 묶으므로 그때는 윗폴더까지의 링크를 푼다. 폴더 이름 자체는 풀지 않는다.
fn real_place(tmp: &Path) -> Result<PathBuf, String> {
    let (true, Some(up), Some(name)) = (crate::box_git::needed(), tmp.parent(), tmp.file_name())
    else {
        return Ok(tmp.to_path_buf());
    };
    let up = fs::canonicalize(up).map_err(|e| format!("{} 를 열지 못했다: {e}", up.display()))?;
    Ok(up.join(name))
}

/// `tmp` 에 복제하고 시작 목록의 내용을 돌려준다. 가져온 것이 원본과 다르면 `None`.
fn copy(until: Instant, repo: &Path, tmp: &Path) -> Result<Option<String>, String> {
    let line = |s: String| s.trim_end_matches(['\n', '\r']).to_string();
    let source = At::Source(repo);
    let from = line(must(until, source, &["rev-parse", "--absolute-git-dir"])?);
    let head = line(must(
        until,
        source,
        &["rev-parse", "--verify", "HEAD^{commit}"],
    )?);
    let want = refs_of(until, source)?;

    let tmp = &real_place(tmp)?;
    fs::create_dir(tmp).map_err(|e| format!("{} 를 만들지 못했다: {e}", tmp.display()))?;
    let new = At::New(tmp);
    let format = if head.len() == 64 { "sha256" } else { "sha1" };
    let format = format!("--object-format={format}");
    must(until, new, &["init", "-q", "--template=", &format])?;

    // 다른 ref 를 가리키는 원격 추적 ref(`origin/HEAD`)는 가져오지 않고 아래에서 같은 꼴로 만든다.
    let pointer = |name: &str, r: &Ref| name.starts_with("refs/remotes/") && !r.to.is_empty();
    let skip: Vec<String> = want
        .iter()
        .filter(|(n, r)| pointer(n, r))
        .map(|(n, _)| format!("^{n}"))
        .collect();
    let mut args = vec![
        "fetch",
        "-q",
        "--no-tags",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        "--update-shallow",
        "--update-head-ok",
        "--upload-pack=GIT_ALLOW_PROTOCOL=none git-upload-pack",
        &from,
        "HEAD",
        "+refs/heads/*:refs/heads/*",
        "+refs/remotes/*:refs/remotes/*",
        "+refs/tags/*:refs/tags/*",
    ];
    args.extend(skip.iter().map(String::as_str));
    done("fetch", git(until, At::Fetch(tmp, repo), &args)?)?;

    let got = refs_of(until, new)?;
    let same = want
        .iter()
        .filter(|(n, r)| !pointer(n, r))
        .map(|(n, r)| (n, &r.id))
        .eq(got.iter().map(|(n, r)| (n, &r.id)));
    let commit = format!("{head}^{{commit}}");
    if !same || git(until, new, &["cat-file", "-e", &commit])?.0 != Some(0) {
        return Ok(None);
    }
    for (name, r) in want.iter().filter(|(n, r)| pointer(n, r)) {
        if r.to.starts_with("refs/remotes/") && got.contains_key(&r.to) {
            must(until, new, &["symbolic-ref", name, &r.to])?;
        } else {
            eprintln!("{}", not_copied(name, &r.to));
        }
    }

    write_settings(until, repo, tmp)?;
    must(until, new, &["update-ref", "--no-deref", "HEAD", &head])?;
    must(
        until,
        new,
        &["reset", "-q", "--hard", "--no-recurse-submodules"],
    )?;

    let mut start: Vec<&str> = got
        .values()
        .filter(|r| r.kind == "commit" || r.kind == "tag")
        .map(|r| r.id.as_str())
        .chain([head.as_str()])
        .collect();
    start.sort_unstable();
    start.dedup();
    Ok(Some(start.iter().map(|id| format!("^{id}\n")).collect()))
}

/// 원본 설정에서 원격 주소와 커밋 이름·메일만 읽어 새로 적는다.
fn write_settings(until: Instant, repo: &Path, tmp: &Path) -> Result<(), String> {
    let found = settings(
        until,
        repo,
        r"^(remote\.origin\.url|user\.name|user\.email)$",
    )?;
    // 같은 이름이 여럿이면 원격은 첫 주소(git 이 받아 오는 곳), 나머지는 마지막 값이다.
    let first = |k: &str| found.iter().find(|(n, _)| n == k);
    let last = |k: &str| found.iter().rfind(|(n, _)| n == k);
    for key in ["user.name", "user.email"] {
        if let Some((_, Some(v))) = last(key)
            && !v.is_empty()
            && !v.chars().any(char::is_control)
        {
            must(until, At::New(tmp), &["config", key, v])?;
        }
    }
    let Some((_, url)) = first("remote.origin.url") else {
        return Ok(());
    };
    match url.as_deref().and_then(clean_url) {
        Some(url) => {
            must(until, At::New(tmp), &["config", "remote.origin.url", &url])?;
            let all = "+refs/heads/*:refs/remotes/origin/*";
            must(until, At::New(tmp), &["config", "remote.origin.fetch", all])?;
        }
        None => {
            eprintln!("[workspace] origin 주소가 옮길 수 있는 꼴이 아니다 — 복제의 원격을 비운다")
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "thread_clone_tests.rs"]
mod tests;
