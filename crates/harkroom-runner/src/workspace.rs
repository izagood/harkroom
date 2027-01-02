//! 스레드별 작업 폴더(정본 `packages/agent/src/workspace.ts` + `mentionTurn.ts` 의 `resolveWorkspaceDir`).
//!
//! - 이름은 `harkroom-<에이전트 id>-<스레드 열쇠 sha256 앞 8자>` — 에이전트를 **id 로** 넣어 같은 스레드에 불린 두 에이전트가
//!   갈린다. 뿌리에 같은 해시로 끝나는 옛 이름(handle 시절)이 있으면 그것을 쓴다(#846 — 이름이 바뀌어도 같은 자리로).
//! - 정의에 `workingDir` 가 없으면 `<뿌리>/<이름>` 을 만들어 쓴다. 있으면 avcs 워크스페이스를 그 자리에 투영한다
//!   (`avcs workspace project <이름> --out <폴더>`, cwd = 저장소). 이미 있는 폴더면 다시 부르지 않는다. 저장소가 avcs 가 아니면
//!   (`not an AVCS repo`) 격리 없이 저장소 폴더를 쓴다. 그 밖의 실패·폴더 자리에 파일이 있는 경우는 오류다.
//! - avcs 가 이 기기에 없으면(README: 선택 사항) 스레드마다 그 저장소의 git worktree `<뿌리>/<이름>-git` 을 쓴다(`HARKROOM_THREAD_CLONE=1` 이면
//!   그 자리에 저장소를 따로 복제한다 — [`crate::thread_clone`]). git 으로 나눌 수
//!   없는 폴더면 지정한 폴더를 그대로 쓴다([`crate::workspace_git`]).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

/// 바깥 명령을 부른다(실물 `std::process::Command`). (종료 코드, stderr).
pub type Exec<'a> = &'a dyn Fn(&str, &[&str], &Path) -> std::io::Result<(i32, String)>;

fn name_suffix(thread_key: &str) -> String {
    let digest = Sha256::digest(thread_key.as_bytes());
    let hash: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("-{hash}")
}

/// 정본 `workspaceName`.
pub fn workspace_name(agent_id: &str, thread_key: &str, existing: &[String]) -> String {
    let suffix = name_suffix(thread_key);
    existing
        .iter()
        .find(|n| n.ends_with(&suffix))
        .cloned()
        .unwrap_or_else(|| format!("harkroom-{agent_id}{suffix}"))
}

/// 정본 `resolveWorkspaceName` — 뿌리를 읽어 옛 이름을 찾는다(뿌리가 없으면 새 이름).
pub fn resolve_workspace_name(base: &Path, agent_id: &str, thread_key: &str) -> String {
    let existing: Vec<String> = std::fs::read_dir(base)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    workspace_name(agent_id, thread_key, &existing)
}

/// 정본 `resolveWorkspaceDir`. 실패는 `Err`(원인 한 줄 — 경로·stderr 만, 비밀 없음).
pub fn resolve_workspace_dir(
    base: &Path,
    agent_id: &str,
    thread_key: &str,
    working_dir: Option<&str>,
    exec: Exec<'_>,
) -> Result<PathBuf, String> {
    let name = resolve_workspace_name(base, agent_id, thread_key);
    let dir = base.join(&name);
    let Some(repo) = working_dir else {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("{} 를 만들지 못했다: {e}", dir.display()))?;
        return Ok(dir);
    };
    match std::fs::metadata(&dir) {
        Ok(m) if m.is_dir() => return Ok(dir),
        Ok(_) => {
            return Err(format!(
                "{} 에 디렉터리가 아닌 파일이 있다 — 사람이 정리해야 한다",
                dir.display()
            ));
        }
        Err(_) => {}
    }
    let repo_dir = Path::new(repo);
    let git_dir = base.join(format!("{name}-git"));
    // avcs 없이 시작한 스레드는 나중에 avcs 를 깔아도 하던 폴더에서 잇는다.
    if git_dir.is_dir() {
        return without_avcs(repo_dir, &git_dir);
    }
    let out = dir.to_string_lossy().into_owned();
    let ran = exec(
        "avcs",
        &["workspace", "project", &name, "--out", &out],
        repo_dir,
    );
    let (code, stderr) = match ran {
        Ok(r) => r,
        // cwd 가 없어도 같은 NotFound 가 온다 — 폴더가 있을 때만 「avcs 가 없다」로 읽는다.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !repo_dir.is_dir() {
                return Err(format!("지정한 작업 폴더가 없다: {repo}"));
            }
            return without_avcs(repo_dir, &git_dir);
        }
        Err(e) => return Err(format!("avcs 를 부르지 못했다: {e}")),
    };
    if code == 0 {
        return Ok(dir);
    }
    if stderr.contains("not an AVCS repo") {
        eprintln!("[workspace] {repo} 는 avcs repo 가 아니다 — 격리 없이 repoDir 로 폴백한다");
        return Ok(PathBuf::from(repo));
    }
    Err(format!("avcs workspace project 실패: {stderr}"))
}

/// avcs 가 없는 기기의 작업 폴더.
fn without_avcs(repo: &Path, git_dir: &Path) -> Result<PathBuf, String> {
    use crate::workspace_git::{Made, thread_folder};
    match thread_folder(repo, git_dir, crate::thread_clone::enabled())? {
        Made::Dir(d) => Ok(d),
        Made::NotIsolable => {
            eprintln!(
                "[workspace] avcs 가 없고 {} 는 git 으로 나눌 수 없다 — 격리 없이 그 폴더를 쓴다(스레드끼리 같은 파일을 본다)",
                repo.display()
            );
            Ok(repo.to_path_buf())
        }
    }
}

/// 턴 준비가 지울 설정의 사본 자리 — 작업 폴더 뿌리 옆 `kept-claude-settings/<이름>`.
fn kept_settings_dir(base: &Path, name: &str) -> PathBuf {
    base.parent()
        .unwrap_or(base)
        .join("kept-claude-settings")
        .join(name)
}

/// 이 스레드의 이름으로 뿌리 바로 아래에 만든 폴더(또는 그 안)인가 — `<이름>` 이나 `<이름>-git`.
fn made_for_thread(base: &Path, thread_key: &str, dir: &Path) -> bool {
    let Ok(rel) = dir.strip_prefix(base) else {
        return false;
    };
    let mut parts = rel.components();
    let Some(Component::Normal(first)) = parts.next() else {
        return false;
    };
    let first = first.to_string_lossy();
    let name = first.strip_suffix("-git").unwrap_or(&first);
    name.ends_with(&name_suffix(thread_key)) && parts.all(|c| matches!(c, Component::Normal(_)))
}

/// 작업 폴더가 러너가 만든 것이 아니면(사람이 지정한 폴더를 그대로 쓴다) 지울 설정의 사본을 먼저 남긴다. 뿌리 안쪽을 지정했어도 그렇다.
/// 멘션 턴과 터미널 모두 설정을 지우기 직전에 이것을 부른다.
pub fn keep_outside_settings(
    base: &Path,
    agent_id: &str,
    thread_key: &str,
    workspace_dir: &Path,
) -> Result<(), crate::workspace_git::KeepError> {
    if made_for_thread(base, thread_key, workspace_dir) {
        return Ok(());
    }
    let name = resolve_workspace_name(base, agent_id, thread_key);
    crate::workspace_git::keep_settings(workspace_dir, &kept_settings_dir(base, &name))
}

/// `cmd` 가 PATH 어딘가에 있는가 — 끊어진 링크도 「있다」(깔렸는데 망가진 것이다).
fn on_path(cmd: &str, path: Option<&std::ffi::OsStr>) -> bool {
    path.is_some_and(|p| {
        std::env::split_paths(p)
            .any(|d| std::fs::symlink_metadata(d.join(cmd)).is_ok_and(|m| !m.is_dir()))
    })
}

/// 턴 키 → 그 턴이 **실제로 쓰는** 작업 폴더. 멘션 부품을 지을 때 적고(`RunnerMaker::call_inputs`), 같은 프로세스의 다른 자리
/// (작업 폴더 지문)가 읽는다. 세션 기록(`sessions.json`)은 보통 멘션 턴이 쓰지 않아 이 물음에 답하지 못한다.
#[derive(Debug, Default)]
pub struct TurnFolders(Mutex<HashMap<String, PathBuf>>);

impl TurnFolders {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, PathBuf>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn note(&self, turn_key: &str, dir: PathBuf) {
        self.map().insert(turn_key.to_string(), dir);
    }
    pub fn get(&self, turn_key: &str) -> Option<PathBuf> {
        self.map().get(turn_key).cloned()
    }
}

/// 실물 [`Exec`].
pub fn exec_command(cmd: &str, args: &[&str], cwd: &Path) -> std::io::Result<(i32, String)> {
    let o = std::process::Command::new(cmd)
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| {
            // 깔려 있는데 못 뜬 것(셰뱅의 실행기가 없음 등)도 NotFound 로 온다 — 「없다」와 가른다.
            if e.kind() == std::io::ErrorKind::NotFound
                && cwd.is_dir()
                && on_path(cmd, std::env::var_os("PATH").as_deref())
            {
                std::io::Error::other(format!("{cmd} 가 있지만 실행하지 못했다: {e}"))
            } else {
                e
            }
        })?;
    Ok((
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    ))
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
