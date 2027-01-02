//! 스레드별 복제 폴더(`<뿌리>/<이름>-git` 안에 제 `.git` 을 가진 것)의 정리.
//!
//! - 복제인지는 폴더 **밖**의 시작 목록([`refs_file`])으로 정한다. 폴더 안의 `.git` 에는 묻지 않는다 — 에이전트가 쓰는 자리다.
//! - 시작 목록은 복제할 때 있던 커밋이다. 한 줄에 `^<커밋>` 하나 — 그대로 `git rev-list --stdin` 의 입력이 된다. 이 파일의 수정
//!   시각은 폴더를 마지막으로 턴에 내준 때다([`note_use`]).
//! - 지우기 전에 [`inspect`] 가 본다: 커밋하지 않은 변경이 없고, 모든 커밋이 origin 이나 시작 목록에 있고, 그 답을 믿을 수 있는
//!   저장소인가. 하나라도 아니거나 모르겠으면 남긴다.
//! - 지워지는 것: `.gitignore` 로 무시되는 파일과 reflog 에만 남은 커밋은 보지 않는다(`docs/operations.md`).
//! - 폴더를 턴에 내주는 쪽과 같은 잠금 안에서, 살피는 사이 아무도 쓰지 않았는지 다시 보고 이름을 바꾼 뒤 지운다.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};

use crate::thread_clone::PARTIAL;
use crate::workdir_mark::{SAFE_GIT_ARGS, git_env};

/// 이만큼 안 쓴 폴더만 지운다. 오퍼레이터는 며칠 쉰 스레드만 지워 달라고 하므로, 그보다 새로 쓴 흔적은 다른 러너의 턴이다.
const IDLE: Duration = Duration::from_secs(24 * 60 * 60);
/// git 호출 하나·폴더 훑기의 시한.
const LIMIT: Duration = Duration::from_secs(60);
/// 폴더 훑기에서 보는 항목 수 상한.
const MAX_ENTRIES: usize = 500_000;
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
const TRASH: &str = ".removing";
/// 러너 프로세스끼리의 잠금 파일 수.
const LOCKS: u16 = 256;

/// 남기는 까닭(러너 로그에 적는다).
pub type Why = &'static str;

/// 스레드 폴더의 뿌리 — `workspace_base_dir` 바로 아래 이름. 실제 경로로 견주고, 폴더가 이미 없으면 적힌 글자로 견준다.
pub fn thread_root(base: &Path, workspace_dir: &Path) -> Option<PathBuf> {
    let real = (fs::canonicalize(base), fs::canonicalize(workspace_dir));
    let rel = match &real {
        (Ok(b), Ok(w)) => w.strip_prefix(b),
        _ => workspace_dir.strip_prefix(base),
    }
    .ok()?;
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(base.join(rel.components().next()?))
}

/// 시작 목록이 있는 폴더 — 작업 폴더 뿌리의 실제 자리 옆 `thread-clones/`.
pub(crate) fn records_dir(root: &Path) -> Option<PathBuf> {
    let base = fs::canonicalize(root.parent()?).ok()?;
    Some(base.parent()?.join("thread-clones"))
}

/// 복제 폴더 `root` 의 시작 목록.
pub fn refs_file(root: &Path) -> Option<PathBuf> {
    let mut name = root.file_name()?.to_owned();
    name.push(".refs");
    Some(records_dir(root)?.join(name))
}

/// `-git` 폴더가 무엇인가.
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Clone,
    /// worktree 등 — 복제가 아니다.
    Other,
    /// 제 저장소가 있는데 시작 목록이 없거나 읽지 못한다.
    Unknown,
}

pub fn kind_of(root: &Path) -> Kind {
    if !root
        .file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with("-git"))
    {
        return Kind::Other;
    }
    let absent = |r: std::io::Result<fs::Metadata>| match r {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    };
    let Some(refs) = refs_file(root) else {
        return Kind::Unknown;
    };
    match absent(fs::symlink_metadata(refs)) {
        Ok(Some(_)) => return Kind::Clone,
        Ok(None) => {}
        Err(()) => return Kind::Unknown,
    }
    match absent(fs::symlink_metadata(root.join(".git"))) {
        Ok(None) => Kind::Other,
        Ok(Some(m)) if m.is_file() => Kind::Other,
        _ => Kind::Unknown,
    }
}

/// 잠금 파일 — 버릴 때 **풀고** 닫는다.
///
/// 닫기만 하면 늦게 풀릴 수 있다. 다른 스레드가 그때 막 띄운 자식은 제 프로그램으로 바뀌기 전까지 이 파일을 함께 열고 있고,
/// 잠금은 연 쪽이 모두 닫아야 풀린다.
pub(crate) struct LockFile(File);

impl std::ops::Deref for LockFile {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for LockFile {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// 러너 프로세스끼리의 잠금 파일. 폴더마다 나뉘도록 이름의 해시로 [`LOCKS`] 개 가운데 하나를 고른다 — 지우지 않으므로 늘지 않게 한다.
/// 해시가 같은 다른 폴더는 함께 기다린다.
fn lock_file(root: &Path) -> std::io::Result<LockFile> {
    let dir = records_dir(root).ok_or(ErrorKind::InvalidInput)?;
    let name = root.file_name().ok_or(ErrorKind::InvalidInput)?;
    let hash = Sha256::digest(name.as_encoded_bytes());
    let n = u16::from_be_bytes([hash[0], hash[1]]) % LOCKS;
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("lock-{n}")))
        .map(LockFile)
}

/// 러너 프로세스끼리의 잠금 — 쥐고 있는 동안이 잠금이다.
pub(crate) fn lock_records(root: &Path) -> std::io::Result<LockFile> {
    let f = lock_file(root)?;
    f.lock()?;
    Ok(f)
}

/// 복제 폴더를 턴에 내준다고 적는다. 복제가 아니면 아무것도 하지 않는다. 부르는 쪽이 만들기 잠금을 쥐고 있다.
pub(crate) fn note_use_locked(root: &Path) -> Result<(), String> {
    let Some(refs) = refs_file(root).filter(|p| p.exists()) else {
        return Ok(());
    };
    let fail = |e: std::io::Error| format!("{} 에 쓴 때를 적지 못했다: {e}", refs.display());
    let _one = lock_records(root).map_err(fail)?;
    match File::options().write(true).open(&refs) {
        Ok(f) => f.set_modified(SystemTime::now()).map_err(fail),
        // 기다리는 사이 지워졌다 — 부르는 쪽이 새로 만든다.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(fail(e)),
    }
}

/// 폴더 없이 남은 시작 목록을 치운다(지우거나 만들다 러너가 죽은 자리) — 남겨 두면 같은 이름으로 새로 만든 worktree 가 복제로 읽힌다.
/// 부르는 쪽이 만들기 잠금을 쥐고 있고, 폴더가 없다.
pub(crate) fn drop_stale_refs(root: &Path) -> Result<(), String> {
    let Some(refs) = refs_file(root).filter(|p| fs::symlink_metadata(p).is_ok()) else {
        return Ok(());
    };
    let fail = |e: std::io::Error| format!("{} 를 치우지 못했다: {e}", refs.display());
    let _one = lock_records(root).map_err(fail)?;
    if fs::symlink_metadata(root).is_ok() {
        return Ok(()); // 기다리는 사이 다른 러너가 만들었다.
    }
    fs::remove_file(&refs).map_err(fail)
}

/// [`note_use_locked`] 를 만들기 잠금부터 잡고 한다(세션 기록의 폴더를 그대로 쓰는 길).
pub fn note_use(base: &Path, workspace_dir: &Path) -> Result<(), String> {
    let Some(root) = thread_root(base, workspace_dir) else {
        return Ok(());
    };
    let _making = crate::workspace_git::making(&root);
    note_use_locked(&root)
}

fn last_used(refs: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(refs)
        .ok()
        .filter(fs::Metadata::is_file)?
        .modified()
        .ok()
}

/// 복제 폴더를 지운다. `busy` = 지금 그 스레드의 턴이 도는가. `forget` 은 폴더가 자리에서 빠진 직후(잠금 안) 부른다.
pub fn delete_clone(root: &Path, busy: &dyn Fn() -> bool, forget: &dyn Fn()) -> Result<(), Why> {
    let refs = refs_file(root).ok_or("뿌리를 모른다")?;
    let used = last_used(&refs).ok_or("시작 목록을 읽지 못했다")?;
    if busy()
        || !SystemTime::now()
            .duration_since(used)
            .is_ok_and(|d| d >= IDLE)
    {
        return Err("최근에 쓴 폴더다");
    }
    inspect(root, &refs, LIMIT)?;
    let mut trash = root.as_os_str().to_owned();
    trash.push(TRASH);
    let trash = PathBuf::from(trash);
    {
        let _making = crate::workspace_git::making(root);
        let _one = lock_records(root).map_err(|_| "잠금을 잡지 못했다")?;
        if busy() || last_used(&refs) != Some(used) {
            return Err("살피는 사이 턴이 시작됐다");
        }
        fs::rename(root, &trash).map_err(|_| "폴더를 옮기지 못했다")?;
        forget();
        let _ = fs::remove_file(&refs);
    }
    if let Err(e) = fs::remove_dir_all(&trash) {
        eprintln!("[cleanup] 복제 폴더를 다 지우지 못했다: {}", e.kind());
    }
    Ok(())
}

/// 만들거나 지우다 만 것(러너가 도중에 죽음)을 마저 지운다. 러너가 뜰 때와 스레드를 지울 때 부른다.
pub fn sweep(base: &Path) {
    sweep_trash(base);
    let mut left = false;
    for e in fs::read_dir(base).into_iter().flatten().flatten() {
        let name = e.file_name();
        let Some(root) = name
            .to_str()
            .and_then(|n| n.strip_suffix(PARTIAL))
            .filter(|n| n.ends_with("-git"))
            .map(|n| base.join(n))
        else {
            continue;
        };
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        // 잠금을 쥔 쪽이 있으면 지금 만드는 중이다 — 기다리지 않고 둔다.
        let Ok(one) = lock_file(&root) else { continue };
        if one.try_lock().is_err() {
            continue;
        }
        let mut trash = root.into_os_string();
        trash.push(TRASH);
        left |= fs::rename(e.path(), trash).is_ok();
    }
    if left {
        sweep_trash(base);
    }
    sweep_refs(base);
}

/// 폴더 없이 남은 시작 목록을 치운다 — 남으면 그 스레드는 정리할 때마다 살피지 못한 복제로 읽힌다.
fn sweep_refs(base: &Path) {
    let Some(records) = records_dir(&base.join("x")) else {
        return;
    };
    for e in fs::read_dir(records).into_iter().flatten().flatten() {
        let name = e.file_name();
        let Some(name) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".refs"))
            .filter(|n| n.ends_with("-git"))
        else {
            continue;
        };
        let root = base.join(name);
        let Ok(one) = lock_file(&root) else { continue };
        if one.try_lock().is_ok() && gone_everywhere(base, name) == Some(true) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// `name` 폴더가 `base` 에도 그 옆의 폴더들에도 없는가 — 옆에 있는 다른 뿌리도 같은 `thread-clones/` 를 쓴다. 모르겠으면 `None`.
fn gone_everywhere(base: &Path, name: &str) -> Option<bool> {
    let base = fs::canonicalize(base).ok()?;
    for e in fs::read_dir(base.parent()?).ok()? {
        match fs::symlink_metadata(e.ok()?.path().join(name)) {
            Ok(_) => return Some(false),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(_) => return None,
        }
    }
    Some(true)
}

fn sweep_trash(base: &Path) {
    let end = format!("-git{TRASH}");
    for e in fs::read_dir(base).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().ends_with(&end)
            && e.file_type().is_ok_and(|t| t.is_dir())
        {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

// ── 살피기 ───────────────────────────────────────────────────────────────────

/// [`SAFE_GIT_ARGS`] 에 더하는 것.
pub(crate) const EXTRA: [&str; 8] = [
    "-c",
    "core.excludesFile=/dev/null",
    "-c",
    "core.attributesFile=/dev/null",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "core.commitGraph=false",
];

pub(crate) fn safe_command() -> Command {
    let mut c = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            c.env_remove(k);
        }
    }
    c.args(SAFE_GIT_ARGS)
        .args(EXTRA)
        .envs(git_env())
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .stdin(Stdio::null());
    c
}

/// `root` 의 저장소에 묻는다. 저장소 자리와 작업 폴더는 우리가 정한다.
fn git(root: &Path, args: &[&str], stdin: Stdio, limit: Duration) -> Result<Vec<u8>, Why> {
    let more = EXTRA.iter().map(|a| a.as_ref());
    let more = more.chain(args.iter().map(|a| a.as_ref() as &std::ffi::OsStr));
    if let Some(mut c) = crate::box_git::command(root, limit, more) {
        c.stdin(stdin);
        return run(c, limit);
    }
    let mut c = safe_command();
    c.arg("--git-dir")
        .arg(root.join(".git"))
        .arg("--work-tree")
        .arg(root)
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(stdin);
    run(c, limit)
}

fn run(mut c: Command, limit: Duration) -> Result<Vec<u8>, Why> {
    match crate::pi_home::run_tree(c.stderr(Stdio::null()), MAX_OUTPUT, limit) {
        Ok((s, out)) if s.success() => Ok(out),
        _ => Err("git 이 저장소를 읽지 못했다"),
    }
}

/// 지워도 되는가. 하나라도 걸리거나 모르겠으면 까닭을 돌려준다.
fn inspect(root: &Path, refs: &Path, limit: Duration) -> Result<(), Why> {
    let dot = root.join(".git");
    if !fs::symlink_metadata(&dot).is_ok_and(|m| m.is_dir()) {
        return Err("제 저장소가 없다");
    }
    plain_layout(&dot)?;
    known_settings(root, &dot.join("config"), limit)?;

    let tracked = git(root, &["ls-files", "-v", "-z"], Stdio::null(), limit)?;
    if tracked
        .split(|b| *b == 0)
        .any(|l| !l.is_empty() && !l.starts_with(b"H "))
    {
        return Err("따로 표시한 파일이 있다");
    }
    let status = [
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=all",
    ];
    if !git(root, &status, Stdio::null(), limit)?.is_empty() {
        return Err("커밋하지 않은 변경이 있다");
    }
    submodules_untouched(root, limit)?;
    // 뒤의 `--not` 은 앞의 것을 되돌린다 — 표준 입력의 `^` 를 뒤집어 읽는 git 이 있다.
    let left = [
        "rev-list",
        "--max-count=1",
        "--ignore-missing",
        "--all",
        "HEAD",
        "--not",
        "--remotes=origin",
        "--not",
        "--stdin",
    ];
    if !git(root, &left, start_commits(refs)?.into(), limit)?.is_empty() {
        return Err("push 하지 않은 커밋이 있다");
    }
    no_other_repo(root, limit)
}

/// 서브모듈 자리가 커밋 그대로이고 그 폴더가 비어 있는가. 서브모듈 안에서 git 을 돌리지 않는다.
fn submodules_untouched(root: &Path, limit: Duration) -> Result<(), Why> {
    const CHANGED: Why = "서브모듈 자리에 변경이 있다";
    let staged = [
        "diff-index",
        "--cached",
        "--name-only",
        "-z",
        "--ignore-submodules=none",
        "HEAD",
    ];
    if !git(root, &staged, Stdio::null(), limit)?.is_empty() {
        return Err(CHANGED);
    }
    let files = git(root, &["ls-files", "-s", "-z"], Stdio::null(), limit)?;
    for line in files
        .split(|b| *b == 0)
        .filter(|l| l.starts_with(b"160000 "))
    {
        let path = line
            .splitn(2, |b| *b == b'\t')
            .nth(1)
            .and_then(|p| std::str::from_utf8(p).ok())
            .ok_or(CHANGED)?;
        match fs::read_dir(root.join(path)) {
            Ok(d) => {
                if d.count() > 0 {
                    return Err(CHANGED);
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Err(CHANGED),
        }
    }
    Ok(())
}

/// 시작 목록을 꼴까지 보고 처음으로 되감아 돌려준다.
fn start_commits(refs: &Path) -> Result<File, Why> {
    const BAD: Why = "시작 목록을 읽지 못했다";
    let mut f = File::open(refs).map_err(|_| BAD)?;
    let mut s = String::new();
    f.read_to_string(&mut s).map_err(|_| BAD)?;
    let ok = |l: &str| {
        l.strip_prefix('^')
            .is_some_and(|h| matches!(h.len(), 40 | 64) && h.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if s.is_empty() || !s.lines().all(ok) {
        return Err(BAD);
    }
    f.rewind().map_err(|_| BAD)?;
    Ok(f)
}

/// 이 폴더 하나로 끝나는 저장소이고, 하던 일(rebase 등)이 없는가.
fn plain_layout(dot: &Path) -> Result<(), Why> {
    // 있으면 안 되는 것.
    for name in [
        "commondir",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
    ] {
        match fs::symlink_metadata(dot.join(name)) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Err("하던 일이 남은 저장소다"),
        }
    }
    // 비어 있어야 하는 것. `info/refs` 는 git 이 스스로 쓴다.
    for (name, own) in [("worktrees", ""), ("modules", ""), ("info", "refs")] {
        let dir = match fs::read_dir(dot.join(name)) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err("저장소를 읽지 못했다"),
            Ok(d) => d,
        };
        for e in dir {
            if e.map_err(|_| "저장소를 읽지 못했다")?.file_name() != own {
                return Err("딸린 저장소나 따로 둔 규칙이 있다");
            }
        }
    }
    Ok(())
}

/// 저장소 설정이 아는 키뿐인가. 딸린 설정 파일은 따라가지 않는다.
fn known_settings(root: &Path, config: &Path, limit: Duration) -> Result<(), Why> {
    if !fs::symlink_metadata(config).is_ok_and(|m| m.is_file()) {
        return Err("저장소 설정을 읽지 못했다");
    }
    let list = ["config", "--no-includes", "--null", "--list", "--file"];
    let boxed = list.iter().map(|a| a.as_ref()).chain([config.as_os_str()]);
    let c = crate::box_git::command(root, limit, boxed).unwrap_or_else(|| {
        let mut c = safe_command();
        c.args(list)
            .arg(config)
            .current_dir(root.parent().unwrap_or(root));
        c
    });
    let out = String::from_utf8(run(c, limit)?).map_err(|_| "저장소 설정을 읽지 못했다")?;
    let all_known = out
        .split('\0')
        .filter(|l| !l.is_empty())
        .all(|l| l.split_once('\n').is_some_and(|(k, v)| known(k, v)));
    if all_known {
        Ok(())
    } else {
        Err("모르는 저장소 설정이 있다")
    }
}

fn known(key: &str, value: &str) -> bool {
    match key {
        "core.repositoryformatversion"
        | "core.logallrefupdates"
        | "core.ignorecase"
        | "core.precomposeunicode"
        | "gc.auto"
        | "maintenance.auto"
        | "user.name"
        | "user.email"
        | "push.default"
        | "push.autosetupremote"
        | "pull.rebase"
        | "pull.ff"
        | "commit.gpgsign"
        | "tag.gpgsign" => true,
        "core.bare" => value == "false",
        "extensions.objectformat" => matches!(value, "sha1" | "sha256"),
        "core.filemode" => cfg!(windows) || value == "true",
        "core.symlinks" => cfg!(windows) || value == "true",
        "remote.origin.url" => value.is_empty() || remote_host_url(value),
        "remote.origin.fetch" => value == "+refs/heads/*:refs/remotes/origin/*",
        // `gh` 가 적는 기본 저장소·기준 브랜치.
        "remote.origin.gh-resolved" => true,
        _ => {
            key.starts_with("branch.")
                && [".remote", ".merge", ".rebase", ".gh-merge-base"]
                    .iter()
                    .any(|e| key.ends_with(e))
        }
    }
}

/// 다른 기기의 주소인가 — 이 기기의 경로면 origin 에 있다고 push 한 것이 아니다.
fn remote_host_url(url: &str) -> bool {
    if let Some(rest) = ["https://", "ssh://"]
        .iter()
        .find_map(|s| url.strip_prefix(s))
    {
        return !rest.starts_with('/');
    }
    // `git@host:path`
    url.split_once(':')
        .is_some_and(|(host, path)| host.contains('@') && !host.contains('/') && !path.is_empty())
}

/// 폴더 안에 다른 저장소가 없는가. 링크는 따라가지 않는다. 다 보지 못하면 남긴다.
fn no_other_repo(root: &Path, limit: Duration) -> Result<(), Why> {
    const UNREAD: Why = "폴더를 다 살피지 못했다";
    let until = Instant::now() + limit;
    let mut seen = 0usize;
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        if Instant::now() > until {
            return Err(UNREAD);
        }
        let mut bare = 0;
        for e in fs::read_dir(&dir).map_err(|_| UNREAD)? {
            let e = e.map_err(|_| UNREAD)?;
            seen += 1;
            if seen > MAX_ENTRIES {
                return Err(UNREAD);
            }
            let name = e.file_name();
            if name.eq_ignore_ascii_case(".git") {
                if dir == root {
                    continue;
                }
                return Err("안에 다른 저장소가 있다");
            }
            if name == "HEAD" || name == "objects" || name == "refs" {
                bare += 1;
            }
            if e.file_type().map_err(|_| UNREAD)?.is_dir() {
                todo.push(e.path());
            }
        }
        if bare == 3 {
            return Err("안에 다른 저장소가 있다");
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "clone_cleanup_tests.rs"]
mod tests;
