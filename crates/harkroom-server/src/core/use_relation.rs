//! 사람과 에이전트의 관계 — DB 함수 `agent_use_relation`(마이그레이션 275)에 묻는 **한 자리**. 직접 적은 부름과 팀 부름의 호출 게이트
//! ([`super::invoke_gate::may_invoke`])가 이 답으로 판정한다.
//!
//! - 판정은 [`Relation::allows`] 와 `reason` 으로만 읽는다. `stage`·`items` 를 읽는 판정은 아직 없다.
//! - 함수는 부른 역할의 권한으로 읽는다. 기동 때 읽기·쓰기 역할 둘 다 [`missing`] 으로 보고, 쓰기 풀은 비어야 열린다(`main.rs`).
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

/// 두 함수가 읽는 표(부른 역할의 권한으로 읽는다).
pub const RELATION_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_use_grant", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("agent_owner_delegate", "SELECT"),
    ("handle_group_member", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("secret_grant", "SELECT"),
    ("account_grant", "SELECT"),
    ("agent_mcp_server", "SELECT"),
];

const FUNCTIONS_SQL: &str = "select coalesce(bool_and(case when to_regprocedure(f) is null then false \
        else has_function_privilege(to_regprocedure(f), 'EXECUTE') end), false) \
   from unnest(array['agent_use_relation(uuid,uuid,uuid)', 'agent_use_items(uuid,jsonb)']) f";

/// 함수 둘이 있고 부를 수 있나.
pub async fn has_functions(pool: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar(FUNCTIONS_SQL).fetch_one(pool).await
}

/// 이 풀의 역할에 모자란 권한·함수.
pub async fn missing(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    let mut out = crate::write::missing_in(pool, RELATION_PRIVILEGES, &[]).await?;
    if !has_functions(pool).await? {
        out.push("agent_use_relation / agent_use_items".into());
    }
    Ok(out)
}

/// 에이전트 `$1` · 시킨 계정 `$2` · 부른 채널 `$3`(없으면 null).
pub const RELATION_SQL: &str = "select relation, stage, items::text, grant_id::text, reason \
   from agent_use_relation($1::uuid, $2::uuid, $3::uuid)";

/// 함수의 답. `items` 는 소유자·대리일 때만 `None` 이다 — 관계는 `relation` 으로만 읽는다.
#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    pub relation: String,
    pub stage: i16,
    pub items: Option<Value>,
    pub grant_id: Option<String>,
    pub reason: String,
}

impl Relation {
    /// 부른 계정이나 에이전트가 꺼졌거나 지워졌다 — 회신권으로도 못 부른다.
    pub fn off(&self) -> bool {
        matches!(self.reason.as_str(), "caller_off" | "agent_off")
    }

    pub fn allows(&self) -> bool {
        matches!(self.relation.as_str(), "owner" | "delegate" | "allowed")
    }
}

type Row = (String, i16, Option<String>, Option<String>, String);

pub async fn relation(
    conn: &mut PgConnection,
    agent: &str,
    caller: &str,
    channel: Option<&str>,
) -> sqlx::Result<Relation> {
    let (relation, stage, items, grant_id, reason): Row = sqlx::query_as(RELATION_SQL)
        .bind(agent)
        .bind(caller)
        .bind(channel)
        .fetch_one(conn)
        .await?;
    Ok(Relation {
        relation,
        stage,
        items: items.and_then(|t| serde_json::from_str(&t).ok()),
        grant_id,
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(relation: &str, reason: &str) -> Relation {
        Relation {
            relation: relation.into(),
            stage: 1,
            items: None,
            grant_id: None,
            reason: reason.into(),
        }
    }

    #[test]
    fn only_three_relations_allow() {
        for r in ["owner", "delegate", "allowed"] {
            assert!(answer(r, "x").allows(), "{r}");
        }
        // 모르는 글자는 허용이 아니다.
        for r in ["none", "", "OWNER", "other"] {
            assert!(!answer(r, "x").allows(), "{r}");
        }
    }

    #[test]
    fn off_is_read_from_the_reason() {
        for r in ["caller_off", "agent_off"] {
            assert!(answer("none", r).off(), "{r}");
        }
        for r in ["no_row", "expired", ""] {
            assert!(!answer("none", r).off(), "{r}");
        }
    }

    #[test]
    fn statements_only_read() {
        for sql in [RELATION_SQL, FUNCTIONS_SQL] {
            assert!(sql.starts_with("select "));
        }
        assert!(RELATION_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }
}
