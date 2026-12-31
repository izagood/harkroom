//! 문지기 그림자(MO2a) — 배정(`agent_assignment`)만 보는 문지기 넷이 「허용 표(`agent_operator_allow`)로 판정했다면」 어땠을지 적는다.
//! **동작은 그대로다.** 판정은 요청·프레임 밖(`tokio::spawn`)에서 읽기만 하고, 갈린 것만 측정 줄([`KIND_GATE_SHADOW`])로 남긴다.
//!
//! | 문지기 | 지금 | 이 파일이 재는 것 |
//! |---|---|---|
//! | 인증 `auth.rs`(오퍼레이터 토큰 + 에이전트 머리) | 배정 없으면 `NotAssigned` | 거절된 (에이전트, 기기)가 허용 표에 유효하면 `would_allow` |
//! | 중계 `relay_link::db_assign_check` | 배정 없으면 러너를 허브에 안 붙임 | 같음 |
//! | 정의 재전송 `operator_assign::resync`(hello) | 배정된 에이전트만 `assign` | 허용만 된 에이전트 `would_allow` · 배정됐는데 허용에 없는 에이전트 `would_deny` |
//! | 깨움 `wake_deliver::deliver` | 배정된 기기에만 `wake` | 같음(깨움 행 × 받겠다고 밝힌 기기) |
//!
//! - 「허용 표에 유효」는 MO1 `device_allow::LIST_SQL` 의 `effective` 와 같은 술어다([`allowed!`]): 줄이 있고, 기기가 회수되지
//!   않았고, 개인 자격증명 에이전트면 기기 소유자가 에이전트 소유자와 같다.
//! - 인증·중계는 **거절된 쪽만** 본다(받아들인 요청마다 읽지 않는다). 허용 표는 배정을 포함하도록 맞춰지므로(`device_allow::sync`)
//!   받아들인 쪽의 `would_deny` 는 맞추기가 늦은 몇 초뿐이다 — 그것은 재전송·깨움 두 곳에서 잰다.
//! - 같은 열쇠는 [`NOTE_EVERY`](깨움은 [`WAKE_NOTE_EVERY`])에 한 번만 본다 — 거절된 러너가 되풀이해 물어도 읽기는 늘지 않는다.
//! - 켜짐: `HARKROOM_MULTI_DEVICE` 가 `shadow`(또는 `on`)이고 쓰기 풀에 [`GATE_SHADOW_PRIVILEGES`] 가 다 있을 때만 `main.rs` 가
//!   [`enable`] 한다. 꺼져 있으면 모든 부름이 아무것도 안 한다. 실패는 로그 한 줄뿐이다.
//!
//! **MO2b 켬(`HARKROOM_MULTI_DEVICE=on`)** — 네 문지기가 「배정 ∪ 허용 표에 유효」로 판정한다([`gate_on`]).
//! - 배정 길은 그대로 먼저 읽는다. 배정이 없을 때만 이 파일의 쓰기 풀(권한을 본 풀)로 허용 표를 읽는다([`admits`]) — 읽기가
//!   실패하면 받지 않되 「배정 없음」이라고 답하지도 않는다(인증은 5xx, 중계는 다시 확인).
//! - 정의 재전송은 배정 뒤에 허용만 된 에이전트를 더 보낸다([`extra_agents`]), 깨움은 [`PENDING_ON_SQL`]·[`ACK_ON_SQL`] 로 보낸다.
//! - 켜면 그림자 측정은 멈춘다(갈린 것이 곧 판정이다).
//! - `on` 을 원했는데 권한이 모자라면 `main.rs` 가 켜지 않고 크게 적는다 — 문지기는 배정만 본다(좁히는 쪽).
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 측정 종류 — `detail.gate`(`auth`·`relay`·`resync`·`wake`)·`detail.verdict`(`would_allow`·`would_deny`),
/// `detail.branch` 는 `<gate>.<verdict>`(요약이 이 칸으로 묶는다). `account_id` 는 에이전트, `ref_id` 는 기기.
pub const KIND_GATE_SHADOW: &str = "device.gate_shadow";
/// 같은 열쇠를 다시 보기까지의 간격.
pub const NOTE_EVERY: Duration = Duration::from_secs(60);
/// 깨움 행 하나는 보낼 후보인 동안(10분, `wake_deliver::MAX_AGE_MINUTES`) 한 번만 센다.
pub const WAKE_NOTE_EVERY: Duration = Duration::from_secs(600);
const NOTED_MAX: usize = 8192;

/// 이 판정이 읽는 것 — 쓰기는 없다(측정 줄은 `measure` 가 자기 권한으로 쓴다).
pub const GATE_SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_operator_allow", "SELECT"),
    ("agent_assignment", "SELECT"),
    ("operator", "SELECT"),
    ("agent_config", "SELECT"),
    ("account", "SELECT"),
    ("wake", "SELECT"),
];

/// 어느 문지기인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gate {
    Auth,
    Relay,
    Resync,
    Wake,
}

impl Gate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Relay => "relay",
            Self::Resync => "resync",
            Self::Wake => "wake",
        }
    }
}

/// (에이전트, 기기)가 허용 표에 유효한가 — SQL 조각. 두 인자는 SQL 식(`$1::uuid`·`w.account_id` 등)이다.
macro_rules! allowed {
    ($agent:literal, $op:literal) => {
        concat!(
            "exists (select 1 from agent_operator_allow gal \
               join operator gao on gao.id = gal.operator_id \
               left join agent_config gac on gac.account_id = gal.agent_id \
              where gal.agent_id = ",
            $agent,
            " and gal.operator_id = ",
            $op,
            " and gao.revoked_at is null \
                and (coalesce(gac.credential_scope, 'none') <> 'personal' \
                     or gac.owner_account_id = gao.owner_account_id) \
                and exists (select 1 from agent_assignment gas where gas.agent_id = gal.agent_id))"
        )
    };
}

/// 한 쌍(에이전트 `$1`, 기기 `$2`) — 살아 있는 에이전트인가 · 배정돼 있나 · 허용 표에 유효한가.
pub const PAIR_SQL: &str = concat!(
    "select exists (select 1 from account a where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null), \
            exists (select 1 from agent_assignment s where s.agent_id = $1::uuid and s.operator_id = $2::uuid), ",
    allowed!("$1::uuid", "$2::uuid")
);

/// 정의 재전송(기기 `$1`) — 「허용 표였다면」 보냈을 것과 안 보냈을 것. 지금 재전송과 같은 거르개(에이전트 계정·멈춤 요청 없음).
pub const RESYNC_SQL: &str = concat!(
    "select al.agent_id::text, 'would_allow' from agent_operator_allow al \
       join account ac on ac.id = al.agent_id and ac.kind = 'agent' and ac.disabled_at is null \
       left join agent_config c on c.account_id = al.agent_id \
      where al.operator_id = $1::uuid and c.stop_requested_at is null \
        and not exists (select 1 from agent_assignment s where s.agent_id = al.agent_id and s.operator_id = $1::uuid) \
        and ",
    allowed!("al.agent_id", "$1::uuid"),
    " union all \
     select a.agent_id::text, 'would_deny' from agent_assignment a \
       join account ac on ac.id = a.agent_id and ac.kind = 'agent' and ac.disabled_at is null \
       left join agent_config c on c.account_id = a.agent_id \
      where a.operator_id = $1::uuid and c.stop_requested_at is null \
        and not ",
    allowed!("a.agent_id", "$1::uuid")
);

/// 깨움(받겠다고 밝힌 기기 `$1`) — 지금 보낼 후보와 같은 거르개(`wake_deliver::PENDING_SQL`)로, 갈린 (깨움, 에이전트, 기기).
pub const WAKE_SQL: &str = concat!(
    "select w.id::text, w.account_id::text, o.id::text, 'would_allow' \
       from wake w cross join unnest($1::uuid[]) as o(id) \
      where w.state = 'pending' and w.channel_id is not null and w.thread_root_id is not null \
        and w.created_at > now() - interval '10 minutes' \
        and not exists (select 1 from agent_assignment s where s.agent_id = w.account_id and s.operator_id = o.id) \
        and ",
    allowed!("w.account_id", "o.id"),
    " union all \
     select w.id::text, w.account_id::text, a.operator_id::text, 'would_deny' \
       from wake w join agent_assignment a on a.agent_id = w.account_id \
      where w.state = 'pending' and w.channel_id is not null and w.thread_root_id is not null \
        and w.created_at > now() - interval '10 minutes' and a.operator_id = any($1::uuid[]) \
        and not ",
    allowed!("w.account_id", "a.operator_id"),
    " limit 200"
);

/// MO2b 켬 — 정의 재전송이 배정 말고 더 보낼 에이전트(기기 `$1`): 허용 표에 유효하고 배정은 아닌 것. 재전송과 같은 거르개.
pub const EXTRA_AGENTS_SQL: &str = concat!(
    "select al.agent_id::text from agent_operator_allow al \
       join account ac on ac.id = al.agent_id and ac.kind = 'agent' and ac.deleted_at is null and ac.disabled_at is null \
       left join agent_config c on c.account_id = al.agent_id \
      where al.operator_id = $1::uuid and c.stop_requested_at is null \
        and not exists (select 1 from agent_assignment s where s.agent_id = al.agent_id and s.operator_id = $1::uuid) \
        and ",
    allowed!("al.agent_id", "$1::uuid"),
    " order by al.added_at, al.agent_id"
);

/// MO2b 켬 — 깨움을 보낼 후보: 배정된 기기 ∪ 허용 표에 유효한 기기(받겠다고 밝힌 `$1` 중). 칸·거르개·순서는
/// `wake_deliver::PENDING_SQL` 과 같다.
pub const PENDING_ON_SQL: &str = concat!(
    "select w.id::text, w.account_id::text, w.message_id::text, w.channel_id::text, \
            w.thread_root_id::text, w.work_id::text, w.reason, o.id::text \
       from wake w cross join unnest($1::uuid[]) as o(id) \
      where w.state = 'pending' \
        and w.channel_id is not null and w.thread_root_id is not null \
        and w.created_at > now() - interval '10 minutes' \
        and (exists (select 1 from agent_assignment s where s.agent_id = w.account_id and s.operator_id = o.id) \
             or ",
    allowed!("w.account_id", "o.id"),
    ") order by w.created_at, w.id limit 200"
);

/// MO2b 켬 — ack: 그 기기(`$2`)가 배정됐거나 허용 표에 유효할 때만 `delivered` 로.
pub const ACK_ON_SQL: &str = concat!(
    "update wake w set state = 'delivered' \
      where w.id = $1::uuid and w.state = 'pending' \
        and (exists (select 1 from agent_assignment s where s.agent_id = w.account_id and s.operator_id = $2::uuid) \
             or ",
    allowed!("w.account_id", "$2::uuid"),
    ")"
);

/// MO2b 켬 — 기기에 묶인 비밀 부여 중 그 기기가 지금 배정이 아닌 것(켜는 순간 새로 살아나는 몫, security n2). 세기만 한다.
pub const BOUND_OFF_ASSIGNMENT_SQL: &str = "select count(*) from secret_grant g \
      where g.operator_id is not null \
        and not exists (select 1 from agent_assignment s where s.agent_id = g.agent_id and s.operator_id = g.operator_id)";

/// 켤 때 더 필요한 권한 — 깨움 ack(`wake` UPDATE)는 `wake_deliver` 가 이미 본다. 부여 세기는 [`BOUND_OFF_ASSIGNMENT_SQL`].
pub const GATE_ON_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.operator_id", "SELECT"),
];

/// 스위치 글자 → 문지기를 허용 표로 켜는가(순수). `on` 만 켠다 — `shadow` 는 재기만 한다.
pub fn parse_on(raw: Option<&str>) -> bool {
    raw.map(|v| v.trim().eq_ignore_ascii_case("on"))
        .unwrap_or(false)
}

pub fn on_from_env() -> bool {
    parse_on(crate::env_once::get(&crate::env_once::MULTI_DEVICE))
}

static POOL: OnceLock<PgPool> = OnceLock::new();
static GATE_ON: OnceLock<()> = OnceLock::new();

/// 켠다(프로세스에 한 번). `gate_on` 이면 네 문지기가 허용 표로 판정하고(MO2b), 아니면 재기만 한다(MO2a).
pub fn enable(pool: PgPool, gate_on: bool) {
    if POOL.set(pool).is_ok() && gate_on {
        let _ = GATE_ON.set(());
    }
}

/// 그림자가 재고 있나(켬이면 재지 않는다 — 갈린 것이 곧 판정이다).
pub fn on() -> bool {
    POOL.get().is_some() && GATE_ON.get().is_none()
}

/// MO2b — 문지기가 허용 표로 판정하나.
pub fn gate_on() -> bool {
    POOL.get().is_some() && GATE_ON.get().is_some()
}

/// MO2b 켬일 때의 풀(권한을 본 쓰기 풀). 켜지지 않았으면 `None`.
pub fn gate_pool() -> Option<&'static PgPool> {
    if gate_on() { POOL.get() } else { None }
}

/// MO2b — 배정이 없는 (에이전트, 기기)를 허용 표로 받아들이는가. 켜져 있지 않으면 `false`(배정만 본다).
/// `Err` 는 「읽지 못함」이다 — **받아들이면 안 되고, 「배정 없음」으로 답해도 안 된다.** 러너는 403 을 받으면 도는 턴째로
/// 끝나므로, DB 연결을 잠깐 못 얻은 것을 거절로 바꾸면 턴이 끊기고 두 번 돈다.
pub async fn admits(agent: &str, operator: &str) -> sqlx::Result<bool> {
    let Some(pool) = gate_pool() else {
        return Ok(false);
    };
    if !is_uuid(agent) || !is_uuid(operator) {
        return Ok(false);
    }
    match sqlx::query_as::<_, (bool, bool, bool)>(PAIR_SQL)
        .bind(agent)
        .bind(operator)
        .fetch_one(pool)
        .await
    {
        Ok((live, _, allowed)) => Ok(live && allowed),
        Err(e) => {
            log_err("gate", &e);
            Err(e)
        }
    }
}

/// MO5(security m2) — 그 에이전트의 허용 줄이 있는 기기 전부(회수 여부와 무관, 거두기 대상). 켜져 있지 않으면 빈 목록.
pub const ALLOWED_DEVICES_SQL: &str = "select operator_id::text from agent_operator_allow where agent_id = $1::uuid order by operator_id";

pub async fn allowed_devices(agent: &str) -> sqlx::Result<Vec<String>> {
    let Some(pool) = gate_pool() else {
        return Ok(vec![]);
    };
    if !is_uuid(agent) {
        return Ok(vec![]);
    }
    if let Some(reach) = super::run_device::reach_now(agent).await? {
        return Ok(reach);
    }
    sqlx::query_scalar(ALLOWED_DEVICES_SQL)
        .bind(agent)
        .fetch_all(pool)
        .await
}

/// MO5 — 그 에이전트(`$1`)가 배정 말고 더 돌 수 있는 기기: 허용 표에 유효하고 배정은 아닌 것. 먼저 더한 순.
pub const EXTRA_DEVICES_SQL: &str = concat!(
    "select al.operator_id::text from agent_operator_allow al \
      where al.agent_id = $1::uuid \
        and not exists (select 1 from agent_assignment s where s.agent_id = al.agent_id and s.operator_id = al.operator_id) \
        and ",
    allowed!("al.agent_id", "al.operator_id"),
    " order by al.added_at, al.operator_id"
);

/// MO5 — 배정 말고 더 돌 수 있는 기기. 켜져 있지 않으면 빈 목록(배정만 본다).
pub async fn extra_devices(agent: &str) -> sqlx::Result<Vec<String>> {
    let Some(pool) = gate_pool() else {
        return Ok(vec![]);
    };
    if !is_uuid(agent) {
        return Ok(vec![]);
    }
    sqlx::query_scalar(EXTRA_DEVICES_SQL)
        .bind(agent)
        .fetch_all(pool)
        .await
}

/// [`extra_devices`] 를 정의 보내기 차례 안에서 — 읽기에 시한이 있다([`super::agent_disable::read_tx`]).
pub(super) async fn extra_devices_in_turn(agent: &str) -> sqlx::Result<Vec<String>> {
    let Some(pool) = gate_pool() else {
        return Ok(vec![]);
    };
    if !is_uuid(agent) {
        return Ok(vec![]);
    }
    let mut tx = super::agent_disable::read_tx(pool).await?;
    let out = sqlx::query_scalar(EXTRA_DEVICES_SQL)
        .bind(agent)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(out)
}

/// [`EXTRA_DEVICES_SQL`] 을 에이전트 여럿(`$1`)에 한 번에 — (에이전트, 기기).
pub const EXTRA_DEVICES_MANY_SQL: &str = concat!(
    "select al.agent_id::text, al.operator_id::text from agent_operator_allow al \
      where al.agent_id = any($1::uuid[]) \
        and not exists (select 1 from agent_assignment s where s.agent_id = al.agent_id and s.operator_id = al.operator_id) \
        and ",
    allowed!("al.agent_id", "al.operator_id"),
    " order by al.agent_id, al.added_at, al.operator_id"
);

/// [`extra_devices`] 를 목록 화면용으로 한 번에 읽는다. 켜져 있지 않으면 빈 목록.
pub async fn extra_devices_many(agents: &[String]) -> sqlx::Result<Vec<(String, String)>> {
    let Some(pool) = gate_pool() else {
        return Ok(vec![]);
    };
    sqlx::query_as(EXTRA_DEVICES_MANY_SQL)
        .bind(agents)
        .fetch_all(pool)
        .await
}

/// MO5 — 그 에이전트의 턴을 받을 수 있는 기기 전부: 배정된 기기(있으면 맨 앞) 다음에 [`extra_devices`].
/// 멈춤·재시작·모델 목록·머지 줄·stale 이 「배정 기기 하나」 대신 이것을 본다. 꺼져 있으면 배정 하나뿐이다.
pub async fn devices_for(pool: &PgPool, agent: &str) -> sqlx::Result<Vec<String>> {
    let assigned = assigned_device(pool, agent).await?;
    let devices = match super::run_device::devices_now(&[agent.to_owned()]).await? {
        Some(rows) => by_lines(assigned, rows),
        None => assigned_first(assigned, extra_devices(agent).await?),
    };
    Ok(devices.into_iter().map(|(d, _)| d).collect())
}

/// [`devices_for`] 를 정의 보내기 차례 안에서 — 읽기에 시한이 있다([`super::agent_disable::read_tx`]).
/// 기기마다 「배정이 아닌 기기인가」를 붙인다 — 정의에 풀 표지를 달지 가른다.
pub(super) async fn targets_in_turn(
    pool: &PgPool,
    agent: &str,
) -> sqlx::Result<Vec<(String, bool)>> {
    let mut tx = super::agent_disable::read_tx(pool).await?;
    let assigned = assigned_device(&mut *tx, agent).await?;
    tx.commit().await?;
    Ok(match super::run_device::devices_in_turn(agent).await? {
        Some(rows) => by_lines(assigned, rows),
        None => assigned_first(assigned, extra_devices_in_turn(agent).await?),
    })
}

async fn assigned_device(
    db: impl sqlx::PgExecutor<'_>,
    agent: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("select operator_id::text from agent_assignment where agent_id = $1::uuid")
        .bind(agent)
        .fetch_optional(db)
        .await
}

/// 도는 기기를 줄에서 정하면([`super::run_device`]) 줄에서 셈한 기기뿐이다. 배정 기기라도 셈에 없으면 빠진다.
fn by_lines(assigned: Option<String>, rows: Vec<(String, String)>) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = rows
        .into_iter()
        .map(|(_, d)| {
            let extra = assigned.as_ref() != Some(&d);
            (d, extra)
        })
        .collect();
    out.sort_by_key(|(_, extra)| *extra);
    out
}

fn assigned_first(assigned: Option<String>, extra: Vec<String>) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = assigned.into_iter().map(|d| (d, false)).collect();
    for op in extra {
        if !out.iter().any(|(d, _)| *d == op) {
            out.push((op, true));
        }
    }
    out
}

/// MO2b — 정의 재전송이 배정 말고 더 보낼 에이전트. 켜져 있지 않으면 빈 목록. 정의 보내기 차례 안에서 읽는다(시한이 있다).
pub async fn extra_agents(operator: &str) -> sqlx::Result<Vec<String>> {
    let Some(pool) = gate_pool() else {
        return Ok(vec![]);
    };
    if !is_uuid(operator) {
        return Ok(vec![]);
    }
    let mut tx = super::agent_disable::read_tx(pool).await?;
    let out = sqlx::query_scalar(EXTRA_AGENTS_SQL)
        .bind(operator)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(out)
}

/// 이 에이전트들(`$2`) 가운데 이 기기(`$1`)에 배정된 것.
const ASSIGNED_AMONG_SQL: &str = "select agent_id::text from agent_assignment \
      where operator_id = $1::uuid and agent_id = any($2::uuid[])";

/// 이 에이전트들(`$2`) 가운데 이 기기(`$1`)가 허용 표에 유효한 것.
pub const ALLOWED_AMONG_SQL: &str = concat!(
    "select x.id::text from unnest($2::uuid[]) as x(id) where ",
    allowed!("x.id", "$1::uuid")
);

/// 이 에이전트들 가운데 아직 이 기기에서 돌 수 있는 것(배정 ∪ 유효한 허용). 쉬는지·꺼졌는지는 보지 않는다.
/// 정의 보내기 차례 안에서 읽는다 — 읽기마다 시한이 있다([`super::agent_disable::read_tx`]).
pub async fn still_on(
    pool: &PgPool,
    operator: &str,
    agents: &[String],
) -> sqlx::Result<Vec<String>> {
    if agents.is_empty() {
        return Ok(vec![]);
    }
    if let Some(runs) = super::run_device::agents_now(operator).await? {
        return Ok(runs.into_iter().filter(|a| agents.contains(a)).collect());
    }
    let mut tx = super::agent_disable::read_tx(pool).await?;
    let mut out: Vec<String> = sqlx::query_scalar(ASSIGNED_AMONG_SQL)
        .bind(operator)
        .bind(agents)
        .fetch_all(&mut *tx)
        .await?;
    // 다른 풀의 연결을 얻기 전에 이 연결을 돌려준다.
    tx.commit().await?;
    if let Some(gate) = gate_pool() {
        let mut tx = super::agent_disable::read_tx(gate).await?;
        let more: Vec<String> = sqlx::query_scalar(ALLOWED_AMONG_SQL)
            .bind(operator)
            .bind(agents)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        out.extend(more);
    }
    Ok(out)
}

/// 한 쌍의 판정(순수). 에이전트가 없으면 적지 않는다(허용 표로 판정해도 거절이다).
pub fn verdict(agent_live: bool, assigned: bool, allowed: bool) -> Option<&'static str> {
    match (agent_live, assigned, allowed) {
        (false, _, _) => None,
        (true, false, true) => Some("would_allow"),
        (true, true, false) => Some("would_deny"),
        _ => None,
    }
}

/// 측정 줄 하나(순수).
pub fn event(
    gate: Gate,
    verdict: &str,
    agent: &str,
    operator: &str,
    wake: Option<&str>,
) -> super::measure::Event {
    let mut detail = json!({
        "gate": gate.as_str(),
        "verdict": verdict,
        "branch": format!("{}.{verdict}", gate.as_str()),
    });
    if let Some(w) = wake {
        detail["wakeId"] = json!(w);
    }
    super::measure::Event {
        kind: KIND_GATE_SHADOW,
        account_id: Some(agent.to_owned()),
        channel_id: None,
        thread_root_id: None,
        ref_id: Some(operator.to_owned()),
        value: None,
        detail: Some(detail),
    }
}

/// (문지기, 에이전트·깨움, 기기).
type Key = (Gate, String, String);
static NOTED: Mutex<Option<HashMap<Key, Instant>>> = Mutex::new(None);

fn due(key: Key, every: Duration, now: Instant) -> bool {
    let Ok(mut g) = NOTED.lock() else {
        return false;
    };
    let map = g.get_or_insert_with(HashMap::new);
    if map
        .get(&key)
        .is_some_and(|at| now.duration_since(*at) < every)
    {
        return false;
    }
    if map.len() >= NOTED_MAX {
        map.clear();
    }
    map.insert(key, now);
    true
}

fn is_uuid(s: &str) -> bool {
    super::wake_deliver::is_uuid_shaped(s)
}

fn log_err(what: &str, err: &sqlx::Error) {
    eprintln!(
        "core: gate shadow {what} read failed: {}",
        crate::db_trace::kind(err)
    );
}

/// 한 쌍을 읽고 판정한다 — 쓰지 않는다.
pub async fn judge_pair(
    pool: &PgPool,
    agent: &str,
    operator: &str,
) -> sqlx::Result<Option<&'static str>> {
    let (live, assigned, allowed): (bool, bool, bool) = sqlx::query_as(PAIR_SQL)
        .bind(agent)
        .bind(operator)
        .fetch_one(pool)
        .await?;
    Ok(verdict(live, assigned, allowed))
}

/// 인증·중계가 (에이전트, 기기)를 **거절한** 뒤 부른다 — 기다리지 않는다.
pub fn note_refused(gate: Gate, agent: &str, operator: &str) {
    if !on() {
        return;
    }
    let Some(pool) = POOL.get() else { return };
    if !is_uuid(agent) || !is_uuid(operator) {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !due(
        (gate, agent.to_owned(), operator.to_owned()),
        NOTE_EVERY,
        Instant::now(),
    ) {
        return;
    }
    let (agent, operator) = (agent.to_owned(), operator.to_owned());
    rt.spawn(async move {
        match judge_pair(pool, &agent, &operator).await {
            Ok(Some(v)) => super::measure::record(event(gate, v, &agent, &operator, None)),
            Ok(None) => {}
            Err(e) => log_err(gate.as_str(), &e),
        }
    });
}

/// 정의 재전송 한 번 — 「허용 표였다면」 갈린 에이전트들. 쓰지 않는다.
pub async fn judge_resync(pool: &PgPool, operator: &str) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(RESYNC_SQL)
        .bind(operator)
        .fetch_all(pool)
        .await
}

/// hello 에 대한 재전송을 마친 뒤 부른다 — 기다리지 않는다.
pub fn note_resync(operator: &str) {
    if !on() {
        return;
    }
    let Some(pool) = POOL.get() else { return };
    if !is_uuid(operator) {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let operator = operator.to_owned();
    rt.spawn(async move {
        match judge_resync(pool, &operator).await {
            Ok(rows) => {
                let now = Instant::now();
                for (agent, v) in rows {
                    if due(
                        (Gate::Resync, agent.clone(), operator.clone()),
                        NOTE_EVERY,
                        now,
                    ) {
                        super::measure::record(event(Gate::Resync, &v, &agent, &operator, None));
                    }
                }
            }
            Err(e) => log_err("resync", &e),
        }
    });
}

/// 깨움 한 번 훑기 — 갈린 (깨움, 에이전트, 기기, 판정). 쓰지 않는다.
pub async fn judge_wakes(
    pool: &PgPool,
    operators: &[String],
) -> sqlx::Result<Vec<(String, String, String, String)>> {
    if operators.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(WAKE_SQL)
        .bind(operators)
        .fetch_all(pool)
        .await
}

/// 깨움 일꾼이 한 번 훑은 뒤 부른다(그 일꾼 안에서 기다린다 — 일꾼은 요청 밖이다). 꺼져 있으면 아무것도 안 한다.
pub async fn note_wakes(operators: &[String]) {
    if !on() {
        return;
    }
    let Some(pool) = POOL.get() else { return };
    match judge_wakes(pool, operators).await {
        Ok(rows) => {
            let now = Instant::now();
            for (wake, agent, operator, v) in rows {
                if due(
                    (Gate::Wake, wake.clone(), operator.clone()),
                    WAKE_NOTE_EVERY,
                    now,
                ) {
                    super::measure::record(event(Gate::Wake, &v, &agent, &operator, Some(&wake)));
                }
            }
        }
        Err(e) => log_err("wake", &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdict_only_where_the_tables_disagree() {
        assert_eq!(verdict(true, false, true), Some("would_allow"));
        assert_eq!(verdict(true, true, false), Some("would_deny"));
        assert_eq!(verdict(true, true, true), None);
        assert_eq!(verdict(true, false, false), None);
        // 없는 에이전트는 허용 표로 판정해도 거절이다.
        assert_eq!(verdict(false, false, true), None);
    }

    #[test]
    fn sql_only_reads() {
        for sql in [PAIR_SQL, RESYNC_SQL, WAKE_SQL] {
            let low = sql.to_ascii_lowercase();
            assert!(low.starts_with("select "), "{sql}");
            for w in ["insert ", "update ", "delete "] {
                assert!(!low.contains(w), "{sql}");
            }
        }
        assert!(GATE_SHADOW_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }

    #[test]
    fn allowed_predicate_matches_mo1_effective() {
        let s = allowed!("$1::uuid", "$2::uuid");
        assert!(s.contains("gao.revoked_at is null"));
        assert!(s.contains("<> 'personal'"));
        assert!(s.contains("gac.owner_account_id = gao.owner_account_id"));
        // MO1 의 `effective` 와 같은 두 조건.
        let mo1 = super::super::device_allow::LIST_SQL;
        assert!(mo1.contains("o.revoked_at is null"));
        assert!(mo1.contains("c.owner_account_id = o.owner_account_id"));
    }

    #[test]
    fn wake_sql_keeps_the_delivery_filters() {
        let d = super::super::wake_deliver::PENDING_SQL;
        for f in [
            "w.state = 'pending'",
            "w.channel_id is not null and w.thread_root_id is not null",
            "w.created_at > now() - interval '10 minutes'",
        ] {
            assert!(d.contains(f), "{f}");
            assert_eq!(WAKE_SQL.matches(f).count(), 2, "{f}");
        }
        assert_eq!(
            WAKE_NOTE_EVERY.as_secs(),
            super::super::wake_deliver::MAX_AGE_MINUTES as u64 * 60
        );
    }

    #[test]
    fn event_shape() {
        let e = event(Gate::Wake, "would_allow", "ag", "op", Some("wk"));
        assert_eq!(e.kind, KIND_GATE_SHADOW);
        assert_eq!(e.account_id.as_deref(), Some("ag"));
        assert_eq!(e.ref_id.as_deref(), Some("op"));
        let d = e.detail.unwrap();
        assert_eq!(d["gate"], "wake");
        assert_eq!(d["verdict"], "would_allow");
        assert_eq!(d["branch"], "wake.would_allow");
        assert_eq!(d["wakeId"], "wk");
        assert!(
            event(Gate::Auth, "would_allow", "a", "o", None)
                .detail
                .unwrap()
                .get("wakeId")
                .is_none()
        );
    }

    #[test]
    fn on_only_for_the_word_on() {
        assert!(parse_on(Some("on")));
        assert!(parse_on(Some(" ON ")));
        for raw in [
            None,
            Some(""),
            Some("shadow"),
            Some("off"),
            Some("1"),
            Some("true"),
        ] {
            assert!(!parse_on(raw), "{raw:?}");
        }
    }

    #[test]
    fn on_sqls_keep_the_assignment_and_the_mo1_predicate() {
        for sql in [
            EXTRA_AGENTS_SQL,
            EXTRA_DEVICES_SQL,
            PENDING_ON_SQL,
            BOUND_OFF_ASSIGNMENT_SQL,
            ALLOWED_AMONG_SQL,
        ] {
            let low = sql.to_ascii_lowercase();
            assert!(low.starts_with("select "), "{sql}");
            for w in ["insert ", "update ", "delete "] {
                assert!(!low.contains(w), "{sql}");
            }
        }
        for sql in [
            EXTRA_AGENTS_SQL,
            EXTRA_DEVICES_SQL,
            PENDING_ON_SQL,
            ACK_ON_SQL,
            ALLOWED_AMONG_SQL,
        ] {
            assert!(sql.contains("gao.revoked_at is null"), "{sql}");
            assert!(
                sql.contains("gac.owner_account_id = gao.owner_account_id"),
                "{sql}"
            );
        }
        // 깨움 후보는 지금 보내는 길과 같은 칸·거르개·상한이다.
        let d = super::super::wake_deliver::PENDING_SQL;
        for f in [
            "w.state = 'pending'",
            "w.channel_id is not null and w.thread_root_id is not null",
            "w.created_at > now() - interval '10 minutes'",
            "order by w.created_at, w.id limit 200",
            "w.thread_root_id::text, w.work_id::text, w.reason",
        ] {
            assert!(d.contains(f), "{f}");
            assert!(PENDING_ON_SQL.contains(f), "{f}");
        }
        // 배정된 기기는 켜도 그대로 받는다(배정 ⊂ 받는 쪽).
        assert!(PENDING_ON_SQL.contains(
            "from agent_assignment s where s.agent_id = w.account_id and s.operator_id = o.id"
        ));
        assert!(ACK_ON_SQL.contains("s.operator_id = $2::uuid"));
        assert!(ACK_ON_SQL.contains("w.state = 'pending'"));
        // MO5(security m1): 배정이 하나도 없는 에이전트는 허용 줄이 남아도 유효하지 않다.
        for sql in [
            PAIR_SQL,
            EXTRA_AGENTS_SQL,
            EXTRA_DEVICES_SQL,
            PENDING_ON_SQL,
            ACK_ON_SQL,
        ] {
            assert!(
                sql.contains(
                    "exists (select 1 from agent_assignment gas where gas.agent_id = gal.agent_id)"
                ),
                "{sql}"
            );
        }
        assert!(
            ALLOWED_DEVICES_SQL
                .to_ascii_lowercase()
                .starts_with("select ")
        );
    }

    #[tokio::test]
    async fn off_admits_nothing() {
        assert!(!gate_on());
        assert!(gate_pool().is_none());
        assert!(
            !admits(
                "00000000-0000-0000-0000-000000000001",
                "00000000-0000-0000-0000-000000000002"
            )
            .await
            .unwrap()
        );
        assert!(
            extra_agents("00000000-0000-0000-0000-000000000002")
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn off_is_a_no_op() {
        note_refused(Gate::Auth, "a", "o");
        note_resync("o");
    }

    #[test]
    fn a_key_is_judged_once_per_interval() {
        let key = || (Gate::Relay, "gs-a".to_owned(), "gs-o".to_owned());
        let t0 = Instant::now();
        assert!(due(key(), NOTE_EVERY, t0));
        assert!(!due(key(), NOTE_EVERY, t0 + Duration::from_secs(1)));
        assert!(due(key(), NOTE_EVERY, t0 + NOTE_EVERY));
        // 다른 문지기는 다른 열쇠다.
        assert!(due(
            (Gate::Auth, "gs-a".to_owned(), "gs-o".to_owned()),
            NOTE_EVERY,
            t0
        ));
    }
}
