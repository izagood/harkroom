//! 위임 이어짐 W1 — 깨움 행(`wake.delegation_id`)과 턴 임대(`secret_turn_lease.delegation_id`, 마이그레이션 253)에 그 깨움·턴을
//! 낳은 위임 id 를 **찍기만** 한다. 읽는 곳은 아직 없다(W2 가 닫기·update·늦은 보고·보고처·부모를 이 값으로 바꾼다).
//!
//! - 찍는 자리: 위임 글로 담당을 깨울 때([`super::delegate_write`]) · 결말로 위임자를 깨울 때([`super::turn_settle`]) ·
//!   update 로 위임자를 깨울 때(`loops::delegation_deadline`) · 예약 줄이 뜰 때(`loops::wake` — 줄의 `meta.wake.delegationId`,
//!   목적 루프 줄이면 `meta.wake.loop.workId` 작업의 `delegation_id`).
//! - 임대: 발급([`super::turn_lease::issue`])이 같은 트랜잭션에서 (에이전트, 원인 글)의 깨움 행에 찍힌 위임 id 가 **하나뿐일 때만**
//!   임대로 옮긴다. 둘 이상이면 고르지 않고 비운다 — 비면 「모름」이라 지금의 추론 길이 그대로 돈다.
//! - 꺼짐: 기동 때 [`STAMP_PRIVILEGES`] 가 다 있어야 켠다([`enable`]). 칸이 없는 DB(마이그레이션 전)·권한이 모자란 역할이면 꺼진 채
//!   아무 문장도 돌지 않는다. 켜져 있어도 문장마다 savepoint 로 감싸 실패가 부른 쪽 트랜잭션으로 번지지 않는다(로그 한 줄).
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// 찍는 데 드는 권한(글 쓰기 풀). 칸이 없으면 확인이 실패하고 꺼진 채 남는다.
pub const STAMP_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.delegation_id", "SELECT"),
    ("wake.delegation_id", "UPDATE"),
    ("secret_turn_lease.delegation_id", "UPDATE"),
    ("team_delegation.id", "SELECT"),
    ("work.delegation_id", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`STAMP_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 찍을 수 있나.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// 글 `$1` 로 계정 `$2` 를 깨운 열린 깨움 행에 위임 `$3` 을 찍는다. 위임 행이 없으면 0줄.
pub const STAMP_WAKE_SQL: &str = "update wake w set delegation_id = d.id \
       from team_delegation d \
      where d.id = $3::uuid and w.message_id = $1::uuid and w.account_id = $2::uuid \
        and w.state in ('pending', 'delivered') and w.delegation_id is distinct from d.id";

/// 예약 줄 `$1` 이 계정 `$2` 를 깨운 열린 깨움 행에 그 줄이 가리키는 위임을 찍는다 — `meta.wake.delegationId`(`turn.wake` 의 인자)가
/// 먼저, 없으면 목적 루프 줄의 `meta.wake.loop.workId` 작업에 걸린 위임. 글자로 견줘 uuid 가 아닌 값에서 형 변환 오류가 나지 않게 한다.
pub const STAMP_WAKE_LINE_SQL: &str = "update wake w set delegation_id = x.id \
       from (select coalesce( \
                (select d.id from team_delegation d where d.id::text = m.meta->'wake'->>'delegationId'), \
                (select k.delegation_id from work k where k.id::text = m.meta->'wake'->'loop'->>'workId')) as id \
               from message m where m.id = $1::uuid) x \
      where x.id is not null and w.message_id = $1::uuid and w.account_id = $2::uuid \
        and w.state in ('pending', 'delivered') and w.delegation_id is distinct from x.id";

/// 임대 `$1` 에 (에이전트 `$2`, 원인 글 `$3`)의 깨움 행에 찍힌 위임 id 를 옮긴다 — 서로 다른 값이 하나뿐일 때만.
/// 깨움 행의 상태는 보지 않는다(러너가 읽음 처리한 뒤의 다시 주기·다시 깨움 임대도 같은 글의 위임을 잇는다).
pub const LEASE_COPY_SQL: &str = "update secret_turn_lease l set delegation_id = x.id \
       from (select min(w.delegation_id::text)::uuid as id from wake w \
              where w.account_id = $2::uuid and w.message_id = $3::uuid and w.delegation_id is not null \
             having count(distinct w.delegation_id) = 1) x \
      where l.id = $1::uuid";

/// savepoint 안에서 한 문장 — 실패는 로그 한 줄로 삼키고 그 문장만 되돌린다.
async fn guarded(
    conn: &mut PgConnection,
    what: &str,
    q: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
) {
    use sqlx::Connection;
    let Ok(mut sp) = conn.begin().await else {
        eprintln!("delegation thread: {what} skipped (savepoint)");
        return;
    };
    match q.execute(&mut *sp).await {
        Ok(_) => {
            if sp.commit().await.is_err() {
                eprintln!("delegation thread: {what} skipped (release)");
            }
        }
        Err(e) => {
            eprintln!(
                "delegation thread: {what} skipped ({})",
                e.as_database_error().map_or("io", |_| "db")
            );
            let _ = sp.rollback().await;
        }
    }
}

/// 위임 `delegation` 으로 글 `message_id` 가 `account` 를 깨운 깨움 행에 그 위임 id 를 찍는다. 꺼져 있으면 아무것도 하지 않는다.
pub async fn stamp_wake(
    conn: &mut PgConnection,
    message_id: &str,
    account: &str,
    delegation: &str,
) {
    if !ready() {
        return;
    }
    let q = sqlx::query(STAMP_WAKE_SQL)
        .bind(message_id)
        .bind(account)
        .bind(delegation);
    guarded(conn, "wake", q).await;
}

/// 예약 줄 `message_id` 가 `account` 를 깨운 깨움 행에 그 줄이 가리키는 위임을 찍는다. 꺼져 있으면 아무것도 하지 않는다.
pub async fn stamp_wake_line(conn: &mut PgConnection, message_id: &str, account: &str) {
    if !ready() {
        return;
    }
    let q = sqlx::query(STAMP_WAKE_LINE_SQL)
        .bind(message_id)
        .bind(account);
    guarded(conn, "wake line", q).await;
}

/// 갓 낸 임대 `lease_id` 에 원인 글 깨움 행의 위임 id 를 옮긴다. 꺼져 있으면 아무것도 하지 않는다.
pub async fn copy_to_lease(
    conn: &mut PgConnection,
    lease_id: &str,
    agent_id: &str,
    cause_message_id: &str,
) {
    if !ready() {
        return;
    }
    let q = sqlx::query(LEASE_COPY_SQL)
        .bind(lease_id)
        .bind(agent_id)
        .bind(cause_message_id);
    guarded(conn, "lease", q).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_only_open_wakes_of_that_message_and_account() {
        for sql in [STAMP_WAKE_SQL, STAMP_WAKE_LINE_SQL] {
            assert!(
                sql.contains("w.message_id = $1::uuid and w.account_id = $2::uuid"),
                "{sql}"
            );
            assert!(sql.contains("w.state in ('pending', 'delivered')"), "{sql}");
        }
        // 위임 행이 있는 값만 찍는다(FK 오류로 부른 쪽을 깨지 않게).
        assert!(STAMP_WAKE_SQL.contains("from team_delegation d"));
        assert!(STAMP_WAKE_LINE_SQL.contains("d.id::text = m.meta->'wake'->>'delegationId'"));
        assert!(STAMP_WAKE_LINE_SQL.contains("k.id::text = m.meta->'wake'->'loop'->>'workId'"));
    }

    #[test]
    fn lease_copies_only_a_single_delegation() {
        assert!(LEASE_COPY_SQL.contains("having count(distinct w.delegation_id) = 1"));
        assert!(LEASE_COPY_SQL.contains("w.account_id = $2::uuid and w.message_id = $3::uuid"));
        assert!(LEASE_COPY_SQL.contains("where l.id = $1::uuid"));
    }
}
