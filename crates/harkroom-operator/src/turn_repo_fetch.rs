//! 샌드박스의 명령이 부탁한 저장소 받기를 오퍼레이터가 대신 한다. **아직 부르는 곳이 없다** — 어느 턴에서도 켜져 있지 않다.
//!
//! ```text
//! 오퍼레이터(샌드박스 밖)  github.com ──fetch──▶ <root>/<에이전트>/<owner>/<name>.git
//!                                                   │ 읽기로만, 그 명령에 허락된 것만
//! 샌드박스 안의 git          /repos/<owner>/<name>.git ──clone·fetch──▶ 작업 폴더
//! ```
//!
//! 흐름: ① 이름과 브랜치의 꼴 ② 턴 임대 ③ 서버 `POST /agent/pr-status-checks` — `pr.status` 와 같은 저장소 허락이다. 200 이
//! 아니면 `git` 을 부르지 않는다 ④ 머지와 같은 `gh` 계정 ⑤ 그 이름의 저장소가 맞는지 `gh` 로 본다 — GitHub 은 이름이 바뀐
//! 저장소를 옛 이름으로도 내주고, 주소를 넘기지 않아 `git` 은 알 수 없다 ⑥ 원격의 기본 브랜치를 읽고 받는다.
//!
//! 지키는 것:
//! - 작업 폴더는 읽지도 쓰지도 않는다. `git` 은 빈 폴더에서, 사람과 시스템의 설정 없이 돈다.
//! - 주소는 허락된 이름으로 새로 조립한다. https 만 쓰고 다른 주소로 넘어가지 않는다.
//! - 하위 모듈과 LFS 는 받지 않는다. 얕게 받지 않는다. 받은 객체는 검사한다(`fsckObjects`).
//! - 토큰은 자식 `git` 의 환경 변수로만 간다. 인자·저장소의 설정·답·로그에 싣지 않는다.
//! - 시간·크기·한꺼번에 도는 수에 상한이 있다([`Limits`]).
//! - 샌드박스에 보이는 것은 이 턴이 받은 저장소 가운데 명령을 띄우는 그때도 허락된 것뿐이다([`TurnRepoFetch::for_box`]).
use crate::merge::is_repo;
use crate::pr_gate::GhTokens;
use crate::push::{TOKEN_ENV, USER_ENV, cred_args_for, default_branch_of, is_branch};
use crate::turn_gh_read::{EmptyDir, RunGh, Slot, drain, repo_is_here};
use crate::turn_git_credential::GIT_CREDENTIAL_HOST;
use crate::turn_leases::TurnLease;
use crate::turn_merge::Post;
use crate::turn_pr_status::{Out, TurnPrStatus, fail_with, message};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// 서버에 허락을 물을 때의 이름. 감사에 남는다.
const READ: &str = "repo.fetch";
/// 한 턴이 받아 볼 수 있는 저장소.
pub const PER_TURN: usize = 16;
/// 받는 중인 것과 물러난 것을 두는 폴더. 소유자 이름은 `.` 로 시작하지 않아 겹치지 않는다.
const WORK: &str = ".work";
/// 묶음이 이보다 많아지면 처음부터 새로 받는다 — `gc` 는 돌리지 않는다(읽고 있는 샌드박스가 있을 수 있다).
const PACKS_MAX: usize = 100;
/// 이만큼 받지 않은 저장소는 지운다.
const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);
/// 물러난 것을 지우기까지. 샌드박스의 명령 하나가 도는 시간보다 길다.
const KEEP_OLD: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// 저장소 하나의 크기.
    pub bytes: u64,
    /// 받기 하나의 시간.
    pub time: Duration,
    /// 한꺼번에 도는 받기.
    pub at_once: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 4 * 1024 * 1024 * 1024,
            time: Duration::from_secs(10 * 60),
            at_once: 2,
        }
    }
}

/// 받아 둘 수 있는 이름인가 — 소문자 `owner/name`. 폴더 이름이 되므로 `.`·`..` 과 `.git` 으로 끝나는 것은 받지 않는다.
pub(crate) fn is_store_name(repo: &str) -> bool {
    is_repo(repo)
        && !repo.bytes().any(|b| b.is_ascii_uppercase())
        && repo
            .split_once('/')
            .is_some_and(|(_, n)| n != "." && n != ".." && !n.ends_with(".git"))
}

/// `dir` 아래에서 이 저장소의 자리. `repo` 는 [`is_store_name`] 을 지난 것이다.
pub(crate) fn store_in(dir: &Path, repo: &str) -> PathBuf {
    dir.join(format!("{repo}.git"))
}

fn is_agent_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 이 사용자만 여는 폴더. 이미 있으면 링크가 아닌 폴더여야 한다.
fn private_dir(at: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    match b.create(at) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if std::fs::symlink_metadata(at)?.is_dir() {
                Ok(())
            } else {
                Err(io::ErrorKind::NotADirectory.into())
            }
        }
        r => r,
    }
}

/// 폴더 안 파일을 하나씩 본다. 링크는 따라가지 않고, 도는 사이 사라진 것은 건너뛴다.
fn each_file(dir: &Path, f: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            each_file(&e.path(), f);
        } else {
            f(&e.path(), &m);
        }
    }
}

fn size_of(dir: &Path) -> u64 {
    let mut n = 0;
    each_file(dir, &mut |_, m| n += m.len());
    n
}

/// 도중에 끝난 `git` 이 남긴 잠금과 임시 묶음을 치운다. 이 저장소의 자물쇠를 쥔 채 부른다.
fn clear_leftovers(store: &Path) {
    each_file(store, &mut |p, _| {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(".lock") || name.starts_with("tmp_") {
            let _ = std::fs::remove_file(p);
        }
    });
}

fn packs_in(store: &Path) -> usize {
    std::fs::read_dir(store.join("objects/pack"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pack"))
        .count()
}

fn older_than(at: &Path, age: Duration) -> bool {
    std::fs::symlink_metadata(at)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|d| d > age)
}

/// 브랜치 이름이 이미 있는 것과 부딪혔다. 밖으로는 나가지 않는다.
const REF_CONFLICT: &str = "ref_conflict";

struct Ran {
    /// 상한에 걸려 끝냈으면 그 코드.
    cut: Option<&'static str>,
    ok: bool,
    out: String,
    err: String,
}

/// `git` 의 오류 글 → 코드. 글은 밖으로 내지 않는다.
fn code_of(err: &str) -> &'static str {
    let e = err.to_ascii_lowercase();
    let any = |xs: &[&str]| xs.iter().any(|x| e.contains(x));
    if any(&["couldn't find remote ref"]) {
        "no_branch"
    } else if any(&["cannot lock ref", "unable to update local ref"]) {
        REF_CONFLICT
    } else if any(&[
        "returned error: 301",
        "returned error: 302",
        "returned error: 303",
        "returned error: 307",
        "returned error: 308",
        "from redirection",
    ]) {
        "moved"
    } else if any(&[
        "authentication failed",
        "could not read username",
        "could not read password",
        "returned error: 401",
        "returned error: 403",
    ]) {
        "no_repo_access"
    } else if any(&["repository not found", "not found", "returned error: 404"]) {
        "not_found"
    } else if any(&["fsck error", "error in object", "error in packed object"]) {
        "bad_objects"
    } else {
        "fetch_failed"
    }
}

fn say(code: &str) -> &'static str {
    match code {
        "bad_request" => "repo.fetch needs repo (owner/name) and, optionally, a branch name",
        "not_granted" => {
            "this agent has no permission for that repository, so it cannot be fetched here (public repositories included)"
        }
        "no_lease" => "fetching is not available in this turn (no turn lease)",
        "unavailable" => {
            "the server could not be reached or gave no clear answer, so nothing was fetched"
        }
        "no_repo_access" => "the GitHub account set for this repository cannot read it",
        "not_found" => "GitHub has no such repository",
        "no_branch" => "that repository has no such branch",
        "moved" => "that repository has moved to another address, so it was not fetched",
        "busy" => "too many fetches are running at once — try again in a moment",
        "too_many_repos" => "this turn has already fetched as many repositories as it can",
        "too_large" => "the repository is larger than the limit",
        "timed_out" => "the fetch took too long",
        "rate_limited" => "GitHub's rate limit was reached — try again later",
        "gh_failed" => "gh could not read this repository",
        "bad_objects" => "the repository has objects that git's checks refuse",
        "fetch_failed" => "git could not fetch this repository",
        other => message(other),
    }
}

struct Wanted {
    repo: String,
    branch: Option<String>,
}

fn parse(args: &Value) -> Option<Wanted> {
    let o = args.as_object()?;
    if o.keys().any(|k| !matches!(k.as_str(), "repo" | "branch")) {
        return None;
    }
    let repo = o.get("repo")?.as_str()?.to_ascii_lowercase();
    let branch = match o.get("branch") {
        None => None,
        Some(b) => Some(b.as_str().filter(|b| is_branch(b))?.to_string()),
    };
    is_store_name(&repo).then_some(Wanted { repo, branch })
}

#[derive(Clone)]
pub struct TurnRepoFetch {
    tokens: GhTokens,
    gh: RunGh,
    git: String,
    /// 이 아래에 에이전트마다 폴더가 하나씩 있다.
    root: PathBuf,
    limits: Limits,
    /// 받는 곳의 프로토콜과 호스트. 시험만 바꾼다.
    from: (&'static str, String),
    busy: Arc<AtomicUsize>,
    /// 저장소 폴더마다 하나. 쥔 쪽만 쓴다.
    stores: Arc<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>>,
    /// 턴 임대 → 그 턴이 받은 저장소.
    turns: Arc<Mutex<HashMap<String, BTreeSet<String>>>>,
}

impl TurnRepoFetch {
    /// `root` 는 이 사용자만 여는, 이미 있는 폴더다.
    pub fn new(
        tokens: GhTokens,
        gh: RunGh,
        git: String,
        root: &Path,
        limits: Limits,
    ) -> io::Result<Self> {
        Ok(Self {
            tokens,
            gh,
            git,
            root: std::fs::canonicalize(root)?,
            limits,
            from: ("https", GIT_CREDENTIAL_HOST.into()),
            busy: Arc::default(),
            stores: Arc::default(),
            turns: Arc::default(),
        })
    }

    /// 이 에이전트의 저장소들이 있는 폴더. 도우미의 `repos` 칸에 준다.
    pub fn dir_of(&self, agent_id: &str) -> Option<PathBuf> {
        is_agent_id(agent_id).then(|| self.root.join(agent_id))
    }

    /// `{repo, branch?}` 하나를 받는다. 브랜치가 없으면 모든 브랜치와 태그다. 되면 `{repo, path, default}`, 안 되면
    /// `{error: {code, message}}`. `path` 는 샌드박스 안의 자리다.
    pub fn handle(
        &self,
        agent_id: &str,
        args: &Value,
        lease: Option<&TurnLease>,
        post: Post<'_>,
        log: &dyn Fn(&str),
    ) -> Out {
        let Some(w) = parse(args) else {
            return fail_with("bad_request", say("bad_request"));
        };
        let r = self.fetch(agent_id, &w, lease, post);
        let end = match &r {
            Ok(_) => "ok",
            Err(code) => code,
        };
        log(&format!("{READ}: {} {end} agent={agent_id}", w.repo));
        r.or_else(|code| fail_with(code, say(code)))
    }

    /// 지금 띄우는 명령에 보일 저장소. 이 턴이 받은 것마다 허락을 다시 묻고, 분명한 허락이 없으면 뺀다.
    pub fn for_box(
        &self,
        agent_id: &str,
        lease: Option<&TurnLease>,
        post: Post<'_>,
    ) -> Vec<String> {
        let Some(lease) = lease.filter(|l| l.agent_id == agent_id) else {
            return Vec::new();
        };
        let mine = lock(&self.turns)
            .get(&lease.lease_id)
            .cloned()
            .unwrap_or_default();
        mine.into_iter()
            .filter(|r| allowed(lease, r, post).is_ok())
            .collect()
    }

    /// 턴이 끝났다.
    pub fn end(&self, lease_id: &str) {
        lock(&self.turns).remove(lease_id);
    }

    fn fetch(
        &self,
        agent_id: &str,
        w: &Wanted,
        lease: Option<&TurnLease>,
        post: Post<'_>,
    ) -> Result<Value, &'static str> {
        let lease = lease.filter(|l| l.agent_id == agent_id).ok_or("no_lease")?;
        let dir = self.dir_of(agent_id).ok_or("bad_request")?;
        let _slot = Slot(&self.busy);
        if self.busy.fetch_add(1, Ordering::SeqCst) >= self.limits.at_once {
            return Err("busy");
        }
        allowed(lease, &w.repo, post)?;
        let full = lock(&self.turns)
            .get(&lease.lease_id)
            .is_some_and(|t| t.len() >= PER_TURN && !t.contains(&w.repo));
        if full {
            return Err("too_many_repos");
        }
        let cred = self.tokens.token_for(&w.repo).map_err(|f| f.code)?;
        repo_is_here(&self.gh, &w.repo, &cred.token)?;
        let env = [
            (USER_ENV.to_string(), cred.login),
            (TOKEN_ENV.to_string(), cred.token),
        ];
        let store = store_in(&dir, &w.repo);
        let mine = lock(&self.stores).entry(store.clone()).or_default().clone();
        let _held = lock(&mine);
        let default = self.bring(&dir, &store, w, &env)?;
        lock(&self.turns)
            .entry(lease.lease_id.clone())
            .or_default()
            .insert(w.repo.clone());
        Ok(json!({
            "repo": w.repo,
            "path": format!("/repos/{}.git", w.repo),
            "default": default,
        }))
    }

    /// 저장소를 받는다. 처음이면 옆에서 다 받은 뒤 제자리로 옮긴다 — 반만 받은 것은 보이지 않는다.
    fn bring(
        &self,
        dir: &Path,
        store: &Path,
        w: &Wanted,
        env: &[(String, String)],
    ) -> Result<Option<String>, &'static str> {
        let io = |_: io::Error| "fetch_failed";
        let end = Instant::now() + self.limits.time;
        let url = format!("{}://{}/{}.git", self.from.0, self.from.1, w.repo);
        let work = dir.join(WORK);
        for d in [dir, &work, store.parent().ok_or("fetch_failed")?] {
            private_dir(d).map_err(io)?;
        }
        self.sweep(dir);

        let mut ask = self.net_args();
        ask.extend(["ls-remote", "--symref", &url, "HEAD"].map(String::from));
        let heads = self.git(&ask, env, end, None)?;
        let default = default_branch_of(&heads.out).filter(|b| is_branch(b));

        let have = std::fs::symlink_metadata(store).is_ok_and(|m| m.is_dir());
        let again = have && packs_in(store) < PACKS_MAX && size_of(store) < self.limits.bytes;
        let fresh = work.join(crate::runners::new_incarnation_id().map_err(|_| "fetch_failed")?);
        let at: &Path = if again { store } else { &fresh };
        let done = self.fill(at, &url, w.branch.as_deref(), default.as_deref(), env, end);
        if let Err(e) = done {
            let e = if e == REF_CONFLICT { "fetch_failed" } else { e };
            if again {
                clear_leftovers(at);
            } else {
                let _ = std::fs::remove_dir_all(at);
            }
            return Err(e);
        }
        if !again {
            if have {
                // 읽고 있는 샌드박스가 있을 수 있어 지우지 않고 물린다. 나이는 물린 때부터 센다.
                let old = fresh.with_extension("old");
                std::fs::rename(store, &old).map_err(io)?;
                let _ = std::fs::File::open(&old).and_then(|f| f.set_modified(SystemTime::now()));
            }
            std::fs::rename(&fresh, store).map_err(io)?;
        }
        Ok(default)
    }

    fn fill(
        &self,
        at: &Path,
        url: &str,
        branch: Option<&str>,
        default: Option<&str>,
        env: &[(String, String)],
        end: Instant,
    ) -> Result<(), &'static str> {
        let here = format!("--git-dir={}", at.to_str().ok_or("fetch_failed")?);
        if !at.exists() {
            let mut init = guard_args();
            init.push(here.clone());
            init.extend(["init", "--quiet", "--bare", "--template="].map(String::from));
            self.git(&init, &[], end, None)?;
        }
        clear_leftovers(at);
        // 저장소의 설정은 늘 이것이다. 이 파일의 시각이 마지막으로 받은 때다.
        std::fs::write(
            at.join("config"),
            "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
        )
        .map_err(|_| "fetch_failed")?;
        let get = |refs: &[String], more: &[&str]| {
            let mut a = self.net_args();
            a.push(here.clone());
            a.extend(
                [
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-recurse-submodules",
                    "--no-write-fetch-head",
                    "--refmap=",
                ]
                .map(String::from),
            );
            a.extend(more.iter().map(|m| m.to_string()));
            a.push(url.to_string());
            a.extend_from_slice(refs);
            self.git(&a, env, end, Some(at))
        };
        let all = ["heads", "tags"].map(|k| format!("+refs/{k}/*:refs/{k}/*"));
        match branch {
            Some(b) => {
                let one = [format!("+refs/heads/{b}:refs/heads/{b}")];
                // `a` 가 사라지고 `a/b` 가 생긴 것처럼 이름이 부딪히면 모두 맞춰야 풀린다.
                match get(&one, &[]) {
                    Err(REF_CONFLICT) => get(&all, &["--prune"])?,
                    r => r?,
                };
            }
            None => drop(get(&all, &["--prune"])?),
        }
        if let Some(b) = default {
            let mut head = guard_args();
            head.push(here);
            head.extend(["symbolic-ref", "HEAD"].map(String::from));
            head.push(format!("refs/heads/{b}"));
            self.git(&head, &[], end, None)?;
        }
        Ok(())
    }

    /// 오래 받지 않은 저장소와 물러난 것을 지운다. 누가 받는 중인 저장소는 건드리지 않는다.
    fn sweep(&self, dir: &Path) {
        let list = |d: &Path| -> Vec<PathBuf> {
            std::fs::read_dir(d)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        };
        for owner in list(dir) {
            let is_work = owner.ends_with(WORK);
            for d in list(&owner) {
                if is_work {
                    if older_than(&d, KEEP_OLD) {
                        let _ = std::fs::remove_dir_all(&d);
                    }
                } else if older_than(&d.join("config"), KEEP) {
                    let one = lock(&self.stores).entry(d.clone()).or_default().clone();
                    if let Ok(_held) = one.try_lock() {
                        let _ = std::fs::remove_dir_all(&d);
                    }
                }
            }
        }
    }

    /// 원격과 말하는 `git` 의 앞 인자.
    fn net_args(&self) -> Vec<String> {
        let mut a = guard_args();
        let allow = format!("protocol.{}.allow=always", self.from.0);
        for c in [
            allow.as_str(),
            "http.followRedirects=false",
            "fetch.fsckObjects=true",
            "transfer.fsckObjects=true",
            "fetch.unpackLimit=1",
            "fetch.recurseSubmodules=false",
            "fetch.uriProtocols=",
            "transfer.bundleURI=false",
            "gc.auto=0",
            "maintenance.auto=false",
        ] {
            a.extend(["-c".to_string(), c.to_string()]);
        }
        a.extend(cred_args_for(self.from.0, &self.from.1));
        a
    }

    /// `git` 하나를 끝까지 돌린다. `grows` 는 크기를 지켜볼 저장소다.
    fn git(
        &self,
        args: &[String],
        env: &[(String, String)],
        end: Instant,
        grows: Option<&Path>,
    ) -> Result<Ran, &'static str> {
        let home = EmptyDir::new().map_err(|_| "fetch_failed")?;
        let mut c = Command::new(&self.git);
        c.args(args)
            .env_clear()
            .envs([
                ("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin"),
                ("LC_ALL", "C"),
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_ATTR_NOSYSTEM", "1"),
                ("GIT_NO_REPLACE_OBJECTS", "1"),
            ])
            .env("GIT_CONFIG_GLOBAL", home.0.join("none"))
            .env("HOME", &home.0)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir(&home.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // `git` 이 띄운 것까지 한꺼번에 끝내려고 묶음을 따로 둔다.
            c.process_group(0);
            if grows.is_some() {
                let most = self.limits.bytes as libc::rlim_t;
                // SAFETY: 자식에서 async-signal-safe 한 부름 하나만 한다.
                unsafe {
                    c.pre_exec(move || {
                        let l = libc::rlimit {
                            rlim_cur: most,
                            rlim_max: most,
                        };
                        if libc::setrlimit(libc::RLIMIT_FSIZE, &l) == 0 {
                            Ok(())
                        } else {
                            Err(io::Error::last_os_error())
                        }
                    });
                }
            }
        }
        let mut child = c.spawn().map_err(|_| "fetch_failed")?;
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let out = std::thread::spawn(move || out.map(|o| drain(o, 64 * 1024, false).0));
        let err = std::thread::spawn(move || err.map(|e| drain(e, 64 * 1024, true).0));
        // 파일 하나의 상한에 걸린 `git` 은 까닭을 말하지 않고 끝난다. 그때 크기가 딱 상한이다.
        let over = || grows.is_some_and(|d| size_of(d) >= self.limits.bytes);
        let (mut cut, mut looked) = (None, Instant::now());
        let ok = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s.success(),
                Ok(None) => {}
                Err(_) => cut = Some("fetch_failed"),
            }
            if Instant::now() >= end {
                cut = Some("timed_out");
            } else if looked.elapsed() > Duration::from_millis(300) {
                if over() {
                    cut = Some("too_large");
                }
                looked = Instant::now();
            }
            if cut.is_some() {
                #[cfg(unix)]
                // SAFETY: 아직 거두지 않은 자식의 묶음이라 번호가 다른 것일 수 없다.
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let text =
            |b: Option<Vec<u8>>| String::from_utf8_lossy(&b.unwrap_or_default()).into_owned();
        let ran = Ran {
            // 지켜보는 사이에 끝났을 수 있다.
            cut: cut.or_else(|| over().then_some("too_large")),
            ok,
            out: text(out.join().unwrap_or_default()),
            err: text(err.join().unwrap_or_default()),
        };
        match ran.cut {
            Some(code) => Err(code),
            None if !ran.ok => Err(code_of(&ran.err)),
            None => Ok(ran),
        }
    }
}

/// 모든 `git` 의 앞 인자 — 훅도 접속도 없다.
fn guard_args() -> Vec<String> {
    [
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "protocol.allow=never",
    ]
    .map(String::from)
    .to_vec()
}

/// 서버가 물은 그 이름을 허락했을 때만 `Ok`.
fn allowed(lease: &TurnLease, repo: &str, post: Post<'_>) -> Result<(), &'static str> {
    let said = TurnPrStatus::ask_read(lease, repo, None, READ, post)?;
    if said == repo {
        Ok(())
    } else {
        Err("unavailable")
    }
}

#[cfg(all(test, unix))]
#[path = "turn_repo_fetch_tests.rs"]
mod tests;
