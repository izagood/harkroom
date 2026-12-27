//! F1c-pw2 부름의 부모 위임 — `agent.call` 의 의무 있는 부름이 **어느 의무를 하다가 선 것인지**를 위임 행
//! (`team_delegation.parent_delegation_id`, 마이그레이션 232)에 적는다. 경로 대기 판정이 윗줄을 위임 사슬로 따라갈 근거다.
//!
//! - **정하는 법**: [`decide`] 가 이 턴을 깨운 글(오퍼레이터가 확인한 원인) **한 단계만** 본다. 사슬을 거슬러 올라가지 않는다.
//!   ① 원인이 같은 스레드의 위임 글이고 내가 그 위임의 열린 담당이면 → 그 위임([`TAKEN_SQL`]).
//!   ② 원인이 내가 넘긴 일의 결말이면(결말 inbox 는 위임 글을 가리키고, 담당의 보고·실패 글이면 그 글이 닫은 부름이다) → 그 부름의 부모를 물려받는다
//!   ([`INHERIT_SQL`]) — 결말을 받고 이어서 넘기는 부름은 앞 부름과 같은 의무 아래의 일이다.
//!   ③ 그 밖(예약 줄·사람 글·다시 부름)은 모른다 — 비운다. 모르는 부름은 판정이 지금처럼 계정으로 오른다(덜 막는 쪽).
//! - **같은 스레드만.** 경로 대기는 스레드 안의 순서라, 다른 스레드의 위임은 부모로 적지 않는다.
//! - **이 모듈은 적기만 한다.** 읽는 것은 뒤 판(경로 대기 판정)이다.
//! - 칸이 아직 없는 DB(마이그레이션 전)에서는 [`write_ready`] 가 거짓이고 아무것도 정하지 않는다.
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 위임 행에 부모를 적는 데 드는 권한(글 쓰기 풀). 칸이 없으면 확인이 실패하고 꺼진 채 남는다.
pub const PARENT_WRITE_PRIVILEGES: &[(&str, &str)] =
    &[("team_delegation.parent_delegation_id", "INSERT")];

static WRITE_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PARENT_WRITE_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable_write() {
    WRITE_READY.store(true, Ordering::Relaxed);
}

/// 부모를 적을 수 있나.
pub fn write_ready() -> bool {
    WRITE_READY.load(Ordering::Relaxed)
}

/// 부모까지 적는 위임 행 문장 — [`super::delegate_write::insert_row`] 가 부모가 있을 때만 쓴다(없으면 옛 문장 그대로).
/// `$1`~`$11` 은 [`super::call_report_to::INSERT_WITH_REPORT_TO_SQL`] 과 같고(보고처는 비어도 된다) `$12` 부모 위임.
/// 232 가 깔린 DB 에는 보고처 칸(231)도 있다.
pub const INSERT_WITH_PARENT_SQL: &str = "insert into team_delegation \
       (message_id, team_id, lead_account_id, channel_id, thread_root_id, kind, plan_step_id, close_on, paths, \
        report_to_channel_id, report_to_root_id, parent_delegation_id, deadline_at) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6, $7, $8, $9::text[], $10::uuid, $11::uuid, \
             $12::uuid, now() + interval '1 day') \
     returning id::text";

/// ① 내가 받은 일 — `$1` 나, `$2` 원인 글, `$3` 앵커 스레드. 원인 글이 세운 위임 가운데 내가 열린 담당인 것.
pub const TAKEN_SQL: &str = "select d.id::text \
       from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
      where d.message_id = $2::uuid and d.thread_root_id = $3::uuid \
        and i.delegate_account_id = $1::uuid and i.outcome is null \
      order by d.created_at desc, d.id desc limit 1";

/// ② 물려받을 앞 부름 — `$1` 나, `$2` 원인 글, `$3` 앵커 스레드. 내가 이 스레드에서 넘긴 부름 가운데 ⓐ 원인 글이 그 위임 글이거나
/// ⓑ 원인 글이 **닫은** 부름(`team_delegation_item.closed_by_message_id` — 보고·실패 글이든 reply 를 닫은 답글이든)의 부모(비었으면 빈 채로).
/// 서로 다른 부모 줄을 모두 돌려주고 하나로 모일 때만 쓴다([`super::call_report_to::only_one`]) — 한 글이 여러 부름을 닫았는데
/// 부모가 갈리면 비운다. 원인 글과 이어진 부름이 없으면(닫지 않은 답글 등) 물려받지 않는다 — 같은 담당에게 넘긴 가장 최근 부름으로 대신하지 않는다.
pub const INHERIT_SQL: &str = "select distinct d.parent_delegation_id::text \
       from team_delegation d \
      where d.lead_account_id = $1::uuid and d.thread_root_id = $3::uuid \
        and (d.message_id = $2::uuid \
             or exists (select 1 from team_delegation_item i \
                         where i.delegation_id = d.id and i.closed_by_message_id = $2::uuid))";

/// 이 부름의 부모 위임. 원인이 없거나 형식이 아니면, 또는 칸이 없으면 없음.
pub(crate) async fn decide(
    conn: &mut PgConnection,
    me: &str,
    cause: Option<&str>,
    anchor_root: &str,
) -> Result<Option<String>, sqlx::Error> {
    if !write_ready() {
        return Ok(None);
    }
    let Some(cause) = cause.filter(|c| super::msg_read::is_uuid(c)) else {
        return Ok(None);
    };
    let taken: Option<String> = sqlx::query_scalar(TAKEN_SQL)
        .bind(me)
        .bind(cause)
        .bind(anchor_root)
        .fetch_optional(&mut *conn)
        .await?;
    if taken.is_some() {
        return Ok(taken);
    }
    let inherited: Vec<Option<String>> = sqlx::query_scalar(INHERIT_SQL)
        .bind(me)
        .bind(cause)
        .bind(anchor_root)
        .fetch_all(&mut *conn)
        .await?;
    Ok(super::call_report_to::only_one(inherited).flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_sql_binds_the_parent_last() {
        assert!(INSERT_WITH_PARENT_SQL.contains("parent_delegation_id, deadline_at"));
        assert!(INSERT_WITH_PARENT_SQL.contains("$12::uuid, now()"));
        assert!(!INSERT_WITH_PARENT_SQL.contains("$13"));
    }

    #[test]
    fn both_reads_stay_in_the_anchor_thread_and_bind_three() {
        for sql in [TAKEN_SQL, INHERIT_SQL] {
            assert!(sql.contains("d.thread_root_id = $3::uuid"), "{sql}");
            assert!(!sql.contains("$4"), "{sql}");
        }
        // 받은 일은 열린 담당일 때만.
        assert!(TAKEN_SQL.contains("i.outcome is null"));
        // 물려받기는 원인 글이 닫은 부름으로만 — 담당이 같은 가장 최근 부름으로 대신하지 않는다.
        assert!(INHERIT_SQL.contains("i.closed_by_message_id = $2::uuid"));
        assert!(!INHERIT_SQL.contains("delegate_account_id"));
        // 최신순 한 건으로 고르지 않는다 — 갈리면 비운다.
        assert!(INHERIT_SQL.starts_with("select distinct "));
        assert!(!INHERIT_SQL.contains("limit"));
    }
}
