//! 디스크 여유가 모자라면 사람이 미리 적어 둔 폴더의 내용물을 비운다 — `HARKROOM_DISK_RECLAIM_DIRS`.
//!
//! 빌드 캐시처럼 다시 만들 수 있는 것이 디스크를 다 채우면 턴이 전부 실패한다. 오퍼레이터가 무엇을 지워도 되는지
//! 스스로 고르지 않는다 — 환경 변수에 적힌 폴더만, 그 내용물만 지운다(폴더 자체는 남긴다).
//!
//! 스위치: 환경 변수가 없거나 비어 있으면 아무것도 하지 않는다(스레드도 띄우지 않는다).
//!
//! [`INTERVAL`] 마다 다음이 모두 참일 때만 비운다([`should_reclaim`]):
//! - 목록이 비어 있지 않다
//! - 오퍼레이터 데이터 디렉터리가 놓인 디스크의 여유가 [`RECLAIM_BELOW_BYTES`] 밑이다(못 재면 비우지 않는다)
//! - 도는 `cargo`·`rustc` 프로세스가 없다(`ps` 를 못 돌리면 「있다」로 본다)
//!
//! 안전장치([`check_dir`]): 절대 경로가 아닌 것, `..` 이 든 것, 구성 요소가 [`MIN_COMPONENTS`] 개 미만인 것은 버린다.
//! 지키는 자리([`Protected`])는 두 갈래다:
//! - `guard` — 그 자리와 같거나 그 조상(`/` 포함)이면 버린다: 홈, `~/.harkroom-agent`, 에이전트 작업 폴더.
//!   (작업 폴더 **안**의 빌드 캐시는 비울 수 있어야 하므로 안쪽은 막지 않는다.)
//! - `deny_inside` — 같거나 조상이거나 **안쪽**이어도 버린다: 오퍼레이터 데이터 디렉터리(설정·토큰·턴 비밀·작업 폴더),
//!   claude·codex 계정 뿌리, 홈의 자격·설정 폴더([`HOME_DENY_INSIDE`]), 커뮤니티별 오퍼레이터 뿌리(`~/.harkroom-agent/c` 와
//!   색인에 적힌 뿌리 — 오퍼레이터는 커뮤니티마다 따로 뜨고 이 변수는 모두 같은 값을 읽는다).
//! - `agent_bases` — 그 바로 밑의 에이전트 상태 폴더([`is_agent_root_name`], 또는 `workspaces` 가 든 폴더)는
//!   `workspaces/<스레드 폴더>` **안쪽**만 받는다. 상태 폴더 자체·하네스 홈·기억 파일·`workspaces`·스레드 폴더는 버린다.
//!
//! 폴더 자체가 심볼릭 링크면 버리고, 실제 경로로 풀어 한 번 더 본다. `.git` 이 바로 밑에 있는 폴더(저장소·작업 트리의
//! 뿌리)도 버린다. 내용물을 지울 때 심볼릭 링크를 따라가지 않는다(링크만 지운다).
//!
//! 경로는 이 기기의 로그에만 적는다 — 서버로 가는 값에는 싣지 않는다.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

pub const ENV_DIRS: &str = "HARKROOM_DISK_RECLAIM_DIRS";
const GIB: u64 = 1024 * 1024 * 1024;
/// 여유가 이 밑이면 비운다.
pub const RECLAIM_BELOW_BYTES: u64 = 15 * GIB;
/// 재는 주기.
pub const INTERVAL: Duration = Duration::from_secs(300);
/// 경로 구성 요소(루트 빼고)의 최소 수 — `/a/b` 같은 얕은 자리는 받지 않는다.
pub const MIN_COMPONENTS: usize = 3;

/// 홈 바로 밑에서 안쪽까지 지키는 폴더 — 로그인·키·도구 설정이 사는 자리다.
pub const HOME_DENY_INSIDE: [&str; 8] = [
    ".ssh", ".gnupg", ".aws", ".kube", ".docker", ".config", ".claude", ".codex",
];

/// 지키는 자리. [`check_dir`] 가 경로 글자로만 견준다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protected {
    /// 같거나 조상이면 거절(안쪽은 허용).
    pub guard: Vec<PathBuf>,
    /// 같거나 조상이거나 안쪽이면 거절.
    pub deny_inside: Vec<PathBuf>,
    /// 에이전트 상태 폴더들이 놓인 자리 — 그 밑의 상태 폴더는 `workspaces/<스레드 폴더>` 안쪽만 받는다.
    pub agent_bases: Vec<PathBuf>,
}

/// 에이전트 상태 폴더 안에서 스레드 작업 폴더들이 놓인 자리의 이름.
const WORKSPACES: &str = "workspaces";

/// 에이전트 상태 폴더의 이름인가 — 끝이 계정 id(uuid) 꼴이다(`<id>` 또는 `<이름>-<id>`). 지운 에이전트의 폴더도 잡힌다.
pub fn is_agent_root_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.len() < 36 || !name.is_char_boundary(b.len() - 36) {
        return false;
    }
    let (head, id) = name.split_at(b.len() - 36);
    (head.is_empty() || head.ends_with('-'))
        && id.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// `base` 밑의 에이전트 상태 폴더에 닿는 경로면, `workspaces/<스레드 폴더>` 안쪽일 때만 받는다.
/// `is_root(상태 폴더 경로, 이름)` 이 그 첫 구성 요소가 상태 폴더인지 정한다.
fn check_agent_state(
    dir: &Path,
    base: &Path,
    is_root: &dyn Fn(&Path, &str) -> bool,
) -> Result<(), &'static str> {
    let Ok(rel) = dir.strip_prefix(base) else {
        return Ok(());
    };
    let parts: Vec<&OsStr> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect();
    let Some(first) = parts.first() else {
        return Ok(());
    };
    if !is_root(&base.join(first), &first.to_string_lossy()) {
        return Ok(());
    }
    // <상태 폴더>/workspaces/<스레드 폴더>/<그 안> — 구성 요소 넷부터다.
    if parts.len() >= 4 && parts[1] == OsStr::new(WORKSPACES) {
        return Ok(());
    }
    Err("에이전트 상태 폴더다(스레드 작업 폴더 안쪽만 비운다)")
}

impl Protected {
    /// 이 기기의 지키는 자리. `working_dirs` 는 에이전트 작업 폴더(절대 경로가 아닌 것은 버린다).
    pub fn for_device(
        home: &Path,
        data_dir: &Path,
        account_roots: &[PathBuf],
        working_dirs: &[PathBuf],
        community_roots: &[PathBuf],
    ) -> Self {
        let agent_base = home.join(".harkroom-agent");
        let mut guard = vec![home.to_path_buf(), agent_base.clone()];
        guard.extend(working_dirs.iter().filter(|p| p.is_absolute()).cloned());
        let mut deny_inside = vec![data_dir.to_path_buf()];
        deny_inside.extend(account_roots.iter().filter(|p| p.is_absolute()).cloned());
        deny_inside.extend(HOME_DENY_INSIDE.iter().map(|n| home.join(n)));
        // 다른 커뮤니티의 오퍼레이터 뿌리 — 기본 자리 전체와, 색인에 적힌(옮긴) 뿌리.
        deny_inside.push(agent_base.join("c"));
        deny_inside.extend(community_roots.iter().filter(|p| p.is_absolute()).cloned());
        Self {
            guard,
            deny_inside,
            agent_bases: vec![agent_base],
        }
    }

    /// 실제 경로(canonicalize)로 푼 것을 덧붙인다 — 링크를 거쳐 닿는 길까지 막는다. 못 푸는(없는) 자리는 글자 그대로 둔다.
    fn with_real_paths(&self) -> Self {
        let widen = |v: &[PathBuf]| {
            let mut out = v.to_vec();
            for p in v {
                if let Ok(real) = std::fs::canonicalize(p)
                    && !out.contains(&real)
                {
                    out.push(real);
                }
            }
            out
        };
        Self {
            guard: widen(&self.guard),
            deny_inside: widen(&self.deny_inside),
            agent_bases: widen(&self.agent_bases),
        }
    }
}

/// 환경 변수 값을 플랫폼 경로 구분자로 나눈다. 빈 칸은 버린다.
pub fn parse_dirs(raw: Option<&OsStr>) -> Vec<PathBuf> {
    match raw {
        Some(v) => std::env::split_paths(v)
            .filter(|p| !p.as_os_str().is_empty())
            .collect(),
        None => Vec::new(),
    }
}

/// 이 폴더를 비워도 되는가(경로 글자만 본다 — 디스크를 읽지 않는다). 안 되면 까닭.
pub fn check_dir(dir: &Path, protected: &Protected) -> Result<(), &'static str> {
    if !dir.is_absolute() {
        return Err("절대 경로가 아니다");
    }
    if dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("`..` 이 들어 있다");
    }
    let depth = dir
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if depth < MIN_COMPONENTS {
        return Err("경로가 너무 얕다");
    }
    // `starts_with` 는 구성 요소 단위다 — 같은 자리와 조상(`/` 포함)을 함께 잡는다.
    if protected.guard.iter().any(|g| g.starts_with(dir)) {
        return Err("지키는 자리이거나 그 조상이다");
    }
    if protected
        .deny_inside
        .iter()
        .any(|d| d.starts_with(dir) || dir.starts_with(d))
    {
        return Err("지키는 자리이거나 그 조상·안쪽이다");
    }
    for base in &protected.agent_bases {
        check_agent_state(dir, base, &|_, name| is_agent_root_name(name))?;
    }
    Ok(())
}

/// 이름이 id 꼴이 아니어도 `workspaces` 가 든 폴더는 에이전트 상태 폴더로 본다(디스크를 읽는다).
fn check_agent_state_on_disk(dir: &Path, protected: &Protected) -> Result<(), &'static str> {
    for base in &protected.agent_bases {
        check_agent_state(dir, base, &|root, name| {
            is_agent_root_name(name) || std::fs::symlink_metadata(root.join(WORKSPACES)).is_ok()
        })?;
    }
    Ok(())
}

/// 세 조건이 모두 참일 때만 비운다. 여유를 못 쟀으면(`None`) 비우지 않는다.
pub fn should_reclaim(dir_count: usize, free: Option<u64>, build_running: bool) -> bool {
    dir_count > 0 && free.is_some_and(|f| f < RECLAIM_BELOW_BYTES) && !build_running
}

/// `ps -axo comm=` 출력에 실행 파일 이름이 정확히 `cargo`·`rustc` 인 줄이 있는가.
pub fn has_build_process(ps_out: &str) -> bool {
    ps_out.lines().any(|l| {
        let name = l.trim().rsplit('/').next().unwrap_or("");
        name == "cargo" || name == "rustc"
    })
}

/// 지금 빌드가 도는가. `ps` 를 못 돌리면 「돈다」로 본다(지우지 않는 쪽).
fn build_running() -> bool {
    match std::process::Command::new("ps")
        .args(["-axo", "comm="])
        .output()
    {
        Ok(o) if o.status.success() => has_build_process(&String::from_utf8_lossy(&o.stdout)),
        _ => true,
    }
}

/// 폴더의 내용물을 지운다(폴더는 남긴다). 심볼릭 링크는 링크만 지운다. 한 항목이 실패하면 로그만 남기고 계속한다.
pub fn empty_dir(dir: &Path, log: &dyn Fn(&str)) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            log(&format!("디스크 비우기: 못 읽음 {} — {e}", dir.display()));
            return;
        }
    };
    for entry in entries {
        let res = entry.and_then(|ent| {
            let path = ent.path();
            // `file_type` 은 링크를 따라가지 않는다 — 폴더를 가리키는 링크는 여기서 폴더가 아니다.
            if ent.file_type()?.is_dir() {
                // `remove_dir_all` 도 안쪽 링크를 따라가지 않는다.
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            }
        });
        if let Err(e) = res {
            log(&format!("디스크 비우기: 항목 실패 {} — {e}", dir.display()));
        }
    }
}

/// 목록에서 안전장치를 지난 폴더만 비운다. 비운 폴더 수를 돌려준다. 없는 폴더는 조용히 건너뛴다.
pub fn reclaim(dirs: &[PathBuf], protected: &Protected, log: &dyn Fn(&str)) -> usize {
    // 실제 경로로도 본다 — 링크를 거쳐 지키는 자리에 닿는 길을 막는다.
    let real = protected.with_real_paths();
    let mut done = 0;
    for dir in dirs {
        if let Err(why) = check_dir(dir, protected) {
            log(&format!("디스크 비우기: 건너뜀 {} — {why}", dir.display()));
            continue;
        }
        let meta = match std::fs::symlink_metadata(dir) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            log(&format!(
                "디스크 비우기: 건너뜀 {} — 폴더가 아니거나 심볼릭 링크다",
                dir.display()
            ));
            continue;
        }
        let Ok(resolved) = std::fs::canonicalize(dir) else {
            continue;
        };
        if let Err(why) =
            check_dir(&resolved, &real).and_then(|()| check_agent_state_on_disk(&resolved, &real))
        {
            log(&format!(
                "디스크 비우기: 건너뜀 {} — 실제 경로: {why}",
                dir.display()
            ));
            continue;
        }
        // 저장소·작업 트리의 뿌리 — 캐시 폴더가 아니다. (`.git` 은 폴더일 수도, 작업 트리의 파일일 수도 있다.)
        if std::fs::symlink_metadata(resolved.join(".git")).is_ok() {
            log(&format!(
                "디스크 비우기: 건너뜀 {} — git 저장소의 뿌리다",
                dir.display()
            ));
            continue;
        }
        empty_dir(&resolved, log);
        done += 1;
    }
    done
}

fn gb(v: Option<u64>) -> String {
    match v {
        Some(b) => format!("{:.1}GB", b as f64 / GIB as f64),
        None => "모름".to_string(),
    }
}

/// 한 줄 요약 — 「디스크 비우기: 폴더 N개, 여유 A → B」.
pub fn describe(done: usize, before: Option<u64>, after: Option<u64>) -> String {
    format!(
        "디스크 비우기: 폴더 {done}개, 여유 {} → {}",
        gb(before),
        gb(after)
    )
}

fn free_at(data_dir: &Path) -> Option<u64> {
    crate::device_capacity::measure(&[data_dir]).disk_free
}

/// 색인(`operators.json`)이 놓인 앱 데이터 폴더 — 기동 때 한 번 적는다(`--app-data`).
static INDEX_DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn note_index_dir(app_data_dir: &str) {
    let _ = INDEX_DIR.set(app_data_dir.to_string());
}

/// 색인에 적힌 모든 커뮤니티의 오퍼레이터 뿌리. 색인을 모르거나 못 읽으면 빈 목록(기본 자리 `c` 는 따로 지킨다).
pub fn indexed_community_roots() -> Vec<PathBuf> {
    INDEX_DIR
        .get()
        .and_then(|dir| crate::index::read_roots_index(dir).ok())
        .map(|i| {
            i.communities
                .values()
                .map(|e| PathBuf::from(&e.root))
                .collect()
        })
        .unwrap_or_default()
}

/// 한 번 재고, 조건이 맞으면 비운다.
fn tick(dirs: &[PathBuf], protected: &Protected, data_dir: &Path, log: &dyn Fn(&str)) {
    let before = free_at(data_dir);
    // 여유가 넉넉하면 `ps` 를 돌리지 않는다.
    if !should_reclaim(dirs.len(), before, false) || build_running() {
        return;
    }
    let done = reclaim(dirs, protected, log);
    log(&describe(done, before, free_at(data_dir)));
}

/// 환경 변수를 읽어, 목록이 있으면 주기 스레드를 띄운다. 없으면 아무것도 하지 않는다. 프로세스와 함께 산다.
/// `dynamic` 은 잴 때마다 다시 부른다 — (에이전트 작업 폴더, 색인의 커뮤니티 뿌리)는 도는 중에 바뀐다.
pub fn start(
    raw: Option<&OsStr>,
    home: PathBuf,
    data_dir: PathBuf,
    account_roots: Vec<PathBuf>,
    dynamic: Box<dyn Fn() -> (Vec<PathBuf>, Vec<PathBuf>) + Send>,
) {
    let dirs = parse_dirs(raw);
    if dirs.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("disk-reclaim".into())
        .spawn(move || {
            let log = |line: &str| eprintln!("{line}");
            log(&format!(
                "디스크 비우기: 폴더 {}개를 지켜본다(여유 {} 밑에서 비운다)",
                dirs.len(),
                gb(Some(RECLAIM_BELOW_BYTES))
            ));
            loop {
                let (working_dirs, community_roots) = dynamic();
                let protected = Protected::for_device(
                    &home,
                    &data_dir,
                    &account_roots,
                    &working_dirs,
                    &community_roots,
                );
                tick(&dirs, &protected, &data_dir, &log);
                std::thread::sleep(INTERVAL);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const HOME: &str = "/h/u/me";
    const DATA: &str = "/h/u/me/app/data";

    /// 고치기 전의 보호 범위 — 홈·데이터 디렉터리와 그 조상뿐.
    fn base(home: &Path, data: &Path) -> Protected {
        Protected::for_device(home, data, &[], &[], &[])
    }

    fn device() -> Protected {
        Protected::for_device(
            Path::new(HOME),
            Path::new(DATA),
            &[
                PathBuf::from("/h/u/me/.harkroom-agent/claude-accounts"),
                PathBuf::from("/v/accts/codex"),
            ],
            &[PathBuf::from("/h/u/me/dev/repo"), PathBuf::from("rel/dir")],
            &[PathBuf::from("/v/moved-root"), PathBuf::from("rel/root")],
        )
    }

    fn check(dir: &str) -> Result<(), &'static str> {
        check_dir(Path::new(dir), &device())
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hr-reclaim-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // 임시 폴더가 링크 밑에 있는 OS 가 있다 — 실제 경로로 쓴다.
        std::fs::canonicalize(&d).unwrap()
    }

    #[test]
    fn parse_splits_and_drops_blanks() {
        assert!(parse_dirs(None).is_empty());
        assert!(parse_dirs(Some(OsStr::new(""))).is_empty());
        let joined = std::env::join_paths(["/x/y/z", "", "/a/b/c"]).unwrap();
        assert_eq!(
            parse_dirs(Some(&joined)),
            vec![PathBuf::from("/x/y/z"), PathBuf::from("/a/b/c")]
        );
    }

    #[test]
    fn check_rejects_unsafe_dirs() {
        for bad in [
            "x/y/z",
            "/",
            "/x",
            "/x/y",
            "/x/y/../z/w",
            "/h",
            "/h/u",
            HOME,
            "/h/u/me/app",
            DATA,
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn check_rejects_inside_protected_dirs() {
        for bad in [
            // 오퍼레이터 데이터 디렉터리 안 — 설정·토큰·턴 비밀·작업 폴더.
            "/h/u/me/app/data/operator",
            "/h/u/me/app/data/turn-secrets",
            "/h/u/me/app/data/workspaces/a/target",
            // `~/.harkroom-agent` 자체와 계정 뿌리(기본 자리·env 로 옮긴 자리)의 조상·자신·안쪽.
            "/h/u/me/.harkroom-agent",
            "/h/u/me/.harkroom-agent/claude-accounts",
            "/h/u/me/.harkroom-agent/claude-accounts/a/b",
            "/v/accts/codex",
            "/v/accts/codex/one",
            // 홈의 자격·설정 폴더.
            "/h/u/me/.ssh",
            "/h/u/me/.config/gh",
            "/h/u/me/.claude/projects",
            "/h/u/me/.codex",
            // 에이전트 작업 폴더와 그 조상.
            "/h/u/me/dev/repo",
            "/h/u/me/dev",
            // 다른 커뮤니티의 오퍼레이터 뿌리 — 기본 자리와 색인에 적힌(옮긴) 자리.
            "/h/u/me/.harkroom-agent/c",
            "/h/u/me/.harkroom-agent/c/0a1b2c3d",
            "/h/u/me/.harkroom-agent/c/0a1b2c3d/operator",
            "/h/u/me/.harkroom-agent/c/0a1b2c3d/agents/x/workspaces/t/target",
            "/v/moved-root",
            "/v/moved-root/operator",
            // 에이전트 상태 폴더 — 자체·하네스 홈·기억·workspaces·스레드 폴더.
            "/h/u/me/.harkroom-agent/00000000-0000-4000-8000-000000000001",
            "/h/u/me/.harkroom-agent/00000000-0000-4000-8000-000000000001/codex-home",
            "/h/u/me/.harkroom-agent/00000000-0000-4000-8000-000000000001/omp-home/a/b",
            "/h/u/me/.harkroom-agent/00000000-0000-4000-8000-000000000001/memory-pins",
            "/h/u/me/.harkroom-agent/name-00000000-0000-4000-8000-000000000001/workspaces",
            "/h/u/me/.harkroom-agent/name-00000000-0000-4000-8000-000000000001/workspaces/t1",
            "/h/u/me/.harkroom-agent/name-00000000-0000-4000-8000-000000000001/other/t1/target",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn check_accepts_deep_dirs_outside_and_under_home() {
        for ok in [
            "/x/y/z",
            "/x/y/z/w",
            "/h/u/me/cache",
            "/h/u/me2/a",
            // 작업 폴더 **안**의 빌드 캐시, `~/.harkroom-agent` 안의 다른 자리, 이름이 비슷한 자리.
            "/h/u/me/dev/repo/target",
            "/h/u/me/.harkroom-agent/wt/x/target",
            // 에이전트 스레드 작업 폴더 **안**의 빌드 캐시.
            "/h/u/me/.harkroom-agent/00000000-0000-4000-8000-000000000001/workspaces/t1/target",
            "/h/u/me/.harkroom-agent/name-00000000-0000-4000-8000-000000000001/workspaces/t1/wt/target",
            "/h/u/me/.cargo/registry",
            "/h/u/me/.sshx",
            "/h/u/me/app/data2",
        ] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn agent_root_names_end_with_an_id() {
        for yes in [
            "00000000-0000-4000-8000-000000000001",
            "name-00000000-0000-4000-8000-000000000001",
            "a-b-0123abcd-ABCD-4000-8000-0123456789ab",
        ] {
            assert!(is_agent_root_name(yes), "{yes}");
        }
        for no in [
            "",
            "wt",
            "c",
            "claude-accounts",
            "x00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-00000000000",
            "00000000-0000-4000-8000-00000000000g",
            "00000000_0000-4000-8000-000000000001",
            "가00000000-0000-4000-8000-00000000001",
        ] {
            assert!(!is_agent_root_name(no), "{no}");
        }
    }

    #[test]
    fn should_reclaim_needs_every_condition() {
        let low = Some(RECLAIM_BELOW_BYTES - 1);
        assert!(should_reclaim(1, low, false));
        assert!(!should_reclaim(0, low, false));
        assert!(!should_reclaim(1, Some(RECLAIM_BELOW_BYTES), false));
        assert!(!should_reclaim(1, None, false));
        assert!(!should_reclaim(1, low, true));
    }

    #[test]
    fn ps_output_matches_exact_basenames_only() {
        assert!(has_build_process("/sbin/launchd\n/x/y/bin/cargo\n"));
        assert!(has_build_process("  rustc  \n"));
        assert!(!has_build_process(""));
        assert!(!has_build_process(
            "/x/bin/cargo-watch\nrustcx\n/x/cargo/bin/tool\nmycargo\n"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn reclaim_empties_contents_without_following_links() {
        let root = tmp("empty");
        let (target, outside) = (root.join("cache"), root.join("outside"));
        std::fs::create_dir_all(target.join("sub/deep")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(target.join("a.txt"), "a").unwrap();
        std::fs::write(target.join("sub/deep/b.txt"), "b").unwrap();
        std::fs::write(outside.join("keep.txt"), "k").unwrap();
        std::os::unix::fs::symlink(&outside, target.join("link-dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("keep.txt"), target.join("sub/link-file")).unwrap();

        let lines = Mutex::new(Vec::new());
        let log = |l: &str| lines.lock().unwrap().push(l.to_string());
        let missing = root.join("missing");
        let n = reclaim(&[target.clone(), missing], &device(), &log);
        assert_eq!(n, 1);
        assert!(target.is_dir());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        assert_eq!(
            std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "k"
        );
        // 없는 폴더는 로그도 남기지 않는다.
        assert!(lines.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn reclaim_skips_symlinked_dir_and_protected_real_paths() {
        let root = tmp("guard");
        let (real, link) = (root.join("real"), root.join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("keep.txt"), "k").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let log = |_: &str| {};
        // 폴더 자체가 링크다.
        assert_eq!(reclaim(&[link], &device(), &log), 0);
        // 홈·데이터 디렉터리(와 조상)는 목록에 있어도 비우지 않는다.
        let data = real.join("data");
        std::fs::create_dir_all(&data).unwrap();
        assert_eq!(
            reclaim(std::slice::from_ref(&real), &base(&real, &data), &log),
            0
        );
        assert_eq!(
            reclaim(
                &[real.clone(), data.clone()],
                &base(Path::new(HOME), &data),
                &log
            ),
            0
        );
        assert!(real.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 지키는 자리 안은 목록에 있어도 그대로이고, 밖의 대상만 비워진다.
    #[cfg(unix)]
    #[test]
    fn reclaim_keeps_protected_insides_and_empties_only_outside_targets() {
        let root = tmp("wide");
        let home = root.join("home");
        let data = home.join("app/data");
        let accounts = root.join("accts");
        let work = home.join("dev/repo");
        let agent = home.join(".harkroom-agent/name-00000000-0000-4000-8000-000000000001");
        // 이름이 id 꼴이 아니어도 `workspaces` 가 들었으면 상태 폴더다.
        let plain = home.join(".harkroom-agent/plain");
        let moved = root.join("moved-root");
        // 지켜야 하는 것들 — 저마다 파일 하나.
        let kept = [
            agent.clone(),
            agent.join("codex-home"),
            agent.join("omp-home/x"),
            agent.join("workspaces"),
            agent.join("workspaces/t1"),
            plain.join("codex-home"),
            plain.join("workspaces/t1"),
            home.join(".harkroom-agent/c/0a1b2c3d/operator"),
            moved.join("operator"),
            data.join("operator"),
            data.join("turn-secrets/t1"),
            accounts.join("one"),
            home.join(".ssh"),
            home.join(".config/gh"),
            work.clone(),
            home.join("dev/clone"),
        ];
        for d in &kept {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("keep.txt"), "k").unwrap();
        }
        // 작업 폴더가 아니어도 저장소의 뿌리는 지킨다.
        std::fs::create_dir_all(home.join("dev/clone/.git")).unwrap();
        // 링크를 거쳐 지키는 자리 안에 닿는 길.
        let via = root.join("via");
        std::os::unix::fs::symlink(&data, &via).unwrap();
        // 비워도 되는 것들.
        let (cache, target) = (root.join("cache"), work.join("target"));
        let thread_target = agent.join("workspaces/t1/target");
        let plain_target = plain.join("workspaces/t1/target");
        for d in [&cache, &target, &thread_target, &plain_target] {
            std::fs::create_dir_all(d.join("deep")).unwrap();
            std::fs::write(d.join("deep/x.o"), "x").unwrap();
        }

        let protected = Protected::for_device(
            &home,
            &data,
            std::slice::from_ref(&accounts),
            std::slice::from_ref(&work),
            std::slice::from_ref(&moved),
        );
        let mut dirs: Vec<PathBuf> = kept.to_vec();
        dirs.extend([
            data.join("turn-secrets"),
            accounts.clone(),
            home.join("dev"),
            via.join("operator"),
            home.join(".harkroom-agent/c"),
            moved.clone(),
            cache.clone(),
            target.clone(),
            thread_target.clone(),
            plain_target.clone(),
        ]);
        let log = |_: &str| {};
        assert_eq!(reclaim(&dirs, &protected, &log), 4);
        for d in &kept {
            assert!(d.join("keep.txt").exists(), "{}", d.display());
        }
        for d in [&cache, &target, &thread_target, &plain_target] {
            assert!(d.is_dir());
            assert_eq!(std::fs::read_dir(d).unwrap().count(), 0, "{}", d.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn describe_shows_one_decimal_gb() {
        assert_eq!(
            describe(2, Some(3 * GIB / 2), Some(40 * GIB)),
            "디스크 비우기: 폴더 2개, 여유 1.5GB → 40.0GB"
        );
    }
}
