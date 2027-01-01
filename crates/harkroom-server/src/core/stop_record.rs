//! 멈춤 기록 — `message.fail` 의 `canceled` 표지를 서버가 아는 멈춤과 맞춰 본다.
//!
//! 근거는 둘이고 하나만 있으면 된다.
//! 1. 릴레이 허브가 멈춤 신호를 보낸 기억([`super::relay::RelayHub::stopped_turn`]) — 신호를 보내기 **전에** 적어, 신호를 받은 러너의
//!    글보다 늘 앞선다. 멈춤의 모든 문(사람의 단추 · `turn.cancel` · 아래로 전하기 · 사용 중지)이 같은 허브를 지난다.
//! 2. 감사 줄 `agent.turn.canceled`([`RECORDED_SQL`]) — 서버가 다시 떠서 1 이 비었을 때. `turn.cancel` 은 확인을 기다린 뒤에 이 줄을
//!    적으므로 이것만으로는 모자란다.
//!
//! 멈춤이 어느 글로 뜬 턴의 것인지 적혀 있고 이 턴을 띄운 글도 알면 그 글로 가른다 — 멈춘 직후 다시 부른 턴은 앞 턴의 멈춤을 읽지 않는다.
//! 한쪽이라도 모르면(옛 러너·옛 감사 줄) 턴의 처음부터 본다. 턴의 처음은 그 턴을 띄운 글의 가장 이른 임대, 그 글을 모르면 그 스레드의
//! 마지막 임대다. 그보다 앞선 멈춤은 지난 턴의 것이다. 그때 같은 에이전트의 턴이 한 스레드에서 겹치면 서로의 멈춤을 같이 본다(턴 끝 판정과 같은 근삿값).
use sqlx::PgPool;

/// 허브가 멈춤을 기억하는 시간 — 임대를 못 찾을 때 거슬러 보는 폭도 같다.
pub const KEEP_MS: i64 = 15 * 60 * 1000;
/// 허브의 멈춤을 시각으로 볼 때 서버와 DB 의 시계가 어긋난 만큼 봐준다(임대 시각은 DB, 허브 기억은 서버 시계다).
const SKEW_MS: i64 = 2_000;

/// 그 턴이 시작한 때(ms) — `$1` 에이전트, `$2` 스레드, `$3` 띄운 글(없으면 null). 임대가 없으면 null.
pub const TURN_START_SQL: &str = "select (extract(epoch from coalesce(\
       min(created_at) filter (where cause_message_id::text = $3), max(created_at))) * 1000)::bigint \
     from secret_turn_lease where agent_id = $1::uuid and thread_root_id = $2::uuid";

/// 감사 줄에 그 턴의 멈춤이 있는가 — `$1` 에이전트, `$2` 채널, `$3` 스레드, `$4` 턴의 시작(ms), `$5` 띄운 글(없으면 null).
/// 시킨 본인이 멈춘 줄(`via` 나 `stoppedBy` 가 `requester`)은 그 글로 뜬 턴에만 읽는다. 다른 글로 뜬 턴의 줄은 읽지 않는다.
/// 스레드가 없는 옛 줄은 채널까지만 가른다.
pub const RECORDED_SQL: &str = concat!(
    "select exists (select 1 from audit_log a \
      where a.action = 'agent.turn.canceled' and a.target = $1 \
        and a.at >= to_timestamp($4::bigint / 1000.0) and a.detail->>'channelId' = $2 \
        and coalesce(a.detail->>'threadRootId', $3) = $3 \
        and coalesce(nullif(a.detail->>'causeMessageId', '') = $5, true) \
        and (",
    super::cancel_requester::not_by_requester!(),
    " or a.detail->>'causeMessageId' = $5))"
);

/// 이 턴이 정말 멈춰졌는가. `cause` 는 그 턴을 띄운 글. 못 읽으면 기록이 없는 것으로 친다 — 글은 보통 실패로 선다.
pub async fn stopped(
    pool: &PgPool,
    agent: &str,
    channel: &str,
    thread: &str,
    cause: Option<&str>,
) -> bool {
    let start = sqlx::query_scalar::<_, Option<i64>>(TURN_START_SQL)
        .bind(agent)
        .bind(thread)
        .bind(cause)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| {
            log("turn start", &e);
            None
        });
    let since = start.unwrap_or_else(|| super::msg_post::now_ms() - KEEP_MS);
    if super::relay::process_relay()
        .is_some_and(|hub| hub.stopped_turn(agent, channel, thread, cause, since - SKEW_MS))
    {
        return true;
    }
    sqlx::query_scalar::<_, bool>(RECORDED_SQL)
        .bind(agent)
        .bind(channel)
        .bind(thread)
        .bind(since)
        .bind(cause)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| {
            log("audit", &e);
            false
        })
}

fn log(what: &str, e: &sqlx::Error) {
    eprintln!("message.fail: stop record {what} read failed: {e}");
}
