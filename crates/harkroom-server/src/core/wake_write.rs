//! 깨움 행 같이 쓰기(EA) — 에이전트 `inbox` 줄을 넣는 자리가 **같은 트랜잭션**에서 `wake` 행(181)도 쓴다.
//!
//! - 스위치 `HARKROOM_WAKE_WRITE`(`off`(기본) | `on`). 꺼져 있으면 이 모듈은 아무 문장도 돌지 않는다. `inbox` 줄은 그대로 쓰인다.
//! - **이 행은 읽힌다.** 깨움 전달([`super::wake_deliver`])이 대기 행을 오퍼레이터로 보내고, 턴 원천([`super::wake_source`],
//!   `HARKROOM_WAKE_SOURCE=wake`)·임대 원인 판정([`super::wake_cause`], `HARKROOM_WAKE_CAUSE`)·작업 잡기([`super::work_claim`])가
//!   열린 깨움 행으로 거른다. 그 길들이 켜져 있으면 여기서 빠뜨린 줄은 거울이 채울 때까지 그 길에 보이지 않는다.
//! - 행 모양과 중복 방지 키는 거울 루프([`crate::loops::wake_mirror`])와 같다: inbox 행 하나 = `wake.inbox_id` 하나
//!   (`on conflict (inbox_id) do nothing`). 여기서 먼저 쓴 줄은 거울이 다시 넣지 않고, 여기서 빠뜨린 줄은 거울이 뒤늦게 채운다.
//!   거울과 다른 점은 `work_id` 하나다 — 그 스레드에서 그 에이전트가 맡은 열린 작업 가운데 가장 새것을 적는다(없으면 빈다).
//! - 열쇠는 (글, 계정들)이다. inbox 줄을 어떤 문장으로 넣었든(골든 문장 포함) 그 뒤에 [`along`] 한 번이면 된다 —
//!   그 글·그 계정의 inbox 줄 가운데 아직 깨움이 없는 것을 모두 옮기고, 사유가 바뀐 줄(위임 줄 바꿔 적기)은 사유를 맞춘다.
//! - **실패는 부른 쪽으로 올린다**(E3-5). 한 묶음(트랜잭션 안이면 savepoint, 밖이면 자기 트랜잭션)으로 돌고, 실패하면 그 묶음을
//!   되돌린 뒤 오류를 돌려준다. 거울 루프가 없어져 여기서 빠진 깨움을 뒤에 채울 길이 없기 때문이다.
//! - 칸 넷(E3-1): `wire_id`(러너에게 나갈 숫자 id — inbox 줄이 있으면 그 줄의 id)·`team_id`·`via_edit`·`stale_notified_at` 을
//!   inbox 줄에서 베낀다. 이 칸을 읽는 경로는 아직 없다.
//! - 단독 쓰기([`write_alone`]): inbox 줄 없이 깨움 행 하나를 쓴다. `wire_id` 는 **inbox PK 수열**에서 뽑는다 — 숫자 공간이
//!   하나라 러너가 쥔 inbox 번호와 겹치지 않는다. 부르는 곳은 아직 없다(뒤 단계). 쓰기 역할에 그 수열의 USAGE 가 있어야 한다
//!   ([`WAKE_ALONE_SEQUENCES`]).
//! - 출처와 권한용 일(280): 깨움 행을 넣는 함수는 모두 [`Stamp`] 를 받아 **같은 문장**에서 적는다([`super::wake_origin`]). 이 파일 밖에서
//!   `wake` 에 넣는 코드는 없어야 하고, 시험이 그것을 본다.
//! - 읽음: inbox 줄을 읽음으로 바꾸는 자리는 [`READ_CLOSE_SQL`] 한 문장으로 깨움도 같이 닫는다([`mark_read`]).
//!   실패하면 옛 문장으로 다시 한다 — 읽음 처리는 스위치 때문에 실패하지 않는다.
use super::wake_origin::Stamp;
use sqlx::{PgConnection, PgPool};

/// 스위치 환경 변수.
pub const WAKE_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("wake", "SELECT"),
    ("wake", "INSERT"),
    ("wake", "UPDATE"),
    ("inbox", "SELECT"),
    ("account", "SELECT"),
    ("message", "SELECT"),
    ("work", "SELECT"),
];

/// 단독 쓰기([`write_alone`])가 더 쓰는 수열 권한 — inbox PK 수열에서 `wire_id` 를 뽑는다. identity 칸은 `insert on inbox`
/// 만으로 번호가 매겨지므로 이 권한은 따로 줘야 한다.
pub const WAKE_ALONE_SEQUENCES: &[(&str, &str)] = &[("inbox_id_seq", "USAGE")];

/// E3-5 부터 늘 켜져 있다(스위치 걷음).
pub const fn enabled() -> bool {
    true
}

/// 글 `$1` 로 계정들 `$2` 에게 간 에이전트 inbox 줄 가운데 아직 깨움이 없는 것을 옮긴다. 거울 문장과 같은 모양 + `work_id`.
pub const ALONG_SQL: &str = "insert into wake (account_id, message_id, channel_id, thread_root_id, work_id, reason, inbox_id, created_at, \
                        wire_id, team_id, via_edit, stale_notified_at, origin, auth_work_id) \
     select i.account_id, i.message_id, m.channel_id, coalesce(m.thread_root_id, m.id), \
            (select k.id from work k \
              where k.thread_root_id = coalesce(m.thread_root_id, m.id) \
                and k.assignee_account_id = i.account_id and k.closed_at is null \
              order by k.created_at desc, k.id desc limit 1), \
            i.reason, i.id, i.created_at, i.id, i.team_id, i.via_edit, i.stale_notified_at, $3::text, $4::uuid \
       from inbox i \
       join account a on a.id = i.account_id and a.kind = 'agent' \
       join message m on m.id = i.message_id \
      where i.message_id = $1::uuid and i.account_id = any($2::uuid[]) \
        and not exists (select 1 from wake w where w.inbox_id = i.id) \
     on conflict (inbox_id) do nothing";

/// 같은 열쇠의 inbox 줄이 사유를 바꿨으면(위임 줄 바꿔 적기) 깨움의 사유를 맞춘다. 닫힌 깨움도 맞춘다 — 사유는 줄이
/// 닫힌 뒤에도 판정이 읽는다(부른 사유·후속 보고 검사, [`super::wake_cause`]). 상태·닫힌 시각은 건드리지 않는다.
pub const REASON_SQL: &str = "update wake w set reason = i.reason, origin = $3::text, auth_work_id = $4::uuid \
       from inbox i \
      where i.id = w.inbox_id and i.message_id = $1::uuid and i.account_id = any($2::uuid[]) \
        and w.reason <> i.reason";

/// inbox 줄 없이 깨움 행 하나 — 계정 `$1`(에이전트만)·글 `$2`·사유 `$3`·팀 `$4`·수정으로 생김 `$5`. `wire_id` 는 inbox PK
/// 수열에서 뽑는다(새 수열 금지). `inbox_id` 는 빈다. 작업·채널·스레드 뿌리는 [`ALONG_SQL`] 과 같은 식으로 채운다.
/// 계정이 에이전트가 아니거나 글이 없으면 0줄이고, 그때는 수열도 쓰지 않는다.
pub const ALONE_SQL: &str = "insert into wake (account_id, message_id, channel_id, thread_root_id, work_id, reason, wire_id, team_id, via_edit, origin, auth_work_id) \
     select a.id, m.id, m.channel_id, coalesce(m.thread_root_id, m.id), \
            (select k.id from work k \
              where k.thread_root_id = coalesce(m.thread_root_id, m.id) \
                and k.assignee_account_id = a.id and k.closed_at is null \
              order by k.created_at desc, k.id desc limit 1), \
            $3::text, nextval(pg_get_serial_sequence('inbox', 'id')::regclass), $4::uuid, $5::bool, $6::text, $7::uuid \
       from account a \
       join message m on m.id = $2::uuid \
      where a.id = $1::uuid and a.kind = 'agent' \
     returning wire_id";

/// inbox 줄이 지워졌을 때(안 읽은 줄을 새 줄로 갈음) 그 줄의 열린 깨움을 `canceled` 로 닫는다 — 지워진 부름이 깨움 행에만
/// 열린 채 남지 않게. `$1` 은 지워진 inbox 줄 id 들.
pub const CANCEL_SQL: &str = "update wake set state = 'canceled', closed_at = now() \
      where inbox_id = any($1::bigint[]) and state in ('pending', 'delivered')";

/// 읽음 + 닫기 한 문장 — 계정 `$1` 의 inbox 줄 `$2` 를 읽음으로 바꾸고, 그 줄의 열린 깨움을 `done` 으로 닫는다.
/// 돌려주는 수는 읽음으로 바뀐 inbox 줄 수다(옛 문장의 `rows_affected` 와 같다).
pub const READ_CLOSE_SQL: &str = "with r as (\
       update inbox set read_at = now() \
        where account_id = $1::uuid and id = any($2::bigint[]) and read_at is null \
       returning id, read_at), \
     c as (\
       update wake w set state = 'done', closed_at = r.read_at \
         from r where w.inbox_id = r.id and w.state in ('pending', 'delivered') \
       returning 1) \
     select (select count(*) from r)::int8, (select count(*) from c)::int8";

/// 옛 읽음 문장(스위치가 꺼져 있을 때, 그리고 [`READ_CLOSE_SQL`] 이 실패했을 때).
pub const READ_SQL: &str = "update inbox set read_at = now() where account_id = $1::uuid and id = any($2::bigint[]) and read_at is null";

async fn along_inner(
    conn: &mut PgConnection,
    message_id: &str,
    accounts: &[String],
    stamp: &Stamp,
    alone: bool,
) -> Result<(), sqlx::Error> {
    use super::wake_only::{DETACH_SQL, MERGE_SQL};
    if alone {
        // 쓰기 중단(E3-4): 바꿔 적을 inbox 줄이 없어 새로 넣은 줄은 있던 깨움에 맞추고 지운다.
        sqlx::query(MERGE_SQL)
            .bind(message_id)
            .bind(accounts)
            .bind(stamp.origin.as_str())
            .bind(stamp.work.as_deref())
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(ALONG_SQL)
        .bind(message_id)
        .bind(accounts)
        .bind(stamp.origin.as_str())
        .bind(stamp.work.as_deref())
        .execute(&mut *conn)
        .await?;
    sqlx::query(REASON_SQL)
        .bind(message_id)
        .bind(accounts)
        .bind(stamp.origin.as_str())
        .bind(stamp.work.as_deref())
        .execute(&mut *conn)
        .await?;
    if alone {
        // 옮긴 inbox 줄을 지운다 — 커밋되는 것은 깨움 행 하나.
        sqlx::query(DETACH_SQL)
            .bind(message_id)
            .bind(accounts)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// inbox 줄을 넣은(또는 사유를 바꿔 적은) 직후, 같은 트랜잭션에서 부른다. 실패는 부른 쪽으로 올린다(E3-5) — 거울이 없어져
/// 여기서 빠진 깨움을 뒤에 채울 길이 없다. 부른 쪽 트랜잭션이 통째로 되돌아가야 inbox 줄만 남는 일이 없다.
pub async fn along(
    conn: &mut PgConnection,
    message_id: &str,
    accounts: &[String],
    stamp: &Stamp,
) -> Result<(), sqlx::Error> {
    if accounts.is_empty() {
        return Ok(());
    }
    write_now(conn, message_id, accounts, stamp).await
}

/// [`along`] 의 몸(시험이 직접 부른다). 쓰기 중단([`super::wake_only::writes`])은 따른다.
pub async fn write_now(
    conn: &mut PgConnection,
    message_id: &str,
    accounts: &[String],
    stamp: &Stamp,
) -> Result<(), sqlx::Error> {
    write_mode(conn, message_id, accounts, stamp, true).await
}

/// [`write_now`] 의 몸 — `alone` 이면 옮긴 에이전트 inbox 줄을 지운다(E3-4, 시험이 직접 부른다). 한 묶음으로 돈다:
/// 트랜잭션 안이면 savepoint, 밖이면 자기 트랜잭션(`Connection::begin`). 실패하면 그 묶음째 되돌리고 **오류를 돌려준다**.
pub async fn write_mode(
    conn: &mut PgConnection,
    message_id: &str,
    accounts: &[String],
    stamp: &Stamp,
    alone: bool,
) -> Result<(), sqlx::Error> {
    use sqlx::Connection;
    let mut tx = conn.begin().await?;
    if let Err(e) = along_inner(&mut tx, message_id, accounts, stamp, alone).await {
        eprintln!("wake_write: failed ({})", kind_of(&e));
        return Err(e);
    }
    tx.commit().await
}

/// inbox 줄을 지운 직후, 같은 트랜잭션(또는 같은 연결)에서 부른다. 꺼져 있으면 아무것도 하지 않는다. 던지지 않는다.
pub async fn cancel_deleted(conn: &mut PgConnection, inbox_ids: &[i64]) {
    if !enabled() || inbox_ids.is_empty() {
        return;
    }
    cancel_now(conn, inbox_ids).await;
}

/// [`cancel_deleted`] 의 몸 — 스위치를 보지 않는다(시험이 직접 부른다). 트랜잭션 안이면 savepoint 로 감싸 실패가 번지지 않는다.
pub async fn cancel_now(conn: &mut PgConnection, inbox_ids: &[i64]) {
    let guarded = sqlx::query("savepoint wake_cancel")
        .execute(&mut *conn)
        .await
        .is_ok();
    let r = sqlx::query(CANCEL_SQL)
        .bind(inbox_ids)
        .execute(&mut *conn)
        .await;
    if let Err(e) = &r {
        eprintln!("wake_write: cancel failed ({})", kind_of(e));
    }
    if !guarded {
        return;
    }
    if r.is_err()
        && sqlx::query("rollback to savepoint wake_cancel")
            .execute(&mut *conn)
            .await
            .is_err()
    {
        return;
    }
    let _ = sqlx::query("release savepoint wake_cancel")
        .execute(&mut *conn)
        .await;
}

/// inbox 줄 없이 깨움 행 하나를 쓴다([`ALONE_SQL`]) — 돌려주는 값은 그 행의 `wire_id`(계정이 에이전트가 아니거나 글이 없으면 `None`).
/// 스위치를 보지 않고, savepoint 로 감싸지 않는다: 이 줄이 유일한 기록이라 실패는 부른 쪽이 알아야 한다.
/// 부르는 곳은 아직 없다 — inbox 쓰기를 멈추는 뒤 단계가 쓴다.
pub async fn write_alone(
    conn: &mut PgConnection,
    account: &str,
    message_id: &str,
    reason: &str,
    team_id: Option<&str>,
    via_edit: bool,
    stamp: &Stamp,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(ALONE_SQL)
        .bind(account)
        .bind(message_id)
        .bind(reason)
        .bind(team_id)
        .bind(via_edit)
        .bind(stamp.origin.as_str())
        .bind(stamp.work.as_deref())
        .fetch_optional(conn)
        .await
}

/// [`along`] 의 계정 하나짜리.
pub async fn along_one(
    conn: &mut PgConnection,
    message_id: &str,
    account: &str,
    stamp: &Stamp,
) -> Result<(), sqlx::Error> {
    write_now(conn, message_id, &[account.to_owned()], stamp).await
}

/// [`along_one`] 과 같되 막 넣은 줄을 있던 깨움에 **합치지 않는다** — 같은 글로 다시 알리는 줄(진전 없음 사다리의 구간마다 한 번)은
/// 이미 닫힌 앞 깨움에 합쳐지면([`super::wake_only::MERGE_SQL`]) 아무도 깨우지 못한다. 부르는 쪽이 안 읽은 같은 알림이 없음을 먼저
/// 본다. 쓰는 표·권한은 [`along_one`] 안이다.
pub async fn along_fresh(
    conn: &mut PgConnection,
    message_id: &str,
    account: &str,
    stamp: &Stamp,
) -> Result<(), sqlx::Error> {
    use sqlx::Connection;
    let accounts = [account.to_owned()];
    let mut tx = conn.begin().await?;
    sqlx::query(ALONG_SQL)
        .bind(message_id)
        .bind(&accounts[..])
        .bind(stamp.origin.as_str())
        .bind(stamp.work.as_deref())
        .execute(&mut *tx)
        .await?;
    sqlx::query(super::wake_only::DETACH_SQL)
        .bind(message_id)
        .bind(&accounts[..])
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// 자기 inbox 줄을 읽음으로 — 켜져 있으면 깨움도 같은 문장에서 닫는다. 돌려주는 수는 읽음으로 바뀐 inbox 줄 수.
/// 같이 닫는 문장이 실패하면 옛 문장으로 다시 한다(한 문장이라 실패하면 아무것도 안 바뀐 상태다).
pub async fn mark_read(pool: &PgPool, account: &str, ids: &[i64]) -> Result<u64, sqlx::Error> {
    if enabled() {
        match read_close(pool, account, ids).await {
            Ok(n) => return Ok(n),
            Err(e) => eprintln!("wake_write: read close failed ({})", kind_of(&e)),
        }
    }
    Ok(sqlx::query(READ_SQL)
        .bind(account)
        .bind(ids)
        .execute(pool)
        .await?
        .rows_affected())
}

/// [`READ_CLOSE_SQL`] 을 돈다 — 스위치를 보지 않는다(시험이 직접 부른다).
pub async fn read_close(pool: &PgPool, account: &str, ids: &[i64]) -> Result<u64, sqlx::Error> {
    let (read, _closed): (i64, i64) = sqlx::query_as(READ_CLOSE_SQL)
        .bind(account)
        .bind(ids)
        .fetch_one(pool)
        .await?;
    Ok(u64::try_from(read).unwrap_or(0))
}

/// 오류 종류만(행 내용·문장 없음).
pub(crate) fn kind_of(e: &sqlx::Error) -> &'static str {
    if e.as_database_error().is_some() {
        "db"
    } else {
        "io"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn along_keeps_agent_filter_and_key() {
        // 거울과 같은 걸러내기·같은 중복 방지 키 — 한 inbox 줄은 어느 쪽이 먼저 쓰든 한 번만 들어간다.
        for part in [
            "join account a on a.id = i.account_id and a.kind = 'agent'",
            "join message m on m.id = i.message_id",
            "coalesce(m.thread_root_id, m.id)",
            "not exists (select 1 from wake w where w.inbox_id = i.id)",
            "on conflict (inbox_id) do nothing",
        ] {
            assert!(ALONG_SQL.contains(part), "{part}");
        }
        assert!(ALONG_SQL.ends_with("on conflict (inbox_id) do nothing"));
        assert!(ALONG_SQL.contains("i.reason, i.id, i.created_at"));
    }

    #[test]
    fn four_columns_come_from_the_inbox_row() {
        // `wire_id` 는 inbox 줄의 id 그대로다 — 러너에게 나가던 번호가 바뀌지 않는다.
        assert!(
            ALONG_SQL
                .contains("wire_id, team_id, via_edit, stale_notified_at, origin, auth_work_id) ")
        );
        assert!(ALONG_SQL.contains(
            "i.created_at, i.id, i.team_id, i.via_edit, i.stale_notified_at, $3::text, $4::uuid "
        ));
    }

    #[test]
    fn alone_draws_from_the_inbox_sequence() {
        // 새 수열을 만들지 않는다 — inbox PK 수열 하나가 숫자 공간이다.
        assert!(ALONE_SQL.contains("nextval(pg_get_serial_sequence('inbox', 'id')::regclass)"));
        assert_eq!(ALONE_SQL.matches("nextval").count(), 1);
        assert!(!ALONE_SQL.contains("inbox_id"));
        assert!(!ALONE_SQL.contains("from inbox"));
        assert!(ALONE_SQL.contains("where a.id = $1::uuid and a.kind = 'agent'"));
        assert!(ALONE_SQL.contains("k.assignee_account_id = a.id and k.closed_at is null"));
        assert!(ALONE_SQL.ends_with("returning wire_id"));
        assert_eq!(WAKE_ALONE_SEQUENCES, &[("inbox_id_seq", "USAGE")]);
    }

    #[test]
    fn along_is_scoped_to_message_and_accounts() {
        assert!(ALONG_SQL.contains("i.message_id = $1::uuid and i.account_id = any($2::uuid[])"));
        assert!(REASON_SQL.contains("i.message_id = $1::uuid and i.account_id = any($2::uuid[])"));
        // 사유는 닫힌 깨움도 맞춘다(판정이 닫힌 뒤에도 읽는다) — 상태·닫힌 시각은 안 건드린다.
        assert!(!REASON_SQL.contains("state"));
        assert!(REASON_SQL.starts_with("update wake w set reason = i.reason, origin = $3::text, "));
        // 지워진 줄의 깨움은 열린 것만 닫는다.
        assert!(
            CANCEL_SQL
                .contains("inbox_id = any($1::bigint[]) and state in ('pending', 'delivered')")
        );
        // 작업은 그 스레드에서 그 계정이 맡은 열린 것만.
        assert!(ALONG_SQL.contains("k.assignee_account_id = i.account_id and k.closed_at is null"));
    }

    #[test]
    fn read_close_keeps_old_read_semantics() {
        assert!(READ_CLOSE_SQL.contains(
            "where account_id = $1::uuid and id = any($2::bigint[]) and read_at is null"
        ));
        assert!(READ_SQL.ends_with(
            "where account_id = $1::uuid and id = any($2::bigint[]) and read_at is null"
        ));
        assert!(READ_CLOSE_SQL.contains("w.state in ('pending', 'delivered')"));
        assert!(READ_CLOSE_SQL.contains("closed_at = r.read_at"));
    }

    #[test]
    fn privileges_only_write_wake() {
        assert!(
            WAKE_WRITE_PRIVILEGES
                .iter()
                .all(|(t, p)| *t == "wake" || *p == "SELECT")
        );
        assert!(WAKE_WRITE_PRIVILEGES.contains(&("work", "SELECT")));
    }
}
