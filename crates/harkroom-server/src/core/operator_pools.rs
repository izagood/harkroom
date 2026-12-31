//! CR4 — 오퍼레이터가 hello 에 실어 올린 계정 풀 **이름**을 실행 자격 줄(`exec_credential` 의 `pool` 줄)로 세운다.
//!
//! 「쓸 자격」 화면의 구독 풀 묶음은 `pool` 줄을 그대로 그린다. 지금까지 그 줄은 오퍼레이터 주인이 손으로 만들어야 했다.
//! 이제 오퍼레이터가 붙을 때 `accountPools`(하네스 → 풀 이름 목록)를 올리면 아직 줄이 없는 (오퍼레이터, 하네스, 이름)마다
//! 한 줄을 세운다. 붙어 있는 동안 풀이 바뀌면 오퍼레이터가 `account.pools` 프레임으로 다시 올린다 — 다시 붙지 않아도 새 풀의
//! 줄이 선다. 받는 법·상한은 hello 와 같고, 한 오퍼레이터의 다시 올림은 [`REREPORT_MIN_GAP`] 안에 하나만 본다.
//!
//! - **받는 것은 이름뿐이다.** 하네스는 [`POOL_ANSWER_HARNESSES`] 에 있는 글자만, 이름은 [`pool_name_ok`] 인 것만 받는다.
//!   그 밖의 칸·모양은 버린다. 하네스마다 [`MAX_REPORTED_POOLS`] 개까지만 본다.
//! - **서버가 풀 자격을 답할 수 있는 하네스만 세운다.** 답하지 못하는 하네스의 줄을 세우면 고를 수는 있는데 돌지 않는 줄이 된다.
//! - 줄 이름은 서버가 짓는다(`<하네스> pool <6자>`). 줄 이름은 채널 멤버에게 보이므로 **풀 이름을 넣지 않는다** — 풀 이름과
//!   오퍼레이터 id 는 지금처럼 그 오퍼레이터의 주인·관리자에게만 나간다([`super::exec_credential`]).
//! - 오퍼레이터는 **제 줄만** 세운다: 줄의 `operator_id` 는 인증된 연결의 오퍼레이터 id 이고, 폐기된 오퍼레이터에는 세우지 않는다.
//!   만든 사람은 그 오퍼레이터의 주인으로 적는다. 한 오퍼레이터의 풀 줄은 [`MAX_OPERATOR_POOL_ROWS`] 개까지다.
//! - **목록에서 빠진 것만으로는 지우지 않는다.** 잠시 못 읽은 것일 수 있고, 지우면 허용 목록에서도 같이 빠져 에이전트가 막힌다.
//!   도는 기기를 줄에서 정하면 끝까지 읽은 목록에서 빠진 풀을 「지금 없음」으로 적고, 다시 올라오면 되살린다([`PRESENCE_ABSENT_SQL`]).
//!   기기에 없는 풀은 턴 길에서 오퍼레이터가 받지 않는다(`combo_pool_unknown`).
//! - **사람이 기기에서 지운 풀**은 오퍼레이터가 `accountPoolsRemoved` 에 따로 싣는다([`forget_removed`]). 그 기기의 있음 줄을 거두고,
//!   폐기되지 않은 다른 기기에 하나도 남지 않을 때만 풀 줄을 지운다(에이전트 할당이 같이 빠진다). 꺼져 있는 기기도 있는 것으로 센다.
//! - 옛 오퍼레이터는 `accountPools` 를 싣지 않는다 — 아무 줄도 세우지 않는다(손으로 만든 줄은 그대로다).
//! - **턴마다 풀 계정을 돌릴 줄 아는 하네스만 받는다(C2).** claude-code 는 옛 기기도 받는다([`LEGACY_POOL_TURN_HARNESSES`]).
//!   그 밖(codex)은 hello `poolHarnesses` 에 그 하네스를 실은 기기의 보고만 받는다 — 옛 기기는 codex 풀 이름을 올려도(CR4 부터
//!   올렸다) 그 턴을 풀 계정으로 돌리지 못하므로 그 기기에는 codex 풀 줄도 「있음」도 세우지 않는다. `account.pools` 다시 올림에는
//!   그 칸이 없으니 그 연결의 마지막 hello 값을 쓴다.
//! - 로그에 풀 이름을 적지 않는다.
use super::agent_exec_credential::POOL_ANSWER_HARNESSES;
use super::exec_credential::pool_name_ok;
use super::operator_hub::{Frame, OperatorHub};
use crate::write::{AuditEntry, record_audit};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// 풀 이름을 싣는 프레임 — 붙을 때의 `hello` 와, 붙어 있는 동안 바뀌었을 때의 `account.pools`. 둘 다 `accountPools` 칸을 읽는다.
pub fn is_pool_report(frame: &Map<String, Value>) -> bool {
    matches!(
        frame.get("type").and_then(Value::as_str),
        Some("hello" | "account.pools")
    )
}

/// 한 오퍼레이터의 `account.pools` 를 이 간격 안에서는 하나만 본다(hello 는 늘 본다).
pub const REREPORT_MIN_GAP: Duration = Duration::from_secs(10);

/// 다시 올림을 볼지 — 앞에 본 때에서 [`REREPORT_MIN_GAP`] 이 지났거나 처음이면 보고, 본 때를 적는다.
fn rereport_due(seen: &mut HashMap<String, Instant>, operator_id: &str, now: Instant) -> bool {
    if seen
        .get(operator_id)
        .is_some_and(|t| now.saturating_duration_since(*t) < REREPORT_MIN_GAP)
    {
        return false;
    }
    // 표가 자라지 않게 — 오래된 것은 버린다.
    if seen.len() >= 4096 {
        seen.retain(|_, t| now.saturating_duration_since(*t) < REREPORT_MIN_GAP);
    }
    seen.insert(operator_id.to_owned(), now);
    true
}

/// 연결의 hello `poolHarnesses` 를 적는다(없으면 지운다 — 옛 기기로 다시 붙었다). 표가 자라지 않게 상한을 넘으면 비운다 —
/// 비워진 연결은 다음 hello 까지 옛 기본(claude-code)만 받는다(넓어지지 않는 쪽).
pub(super) fn remember_caps(
    caps: &mut HashMap<String, Vec<&'static str>>,
    operator_id: &str,
    reported: Option<Vec<&'static str>>,
) {
    match reported {
        Some(r) => {
            if caps.len() >= 4096 && !caps.contains_key(operator_id) {
                caps.clear();
            }
            caps.insert(operator_id.to_owned(), r);
        }
        None => {
            caps.remove(operator_id);
        }
    }
}

/// 이 일꾼이 쓰는 권한 — 전부 실행 자격 줄 관리 길(CR1)이 이미 쓰는 것이다(새 GRANT 없음).
pub const POOL_REPORT_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential", "SELECT"),
    ("exec_credential", "INSERT"),
    ("operator.id", "SELECT"),
    ("operator.owner_account_id", "SELECT"),
    ("operator.revoked_at", "SELECT"),
    ("audit_log", "INSERT"),
];

/// hello 한 번에 하네스마다 보는 이름 수(오퍼레이터 `harkroom_accounts::MAX_REPORTED_POOLS` 와 같다).
pub const MAX_REPORTED_POOLS: usize = 16;

/// 한 오퍼레이터가 가질 수 있는 풀 줄 수 — 이름을 바꿔 가며 올려도 표가 이 이상 자라지 않는다.
pub const MAX_OPERATOR_POOL_ROWS: i64 = 64;

/// 줄 하나 세우기. `$1` = 오퍼레이터, `$2` = 하네스, `$3` = 풀 이름, `$4` = 그 오퍼레이터의 풀 줄 상한.
/// 이미 있는 (오퍼레이터, 하네스, 이름)이거나 지은 줄 이름이 겹치면 아무것도 하지 않는다(다음 hello 가 다시 본다).
pub const REPORT_INSERT_SQL: &str = "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name, created_by) \
     select $2::text || ' pool ' || substr(md5(gen_random_uuid()::text), 1, 6), 'pool', array[$2::text], o.id, $2::text, $3::text, o.owner_account_id \
       from operator o \
      where o.id = $1::uuid and o.revoked_at is null \
        and not exists (select 1 from exec_credential c \
                         where c.kind = 'pool' and c.owner_account_id = o.owner_account_id and c.pool_harness = $2::text and c.pool_name = $3::text) \
        and (select count(*) from exec_credential c where c.kind = 'pool' and c.operator_id = o.id) < $4::bigint \
     on conflict do nothing \
     returning id::text";

/// X6a — [`REPORT_INSERT_SQL`] 의 단계 고르기(`CRED_TIER=on`) 판. 바인드 같음. 다른 것은 상한 하나: 「이 기기에 **있는** 풀 줄 수」
/// (`credential_presence`)도 센다. 새 줄의 `operator_id` 는 계속 이 기기로 채운다 — 비우면 스위치를 다시 끌 때 그 줄을 옛 고르기가
/// 못 쓴다. 비우기는 X6b.
///
/// 상한은 **두 셈 모두**(옛 셈 `c.operator_id` ∧ 있음 셈)다 — 있음 줄 쓰기([`PRESENCE_UPSERT_SQL`])는 실패를 삼키고 그 쓰기 권한은
/// 켜기 문지기에 없어서, 있음 셈만 걸면 쓰기가 막힌 DB 에서 셈이 늘 0 이 되어 이름을 바꿔 올릴 때마다 줄이 쌓인다(security X6a 막음 1).
/// 옛 셈이 같이 있으니 off 판보다 넓어지지 않는다.
pub const REPORT_INSERT_TIER_SQL: &str = "insert into exec_credential (name, kind, harnesses, operator_id, pool_harness, pool_name, created_by) \
     select $2::text || ' pool ' || substr(md5(gen_random_uuid()::text), 1, 6), 'pool', array[$2::text], o.id, $2::text, $3::text, o.owner_account_id \
       from operator o \
      where o.id = $1::uuid and o.revoked_at is null \
        and not exists (select 1 from exec_credential c \
                         where c.kind = 'pool' and c.owner_account_id = o.owner_account_id and c.pool_harness = $2::text and c.pool_name = $3::text) \
        and (select count(*) from exec_credential c where c.kind = 'pool' and c.operator_id = o.id) < $4::bigint \
        and (select count(*) from credential_presence p join exec_credential c on c.id = p.credential_id and c.kind = 'pool' \
              where p.operator_id = o.id) < $4::bigint \
     on conflict do nothing \
     returning id::text";

/// 있음 줄 하나 세우기(X1·X2) — `$1` = 오퍼레이터, `$2` = 하네스, `$3` = 풀 이름, `$4` = 쓸 수 있는 계정 수, `$5` = 용량(둘 다
/// 서버가 자른 값, 옛 오퍼레이터면 null). 그 기기 주인의 풀 줄에만 선다(풀 정체 = 주인·하네스·이름). 다른 주인의 같은 이름 풀에는
/// 서지 않는다 — 기기는 제 주인 줄만 「있음」으로 만든다. 다시 올리면 수와 본 때를 이번 보고로 갈아 끼운다.
pub const PRESENCE_UPSERT_SQL: &str = "insert into credential_presence (credential_id, operator_id, usable, capacity) \
     select c.id, o.id, $4::int, $5::int from operator o \
       join exec_credential c on c.kind = 'pool' and c.owner_account_id = o.owner_account_id \
                             and c.pool_harness = $2::text and c.pool_name = $3::text \
      where o.id = $1::uuid and o.revoked_at is null and o.owner_account_id is not null \
     on conflict (credential_id, operator_id) do update \
       set usable = excluded.usable, capacity = excluded.capacity, seen_at = now()";

/// 기기가 보고한 풀 하나의 용량을 이 이상 받지 않는다(X2) — 풀 하나에 담는 계정 수의 상한이다(기기 동시 턴 상한과는 따로다).
/// 표의 check(0~64)보다 작다.
pub const MAX_POOL_CAPACITY: i32 = 32;
const _: () = assert!(MAX_POOL_CAPACITY <= 64, "표 check(0~64) 안");

/// 기기가 보고한 풀 하나의 크기(X2) — 서버가 자른 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presence {
    /// 그 기기에서 그 풀을 쓸 수 있는 계정 수(로그인 흔적 있음) — `capacity` 를 넘지 않는다.
    pub usable: i32,
    /// 그 기기에서 그 풀의 계정 수 — [`MAX_POOL_CAPACITY`] 를 넘지 않는다.
    pub capacity: i32,
}

/// 보고한 수를 자른다(순수): 용량 = min(보고한 계정 수, 고정 상한), 쓸 수 있음 = min(보고한 쓸 수 있음, 용량).
/// 수가 아니거나 음수·소수면 그 풀의 크기는 없는 것(null)으로 본다 — 줄은 그대로 선다.
pub fn clamp_presence(v: Option<&Value>) -> Option<Presence> {
    let o = v?.as_object()?;
    let n = |k: &str| -> Option<i64> {
        let x = o.get(k)?;
        x.as_i64().or_else(|| {
            x.as_f64()
                .filter(|f| f.fract() == 0.0 && *f >= 0.0 && *f <= 1e9)
                .map(|f| f as i64)
        })
    };
    let (accounts, usable) = (n("accounts")?, n("usable")?);
    if accounts < 0 || usable < 0 {
        return None;
    }
    let capacity = accounts.min(i64::from(MAX_POOL_CAPACITY)) as i32;
    Some(Presence {
        usable: usable.min(i64::from(capacity)) as i32,
        capacity,
    })
}

/// hello·`account.pools` 프레임의 `accountPoolSizes` 에서 그 (하네스, 풀 이름)의 크기 — 서버가 자른 값.
pub fn reported_presence(
    frame: &Map<String, Value>,
    harness: &str,
    name: &str,
) -> Option<Presence> {
    clamp_presence(
        frame
            .get("accountPoolSizes")?
            .as_object()?
            .get(harness)?
            .as_object()?
            .get(name),
    )
}

/// 있음 줄 쓰기가 실패했다는 로그를 이미 남겼나 — 쓰기 권한이 판올림 전이면 hello 마다 실패하므로 한 번만 적는다.
static PRESENCE_FAIL_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 있음 줄 쓰기 실패 — 삼킨다(hello·줄 세우기는 그대로). 로그는 프로세스에 한 번, SQLSTATE 코드만(풀 이름·id 없음).
fn presence_failed(e: &sqlx::Error) {
    if !PRESENCE_FAIL_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let code = e
            .as_database_error()
            .and_then(|d| d.code())
            .map_or_else(|| "io".to_owned(), |c| c.into_owned());
        eprintln!("core: credential presence write skipped ({code})");
    }
}

/// `poolHarnesses` 칸이 없는 옛 기기도 턴마다 풀을 풀 줄 아는 하네스(CR5 부터) — 그 기기의 이 하네스 풀 보고는 지금처럼 받는다.
pub const LEGACY_POOL_TURN_HARNESSES: &[&str] = &["claude-code"];
const _: () = assert!(LEGACY_POOL_TURN_HARNESSES.len() == 1);

/// hello 한 번에 `poolHarnesses` 에서 보는 글자 수.
pub const MAX_POOL_HARNESSES: usize = 16;

/// hello 의 `poolHarnesses`(C1b) → 그 기기가 턴마다 풀 계정을 돌릴 줄 안다고 한 하네스 중 **서버가 풀 답을 낼 수 있는 것만**
/// ([`POOL_ANSWER_HARNESSES`] 의 글자 — 기기가 보낸 글자를 그대로 쓰지 않는다). 칸이 없거나 배열이 아니면 `None`(옛 기기).
pub fn reported_pool_harnesses(frame: &Map<String, Value>) -> Option<Vec<&'static str>> {
    let list = frame.get("poolHarnesses")?.as_array()?;
    let mut out: Vec<&'static str> = vec![];
    for v in list.iter().take(MAX_POOL_HARNESSES) {
        let Some(h) = v
            .as_str()
            .and_then(|v| POOL_ANSWER_HARNESSES.iter().copied().find(|h| *h == v))
        else {
            continue;
        };
        if !out.contains(&h) {
            out.push(h);
        }
    }
    Some(out)
}

/// 이 기기에서 풀 줄·「있음」을 세울 하네스(순수) — 옛 기본([`LEGACY_POOL_TURN_HARNESSES`]) ∪ 기기가 실은 `poolHarnesses`.
/// 결과는 [`POOL_ANSWER_HARNESSES`] 순서이고 그 안의 것뿐이다.
pub fn turn_pool_harnesses(reported: Option<&[&'static str]>) -> Vec<&'static str> {
    POOL_ANSWER_HARNESSES
        .iter()
        .copied()
        .filter(|h| {
            LEGACY_POOL_TURN_HARNESSES.contains(h) || reported.is_some_and(|r| r.contains(h))
        })
        .collect()
}

/// hello 프레임의 `accountPools` → (하네스, 풀 이름) 목록. 하네스는 그 프레임의 `poolHarnesses` 로 거른다([`turn_pool_harnesses`]).
/// `account.pools` 다시 올림은 칸이 없으니 [`reported_pools_for`] 에 그 연결의 hello 값을 준다.
pub fn reported_pools(frame: &Map<String, Value>) -> Vec<(String, String)> {
    let harnesses = turn_pool_harnesses(reported_pool_harnesses(frame).as_deref());
    reported_pools_for(frame, &harnesses)
}

/// `accountPools` → (하네스, 풀 이름) 목록 — `harnesses` 안의 하네스만. 모양이 틀린 것은 그 조각만 버린다.
pub fn reported_pools_for(frame: &Map<String, Value>, harnesses: &[&str]) -> Vec<(String, String)> {
    names_in(frame, "accountPools", harnesses)
}

/// 사람이 그 기기에서 지운 풀(`accountPoolsRemoved`) → (하네스, 풀 이름). 거르는 법은 [`reported_pools_for`] 와 같다.
/// 같은 프레임이 「있음」으로도 올린 이름은 뺀다 — 지우지 않는 쪽으로 읽는다.
pub fn removed_pools_for(frame: &Map<String, Value>, harnesses: &[&str]) -> Vec<(String, String)> {
    let raw_has = |h: &str, n: &str| {
        frame
            .get("accountPools")
            .and_then(|p| p.get(h))
            .and_then(Value::as_array)
            .is_some_and(|l| l.iter().any(|v| v.as_str() == Some(n)))
    };
    names_in(frame, "accountPoolsRemoved", harnesses)
        .into_iter()
        .filter(|(h, n)| !raw_has(h, n))
        .collect()
}

fn names_in(frame: &Map<String, Value>, key: &str, harnesses: &[&str]) -> Vec<(String, String)> {
    let Some(by_harness) = frame.get(key).and_then(Value::as_object) else {
        return vec![];
    };
    let mut out: Vec<(String, String)> = vec![];
    for h in POOL_ANSWER_HARNESSES
        .iter()
        .filter(|h| harnesses.contains(h))
    {
        let Some(list) = by_harness.get(*h).and_then(Value::as_array) else {
            continue;
        };
        let mut seen: Vec<&str> = vec![];
        for name in list.iter().take(MAX_REPORTED_POOLS) {
            let Some(name) = name.as_str().filter(|n| pool_name_ok(n)) else {
                continue;
            };
            if !seen.contains(&name) {
                seen.push(name);
                out.push(((*h).to_owned(), name.to_owned()));
            }
        }
    }
    out
}

/// 올라온 풀마다 줄을 세운다(없을 때만). 새로 세운 줄의 id 를 돌려준다. 크기 보고가 없는 꼴 — 있음 줄의 수는 비운다.
pub async fn record(
    pool: &PgPool,
    operator_id: &str,
    pools: &[(String, String)],
    max_rows: i64,
) -> Result<Vec<String>, sqlx::Error> {
    record_sized(pool, operator_id, pools, &|_, _| None, max_rows).await
}

/// [`record`] 에 풀마다의 크기를 더한 꼴. `sizes` 는 풀마다의 자른 크기(X2) — 줄 세우기 뒤에
/// 그 기기의 있음 줄에 적는다. 있음 줄 쓰기 실패(표·권한이 아직 없는 DB)는 삼킨다 — 줄 세우기와 hello 는 그대로다.
pub async fn record_sized(
    pool: &PgPool,
    operator_id: &str,
    pools: &[(String, String)],
    sizes: &(dyn Fn(&str, &str) -> Option<Presence> + Sync),
    max_rows: i64,
) -> Result<Vec<String>, sqlx::Error> {
    let mut made = vec![];
    if !super::msg_read::is_uuid(operator_id) {
        return Ok(made);
    }
    for (harness, name) in pools {
        // 부르는 쪽이 이미 걸렀어도 여기서 다시 본다 — 이 값은 그대로 표에 들어간다.
        if !POOL_ANSWER_HARNESSES.contains(&harness.as_str()) || !pool_name_ok(name) {
            continue;
        }
        let id: Option<String> = sqlx::query_scalar(if super::exec_credential::tier_on() {
            REPORT_INSERT_TIER_SQL
        } else {
            REPORT_INSERT_SQL
        })
        .bind(operator_id)
        .bind(harness)
        .bind(name)
        .bind(max_rows)
        .fetch_optional(pool)
        .await?;
        made.extend(id);
        // 있음 표·쓰기 권한이 없는 DB(판올림 전)에서는 줄 세우기만 한다 — 실패는 삼킨다.
        let size = sizes(harness, name);
        if let Err(e) = sqlx::query(PRESENCE_UPSERT_SQL)
            .bind(operator_id)
            .bind(harness)
            .bind(name)
            .bind(size.map(|p| p.usable))
            .bind(size.map(|p| p.capacity))
            .execute(pool)
            .await
        {
            presence_failed(&e);
        }
    }
    Ok(made)
}

/// 지운 풀을 거두는 데 더 쓰는 권한 — 마이그레이션 205·238 의 GRANT 목록에 있다. 없으면 거두기만 꺼진다(줄 세우기는 그대로).
pub const POOL_FORGET_PRIVILEGES: &[(&str, &str)] = &[
    ("exec_credential", "DELETE"),
    // `for update` 에 필요한 칸 권한 — 이름 바꾸기가 이미 쓰는 것이다(표 전체 UPDATE 는 주지 않는다).
    ("exec_credential.name", "UPDATE"),
    ("credential_presence", "SELECT"),
    ("credential_presence", "DELETE"),
    ("agent_exec_credential", "SELECT"),
    ("agent_exec_credential", "UPDATE"),
];

/// 그 기기(`$1`)의 있음 줄이 선 (하네스 `$2`, 이름 `$3`) 풀 줄. 기기 주인 = 줄 주인이고 기기가 폐기되지 않았을 때만.
pub const REMOVED_ROW_SQL: &str = "select c.id::text from exec_credential c \
       join operator o on o.id = $1::uuid and o.revoked_at is null and o.owner_account_id = c.owner_account_id \
       join credential_presence p on p.credential_id = c.id and p.operator_id = o.id \
      where c.kind = 'pool' and c.pool_harness = $2::text and c.pool_name = $3::text";

/// 있음 줄을 새로 세우려는 다른 기기(FK 가 이 줄을 잡는다)와 겹치지 않게 풀 줄을 잠근다.
const REMOVED_LOCK_SQL: &str =
    "select id::text from exec_credential where id = $1::uuid and kind = 'pool' for update";

const PRESENCE_DELETE_SQL: &str =
    "delete from credential_presence where credential_id = $1::uuid and operator_id = $2::uuid";

/// 폐기되지 않은 어느 기기에도 없을 때만 지운다. 켜져 있는지는 보지 않는다 — 꺼진 기기의 풀은 지운 것이 아니다.
pub const ORPHAN_DELETE_SQL: &str = "delete from exec_credential c where c.id = $1::uuid and c.kind = 'pool' \
        and not exists (select 1 from credential_presence p join operator o on o.id = p.operator_id \
                         where p.credential_id = c.id and o.revoked_at is null)";

/// 거둔 풀 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgotten {
    pub credential_id: String,
    /// 다른 기기에도 없어 풀 줄(과 에이전트 할당)까지 지웠나.
    pub deleted: bool,
    /// 이 풀을 목록에 두었던 에이전트.
    pub agents: Vec<String>,
}

/// 사람이 그 기기에서 지운 풀을 거둔다. 그 기기의 있음 줄이 없으면 아무것도 하지 않는다 — 같은 보고가 되풀이돼도, 나중에 다른
/// 기기에 같은 이름의 풀이 생겨도 그 줄을 건드리지 않는다.
pub async fn forget_removed(
    pool: &PgPool,
    operator_id: &str,
    removed: &[(String, String)],
) -> Result<Vec<Forgotten>, sqlx::Error> {
    use super::exec_credential::{ALLOW_LOCK_SQL, DEFAULT_OF_SQL};
    let mut out = vec![];
    if !super::msg_read::is_uuid(operator_id) {
        return Ok(out);
    }
    for (harness, name) in removed {
        let Some(id): Option<String> = sqlx::query_scalar(REMOVED_ROW_SQL)
            .bind(operator_id)
            .bind(harness)
            .bind(name)
            .fetch_optional(pool)
            .await?
        else {
            continue;
        };
        let agents = super::exec_credential_push::agents_of(pool, std::slice::from_ref(&id)).await;
        let mut tx = pool.begin().await?;
        // 잠그는 순서는 사람이 줄을 지우는 길(`exec_credential::delete_credential`)과 같다 — 에이전트 목록 먼저, 풀 줄 다음.
        let defaults: Vec<String> = sqlx::query_scalar(DEFAULT_OF_SQL)
            .bind(&id)
            .fetch_all(&mut *tx)
            .await?;
        for a in &defaults {
            sqlx::query(ALLOW_LOCK_SQL)
                .bind(a)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(REMOVED_LOCK_SQL)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        let gone = sqlx::query(PRESENCE_DELETE_SQL)
            .bind(&id)
            .bind(operator_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if gone == 0 {
            tx.rollback().await?;
            continue;
        }
        let deleted = sqlx::query(ORPHAN_DELETE_SQL)
            .bind(&id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
        if deleted {
            for a in &defaults {
                sqlx::query(super::device_allow::REMOVE_PROMOTE_SQL)
                    .bind(a)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        out.push(Forgotten {
            credential_id: id,
            deleted,
            agents,
        });
    }
    Ok(out)
}

/// 거둔 뒤 — 감사 줄을 남기고, 그 풀을 쓰던 에이전트의 정의를 기기에 다시 보낸다.
async fn forget_and_tell(write: &PgPool, operator_id: &str, removed: &[(String, String)]) {
    let done = match forget_removed(write, operator_id, removed).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!(
                "core: removed pool cleanup failed ({})",
                crate::db_trace::kind(&e)
            );
            return;
        }
    };
    for f in done {
        record_audit(
            write,
            AuditEntry {
                action: "exec.credential.removed_on_device",
                actor_id: None,
                actor_handle: None,
                target: Some(&f.credential_id),
                ip: None,
                detail: json!({ "kind": "pool", "operatorId": operator_id, "deleted": f.deleted,
                    "agents": f.agents }),
            },
        )
        .await;
        if !f.agents.is_empty() {
            let only = (!f.deleted).then(|| operator_id.to_owned());
            super::agent_disable::spawn_push_lines(write, f.agents, only);
        }
    }
}

/// 끝까지 읽은 목록에 없는 풀(`$2` = 하네스, `$3` = 그 하네스의 이름들)을 이 기기(`$1`)에 「지금 없음」으로 — 쓸 수 있는 계정도 용량도 0.
/// 줄은 지우지 않는다: 다시 보고되면 [`PRESENCE_UPSERT_SQL`] 이 되살리고, 사람이 정한 쓰는 차례도 그대로다. `seen_at` 은 마지막으로 본 때로 둔다.
pub const PRESENCE_ABSENT_SQL: &str = "update credential_presence p set usable = 0, capacity = 0 \
       from exec_credential c \
      where c.id = p.credential_id and c.kind = 'pool' and p.operator_id = $1::uuid \
        and c.pool_harness = $2::text and not (c.pool_name = any($3::text[])) \
        and (p.usable is distinct from 0 or p.capacity is distinct from 0)";

/// 보고에서 빠진 풀을 「지금 없음」으로 적는다. 끝까지 읽지 못한 하네스는 건드리지 않는다([`super::pool_shadow::known_pools`]).
async fn mark_absent(
    write: &PgPool,
    operator_id: &str,
    known: &super::pool_shadow::Known,
) -> Result<(), sqlx::Error> {
    for (harness, names) in known {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        sqlx::query(PRESENCE_ABSENT_SQL)
            .bind(operator_id)
            .bind(harness)
            .bind(names)
            .execute(write)
            .await?;
    }
    Ok(())
}

/// 보고 하나를 적는다 — 사람이 지운 풀을 거두고, 빠진 풀은 「지금 없음」으로, 올라온 풀은 「있음」으로.
/// 「지금 없음」은 도는 기기를 줄에서 정할 때만 적는다.
async fn take_report(
    write: &PgPool,
    forget: bool,
    harnesses: &[&'static str],
    operator_id: &str,
    frame: &Map<String, Value>,
) {
    if forget {
        let removed = removed_pools_for(frame, harnesses);
        forget_and_tell(write, operator_id, &removed).await;
    }
    let pools = reported_pools_for(frame, harnesses);
    let known = if super::run_device::on() && super::msg_read::is_uuid(operator_id) {
        super::pool_shadow::known_pools(frame, harnesses)
    } else {
        Default::default()
    };
    if pools.is_empty() && known.is_empty() {
        return;
    }
    let sizes = |h: &str, n: &str| reported_presence(frame, h, n);
    let before = super::exec_credential_push::present(write, operator_id).await;
    if let Err(e) = mark_absent(write, operator_id, &known).await {
        presence_failed(&e);
    }
    let made = record_sized(write, operator_id, &pools, &sizes, MAX_OPERATOR_POOL_ROWS).await;
    // 줄 세우기가 실패했어도 앞에서 「지금 없음」이 된 것은 알린다.
    if made.is_ok() || !known.is_empty() {
        super::exec_credential_push::appeared(write, operator_id, before).await;
    }
    let Ok(made) = made else {
        eprintln!("core: operator pool report write failed");
        return;
    };
    for id in made {
        record_audit(
            write,
            AuditEntry {
                action: "exec.credential.reported",
                actor_id: None,
                actor_handle: None,
                target: Some(&id),
                ip: None,
                detail: json!({ "kind": "pool", "operatorId": operator_id }),
            },
        )
        .await;
    }
}

/// 일꾼을 띄운다 — 허브의 hello·`account.pools` 프레임을 받아 적는다. 권한이 없으면 이 기능만 끈다.
pub fn spawn(write: PgPool, hub: OperatorHub) {
    let mut frames = hub.subscribe_frames();
    tokio::spawn(async move {
        match crate::write::missing_in(&write, POOL_REPORT_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("core: operator pool report off (missing {})", m.join(", "));
                return;
            }
            Err(_) => {
                eprintln!("core: operator pool report off (privilege check failed)");
                return;
            }
        }
        let forget = match crate::write::missing_in(&write, POOL_FORGET_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("core: removed pool cleanup off (missing {})", m.join(", "));
                false
            }
            Err(_) => {
                eprintln!("core: removed pool cleanup off (privilege check failed)");
                false
            }
        };
        let mut seen: HashMap<String, Instant> = HashMap::new();
        // 연결마다 마지막 hello 의 `poolHarnesses`(C2) — `account.pools` 다시 올림에는 그 칸이 없다. 없으면 옛 기본만.
        let mut caps: HashMap<String, Vec<&'static str>> = HashMap::new();
        // 간격 안에 온 다시 올림의 마지막 것. 도는 기기를 줄에서 정하면 버리지 않고 간격이 지난 뒤 본다 — 버리면 빠졌다가 곧
        // 돌아온 풀이 다음 hello 까지 「지금 없음」으로 남는다.
        let mut late: HashMap<String, (Instant, Frame)> = HashMap::new();
        loop {
            let due = late.values().map(|(at, _)| *at).min();
            let wait = tokio::time::sleep_until(due.unwrap_or_else(Instant::now).into());
            let (operator_id, frame) = tokio::select! {
                got = frames.recv() => match got {
                    Ok(f) => f,
                    // 놓친 프레임이 들고 있던 것보다 새것일 수 있다.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        late.clear();
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                () = wait, if due.is_some() => {
                    let now = Instant::now();
                    let Some(id) = late.iter().find(|(_, (at, _))| *at <= now).map(|(id, _)| id.clone()) else {
                        continue;
                    };
                    let Some((_, frame)) = late.remove(&id) else {
                        continue;
                    };
                    (id, frame)
                }
            };
            if !is_pool_report(&frame) {
                continue;
            }
            if frame.get("type").and_then(Value::as_str) != Some("hello")
                && !rereport_due(&mut seen, &operator_id, Instant::now())
            {
                if super::run_device::on()
                    && let Some(last) = seen.get(&operator_id)
                {
                    late.insert(operator_id, (*last + REREPORT_MIN_GAP, frame));
                }
                continue;
            }
            late.remove(&operator_id);
            let is_hello = frame.get("type").and_then(Value::as_str) == Some("hello");
            let harnesses = if is_hello {
                let reported = reported_pool_harnesses(&frame);
                remember_caps(&mut caps, &operator_id, reported.clone());
                turn_pool_harnesses(reported.as_deref())
            } else {
                turn_pool_harnesses(caps.get(&operator_id).map(Vec::as_slice))
            };
            take_report(&write, forget, &harnesses, &operator_id, &frame).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn only_answerable_harnesses_and_well_formed_names_are_read() {
        let f = frame(
            json!({"type": "hello", "poolHarnesses": ["claude-code", "codex"], "accountPools": {
                "claude-code": ["team", "side", "team", "Bad", "../x", "", 3, null, "a b"],
                "codex": ["default"],
                "gemini": ["g"],
                "__proto__": ["p"]
            }}),
        );
        let got = reported_pools(&f);
        let want: Vec<(String, String)> = POOL_ANSWER_HARNESSES
            .iter()
            .flat_map(|h| match *h {
                "claude-code" => vec![
                    (h.to_string(), "team".into()),
                    (h.to_string(), "side".into()),
                ],
                "codex" => vec![(h.to_string(), "default".into())],
                _ => vec![],
            })
            .collect();
        assert_eq!(got, want);
        // 답하지 못하는 하네스·모르는 하네스는 줄이 되지 않는다.
        assert!(
            got.iter()
                .all(|(h, _)| POOL_ANSWER_HARNESSES.contains(&h.as_str()))
        );
        assert!(!got.iter().any(|(h, _)| h == "gemini" || h == "__proto__"));
    }

    #[test]
    fn missing_or_misshapen_field_reads_as_nothing() {
        for v in [
            json!({"type": "hello"}),
            json!({"type": "hello", "accountPools": null}),
            json!({"type": "hello", "accountPools": ["team"]}),
            json!({"type": "hello", "accountPools": "team"}),
            json!({"type": "hello", "accountPools": {"claude-code": "team"}}),
            json!({"type": "hello", "accountPools": {"claude-code": {"team": true}}}),
        ] {
            assert!(reported_pools(&frame(v)).is_empty());
        }
    }

    #[test]
    fn hello_and_rereport_frames_are_pool_reports() {
        assert!(is_pool_report(&frame(json!({"type": "hello"}))));
        assert!(is_pool_report(&frame(
            json!({"type": "account.pools", "accountPools": {"codex": ["default"]}})
        )));
        for t in [
            "status",
            "capabilities",
            "accountPools",
            "account_pools",
            "",
        ] {
            assert!(!is_pool_report(&frame(json!({"type": t}))), "{t}");
        }
        assert!(!is_pool_report(&frame(json!({}))));
        // 다시 올림도 같은 칸을 읽는다 — 하네스는 그 연결의 hello 값으로 거른다(다시 올림에는 `poolHarnesses` 가 없다).
        let f = frame(json!({"type": "account.pools", "accountPools": {"codex": ["default"]}}));
        assert_eq!(
            reported_pools_for(&f, &turn_pool_harnesses(Some(&["codex"]))),
            vec![("codex".to_string(), "default".to_string())]
        );
        assert!(reported_pools_for(&f, &turn_pool_harnesses(None)).is_empty());
    }

    #[test]
    fn rereport_is_seen_at_most_once_per_gap_per_operator() {
        let mut seen = HashMap::new();
        let t0 = Instant::now();
        assert!(rereport_due(&mut seen, "op1", t0));
        assert!(!rereport_due(&mut seen, "op1", t0 + Duration::from_secs(3)));
        assert!(rereport_due(&mut seen, "op2", t0 + Duration::from_secs(3)));
        assert!(rereport_due(&mut seen, "op1", t0 + REREPORT_MIN_GAP));
    }

    #[test]
    fn reported_sizes_are_clamped_by_the_server() {
        let f = frame(
            json!({"type": "hello", "accountPoolSizes": {"claude-code": {
                "team": {"accounts": 3, "usable": 2},
                "huge": {"accounts": 1000, "usable": 1000},
                "liar": {"accounts": 1, "usable": 9},
                "neg": {"accounts": -1, "usable": 0},
                "frac": {"accounts": 1.5, "usable": 0},
                "whole": {"accounts": 2.0, "usable": 1},
                "half": {"accounts": 2},
                "str": {"accounts": "2", "usable": 1},
            }}}),
        );
        let p = |n: &str| reported_presence(&f, "claude-code", n);
        assert_eq!(
            p("team"),
            Some(Presence {
                usable: 2,
                capacity: 3
            })
        );
        // 용량은 고정 상한, 쓸 수 있음은 용량을 넘지 않는다.
        assert_eq!(
            p("huge"),
            Some(Presence {
                usable: MAX_POOL_CAPACITY,
                capacity: MAX_POOL_CAPACITY
            })
        );
        assert_eq!(
            p("liar"),
            Some(Presence {
                usable: 1,
                capacity: 1
            })
        );
        assert_eq!(
            p("whole"),
            Some(Presence {
                usable: 1,
                capacity: 2
            })
        );
        for n in ["neg", "frac", "half", "str", "absent"] {
            assert_eq!(p(n), None, "{n}");
        }
        // 다른 하네스·칸 없음·틀린 모양은 크기 없음이다.
        assert_eq!(reported_presence(&f, "codex", "team"), None);
        assert_eq!(
            reported_presence(&frame(json!({"type": "hello"})), "claude-code", "team"),
            None
        );
        assert_eq!(
            reported_presence(
                &frame(json!({"type": "hello", "accountPoolSizes": ["team"]})),
                "claude-code",
                "team"
            ),
            None
        );
    }

    #[test]
    fn presence_is_bound_to_the_live_owner_device_and_takes_clamped_numbers_only() {
        assert!(PRESENCE_UPSERT_SQL.contains("c.owner_account_id = o.owner_account_id"));
        assert!(PRESENCE_UPSERT_SQL.contains("o.id = $1::uuid and o.revoked_at is null"));
        assert!(PRESENCE_UPSERT_SQL.contains("$4::int, $5::int"));
        assert!(PRESENCE_UPSERT_SQL.contains("seen_at = now()"));
    }

    #[test]
    fn removed_pools_are_read_only_from_their_own_field() {
        // 목록에서 빠진 것은 지운 것이 아니다.
        let f = frame(
            json!({"type": "account.pools", "accountPools": {"claude-code": []},
            "accountPoolsComplete": ["claude-code"]}),
        );
        assert!(removed_pools_for(&f, &["claude-code"]).is_empty());
        // 틀린 이름·못 돌리는 하네스·같은 프레임에 있다고 한 이름은 뺀다.
        let f = frame(
            json!({"type": "account.pools", "accountPools": {"claude-code": ["back"]},
            "accountPoolsRemoved": {"claude-code": ["gone", "back", "../x", 3], "codex": ["cx"]}}),
        );
        assert_eq!(
            removed_pools_for(&f, &["claude-code"]),
            vec![("claude-code".to_string(), "gone".to_string())]
        );
    }

    #[test]
    fn names_per_harness_are_capped() {
        let many: Vec<String> = (0..40).map(|i| format!("p{i}")).collect();
        let f = frame(json!({"type": "hello", "accountPools": {"claude-code": many}}));
        assert_eq!(reported_pools(&f).len(), MAX_REPORTED_POOLS);
    }

    #[test]
    fn insert_is_bound_to_the_live_operator_and_never_carries_the_pool_name_in_the_row_name() {
        assert!(REPORT_INSERT_SQL.contains("o.id = $1::uuid and o.revoked_at is null"));
        assert!(REPORT_INSERT_SQL.contains("o.owner_account_id"));
        assert!(REPORT_INSERT_SQL.contains("< $4::bigint"));
        assert!(REPORT_INSERT_SQL.contains("on conflict do nothing"));
        // 켬 판도 옛 셈을 그대로 건다 — 있음 쓰기가 실패해도 off 보다 넓어지지 않는다(security X6a 막음 1).
        let old_cap = "(select count(*) from exec_credential c where c.kind = 'pool' and c.operator_id = o.id) < $4::bigint";
        assert!(REPORT_INSERT_SQL.contains(old_cap));
        assert!(REPORT_INSERT_TIER_SQL.contains(old_cap));
        assert!(REPORT_INSERT_TIER_SQL.contains("from credential_presence p"));
        assert!(!REPORT_INSERT_SQL.contains("credential_presence"));
        // 줄 이름을 짓는 식에 풀 이름($3)이 없다.
        let name_expr = REPORT_INSERT_SQL
            .split("select ")
            .nth(1)
            .and_then(|s| s.split(", 'pool'").next())
            .unwrap();
        assert!(!name_expr.contains("$3"));
        // 이 일꾼의 권한은 CR1 이 이미 쓰는 것 안에 있다.
        use super::super::exec_credential::{
            EXEC_CREDENTIAL_LOOKUP_PRIVILEGES, EXEC_CREDENTIAL_PRIVILEGES,
        };
        for p in POOL_REPORT_PRIVILEGES {
            assert!(
                EXEC_CREDENTIAL_PRIVILEGES.contains(p)
                    || EXEC_CREDENTIAL_LOOKUP_PRIVILEGES.contains(p),
                "{p:?}"
            );
        }
    }

    /// C2 — codex 풀 줄은 hello `poolHarnesses` 에 codex 를 실은 기기의 보고만 받는다. 옛 기기(칸 없음)는 claude 만.
    #[test]
    fn codex_pools_are_read_only_from_devices_that_turn_codex_pools() {
        let pools = json!({"claude-code": ["team"], "codex": ["cx"]});
        let both = vec![
            ("claude-code".to_string(), "team".to_string()),
            ("codex".to_string(), "cx".to_string()),
        ];
        let claude_only = vec![("claude-code".to_string(), "team".to_string())];
        // 새 판 기기.
        let f = frame(
            json!({"type": "hello", "poolHarnesses": ["claude-code", "codex"], "accountPools": pools}),
        );
        assert_eq!(reported_pools(&f), both);
        // 옛 기기 — 칸이 없다: codex 풀 이름을 올려도 받지 않는다.
        let f = frame(json!({"type": "hello", "accountPools": pools}));
        assert_eq!(reported_pools(&f), claude_only);
        // 칸이 있어도 codex 가 없거나 모양이 틀리면 claude 만 — claude 는 옛 기본이라 빠져도 받는다.
        for ph in [
            json!([]),
            json!(["claude-code"]),
            json!("codex"),
            json!({"codex": true}),
            json!(null),
            json!([" codex", "Codex", 1]),
        ] {
            let f = frame(json!({"type": "hello", "poolHarnesses": ph, "accountPools": pools}));
            assert_eq!(reported_pools(&f), claude_only, "{ph}");
        }
        let f = frame(json!({"type": "hello", "poolHarnesses": ["codex"], "accountPools": pools}));
        assert_eq!(reported_pools(&f), both);
    }

    /// C2 — `poolHarnesses` 는 서버가 풀 답을 낼 수 있는 글자만 남긴다(모르는 하네스·`__proto__`·겹침은 버린다).
    #[test]
    fn pool_harnesses_keep_only_answerable_names() {
        let f = frame(
            json!({"poolHarnesses": ["gemini", "codex", "__proto__", "codex", "claude-code", 3]}),
        );
        assert_eq!(
            reported_pool_harnesses(&f),
            Some(vec!["codex", "claude-code"])
        );
        assert_eq!(reported_pool_harnesses(&frame(json!({}))), None);
        assert_eq!(
            reported_pool_harnesses(&frame(json!({"poolHarnesses": "codex"}))),
            None
        );
        let many: Vec<Value> = (0..40)
            .map(|_| json!("gemini"))
            .chain([json!("codex")])
            .collect();
        assert_eq!(
            reported_pool_harnesses(&frame(json!({"poolHarnesses": many}))),
            Some(vec![])
        );
        // 합친 결과는 언제나 풀 답 하네스 안이고 claude 는 늘 든다.
        for r in [None, Some(&[][..]), Some(&["codex"][..])] {
            let got = turn_pool_harnesses(r);
            assert!(got.contains(&"claude-code"));
            assert!(got.iter().all(|h| POOL_ANSWER_HARNESSES.contains(h)));
        }
        assert_eq!(
            turn_pool_harnesses(Some(&["codex"])),
            vec!["claude-code", "codex"]
        );
        assert_eq!(turn_pool_harnesses(None), vec!["claude-code"]);
    }

    /// C2 — 연결의 hello 값을 기억하고, 칸 없는 hello(옛 판으로 다시 붙음)면 지운다. 상한을 넘으면 비운다(좁아지는 쪽).
    #[test]
    fn hello_pool_harnesses_are_remembered_per_connection() {
        let mut caps = HashMap::new();
        remember_caps(&mut caps, "op1", Some(vec!["claude-code", "codex"]));
        assert_eq!(
            turn_pool_harnesses(caps.get("op1").map(Vec::as_slice)),
            vec!["claude-code", "codex"]
        );
        remember_caps(&mut caps, "op1", None);
        assert_eq!(
            turn_pool_harnesses(caps.get("op1").map(Vec::as_slice)),
            vec!["claude-code"]
        );
        for i in 0..4096 {
            remember_caps(&mut caps, &format!("x{i}"), Some(vec!["codex"]));
        }
        remember_caps(&mut caps, "op2", Some(vec!["codex"]));
        assert_eq!(caps.len(), 1);
        assert!(caps.contains_key("op2"));
    }

    /// C2 — 풀 답 하네스에 codex 가 들고, 옛 기본은 그 안에 있다.
    #[test]
    fn codex_is_an_answerable_pool_harness() {
        assert!(POOL_ANSWER_HARNESSES.contains(&"codex"));
        assert!(
            LEGACY_POOL_TURN_HARNESSES
                .iter()
                .all(|h| POOL_ANSWER_HARNESSES.contains(h))
        );
    }
}
