//! 같은 원인의 실패가 되풀이되는지 센다(마이그레이션 315) — 스위치 `HARKROOM_FAILURE_REPEAT`([`super::switches::FAILURE_REPEAT`], 기본 꺼짐).
//! `shadow` 는 **적기만** 한다. `on` 이면 문제를 여는 그 트랜잭션에서 에이전트를 부른다([`super::failure_call`]).
//!
//! - 1분마다([`sweep`]) 최근 24시간을 다시 본다. 글 id 가 열쇠라 두 번 세지 않고, 서버가 꺼졌다 켜져도 빠지지 않는다.
//! - **셀 때마다 다시 본다**: 스위치, 자동화가 켜져 있고 승인됐나, 주인이 살아 있나, 주인이 그 채널을 지금 볼 수 있나([`watched`]).
//!   저장할 때의 판정(`automation_failure::refuse`)은 그 뒤의 변화를 모른다.
//! - **러너와 서버가 쓴 실패 글만** 센다: 서버가 글을 세울 때 스스로 적은 표지 [`FROM`] 이 있는 것. 표지가 없으면 세지 않는다. 턴 임대로 가르지 않는 까닭 —
//!   재시도하는 턴은 임대를 이어 쥐어서, 임대만 보면 되풀이된 실패가 통째로 빠진다.
//! - 원인 이름은 [`harkroom_proto::failure_cause`] 가 붙인다. 실패 글의 문장은 표에도 로그에도 옮기지 않는다.
//! - 기준은 1시간에 3번 또는 24시간에 5번이다([`reached`]). 같은 스레드에서 같은 1분에 난 것은 1번이다 — 한 글이 에이전트 여럿을 부른 경우다.
//! - 열린 문제가 스스로 낳은 실패가 새 문제가 되지 않게, 문제 스레드(`failure_incident.thread_root_id`) 안의 실패는 세지 않는다.
use super::automation_failure::sees_channel;
use super::failure_call;
use harkroom_proto::failure_cause::cause_of;
use serde_json::{Map, Value};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// 실패 글을 누가 썼나 — 글을 세우는 서버 코드만 `meta` 에 적는다([`mark`]). 도구 인자로는 넣을 수 없다.
pub const FROM: &str = "failureFrom";
/// 러너가 턴 밖에서 쓴 통지.
pub const RUNNER: &str = "runner";
/// 서버가 에이전트 이름으로 세운 통지.
pub const SERVER: &str = "server";

/// 실패 글의 `meta` 에 [`FROM`] 을 적는다.
pub(crate) fn mark(meta: &mut Map<String, Value>, from: &str) {
    meta.insert(FROM.into(), Value::String(from.into()));
}

/// 이 기록이 쓰는 권한(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("failure_hit", "SELECT"),
    ("failure_hit", "INSERT"),
    ("failure_hit", "DELETE"),
    ("failure_incident", "SELECT"),
    ("failure_incident", "INSERT"),
    ("failure_incident", "UPDATE"),
    ("automation.id", "SELECT"),
    ("automation.owner_id", "SELECT"),
    ("automation.trigger", "SELECT"),
    ("automation.enabled", "SELECT"),
    ("automation.approved_at", "SELECT"),
    ("automation.deleted_at", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 지금 세는가 — 권한이 있고 스위치가 `off` 가 아닐 때만.
pub fn on() -> bool {
    READY.load(Ordering::Relaxed) && super::automation_failure::available()
}

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;
/// 1시간에 이만큼, 또는
const PER_HOUR: usize = 3;
/// 24시간에 이만큼이면 되풀이다.
const PER_DAY: usize = 5;

/// 기준을 넘은 실패의 시각. `times` 는 오름차순(초).
fn reached(times: &[i64]) -> Option<i64> {
    let within = |i: usize, n: usize, span: i64| i + 1 >= n && times[i] - times[i + 1 - n] <= span;
    (0..times.len())
        .find(|&i| within(i, PER_HOUR, HOUR) || within(i, PER_DAY, DAY))
        .map(|i| times[i])
}

const AUTOMATIONS_SQL: &str = "select a.id::text, a.owner_id::text, a.trigger from automation a \
      join account o on o.id = a.owner_id and o.kind = 'human' and o.deleted_at is null and o.disabled_at is null \
     where a.enabled and a.deleted_at is null and a.approved_at is not null and a.trigger->>'kind' = 'failure' \
     order by a.id";

/// 지켜보는 채널에 최근 24시간 동안 선, 아직 세지 않은 실패 글. 글쓴이로 찾는 까닭: 채널과 시각으로 찾는 색인이 없고, 통지의 글쓴이는
/// 늘 에이전트라 `message_author_created_idx` 를 탄다.
const NEW_SQL: &str = "select m.id::text, m.meta from account a \
      join message m on m.author_id = a.id and m.created_at > now() - interval '24 hours' and m.deleted_at is null \
     where a.kind = 'agent' and m.channel_id = any($1::uuid[]) and m.meta->>'kind' = 'failure' \
       and m.meta->>'failureFrom' in ('runner', 'server') \
       and not exists (select 1 from failure_hit h where h.message_id = m.id)";

const HIT_SQL: &str = "insert into failure_hit (message_id, channel_id, thread_root_id, cause, calls, at) \
     select m.id, m.channel_id, coalesce(m.thread_root_id, m.id), $2, $3, m.created_at from message m where m.id = $1::uuid \
     on conflict (message_id) do nothing";

/// 24시간 다시 나지 않은 문제를 닫는다 — `$1` 자동화, `$2` 지금 볼 수 있는 채널.
/// `last_at` 은 초에서 자른 값이라, 그 실패 자신을 「뒤에 난 것」으로 읽지 않게 1초 뒤부터 본다.
const CLOSE_SQL: &str = "update failure_incident i set closed_at = now() \
     where i.automation_id = $1::uuid and i.closed_at is null and i.last_at < now() - interval '24 hours' \
       and not exists (select 1 from failure_hit h where h.channel_id = any($2::uuid[]) and h.cause = i.cause \
             and h.at >= i.last_at + interval '1 second' and h.at <= i.last_at + interval '24 hours')";

/// 그 자동화의 채널에서 난 실패(원인, 부를 원인인가, 시각) — 열린 문제는 그 회차의 처음부터, 나머지는 최근 24시간.
const TIMES_SQL: &str = "select h.cause, bool_or(h.calls), floor(extract(epoch from min(h.at)))::bigint as at from failure_hit h \
      left join failure_incident i on i.automation_id = $1::uuid and i.cause = h.cause and i.closed_at is null \
     where h.channel_id = any($2::uuid[]) and h.at >= coalesce(date_trunc('second', i.first_at), now() - interval '24 hours') \
       and not exists (select 1 from failure_incident t where t.thread_root_id = h.thread_root_id) \
     group by h.cause, h.thread_root_id, date_trunc('minute', h.at) order by at";

const GROW_SQL: &str = "update failure_incident set last_at = greatest(last_at, to_timestamp($3::bigint)), hits = greatest(hits, $4) \
     where automation_id = $1::uuid and cause = $2 and closed_at is null \
     returning round";

/// 문제를 연다. 닫힌 줄이 있으면 회차를 올려 다시 열고, 이미 열려 있으면 아무것도 하지 않는다.
const OPEN_SQL: &str = "insert into failure_incident as i (automation_id, cause, calls, first_at, last_at, reached_at, hits) \
     values ($1::uuid, $2, $3, to_timestamp($4::bigint), to_timestamp($5::bigint), to_timestamp($6::bigint), $7) \
     on conflict (automation_id, cause) do update set calls = excluded.calls, round = i.round + 1, first_at = excluded.first_at, \
       last_at = excluded.last_at, reached_at = excluded.reached_at, hits = excluded.hits, closed_at = null, \
       held_at = null, noted_at = null \
     where i.closed_at is not null \
     returning round";

const PRUNE_SQL: &str = "delete from failure_hit where at < now() - interval '30 days'";

/// 켜진 자동화마다 지금 셀 수 있는 채널. 볼 수 없게 된 채널은 빠지고, 남은 채널이 없으면 자동화도 빠진다.
async fn watched(pool: &PgPool) -> Result<Vec<(String, Vec<String>)>, sqlx::Error> {
    let rows: Vec<(String, String, Value)> =
        sqlx::query_as(AUTOMATIONS_SQL).fetch_all(pool).await?;
    let mut out = Vec::new();
    for (id, owner, trigger) in rows {
        let mut seen = Vec::new();
        for ch in trigger["channelIds"].as_array().into_iter().flatten() {
            let Some(ch) = ch.as_str().filter(|c| super::msg_read::is_uuid(c)) else {
                continue;
            };
            if sees_channel(pool, &owner, ch).await? {
                seen.push(ch.to_owned());
            }
        }
        if !seen.is_empty() {
            out.push((id, seen));
        }
    }
    Ok(out)
}

#[derive(Default)]
struct Seen {
    calls: bool,
    times: Vec<i64>,
}

/// 자동화 하나의 문제를 닫고, 늘리고, 연다.
async fn count(
    tx: &mut Transaction<'_, Postgres>,
    automation: &str,
    channels: &[String],
) -> Result<(), sqlx::Error> {
    sqlx::query(CLOSE_SQL)
        .bind(automation)
        .bind(channels)
        .execute(&mut **tx)
        .await?;
    let rows: Vec<(String, bool, i64)> = sqlx::query_as(TIMES_SQL)
        .bind(automation)
        .bind(channels)
        .fetch_all(&mut **tx)
        .await?;
    let mut causes: BTreeMap<String, Seen> = BTreeMap::new();
    for (cause, calls, at) in rows {
        let s = causes.entry(cause).or_default();
        s.calls |= calls;
        s.times.push(at);
    }
    for (cause, Seen { calls, times }) in causes {
        let (Some(first), Some(last)) = (times.first(), times.last()) else {
            continue;
        };
        let hits = i32::try_from(times.len()).unwrap_or(i32::MAX);
        let open: Option<i32> = sqlx::query_scalar(GROW_SQL)
            .bind(automation)
            .bind(&cause)
            .bind(last)
            .bind(hits)
            .fetch_optional(&mut **tx)
            .await?;
        if open.is_some() {
            continue;
        }
        let Some(at) = reached(&times) else { continue };
        let round: Option<i32> = sqlx::query_scalar(OPEN_SQL)
            .bind(automation)
            .bind(&cause)
            .bind(calls)
            .bind(first)
            .bind(last)
            .bind(at)
            .bind(hits)
            .fetch_optional(&mut **tx)
            .await?;
        if let Some(round) = round {
            eprintln!(
                "failure repeat: opened automation={automation} cause={cause} round={round} hits={hits} calls={calls}"
            );
        }
    }
    Ok(())
}

/// 한 바퀴. 꺼져 있으면 아무 문장도 돌지 않는다.
pub async fn sweep(pool: &PgPool) -> Result<(), sqlx::Error> {
    if !on() {
        return Ok(());
    }
    let watched = watched(pool).await?;
    if !watched.is_empty() {
        let mut all: Vec<String> = watched.iter().flat_map(|(_, c)| c.clone()).collect();
        all.sort();
        all.dedup();
        let new: Vec<(String, Value)> = sqlx::query_as(NEW_SQL).bind(all).fetch_all(pool).await?;
        for (id, meta) in new {
            let Some(cause) = cause_of(&meta) else {
                continue;
            };
            sqlx::query(HIT_SQL)
                .bind(&id)
                .bind(cause.name.as_ref())
                .bind(cause.calls)
                .execute(pool)
                .await?;
        }
    }
    for (automation, channels) in &watched {
        let calls = failure_call::on();
        let mut tx = pool.begin().await?;
        if calls {
            failure_call::lock(&mut tx).await?;
        }
        count(&mut tx, automation, channels).await?;
        if calls {
            failure_call::call_due(&mut tx, automation).await?;
        }
        tx.commit().await?;
        if calls {
            failure_call::tell_held(pool, automation).await?;
            failure_call::tell_failed(pool, automation).await?;
            failure_call::note_open(pool, automation).await?;
        }
    }
    sqlx::query(PRUNE_SQL).execute(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_in_an_hour_or_five_in_a_day() {
        assert_eq!(reached(&[]), None);
        assert_eq!(reached(&[0, 10]), None);
        assert_eq!(reached(&[0, 10, HOUR]), Some(HOUR));
        assert_eq!(reached(&[0, 10, HOUR + 1]), None);
        // 앞의 것이 흩어져 있어도 몰린 셋을 찾는다.
        assert_eq!(
            reached(&[0, 5 * HOUR, 5 * HOUR + 1, 5 * HOUR + 2]),
            Some(5 * HOUR + 2)
        );
        let spread = |gap: i64| (0..5).map(|i| i * gap).collect::<Vec<_>>();
        assert_eq!(reached(&spread(6 * HOUR)), Some(DAY));
        assert_eq!(reached(&spread(6 * HOUR + 1)), None);
    }
}
