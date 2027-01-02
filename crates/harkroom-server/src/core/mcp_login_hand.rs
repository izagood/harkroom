//! 서버가 맡는 MCP 로그인의 토큰 주기(305) — 턴을 시작한 기기에 호출용 토큰 하나를 준다. 갱신용은 주지 않는다.
//!
//! - 조건([`attempt`])과 「줬다」 기록은 한 트랜잭션이다. 계정 → 기기 → 에이전트 설정 → 임대 → 도구 켬 → 연결 순서로 줄을 잡으므로
//!   기기 회수·계정 삭제·책임자 변경·연결 끊기와 겹치면 둘 중 하나가 기다린다. 토큰은 모든 조건을 지난 뒤에만 연다.
//! - 시킨 사람은 스위치와 무관하게 본다([`owner_ask::read_work`]). 책임자의 일과 책임자의 자동화가 연 턴만 된다.
//! - 책임자가 아닌 쪽이 정의를 바꾸면 켠 도구를 멈추고([`halt`]), 책임자가 바뀌면 켠 사람을 비우고 임대를 끝낸다([`owner_changed`]).
use super::mcp_login_provider as provider;
use super::mcp_login_refresh::{self as refresh, Ctx, Refreshed};
use super::mcp_login_revoke as revoke;
use super::mcp_login_store::{self as store, HandedTo, StoreError, Token};
use super::owner_ask::{self, Work};
use serde_json::Value;
use sqlx::PgConnection;
use std::time::Duration;

/// 다른 곳이 갱신하는 중일 때 다시 보는 횟수(1초 간격).
const BUSY_TRIES: u32 = 8;

/// 청한 것 — 임대·기기·에이전트는 부르는 쪽의 자격에서 온다.
#[derive(Debug, Clone, Copy)]
pub struct Ask<'a> {
    pub agent_id: &'a str,
    pub operator_id: &'a str,
    pub lease_id: &'a str,
    pub lease_token_hash: &'a str,
    /// MCP 이름 = 공급자.
    pub name: &'a str,
}

#[derive(Debug)]
pub struct Handed {
    pub login_id: String,
    pub token_no: i64,
    pub url: &'static str,
    pub token: Token,
    pub expires_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// 임대가 없거나 끝났거나 이 기기·에이전트의 것이 아니다.
    LeaseInvalid,
    BgRound,
    /// 이 도구를 서버 로그인으로 쓰지 않는다 — 이 답일 때만 기기는 예전 길을 쓴다.
    NotServerLogin,
    /// 책임자나 에이전트가 꺼졌거나 지워졌다.
    Inactive,
    Device,
    /// 책임자만 부르는 개인 자격 에이전트가 아니다.
    AgentScope,
    /// 책임자의 일이 아니거나 확인하지 못했다.
    NotOwnersWork,
    /// 책임자가 직접 켜지 않았거나 멈췄다.
    NotEnabled,
    /// 연결이 없거나 다시 로그인해야 한다.
    Relogin,
    /// 지금은 줄 수 있는 토큰이 없다.
    Unavailable,
}

impl Denial {
    pub fn code(self) -> &'static str {
        match self {
            Self::LeaseInvalid => "lease_invalid",
            Self::BgRound => "bg_round_not_allowed",
            Self::NotServerLogin => "not_server_login",
            Self::Inactive => "account_inactive",
            Self::Device => "device_not_allowed",
            Self::AgentScope => "agent_not_personal",
            Self::NotOwnersWork => "not_owners_work",
            Self::NotEnabled => "tool_not_enabled",
            Self::Relogin => "login_required",
            Self::Unavailable => "token_unavailable",
        }
    }
}

enum Step {
    Given(Handed),
    Refresh(String, i64),
    Denied(Denial),
}

/// 토큰 하나를 준다. 남은 시간이 모자라면 먼저 갱신하고, 조건은 갱신한 뒤 처음부터 다시 본다.
pub async fn give(ctx: &Ctx, ask: Ask<'_>) -> Result<Result<Handed, Denial>, StoreError> {
    let (mut refreshed, mut busy) = (false, 0);
    loop {
        match attempt(ctx, ask, refreshed).await? {
            Step::Given(h) => return Ok(Ok(h)),
            Step::Denied(d) => return Ok(Err(d)),
            Step::Refresh(id, no) => match refresh::refresh(ctx, &id, no).await {
                Ok(Refreshed::Busy) if busy < BUSY_TRIES => {
                    busy += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Ok(_) => refreshed = true,
                Err(e) => {
                    eprintln!("mcp login hand: refresh failed: {e}");
                    refreshed = true;
                }
            },
        }
    }
}

/// 임대 — 이 에이전트·기기의 살아 있는 것인가, 정리 회차인가.
const LEASE_SQL: &str = "select coalesce(bg_round_lease(id), false) from secret_turn_lease \
      where id = $1::uuid and token_hash = $2 and agent_id = $3::uuid and operator_id = $4::uuid \
        and ended_at is null and expires_at > now()";
const LEASE_LOCK_SQL: &str = "select true from secret_turn_lease \
      where id = $1::uuid and ended_at is null and expires_at > clock_timestamp() for share";
const USED_SQL: &str = "select c.owner_account_id::text from agent_config c \
       join mcp_login_use u on u.owner_account_id = c.owner_account_id and u.provider = $2 where c.account_id = $1::uuid";
/// 책임자와 에이전트 — 둘 다 나와야 한다.
const ALIVE_SQL: &str = "select id::text from account where id = any(array[$1::uuid, $2::uuid]) \
      and deleted_at is null and disabled_at is null order by id for share";
/// 회수되지 않은 책임자의 기기이고, 배정 기기이거나 허용 기기.
const DEVICE_SQL: &str = "select (exists (select 1 from agent_assignment s where s.agent_id = $3::uuid and s.operator_id = o.id) \
           or exists (select 1 from agent_operator_allow al where al.agent_id = $3::uuid and al.operator_id = o.id)) \
       from operator o where o.id = $1::uuid and o.owner_account_id = $2::uuid and o.revoked_at is null for share of o";
/// [`DEVICE_SQL`] 의 줄 판 — 도는 기기를 「쓰는 차례」의 줄에서 정하면([`super::run_device::on`]) 배정·허용 대신 그 셈을 본다.
/// 회수되지 않은 책임자의 기기여야 하는 것과 잠금은 같다.
const DEVICE_LINES_SQL: &str = concat!(
    "select ",
    super::run_device::runs_on_sql!("a.id = $3::uuid", "o.id"),
    " from operator o where o.id = $1::uuid and o.owner_account_id = $2::uuid and o.revoked_at is null for share of o"
);
/// 책임자가 그대로이고, 책임자만 부르는 개인 자격 에이전트인가. 책임자가 바뀌었으면 줄이 없다.
const CONFIG_SQL: &str = "select credential_scope = 'personal' and invoke_scope = 'owner' from agent_config \
      where account_id = $1::uuid and owner_account_id = $2::uuid for share";
const ENABLED_SQL: &str = "select coalesce(enabled_by = $3::uuid, false) and halted_at is null from agent_mcp_server \
      where agent_id = $1::uuid and name = $2 for share";
/// 남은 초, 전체 수명(초), 만료 시각.
const LIFE_SQL: &str = "select extract(epoch from expires_at - now())::bigint, extract(epoch from expires_at - issued_at)::bigint, \
            to_char(expires_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
       from mcp_login_token where login_id = $1::uuid and no = $2";

async fn attempt(ctx: &Ctx, a: Ask<'_>, refreshed: bool) -> Result<Step, StoreError> {
    let mut tx = ctx.pool.begin().await?;
    macro_rules! deny {
        ($d:ident) => {
            return Ok(Step::Denied(Denial::$d))
        };
    }
    let bg: Option<bool> = sqlx::query_scalar(LEASE_SQL)
        .bind(a.lease_id)
        .bind(a.lease_token_hash)
        .bind(a.agent_id)
        .bind(a.operator_id)
        .fetch_optional(&mut *tx)
        .await?;
    match bg {
        None => deny!(LeaseInvalid),
        Some(true) => deny!(BgRound),
        Some(false) => {}
    }
    let Some(p) = provider::find(a.name) else {
        deny!(NotServerLogin)
    };
    let owner: Option<String> = sqlx::query_scalar(USED_SQL)
        .bind(a.agent_id)
        .bind(p.key)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(owner) = owner else {
        deny!(NotServerLogin)
    };
    let alive: Vec<String> = sqlx::query_scalar(ALIVE_SQL)
        .bind(a.agent_id)
        .bind(&owner)
        .fetch_all(&mut *tx)
        .await?;
    if alive.len() != 2 {
        deny!(Inactive);
    }
    let device_sql = if super::run_device::on() {
        DEVICE_LINES_SQL
    } else {
        DEVICE_SQL
    };
    let device: Option<bool> = sqlx::query_scalar(device_sql)
        .bind(a.operator_id)
        .bind(&owner)
        .bind(a.agent_id)
        .fetch_optional(&mut *tx)
        .await?;
    if device != Some(true) {
        deny!(Device);
    }
    let personal: Option<bool> = sqlx::query_scalar(CONFIG_SQL)
        .bind(a.agent_id)
        .bind(&owner)
        .fetch_optional(&mut *tx)
        .await?;
    if personal != Some(true) {
        deny!(AgentScope);
    }
    // 위에서 기다리는 사이 임대가 끝났을 수 있다.
    let lease: Option<bool> = sqlx::query_scalar(LEASE_LOCK_SQL)
        .bind(a.lease_id)
        .fetch_optional(&mut *tx)
        .await?;
    if lease.is_none() {
        deny!(LeaseInvalid);
    }
    if !matches!(
        owner_ask::read_work(&mut *tx, a.agent_id, a.lease_id).await?,
        Work::Open | Work::Unknown
    ) {
        deny!(NotOwnersWork);
    }
    let enabled: Option<bool> = sqlx::query_scalar(ENABLED_SQL)
        .bind(a.agent_id)
        .bind(p.key)
        .bind(&owner)
        .fetch_optional(&mut *tx)
        .await?;
    if enabled != Some(true) {
        deny!(NotEnabled);
    }
    let login = match store::live(&mut tx, &owner, p.key, true).await? {
        Some(l) if l.state == "ok" => l,
        _ => deny!(Relogin),
    };
    let life: Option<(i64, i64, String)> = sqlx::query_as(LIFE_SQL)
        .bind(&login.id)
        .bind(login.token_no)
        .fetch_optional(&mut *tx)
        .await?;
    let listed = revoke::listed(&mut tx, &login.id, login.token_no).await?;
    let stale = life
        .as_ref()
        .is_none_or(|(left, life, _)| refresh::needs_refresh(*left, *life));
    if !refreshed && (listed || stale) {
        return Ok(Step::Refresh(login.id, login.token_no));
    }
    // 갱신하지 못했어도 앞 토큰이 살아 있으면 준다. 거두기로 한 토큰은 주지 않는다.
    let Some((_, _, expires_at)) = life.filter(|_| !listed) else {
        deny!(Unavailable)
    };
    let to = HandedTo {
        operator_id: a.operator_id,
        lease_id: a.lease_id,
        agent_id: a.agent_id,
    };
    if !store::note_handed(&mut tx, &login.id, login.token_no, to).await? {
        deny!(Unavailable);
    }
    let Some(token) = store::open_token(&mut tx, &ctx.b, &login.id, login.token_no).await? else {
        deny!(Unavailable)
    };
    tx.commit().await?;
    Ok(Step::Given(Handed {
        login_id: login.id,
        token_no: login.token_no,
        url: p.mcp_url,
        token,
        expires_at,
    }))
}

/// 책임자가 로그인 세션에서 방금 켠 도구에 켠 사람을 적는다. `names` 는 이 저장이 **새로 넣은** 이름이다 — 있던 것을 다시 저장해도 채우지 않는다.
pub async fn note_enabled(
    c: &mut PgConnection,
    agent: &str,
    names: &[String],
    by: &str,
    human_session: bool,
) -> sqlx::Result<()> {
    if !revoke::active() || !human_session || names.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "update agent_mcp_server m set enabled_by = $3::uuid \
          where m.agent_id = $1::uuid and m.name = any($2::text[]) \
            and exists (select 1 from agent_config c where c.account_id = m.agent_id and c.owner_account_id = $3::uuid)",
    )
    .bind(agent)
    .bind(names)
    .bind(by)
    .execute(c)
    .await?;
    Ok(())
}

/// 정의가 바뀌었다 — 책임자가 로그인 세션에서 한 것이 아니면 켠 도구를 모두 멈춘다. 정의를 쓰는 트랜잭션 안에서 부른다.
pub async fn halt(
    c: &mut PgConnection,
    agent: &str,
    by: &str,
    human_session: bool,
) -> sqlx::Result<()> {
    if !revoke::active() {
        return Ok(());
    }
    sqlx::query(
        "update agent_mcp_server m set halted_at = now() where m.agent_id = $1::uuid and m.halted_at is null \
            and not ($3 and exists (select 1 from agent_config c where c.account_id = m.agent_id and c.owner_account_id = $2::uuid))",
    )
    .bind(agent)
    .bind(by)
    .bind(human_session)
    .execute(c)
    .await?;
    Ok(())
}

/// 책임자가 바뀌었다 — 켠 사람을 비우고 살아 있는 임대를 끝낸다. 책임자를 바꾸는 트랜잭션 안에서, 바꾼 **뒤에** 부른다.
/// 돌려준 세션은 바뀌기 전 책임자의 것이다. 커밋한 뒤 [`stop`] 에 넘긴다.
pub async fn owner_changed(c: &mut PgConnection, agent: &str) -> sqlx::Result<Vec<String>> {
    if !revoke::active() {
        return Ok(vec![]);
    }
    let sessions = super::relay::process_relay()
        .map(|r| r.list_sessions(Some(&[agent.to_owned()])))
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s.get("sessionId").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    sqlx::query("update agent_mcp_server set enabled_by = null where agent_id = $1::uuid")
        .bind(agent)
        .execute(&mut *c)
        .await?;
    sqlx::query(super::agent_disable::END_LEASES_SQL)
        .bind(agent)
        .execute(c)
        .await?;
    Ok(sessions)
}

/// 앞에서 읽어 둔 세션만 멈춘다 — 그 뒤에 시작한 새 책임자의 턴은 건드리지 않고, 기기 배정도 그대로 둔다. 기다림이 없어 요청이 끊겨도 끝까지 간다.
pub fn stop(sessions: &[String], by: &str) {
    if let Some(relay) = super::relay::process_relay() {
        for sid in sessions {
            relay.cancel_session(sid, by);
        }
    }
}

/// 거둔 기기에서 도는 턴을 멈춘다 — 토큰을 든 프로세스가 회수 뒤에도 일하지 않게. 연결을 끊기 **전에** 부른다(신호가 그 연결로 간다).
pub fn stop_device(operator_id: &str, by: &str) {
    if revoke::active()
        && let Some(relay) = super::relay::process_relay()
    {
        stop(&relay.sessions_on(operator_id), by);
    }
}

/// 이 도구를 서버 로그인으로 쓸지 정한다. 바뀌었으면 참.
///
/// 연결보다 **먼저** 켤 수 있다 — 켜면 기기들이 옛 로그인을 지우고 알려 오고([`device_cleared`]), 연결이 없는 동안 토큰은 `Relogin` 으로 거절된다.
/// 기기 로그인으로 저절로 돌아가지 않는다. 새로 켤 때마다 기기들에 다시 묻는다.
/// 끌 때는 지운 기록을 남긴다 — 로그인을 그만둔 사람에게 어느 기기의 로그인이 이미 지워졌는지 알린다.
pub async fn set_use(
    c: &mut PgConnection,
    owner: &str,
    provider: &str,
    on: bool,
) -> Result<bool, StoreError> {
    let q = if on {
        "insert into mcp_login_use(owner_account_id, provider) values ($1::uuid, $2) on conflict do nothing"
    } else {
        "delete from mcp_login_use where owner_account_id = $1::uuid and provider = $2"
    };
    let r = sqlx::query(q)
        .bind(owner)
        .bind(provider)
        .execute(&mut *c)
        .await?;
    let changed = r.rows_affected() > 0;
    if changed && on {
        sqlx::query(
            "delete from mcp_login_device d using operator o \
              where o.id = d.operator_id and o.owner_account_id = $1::uuid and d.provider = $2",
        )
        .bind(owner)
        .bind(provider)
        .execute(c)
        .await?;
    }
    Ok(changed)
}

/// 기기에 주는 답 — 주인이 서버 로그인으로 쓰는 도구(`moved`)와 그중 이 기기가 아직 지웠다고 알리지 않은 것(`ask`).
pub async fn moved_for(pool: &sqlx::PgPool, operator_id: &str) -> sqlx::Result<String> {
    sqlx::query_scalar(
        "select jsonb_build_object('moved', coalesce(jsonb_agg(u.provider order by u.provider), '[]'), \
                'ask', coalesce(jsonb_agg(u.provider order by u.provider) filter (where not exists (select 1 from mcp_login_device d \
                        where d.operator_id = o.id and d.provider = u.provider)), '[]'))::text \
           from operator o join mcp_login_use u on u.owner_account_id = o.owner_account_id \
          where o.id = $1::uuid and o.revoked_at is null",
    )
    .bind(operator_id)
    .fetch_one(pool)
    .await
}

/// 기기가 옛 로그인을 지웠다고 알렸다. `accepted` 가 비었으면 지울 것이 없었다.
/// 주인이 그 사이 서버 로그인을 껐어도 적는다 — 끄기 전에 물은 기기가 뒤늦게 지울 수 있다. 다음에 켜면 비운다.
/// 되풀이 온 「지울 것이 없었다」가 앞에서 적은 취소 결과를 지우지 않는다.
pub async fn device_cleared(
    pool: &sqlx::PgPool,
    operator_id: &str,
    provider: &str,
    accepted: Option<bool>,
) -> sqlx::Result<()> {
    sqlx::query(
        "insert into mcp_login_device(operator_id, provider, accepted) \
         select o.id, $2, $3 from operator o \
          where o.id = $1::uuid and o.revoked_at is null \
         on conflict (operator_id, provider) do update \
            set accepted = coalesce(excluded.accepted, mcp_login_device.accepted), cleared_at = now()",
    )
    .bind(operator_id)
    .bind(provider)
    .bind(accepted)
    .execute(pool)
    .await?;
    Ok(())
}

/// 켠 사람을 모두 비운다 — 도구마다 책임자가 다시 켜야 토큰이 나간다. 비운 수를 준다.
pub async fn forget_enabled(pool: &sqlx::PgPool) -> sqlx::Result<u64> {
    let r =
        sqlx::query("update agent_mcp_server set enabled_by = null where enabled_by is not null")
            .execute(pool)
            .await?;
    Ok(r.rows_affected())
}

/// 꺼진 채 도는 서버는 정의가 바뀐 것을 적지 못한다. 도는 동안 켠 사람을 비워 두어, 다시 켰을 때 그 사이 바뀐 정의로 토큰이 나가지 않게 한다.
/// 권한이나 칸이 없어도 멈추지 않는다 — 켠 뒤에 빠진 것일 수 있다. 그동안은 한 번만 적는다.
pub fn spawn_forget_enabled(pool: sqlx::PgPool) {
    use std::time::Duration;
    spawn_forget_every(pool, Duration::from_secs(300), Duration::from_secs(30));
}

/// [`spawn_forget_enabled`] — 간격을 준다(시험). `soon` 은 DB 가 잠깐 안 될 때 다시 하기까지다.
pub fn spawn_forget_every(
    pool: sqlx::PgPool,
    every: std::time::Duration,
    soon: std::time::Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut denied = false;
        loop {
            let wait = match forget_enabled(&pool).await {
                Ok(n) => {
                    denied = false;
                    if n > 0 {
                        eprintln!(
                            "front: mcp login off — {n} tools need their owner to turn them on again"
                        );
                    }
                    every
                }
                Err(e) => {
                    let code = e.as_database_error().and_then(|d| d.code());
                    let no_access = matches!(code.as_deref(), Some("42501" | "42703" | "42P01"));
                    if !(no_access && denied) {
                        eprintln!("mcp login forget: {}", crate::db_trace::kind(&e));
                    }
                    denied = no_access;
                    if no_access { every } else { soon }
                }
            };
            tokio::time::sleep(wait).await;
        }
    })
}

/// 끄기 전 비우기 — 연결을 모두 끊어 취소 목록에 넣고, 켠 사람을 비운다. 다시 켜면 로그인과 도구 켜기부터 다시 한다. 남은 취소 수를 준다.
pub async fn drain(ctx: &Ctx) -> Result<i64, StoreError> {
    let owners: Vec<(String, String)> = sqlx::query_as(
        "select owner_account_id::text, provider from mcp_login where ended_at is null",
    )
    .fetch_all(&ctx.pool)
    .await?;
    for (owner, p) in owners {
        let mut tx = ctx.pool.begin().await?;
        revoke::end_login(&mut tx, &owner, &p, "disconnect").await?;
        tx.commit().await?;
    }
    forget_enabled(&ctx.pool).await?;
    Ok(
        sqlx::query_scalar("select count(*) from mcp_login_revoke where state = 'wait'")
            .fetch_one(&ctx.pool)
            .await?,
    )
}

/// 기기 하나의 토큰 사정. `mine` 이 아니면(남의 기기를 보는 관리자) 도구 이름도 연결 정보도 없이 취소하지 못한 토큰이 있는지만 준다.
///
/// - `held`: 지금 지우면 거둘 토큰의 도구. `endsLogin` 은 지우면 연결도 끊기는지 — 기기 회수는 그 기기의 토큰만 취소하므로 언제나 거짓이다.
/// - 계정을 지우거나 연결을 끊어 생긴 취소 줄에는 기기가 없다. 그 토큰을 받은 기기에도 보이게 「준 기록」으로 잇는다.
/// - `revokes`: 지운 뒤 도구마다 한 줄. `retrying` 은 아직 다시 시도하는지, `loginEnded` 는 그 연결이 끊겼는지.
const DEVICE_VIEW_SQL: &str = "select case when $2 then jsonb_build_object( \
    'held', coalesce((select jsonb_agg(jsonb_build_object('provider', x.provider, 'until', x.until, 'endsLogin', false) order by x.provider) \
        from (select l.provider, max(h.expires_at) as until from mcp_login_handed h join mcp_login l on l.id = h.login_id \
               where h.operator_id = $1::uuid and h.expires_at > now() \
                 and not exists (select 1 from mcp_login_revoke r where r.login_id = h.login_id and r.token_no = h.token_no and r.what = 'access') \
               group by l.provider) x), '[]'), \
    'revokes', coalesce((select jsonb_agg(jsonb_build_object('provider', x.provider, 'state', x.state, 'until', x.until, \
        'retrying', x.state = 'wait' and x.until > now(), 'loginEnded', x.ended) order by x.provider) \
        from (select r.provider, case when bool_or(r.state = 'wait') then 'wait' when bool_or(r.state = 'expired') then 'expired' else 'done' end as state, \
                     max(r.expires_at) as until, bool_and(l.ended_at is not null) as ended \
                from mcp_login_revoke r join mcp_login l on l.id = r.login_id \
               where r.what = 'access' and (r.operator_id = $1::uuid or r.operator_id is null and exists (select 1 from mcp_login_handed h \
                       where h.operator_id = $1::uuid and h.login_id = r.login_id and h.token_no = r.token_no)) group by r.provider) x), '[]')) \
    else jsonb_build_object('unrevoked', exists (select 1 from mcp_login_revoke r where r.state = 'wait' and r.what = 'access' \
        and (r.operator_id = $1::uuid or r.operator_id is null and exists (select 1 from mcp_login_handed h \
             where h.operator_id = $1::uuid and h.login_id = r.login_id and h.token_no = r.token_no)))) end::text";

pub async fn device_view(
    c: &mut PgConnection,
    operator_id: &str,
    mine: bool,
) -> sqlx::Result<String> {
    sqlx::query_scalar(DEVICE_VIEW_SQL)
        .bind(operator_id)
        .bind(mine)
        .fetch_one(c)
        .await
}
