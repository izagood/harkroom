//! 턴이 쓸 연결 고르기 — 에이전트가 자기 다음 턴에 한 번 지정하는 연결과, 사람이 정하는 에이전트의 선호 종류(migration 336).
//!
//! 고르는 차례(위가 이긴다). 고르기 자체는 [`super::cred_tier::pick_with`] 하나가 하고 여기는 재료를 읽고 적는다.
//! 1. 스레드의 연결 칩([`super::thread_credential`], 사람).
//! 2. 턴 지정(`turn_run_pick`) — 에이전트가 **자기** 다음 턴에만. MCP `turn.credential`([`super::mcp::turn_credential`]).
//! 3. 에이전트의 선호 종류(`agent_credential_pref`) — 그 에이전트의 주인만 바꾼다. 「쓰는 차례」의 단계보다 먼저다.
//! 4. 「쓰는 차례」의 단계. 같은 단계 안에서는 구독이 API 키보다 먼저다.
//!
//! - 스위치 `HARKROOM_RUN_PICK`(기본 꺼짐)과 단계 고르기(`HARKROOM_CRED_TIER=on`)가 둘 다 켜져야 돈다. 꺼져 있으면 2·3·4 의
//!   「구독 먼저」가 없고, 표도 읽지 않는다.
//! - 지정은 그 스레드의 다음 부름 하나에 쓴다. 임대를 낼 때 그 부름의 글을 적고([`use_for_lease`]), 같은 부름을 다시 띄우면 같은
//!   지정을 따른다. 그 부름의 깨움이 닫히면 끝난 지정이다. 지정을 적은 턴 자신은 따르지 않는다.
//! - 한도에 닿은 턴의 지정은 그 턴을 이을 대기 줄로 옮겨 단다([`carry_to`]·[`carry_to_waiting`]) — 한도가 풀려 이어지는 턴도 같은 부름이다.
//!   기다리는 동안 새로 온 부름은 그 지정을 쓰지도 지우지도 않는다.
//! - 지정을 못 읽으면 없는 것으로 보지 않고 턴을 시작하지 않는다([`super::cred_tier::Pref::unread`]).
//! - 7일 안에 쓰이지 않은 지정은 없는 것으로 본다(「꼭 이 연결로」 도 같다). 쓴 지정은 그 부름이 닫힐 때까지 간다.
//! - 「꼭 이 연결로」(`required`)인데 못 쓰면 턴을 띄우지 않고 실패 글에 까닭을 적는다([`fail_body`]). 그 연결을 지금 쓸 수 있는 다른
//!   기기가 있으면 그 기기를 기다린다. 표시가 없으면 아래 차례로 고르고 한 줄을 남긴다([`super::cred_route`]).
//! - 고를 수 있는 것은 허용 목록 안의 줄뿐이다. 첫 단계 밖의 줄은 그 턴을 시킨 사람이 에이전트의 주인일 때만 지정된다 — 사람이 스레드에
//!   고를 때와 같은 문이다([`super::thread_credential::tier_pick_allowed`]).
//! - 턴은 자기가 불린 스레드의 지정만 적고 거둔다([`in_thread`]). 주인이 시킨 턴의 지정은 쓰이기 전까지 주인이 시킨 턴만 바꾼다.
use super::cred_tier::{Miss, TierRow};
use std::sync::atomic::{AtomicBool, Ordering};

/// 쓰기 풀이 더 쓰는 권한 — 하나라도 없으면 켜지 않는다. homelab GRANT 와 같아야 한다.
pub const RUN_PICK_PRIVILEGES: &[(&str, &str)] = &[
    ("turn_run_pick", "SELECT"),
    ("turn_run_pick", "INSERT"),
    ("turn_run_pick", "UPDATE"),
    ("turn_run_pick", "DELETE"),
    ("agent_credential_pref", "SELECT"),
    ("agent_credential_pref", "INSERT"),
    ("agent_credential_pref", "UPDATE"),
    ("agent_credential_pref", "DELETE"),
    ("wake", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("agent_wake", "SELECT"),
    ("audit_log", "INSERT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// `main.rs` 가 권한을 본 뒤 한 번 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

/// 이 에이전트에게 켜져 있나.
pub fn on(agent: &str) -> bool {
    open() && super::switches::read_for(&super::switches::RUN_PICK, Some(agent)) == "on"
}

/// 스위치 말고 켤 채비가 됐나 — 권한이 있고 단계 고르기가 `on` 이다.
fn open() -> bool {
    READY.load(Ordering::Acquire) && super::cred_tier::mode() == Some(super::cred_tier::Mode::On)
}

/// 연결의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 구독 — 풀과 기기 로그인.
    Subscription,
    ApiKey,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Subscription => "subscription",
            Kind::ApiKey => "api_key",
        }
    }

    pub fn from_tag(s: &str) -> Option<Kind> {
        [Kind::Subscription, Kind::ApiKey]
            .into_iter()
            .find(|k| k.tag() == s)
    }

    /// 자격 줄의 `kind`(`pool`·`local`·`key`) → 종류.
    pub fn of_line(kind: Option<&str>) -> Option<Kind> {
        match kind? {
            "pool" | "local" => Some(Kind::Subscription),
            "key" => Some(Kind::ApiKey),
            _ => None,
        }
    }

    pub fn of(r: &TierRow) -> Option<Kind> {
        Kind::of_line(r.row.kind.as_deref())
    }

    /// 사람에게 보이는 말.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Subscription => "구독",
            Kind::ApiKey => "API 키",
        }
    }
}

/// 다음 턴 하나의 지정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnPick {
    /// 지정한 뒤 연결이 지워졌으면 비어 있다.
    pub credential_id: Option<String>,
    /// 꼭 이 연결로.
    pub required: bool,
    /// 에이전트 주인이 시킨 턴이 지정했나.
    pub by_owner: bool,
}

impl TurnPick {
    /// 지정한 줄만 본 선호.
    pub fn as_pref(&self) -> super::cred_tier::Pref {
        super::cred_tier::Pref {
            credential_id: self.credential_id.clone(),
            ..Default::default()
        }
    }
}

/// 그 부름의 깨움이 아직 열려 있나 — 닫히면 그 턴은 끝났다.
macro_rules! open_wake {
    ($cause:literal) => {
        concat!(
            "exists (select 1 from wake w where w.account_id = p.agent_id and w.message_id = ",
            $cause,
            " and w.state in ('pending', 'delivered'))"
        )
    };
}

/// 아직 안 쓴 지정의 기한이 남았나.
macro_rules! fresh {
    () => {
        "p.set_at > now() - interval '7 days'"
    };
}

/// 쓴 부름이 아직 울리지 않은 한도 대기 줄인가 — 그 줄이 깨울 턴이 이 지정을 쓴다.
macro_rules! parked {
    () => {
        "exists (select 1 from agent_wake k where k.account_id = p.agent_id and k.message_id = p.used_cause_id \
           and k.fired_at is null and k.canceled_at is null)"
    };
}

/// 대기 줄이 울렸지만 그 턴의 임대가 아직 없나 — 그 사이 다른 부름의 임대가 지정을 지우지 않게 한다.
macro_rules! rung {
    () => {
        concat!(
            "(exists (select 1 from agent_wake k where k.account_id = p.agent_id and k.message_id = p.used_cause_id \
               and k.canceled_at is null) and ",
            open_wake!("p.used_cause_id"),
            ")"
        )
    };
}

/// 쓴 부름이 임대를 받은 적이 있나.
macro_rules! leased {
    () => {
        "exists (select 1 from secret_turn_lease l where l.agent_id = p.agent_id and l.cause_message_id = p.used_cause_id)"
    };
}

/// 임대 밖(문지기·기동 답)에서 읽는 살아 있는 지정 — 아직 안 썼고 적은 턴이 끝났거나, 쓴 부름이 아직 열려 있다.
const LIVE: &str = concat!(
    "((p.used_cause_id is null and ",
    fresh!(),
    " and not ",
    open_wake!("p.set_cause_id"),
    ") or ",
    open_wake!("p.used_cause_id"),
    ")"
);

/// 임대가 따를 지정 — 임대의 부름으로 정확히 가른다. `$3` 임대.
const FOR_LEASE: &str = concat!(
    "exists (select 1 from secret_turn_lease l where l.id = $3::uuid \
       and case when p.used_cause_id is null then p.set_cause_id is distinct from l.cause_message_id and ",
    fresh!(),
    " else p.used_cause_id = l.cause_message_id end)"
);

fn pick_sql(cond: &str) -> String {
    format!(
        "select p.credential_id::text, p.required, p.set_by_owner from turn_run_pick p \
          where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid and {cond}"
    )
}

type PickRow = (Option<String>, bool, bool);

fn turn_pick((credential_id, required, by_owner): PickRow) -> TurnPick {
    TurnPick {
        credential_id,
        required,
        by_owner,
    }
}

/// 문지기·기동 답이 볼 지정. 꺼져 있으면 읽지 않는다.
pub async fn load_live(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    root: &str,
) -> sqlx::Result<Option<TurnPick>> {
    let row: Option<PickRow> = sqlx::query_as(sqlx::AssertSqlSafe(pick_sql(LIVE)))
        .bind(agent)
        .bind(root)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(turn_pick))
}

/// 임대 발급이 볼 지정.
async fn load_for_lease(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    root: &str,
    lease: &str,
) -> sqlx::Result<Option<TurnPick>> {
    let row: Option<PickRow> = sqlx::query_as(sqlx::AssertSqlSafe(pick_sql(FOR_LEASE)))
        .bind(agent)
        .bind(root)
        .bind(lease)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(turn_pick))
}

/// 임대가 따를 지정을 읽고 쓴 것으로 적는다. 못 읽으면 `Err` 다 — 부르는 쪽은 턴을 시작하지 않는다. 읽었는데 못 적은 것은 저장점만
/// 되돌리고 읽은 지정을 그대로 따른다.
pub async fn take_for_lease(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    root: &str,
    lease: &str,
) -> sqlx::Result<Option<TurnPick>> {
    use sqlx::Connection as _;
    let mut sp = conn.begin().await?;
    let turn = match load_for_lease(&mut sp, agent, root, lease).await {
        Ok(t) => t,
        Err(e) => {
            sp.rollback().await?;
            return Err(e);
        }
    };
    sp.commit().await?;
    let mut sp = conn.begin().await?;
    match use_for_lease(&mut sp, agent, root, lease).await {
        Ok(()) => sp.commit().await?,
        Err(e) => {
            sp.rollback().await?;
            eprintln!(
                "front: turn credential pick not marked as used ({})",
                crate::db_trace::kind(&e)
            );
        }
    }
    Ok(turn)
}

/// 임대가 나간다 — 지정을 이 부름이 쓴 것으로 적는다. 앞 부름이 쓴 지정이면 끝난 것이라 지운다(한도 대기 줄이 쥔 것은 남긴다). 기한이
/// 지난 지정도 지운다. 발급 tx 안에서 부르므로 임대가
/// 되돌려지면(기다림) 쓴 것도 되돌려진다.
async fn use_for_lease(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    root: &str,
    lease: &str,
) -> sqlx::Result<()> {
    sqlx::query(concat!(
        "update turn_run_pick p set used_cause_id = l.cause_message_id from secret_turn_lease l \
          where l.id = $3::uuid and p.agent_id = $1::uuid and p.thread_root_id = $2::uuid \
            and p.used_cause_id is null and p.set_cause_id is distinct from l.cause_message_id and ",
        fresh!()
    ))
    .bind(agent)
    .bind(root)
    .bind(lease)
    .execute(&mut *conn)
    .await?;
    sqlx::query(concat!(
        "delete from turn_run_pick p using secret_turn_lease l \
          where l.id = $3::uuid and p.agent_id = $1::uuid and p.thread_root_id = $2::uuid \
            and case when p.used_cause_id is null then not ",
        fresh!(),
        " else p.used_cause_id <> l.cause_message_id and not ",
        parked!(),
        " and not ",
        rung!(),
        " end"
    ))
    .bind(agent)
    .bind(root)
    .bind(lease)
    .execute(conn)
    .await?;
    Ok(())
}

/// 에이전트의 선호 종류. 정하지 않았으면 `None`.
pub async fn load_kind(conn: &mut sqlx::PgConnection, agent: &str) -> sqlx::Result<Option<Kind>> {
    let kind: Option<String> =
        sqlx::query_scalar("select kind from agent_credential_pref where agent_id = $1::uuid")
            .bind(agent)
            .fetch_optional(conn)
            .await?;
    Ok(kind.as_deref().and_then(Kind::from_tag))
}

/// 선호 종류를 적거나(`Some`) 비운다(`None`). 에이전트의 주인일 때만 — 아니면 `false`.
pub async fn set_kind(
    pool: &sqlx::PgPool,
    owner: &str,
    agent: &str,
    kind: Option<Kind>,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let mine: bool = sqlx::query_scalar(OWNER_SQL)
        .bind(agent)
        .bind(owner)
        .fetch_one(&mut *tx)
        .await?;
    if !mine {
        return Ok(false);
    }
    match kind {
        Some(k) => {
            sqlx::query(
                "insert into agent_credential_pref (agent_id, kind, set_by) values ($1::uuid, $2, $3::uuid) \
                 on conflict (agent_id) do update set kind = excluded.kind, set_by = excluded.set_by, set_at = now()",
            )
            .bind(agent)
            .bind(k.tag())
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        }
        None => {
            sqlx::query("delete from agent_credential_pref where agent_id = $1::uuid")
                .bind(agent)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// `$1` 에이전트 · `$2` 사람.
pub const OWNER_SQL: &str = "select exists (select 1 from agent_config \
      where account_id = $1::uuid and owner_account_id = $2::uuid)";

/// 글 `cause` 가 `root` 스레드에 서 있나 — 턴은 자기가 불린 스레드의 지정만 다룬다. 없는 글이면 아니다.
pub async fn in_thread(pool: &sqlx::PgPool, cause: &str, root: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "select exists (select 1 from message where id = $1::uuid and coalesce(thread_root_id, id) = $2::uuid)",
    )
    .bind(cause)
    .bind(root)
    .fetch_one(pool)
    .await
}

/// 지정을 적는다(있으면 덮는다). `cause` 는 적는 턴을 띄운 글, `by_owner` 는 주인이 시킨 턴인가. 기한 안의 안 쓴 주인 쪽 지정이나
/// 한도 대기 줄이 쥔(줄이 울린 뒤 그 턴이 임대를 받기 전까지) 주인 쪽 지정을 다른 사람이 시킨 턴이 덮으려 하면 그대로 두고 `false` 다.
pub async fn set_turn(
    pool: &sqlx::PgPool,
    agent: &str,
    root: &str,
    credential: &str,
    required: bool,
    cause: Option<&str>,
    by_owner: bool,
) -> sqlx::Result<bool> {
    let n = sqlx::query(concat!(
        "insert into turn_run_pick as p (agent_id, thread_root_id, credential_id, required, set_cause_id, set_by_owner) \
         values ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $6) \
         on conflict (agent_id, thread_root_id) do update set credential_id = excluded.credential_id, \
           required = excluded.required, set_cause_id = excluded.set_cause_id, set_by_owner = excluded.set_by_owner, \
           used_cause_id = null, set_at = now() \
         where excluded.set_by_owner or not p.set_by_owner or (p.used_cause_id is not null and not ",
        parked!(),
        " and not (",
        rung!(),
        " and not ",
        leased!(),
        ")) or (p.used_cause_id is null and not ",
        fresh!(),
        ")"
    ))
    .bind(agent)
    .bind(root)
    .bind(credential)
    .bind(required)
    .bind(cause)
    .bind(by_owner)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// 다음 턴의 지정을 거둔다. 지금 도는 턴이 쓴 지정은 그 부름이 다시 뜰 때 필요하므로 두고 `false` 다.
/// 주인 쪽 지정은 `by_owner` 일 때만 거둔다.
pub async fn clear_turn(
    pool: &sqlx::PgPool,
    agent: &str,
    root: &str,
    by_owner: bool,
) -> sqlx::Result<bool> {
    let n = sqlx::query(
        "delete from turn_run_pick where agent_id = $1::uuid and thread_root_id = $2::uuid and used_cause_id is null \
           and ($3 or not set_by_owner)",
    )
    .bind(agent)
    .bind(root)
    .bind(by_owner)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// 다음 턴에 쓸 지정(아직 안 쓴 것) — 도구가 되읽는다.
pub async fn next_turn(
    pool: &sqlx::PgPool,
    agent: &str,
    root: &str,
) -> sqlx::Result<Option<TurnPick>> {
    let row: Option<PickRow> = sqlx::query_as(concat!(
        "select p.credential_id::text, p.required, p.set_by_owner from turn_run_pick p \
          where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid and p.used_cause_id is null and ",
        fresh!()
    ))
    .bind(agent)
    .bind(root)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(turn_pick))
}

/// 실패한 턴의 지정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spent {
    pub required: bool,
    /// 임대를 받은 적이 있나 — 없으면 시작하지 못한 턴이다. 대기 줄로 옮겨 온 지정은 쓴 것으로 적혀 있어도 임대가 없을 수 있다.
    pub started: bool,
    /// 연결의 이름(지워졌으면 없다).
    pub name: Option<String>,
    pub credential_id: Option<String>,
    pub held: Held,
}

/// 실패한 턴이 쥔 지정 한 줄 — 그 사이 다른 부름의 것이 됐으면 건드리지 않도록 쓴 부름으로 가리킨다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    used_cause: Option<String>,
}

/// 이 스레드에서 실패한 부름 `call`(그 턴을 띄운 글)의 살아 있는 지정을 읽는다 — 다른 부름이 쓴 지정과 이 부름이 다음 턴에 적은 지정은
/// 이 부름의 것이 아니다. 부름을 모르면(`None`) 아직 안 쓴 지정만 읽는다. 꺼져 있으면 읽지 않는다. 끝내기는 [`end`], 잇기는 [`carry_to`] 다.
pub async fn live_on_fail(
    pool: &sqlx::PgPool,
    agent: &str,
    root: &str,
    call: Option<&str>,
) -> sqlx::Result<Option<Spent>> {
    if !on(agent) {
        return Ok(None);
    }
    let sql = format!(
        "select p.required, \
                p.used_cause_id is not null and {leased}, \
                c.name, p.credential_id::text, p.used_cause_id::text \
           from turn_run_pick p left join exec_credential c on c.id = p.credential_id \
          where p.agent_id = $1::uuid and p.thread_root_id = $2::uuid and {LIVE} \
            and case when p.used_cause_id is null then $3::uuid is null or p.set_cause_id is distinct from $3::uuid \
                     else p.used_cause_id = $3::uuid end",
        leased = leased!()
    );
    type Row = (bool, bool, Option<String>, Option<String>, Option<String>);
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(agent)
        .bind(root)
        .bind(call)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(
        |(required, started, name, credential_id, used_cause)| Spent {
            required,
            started,
            name,
            credential_id,
            held: Held { used_cause },
        },
    ))
}

/// 실패한 턴의 지정을 끝낸다.
pub async fn end(pool: &sqlx::PgPool, agent: &str, root: &str, held: &Held) -> sqlx::Result<()> {
    sqlx::query(
        "delete from turn_run_pick where agent_id = $1::uuid and thread_root_id = $2::uuid \
           and used_cause_id is not distinct from $3::uuid",
    )
    .bind(agent)
    .bind(root)
    .bind(held.used_cause.as_deref())
    .execute(pool)
    .await?;
    Ok(())
}

/// 지정을 방금 세운 대기 줄 `line` 로 옮겨 단다 — 그 줄이 깨운 턴이 같은 부름으로 이 지정을 따른다. 줄과 예약을 쓰는 tx 안에서 부른다.
pub async fn carry_to(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    root: &str,
    held: &Held,
    line: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "update turn_run_pick set used_cause_id = $4::uuid where agent_id = $1::uuid and thread_root_id = $2::uuid \
           and used_cause_id is not distinct from $3::uuid",
    )
    .bind(agent)
    .bind(root)
    .bind(held.used_cause.as_deref())
    .bind(line)
    .execute(conn)
    .await?;
    Ok(())
}

/// 이미 걸려 있는 대기 줄에 기댄 턴의 지정 — 그 줄로 옮겨 단다. 줄은 사람의 갈래마다 하나라, 이 턴의 일(`work`)이 기댄 줄을 고른다
/// (일이 달라 비운 줄 포함, [`super::wake_origin::lean_on_wait`]).
pub async fn carry_to_waiting(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    root: &str,
    held: &Held,
    work: Option<&str>,
) -> sqlx::Result<()> {
    let line: Option<String> = sqlx::query_scalar(
        "select k.message_id::text from agent_wake k join message m on m.id = k.message_id \
          where k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
            and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait' \
          order by k.auth_work_id is not distinct from $3::uuid desc, k.auth_work_id is null desc, k.wake_at \
          limit 1",
    )
    .bind(agent)
    .bind(root)
    .bind(work)
    .fetch_optional(&mut *conn)
    .await?;
    match line {
        Some(l) => carry_to(conn, agent, root, held, &l).await,
        None => Ok(()),
    }
}

/// 까닭의 말.
pub fn why(m: Miss) -> &'static str {
    match m {
        Miss::NotListed => "이 에이전트에 허용된 연결 목록에 없음",
        Miss::NoHarness => "이 에이전트의 AI 도구로 쓸 수 없음",
        Miss::Limited => "사용 한도에 닿았거나 로그인이 끊겼거나 모델 서버에 닿지 못함",
        Miss::NotHere => "지금 켜진 기기에서 쓸 수 없음",
        Miss::Busy => "다른 턴이 모두 쓰고 있음",
        Miss::Model => "고른 모델을 쓸 수 없음",
    }
}

/// 지정한 연결 때문에 멈춘 턴의 실패 글(순수). `required` 는 「꼭 이 연결로」 표시가 있었는가 — 없으면 「꼭」 정했다고 적지 않는다. `miss` 를 다시 읽지 못했으면(그 사이 풀림 포함) 까닭을 짐작하지 않는다.
pub fn fail_body(name: Option<&str>, miss: Option<Miss>, required: bool) -> String {
    let named = name.map(|n| format!("「{}」 연결", super::cred_line::plain_label(n)));
    let what = if required {
        let which = named.unwrap_or_else(|| "지정한 연결".to_owned());
        format!("이 턴은 꼭 {which}(으)로 돌도록 지정돼 있어 다른 연결로 넘기지 않았습니다")
    } else {
        let which = named.unwrap_or_else(|| "연결".to_owned());
        format!("이 턴에 지정한 {which}을 쓸 수 없습니다")
    };
    let why = miss.map_or("그 연결을 제때 받지 못함", why);
    format!(
        "(시작하지 않았습니다 — {what}. 까닭: {why}. \
         지정은 이번 한 번으로 끝났으니, 다시 불러 주시면 평소 차례로 고릅니다.)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_cover_every_line_kind() {
        assert_eq!(Kind::of_line(Some("pool")), Some(Kind::Subscription));
        assert_eq!(Kind::of_line(Some("local")), Some(Kind::Subscription));
        assert_eq!(Kind::of_line(Some("key")), Some(Kind::ApiKey));
        assert_eq!(Kind::of_line(Some("x")), None);
        for k in [Kind::Subscription, Kind::ApiKey] {
            assert_eq!(Kind::from_tag(k.tag()), Some(k));
        }
        assert_eq!(Kind::from_tag("key"), None);
    }

    #[test]
    fn off_without_privileges_or_tier_pick() {
        assert!(!on("00000000-0000-4000-8000-000000000001"));
    }

    #[test]
    fn fail_text_names_the_line_and_cannot_mention() {
        for required in [true, false] {
            let b = fail_body(Some("@all key"), Some(Miss::Limited), required);
            assert!(b.contains("「＠all key」") && b.contains("사용 한도") && !b.contains('@'));
            assert!(fail_body(None, None, required).contains("지정한 연결"));
        }
    }

    #[test]
    fn fail_text_says_must_only_for_a_marked_pick() {
        let must = fail_body(Some("k"), None, true);
        assert!(
            must.contains("이 턴은 꼭 「k」 연결(으)로 돌도록 지정돼 있어"),
            "{must}"
        );
        for (name, which) in [(Some("k"), "「k」 연결"), (None, "연결")] {
            let plain = fail_body(name, None, false);
            let want =
                format!("(시작하지 않았습니다 — 이 턴에 지정한 {which}을 쓸 수 없습니다. 까닭: ");
            assert!(plain.starts_with(&want) && !plain.contains('꼭'), "{plain}");
        }
    }
}
