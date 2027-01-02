//! 대기 줄 하나의 기기 — 꺼진 기기를 기다리는 줄([`super::device_wait`])과 기기를 옮기는 예약(`turn.wake` 의 `devices`).
//!
//! 글의 `meta` 는 채널의 모두에게 가므로 기기 이름을 싣지 않는다. 이름은 그 에이전트의 주인만 여기서 읽는다.
use super::{device_pick as dp, device_wait};
use serde_json::{Value, json};
use sqlx::PgPool;

/// 누른 것의 결말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did {
    Done,
    /// 그런 대기 줄이 없다.
    NoLine,
    Forbidden,
    /// 기기 고르기가 꺼져 있다.
    PickOff,
    /// 이 에이전트가 돌 수 없는 기기다.
    Unavailable,
    /// 이미 시작했다.
    Started,
    /// 시작하지 않기로 하고 닫혔다.
    Over,
    DeviceOff,
    /// 에이전트나 스레드가 「여기서만」 이다.
    Fixed,
}

pub async fn start(pool: &PgPool, who: &str, line: &str, device: &str) -> sqlx::Result<Did> {
    if !device_wait::ready() {
        return Ok(Did::PickOff);
    }
    device_wait::start_on(pool, who, line, device).await
}

pub async fn stop(pool: &PgPool, who: &str, line: &str) -> sqlx::Result<Did> {
    if !device_wait::ready() {
        return Ok(Did::PickOff);
    }
    device_wait::stop(pool, who, line).await
}

/// (에이전트, 채널, 스레드, 기다림인가, 시작했나, 닫혔나).
type Line = (String, String, String, bool, bool, bool);

const LINE_SQL: &str = "select m.author_id::text, m.channel_id::text, coalesce(m.thread_root_id, m.id)::text, \
            m.meta->'wake' ? 'deviceWait', m.meta->'wake' ? 'firedAt', m.meta->'wake' ? 'canceledAt' \
       from message m join account a on a.id = m.author_id and a.kind = 'agent' \
      where m.id = $1::uuid and m.kind = 'wake' and m.deleted_at is null and jsonb_typeof(m.meta->'wake') = 'object' \
        and (m.meta->'wake' ? 'deviceWait' or m.meta->'wake' ? 'deviceMove')";

/// 그 줄이 기다리는 기기와 고를 수 있는 기기.
pub async fn read(pool: &PgPool, who: &str, line: &str) -> sqlx::Result<Result<Value, Did>> {
    let mut c = pool.acquire().await?;
    let row: Option<Line> = sqlx::query_as(LINE_SQL)
        .bind(line)
        .fetch_optional(&mut *c)
        .await?;
    let Some((agent, channel, thread, waits, started, ended)) = row else {
        return Ok(Err(Did::NoLine));
    };
    if device_wait::owner_of(&mut c, &agent).await?.as_deref() != Some(who)
        || !device_wait::sees(&mut c, who, &channel).await?
    {
        return Ok(Err(Did::Forbidden));
    }
    if dp::mode(&agent).is_none() {
        return Ok(Err(Did::PickOff));
    }
    let prefs = dp::prefs(&mut c, &agent, Some(&thread)).await?;
    let only: Vec<String> = [&prefs.agent, &prefs.thread]
        .into_iter()
        .flatten()
        .filter(|p| p.only)
        .map(|p| p.device.clone())
        .collect();
    let list: Option<Vec<String>> = sqlx::query_scalar(
        "select devices::text[] from turn_device_pick \
          where agent_id = $1::uuid and message_id = $2::uuid and owner_id = $3::uuid",
    )
    .bind(&agent)
    .bind(line)
    .bind(who)
    .fetch_optional(&mut *c)
    .await?;
    let fixed = !only.is_empty();
    // 「여기서만」 이 부름의 목록보다 먼저다.
    let picked = if fixed {
        only
    } else {
        list.unwrap_or_default()
    };
    let mine = dp::mine(&mut c, &agent).await?;
    let waiting = waits && !started && !ended;
    let devices: Vec<Value> = mine
        .iter()
        .map(|m| {
            let mut v = m.view();
            let at = picked.iter().position(|p| *p == m.device.id);
            v["picked"] = at.is_some().into();
            if let Some(n) = at {
                v["order"] = n.into();
            }
            v
        })
        .collect();
    Ok(Ok(json!({
        "agentId": agent,
        "kind": if waits { "wait" } else { "move" },
        "state": if started { "started" } else if ended { "ended" } else { "waiting" },
        "devices": devices,
        "canMove": waiting && !fixed && dp::mode(&agent) == Some(dp::Mode::On) && mine.iter().any(dp::Mine::open),
    })))
}
