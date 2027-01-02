//! 7일 도구 허가와 7일 머지 허가를 **시킨 사람**에 묶는 열쇠 — 스위치 `HARKROOM_GRANT_PRINCIPAL`([`super::switches::GRANT_PRINCIPAL`], 기본 꺼짐).
//!
//! 칸은 마이그레이션 278 이 더했고(`account_grant.principal_id`·`repo`·`repo_path`) 293 이 기본 키에 넣었다. 꺼져 있으면 시킨 사람을
//! 읽지도 쓰지도 않는다 — 같은 규칙이 두 줄이어도(켰다가 끈 뒤) 어느 줄로든 통한다. 위치가 적힌 줄은 꺼져 있어도 맞지 않는다([`anywhere`]).
//!
//! 켜면:
//! - 허가 요청(도구·머지)을 낼 때 그 턴을 시킨 사람을 요청 줄에 적고([`stamp_request_sql`]), 승인하면 허가 줄로 옮긴다.
//! - 턴에 싣는 규칙과 「이미 허가됨」 판정은 그 턴을 시킨 사람의 줄만 본다([`MATCH`]). 시킨 사람을 모르는 턴에는 맞는 줄이 없고,
//!   시킨 사람이 적히지 않은 줄(표지 값)은 아무 턴에도 맞지 않는다.
//! - 이미 기다리는 요청도 같은 사람의 것만 같은 요청으로 본다([`pending_of_principal`]) — 다른 사람의 카드를 가리키지 않는다.
//!   카드에는 누가 시킨 일의 허가인지 싣는다([`ASKER_KEY`]).
//! - 위치가 적힌 줄은 여기의 읽기에 맞지 않는다 — 명령을 실행하기 직전에 [`super::grant_place::find`] 가 찾는다.
//!
//! 머지 허가도 같은 열쇠를 쓴다. 다른 것은 시킨 사람을 읽는 판정의 스위치뿐이다 — 도구는 [`super::tool_work_judge`], 머지는
//! [`super::merge_work_judge`] 가 켜져 있으면 일에서 읽는다([`Kind`]). 읽는 자리: 위임장의 상시 줄(`mandate_line_match`), PR 상태·검토
//! 기록(`pr_status_checks::has_grant`), 머지 보고, PR 감시, 「이미 허가됨」. 위치 칸은 머지 줄에 없다.
//! API·사람 권한 줄에는 적을 수 없다(293 의 check 가 막는다).
//!
//! 켜졌는데 [`check`] 가 아직 통과하지 않았으면([`Gate::Waiting`]) 7일 도구·머지 허가를 새로 쓰지 않고, 이미 준 것도 통하지 않는다. 이 칸들을
//! 읽거나 쓰는 문장도 부르지 않는다. 1회와 이번 실행은 그대로다. 확인은 될 때까지 되풀이한다([`watch`]).
use super::readiness::Gate;
use super::tool_work_judge::{PRESSER_PRIVILEGES, presser};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// 「적히지 않음」 표지 — 기본 키에 null 을 둘 수 없어서 쓰는 고정 값.
pub const UNSET: &str = "00000000-0000-0000-0000-000000000000";

static READY: AtomicBool = AtomicBool::new(false);

/// 이 에이전트의 7일 허가(도구·머지)를 시킨 사람으로 가르는가. 부르는 쪽은 셋을 모두 다룬다.
pub fn gate(agent: &str) -> Gate {
    let on = super::switches::read_for(&super::switches::GRANT_PRINCIPAL, Some(agent)) == "on";
    Gate::of(on, READY.load(Ordering::Relaxed))
}

/// 켰을 때 읽기 풀이 드는 칸.
const READ_PRIVILEGES: &[(&str, &str)] = &[
    ("account_grant.principal_id", "SELECT"),
    ("account_grant.repo", "SELECT"),
    ("account_grant.repo_path", "SELECT"),
    ("permission_request.principal_account_id", "SELECT"),
    ("secret_turn_lease.principal_account_id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.operator_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
];

/// 켰을 때 쓰기 풀이 드는 칸.
pub const GRANT_KEY_PRIVILEGES: &[(&str, &str)] = &[
    ("account_grant.principal_id", "SELECT"),
    ("account_grant.repo", "SELECT"),
    ("account_grant.repo_path", "SELECT"),
    ("account_grant.principal_id", "INSERT"),
    ("permission_request.principal_account_id", "SELECT"),
    ("permission_request.principal_account_id", "UPDATE"),
    ("secret_turn_lease.principal_account_id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.operator_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
];

/// 기본 키의 칸들(이름순).
const PKEY_SQL: &str = "select coalesce(array_agg(a.attname::text order by a.attname::text), '{}') \
     from pg_constraint c join pg_attribute a on a.attrelid = c.conrelid and a.attnum = any(c.conkey) \
     where c.conname = 'account_grant_pkey' and c.conrelid = 'account_grant'::regclass";

/// 기본 키가 이 열쇠를 담고 있는가(순수).
pub fn pkey_holds_key(cols: &[String]) -> bool {
    ["principal_id", "repo", "repo_path"]
        .iter()
        .all(|k| cols.iter().any(|c| c == k))
}

pub(super) async fn wide_pkey(pool: &PgPool) -> sqlx::Result<bool> {
    let cols: Vec<String> = sqlx::query_scalar(PKEY_SQL).fetch_one(pool).await?;
    Ok(pkey_holds_key(&cols))
}

/// 한 번 확인한다 — 모자란 것들. 비었으면 켤 수 있다.
pub async fn check(read: &PgPool, write: &PgPool) -> sqlx::Result<Vec<String>> {
    let mut missing = Vec::new();
    for (who, pool, privs) in [
        ("read", read, READ_PRIVILEGES),
        ("write", write, GRANT_KEY_PRIVILEGES),
    ] {
        let m = crate::write::missing_in(pool, privs, &[]).await?;
        missing.extend(m.into_iter().map(|x| format!("{who}: {x}")));
    }
    if !wide_pkey(write).await? {
        missing.push("account_grant_pkey (principal_id, repo, repo_path)".into());
    }
    READY.store(missing.is_empty(), Ordering::Relaxed);
    Ok(missing)
}

/// [`check`] 를 될 때까지 되풀이한다.
pub async fn watch(read: PgPool, write: PgPool, every: std::time::Duration) {
    super::readiness::watch("grant key", every, move || {
        let (read, write) = (read.clone(), write.clone());
        async move { check(&read, &write).await }
    })
    .await;
}

/// 켰을 때 읽는 문장에 붙는 조건. `$N` 자리는 [`matching`] 이 채운다.
const MATCH: &str = "principal_id = $N::uuid and principal_id <> '00000000-0000-0000-0000-000000000000' \
     and repo = '' and repo_path = ''";

/// 꺼져 있을 때 읽는 문장에 붙는 조건 — 위치에 묶인 허가가 다른 곳에서 통하지 않게 한다.
const NO_PLACE: &str = "repo = '' and repo_path = ''";

fn narrowed(sql: &str, cond: &str) -> String {
    let head = "where account_id = $1::uuid";
    let out = sql.replacen(head, &format!("{head} and {cond}"), 1);
    assert_ne!(out, sql, "account_grant 읽기 문장의 꼴이 바뀌었다");
    out
}

/// `where account_id = $1::uuid` 로 시작하는 `account_grant` 읽기에 [`MATCH`] 를 끼운다. `n` 은 시킨 사람을 묶을 자리 번호.
pub fn matching(sql: &str, n: u8) -> String {
    narrowed(sql, &MATCH.replace("$N", &format!("${n}")))
}

/// 스위치가 꺼져 있을 때의 판 — 시킨 사람은 보지 않고 위치가 적힌 줄만 뺀다.
pub fn anywhere(sql: &str) -> String {
    narrowed(sql, NO_PLACE)
}

/// 골든 `repo_grant_for`(자리 `$1`~`$5`)를 감싼 머지 허가 읽기. `keyed` 면 시킨 사람(`$6`)의 줄만 본다. 준 사람의 조건도 같이 고른다.
pub fn merge_read(agent: &str, base: &'static str, keyed: bool) -> &'static str {
    use super::decide_stage::{Use, pick};
    if !keyed {
        return pick(agent, base, Use::OwnerOnly);
    }
    type Key = (usize, usize);
    static S: OnceLock<Mutex<HashMap<Key, &'static str>>> = OnceLock::new();
    let narrow = *S
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry((base.as_ptr() as usize, base.len()))
        .or_insert_with(|| Box::leak(matching(base, 6).into_boxed_str()));
    pick(agent, narrow, Use::Principal)
}

/// 허가의 갈래 — 시킨 사람을 일에서 읽는지는 그 갈래의 판정이 정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tool,
    Merge,
}

impl Kind {
    fn by_work(self) -> bool {
        match self {
            Kind::Tool => super::tool_work_judge::on(),
            Kind::Merge => super::merge_work_judge::on(),
        }
    }
}

/// 임대 `$1`(에이전트 `$2`)의 시킨 사람. 살아 있는지는 부르는 쪽이 본다.
const LEASE_PRINCIPAL_SQL: &str = "select l.principal_account_id::text from secret_turn_lease l \
      where l.id = $1::uuid and l.agent_id = $2::uuid";
/// [`LEASE_PRINCIPAL_SQL`] 의 일로 보는 판 — 일이 없거나 이 에이전트가 담당이 아니면 비운다.
const LEASE_ASKER_SQL: &str = "select k.requester_account_id::text from secret_turn_lease l \
       join auth_work k on k.id = l.auth_work_id and k.assignee_account_id = l.agent_id \
      where l.id = $1::uuid and l.agent_id = $2::uuid";

/// 머지 허가를 쓰거나 적을 때의 시킨 사람 — 임대 id 로 읽는다. 모르면 `None`.
pub async fn merge_asker<'e>(
    db: impl sqlx::PgExecutor<'e>,
    lease: &str,
    agent: &str,
) -> sqlx::Result<Option<String>> {
    let sql = if Kind::Merge.by_work() {
        LEASE_ASKER_SQL
    } else {
        LEASE_PRINCIPAL_SQL
    };
    Ok(sqlx::query_scalar::<_, Option<String>>(sql)
        .bind(lease)
        .bind(agent)
        .fetch_optional(db)
        .await?
        .flatten())
}

/// 머지 1회 승인(`merge_approval`)을 준 사람이 임대 `$9` 를 시킨 사람인가 — 값은 [`merge_asker`] 와 같다. `by_work` 는 머지 판정이 켜졌나.
pub const fn merge_approved_by_asker(by_work: bool) -> &'static str {
    if by_work {
        "merge_approval.approved_by = (select k.requester_account_id from secret_turn_lease l \
           join auth_work k on k.id = l.auth_work_id and k.assignee_account_id = l.agent_id \
          where l.id = $9::uuid and l.agent_id = merge_approval.agent_id)"
    } else {
        "merge_approval.approved_by = (select l.principal_account_id from secret_turn_lease l \
          where l.id = $9::uuid and l.agent_id = merge_approval.agent_id)"
    }
}

/// 그 턴을 시킨 사람 — 이 원인으로 난 살아 있는 임대의 값. `$1` 에이전트 · `$2` 원인 글 · `$3` 오퍼레이터(null 이면 안 본다).
const TURN_PRINCIPAL_SQL: &str = "select l.principal_account_id::text from secret_turn_lease l \
      where l.agent_id = $1::uuid and l.cause_message_id = $2::uuid and ($3::uuid is null or l.operator_id = $3::uuid) \
        and l.ended_at is null and l.expires_at > now() \
      order by l.created_at desc limit 1";

/// 일로 보는 판([`Kind`] 의 판정이 켜져 있을 때)의 시킨 사람 — 고르는 임대는 [`TURN_PRINCIPAL_SQL`] 과 같고, 값은 그 임대에 적힌
/// 일을 시킨 사람이다. 일이 없거나 이 에이전트가 담당이 아니면 비운다(임대의 값으로 채우지 않는다). 도구만 하나 더 본다([`by_tool`]).
macro_rules! work_asker {
    ($agent:literal, $cause:literal, $operator:literal, $($value:tt)+) => {
        concat!(
            "select ", $($value)+, " from secret_turn_lease l \
               left join auth_work k on k.id = l.auth_work_id and k.assignee_account_id = l.agent_id \
              where l.agent_id = ", $agent, "::uuid and l.cause_message_id = ", $cause, "::uuid \
                and (", $operator, "::uuid is null or l.operator_id = ", $operator, "::uuid) \
                and l.ended_at is null and l.expires_at > now() \
              order by l.created_at desc limit 1"
        )
    };
}
/// 도구 허가의 시킨 사람 — 일이 비었으면 원인 글이 누름 줄일 때 누른 사람이다([`presser`](super::tool_work_judge::presser) — 채널 도구
/// 허가를 실을지와 같은 판정). 머지 허가는 누름을 보지 않는다: 쓰는 쪽([`merge_asker`])이 일만 보므로 적는 쪽도 비운다.
macro_rules! by_tool {
    ($cast:literal) => {
        concat!(
            "(case when l.auth_work_id is null then ",
            presser!("l"),
            " else k.requester_account_id end)",
            $cast
        )
    };
}
const TURN_TOOL_ASKER_SQL: &str = work_asker!("$1", "$2", "$3", by_tool!("::text"));
const TURN_MERGE_ASKER_SQL: &str = work_asker!("$1", "$2", "$3", "k.requester_account_id::text");

/// 일로 보는 판이 더 읽는 칸 — [`turn_principal`] 은 읽기 풀이, [`stamp_request_sql`] 은 쓰기 풀이 쓰므로 켜기 전에 **두 풀 모두**
/// 이것과 [`GRANT_KEY_PRIVILEGES`] 의 임대 칸을 확인한다.
pub fn asker_privileges() -> Vec<(&'static str, &'static str)> {
    let mut v = PRESSER_PRIVILEGES.to_vec();
    v.extend([
        ("secret_turn_lease.auth_work_id", "SELECT"),
        ("auth_work.id", "SELECT"),
        ("auth_work.assignee_account_id", "SELECT"),
        ("auth_work.requester_account_id", "SELECT"),
    ]);
    v
}

/// 임대가 없거나 비어 있으면 `None`(모름).
pub async fn turn_principal(
    pool: &PgPool,
    kind: Kind,
    agent: &str,
    cause: Option<&str>,
    operator: Option<&str>,
) -> sqlx::Result<Option<String>> {
    let Some(cause) = cause else { return Ok(None) };
    let sql = match (kind.by_work(), kind) {
        (true, Kind::Tool) => TURN_TOOL_ASKER_SQL,
        (true, Kind::Merge) => TURN_MERGE_ASKER_SQL,
        (false, _) => TURN_PRINCIPAL_SQL,
    };
    Ok(sqlx::query_scalar::<_, Option<String>>(sql)
        .bind(agent)
        .bind(cause)
        .bind(operator)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// 정확한 명령 승인의 「이미 허가됨」이 보는, 그 턴을 시킨 사람. 승인을 쓰는 쪽([`super::decide_stage::Use::Command`])과 같은 값이다 —
/// 도구 판정이 켜져 있으면 일에서([`granted_by_asker!`]), 아니면 임대의 칸에서 읽는다.
pub async fn command_asker(
    pool: &PgPool,
    agent: &str,
    cause: Option<&str>,
    operator: Option<&str>,
) -> sqlx::Result<Option<String>> {
    turn_principal(pool, Kind::Tool, agent, cause, operator).await
}

/// 명령 승인을 준 사람이 임대 `$lease`(SQL 식)를 시킨 사람인가 — 값은 [`TURN_TOOL_ASKER_SQL`] 과 같다.
macro_rules! granted_by_asker {
    ($lease:literal) => {
        concat!(
            "command_grant.granted_by = (select ",
            by_tool!(""),
            " from secret_turn_lease l \
               left join auth_work k on k.id = l.auth_work_id and k.assignee_account_id = l.agent_id \
              where l.id = ",
            $lease,
            ")"
        )
    };
}
/// `$8` 은 지금 임대.
pub const COMMAND_BY_TURN_ASKER: &str = granted_by_asker!("$8::uuid");
/// 승인이 묶인 임대.
pub const COMMAND_BY_HELD_ASKER: &str = granted_by_asker!("command_grant.lease_id");

/// 요청 줄($1)에 시킨 사람을 적는다(요청을 넣는 tx 안). 값은 인자로 받지 않고 그 턴의 임대에서 읽는다 — 고르는 줄은
/// [`TURN_PRINCIPAL_SQL`] 과 같다. `$2` 에이전트 · `$3` 원인 글 · `$4` 오퍼레이터.
const STAMP_REQUEST_SQL: &str = "update permission_request set principal_account_id = ( \
       select l.principal_account_id from secret_turn_lease l \
        where l.agent_id = $2::uuid and l.cause_message_id = $3::uuid and ($4::uuid is null or l.operator_id = $4::uuid) \
          and l.ended_at is null and l.expires_at > now() \
        order by l.created_at desc limit 1) \
     where id = $1::uuid";

/// [`STAMP_REQUEST_SQL`] 의 일로 보는 판 — 값은 [`TURN_TOOL_ASKER_SQL`]·[`TURN_MERGE_ASKER_SQL`] 과 같다.
const STAMP_TOOL_ASKER_SQL: &str = concat!(
    "update permission_request set principal_account_id = (",
    work_asker!("$2", "$3", "$4", by_tool!("")),
    ") where id = $1::uuid"
);
const STAMP_MERGE_ASKER_SQL: &str = concat!(
    "update permission_request set principal_account_id = (",
    work_asker!("$2", "$3", "$4", "k.requester_account_id"),
    ") where id = $1::uuid"
);

/// 요청 줄에 시킨 사람을 적는 문장 — 읽는 쪽([`turn_principal`])과 같은 판을 고른다.
pub fn stamp_request_sql(kind: Kind) -> &'static str {
    match (kind.by_work(), kind) {
        (true, Kind::Tool) => STAMP_TOOL_ASKER_SQL,
        (true, Kind::Merge) => STAMP_MERGE_ASKER_SQL,
        (false, _) => STAMP_REQUEST_SQL,
    }
}

/// 카드 meta `permissionRequest` 의 칸 — 이 허가를 낳은 일을 시킨 사람(계정 id). `null` 은 모름, 칸이 없으면 가르지 않는 카드다.
pub const ASKER_KEY: &str = "askerAccountId";

/// 「이미 기다리는 요청」 읽기를 같은 사람의 요청으로 좁힌다. `n` 은 시킨 사람을 묶을 자리 번호.
/// 모르는 턴끼리는 같은 요청으로 본다 — 그 카드로는 어느 턴에도 통하는 허가가 나오지 않는다.
pub fn pending_of_principal(sql: &str, n: u8) -> String {
    let tail = " order by created_at desc limit 1";
    let out = sql.replacen(
        tail,
        &format!(" and principal_account_id is not distinct from ${n}::uuid{tail}"),
        1,
    );
    assert_ne!(out, sql, "기다리는 요청 읽기 문장의 꼴이 바뀌었다");
    out
}

/// 승인하는 요청의 시킨 사람 — 모르면 표지 값.
pub const REQUEST_PRINCIPAL_SQL: &str = "select coalesce(principal_account_id, '00000000-0000-0000-0000-000000000000')::text \
     from permission_request where id = $1::uuid";

macro_rules! upsert {
    ($cap:literal) => {
        concat!(
            "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause, principal_id) \
     values ($1::uuid, '", $cap, "', $2, $3::uuid, $4::timestamptz, false, $5::uuid) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false"
        )
    };
}
macro_rules! upsert_by_user {
    ($cap:literal) => {
        concat!(
            "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause, principal_id) \
     values ($1::uuid, '", $cap, "', $2, $3::uuid, $4::timestamptz, false, $6::uuid) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false \
       where account_grant.expires_at is not null and account_grant.expires_at <= $5::timestamptz \
     returning 1"
        )
    };
}

/// 켰을 때의 7일 승인(소유자) — [`super::decide_approve::UPSERT_TOOL_GRANT`]·[`super::decide_approve::UPSERT_MERGE_GRANT`] 에
/// 시킨 사람($5)만 더한다.
pub const UPSERT_TOOL_GRANT: &str = upsert!("tool.allow");
pub const UPSERT_MERGE_GRANT: &str = upsert!("repo.merge");

/// 켰을 때의 7일 승인(소유자가 아닌 사람) — 같은 사람의 살아 있는 줄은 덮지 않는다. $5 결정 시각 · $6 시킨 사람.
pub const UPSERT_TOOL_GRANT_BY_USER: &str = upsert_by_user!("tool.allow");
pub const UPSERT_MERGE_GRANT_BY_USER: &str = upsert_by_user!("repo.merge");

/// 켰을 때 덮지 않은 줄의 기한 — [`super::decide_approve::KEPT_GRANT_EXPIRES`] 의 그 사람 판($4 시킨 사람).
pub const KEPT_GRANT_EXPIRES: &str = "select expires_at::text, \
     to_char(expires_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
     from account_grant where account_id = $1::uuid and capability = $2 and scope = $3 \
       and principal_id = $4::uuid and repo = '' and repo_path = ''";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_is_the_marker_every_statement_uses() {
        assert!(MATCH.contains(UNSET));
        assert!(REQUEST_PRINCIPAL_SQL.contains(UNSET));
        assert!(include_str!("../../migrations/278_account_grant_key_columns.sql").contains(UNSET));
    }

    #[test]
    fn needs_the_wide_primary_key() {
        let c = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(!pkey_holds_key(&c(&["account_id", "capability", "scope"])));
        assert!(!pkey_holds_key(&c(&["account_id", "principal_id"])));
        assert!(pkey_holds_key(&c(&[
            "account_id",
            "capability",
            "principal_id",
            "repo",
            "repo_path",
            "scope"
        ])));
    }

    /// 머지 허가 읽기는 켰을 때만 시킨 사람을 묶는다 — 꺼져 있으면 문장이 그대로다.
    #[test]
    fn merge_read_narrows_only_when_keyed() {
        let base = crate::core::channels::frag("repo_grant_for");
        assert_eq!(merge_read("a", base, false), base);
        let q = merge_read("a", base, true);
        assert!(q.contains("where account_id = $1::uuid and principal_id = $6::uuid"));
        assert!(!base.contains("$6"));
    }

    /// 골든 문장 둘에 조건이 바깥 `where` 에 붙는다.
    #[test]
    fn match_lands_on_the_outer_where() {
        for (k, n) in [("grant_tool_allows", 5), ("grant_tool_reach", 3)] {
            let q = matching(crate::core::channels::frag(k), n);
            assert!(
                q.contains(&format!(
                    "where account_id = $1::uuid and principal_id = ${n}::uuid"
                )),
                "{k}"
            );
            assert!(
                anywhere(crate::core::channels::frag(k))
                    .contains("where account_id = $1::uuid and repo = '' and repo_path = ''"),
                "{k}"
            );
        }
    }
}
