//! P2a C — 러너 턴 키를 작업마다 나누는 스위치(에이전트별, 기본 꺼짐).
//!
//! 켜는 길은 [`crate::review_fork`] 와 같다: env `HARKROOM_WORK_KEY_AGENTS`(에이전트 id, 쉼표) 또는 이 에이전트
//! 상태 디렉터리의 켜기 파일 `work-key.on`. 기동 때 한 번 읽는다 — 바꾸면 러너를 다시 띄운다.
//! 꺼져 있으면 턴 키·임대 본문·칸 본문이 지금과 한 글자도 다르지 않다.

use std::fs;
use std::path::Path;

pub const WORK_KEY_ENV: &str = "HARKROOM_WORK_KEY_AGENTS";
pub const WORK_KEY_ON_FILE: &str = "work-key.on";

/// 이 에이전트에서 켜졌는가 — env 목록 또는 상태 디렉터리의 켜기 파일.
pub fn work_key_enabled(agent_id: &str, state_dir: &Path, env_list: Option<&str>) -> bool {
    if !agent_id.is_empty()
        && env_list
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .any(|s| s == agent_id)
    {
        return true;
    }
    fs::metadata(state_dir.join(WORK_KEY_ON_FILE)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_on_by_env_or_file() {
        let dir = std::env::temp_dir().join(format!("hk-work-key-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(!work_key_enabled("a1", &dir, None));
        assert!(!work_key_enabled("a1", &dir, Some(" , a2")));
        assert!(!work_key_enabled("", &dir, Some(",")));
        assert!(work_key_enabled("a1", &dir, Some("a2, a1")));
        fs::write(dir.join(WORK_KEY_ON_FILE), "").unwrap();
        assert!(work_key_enabled("a1", &dir, None));
        let _ = fs::remove_dir_all(&dir);
    }
}
