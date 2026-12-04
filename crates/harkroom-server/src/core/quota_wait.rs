//! s245 W-B — 한도 대기 길. 「기다리면 풀리는」 실패(API 키 하루 상한 `key_cap`, 러너가 풀리는 때를 실은 구독 한도)는
//! 실패로 닫지 않고 기다림으로 남긴다: 실패 글은 그대로 서되 위임 의무를 닫지 않고, 풀리는 때에 대기 줄 + 예약 행
//! (`turn.wake` 와 같은 꼴)을 세운다. 턴 끝 판정은 걸린 예약을 기다림으로 읽는다(`turn_end_judge`).
//!
//! 스위치 `HARKROOM_QUOTA_WAIT=on`(기본 꺼짐). 꺼져 있으면 실패 글은 지금처럼 의무를 닫는다.
//! 사람의 새 발화 없이 이어진 대기가 `turn.wake` 의 연속 상한(20)에 닿으면 더 기다리지 않고 지금처럼 닫는다([`capped`]).
//! 풀리는 때는 서버가 정한다 — 러너가 실은 값은 [`MIN_WAIT_MS`]~[`MAX_WAIT_MS`] 안으로 자른다(턴이 스스로 건 예약의 상한과 같다).

use super::audience::audience_for;
use super::msg_post::{
    Origin, Outcome, PostBody, PostState, channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use serde_json::{Map, Value, json};

/// 가장 이른 깨움 — `turn.wake` 의 하한과 같다.
pub const MIN_WAIT_MS: i64 = 60_000;
/// 가장 늦은 깨움 — 하루. 키 상한은 다음 KST 자정이라 늘 이 안이다.
pub const MAX_WAIT_MS: i64 = 86_400_000;

/// `on` 만 켠다(대소문자·앞뒤 공백 무시).
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("on")
    )
}

pub fn switch_from_env() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::QUOTA_WAIT))
}

/// 기다림의 갈래.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// API 키 하루 상한 — 다음 KST 자정에 풀린다(`key_budget::next_reset_ms`).
    KeyCap,
    /// 러너가 풀리는 때(`waitUntil`)를 실은 실패 — 구독 한도.
    Until(i64),
}

impl Wait {
    fn tag(self) -> &'static str {
        match self {
            Wait::KeyCap => "key_cap",
            Wait::Until(_) => "quota",
        }
    }
}

/// 이 실패가 기다림인가(순수) — 살아 있는 표지가 `provider_lane` + `key_cap` 이거나, 러너가 풀리는 때를 실었을 때.
/// 키 상한이 먼저다(그때는 서버가 아는 자정이 정본이다).
pub fn classify(
    code: Option<&str>,
    lane: Option<&str>,
    wait_until_ms: Option<i64>,
) -> Option<Wait> {
    if code == Some("provider_lane") && lane == Some("key_cap") {
        return Some(Wait::KeyCap);
    }
    wait_until_ms.map(Wait::Until)
}

/// 깨울 시각(ms, 순수) — 하한·상한 안으로 자른다.
pub fn wake_at_ms(w: Wait, now: i64) -> i64 {
    let at = match w {
        Wait::KeyCap => super::key_budget::next_reset_ms(now),
        Wait::Until(ms) => ms,
    };
    at.clamp(now + MIN_WAIT_MS, now + MAX_WAIT_MS)
}

/// 대기 줄 본문(순수) — 에이전트가 깨어나 읽는 사유다.
pub fn line_body(w: Wait) -> &'static str {
    match w {
        Wait::KeyCap => "API 키 하루 상한에 닿아 기다린다 — 상한이 풀리는 때 하던 일을 이어서 한다",
        Wait::Until(_) => "사용 한도에 닿아 기다린다 — 한도가 풀리는 때 하던 일을 이어서 한다",
    }
}

/// 대기 줄 meta(순수) — `turn.wake` 의 `wake` 에 갈래 표지 `quotaWait` 하나를 더한 것.
pub fn line_meta(w: Wait, wake_at: &str) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("wake"));
    meta.insert(
        "wake".into(),
        json!({ "wakeAt": wake_at, "reason": line_body(w), "quotaWait": w.tag() }),
    );
    meta
}

/// 그 스레드에 이 에이전트의 한도 대기 예약이 이미 걸려 있는가 — `$1` 에이전트, `$2` 스레드 뿌리.
/// 같은 한도에 턴이 여러 번 부딪혀도 대기 줄은 하나다(턴이 스스로 건 다른 예약은 세지 않는다).
pub const PENDING_SQL: &str = "select exists (select 1 from agent_wake k join message m on m.id = k.message_id \
     where k.account_id = $1::uuid and k.fired_at is null and k.canceled_at is null \
       and coalesce(m.thread_root_id, m.id) = $2::uuid and m.meta->'wake' ? 'quotaWait')";

/// 이 스레드에서 사람의 새 발화 없이 이미 연속 상한만큼 기다렸는가 — `turn.wake` 와 같은 셈·같은 상한이다
/// (한도 대기 줄도 kind `wake` 라 같은 수에 든다). 닿았으면 더 기다리지 않고 실패로 닫아 사람에게 보인다.
/// 못 읽으면 닿은 것으로 본다 — 상한 없는 되풀이 깨움보다 닫는 쪽이 안전하다.
pub async fn capped(pool: &sqlx::PgPool, thread: &str, agent: &str) -> bool {
    let n: sqlx::Result<i32> = sqlx::query_scalar(super::mcp::turn_wake::consecutive_sql())
        .bind(thread)
        .bind(agent)
        .fetch_one(pool)
        .await;
    match n {
        Ok(n) => n >= super::mcp::turn_wake::MAX_CONSECUTIVE_WAKES,
        Err(e) => {
            eprintln!("quota wait: consecutive wake count for {thread} failed: {e}");
            true
        }
    }
}

/// 예약 행 — `$1` 담당, `$2` 채널, `$3` 대기 줄, `$4` 깨울 시각(대기 줄 meta 의 `wakeAt` 과 같은 값).
const WAKE_SQL: &str = "insert into agent_wake (account_id, channel_id, message_id, wake_at) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::timestamptz)";

/// 대기 줄 + 예약 행. 줄이 올라갔으면 `true`, 이미 걸려 있어 올리지 않았으면 `false`.
/// 작성자는 그 에이전트다(목적 루프의 다시 부름 줄과 같다) — 사람 글 갈래를 타지 않고, 깨어난 턴은 사람 턴으로 읽히지 않는다.
pub async fn schedule(
    st: &PostState,
    channel: &str,
    thread: &str,
    agent: &str,
    w: Wait,
) -> sqlx::Result<bool> {
    let pending: bool = sqlx::query_scalar(PENDING_SQL)
        .bind(agent)
        .bind(thread)
        .fetch_one(&st.write)
        .await?;
    if pending {
        return Ok(false);
    }
    let wake_at = iso_ms(wake_at_ms(w, now_ms()));
    let audience = audience_for(&st.write, channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, channel).await?;
    let input = PostBody {
        body: line_body(w).to_owned(),
        attachment_ids: Vec::new(),
        thread_root: Some(thread.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta: line_meta(w, &wake_at),
        wake: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let posted = post_in_tx(
        st, channel, agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let Outcome::Posted { row, .. } = posted else {
        return Ok(false);
    };
    let Some(message) = serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|m| m.get("id").and_then(Value::as_str).map(str::to_owned))
    else {
        return Ok(false);
    };
    sqlx::query(WAKE_SQL)
        .bind(agent)
        .bind(channel)
        .bind(&message)
        .bind(&wake_at)
        .execute(&st.write)
        .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_is_on_only() {
        assert!(parse_switch(Some(" ON ")));
        for off in [None, Some(""), Some("shadow"), Some("off"), Some("1")] {
            assert!(!parse_switch(off), "{off:?}");
        }
    }

    #[test]
    fn key_cap_wins_and_plain_failures_do_not_wait() {
        assert_eq!(
            classify(Some("provider_lane"), Some("key_cap"), Some(5)),
            Some(Wait::KeyCap)
        );
        assert_eq!(classify(None, None, Some(5)), Some(Wait::Until(5)));
        // 표지가 죽었거나 다른 표지에 붙은 key_cap 은 기다림이 아니다.
        assert_eq!(classify(None, Some("key_cap"), None), None);
        assert_eq!(classify(Some("account_gate"), Some("key_cap"), None), None);
        assert_eq!(
            classify(Some("provider_lane"), Some("forbidden"), None),
            None
        );
    }

    #[test]
    fn wake_time_is_clamped() {
        let now = 1_796_358_008_000;
        // 키 상한 — 다음 KST 자정.
        assert_eq!(wake_at_ms(Wait::KeyCap, now), 1_796_396_400_000);
        // 지난 시각·너무 먼 시각은 하한·상한으로.
        assert_eq!(wake_at_ms(Wait::Until(0), now), now + MIN_WAIT_MS);
        assert_eq!(wake_at_ms(Wait::Until(i64::MAX), now), now + MAX_WAIT_MS);
        assert_eq!(wake_at_ms(Wait::Until(now + 120_000), now), now + 120_000);
        // 자정 직전의 키 상한도 하한은 지킨다.
        assert_eq!(
            wake_at_ms(Wait::KeyCap, 1_796_396_399_999),
            1_796_396_399_999 + MIN_WAIT_MS
        );
    }

    #[test]
    fn line_meta_is_a_wake_line_with_a_tag() {
        let m = Value::Object(line_meta(Wait::KeyCap, "2026-12-04T15:00:00.000Z"));
        assert_eq!(m["kind"], "wake");
        assert_eq!(m["wake"]["wakeAt"], "2026-12-04T15:00:00.000Z");
        assert_eq!(m["wake"]["quotaWait"], "key_cap");
        assert_eq!(
            Value::Object(line_meta(Wait::Until(1), "x"))["wake"]["quotaWait"],
            "quota"
        );
    }
}
