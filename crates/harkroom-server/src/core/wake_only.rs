//! 깨움 행 정본(E3) — 에이전트의 폴·읽음·임대·판정을 **깨움 행(`wake`)에서만** 한다. 에이전트 inbox 줄은 커밋되지 않는다(E3-4).
//! E3-5 부터 스위치 없이 늘 이 길이다 — 기동 때 권한([`WAKE_ONLY_READ_PRIVILEGES`]·[`WAKE_ONLY_WRITE_PRIVILEGES`]·
//! [`WAKE_ONLY_ON_PRIVILEGES`])이 모자라면 서버가 뜨지 않는다(`main.rs`).
//!
//! - 폴([`poll_branch`]): 골든 `list_inbox_unread` 의 `from inbox i join message m` 한 곳만 열린 깨움 행을 inbox 줄 모양으로 펼친 것으로
//!   바꾼다. 나머지 문장(지금 볼 수 있는 채널만 거르기·지운 글 거르기·칸 순서)은 그대로다. 내주는 id 는 `wire_id` — 러너·오퍼레이터
//!   전선은 바뀌지 않는다. 사람 계정은 깨움 행이 없다 — 늘 inbox 로 읽는다.
//! - 읽음([`READ_SQL`])·임대([`UNLEASE_SQL`]·[`LEASE_SQL`]): 내 계정의 그 `wire_id` 깨움에만 건다.
//! - 판정·거르개([`alone`]): 「안 읽은 inbox 줄」·「이 글로 불렸나」를 읽던 문장의 `from inbox X` 를 [`INBOX_SHAPE`] —
//!   사람 계정은 inbox 줄, 에이전트는 깨움 행(닫힌 `canceled` 는 뺌) — 로 바꾼다. 임대·사슬 판정은 [`crate::core::wake_cause`].
//! - 쓰기(E3-4): 에이전트 inbox 줄을 넣는 자리는 그대로 두고, 같은 트랜잭션의 같이 쓰기([`crate::core::wake_write::along`])가
//!   그 줄을 깨움 행으로 옮긴 **직후 inbox 줄을 지운다**([`DETACH_SQL`]). `wire_id` 는 지운 inbox 줄의 id(같은 수열).
//!   - 바꿔 적기([`MERGE_SQL`]): 새로 넣은 줄을 같은 (계정, 글)의 깨움 행에 사유만 맞추고 지운다 — 깨움이 둘이 되지 않는다.
//!   - 갈음([`CANCEL_SUPERSEDED_SQL`])·수정 표시([`VIA_EDIT_SQL`])·오래 안 읽힘 표시([`STALE_MARK_RETURNING_SQL`])는 깨움 행에 직접 한다.
//!   - 같이 쓰기가 실패하면 부른 쪽 트랜잭션까지 오류가 올라간다(E3-5) — inbox 줄만 남는 일이 없다.

/// 폴·읽음·판정 문장이 도는 풀(읽기·쓰기 둘 다)이 읽는 칸.
pub const WAKE_ONLY_READ_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.created_at", "SELECT"),
    ("wake.closed_at", "SELECT"),
    ("wake.stale_notified_at", "SELECT"),
    ("wake.wire_id", "SELECT"),
    ("wake.account_id", "SELECT"),
    ("wake.message_id", "SELECT"),
    ("wake.reason", "SELECT"),
    ("wake.team_id", "SELECT"),
    ("wake.via_edit", "SELECT"),
    ("wake.state", "SELECT"),
    ("wake.claimed_by", "SELECT"),
    ("wake.claimed_until", "SELECT"),
];

/// 읽음·임대가 쓰는 칸(쓰기 풀).
pub const WAKE_ONLY_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("wake.state", "UPDATE"),
    ("wake.closed_at", "UPDATE"),
    ("wake.claimed_by", "UPDATE"),
    ("wake.claimed_until", "UPDATE"),
    ("wake.stale_notified_at", "UPDATE"),
    ("inbox.read_at", "UPDATE"),
    ("inbox.id", "SELECT"),
    ("inbox.account_id", "SELECT"),
    ("inbox.read_at", "SELECT"),
];

/// `on`(쓰기 중단)이 쓰기 풀에서 더 쓰는 권한 — 옮긴 inbox 줄 지우기·깨움 행의 inbox 고리 풀기·바꿔 적기·수정 표시.
pub const WAKE_ONLY_ON_PRIVILEGES: &[(&str, &str)] = &[
    ("inbox", "DELETE"),
    ("inbox", "SELECT"),
    ("wake.inbox_id", "UPDATE"),
    ("wake.reason", "UPDATE"),
    ("wake.team_id", "UPDATE"),
    ("wake.via_edit", "UPDATE"),
    ("wake.origin", "UPDATE"),
    ("wake.auth_work_id", "UPDATE"),
    ("wake.inbox_id", "SELECT"),
];

/// 글 `$1` 로 계정들 `$2` 에게 막 넣은 에이전트 inbox 줄 가운데, 같은 (계정, 글)에 inbox 없는 깨움 행이 있고 옛 문장이라면 그 줄을
/// 바꿔 적었을 사유 짝이면 — 깨움 행의 사유(위임이면 팀도)와 출처 `$3`·일 `$4` 를 맞추고 그 inbox 줄을 지운다. 옛 바꿔 적기 문장처럼 읽은 줄도 맞춘다
/// (`delegate_inbox_convert`·위임 후속은 `read_at` 을 보지 않는다). 갈음으로 닫힌(`canceled`) 깨움은 고르지 않는다.
pub const MERGE_SQL: &str = "with m as (\
       update wake w set reason = i.reason, \
              team_id = case when i.reason = 'team_delegated' then i.team_id else w.team_id end, \
              origin = $3::text, auth_work_id = $4::uuid \
         from inbox i \
         join account a on a.id = i.account_id and a.kind = 'agent' \
        where i.message_id = $1::uuid and i.account_id = any($2::uuid[]) \
          and not exists (select 1 from wake x where x.inbox_id = i.id) \
          and w.inbox_id is null and w.account_id = i.account_id and w.message_id = i.message_id \
          and w.state <> 'canceled' \
          and ((w.reason = 'mention' and i.reason in ('team_delegated', 'delegation_update')) \
               or (w.reason = 'delegation_update' and i.reason = 'delegation_update')) \
       returning i.id) \
     delete from inbox d using m where d.id = m.id";

/// 옮긴 에이전트 inbox 줄을 지우고 깨움 행의 inbox 고리를 푼다 — 글 `$1`·계정들 `$2` 로 묶인다. 깨움으로 옮겨진 줄만 지운다
/// (옮기지 못한 줄은 남아 거울이 채운다). 사람 계정 줄은 건드리지 않는다.
pub const DETACH_SQL: &str = "with d as (\
       delete from inbox i using account a \
        where a.id = i.account_id and a.kind = 'agent' \
          and i.message_id = $1::uuid and i.account_id = any($2::uuid[]) \
          and exists (select 1 from wake w where w.inbox_id = i.id) \
       returning i.id) \
     update wake w set inbox_id = null from d where w.inbox_id = d.id";

/// 위임 후속 갈음(`delegation_deadline`) — 옛 문장이 지우던 「읽지 않은 `delegation_update` 줄」을 깨움 행에서 닫는다. 같은 걸러내기:
/// 계정 `$1`·스레드 뿌리 `$2`·글쓴이 `$3`, 새 글 `$4` 는 뺀다. inbox 없는 열린 깨움만.
pub const CANCEL_SUPERSEDED_SQL: &str = "update wake w set state = 'canceled', closed_at = now() \
       from message m \
      where w.account_id = $1::uuid and w.reason = 'delegation_update' and w.state in ('pending', 'delivered') \
        and w.inbox_id is null \
        and m.id = w.message_id and m.thread_root_id = $2::uuid and m.author_id = $3::uuid and w.message_id <> $4::uuid";

/// 수정으로 새로 부른 계정 표시(`edit_via_edit`)를 깨움 행에도 — inbox 없는 행만(inbox 줄이 있으면 거울이 베낀다).
pub const VIA_EDIT_SQL: &str = "update wake set via_edit = true \
      where message_id = $1::uuid and account_id = any($2::uuid[]) and inbox_id is null";

/// 오래 안 읽힘 표시 — [`STALE_MARK_SQL`] 에 표시한 번호를 돌려준다(쓰기 중단이면 inbox 문장이 0줄이라 이 번호로 센다).
pub const STALE_MARK_RETURNING_SQL: &str = "update wake set stale_notified_at = now() \
      where wire_id = any($1::bigint[]) and stale_notified_at is null and state in ('pending', 'delivered') \
     returning wire_id";

/// 골든 `list_inbox_unread` 에서 바꾸는 낱말(정확히 한 번).
pub const POLL_FROM: &str = "from inbox i join message m on m.id = i.message_id";

/// 열린 깨움 행을 inbox 줄의 칸 이름으로 펼친 것 — 폴 문장이 `i.*` 로 읽는 칸(`id`·`account_id`·`message_id`·`reason`·`read_at`·
/// `team_id`·`via_edit`·`claimed_until`)을 모두 갖는다. `read_at` 은 늘 비어 있다(열린 깨움만 고른다).
pub const OPEN_WAKES: &str = "(select w.wire_id as id, w.account_id, w.message_id, w.reason, null::timestamptz as read_at, \
            w.team_id, w.via_edit, w.claimed_until \
       from wake w where w.state in ('pending', 'delivered') and w.wire_id is not null)";

/// 안 읽은 줄 갈래(골든 문장, 거르기를 더한 것 포함)를 깨움 행에서 읽게 바꾼다. 낱말이 정확히 한 번 나오지 않으면 멈춘다 —
/// 문장이 바뀌었는데 반만 옮겨진 것을 돌리지 않으려는 것이다.
pub fn poll_branch(branch: &str) -> String {
    let n = branch.matches(POLL_FROM).count();
    assert!(n == 1, "wake_only: `{POLL_FROM}` appears {n} times");
    branch.replacen(
        POLL_FROM,
        &format!("from {OPEN_WAKES} i join message m on m.id = i.message_id"),
        1,
    )
}

/// 읽음 — 계정 `$1` 의 깨움 `wire_id = $2` 를 닫고, 같은 번호의 내 inbox 줄도 읽음으로 바꾼다. 돌려주는 수는 닫히거나 읽음으로
/// 바뀐 번호의 수(같은 번호는 한 번)다 — 옛 문장의 「읽음으로 바뀐 줄 수」와 같은 값이다(두 표에 같은 줄이 있을 때).
pub const READ_SQL: &str = "with c as (\
       update wake set state = 'done', closed_at = now() \
        where account_id = $1::uuid and wire_id = any($2::bigint[]) and state in ('pending', 'delivered') \
       returning wire_id), \
     r as (\
       update inbox set read_at = now() \
        where account_id = $1::uuid and id = any($2::bigint[]) and read_at is null \
       returning id) \
     select count(*)::int8 from (select wire_id from c union select id from r) x";

/// 다 쓴 깨움 닫기 — 막 닫은 깨움(계정 `$1`·번호 `$2`)과 **같은 글**의 열린 깨움 가운데, 그 글의 가장 새 임대보다 먼저 선 것을 같이 닫는다.
///
/// 임대 하나는 자기보다 먼저 선 깨움을 모두 쓴 것으로 친다([`super::turn_lease`] 의 `REWAKE_SQL`). 그래서 남은 깨움은 그 턴이 이미
/// 다룬 부름이고, 열어 두면 러너가 허가를 또 청하다 `lease_used` 로 거절돼 「허가를 다시 받지 못했다」는 헛경보가 선다.
/// - 임대보다 **뒤에** 선 깨움(처리하는 중에 새로 온 부름)은 남긴다. 경계는 `REWAKE_SQL` 과 정확히 맞물린다 — 거기서 새 부름으로
///   치는 깨움(`>= 임대 + 1ms`)은 하나도 닫지 않는다.
/// - 임대가 없던 부름은 비교할 것이 없어(null) 아무것도 닫지 않는다.
pub const CLOSE_SPENT_SQL: &str = "update wake w set state = 'done', closed_at = now() \
      where w.account_id = $1::uuid and w.state in ('pending', 'delivered') \
        and w.message_id in (select r.message_id from wake r \
                              where r.account_id = $1::uuid and r.wire_id = any($2::bigint[]) and r.state = 'done') \
        and w.created_at < (select max(l.created_at) from secret_turn_lease l \
                             where l.agent_id = w.account_id and l.cause_message_id = w.message_id) + interval '1 millisecond'";

/// 임대 첫 문장 — 이 러너가 쥐었다가 이제 안 쥔(열린) 깨움을 푼다.
pub const UNLEASE_SQL: &str = "update wake set claimed_by = null, claimed_until = null \
     where account_id = $1::uuid and claimed_by = $2 and state in ('pending', 'delivered') and not (wire_id = any($3::bigint[]))";
/// 둘째 문장 — 쥔 깨움에 임대를 건다.
pub const LEASE_SQL: &str = "update wake set claimed_by = $2, claimed_until = now() + make_interval(secs => $4::int / 1000.0) \
     where account_id = $1::uuid and wire_id = any($3::bigint[]) and state in ('pending', 'delivered')";

/// inbox 표 모양으로 펼친 「부름 줄」 — 사람 계정은 inbox 줄 그대로, 에이전트는 깨움 행(`id` = `wire_id`, 열린 깨움이면 `read_at`
/// 이 비고 닫힌(`done`) 깨움이면 닫힌 시각). 갈음으로 닫힌(`canceled`) 깨움은 뺀다 — 그 inbox 줄은 지워졌다.
/// 두 갈래의 번호는 같은 수열에서 나와 겹치지 않는다.
pub const INBOX_SHAPE: &str = "(select i.id, i.account_id, i.message_id, i.reason, i.read_at, i.created_at, i.team_id, i.via_edit, \
            i.claimed_by, i.claimed_until, i.stale_notified_at \
       from inbox i where not exists (select 1 from account ik where ik.id = i.account_id and ik.kind = 'agent') \
     union all \
     select w.wire_id, w.account_id, w.message_id, w.reason, \
            case when w.state in ('pending', 'delivered') then null else w.closed_at end, w.created_at, w.team_id, w.via_edit, \
            w.claimed_by, w.claimed_until, w.stale_notified_at \
       from wake w where w.state <> 'canceled' and w.wire_id is not null)";

/// `sql` 의 `from` 낱말(예: `from inbox i `·`join inbox i on`)을 [`INBOX_SHAPE`] 를 읽게 바꾼다 — 첫 낱말(`from`·`join`)은 그대로 두고,
/// `tail` 은 표 이름 뒤에 올 글자(별칭 포함)다.
/// 정확히 `times` 번 나와야 한다 — 문장이 바뀌었는데 반만 옮겨진 것을 돌리지 않으려는 것이다.
pub fn alone(sql: &str, from: &str, tail: &str, times: usize) -> String {
    let n = sql.matches(from).count();
    assert!(
        n == times,
        "wake_only: `{from}` appears {n} times, expected {times}"
    );
    let kw = from.split_whitespace().next().unwrap_or("from");
    sql.replace(from, &format!("{kw} {INBOX_SHAPE}{tail}"))
}

/// [`INBOX_SHAPE`] 에서 **안 읽힌 줄만** 남긴 것 — 사람은 안 읽은 inbox 줄, 에이전트는 열린(`pending`·`delivered`) 깨움 행. `read_at` 은 늘
/// 비어 있다. 부르는 문장이 어차피 `read_at is null` 만 볼 때 쓴다: 저쪽의 `read_at` 은 상태에서 계산한 값이라 그 조건으로는 색인
/// (`wake_account_state_idx`)을 못 짚고, 그 계정의 닫힌 깨움을 전부 읽은 뒤 버린다.
///
/// 저쪽과 갈리는 줄은 하나다 — 닫힌 때 없이 `done` 인 깨움(닫는 문장은 모두 `closed_at` 을 같이 적으므로 생기지 않는다). 폴([`OPEN_WAKES`])은
/// 그것을 내주지 않으니 여기서도 읽힌 것으로 본다.
pub const UNREAD_SHAPE: &str = "(select i.id, i.account_id, i.message_id, i.reason, i.read_at, i.created_at, i.team_id, i.via_edit, \
            i.claimed_by, i.claimed_until, i.stale_notified_at \
       from inbox i where i.read_at is null \
        and not exists (select 1 from account ik where ik.id = i.account_id and ik.kind = 'agent') \
     union all \
     select w.wire_id, w.account_id, w.message_id, w.reason, null::timestamptz, w.created_at, w.team_id, w.via_edit, \
            w.claimed_by, w.claimed_until, w.stale_notified_at \
       from wake w where w.state in ('pending', 'delivered') and w.wire_id is not null)";

/// [`alone`] 의 안 읽힌 줄 판 — [`UNREAD_SHAPE`] 를 읽게 바꾼다. 바꾼 자리(`times`)마다 문장에 `<별칭>.read_at is null` 이 있어야 한다:
/// 그 조건이 없는 문장은 읽힌 줄도 보는 것이라 이걸로 바꾸면 뜻이 달라진다.
pub fn alone_unread(sql: &str, from: &str, tail: &str, times: usize) -> String {
    let n = sql.matches(from).count();
    assert!(
        n == times,
        "wake_only: `{from}` appears {n} times, expected {times}"
    );
    let alias = tail.split_whitespace().next().unwrap_or_default();
    assert!(
        sql.matches(&format!("{alias}.read_at is null")).count() >= times,
        "wake_only: `{alias}.read_at is null` is missing"
    );
    let kw = from.split_whitespace().next().unwrap_or("from");
    sql.replace(from, &format!("{kw} {UNREAD_SHAPE}{tail}"))
}

/// 한 글로 부른 계정을 넣은 순서(번호 순)로 — inbox 줄과 깨움 행을 합친다(같은 번호는 한 번). 쓰는 트랜잭션 안에서 읽는다:
/// 깨움 행은 같이 쓰기가 같은 트랜잭션에서 넣는다. inbox 줄도 읽는 까닭 — 같이 쓰기가 실패해 깨움 행이 아직 없는 에이전트를
/// 빠뜨리지 않게(그 계정의 이벤트·수정 표시가 빠진다).
pub const NOTIFIED_ORDER_SQL: &str = "select x.account_id::text from (\
       select account_id, id from inbox where message_id = $1::uuid \
       union \
       select account_id, wire_id from wake where message_id = $1::uuid and state <> 'canceled' and wire_id is not null) x \
     order by x.id";

/// 오래 안 읽힌 줄 표시 — 깨움 행에도 같은 시각을 찍는다(`$1` 은 inbox 문장이 표시한 번호들). 열린 깨움만.
pub const STALE_MARK_SQL: &str = "update wake set stale_notified_at = now() \
      where wire_id = any($1::bigint[]) and stale_notified_at is null and state in ('pending', 'delivered')";

/// 깨움 행 읽음 — [`READ_SQL`] 만. 옛 러너 접기(`inbox.poll`)가 쓴다: 처리하지 않고 닫는 줄이라 같은 글의 다른 깨움은 건드리지 않는다
/// (그 깨움은 지금 도는 턴의 것일 수 있다 — 닫으면 턴이 죽었을 때 부름을 잃는다).
pub async fn mark_read_only(
    pool: &sqlx::PgPool,
    account: &str,
    ids: &[i64],
) -> Result<u64, sqlx::Error> {
    let n: i64 = sqlx::query_scalar(READ_SQL)
        .bind(account)
        .bind(ids)
        .fetch_one(pool)
        .await?;
    Ok(u64::try_from(n).unwrap_or(0))
}

/// 처리한 깨움 읽음 — [`READ_SQL`] 뒤에 같은 글의 다 쓴 깨움도 닫는다([`CLOSE_SPENT_SQL`]).
pub async fn mark_read(
    pool: &sqlx::PgPool,
    account: &str,
    ids: &[i64],
) -> Result<u64, sqlx::Error> {
    let n = mark_read_only(pool, account, ids).await?;
    // 읽음은 이미 됐다 — 못 닫으면(임대 표를 읽을 권한이 없는 곳 포함) 앞 동작 그대로이고 답은 바뀌지 않는다.
    // 읽음 수에 넣지 않는다: 부른 쪽이 준 번호 가운데 닫힌 수라는 뜻이 그대로다.
    if let Err(e) = sqlx::query(CLOSE_SPENT_SQL)
        .bind(account)
        .bind(ids)
        .execute(pool)
        .await
    {
        eprintln!(
            "wake: spent wakes not closed ({})",
            crate::db_trace::kind(&e)
        );
    }
    Ok(n)
}

/// 읽음 — 이 계정이 깨움 행에서 읽으면 [`mark_read`], 아니면 지금 길([`crate::core::wake_write::mark_read`]).
pub async fn mark_read_for(
    pool: &sqlx::PgPool,
    account: &str,
    kind: &str,
    ids: &[i64],
) -> Result<u64, sqlx::Error> {
    if kind == "agent" {
        mark_read(pool, account, ids).await
    } else {
        crate::core::wake_write::mark_read(pool, account, ids).await
    }
}

/// 깨움 행 임대 — 푸는 문장, (쥔 것이 있으면) 거는 문장.
pub async fn lease(
    write: &sqlx::PgPool,
    account: &str,
    runner: &str,
    holding: &[i64],
    lease_ms: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(UNLEASE_SQL)
        .bind(account)
        .bind(runner)
        .bind(holding)
        .execute(write)
        .await?;
    if holding.is_empty() {
        return Ok(());
    }
    sqlx::query(LEASE_SQL)
        .bind(account)
        .bind(runner)
        .bind(holding)
        .bind(lease_ms)
        .execute(write)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn golden_unread() -> String {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../golden/sql_fragments.json")).unwrap();
        v["list_inbox_unread"].as_str().unwrap().to_owned()
    }

    #[test]
    fn poll_reads_open_wakes_and_keeps_the_rest_of_the_statement() {
        let g = golden_unread();
        let out = poll_branch(&g);
        // inbox 표를 읽는 자리가 남지 않는다.
        assert!(!out.contains("from inbox"));
        assert!(out.contains("from wake w where w.state in ('pending', 'delivered') and w.wire_id is not null) i join message m on m.id = i.message_id"));
        // 내주는 id 는 wire_id 다.
        assert!(out.contains("w.wire_id as id"));
        // 지금 볼 수 있는 채널만 거르기(#1018 F1)·지운 글 거르기·내 계정 조건은 그대로 남는다.
        for keep in [
            "where i.account_id = $1::uuid and m.deleted_at is null",
            "(c.kind = 'standard' and c.visibility = 'public')",
            "cm_vis.channel_id = c.id and cm_vis.account_id = $1::uuid",
            "i.team_id as \"teamId\"",
            "i.via_edit as \"viaEdit\"",
            "order by i.id",
        ] {
            assert!(out.contains(keep), "{keep}");
        }
        // 바꾼 것 말고는 같다.
        assert_eq!(
            out.replacen(&format!("from {OPEN_WAKES} i join"), "from inbox i join", 1),
            g
        );
    }

    #[test]
    #[should_panic(expected = "appears 0 times")]
    fn poll_stops_when_the_from_is_gone() {
        poll_branch("select 1 from inbox i where true");
    }

    /// 안 읽힌 줄 판은 칸·순서가 [`INBOX_SHAPE`] 와 같고, 깨움은 폴이 내줄 것과 같은 조건으로 고른다.
    #[test]
    fn the_unread_shape_only_narrows_the_inbox_shape() {
        assert_eq!(
            UNREAD_SHAPE
                .replacen("i.read_at is null and not exists", "not exists", 1)
                .replacen(
                    "null::timestamptz, w.created_at",
                    "case when w.state in ('pending', 'delivered') then null else w.closed_at end, w.created_at",
                    1
                )
                .replacen("w.state in ('pending', 'delivered') and w.wire_id", "w.state <> 'canceled' and w.wire_id", 1),
            INBOX_SHAPE
        );
        let open =
            "from wake w where w.state in ('pending', 'delivered') and w.wire_id is not null)";
        assert!(OPEN_WAKES.ends_with(open) && UNREAD_SHAPE.ends_with(open));
        let out = alone_unread(
            "select 1 from inbox q where q.read_at is null",
            "from inbox q ",
            " q ",
            1,
        );
        assert_eq!(
            out,
            format!("select 1 from {UNREAD_SHAPE} q where q.read_at is null")
        );
    }

    #[test]
    #[should_panic(expected = "`q.read_at is null` is missing")]
    fn the_unread_shape_refuses_a_statement_that_reads_read_rows() {
        alone_unread(
            "select 1 from inbox q where true",
            "from inbox q ",
            " q ",
            1,
        );
    }

    #[test]
    fn open_wakes_carry_every_column_the_poll_reads() {
        for c in [
            "as id",
            "w.account_id",
            "w.message_id",
            "w.reason",
            "as read_at",
            "w.team_id",
            "w.via_edit",
            "w.claimed_until",
        ] {
            assert!(OPEN_WAKES.contains(c), "{c}");
        }
        // 닫힌 깨움·번호 없는 깨움은 내주지 않는다.
        assert!(
            OPEN_WAKES.contains("w.state in ('pending', 'delivered') and w.wire_id is not null")
        );
    }

    #[test]
    fn read_and_lease_are_bound_to_my_account() {
        assert_eq!(READ_SQL.matches("account_id = $1::uuid").count(), 2);
        assert!(
            READ_SQL.contains("wire_id = any($2::bigint[]) and state in ('pending', 'delivered')")
        );
        assert!(READ_SQL.contains("id = any($2::bigint[]) and read_at is null"));
        for s in [UNLEASE_SQL, LEASE_SQL] {
            assert!(s.contains("where account_id = $1::uuid and "));
            assert!(s.contains("state in ('pending', 'delivered')"));
            assert!(s.starts_with("update wake set claimed_by = "));
        }
        // 푸는 문장은 이 러너가 쥔 것만.
        assert!(UNLEASE_SQL.contains("claimed_by = $2 and"));
        // 쓰는 칸은 쓰기 권한 목록에 있다.
        for c in ["state", "closed_at", "claimed_by", "claimed_until"] {
            assert!(
                WAKE_ONLY_WRITE_PRIVILEGES
                    .iter()
                    .any(|(t, p)| *t == format!("wake.{c}") && *p == "UPDATE")
            );
        }
    }

    #[test]
    fn inbox_shape_reads_agents_from_wake_rows_only() {
        // 에이전트 줄은 inbox 표에서 읽지 않는다.
        assert!(INBOX_SHAPE.contains(
            "from inbox i where not exists (select 1 from account ik where ik.id = i.account_id and ik.kind = 'agent')"
        ));
        assert!(
            INBOX_SHAPE
                .contains("from wake w where w.state <> 'canceled' and w.wire_id is not null")
        );
        // 두 갈래의 칸 수가 같다.
        let (a, b) = INBOX_SHAPE.split_once("union all").unwrap();
        let cols = |p: &str| {
            p.replace("('pending', 'delivered')", "()")
                .split(" from ")
                .next()
                .unwrap()
                .matches(',')
                .count()
        };
        assert_eq!(cols(a), cols(b));
        let sql = "select 1 from inbox i where i.read_at is null";
        let out = alone(sql, "from inbox i ", " i ", 1);
        assert!(out.starts_with(&format!(
            "select 1 from {INBOX_SHAPE} i where i.read_at is null"
        )));
        let joined = alone(
            "select 1 from t join inbox i on i.x = t.x",
            "join inbox i on",
            " i on",
            1,
        );
        assert_eq!(
            joined,
            format!("select 1 from t join {INBOX_SHAPE} i on i.x = t.x")
        );
    }

    #[test]
    #[should_panic(expected = "expected 2")]
    fn alone_stops_when_the_count_is_off() {
        alone(
            "select 1 from inbox i where true",
            "from inbox i ",
            " i ",
            2,
        );
    }

    #[test]
    fn notified_order_keeps_inbox_rows_and_adds_wake_rows() {
        assert!(
            NOTIFIED_ORDER_SQL
                .contains("select account_id, id from inbox where message_id = $1::uuid")
        );
        assert!(NOTIFIED_ORDER_SQL.contains(" union select account_id, wire_id from wake "));
        assert!(NOTIFIED_ORDER_SQL.ends_with("order by x.id"));
        assert!(
            STALE_MARK_SQL.contains("wire_id = any($1::bigint[]) and stale_notified_at is null")
        );
    }

    /// 바꾼 문장에서 [`INBOX_SHAPE`] 를 빼면 inbox 표를 읽는 자리가 남지 않는다 — 에이전트 줄은 깨움 행에서만 읽는다.
    fn no_inbox_left(sql: &str) -> bool {
        let rest = sql.replace(INBOX_SHAPE, "(shape)");
        !rest.contains("from inbox") && !rest.contains("join inbox")
    }

    #[test]
    fn e3_3_statements_read_no_agent_inbox_rows() {
        use crate::core::{ask, delegation_recall, turn_end_judge, work_claim};
        let moved = [
            alone(crate::health::OLDEST_UNREAD, "from inbox i ", " i ", 1),
            alone(
                crate::loops::stale::CANDIDATES_SQL,
                "from inbox i ",
                " i ",
                1,
            ),
            alone(
                turn_end_judge::CLOSE_CHECK_SQL,
                "join inbox i on",
                " i on",
                1,
            ),
            alone(
                delegation_recall::NOTICE_EXISTS_SQL,
                "from inbox where ",
                " ni where ",
                1,
            ),
            alone(work_claim::PULL_CANDIDATE_SQL, "from inbox ib ", " ib ", 1),
            alone(work_claim::PULL_CLAIM_SQL, "from inbox ib ", " ib ", 1),
            alone(
                ask::WOKEN_SQL,
                crate::core::wake_source::BARE_FROM,
                " ei where ",
                1,
            ),
        ];
        for sql in &moved {
            assert!(sql.contains(INBOX_SHAPE), "{sql}");
            assert!(no_inbox_left(sql), "{sql}");
        }
        // 「안 읽음」 조건은 펼친 칸(`read_at`)에 그대로 걸린다.
        assert!(moved[0].contains("where i.read_at is null and a.kind = 'agent'"));
        assert!(
            moved[2].contains("and i.account_id = w.assignee_account_id and i.read_at is null")
        );
    }

    #[test]
    fn detach_deletes_only_moved_agent_rows_of_this_call() {
        assert!(DETACH_SQL.contains("a.id = i.account_id and a.kind = 'agent'"));
        assert!(DETACH_SQL.contains("i.message_id = $1::uuid and i.account_id = any($2::uuid[])"));
        // 깨움으로 옮겨진 줄만 — 옮기지 못한 줄은 남아 거울이 채운다.
        assert!(DETACH_SQL.contains("exists (select 1 from wake w where w.inbox_id = i.id)"));
        assert!(
            DETACH_SQL
                .ends_with("update wake w set inbox_id = null from d where w.inbox_id = d.id")
        );
        assert_eq!(DETACH_SQL.matches("delete from inbox").count(), 1);
    }

    #[test]
    fn merge_mirrors_the_old_convert_pairs() {
        assert!(MERGE_SQL.contains("a.id = i.account_id and a.kind = 'agent'"));
        assert!(MERGE_SQL.contains("i.message_id = $1::uuid and i.account_id = any($2::uuid[])"));
        // 같은 계정·같은 글의 inbox 없는 깨움만, 갈음으로 닫힌 것은 빼고.
        assert!(MERGE_SQL.contains(
            "w.inbox_id is null and w.account_id = i.account_id and w.message_id = i.message_id"
        ));
        assert!(MERGE_SQL.contains("w.state <> 'canceled'"));
        // `delegate_inbox_convert`(mention → team_delegated)·위임 후속(mention·delegation_update → delegation_update).
        assert!(MERGE_SQL.contains(
            "(w.reason = 'mention' and i.reason in ('team_delegated', 'delegation_update'))"
        ));
        assert!(
            MERGE_SQL
                .contains("(w.reason = 'delegation_update' and i.reason = 'delegation_update')")
        );
        assert!(MERGE_SQL.ends_with("delete from inbox d using m where d.id = m.id"));
    }

    #[test]
    fn cancel_superseded_matches_the_old_delete() {
        // 옛 문장: `x.account_id = $1 and x.reason = 'delegation_update' and x.read_at is null and m.thread_root_id = $2
        // and m.author_id = $3 and x.message_id <> $4`.
        assert!(CANCEL_SUPERSEDED_SQL.contains(
            "w.account_id = $1::uuid and w.reason = 'delegation_update' and w.state in ('pending', 'delivered')"
        ));
        assert!(CANCEL_SUPERSEDED_SQL.contains(
            "m.thread_root_id = $2::uuid and m.author_id = $3::uuid and w.message_id <> $4::uuid"
        ));
        assert!(CANCEL_SUPERSEDED_SQL.contains("w.inbox_id is null"));
        assert!(VIA_EDIT_SQL.contains(
            "message_id = $1::uuid and account_id = any($2::uuid[]) and inbox_id is null"
        ));
        assert!(STALE_MARK_RETURNING_SQL.starts_with(STALE_MARK_SQL));
    }
}
