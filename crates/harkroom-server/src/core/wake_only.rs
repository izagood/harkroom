//! 깨움 행 정본(E3) — 에이전트의 폴·읽음·임대를 **깨움 행(`wake`)에서만** 한다(E3-2). inbox 줄은 아직 같이 쓰이고 같이 읽음 처리된다.
//!
//! - 스위치 `HARKROOM_WAKE_ONLY`(`off`(기본) | `read` | `on`). `off` 면 이 모듈은 아무것도 바꾸지 않는다.
//!   `on`(E3-4)은 `read` 에 더해 **에이전트 inbox 쓰기를 멈춘다**([`writes`]) — 아래 「쓰기 중단」.
//! - 켜는 조건(`main.rs`): 깨움 행 같이 쓰기·턴 원천(`HARKROOM_WAKE_SOURCE=wake`)·나머지 읽는 곳이 모두 켜져 있고, 두 풀에
//!   [`WAKE_ONLY_READ_PRIVILEGES`]·쓰기 풀에 [`WAKE_ONLY_WRITE_PRIVILEGES`] 가 있을 때. 하나라도 빠지면 켜지 않는다 — 그때는 지금처럼 돈다.
//! - 폴([`poll_branch`]): 골든 `list_inbox_unread` 의 `from inbox i join message m` 한 곳만 열린 깨움 행을 inbox 줄 모양으로 펼친 것으로
//!   바꾼다. 나머지 문장(지금 볼 수 있는 채널만 거르기·지운 글 거르기·칸 순서)은 그대로다. 내주는 id 는 `wire_id`(inbox 줄이 있으면 그
//!   줄의 id 와 같다) — 러너·오퍼레이터 전선은 바뀌지 않는다. 사람 계정은 깨움 행이 없다 — 늘 inbox 로 읽는다([`for_kind`]).
//! - 읽음([`READ_SQL`]): 내 계정의 그 `wire_id` 깨움을 닫고, 같은 번호의 내 inbox 줄도 읽음으로 바꾼다(한 문장). 둘 다
//!   `account_id = 나` 로 묶인다.
//! - 임대([`UNLEASE_SQL`]·[`LEASE_SQL`]): 깨움 행의 `claimed_by`·`claimed_until`(201)에 건다. inbox 줄의 임대도 그대로 건다 —
//!   값을 `off` 로 내려도 잃는 것이 없게.
//! - 판정·거르개(E3-3, [`alone`]): 「안 읽은 inbox 줄」·「이 글로 불렸나」를 읽던 문장의 `from inbox X` 를 [`INBOX_SHAPE`] —
//!   사람 계정은 inbox 줄, 에이전트는 깨움 행(닫힌 `canceled` 는 뺌) — 로 바꾼다. 에이전트 줄은 inbox 표를 읽지 않는다.
//!   칸 이름은 inbox 와 같아 나머지 문장은 그대로 돈다. 임대·사슬 판정(EC)은 [`crate::core::wake_cause::mode`] 가 `on` 으로 읽는다.
//! - 쓰기 중단(E3-4, `on`): 에이전트 inbox 줄을 넣는 자리는 그대로 두고, 같은 트랜잭션의 같이 쓰기
//!   ([`crate::core::wake_write::along`])가 그 줄을 깨움 행으로 옮긴 **직후 inbox 줄을 지운다**([`DETACH_SQL`]). 커밋되는 것은 깨움 행
//!   하나다. `wire_id` 는 지운 inbox 줄의 id 라 같은 수열에서 나오고(새 수열·USAGE 권한 없음) 그 트랜잭션이 이미 내보낸 번호와 같다.
//!   - 바꿔 적기([`MERGE_SQL`]): 옛 문장이 「있던 `mention` 줄을 위임 줄로 바꿔 적고, 없으면 새로 넣기」였던 자리는 이제 바꿔 적을
//!     inbox 줄이 없어 새 줄을 넣는다 — 그 새 줄을 같은 (계정, 글)의 깨움 행(inbox 없는 것)에 사유만 맞추고 지운다. 깨움이 둘이 되지 않는다.
//!   - 갈음([`CANCEL_SUPERSEDED_SQL`])·수정 표시([`VIA_EDIT_SQL`])·오래 안 읽힘 표시([`STALE_MARK_RETURNING_SQL`])는 inbox 줄이 없으니
//!     깨움 행에 직접 한다.
//!   - 같이 쓰기가 실패하면 savepoint 가 통째로 되돌아가 inbox 줄이 남는다 — 그 줄은 `read` 처럼 거울이 깨움으로 채운다(잃지 않는다).
//!   - 되채움([`BACKFILL_SQL`]): 값을 `on` 에서 `read`·`off` 로 내리면 기동 때 inbox 없는 깨움 행을 `id = wire_id` 로 inbox 에 한 번
//!     되채운다(그 계정·그 글 그대로 — 새 계정 줄을 만들지 않는다).
//! - 재기([`compare_ids`]): `read` 7일 동안 폴마다 inbox 길이 냈을 id 와 견줘, 다르면 로그 한 줄을 남긴다(id 만, 본문 없음).
use std::sync::atomic::{AtomicBool, Ordering};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_WAKE_ONLY";

/// 스위치 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Off,
    Read,
    On,
}

/// 스위치 글자를 읽는다 — `read`·`on` 만 켬이다. 없거나 모르는 값이면 `off`. 앞뒤 공백·대소문자는 가리지 않는다.
pub fn parse_switch(raw: Option<&str>) -> Switch {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("read") => Switch::Read,
        Some("on") => Switch::On,
        _ => Switch::Off,
    }
}

/// 환경 변수 [`SWITCH_ENV`] 에서 읽는다.
pub fn switch_from_env() -> Switch {
    parse_switch(std::env::var(SWITCH_ENV).ok().as_deref())
}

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
    ("wake.inbox_id", "SELECT"),
];

/// 되채움([`BACKFILL_SQL`])이 쓰기 풀에서 쓰는 권한.
pub const BACKFILL_PRIVILEGES: &[(&str, &str)] = &[
    ("inbox", "INSERT"),
    ("inbox", "SELECT"),
    ("wake", "SELECT"),
    ("wake.inbox_id", "UPDATE"),
    ("account", "SELECT"),
];

static READ: AtomicBool = AtomicBool::new(false);
static WRITE_ALONE: AtomicBool = AtomicBool::new(false);

/// 쓰기 중단을 켠다(`on`, [`enable`] 뒤에 `main.rs` 가 권한을 본 뒤).
pub fn enable_writes() {
    WRITE_ALONE.store(true, Ordering::Relaxed);
}

/// 에이전트 inbox 쓰기를 멈췄나(`on`) — 켜져 있으면 [`reads`] 도 켜져 있다.
pub fn writes() -> bool {
    WRITE_ALONE.load(Ordering::Relaxed) && reads()
}

/// 글 `$1` 로 계정들 `$2` 에게 막 넣은 에이전트 inbox 줄 가운데, 같은 (계정, 글)에 inbox 없는 깨움 행이 있고 옛 문장이라면 그 줄을
/// 바꿔 적었을 사유 짝이면 — 깨움 행의 사유(위임이면 팀도)를 맞추고 그 inbox 줄을 지운다. 옛 바꿔 적기 문장처럼 읽은 줄도 맞춘다
/// (`delegate_inbox_convert`·위임 후속은 `read_at` 을 보지 않는다). 갈음으로 닫힌(`canceled`) 깨움은 고르지 않는다.
pub const MERGE_SQL: &str = "with m as (\
       update wake w set reason = i.reason, \
              team_id = case when i.reason = 'team_delegated' then i.team_id else w.team_id end \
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

/// 되채움 — inbox 없는 에이전트 깨움 행(갈음으로 닫힌 것 빼고)을 `id = wire_id` 로 inbox 에 넣고 고리를 잇는다. 열린 깨움은 안 읽은
/// 줄로, 닫힌 깨움은 닫힌 시각에 읽은 줄로. 같은 수열에서 나온 번호라 겹치지 않고, 겹쳐도 건너뛴다. 몇 번을 돌아도 같다.
pub const BACKFILL_SQL: &str = "with b as (\
       insert into inbox (id, account_id, message_id, reason, read_at, created_at, team_id, via_edit, stale_notified_at) \
       overriding system value \
       select w.wire_id, w.account_id, w.message_id, w.reason, \
              case when w.state in ('pending', 'delivered') then null else w.closed_at end, \
              w.created_at, w.team_id, w.via_edit, w.stale_notified_at \
         from wake w join account a on a.id = w.account_id and a.kind = 'agent' \
        where w.inbox_id is null and w.wire_id is not null and w.state <> 'canceled' \
       on conflict (id) do nothing \
       returning id) \
     update wake w set inbox_id = b.id from b where w.wire_id = b.id and w.inbox_id is null";

/// 되채움을 돈다 — 되채운 줄 수.
pub async fn backfill(write: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(BACKFILL_SQL)
        .execute(write)
        .await?
        .rows_affected())
}

/// 켠다(프로세스에 한 번, `main.rs` 가 앞 스위치·권한을 본 뒤).
pub fn enable() {
    READ.store(true, Ordering::Relaxed);
}

/// 읽는 쪽이 깨움 행만 보나.
pub fn reads() -> bool {
    READ.load(Ordering::Relaxed)
}

/// 이 계정 종류의 폴·읽음·임대를 깨움 행에서 하나 — 켜져 있고 에이전트일 때만.
pub fn for_kind(kind: &str) -> bool {
    pick(reads(), kind)
}

/// [`for_kind`] 의 몸 — 스위치 값을 받는다(시험이 직접 부른다).
pub fn pick(on: bool, kind: &str) -> bool {
    on && kind == "agent"
}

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

/// 켜져 있으면 [`alone`], 아니면 `otherwise`(지금 문장).
pub fn alone_or(sql: &str, from: &str, tail: &str, times: usize, otherwise: String) -> String {
    if reads() {
        alone(sql, from, tail, times)
    } else {
        otherwise
    }
}

/// 한 글로 부른 계정을 넣은 순서(번호 순)로 — inbox 줄과 깨움 행을 합친다(같은 번호는 한 번). 쓰는 트랜잭션 안에서 읽는다:
/// 깨움 행은 같이 쓰기가 같은 트랜잭션에서 넣는다. inbox 줄도 읽는 까닭 — 같이 쓰기가 실패해 깨움 행이 아직 없는 에이전트를
/// 빠뜨리지 않게(그 계정의 이벤트·수정 표시가 빠진다).
pub const NOTIFIED_ORDER_SQL: &str = "select x.account_id::text from (\
       select account_id, id from inbox where message_id = $1::uuid \
       union \
       select account_id, wire_id from wake where message_id = $1::uuid and state <> 'canceled' and wire_id is not null) x \
     order by x.id";

/// 옛 순서 문장.
pub const NOTIFIED_ORDER_INBOX_SQL: &str =
    "select account_id::text from inbox where message_id = $1::uuid order by id";

/// 켜져 있으면 [`NOTIFIED_ORDER_SQL`], 아니면 옛 문장.
pub fn notified_order_sql() -> &'static str {
    if reads() {
        NOTIFIED_ORDER_SQL
    } else {
        NOTIFIED_ORDER_INBOX_SQL
    }
}

/// 오래 안 읽힌 줄 표시 — 깨움 행에도 같은 시각을 찍는다(`$1` 은 inbox 문장이 표시한 번호들). 열린 깨움만.
pub const STALE_MARK_SQL: &str = "update wake set stale_notified_at = now() \
      where wire_id = any($1::bigint[]) and stale_notified_at is null and state in ('pending', 'delivered')";

/// 깨움 행 읽음 — [`READ_SQL`].
pub async fn mark_read(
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

/// 읽음 — 이 계정이 깨움 행에서 읽으면 [`mark_read`], 아니면 지금 길([`crate::core::wake_write::mark_read`]).
pub async fn mark_read_for(
    pool: &sqlx::PgPool,
    account: &str,
    kind: &str,
    ids: &[i64],
) -> Result<u64, sqlx::Error> {
    if for_kind(kind) {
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

/// 두 길이 낸 id 를 견준다 — 같으면 `None`, 다르면 (깨움 길에만, inbox 길에만) 있는 id. 둘 다 오름차순으로 돌려준다.
pub fn compare_ids(wake: &[i64], inbox: &[i64]) -> Option<(Vec<i64>, Vec<i64>)> {
    let mut only_wake: Vec<i64> = wake
        .iter()
        .filter(|i| !inbox.contains(i))
        .copied()
        .collect();
    let mut only_inbox: Vec<i64> = inbox
        .iter()
        .filter(|i| !wake.contains(i))
        .copied()
        .collect();
    if only_wake.is_empty() && only_inbox.is_empty() {
        return None;
    }
    only_wake.sort_unstable();
    only_inbox.sort_unstable();
    Some((only_wake, only_inbox))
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
    fn switch_is_off_unless_read_or_on() {
        assert_eq!(parse_switch(None), Switch::Off);
        assert_eq!(parse_switch(Some("")), Switch::Off);
        assert_eq!(parse_switch(Some("off")), Switch::Off);
        assert_eq!(parse_switch(Some("wake")), Switch::Off);
        assert_eq!(parse_switch(Some("1")), Switch::Off);
        assert_eq!(parse_switch(Some(" READ ")), Switch::Read);
        assert_eq!(parse_switch(Some("on")), Switch::On);
        // 프로세스 기본은 꺼짐이다(`enable` 을 부르는 곳은 `main.rs` 하나).
        assert!(!reads());
    }

    #[test]
    fn only_agents_read_from_wake_rows() {
        assert!(pick(true, "agent"));
        assert!(!pick(true, "human"));
        assert!(!pick(false, "agent"));
        assert!(!for_kind("agent"));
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
        assert_eq!(
            alone_or(sql, "from inbox i ", " i ", 1, sql.to_owned()),
            sql
        );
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
        assert_eq!(notified_order_sql(), NOTIFIED_ORDER_INBOX_SQL);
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
    fn compare_reports_only_differences() {
        assert_eq!(compare_ids(&[1, 2], &[2, 1]), None);
        assert_eq!(compare_ids(&[], &[]), None);
        assert_eq!(compare_ids(&[3, 1], &[1]), Some((vec![3], vec![])));
        assert_eq!(compare_ids(&[1], &[5, 1, 4]), Some((vec![], vec![4, 5])));
    }

    #[test]
    fn writes_need_reads_and_start_off() {
        // 쓰기 중단은 읽기(read)가 켜진 뒤에만 뜻이 있다 — 프로세스 기본은 둘 다 꺼짐.
        assert!(!writes());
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

    #[test]
    fn backfill_keeps_account_and_number() {
        assert!(BACKFILL_SQL.contains("overriding system value"));
        assert!(BACKFILL_SQL.contains("select w.wire_id, w.account_id, w.message_id, w.reason"));
        assert!(BACKFILL_SQL.contains("a.id = w.account_id and a.kind = 'agent'"));
        assert!(
            BACKFILL_SQL
                .contains("w.inbox_id is null and w.wire_id is not null and w.state <> 'canceled'")
        );
        assert!(BACKFILL_SQL.contains("on conflict (id) do nothing"));
    }
}
