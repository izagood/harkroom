//! 키 하루 상한(KB3 그림자 · KB4 거절). `shadow` 는 **기록만 한다** — 자격 고르기·값 내주기·임대·응답은 하나도 고치지 않는다.
//! `on` 은 상한에 닿은 키의 값을 내주기 **전에** 그 턴을 `key_cap` 으로 거절한다([`gate`]).
//! **비용 상한이지 보안 경계가 아니다** — 토큰 수는 러너가 말한 값이고, 줄을 안 보내면 합에서 빠진다. 실제 지출 상한은 공급자 쪽 한도다.
//!
//! - 자리: 턴이 쓸 키가 정해지는 자리(`POST /agent/exec-combo/credential`, `agent_combo_credential::turn_chosen`).
//!   그 턴이 실제 쓸 키를 아는 유일한 자리다. 풀·로컬 줄은 세지 않는다. 그림자는 값을 내준 **뒤**, 거절은 값 사슬 **앞**이다.
//! - 재는 것([`USAGE_SQL`]): 그 키(자격 줄 id)로 **오늘**(KST 자정부터) 적힌 턴 토큰 줄(`turn.tokens`, KB1 이 붙인
//!   `detail.credentialId`)의 **가중 토큰** 합. 비율은 [`WEIGHTS`] — 단가 표 없이 고정 비율이다.
//!   **임대 하나에 한 줄만** 센다(그 임대의 가장 먼저 적힌 줄) — 한 임대로 줄을 여러 번 보내 같은 키를 쓰는 다른
//!   에이전트의 턴을 거절시키지 못하게 한다. 도는 중인 턴은 합에 없다(끝나야 줄이 남는다).
//!   소유자가 시키지 않은 턴은 모델 중계가 센 값을 오퍼레이터가 따로 알린다 — 그런 임대는 두 값 가운데 큰 쪽을 센다
//!   ([`USAGE_WITH_RELAY_SQL`]). 이 값은 도는 중에도 는다.
//! - 상한: [`CAP_ENV`] 하나(모든 키에 같은 값). **없으면 판정 자체를 하지 않는다** — 읽지도 적지도 않는다.
//! - 측정 [`KIND_KEY_BUDGET`] 한 줄: `detail.branch`([`branch`]) 는 상한 아래면 `pass`, 닿았는데 사람이 직접 부른
//!   턴이면 `human_pass`(막지 않는다), 아니면 `would_refuse`(그림자)·`refused`(`on`). `value` 는 뒤 둘이면 1.
//!   `ref_id` 는 임대 id, `detail.used`·`detail.cap`·`detail.humanCaused`·`detail.credentialId`·`detail.enforced`.
//! - 사람이 직접 부른 턴([`HUMAN_CAUSE_SQL`]): 깨운 글이 살아 있는 사람 계정의 사용자 글이고 자동화 글이 아니며,
//!   그 임대가 그 글로 나온 **첫 임대**일 때만. 같은 글로 다시 나온 임대(결말 깨움·기한 알림·다시 주기)는 사람 턴이 아니다.
//! - 켬: 스위치 [`SWITCH_ENV`](`shadow`·`on`, 없으면 꺼짐)이고 [`KEY_BUDGET_PRIVILEGES`] 가 다 있을 때(`main.rs`).
//!   `on` 은 [`KEY_REFUSE_PRIVILEGES`] 도 있어야 한다 — 없으면 토큰 줄에 키 꼬리표가 붙지 않아 합이 비므로 그림자로 내려간다.
//! - 거절 판정이 읽지 못하면(DB 오류) **통과**시킨다 — 비용 상한이 턴을 막는 장애가 되지 않게.
//! - 소유자가 시키지 않은 턴([`Turn::others`] — `HARKROOM_RELAY_OTHERS` 가 켜진 에이전트에서만 참이 된다)은 사람이 직접 불러도
//!   상한에 닿으면 거절하고, 판정을 읽지 못하면 오류로 돌려준다(상한 답이 아니다 — 표지를 남기지 않고 다시 물을 수 있다).
use super::measure;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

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
    ("message.kind", "SELECT"),
    ("message.meta", "SELECT"),
    ("secret_turn_lease.created_at", "SELECT"),
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
];

/// 거절(`on`)에 더 드는 권한 — 임대에 그 턴의 자격 줄을 적는 칸. 이것이 없으면 토큰 줄에 키 꼬리표가 안 붙어
/// 합이 늘 0 이다(거절이 조용히 안 걸린다).
pub const KEY_REFUSE_PRIVILEGES: &[(&str, &str)] = &[("secret_turn_lease.credential_id", "UPDATE")];

/// 상한에 닿은 키를 서버가 거절할 때의 코드 — 러너가 실패 글의 `laneCode` 로 그대로 싣는다.
pub const KEY_CAP_CODE: &str = "key_cap";

/// 러너가 알린 오늘 줄 — 임대마다 가장 먼저 적힌 한 줄의 가중 토큰(100배)과 그 임대.
macro_rules! runner_lines {
    () => {
        "select distinct on (coalesce(detail->>'turnLeaseId', id::text)) detail->>'turnLeaseId' as lease, ( \
         coalesce((detail->>'input')::int8, 0) * 100 \
       + coalesce((detail->>'output')::int8, 0) * 500 \
       + coalesce((detail->>'cacheWrite')::int8, 0) * 125 \
       + coalesce((detail->>'cacheRead')::int8, 0) * 10 ) as w \
       from measure_event \
      where kind = 'turn.tokens' \
        and created_at >= (date_trunc('day', now() at time zone 'Asia/Seoul') at time zone 'Asia/Seoul') \
        and detail->>'credentialId' = $1 \
      order by coalesce(detail->>'turnLeaseId', id::text), created_at, id"
    };
}

/// 그 키로 오늘(KST 자정부터) 쓴 가중 토큰 — `$1` 자격 줄 id(글자). 언제나 한 줄.
/// 칸 값은 기록할 때 0..=2e9 의 수로만 들어간다(`measure::turn_tokens_event`).
/// 임대(`detail.turnLeaseId`)마다 가장 먼저 적힌 한 줄만 더한다 — 키 꼬리표는 임대에서 붙으므로 꼬리표가 있는 줄에는 늘 임대 id 가 있다.
pub const USAGE_SQL: &str = concat!(
    "select (coalesce(sum(t.w), 0) / 100)::int8 from (",
    runner_lines!(),
    ") t"
);

/// [`USAGE_SQL`] 에 중계가 센 값([`super::relay_usage`])을 합친 것 — 중계 값은 그대로 더하고, 러너 줄은 그 임대의 중계 값보다
/// 큰 만큼만 더한다. 견주는 중계 값은 날짜·비밀을 가리지 않은 임대 전체의 합이다(자정을 넘긴 임대의 러너 줄은 임대 전체의 값이다).
/// 그 표의 권한이 있을 때만 쓴다([`enable_relay_sum`]).
pub const USAGE_WITH_RELAY_SQL: &str = concat!(
    "select (( \
       (select coalesce(sum(greatest(t.w - coalesce( \
                 (select sum(r.input * 100 + r.output * 500 + r.cache_write * 125 + r.cache_read * 10) \
                    from model_relay_usage r where r.lease_id = t.lease::uuid), 0), 0)), 0) from (",
    runner_lines!(),
    ") t) \
     + (select coalesce(sum(u.input * 100 + u.output * 500 + u.cache_write * 125 + u.cache_read * 10), 0) \
          from model_relay_usage u \
         where u.credential_id = $1::uuid and u.day = (now() at time zone 'Asia/Seoul')::date) \
     ) / 100)::int8"
);

static RELAY_SUM: AtomicBool = AtomicBool::new(false);

/// 하루 합에 중계가 센 값을 넣는다(기동 때, 표 권한이 다 있을 때만).
pub fn enable_relay_sum() {
    RELAY_SUM.store(true, Ordering::Relaxed);
}

fn usage_sql() -> &'static str {
    if RELAY_SUM.load(Ordering::Relaxed) {
        USAGE_WITH_RELAY_SQL
    } else {
        USAGE_SQL
    }
}

/// 그 임대의 턴을 사람이 직접 불렀는가 — `$1` 임대 id, `$2` 그 임대의 에이전트. 임대가 그 에이전트 것이 아니면 0줄.
/// 사람 원인 판정은 머지·권한 카드와 같은 꼴이다(살아 있는 사람 계정 · 사용자 글 · 자동화 글 아님).
/// 거기에 「그 글로 나온 첫 임대」를 더한다 — 같은 글로 뒤에 나온 임대는 에이전트 쪽 다시 깨움이다.
pub const HUMAN_CAUSE_SQL: &str = "select (a.kind = 'human' and m.kind = 'user' and not (m.meta ? 'automation') \
            and a.deleted_at is null and a.disabled_at is null \
            and not exists (select 1 from secret_turn_lease p \
                             where p.agent_id = l.agent_id and p.cause_message_id = l.cause_message_id \
                               and p.id <> l.id and p.created_at <= l.created_at)) \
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

/// 지금 상한 — DB(`workspace_profile.key_daily_token_cap`, ⑤-a) → env → 없음.
pub fn cap_from_env() -> Option<i64> {
    use super::workspace_limits as wl;
    wl::num_or_env(
        wl::snapshot().ws.key_daily_token_cap,
        wl::KEY_CAP_RANGE,
        crate::env_once::get(&crate::env_once::KEY_DAILY_TOKEN_CAP),
        parse_cap,
    )
}

/// 스위치의 두 단계.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 기록만.
    Shadow,
    /// 상한에 닿으면 거절.
    On,
}

/// 스위치 글자 → 단계(순수). `shadow`·`on` 만 켠다.
pub fn parse_mode(raw: Option<&str>) -> Option<Mode> {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Some(Mode::Shadow),
        Some("on") => Some(Mode::On),
        _ => None,
    }
}

/// 환경에서 읽은 스위치.
pub fn mode_from_env() -> Option<Mode> {
    parse_mode(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// 판정의 갈래(순수). `used` 는 오늘 이미 쓴 가중 토큰, `human` 은 사람이 직접 부른 턴인가, `enforced` 는 거절 단계인가.
pub fn branch(used: i64, cap: i64, human: bool, enforced: bool) -> &'static str {
    if used < cap {
        "pass"
    } else if human {
        "human_pass"
    } else if enforced {
        "refused"
    } else {
        "would_refuse"
    }
}

/// 다음 KST 자정(ms) — 하루 합이 0 으로 돌아가는 때(순수). KST 는 서머타임이 없다.
pub fn next_reset_ms(now_ms: i64) -> i64 {
    const DAY: i64 = 86_400_000;
    const KST: i64 = 9 * 3_600_000;
    (now_ms + KST).div_euclid(DAY) * DAY + DAY - KST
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
    /// 소유자가 시키지 않은 턴인가(시킨 사람을 모르는 턴 포함). 참이면 사람이 직접 부른 턴도 상한을 지난다.
    pub others: bool,
}

/// 측정 한 줄(순수). `human` 은 사람이 직접 부른 턴인가(못 읽었으면 `None` — 판정에서는 사람 아님으로 본다).
pub fn event(
    t: Turn<'_>,
    used: i64,
    cap: i64,
    human: Option<bool>,
    enforced: bool,
) -> measure::Event {
    let b = branch(used, cap, human.unwrap_or(false) && !t.others, enforced);
    let mut detail = json!({
        "branch": b,
        "used": used,
        "cap": cap,
        "humanCaused": human,
        "credentialId": t.credential_id,
        "enforced": enforced,
    });
    if t.others {
        detail["others"] = json!(true);
    }
    measure::Event {
        kind: KIND_KEY_BUDGET,
        account_id: Some(t.agent_id.to_string()),
        channel_id: Some(t.channel_id.to_string()),
        thread_root_id: Some(t.thread_root_id.to_string()),
        ref_id: Some(t.lease_id.to_string()),
        value: Some(i64::from(matches!(b, "would_refuse" | "refused"))),
        detail: Some(detail),
    }
}

/// 턴 하나의 측정 줄 — 오늘 쓴 양과 깨운 글의 저자를 읽고 [`event`] 로.
pub async fn observe(
    pool: &PgPool,
    t: Turn<'_>,
    cap: i64,
    enforced: bool,
) -> sqlx::Result<measure::Event> {
    let used: i64 = sqlx::query_scalar(usage_sql())
        .bind(t.credential_id)
        .fetch_one(pool)
        .await?;
    let human: Option<bool> = sqlx::query_scalar(HUMAN_CAUSE_SQL)
        .bind(t.lease_id)
        .bind(t.agent_id)
        .fetch_optional(pool)
        .await?;
    Ok(event(t, used, cap, human, enforced))
}

static STATE: OnceLock<(PgPool, Mode)> = OnceLock::new();

/// 그 키의 오늘 남은 가중 토큰(0 이상) — 모델 중계가 도는 중에 스스로 멈추는 데 쓴다. 거절 단계(`on`)이고 상한이 있을 때만 값이 있다.
/// 중계가 센 값은 [`enable_relay_sum`] 과 상관없이 넣는다 — 이 값을 받는 턴은 그 표에 줄이 있어야 키를 받는다.
pub async fn left(credential_id: &str) -> sqlx::Result<Option<i64>> {
    let Some((pool, Mode::On)) = STATE.get() else {
        return Ok(None);
    };
    let Some(cap) = cap_from_env() else {
        return Ok(None);
    };
    let used: i64 = sqlx::query_scalar(USAGE_WITH_RELAY_SQL)
        .bind(credential_id)
        .fetch_one(pool)
        .await?;
    Ok(Some(cap.saturating_sub(used).max(0)))
}

/// 판정을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool, mode: Mode) {
    let _ = STATE.set((pool, mode));
}

/// 거절 판정의 답.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Pass,
    /// 상한에 닿았고 통과시킬 턴(사람이 직접 불렀고 [`Turn::others`] 가 아님)이 아니다 — 값을 내주지 않는다.
    Refuse,
}

/// 측정 줄 → 답(순수). `refused` 갈래만 거절이다.
pub fn verdict(e: &measure::Event) -> Gate {
    let refused = e.detail.as_ref().is_some_and(|d| d["branch"] == "refused");
    if refused { Gate::Refuse } else { Gate::Pass }
}

/// 키 값 사슬 **앞**에서 부른다(`on` 일 때만 판정한다). 그림자·꺼짐·상한 없음은 바로 통과다.
/// 판정한 줄은 여기서 적는다 — `on` 에서는 [`turn_key`] 가 또 적지 않는다. 읽지 못하면 통과시키되,
/// 소유자가 시키지 않은 턴이면 그 오류를 돌려준다.
pub async fn gate(t: Turn<'_>) -> sqlx::Result<Gate> {
    let Some((pool, Mode::On)) = STATE.get() else {
        return Ok(Gate::Pass);
    };
    let Some(cap) = cap_from_env() else {
        return Ok(Gate::Pass);
    };
    match observe(pool, t, cap, true).await {
        Ok(e) => {
            let v = verdict(&e);
            measure::record(e);
            Ok(v)
        }
        Err(err) if t.others => Err(err),
        Err(err) => {
            eprintln!(
                "front: key budget gate skipped ({})",
                crate::db_trace::kind(&err)
            );
            Ok(Gate::Pass)
        }
    }
}

/// 키 값을 내준 뒤 부른다(그림자) — 기다리지 않는다. 꺼져 있거나 `on` 이거나 상한이 없거나 런타임 밖이면 아무것도 하지 않는다.
/// 실패는 로그 한 줄(오류 갈래만)로 삼킨다.
pub fn turn_key(t: Turn<'_>) {
    let Some((pool, Mode::Shadow)) = STATE.get() else {
        return;
    };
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
    let others = t.others;
    rt.spawn(async move {
        let t = Turn {
            lease_id: &lease,
            agent_id: &agent,
            channel_id: &channel,
            thread_root_id: &root,
            credential_id: &credential,
            others,
        };
        match observe(pool, t, cap, false).await {
            Ok(e) => measure::record(e),
            Err(err) => eprintln!(
                "front: key budget shadow skipped ({})",
                crate::db_trace::kind(&err)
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
        others: false,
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
        assert_eq!(parse_mode(Some("shadow")), Some(Mode::Shadow));
        assert_eq!(parse_mode(Some(" ON ")), Some(Mode::On));
        for off in [None, Some(""), Some("off"), Some("1"), Some("true")] {
            assert_eq!(parse_mode(off), None, "{off:?}");
        }
    }

    #[test]
    fn branch_refuses_only_agent_caused_turns_at_the_cap() {
        for enforced in [false, true] {
            assert_eq!(branch(0, 10, false, enforced), "pass");
            assert_eq!(branch(9, 10, false, enforced), "pass");
            assert_eq!(branch(10, 10, true, enforced), "human_pass");
            assert_eq!(branch(11, 10, true, enforced), "human_pass");
        }
        assert_eq!(branch(10, 10, false, false), "would_refuse");
        assert_eq!(branch(10, 10, false, true), "refused");
    }

    #[test]
    fn only_the_refused_branch_refuses() {
        assert_eq!(verdict(&event(T, 12, 10, Some(false), true)), Gate::Refuse);
        assert_eq!(verdict(&event(T, 12, 10, None, true)), Gate::Refuse);
        assert_eq!(verdict(&event(T, 12, 10, Some(true), true)), Gate::Pass);
        assert_eq!(verdict(&event(T, 9, 10, Some(false), true)), Gate::Pass);
        // 그림자 줄은 거절이 아니다.
        assert_eq!(verdict(&event(T, 12, 10, Some(false), false)), Gate::Pass);
    }

    #[test]
    fn a_turn_the_owner_did_not_ask_for_is_refused_even_when_a_person_called_it() {
        let o = Turn { others: true, ..T };
        for human in [Some(true), Some(false), None] {
            let e = event(o, 10, 10, human, true);
            assert_eq!(verdict(&e), Gate::Refuse, "{human:?}");
            assert_eq!(e.detail.unwrap()["others"], true);
            assert_eq!(verdict(&event(o, 9, 10, human, true)), Gate::Pass);
            // 그림자는 적기만 한다.
            let e = event(o, 10, 10, human, false);
            assert_eq!(verdict(&e), Gate::Pass);
            assert_eq!(e.detail.unwrap()["branch"], "would_refuse");
        }
        // 소유자 턴의 줄은 전과 같다.
        let d = event(T, 10, 10, Some(true), true).detail.unwrap();
        assert_eq!(d["branch"], "human_pass");
        assert!(d.get("others").is_none());
    }

    #[test]
    fn reset_is_the_next_kst_midnight() {
        // 2026-12-04T04:20:08Z(KST 13:20) → 2026-12-04T15:00:00Z(KST 12-05 00:00).
        assert_eq!(next_reset_ms(1_796_358_008_000), 1_796_396_400_000);
        // 자정 정각이면 다음 날 자정이다.
        assert_eq!(
            next_reset_ms(1_796_396_400_000),
            1_796_396_400_000 + 86_400_000
        );
        assert_eq!(next_reset_ms(1_796_396_399_999), 1_796_396_400_000);
    }

    #[test]
    fn human_cause_matches_the_established_shape() {
        for part in [
            "a.kind = 'human' and m.kind = 'user' and not (m.meta ? 'automation')",
            "a.deleted_at is null and a.disabled_at is null",
            "p.cause_message_id = l.cause_message_id",
            "l.agent_id = $2::uuid",
        ] {
            assert!(HUMAN_CAUSE_SQL.contains(part), "{part}");
        }
        // 임대당 한 줄.
        assert!(USAGE_SQL.contains("distinct on (coalesce(detail->>'turnLeaseId', id::text))"));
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
        // 중계 표의 칸도 같은 비율이다.
        for (col, name) in [
            ("input", "input"),
            ("output", "output"),
            ("cache_write", "cacheWrite"),
            ("cache_read", "cacheRead"),
        ] {
            let w = WEIGHTS.iter().find(|(n, _)| *n == name).unwrap().1;
            for t in ["u", "r"] {
                assert!(
                    USAGE_WITH_RELAY_SQL.contains(&format!("{t}.{col} * {w}")),
                    "{t}.{col}"
                );
            }
        }
    }

    #[test]
    fn event_carries_the_verdict() {
        let e = event(T, 12, 10, Some(false), false);
        assert_eq!(e.kind, KIND_KEY_BUDGET);
        assert_eq!(e.value, Some(1));
        assert_eq!(e.ref_id.as_deref(), Some(T.lease_id));
        let d = e.detail.unwrap();
        assert_eq!(d["branch"], "would_refuse");
        assert_eq!(d["used"], 12);
        assert_eq!(d["cap"], 10);
        assert_eq!(d["credentialId"], T.credential_id);
        assert_eq!(d["enforced"], false);
        // 깨운 글을 못 읽었으면 사람 아님으로 본다.
        let e = event(T, 12, 10, None, false);
        assert_eq!(e.detail.unwrap()["branch"], "would_refuse");
        let e = event(T, 12, 10, Some(true), false);
        assert_eq!(e.value, Some(0));
        assert_eq!(e.detail.unwrap()["branch"], "human_pass");
        assert_eq!(
            event(T, 3, 10, None, false).detail.unwrap()["branch"],
            "pass"
        );
        let e = event(T, 12, 10, Some(false), true);
        assert_eq!(e.value, Some(1));
        let d = e.detail.unwrap();
        assert_eq!(d["branch"], "refused");
        assert_eq!(d["enforced"], true);
    }
}
