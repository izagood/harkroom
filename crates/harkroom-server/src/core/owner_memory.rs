//! 소유자 쪽 기억 지키기 — 스위치 `HARKROOM_OWNER_MEMORY`([`super::switches::OWNER_MEMORY`], 기본 꺼짐).
//!
//! 켜면 셋이 달라진다. 시킨 사람은 발급 때 임대에 적은 지금 값(`secret_turn_lease.principal_account_id`)으로 읽고, 비어 있으면
//! 「모름」이다. 모르는 턴은 남이 부른 적이 있거나 남의 글이 있는 스레드([`doubtful`])에서만 소유자가 시키지 않은 것으로 본다. 에이전트가 이어 부른 일은 그 값이 처음 시킨 사람이라 소유자의 다른 에이전트를 거쳐도 소유자 쪽이다.
//!
//! 1. 소유자 아닌 사람이 시킨 턴은 `memory.*` 도구를 쓰지 못한다([`refuse`]) — 읽기·쓰기 모두, 이름 앞머리로 가른다.
//! 2. 그런 부름의 폴 줄에는 [`WITHHELD_FIELD`] 가 실린다([`withheld`]) — 러너는 그 턴의 프롬프트에 기억을 싣지 않는다.
//! 3. 밤 정리(증류)는 소유자의 글만 읽고, 소유자 아닌 사람에게 불린 적이 있는 스레드([`super::assign_principal::others_expr`])를
//!    넣을 때와 집을 때 모두 뺀다. 회차가 입력 스레드를 직접 읽는 길도 같은 기준이다([`refuse_round_read`]).
//!
//! 판정에 필요한 값을 **읽지 못하면** 「모름」이 아니라 닫는 쪽이다(도구는 거절, 폴 줄은 싣지 않음 표시).
use serde_json::Value;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 폴 줄의 칸 — `true` 면 이 턴에 기억을 싣지 않는다. 러너 `mention_target` 이 같은 글자로 읽는다. 아닐 때는 칸을 싣지 않는다.
pub const WITHHELD_FIELD: &str = "memoryWithheld";
/// 소유자 아닌 사람이 시킨 턴의 기억 도구 거절 코드.
pub const CODE: &str = "memory_owner_only";
/// 밤 정리 회차가 읽을 수 없는 스레드의 거절 코드.
pub const ROUND_CODE: &str = "bg_thread_not_owner_only";

/// 이 에이전트에게 켜져 있는가. `agent` 는 인증된 계정이다.
pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::OWNER_MEMORY, Some(agent)) == "on"
}

/// 이 원인 글로 난 임대마다 시킨 사람이 소유자인가 — 비어 있으면 `null`(모름). `$1` 에이전트 · `$2` 원인 글.
const LEASES_SQL: &str = "select (case when l.principal_account_id is not null \
              then l.principal_account_id is not distinct from c.owner_account_id end) \
       from secret_turn_lease l left join agent_config c on c.account_id = l.agent_id \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid";

/// 원인 글이 선 스레드의 머리.
const ROOT_SQL: &str =
    "select coalesce(m.thread_root_id, m.id)::text from message m where m.id = $1::uuid";

/// 원인 글 `cause` 의 턴에 기억을 닫을 것인가. 임대에 적힌 시킨 사람을 먼저 보고, 임대가 없으면 원인 글에서 발급과 같은 계산으로 읽는다.
/// 그래도 모르면 그 스레드가 [`doubtful`] 인가로 정한다.
async fn closed_for(pool: &PgPool, agent: &str, cause: &str) -> sqlx::Result<bool> {
    let leases: Vec<Option<bool>> = sqlx::query_scalar(LEASES_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_all(pool)
        .await?;
    if leases.contains(&Some(false)) {
        return Ok(true);
    }
    if leases.is_empty() {
        if let Some(p) = cause_principal(pool, agent, cause).await? {
            return Ok(owner(pool, agent).await.as_deref() != Some(p.as_str()));
        }
    } else if !leases.contains(&None) {
        return Ok(false);
    }
    cause_doubtful(pool, agent, cause).await
}

/// 임대가 없는 원인 글의 시킨 사람 — 발급과 같은 계산이다. `None` 은 「모름」. 읽기 범위([`super::principal_read`])도 같이 쓴다.
pub async fn cause_principal(
    pool: &PgPool,
    agent: &str,
    cause: &str,
) -> sqlx::Result<Option<String>> {
    let mut read = super::assign_principal::principals(pool, agent, &[cause.to_owned()]).await?;
    Ok(read.remove(&cause.to_ascii_lowercase()).flatten())
}

/// 원인 글이 선 스레드가 [`doubtful`] 인가. 읽기 범위([`super::principal_read`])도 같이 쓴다.
pub async fn cause_doubtful(pool: &PgPool, agent: &str, cause: &str) -> sqlx::Result<bool> {
    let root: String = sqlx::query_scalar(ROOT_SQL)
        .bind(cause)
        .fetch_one(pool)
        .await?;
    Ok(!doubtful(pool, agent, &[root]).await?.is_empty())
}

/// 기억 도구를 거절할 답 — 거절할 것이 없으면 `None`. 스위치는 부르는 쪽이 본다.
pub async fn refuse(pool: &PgPool, agent: &str, cause: Option<&str>, tool: &str) -> Option<String> {
    if !tool.starts_with("memory.") {
        return None;
    }
    match closed_for(pool, agent, cause?).await {
        Ok(false) => None,
        Ok(true) => Some(refusal(
            CODE,
            "이 턴은 에이전트 소유자가 시킨 일로 확인되지 않아 기억을 읽거나 쓸 수 없다 — 기억 없이 일하고 다시 부르지 마라",
        )),
        Err(_) => Some(lookup_failed()),
    }
}

/// 스레드마다 남의 글(소유자 아닌 사람, 소유자가 다른 에이전트)이 있는가 — `called` 면 남이 부른 적이 있거나, 남이 시킨 것으로 적힌 줄·시킨 사람을 계산했는데 소유자가 아닌 줄(모름 포함)·소유자가
/// 아닌 계정이 답한 카드(고른 답·글로 한 답, 답한 이를 모르는 것 포함)가 있는 스레드도 센다.
/// `$1` 에이전트 · `$2` 스레드 머리들.
fn others_side_sql(called: bool) -> String {
    use super::assign_principal::{others_expr, others_said_expr};
    let args = ("$1::uuid", "t.root", "o.id");
    let mut cond = others_said_expr(args.0, args.1, args.2);
    if called {
        cond = format!(
            "{cond} or {} or exists (select 1 from message op \
               where (op.thread_root_id = t.root or op.id = t.root) \
                 and ((op.principal_account_id is not null and op.principal_account_id is distinct from o.id) \
                   or (op.shadow_principal_branch is not null and op.shadow_principal_id is distinct from o.id) \
                   or op.meta->'ask'->>'answeredBy' <> coalesce(o.id::text, '') \
                   or op.meta->'ask'->>'repliedBy' <> coalesce(o.id::text, '-') \
                   or (op.meta->'ask'->>'closedReason' = 'replied' and op.meta->'ask'->>'closedBy' is distinct from o.id::text) \
                   or {}))",
            others_expr(args.0, args.1, args.2),
            super::principal_shadow::reply_unknown("op.meta->'ask'")
        );
    }
    format!(
        "select t.root::text from unnest($2::uuid[]) as t(root) \
         cross join (select (select c.owner_account_id from agent_config c where c.account_id = $1::uuid) as id) o \
         where {cond}"
    )
}

/// 그 가운데 시킨 사람을 모르는 턴에 기억을 닫을 스레드들 — 남이 부른 적이 있거나, 남의 글 또는 남이 시킨
/// 것으로 적힌 줄이 있거나, 시킨 사람을 확인하지 못한 줄·소유자가 답하지 않은 카드가 있다. 앞선 턴이 있었는지는 묻지 않는다.
/// 폴과 도구가 같이 쓴다.
pub async fn doubtful(pool: &PgPool, agent: &str, roots: &[String]) -> sqlx::Result<Vec<String>> {
    static S: OnceLock<String> = OnceLock::new();
    sqlx::query_scalar(S.get_or_init(|| others_side_sql(true)).as_str())
        .bind(agent)
        .bind(roots)
        .fetch_all(pool)
        .await
}

/// 그 스레드에 남의 글이 있는가.
async fn others_said(pool: &PgPool, agent: &str, root: &str) -> sqlx::Result<bool> {
    static S: OnceLock<String> = OnceLock::new();
    let rows: Vec<String> = sqlx::query_scalar(S.get_or_init(|| others_side_sql(false)).as_str())
        .bind(agent)
        .bind(vec![root.to_owned()])
        .fetch_all(pool)
        .await?;
    Ok(!rows.is_empty())
}

/// 밤 정리 회차가 입력 스레드를 직접 읽는 도구를 거절할 답. 남이 부른 적 있는 스레드는 셋 다, 글 읽기는 남의 글이
/// 하나라도 있으면 거절한다(요약에는 소유자의 글만 실려 있다). 스위치는 부르는 쪽이 본다.
pub async fn refuse_round_read(
    pool: &PgPool,
    agent: &str,
    tool: &str,
    args: &Value,
) -> Option<String> {
    if !matches!(tool, "message.read" | "thread.note" | "thread.plan") {
        return None;
    }
    // 입력에 없는 스레드·빈 칸은 앞의 회차 문지기가 이미 거절했다.
    let root = args.get("threadRootId").and_then(Value::as_str)?;
    let mut closed = match called_by_others(pool, agent, &[root.to_owned()]).await {
        Ok(v) => !v.is_empty(),
        Err(_) => return Some(lookup_failed()),
    };
    if !closed && tool == "message.read" {
        closed = match others_said(pool, agent, root).await {
            Ok(b) => b,
            Err(_) => return Some(lookup_failed()),
        };
    }
    closed.then(|| {
        refusal(
            ROUND_CODE,
            "이 스레드는 회차에서 직접 읽을 수 없다 — 입력에 실린 요약만 쓴다",
        )
    })
}

fn refusal(code: &str, message: &str) -> String {
    super::mcp::tool_error(code, message).to_string()
}

fn lookup_failed() -> String {
    refusal(
        "internal",
        "could not tell who asked for this turn; nothing was read or written",
    )
}

/// 그 가운데 소유자 아닌 사람에게 불린 적이 있는 스레드들.
pub async fn called_by_others(
    pool: &PgPool,
    agent: &str,
    roots: &[String],
) -> sqlx::Result<Vec<String>> {
    let rows: Vec<(String, bool)> = sqlx::query_as(super::assign_principal::others_sql())
        .bind(agent)
        .bind(roots)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().filter(|r| r.1).map(|r| r.0).collect())
}

/// 폴 줄에 [`WITHHELD_FIELD`] 를 실을 것인가(순수). `principal` 의 바깥 `None` 은 못 읽음, 안쪽 `None` 은 「모름」이다.
/// 모르면 그 스레드가 [`doubtful`] 인가(`None` 은 못 읽음)로 정한다.
pub fn withheld(
    principal: Option<Option<&str>>,
    doubtful: Option<bool>,
    owner: Option<&str>,
) -> bool {
    match principal {
        None => true,
        Some(None) => doubtful.unwrap_or(true),
        Some(p) => p != owner,
    }
}

/// 이 에이전트의 소유자. 못 읽으면 `None` — 시킨 사람이 적힌 부름은 모두 싣지 않는 쪽이 된다.
pub async fn owner(pool: &PgPool, agent: &str) -> Option<String> {
    sqlx::query_scalar::<_, Option<String>>(
        "select owner_account_id::text from agent_config where account_id = $1::uuid",
    )
    .bind(agent)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_follows_the_thread_and_unread_closes() {
        let a = Some("a");
        assert!(!withheld(Some(None), Some(false), a));
        assert!(withheld(Some(None), Some(true), a));
        assert!(withheld(Some(None), None, a));
        assert!(!withheld(Some(a), Some(true), a));
        assert!(withheld(Some(Some("b")), Some(false), a));
        assert!(withheld(Some(Some("b")), Some(false), None));
        assert!(withheld(None, Some(false), a));
    }

    #[test]
    fn default_is_off() {
        assert_eq!(super::super::switches::OWNER_MEMORY.default, "off");
    }
}
