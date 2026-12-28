//! 「키 넣기」 비밀(`secret.exec_entered`)의 지킴(K3) — 한 스위치로 둘을 켠다. 켜는 곳은 `main.rs` 이고
//! [`GUARD_PRIVILEGES`] 가 다 있을 때만이다. 꺼져 있으면 둘 다 옛 동작이다.
//!
//! 1. **이름으로 못 꺼낸다** — `POST /agent/secrets/reveal`(이름 길)이 `exec_entered` 로 거절한다
//!    (`agent_secret_reveal.rs`). 실행 자격 길(서버가 id 로 고른다)은 그대로다.
//! 2. **그 줄을 목록에 넣는 사람은 비밀 주인뿐** — [`ADD_OWNER_ONLY`] 조각이 허용 목록 넣기에 붙는다.
//!
//! 정의를 고칠 때 허락을 남길지는 여기가 아니라 [`super::grant_keep`] 이 정한다.
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 묶음이 더 쓰는 권한 — homelab GRANT 와 같아야 한다.
pub const GUARD_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_key_link", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret.exec_entered", "SELECT"),
];

static ON: AtomicBool = AtomicBool::new(false);

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// 그 비밀이 「키 넣기」 비밀인가(이름 길의 판정).
pub const ENTERED_SQL: &str = "select exec_entered from secret where id = $1::uuid";

/// 허용 목록 넣기에 붙는 조각 — 줄(`c`)이 「키 넣기」 줄이면 넣는 사람(`$1`)이 그 비밀의 주인이어야 한다.
/// 옛 키 줄(표지 없음)·풀·로컬 줄에는 걸리지 않는다.
macro_rules! add_owner_only {
    () => {
        "not exists (select 1 from exec_key_link k join secret s on s.id = k.secret_id \
           where c.kind = 'key' and k.id = c.key_link_id and s.exec_entered and s.owner_account_id <> $1::uuid)"
    };
}
pub(crate) use add_owner_only;
pub const ADD_OWNER_ONLY: &str = add_owner_only!();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_narrowing_only_bites_entered_key_lines() {
        assert!(ADD_OWNER_ONLY.contains("c.kind = 'key'"));
        assert!(ADD_OWNER_ONLY.contains("s.exec_entered and s.owner_account_id <> $1::uuid"));
    }

    #[test]
    fn every_column_read_is_in_the_privilege_list() {
        let has = |t: &str| GUARD_PRIVILEGES.contains(&(t, "SELECT"));
        for t in [
            "exec_key_link",
            "secret.id",
            "secret.owner_account_id",
            "secret.exec_entered",
        ] {
            assert!(has(t), "{t}");
        }
    }
}
