//! 임대·사슬 판정(EC) — 「이 글이 이 에이전트를 불렀나」를 **깨움 행(`wake`, 181)** 에서 읽는다(E3-5 부터 늘 이 길이다).
//!
//! - 옮긴 문장은 다섯이다: 골든 `turn_lease_cause`(임대 원인)·`cause_verified_link`(사슬 고리)·`cause_reasons`(부른 사유),
//!   머지 사슬의 후속 보고 검사, 권한 위임의 원인 확인. 골든은 고치지 않는다 — [`swap`] 이 inbox 를 읽는 낱말만 바꾼다
//!   (표 이름, 그리고 임대 원인의 「안 읽음」 → 「열린 깨움」). 바꿀 낱말이 정확히 한 번 나오지 않으면 기동하지 않는다.
//! - 닫힌(`canceled`) 깨움은 어느 문장도 세지 않는다([`NOT_CANCELED`]). 읽어서 닫힌(`done`) 깨움은 센다.
//! - 깨움 행은 에이전트 계정에만 있다. 다섯 문장은 모두 에이전트가 주체일 때만 돈다.

/// 판정 문장이 읽는 칸(표.칸, 권한) — 읽기 풀·쓰기 풀 둘 다에 있어야 켠다.
pub const WAKE_CAUSE_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.account_id", "SELECT"),
    ("wake.message_id", "SELECT"),
    ("wake.reason", "SELECT"),
    ("wake.state", "SELECT"),
    ("wake.created_at", "SELECT"),
];

/// 깨움 행 문장이 표 이름 뒤에 붙이는 조건 — 지워진 inbox 줄의 깨움(`canceled`)은 「불렸다」가 아니다.
pub const NOT_CANCELED: &str = "state <> 'canceled'";

/// 임대 원인 문장에서 바꾸는 낱말 — 표 이름 넷과 「안 읽음」. 본 줄은 열린 깨움만 읽으므로 `canceled` 조건이 따로 없다.
pub const LEASE_CAUSE_SWAPS: &[(&str, &str)] = &[
    (
        "from inbox fu where",
        "from wake fu where fu.state <> 'canceled' and",
    ),
    (
        "from inbox iw where",
        "from wake iw where iw.state <> 'canceled' and",
    ),
    (
        "from inbox ow where",
        "from wake ow where ow.state <> 'canceled' and",
    ),
    ("from inbox i join message m", "from wake i join message m"),
    ("i.read_at is null", "i.state in ('pending', 'delivered')"),
];
/// 사슬 고리·권한 위임 원인 문장에서 바꾸는 낱말.
pub const VERIFIED_LINK_SWAPS: &[(&str, &str)] = &[(
    "from inbox i where",
    "from wake i where i.state <> 'canceled' and",
)];
/// 부른 사유·후속 보고 검사 문장에서 바꾸는 낱말.
pub const BARE_SWAPS: &[(&str, &str)] = &[(
    "from inbox where",
    "from wake where state <> 'canceled' and",
)];

/// `sql` 의 낱말을 바꾼다. 바꿀 낱말이 정확히 한 번 나오지 않으면 멈춘다 — 골든이 바뀌었는데 반만 옮겨진 문장을 돌리지 않으려는 것이다.
pub fn swap(sql: &str, swaps: &[(&str, &str)]) -> String {
    let mut out = sql.to_string();
    for (from, to) in swaps {
        let n = out.matches(from).count();
        assert!(n == 1, "wake_cause: `{from}` appears {n} times");
        out = out.replacen(from, to, 1);
    }
    assert!(
        !out.contains(" inbox "),
        "wake_cause: an inbox read is left"
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn golden(k: &str) -> String {
        let v: Value =
            serde_json::from_str(include_str!("../../golden/sql_fragments.json")).unwrap();
        v[k].as_str().unwrap().to_string()
    }

    /// 옮긴 문장에서 바꾼 낱말을 되돌리면 골든과 글자 하나 다르지 않다 — 바꾼 낱말 밖의 조건을 더하거나 빼지 않았다.
    #[test]
    fn swapped_statements_differ_only_in_the_swapped_words() {
        for (key, swaps) in [
            ("turn_lease_cause", LEASE_CAUSE_SWAPS),
            ("cause_verified_link", VERIFIED_LINK_SWAPS),
            ("cause_reasons", BARE_SWAPS),
        ] {
            let old = golden(key);
            let new = swap(&old, swaps);
            assert_ne!(old, new, "{key}");
            let mut back = new.clone();
            for (from, to) in swaps {
                assert_eq!(back.matches(to).count(), 1, "{key}: {to}");
                back = back.replacen(to, from, 1);
            }
            assert_eq!(back, old, "{key}");
            // 계정·글·시각 조건은 그대로 남는다.
            assert!(
                new.contains("$1::uuid") && new.contains("$2::uuid"),
                "{key}"
            );
            assert!(!new.contains("work_id"), "{key}");
        }
    }

    #[test]
    fn lease_cause_reads_open_wakes_of_that_account_and_message() {
        let new = swap(&golden("turn_lease_cause"), LEASE_CAUSE_SWAPS);
        assert!(new.contains(
            "where i.account_id = $1::uuid and i.message_id = $2::uuid and i.state in ('pending', 'delivered') and i.created_at > $3::timestamptz and m.deleted_at is null"
        ));
        // 위임 키의 옛 깨움 표(`agent_wake`) 읽기는 건드리지 않는다.
        assert!(new.contains("from agent_wake w where"));
        // 후속 보고로 깬 턴은 그 글의 위임·principal 을 잇지 않는다(A2 부터 같은 스레드 목적 글 위임장만) — 그 사유 검사가 깨움 행으로 옮겨져 남아 있다.
        assert!(new.contains("from wake fu where fu.state <> 'canceled' and fu.account_id = i.account_id and fu.message_id = m.id and fu.reason = 'delegation_followup'"));
        assert!(new.contains("from wake iw where iw.state <> 'canceled' and iw.account_id = i.account_id and iw.message_id = m.id and iw.reason in ('wake', 'delegation_followup')"));
        // A2 — 후속 보고·목적 다시 알림 턴의 스레드 위임장 잇기도 열린 깨움 행만 읽는다.
        assert!(new.contains("from wake ow where ow.state <> 'canceled' and ow.account_id = i.account_id and ow.message_id = m.id"));
    }

    #[test]
    fn verified_link_keeps_freshness_and_followup_guard() {
        let new = swap(&golden("cause_verified_link"), VERIFIED_LINK_SWAPS);
        assert!(new.contains(
            "from wake i where i.state <> 'canceled' and i.message_id = m.id and i.account_id = $2::uuid and i.created_at > $3::timestamptz and i.reason <> 'delegation_followup'"
        ));
    }

    /// 깨움 행을 읽는 자리마다 `canceled` 를 거른다 — 임대 원인의 본 줄은 열린 깨움만 읽어 이미 걸러진다.
    #[test]
    fn every_wake_read_skips_canceled_rows() {
        let statements = [
            swap(&golden("turn_lease_cause"), LEASE_CAUSE_SWAPS),
            swap(&golden("cause_verified_link"), VERIFIED_LINK_SWAPS),
            swap(&golden("cause_reasons"), BARE_SWAPS),
            crate::core::merge_checks::chain_followup_wake_sql().to_owned(),
            crate::core::mcp::grant_delegate::cause_wake_sql().to_owned(),
        ];
        for sql in statements {
            let reads = sql.matches("from wake ").count();
            assert!(reads >= 1, "{sql}");
            let open_only = sql.matches("i.state in ('pending', 'delivered')").count();
            assert_eq!(
                sql.matches(NOT_CANCELED).count() + open_only,
                reads,
                "{sql}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "appears 0 times")]
    fn swap_refuses_a_statement_it_does_not_know() {
        swap("select 1 from message", BARE_SWAPS);
    }

    #[test]
    #[should_panic(expected = "an inbox read is left")]
    fn swap_refuses_a_half_moved_statement() {
        swap(
            "select 1 from inbox where exists (select 1 from inbox x)",
            BARE_SWAPS,
        );
    }

    #[test]
    fn privileges_only_read_wake_columns() {
        assert!(
            WAKE_CAUSE_PRIVILEGES
                .iter()
                .all(|(t, p)| t.starts_with("wake.") && *p == "SELECT")
        );
    }
}
