//! N2 — 작업 폴더 지문. 턴(멘션) 시작과 끝에 그 턴의 작업 폴더들을 지문으로 뜨고, **달라졌는지 한 칸**만 임대 끝 알림에 싣는다.
//!
//! - 지문 = 폴더마다 `커밋 head` + `고친 파일 목록`(`git status --porcelain`)과 그 파일들의 크기·수정 시각을 접은 sha256.
//!   파일 내용은 읽지 않는다. 지문·경로·파일 이름은 이 프로세스 밖으로 나가지 않는다 — 나가는 것은 `true`/`false` 뿐이다.
//! - 폴더 집합 = 그 턴의 고정 폴더(스레드 작업 폴더 등, 부르는 쪽이 준다) + 그 스레드의 턴이 만든 worktree
//!   ([`crate::cleanup_report::owned_worktrees`] — 그 턴의 기록에 `worktree add` 로 실행된 것만). 남의 worktree 는 들지 않는다.
//!   스레드의 worktree 목록은 러너 상태 폴더의 작은 파일에 적어 다음 턴(다른 러너 프로세스)이 잇는다.
//! - 끝에 새 worktree 가 생겼으면 그것만으로 달라진 것이다. 아니면 같은 집합의 지문을 다시 떠 견준다.
//! - git 저장소가 아닌 폴더·없는 폴더는 지문에 「없음」으로 들어간다(생기면 달라진 것). 뜰 폴더가 하나도 없고 새 worktree 도
//!   없으면 `None`(모름)이고 알림에 칸을 싣지 않는다 — 서버는 칸이 없으면 지금 판정 그대로다.
//! - 배선: 러너가 뜰 때 [`install`] 로 「스레드 열쇠 → 범위」를 한 번 건다. 안 걸렸으면(시험·옛 길) 아무것도 뜨지 않는다.
//! - 켬: 서버가 임대 발급 답에 `workdirMark` 를 실어 줄 때만(서버 스위치 켬) 뜬다. 꺼져 있으면 이 모듈은 git 을 부르지 않는다.
//! - 안전선: 작업 폴더는 에이전트가 쓸 수 있는 자리다. git 호출은 오퍼레이터 청소기(`workspace_cleanup/scan.rs`)와 같은 인자·
//!   환경([`SAFE_GIT_ARGS`]·[`git_env`])으로만 하고, 저장소 설정에 실행 칸이 있으면([`has_runnable_git_config`]) 그 폴더에서
//!   더 부르지 않고 지문 전체를 「모름」(`None`)으로 둔다.
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// 한 턴에 지문을 뜨는 폴더 수 상한 — 넘으면 앞에서부터 이만큼만(정렬된 차례).
pub const MAX_DIRS: usize = 24;
/// 스레드마다 기억하는 worktree 수 상한(오래된 것부터 버린다).
pub const MAX_REMEMBERED: usize = 64;
/// 지문에 크기·수정 시각을 넣는 고친 파일 수 상한(넘는 파일은 이름·상태만 든다).
pub const MAX_STAT_FILES: usize = 2000;

/// 그 턴의 폴더 범위 — 부르는 쪽이 멘션마다 짓는다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// 고정 폴더(스레드 작업 폴더·에이전트 workingDir). 없는 폴더가 섞여도 된다.
    pub base: Vec<PathBuf>,
    /// 이 스레드의 턴이 만든 worktree 목록 파일(한 줄에 경로 하나). 없으면 기억하지 않는다.
    pub store: Option<PathBuf>,
    /// `~/` 를 푸는 홈.
    pub home: String,
}

/// 턴 시작에 뜬 것 — 끝에 [`Started::finish`] 로 견준다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    scope: Scope,
    dirs: Vec<PathBuf>,
    /// `None` = 뜨지 못했다(실행 칸이 있거나 상태를 못 읽은 저장소) — 끝에도 견주지 않는다.
    mark: Option<String>,
}

/// 작업 폴더의 git 호출 앞에 붙이는 인자 — 오퍼레이터 청소기의 `SAFE_GIT_ARGS` 와 같은 줄이다(선택적 잠금을 잡지 않고,
/// 저장소 설정의 fsmonitor·hooks 를 덮는다). 이 모듈과 `cleanup_report` 의 git 호출은 모두 [`git_cmd`] 를 거친다.
pub const SAFE_GIT_ARGS: [&str; 7] = [
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "log.showSignature=false",
];

/// git 호출의 환경 — 시스템·전역 설정을 읽지 않고, 이 기기에 있는 것만 읽는다(원격에 닿지 않는다). 청소기의 `git_env` 와 같은 칸.
pub fn git_env() -> [(&'static str, &'static str); 6] {
    [
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        // 앞의 것을 모르는 옛 git 은 뒤의 것이 막는다.
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_ALLOW_PROTOCOL", "none"),
    ]
}

/// 샌드박스를 쓰는 기기에서는 거기서 읽는다([`crate::box_git`]).
pub(crate) fn git_cmd(dir: &Path, args: &[&str]) -> Command {
    if let Some(c) = crate::box_git::command(dir, crate::box_git::LIMIT, args) {
        return c;
    }
    let mut c = Command::new("git");
    c.args(SAFE_GIT_ARGS)
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(git_env())
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    c
}

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = git_cmd(dir, args).output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// 샌드박스로 읽는 기기인데 읽지 못하는 폴더인가 — 저장소가 아닌 것과 다르다.
fn unreadable(dir: &Path) -> bool {
    let probe = ["rev-parse", "--show-toplevel"];
    crate::box_git::command(dir, crate::box_git::LIMIT, probe).is_some_and(|mut c| {
        !matches!(
            c.stdout(Stdio::null()).status().map(|s| s.code()),
            Ok(Some(c)) if c != crate::box_git::FAILED
        )
    })
}

/// 저장소 설정에 인자로 끌 수 없는 실행 칸(`filter.<드라이버>.*`)이 있는가. 있거나 못 읽으면 true — 그 폴더에서는 git 을 더
/// 부르지 않는다. 설정 읽기는 그 칸을 부르지 않는다(청소기의 `has_runnable_git_config` 와 같은 판정: 「없음」= 종료 코드 1).
pub fn has_runnable_git_config(dir: &Path) -> bool {
    let code = git_cmd(dir, &["config", "--get-regexp", "^filter\\."])
        .stdout(Stdio::null())
        .status()
        .ok()
        .and_then(|s| s.code());
    code != Some(1)
}

/// `git status --porcelain -z` 출력에서 경로들(이름 바꿈의 옛 이름 포함). 상태 두 글자 + 공백 뒤가 경로다.
pub fn status_paths(z: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = z.split(|b| *b == 0).filter(|s| !s.is_empty());
    while let Some(rec) = it.next() {
        if rec.len() < 4 {
            continue;
        }
        out.push(String::from_utf8_lossy(&rec[3..]).into_owned());
        // 이름 바꿈·복사는 다음 칸이 옛 이름이다.
        if (matches!(rec[0], b'R' | b'C') || matches!(rec[1], b'R' | b'C'))
            && let Some(old) = it.next()
        {
            out.push(String::from_utf8_lossy(old).into_owned());
        }
    }
    out
}

/// 폴더 하나의 지문 재료를 해시에 넣는다. git 저장소가 아니면 「없음」 한 줄. 저장소 설정에 실행 칸이 있거나
/// 상태를 읽지 못했으면(객체가 이 기기에 없음 등) `false` — 부르는 쪽이 지문 전체를 버린다.
fn feed(h: &mut Sha256, dir: &Path) -> bool {
    h.update(dir.to_string_lossy().as_bytes());
    h.update([0]);
    let Some(top) = git(dir, &["rev-parse", "--show-toplevel"]) else {
        h.update(b"-\0");
        // 없는 폴더도 「없음」이다.
        return !dir.exists() || !unreadable(dir);
    };
    if has_runnable_git_config(dir) {
        return false;
    }
    let top = PathBuf::from(String::from_utf8_lossy(&top).trim_end().to_string());
    // 커밋이 하나도 없는 저장소는 head 가 없다 — 빈 값으로 둔다.
    h.update(git(dir, &["rev-parse", "HEAD"]).unwrap_or_default());
    h.update([0]);
    // 하위 모듈 안은 보지 않는다 — 그 안의 git 은 그 모듈의 설정으로 돈다.
    let Some(status) = git(
        dir,
        &["status", "--porcelain", "-z", "--ignore-submodules=all"],
    ) else {
        return false;
    };
    h.update(&status);
    h.update([0]);
    for p in status_paths(&status).into_iter().take(MAX_STAT_FILES) {
        if let Ok(m) = std::fs::symlink_metadata(top.join(&p)) {
            let at = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            h.update(m.len().to_le_bytes());
            h.update(at.to_le_bytes());
        } else {
            h.update(b"x");
        }
    }
    true
}

/// 폴더들의 지문(16진수). 차례·중복은 호출 쪽이 정리한다([`dirs_of`]). 폴더 하나라도 저장소 설정에 실행 칸이 있거나
/// 상태를 못 읽으면 `None`(모름) — 그 폴더의 상태를 읽지 않았으니 견줄 수 없다.
pub fn mark(dirs: &[PathBuf]) -> Option<String> {
    let mut h = Sha256::new();
    for d in dirs {
        if !feed(&mut h, d) {
            return None;
        }
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 목록 파일을 읽는다 — 절대 경로 줄만.
pub fn remembered(store: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(store)
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| l.starts_with('/') || l.get(1..3) == Some(":\\"))
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// 고정 폴더 + 기억한 worktree — 정렬·중복 제거 뒤 상한까지.
pub fn dirs_of(base: &[PathBuf], more: &[PathBuf]) -> Vec<PathBuf> {
    let set: BTreeSet<PathBuf> = base.iter().chain(more).cloned().collect();
    set.into_iter().take(MAX_DIRS).collect()
}

fn remember(store: &Path, all: &[PathBuf]) {
    let keep = &all[all.len().saturating_sub(MAX_REMEMBERED)..];
    let text: String = keep
        .iter()
        .map(|p| format!("{}\n", p.to_string_lossy()))
        .collect();
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(store, text) {
        eprintln!("[workdirMark] 목록을 적지 못했다 — {:?}", e.kind());
    }
}

impl Scope {
    /// 턴 시작 — 지금 지문을 뜬다. 뜰 폴더가 없어도 돌려준다(끝에 새 worktree 가 생겼는지는 볼 수 있다).
    pub fn start(self) -> Started {
        let more = self.store.as_deref().map(remembered).unwrap_or_default();
        let dirs = dirs_of(&self.base, &more);
        let mark = mark(&dirs);
        Started {
            scope: self,
            dirs,
            mark,
        }
    }
}

impl Started {
    /// 턴 끝 — 달라졌는가(`None` = 뜬 폴더가 없어 모름). `transcripts` 는 이 멘션의 턴이 쓴 기록(jsonl)이고, 거기서 이 턴이
    /// 만든 worktree 를 읽는다.
    pub fn finish(&self, transcripts: &[PathBuf]) -> Option<bool> {
        self.finish_with(transcripts, &crate::cleanup_report::git_worktree_paths)
    }

    /// [`Started::finish`] 에 worktree 목록 읽기를 갈아 끼울 수 있게 한 것(시험용).
    pub fn finish_with(
        &self,
        transcripts: &[PathBuf],
        list: &dyn Fn(&Path) -> Vec<String>,
    ) -> Option<bool> {
        let jsonl: Vec<PathBuf> = transcripts
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .cloned()
            .collect();
        let made: Vec<PathBuf> =
            crate::cleanup_report::owned_worktrees(&jsonl, &self.scope.home, list)
                .into_iter()
                .map(PathBuf::from)
                .collect();
        let known: BTreeSet<&PathBuf> = self.dirs.iter().collect();
        let fresh: Vec<PathBuf> = made.into_iter().filter(|p| !known.contains(p)).collect();
        if let (Some(store), false) = (self.scope.store.as_deref(), fresh.is_empty()) {
            let mut all = remembered(store);
            for p in &fresh {
                if !all.contains(p) {
                    all.push(p.clone());
                }
            }
            remember(store, &all);
        }
        if !fresh.is_empty() {
            return Some(true);
        }
        if self.dirs.is_empty() {
            return None;
        }
        // 시작에 못 떴으면 끝에도 뜨지 않는다. 끝에 못 뜨면(턴 도중 실행 칸이 생김) 모름이다.
        let before = self.mark.as_ref()?;
        Some(&mark(&self.dirs)? != before)
    }
}

/// 스레드의 worktree 목록 파일 — `<상태 폴더>/workdir-marks/<sha256(스레드 열쇠) 앞 24자>.txt`.
pub fn store_file(state_dir: &Path, thread_key: &str) -> PathBuf {
    let hex: String = Sha256::digest(thread_key.as_bytes())
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect();
    state_dir.join("workdir-marks").join(format!("{hex}.txt"))
}

/// 「턴 키 → 범위」.
pub type Resolver = Box<dyn Fn(&str) -> Scope + Send + Sync>;
static RESOLVER: OnceLock<Resolver> = OnceLock::new();

/// 「스레드 열쇠 → 범위」를 한 번 건다(러너 기동). 두 번째부터는 버린다.
pub fn install(resolve: Resolver) {
    let _ = RESOLVER.set(resolve);
}

/// 그 스레드의 턴 시작 지문 — 걸린 것이 없으면 `None`(아무것도 뜨지 않는다).
pub fn start_for(thread_key: &str) -> Option<Started> {
    RESOLVER.get().map(|r| r(thread_key).start())
}

#[cfg(test)]
#[path = "workdir_mark_tests.rs"]
mod tests;
