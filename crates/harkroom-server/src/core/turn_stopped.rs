//! 멈춘 턴의 부름을 거절한다 — 사람이 턴을 멈춘 뒤에 그 턴이 세우는 의무 있는 부름은 아무것도 쓰지 않고 [`CODE`] 로 끝난다.
//!
//! - **지금 턴**: 그 에이전트가 이 원인 글로 받은 가장 최근 임대. 끝난 임대도 본다 — 멈춘 턴의 임대는 부름보다 먼저 끝날 수 있다.
//! - **멈췄나**: 그 임대가 생긴 **뒤에** ① 하던 위임에서 내 의무가 `canceled` 로 닫혔거나 ② 그 턴의 일에 취소가 적혔을 때. 멈추기 전에 세운
//!   카드의 답 등으로 다시 깬 턴은 새 임대라 걸리지 않는다. 위임자가 닫았거나 새 위임으로 대체된 것은 멈춤이 아니다.
//! - **하던 위임**: 턴의 일에 적힌 위임. 일을 모를 때만 원인 글의 위임이고, 그때 내가 넘긴 위임은 뺀다.
//! - 임대가 없거나 못 읽으면 멈추지 않은 것으로 본다. 잠금 오류만 그대로 올린다 — 부름이 통째로 되돌아간다.
//! - 정리([`super::turn_settle`])와 겹치면: 의무 줄을 먼저 잠가 정리의 커밋을 기다린 뒤, 새 문장으로 읽는다.
use super::decide_core::is_retryable_lock_error;
use sqlx::{Connection, PgConnection};

/// 거절 코드.
pub const CODE: &str = "turn_stopped";
/// 거절 문구.
pub const MESSAGE: &str =
    "this turn was stopped, so it cannot hand work to other agents — nothing was posted";

/// 지금 턴(에이전트 `$1`, 원인 글 `$2`)의 임대 `l` 과, 그 턴이 하던 위임에서 내 의무 `i`.
macro_rules! duty {
    ($head:literal, $tail:literal) => {
        concat!(
            "with l as materialized (\
               select s.created_at, k.id as work, k.delegation_id, k.canceled_at \
                 from secret_turn_lease s left join auth_work k on k.id = s.auth_work_id \
                where s.agent_id = $1::uuid and s.cause_message_id = $2::uuid \
                order by s.created_at desc, s.id desc limit 1), \
             t as materialized (\
               select l.delegation_id as id from l where l.work is not null and l.delegation_id is not null \
               union \
               select d.id from l join team_delegation d on d.message_id = $2::uuid and d.lead_account_id <> $1::uuid \
                where l.work is null) ",
            $head,
            " from team_delegation_item i join t on t.id = i.delegation_id where i.delegate_account_id = $1::uuid ",
            $tail
        )
    };
}

/// 내 의무 줄을 잠근다 — 그 의무를 닫는 중인 트랜잭션이 있으면 끝나기를 기다린다.
pub const HOLD_SQL: &str = duty!("select i.delegation_id::text", "for share of i");

/// 멈췄나. [`HOLD_SQL`] 뒤에 따로 읽는다 — 같은 문장이면 기다리기 전의 모습을 볼 수 있다.
pub const STOPPED_SQL: &str = duty!(
    "select coalesce((select l.canceled_at >= l.created_at from l), false) or exists (select 1",
    "and i.outcome = 'canceled' and i.closed_at >= (select l.created_at from l))"
);

async fn read(conn: &mut PgConnection, agent: &str, cause: &str) -> Result<bool, sqlx::Error> {
    let mut sp = conn.begin().await?;
    sqlx::query(HOLD_SQL)
        .bind(agent)
        .bind(cause)
        .execute(&mut *sp)
        .await?;
    let stopped = sqlx::query_scalar(STOPPED_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_one(&mut *sp)
        .await?;
    sp.commit().await?;
    Ok(stopped)
}

/// 원인 글 `cause` 로 돈 턴이 멈췄나 — 못 읽으면(잠금 오류도) `None` 이고, 저장점까지만 되돌아가 부르는 쪽의 글은 남는다. 임대가 있는지는
/// 부르는 쪽이 먼저 본다.
pub(crate) async fn known(conn: &mut PgConnection, agent: &str, cause: &str) -> Option<bool> {
    if !super::wake_origin::ready() || !super::msg_read::is_uuid(cause) {
        return None;
    }
    read(conn, agent, cause)
        .await
        .inspect_err(|e| eprintln!("turn stopped: unknown ({})", crate::db_trace::kind(e)))
        .ok()
}

/// 이 부름을 세우는 턴이 멈췄나. 채널 잠금 뒤, 글을 넣기 전에 부른다.
pub(crate) async fn stopped(
    conn: &mut PgConnection,
    agent: &str,
    cause: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let Some(cause) = cause.filter(|c| super::msg_read::is_uuid(c)) else {
        return Ok(false);
    };
    if !super::wake_origin::ready() {
        return Ok(false);
    }
    match read(conn, agent, cause).await {
        Ok(v) => Ok(v),
        Err(e) if is_retryable_lock_error(&e) => Err(e),
        Err(e) => {
            eprintln!("turn stopped: unknown ({})", crate::db_trace::kind(&e));
            Ok(false)
        }
    }
}
