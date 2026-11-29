//! 러너가 뜰 때 받는 강제 계정 풀 이름의 env 와, 서버 하네스 이름 ↔ 계정 저장 하네스의 고정 대응표(CR5).
//!
//! - 새 이름은 [`ACCOUNT_POOL_ENV`] 다(하네스는 에이전트 정의가 정한다). 옛 이름 [`ACCOUNT_POOL_ENV_ALIAS`] 는 한 판 동안
//!   별칭으로 읽는다. **둘 다 있고 값이 다르면 어느 쪽도 고르지 않는다**([`PoolEnvConflict`]) — 부르는 쪽은 그 턴을 막는다.
//! - 서버는 하네스를 `claude-code`·`codex` 로 적고 계정 저장은 `claude`·`codex` 로 적는다. 받은 글자를 그대로
//!   [`AccountHarness::parse`] 에 넘기지 않고 [`account_harness_of_server`] 의 표로만 잇는다. 표에 없으면 `None` 이다.

use crate::AccountHarness;

/// 강제 계정 풀 이름(하네스 무관).
pub const ACCOUNT_POOL_ENV: &str = "HARKROOM_ACCOUNT_POOL";
/// 옛 이름 — 한 판 동안만 별칭으로 읽는다.
pub const ACCOUNT_POOL_ENV_ALIAS: &str = "HARKROOM_CLAUDE_POOL";

/// 새 이름과 별칭이 둘 다 있고 값이 다르다. 값은 싣지 않는다(로그에 풀 이름을 남기지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolEnvConflict;

impl std::fmt::Display for PoolEnvConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{ACCOUNT_POOL_ENV} 와 {ACCOUNT_POOL_ENV_ALIAS} 가 서로 다른 풀을 가리킨다 — 하나만 남겨라"
        )
    }
}

/// env 에서 강제 풀 이름을 읽는다. 빈 값은 없는 것으로 친다. 둘 다 있으면 같아야 한다.
pub fn forced_pool_env(
    get: impl Fn(&str) -> Option<String>,
) -> Result<Option<String>, PoolEnvConflict> {
    let read = |k: &str| get(k).filter(|v| !v.is_empty());
    match (read(ACCOUNT_POOL_ENV), read(ACCOUNT_POOL_ENV_ALIAS)) {
        (Some(a), Some(b)) if a != b => Err(PoolEnvConflict),
        (Some(a), _) => Ok(Some(a)),
        (None, b) => Ok(b),
    }
}

/// 서버 하네스 이름 → 계정 저장 하네스. **이 표에 있는 글자만** 받는다.
pub fn account_harness_of_server(harness: &str) -> Option<AccountHarness> {
    match harness {
        "claude-code" => Some(AccountHarness::Claude),
        "codex" => Some(AccountHarness::Codex),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn new_name_alias_and_conflict() {
        assert_eq!(forced_pool_env(env(&[])), Ok(None));
        assert_eq!(
            forced_pool_env(env(&[(ACCOUNT_POOL_ENV, "team")])),
            Ok(Some("team".into()))
        );
        assert_eq!(
            forced_pool_env(env(&[(ACCOUNT_POOL_ENV_ALIAS, "team")])),
            Ok(Some("team".into()))
        );
        assert_eq!(
            forced_pool_env(env(&[
                (ACCOUNT_POOL_ENV, "team"),
                (ACCOUNT_POOL_ENV_ALIAS, "team")
            ])),
            Ok(Some("team".into()))
        );
        assert_eq!(
            forced_pool_env(env(&[
                (ACCOUNT_POOL_ENV, "team"),
                (ACCOUNT_POOL_ENV_ALIAS, "night")
            ])),
            Err(PoolEnvConflict)
        );
        // 빈 값은 없는 것이다 — 빈 별칭이 새 이름과 부딪히지 않는다.
        assert_eq!(
            forced_pool_env(env(&[
                (ACCOUNT_POOL_ENV, "team"),
                (ACCOUNT_POOL_ENV_ALIAS, "")
            ])),
            Ok(Some("team".into()))
        );
        assert_eq!(forced_pool_env(env(&[(ACCOUNT_POOL_ENV, "")])), Ok(None));
    }

    #[test]
    fn conflict_message_carries_no_pool_name() {
        let s = PoolEnvConflict.to_string();
        assert!(s.contains(ACCOUNT_POOL_ENV) && s.contains(ACCOUNT_POOL_ENV_ALIAS));
    }

    #[test]
    fn server_harness_table_is_closed() {
        assert_eq!(
            account_harness_of_server("claude-code"),
            Some(AccountHarness::Claude)
        );
        assert_eq!(
            account_harness_of_server("codex"),
            Some(AccountHarness::Codex)
        );
        // 계정 저장 쪽 글자(`claude`)나 다른 하네스·대소문자·경로 조각은 받지 않는다.
        for s in [
            "claude",
            "Claude-Code",
            "opencode",
            "pi",
            "",
            "../codex",
            "codex ",
        ] {
            assert_eq!(account_harness_of_server(s), None, "{s:?}");
        }
    }
}
