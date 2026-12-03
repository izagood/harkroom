//! 깨움 행을 읽는 곳(EB·ED)이 기동 때 확인하는 권한과, 「이 계정이 이 글로 불렸나」를 읽던 문장에서 바꾸는 낱말.
//!
//! E3-5 부터 에이전트의 폴·판정은 늘 깨움 행에서 한다([`crate::core::wake_only`]). 옛 거르개(안 읽은 inbox 줄 + 열린 깨움,
//! inbox·깨움 합치기)는 걷었다 — 에이전트 inbox 줄이 더는 없어서 그 조건이 늘 비었다.

/// 폴이 읽는 칸(표.칸, 권한) — 읽기 풀·쓰기 풀 둘 다에 있어야 서버가 뜬다(`main.rs`).
pub const WAKE_SOURCE_PRIVILEGES: &[(&str, &str)] =
    &[("wake.inbox_id", "SELECT"), ("wake.state", "SELECT")];

/// 나머지 읽는 곳(ED)이 읽는 칸 — 읽기 풀·쓰기 풀 둘 다에 있어야 서버가 뜬다.
pub const WAKE_READER_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.account_id", "SELECT"),
    ("wake.message_id", "SELECT"),
    ("wake.reason", "SELECT"),
    ("wake.inbox_id", "SELECT"),
    ("wake.state", "SELECT"),
    ("inbox.id", "SELECT"),
];

/// 골든 `gate_awaiting` 에서 바꾸는 낱말([`crate::core::wake_only::alone`]).
pub const GATE_AWAITING_FROM: &str = "from inbox i\n";
/// 별칭 없이 읽는 문장(골든 `edit_inbox_already`·`ask` 의 「이미 불렸나」)에서 바꾸는 낱말.
pub const BARE_FROM: &str = "from inbox where ";
/// 골든 `thread_status_facts` 에서 바꾸는 낱말(두 번 나온다).
pub const FACTS_FROM: &str = "from inbox i join t ";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::wake_only::{INBOX_SHAPE, alone};

    #[test]
    fn golden_fragments_read_agent_rows_from_wakes() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../golden/sql_fragments.json")).unwrap();
        let g = |k: &str| v[k].as_str().unwrap().to_owned();
        let gate = alone(&g("gate_awaiting"), GATE_AWAITING_FROM, " i\n", 1);
        assert!(gate.contains(INBOX_SHAPE));
        assert!(gate.contains("where i.account_id = $1::uuid and i.message_id = $2::uuid"));
        let already = alone(&g("edit_inbox_already"), BARE_FROM, " ei where ", 1);
        assert!(already.ends_with(") ei where message_id = $1::uuid"));
        let facts = alone(&g("thread_status_facts"), FACTS_FROM, " i join t ", 2);
        // 사실 문장에 바깥 inbox 를 읽는 자리가 남지 않는다 — INBOX_SHAPE 안의 한 번씩만이다.
        assert_eq!(facts.matches(INBOX_SHAPE).count(), 2);
        assert_eq!(facts.matches("from inbox i join t ").count(), 0);
    }

    #[test]
    fn privileges_are_reads_only() {
        assert!(
            WAKE_SOURCE_PRIVILEGES
                .iter()
                .chain(WAKE_READER_PRIVILEGES)
                .all(|(_, p)| *p == "SELECT")
        );
    }
}
