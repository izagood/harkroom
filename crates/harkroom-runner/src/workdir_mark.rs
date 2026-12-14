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
    mark: String,
}

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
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

/// 폴더 하나의 지문 재료를 해시에 넣는다. git 저장소가 아니면 「없음」 한 줄.
fn feed(h: &mut Sha256, dir: &Path) {
    h.update(dir.to_string_lossy().as_bytes());
    h.update([0]);
    let Some(top) = git(dir, &["rev-parse", "--show-toplevel"]) else {
        h.update(b"-\0");
        return;
    };
    let top = PathBuf::from(String::from_utf8_lossy(&top).trim_end().to_string());
    // 커밋이 하나도 없는 저장소는 head 가 없다 — 빈 값으로 둔다.
    h.update(git(dir, &["rev-parse", "HEAD"]).unwrap_or_default());
    h.update([0]);
    let status = git(dir, &["status", "--porcelain", "-z"]).unwrap_or_default();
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
}

/// 폴더들의 지문(16진수). 차례·중복은 호출 쪽이 정리한다([`dirs_of`]).
pub fn mark(dirs: &[PathBuf]) -> String {
    let mut h = Sha256::new();
    for d in dirs {
        feed(&mut h, d);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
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
        Some(mark(&self.dirs) != self.mark)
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

type Resolver = Box<dyn Fn(&str) -> Scope + Send + Sync>;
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
