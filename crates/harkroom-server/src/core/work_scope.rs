//! P2a D1 — 지금 도는 턴이 맡은 작업(메모·감시 예약·cancel 의 범위)을 원인 글로 정한다.
//!
//! - 쪼개기 스위치가 `on` 이 아니거나 원인 글이 없으면 늘 `''`(스레드 전체 — 옛 동작). 그때 부르는 쪽은 옛 SQL 을 그대로 쓴다.
//! - 정하는 길은 D2 의 [`crate::core::turn_cap::CAUSE_WORK_SQL`](라우팅·낳은 글, 내 열린 작업만)에 하나를 더한다:
//!   감시 예약이 울린 턴은 원인 글이 예약 줄이라 라우팅되지 않는다 → 그 예약에 적힌 `work_key` 를 잇는다.
//! - 「스레드의 가장 새 열린 작업」으로는 정하지 않는다(짐작 금지). 못 정하면 `''`.
use crate::core::work_route::{Split, split};
use sqlx::PgPool;

/// 울린 예약 줄 → 그 예약의 작업(내 예약·같은 스레드·아직 열린 작업만). $1 agent, $2 channel, $3 root, $4 cause.
pub const WAKE_WORK_SQL: &str = "select aw.work_key from agent_wake aw \
       join work w on w.id::text = aw.work_key \
      where aw.message_id = $4::uuid and aw.account_id = $1::uuid and aw.work_key <> '' \
        and w.assignee_account_id = $1::uuid and w.channel_id = $2::uuid and w.thread_root_id = $3::uuid \
        and w.closed_at is null \
      limit 1";

/// 순수 관문 — 작업 범위를 볼지.
pub fn scoped(mode: Split, cause: Option<&str>) -> bool {
    mode == Split::On && cause.is_some_and(is_uuid)
}

/// 36자 하이픈 uuid 꼴인가(서버 다른 곳의 `is_uuid` 와 같은 판정).
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// 턴의 작업 열쇠. `''` = 스레드 전체.
pub async fn turn_work(
    read: &PgPool,
    agent: &str,
    channel: &str,
    root: &str,
    cause: Option<&str>,
) -> sqlx::Result<String> {
    if !scoped(split(), cause) {
        return Ok(String::new());
    }
    let cause = cause.unwrap_or_default();
    if let Some(w) =
        crate::core::turn_cap::work_for_cause(read, agent, channel, root, cause).await?
    {
        return Ok(w);
    }
    let w: Option<String> = sqlx::query_scalar(WAKE_WORK_SQL)
        .bind(agent)
        .bind(channel)
        .bind(root)
        .bind(cause)
        .fetch_optional(read)
        .await?;
    Ok(w.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_with_a_uuid_cause_is_scoped() {
        let c = "00000000-0000-0000-0000-000000000001";
        assert!(scoped(Split::On, Some(c)));
        assert!(!scoped(Split::Shadow, Some(c)));
        assert!(!scoped(Split::Off, Some(c)));
        assert!(!scoped(Split::On, None));
        assert!(!scoped(Split::On, Some("nope")));
    }

    #[test]
    fn wake_branch_is_read_only_and_mine() {
        let low = WAKE_WORK_SQL.to_ascii_lowercase();
        for w in ["insert", "update", "delete"] {
            assert!(!low.contains(w));
        }
        assert!(low.contains("w.assignee_account_id = $1::uuid"));
        assert!(low.contains("w.closed_at is null"));
    }
}
