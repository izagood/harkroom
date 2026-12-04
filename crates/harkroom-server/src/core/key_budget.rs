//! 키 하루 상한 그림자(KB3) — **기록만 한다.** 자격 고르기·값 내주기·임대·응답은 하나도 고치지 않는다.
//!
//! - 자리: 턴이 쓸 키가 정해지는 자리(`POST /agent/exec-combo/credential` 이 키 줄의 값을 내준 **뒤**,
//!   `agent_combo_credential::turn_chosen`). 그 턴이 실제 쓸 키를 아는 유일한 자리다. 풀·로컬 줄은 세지 않는다.
//! - 재는 것([`USAGE_SQL`]): 그 키(자격 줄 id)로 **오늘**(KST 자정부터) 적힌 턴 토큰 줄(`turn.tokens`, KB1 이 붙인
//!   `detail.credentialId`)의 **가중 토큰** 합. 비율은 [`WEIGHTS`] — 단가 표 없이 고정 비율이다.
//!   토큰 수는 러너가 말한 값이다 — 비용 상한일 뿐 보안 경계가 아니다. 도는 중인 턴은 합에 없다(끝나야 줄이 남는다).
//! - 상한: [`CAP_ENV`] 하나(모든 키에 같은 값). **없으면 판정 자체를 하지 않는다** — 읽지도 적지도 않는다.
//! - 측정 [`KIND_KEY_BUDGET`] 한 줄: `detail.branch`([`branch`]) 는 상한 아래면 `pass`, 닿았는데 그 턴을 깨운 글이
//!   사람 것이면 `human_pass`(사람이 직접 부른 턴은 막지 않는다), 아니면 `would_refuse`. `value` 는 `would_refuse` 면 1.
//!   `ref_id` 는 임대 id, `detail.used`·`detail.cap`·`detail.humanCaused`·`detail.credentialId`.
//! - 켬: 스위치 [`SWITCH_ENV`](`shadow`·`on`, 없으면 꺼짐)이고 [`KEY_BUDGET_PRIVILEGES`] 가 다 있을 때(`main.rs`).
//!   `on` 도 지금은 그림자다 — 거절 갈래는 기다림 길과 함께 들어온다.
use super::measure;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_KEY_BUDGET";
/// 키 하나의 하루 가중 토큰 상한. 없으면 판정하지 않는다 — 기본값은 두지 않는다.
pub const CAP_ENV: &str = "HARKROOM_KEY_DAILY_TOKEN_CAP";
/// 상한으로 받는 가장 큰 값.
pub const CAP_MAX: i64 = 1_000_000_000_000_000;
/// 측정 종류.
pub const KIND_KEY_BUDGET: &str = "key.budget_shadow";

/// 가중 비율(백분율) — input 1 · output 5 · cacheWrite 1.25 · cacheRead 0.1. [`USAGE_SQL`] 과 [`weighted`] 가 같은 값을 쓴다.
pub const WEIGHTS: [(&str, i64); 4] = [
    ("input", 100),
    ("output", 500),
    ("cacheWrite", 125),
    ("cacheRead", 10),
];

/// 읽기에 드는 권한. 측정 표는 기록이 이미 읽고, 임대·글·계정 칸은 턴 임대 발급이 이미 읽는다.
pub const KEY_BUDGET_PRIVILEGES: &[(&str, &str)] = &[
    ("measure_event", "SELECT"),
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("message.id", "SELECT"),
    ("message.author_id", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
];

/// 그 키로 오늘(KST 자정부터) 쓴 가중 토큰 — `$1` 자격 줄 id(글자). 언제나 한 줄.
/// 칸 값은 기록할 때 0..=2e9 의 수로만 들어간다(`measure::turn_tokens_event`).
pub const USAGE_SQL: &str = "select (coalesce(sum( \
         coalesce((detail->>'input')::int8, 0) * 100 \
       + coalesce((detail->>'output')::int8, 0) * 500 \
       + coalesce((detail->>'cacheWrite')::int8, 0) * 125 \
       + coalesce((detail->>'cacheRead')::int8, 0) * 10), 0) / 100)::int8 \
       from measure_event \
      where kind = 'turn.tokens' \
        and created_at >= (date_trunc('day', now() at time zone 'Asia/Seoul') at time zone 'Asia/Seoul') \
        and detail->>'credentialId' = $1";

/// 그 임대의 턴을 깨운 글이 사람 것인가 — `$1` 임대 id, `$2` 그 임대의 에이전트. 임대가 그 에이전트 것이 아니면 0줄.
pub const HUMAN_CAUSE_SQL: &str = "select a.kind = 'human' \
       from secret_turn_lease l \
       join message m on m.id = l.cause_message_id \
       join account a on a.id = m.author_id \
      where l.id = $1::uuid and l.agent_id = $2::uuid";

/// 토큰 줄 하나의 가중 토큰(순수) — [`USAGE_SQL`] 이 줄마다 더하는 값의 100배(나누기는 합에서 한 번 한다).
pub fn weighted(input: i64, output: i64, cache_write: i64, cache_read: i64) -> i64 {
    [input, output, cache_write, cache_read]
        .iter()
        .zip(WEIGHTS.iter())
        .fold(0i64, |acc, (n, (_, w))| {
            acc.saturating_add(n.saturating_mul(*w))
        })
}

/// 상한 글자 → 값(순수). 1..=[`CAP_MAX`] 의 숫자만 받는다 — 그 밖(없음·빈 값·`0`·글자)은 상한 없음.
pub fn parse_cap(raw: Option<&str>) -> Option<i64> {
    let s = raw?.trim();
    if s.is_empty() || s.len() > 16 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok().filter(|n| (1..=CAP_MAX).contains(n))
}

/// 환경에서 읽은 상한(프로세스에 한 번).
pub fn cap_from_env() -> Option<i64> {
    parse_cap(crate::env_once::get(&crate::env_once::KEY_DAILY_TOKEN_CAP))
}

/// 스위치 글자 → 켜졌는가(순수). `shadow`·`on` 만 켠다 — `on` 도 지금은 그림자다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

/// 환경에서 읽은 스위치.
pub fn switch_from_env() -> bool {
    parse_switch(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// 판정의 갈래(순수). `used` 는 오늘 이미 쓴 가중 토큰, `human` 은 이 턴을 깨운 글이 사람 것인가.
pub fn branch(used: i64, cap: i64, human: bool) -> &'static str {
    if used < cap {
        "pass"
    } else if human {
        "human_pass"
    } else {
        "would_refuse"
    }
}

/// 키가 정해진 턴 하나.
#[derive(Debug, Clone, Copy)]
pub struct Turn<'a> {
    pub lease_id: &'a str,
    pub agent_id: &'a str,
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
    /// 그 턴이 쓸 키의 자격 줄 id.
    pub credential_id: &'a str,
}

/// 측정 한 줄(순수). `human` 은 깨운 글의 저자가 사람인가(못 읽었으면 `None` — 판정에서는 사람 아님으로 본다).
pub fn event(t: Turn<'_>, used: i64, cap: i64, human: Option<bool>) -> measure::Event {
    let b = branch(used, cap, human.unwrap_or(false));
    measure::Event {
        kind: KIND_KEY_BUDGET,
        account_id: Some(t.agent_id.to_string()),
        channel_id: Some(t.channel_id.to_string()),
        thread_root_id: Some(t.thread_root_id.to_string()),
        ref_id: Some(t.lease_id.to_string()),
        value: Some(i64::from(b == "would_refuse")),
        detail: Some(json!({
            "branch": b,
            "used": used,
            "cap": cap,
            "humanCaused": human,
            "credentialId": t.credential_id,
        })),
    }
}

/// 턴 하나의 측정 줄 — 오늘 쓴 양과 깨운 글의 저자를 읽고 [`event`] 로.
pub async fn observe(pool: &PgPool, t: Turn<'_>, cap: i64) -> sqlx::Result<measure::Event> {
    let used: i64 = sqlx::query_scalar(USAGE_SQL)
        .bind(t.credential_id)
        .fetch_one(pool)
        .await?;
    let human: Option<bool> = sqlx::query_scalar(HUMAN_CAUSE_SQL)
        .bind(t.lease_id)
        .bind(t.agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(event(t, used, cap, human))
}

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 그림자 측정을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 키 값을 내준 뒤 부른다 — 기다리지 않는다. 꺼져 있거나 상한이 없거나 런타임 밖이면 아무것도 하지 않는다.
/// 실패는 로그 한 줄(오류 갈래만)로 삼킨다.
pub fn turn_key(t: Turn<'_>) {
    let Some(pool) = POOL.get() else { return };
    let Some(cap) = cap_from_env() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (lease, agent, channel, root, credential) = (
        t.lease_id.to_string(),
        t.agent_id.to_string(),
        t.channel_id.to_string(),
        t.thread_root_id.to_string(),
        t.credential_id.to_string(),
    );
    rt.spawn(async move {
        let t = Turn {
            lease_id: &lease,
            agent_id: &agent,
            channel_id: &channel,
            thread_root_id: &root,
            credential_id: &credential,
        };
        match observe(pool, t, cap).await {
            Ok(e) => measure::record(e),
            Err(err) => eprintln!(
                "front: key budget shadow skipped ({})",
                err.as_database_error().map_or("io", |_| "db")
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Turn<'static> = Turn {
        lease_id: "11111111-1111-4111-8111-111111111111",
        agent_id: "22222222-2222-4222-8222-222222222222",
        channel_id: "33333333-3333-4333-8333-333333333333",
        thread_root_id: "44444444-4444-4444-8444-444444444444",
        credential_id: "55555555-5555-4555-8555-555555555555",
    };

    #[test]
    fn cap_takes_only_positive_digits() {
        assert_eq!(parse_cap(Some("1")), Some(1));
        assert_eq!(parse_cap(Some(" 2000000 ")), Some(2_000_000));
        assert_eq!(parse_cap(Some("1000000000000000")), Some(CAP_MAX));
        for bad in ["", "0", "-1", "1.5", "1e6", "abc", "1000000000000001"] {
            assert_eq!(parse_cap(Some(bad)), None, "{bad}");
        }
        assert_eq!(parse_cap(None), None);
    }

    #[test]
    fn switch_is_shadow_or_on() {
        assert!(parse_switch(Some("shadow")));
        assert!(parse_switch(Some(" ON ")));
        for off in [None, Some(""), Some("off"), Some("1"), Some("true")] {
            assert!(!parse_switch(off), "{off:?}");
        }
    }

    #[test]
    fn branch_refuses_only_agent_caused_turns_at_the_cap() {
        assert_eq!(branch(0, 10, false), "pass");
        assert_eq!(branch(9, 10, false), "pass");
        assert_eq!(branch(10, 10, false), "would_refuse");
        assert_eq!(branch(10, 10, true), "human_pass");
        assert_eq!(branch(11, 10, true), "human_pass");
    }

    #[test]
    fn weights_match_the_sql() {
        // input 1 · output 5 · cacheWrite 1.25 · cacheRead 0.1 (백분율).
        assert_eq!(weighted(1, 0, 0, 0), 100);
        assert_eq!(weighted(0, 1, 0, 0), 500);
        assert_eq!(weighted(0, 0, 1, 0), 125);
        assert_eq!(weighted(0, 0, 0, 1), 10);
        assert_eq!(weighted(100, 20, 8, 1000) / 100, 100 + 100 + 10 + 100);
        for (name, w) in WEIGHTS {
            let term = format!("(detail->>'{name}')::int8, 0) * {w}");
            assert!(
                USAGE_SQL.contains(&format!("{term} ")) || USAGE_SQL.contains(&format!("{term})")),
                "{name}"
            );
        }
    }

    #[test]
    fn event_carries_the_verdict() {
        let e = event(T, 12, 10, Some(false));
        assert_eq!(e.kind, KIND_KEY_BUDGET);
        assert_eq!(e.value, Some(1));
        assert_eq!(e.ref_id.as_deref(), Some(T.lease_id));
        let d = e.detail.unwrap();
        assert_eq!(d["branch"], "would_refuse");
        assert_eq!(d["used"], 12);
        assert_eq!(d["cap"], 10);
        assert_eq!(d["credentialId"], T.credential_id);
        // 깨운 글을 못 읽었으면 사람 아님으로 본다.
        let e = event(T, 12, 10, None);
        assert_eq!(e.detail.unwrap()["branch"], "would_refuse");
        let e = event(T, 12, 10, Some(true));
        assert_eq!(e.value, Some(0));
        assert_eq!(e.detail.unwrap()["branch"], "human_pass");
        assert_eq!(event(T, 3, 10, None).detail.unwrap()["branch"], "pass");
    }
}
