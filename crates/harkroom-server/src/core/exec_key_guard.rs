//! 「키 넣기」 비밀(`secret.exec_entered`)의 지킴(K3) — 한 스위치로 셋을 켠다. 켜는 곳은 `main.rs` 이고
//! [`GUARD_PRIVILEGES`] 가 다 있을 때만이다. 꺼져 있으면 셋 다 옛 동작이다.
//!
//! 1. **이름으로 못 꺼낸다** — `POST /agent/secrets/reveal`(이름 길)이 `exec_entered` 로 거절한다
//!    (`agent_secret_reveal.rs`). 실행 자격 길(서버가 id 로 고른다)은 그대로다.
//! 2. **그 줄을 목록에 넣는 사람은 비밀 주인뿐** — [`ADD_OWNER_ONLY`] 조각이 허용 목록 넣기에 붙는다.
//! 3. **정의를 고칠 때의 정지** — 비밀 주인이 사람 세션으로 자기 에이전트를 고치면 그 부여는 정지하지 않는다
//!    ([`keeps_entered`]·[`SUSPEND_KEEP_ENTERED_SQL`]). 남이 고치거나 주인 칸이 바뀌면 지금처럼 전부 정지한다.
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 묶음이 더 쓰는 권한 — homelab GRANT 와 같아야 한다.
pub const GUARD_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_key_link", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret.exec_entered", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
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

/// 정의 변경 정지에서 「키 넣기」 부여를 남겨도 되는가 — 스위치가 켜져 있고, 고친 것이 사람 세션이고, 주인 칸
/// (`ownerAccountId`)이 바뀌지 않았을 때만. 실제로 남는 것은 그 가운데 **비밀 주인 = 고친 사람**인 부여뿐이다(SQL).
pub fn keeps_entered(on: bool, human_session: bool, fields: &[&str]) -> bool {
    on && human_session && !fields.contains(&"ownerAccountId")
}

/// 정의 변경 정지(`$2` = 까닭) — 고친 사람(`$3`)이 주인인 「키 넣기」 비밀의 부여만 남기고 나머지를 정지한다.
pub const SUSPEND_KEEP_ENTERED_SQL: &str = "update secret_grant g set suspended_at = now(), suspend_reason = $2 \
      where g.agent_id = $1::uuid and g.suspended_at is null \
        and not exists (select 1 from secret s \
              where s.id = g.secret_id and s.exec_entered and s.owner_account_id = $3::uuid)";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owners_human_session_edit_keeps_entered_grants() {
        let f = ["instructions", "workingDir"];
        assert!(keeps_entered(true, true, &f));
        assert!(!keeps_entered(false, true, &f), "switch off = old rule");
        assert!(!keeps_entered(true, false, &f), "PAT·agent edits suspend");
        assert!(!keeps_entered(true, true, &["harness", "ownerAccountId"]));
        // 남기는 것은 표지 ∧ 주인 = 고친 사람인 부여뿐이다 — 보통 비밀·남의 비밀의 부여는 그대로 정지한다.
        assert!(
            SUSPEND_KEEP_ENTERED_SQL.contains("s.exec_entered and s.owner_account_id = $3::uuid")
        );
        assert!(SUSPEND_KEEP_ENTERED_SQL.contains("g.suspended_at is null"));
    }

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
            "secret_grant.secret_id",
        ] {
            assert!(has(t), "{t}");
        }
    }
}
