//! 깨움 재전달(N4-1, 그림자) — 「전달됨」을 ack 가 아니라 **그 원인 글의 턴 임대 발급**으로 볼 때, ack 뒤
//! [`REDELIVER_AFTER_SECS`] 초 안에 임대가 서지 않은 깨움을 「되돌렸을 것」으로 **기록만** 한다.
//!
//! - 스위치 `HARKROOM_WAKE_REDELIVER`(`off`(기본) | `shadow`). `on` 은 아직 `shadow` 와 같다 — 실제로 `pending` 으로 되돌리는 것은
//!   다음 단계다. 이 모듈은 `wake`·`inbox`·임대를 고치지 않고 프레임도 다시 보내지 않는다.
//! - ack 시각은 깨움 전달 일꾼([`super::wake_deliver`])의 메모리에 쥔다(표에 칸을 더하지 않는다). 프로세스가 다시 뜨면 그 사이
//!   ack 는 재지 못한다 — 그림자라 받아들인다. 깨움 하나는 한 번만 판정한다(판정하면 메모리에서 뺀다).
//! - 세는 것: 판정 때 그 깨움이 아직 `delivered` 이고(읽혀서 닫혔으면 빠진다) 그 (에이전트, 원인 글)의 턴 임대가 하나도 없는 것.
//! - 줄 서 있는 것 가르기는 근삿값이다: 판정 순간 그 스레드의 스레드 임대가 살아 있는지(`threadBusy`)와 그 에이전트의 살아 있는
//!   턴 임대 수(`liveTurns`)를 같이 적는다. 409 로 거절된 잡기 자체(턴 상한·경로 대기)는 남는 기록이 없어 직접 가르지 못한다.
//! - 권한([`WAKE_REDELIVER_PRIVILEGES`])이 없으면 켜지 않는다(한 줄만 남긴다). 기록은 측정([`super::measure`])이 켜져 있을 때만 남는다.
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 스위치 환경 변수.
pub const SWITCH_ENV: &str = "HARKROOM_WAKE_REDELIVER";
/// ack 뒤 이만큼 안에 턴 임대가 없으면 「되돌렸을 것」(초) — 스레드 임대 길이와 같다.
pub const REDELIVER_AFTER_SECS: u64 = 90;
/// 쥐고 있는 ack 수 상한 — 넘으면 새 ack 를 재지 않는다(메모리가 자라지 않게).
pub const TRACK_CAP: usize = 5000;
/// 한 번에 판정하는 최대 수.
pub const JUDGE_BATCH: usize = 200;
/// 측정 종류 — `ref_id` 는 깨움 id, `value` 는 기다린 초, `detail` 에 `mode`·`reason`·`threadBusy`·`liveTurns`.
pub const KIND_WAKE_REDELIVER: &str = "wake.redeliver";

/// 판정 — `$1` 의 깨움 가운데 아직 `delivered` 이고 그 (에이전트, 원인 글)의 턴 임대가 없는 것.
pub const JUDGE_SQL: &str = "select w.id::text, w.account_id::text, w.channel_id::text, w.thread_root_id::text, w.reason, \
            exists (select 1 from agent_thread_claim c \
                     where c.agent_id = w.account_id and c.channel_id = w.channel_id \
                       and c.thread_root_id = w.thread_root_id and c.expires_at > now()), \
            (select count(*) from secret_turn_lease l \
              where l.agent_id = w.account_id and l.ended_at is null and l.expires_at > now()) \
       from wake w \
      where w.id = any($1::uuid[]) and w.state = 'delivered' \
        and not exists (select 1 from secret_turn_lease l \
                         where l.agent_id = w.account_id and l.cause_message_id = w.message_id)";

/// 판정이 읽는 권한(표.칸, 권한) — 전부 읽기다.
pub const WAKE_REDELIVER_PRIVILEGES: &[(&str, &str)] = &[
    ("wake", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("agent_thread_claim.agent_id", "SELECT"),
    ("agent_thread_claim.channel_id", "SELECT"),
    ("agent_thread_claim.thread_root_id", "SELECT"),
    ("agent_thread_claim.expires_at", "SELECT"),
];

/// 스위치 글자를 읽는다 — `shadow`·`on` 이 켬이다(둘 다 기록만). 없거나 모르는 값이면 꺼짐.
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("shadow" | "on")
    )
}

/// 판정에서 걸린 깨움 하나.
#[derive(Debug, Clone, PartialEq)]
pub struct Missed {
    pub wake_id: String,
    pub account_id: String,
    pub channel_id: Option<String>,
    pub thread_root_id: Option<String>,
    pub reason: String,
    pub thread_busy: bool,
    pub live_turns: i64,
}

/// ack 시각을 쥐는 판 — 깨움 전달 일꾼 하나가 혼자 쓴다.
#[derive(Debug, Default)]
pub struct Tracker {
    acked: HashMap<String, Instant>,
}

impl Tracker {
    /// ack 가 `delivered` 로 바꾼 깨움을 적는다. 이미 있으면 처음 시각을 지킨다. 상한을 넘으면 버린다.
    pub fn note(&mut self, wake_id: &str, at: Instant) {
        if self.acked.len() >= TRACK_CAP && !self.acked.contains_key(wake_id) {
            return;
        }
        self.acked.entry(wake_id.to_owned()).or_insert(at);
    }

    /// `after` 가 지난 것을 꺼낸다(최대 [`JUDGE_BATCH`] 개) — 꺼낸 것은 다시 나오지 않는다.
    pub fn take_due(&mut self, now: Instant, after: Duration) -> Vec<String> {
        let due: Vec<String> = self
            .acked
            .iter()
            .filter(|(_, at)| now.saturating_duration_since(**at) >= after)
            .map(|(id, _)| id.clone())
            .take(JUDGE_BATCH)
            .collect();
        for id in &due {
            self.acked.remove(id);
        }
        due
    }

    /// 쥐고 있는 수.
    pub fn len(&self) -> usize {
        self.acked.len()
    }

    /// 비었나.
    pub fn is_empty(&self) -> bool {
        self.acked.is_empty()
    }
}

type MissedRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    bool,
    i64,
);

/// `ids` 가운데 「되돌렸을 것」을 읽는다 — 아무것도 고치지 않는다.
pub async fn judge(pool: &PgPool, ids: &[String]) -> Result<Vec<Missed>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<MissedRow> = sqlx::query_as(JUDGE_SQL).bind(ids).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Missed {
            wake_id: r.0,
            account_id: r.1,
            channel_id: r.2,
            thread_root_id: r.3,
            reason: r.4,
            thread_busy: r.5,
            live_turns: r.6,
        })
        .collect())
}

/// 측정 한 줄 — 글 내용은 싣지 않는다.
pub fn event(m: &Missed) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_WAKE_REDELIVER,
        account_id: Some(m.account_id.clone()),
        channel_id: m.channel_id.clone(),
        thread_root_id: m.thread_root_id.clone(),
        ref_id: Some(m.wake_id.clone()),
        value: Some(REDELIVER_AFTER_SECS as i64),
        detail: Some(json!({
            "mode": "shadow",
            "reason": m.reason,
            "threadBusy": m.thread_busy,
            "liveTurns": m.live_turns,
        })),
    }
}

/// 한 번 훑는다 — 때가 된 ack 를 판정하고 걸린 것을 기록한다. 걸린 수.
pub async fn sweep(
    pool: &PgPool,
    tracker: &mut Tracker,
    now: Instant,
) -> Result<usize, sqlx::Error> {
    let due = tracker.take_due(now, Duration::from_secs(REDELIVER_AFTER_SECS));
    let missed = judge(pool, &due).await?;
    for m in &missed {
        super::measure::record(event(m));
    }
    Ok(missed.len())
}

/// 켤지 정한다 — 스위치와 권한을 본다. 깨움 전달 일꾼이 뜰 때 한 번 부른다.
pub async fn start(pool: &PgPool) -> bool {
    if !parse_switch(std::env::var(SWITCH_ENV).ok().as_deref()) {
        return false;
    }
    match crate::write::missing_in(pool, WAKE_REDELIVER_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("core: wake redeliver shadow");
            true
        }
        Ok(m) => {
            eprintln!("core: wake redeliver off (missing {})", m.join(", "));
            false
        }
        Err(_) => {
            eprintln!("core: wake redeliver off (privilege check failed)");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_is_off_unless_shadow_or_on() {
        assert!(!parse_switch(None));
        assert!(!parse_switch(Some("")));
        assert!(!parse_switch(Some("off")));
        assert!(!parse_switch(Some("1")));
        assert!(parse_switch(Some(" Shadow ")));
        assert!(parse_switch(Some("on")));
    }

    #[test]
    fn judge_reads_only() {
        assert!(JUDGE_SQL.starts_with("select "));
        for w in ["update ", "insert ", "delete ", "inbox"] {
            assert!(!JUDGE_SQL.contains(w), "{w}");
        }
        assert!(JUDGE_SQL.contains("w.state = 'delivered'"));
        assert!(JUDGE_SQL.contains("l.cause_message_id = w.message_id"));
        assert!(
            WAKE_REDELIVER_PRIVILEGES
                .iter()
                .all(|(_, p)| *p == "SELECT")
        );
    }

    #[test]
    fn tracker_judges_each_wake_once_after_the_window() {
        let t0 = Instant::now();
        let after = Duration::from_secs(REDELIVER_AFTER_SECS);
        let mut t = Tracker::default();
        t.note("a", t0);
        t.note("b", t0 + Duration::from_secs(60));
        // 같은 깨움을 다시 적어도 처음 시각이 남는다.
        t.note("a", t0 + Duration::from_secs(80));
        assert!(t.take_due(t0 + Duration::from_secs(89), after).is_empty());
        assert_eq!(t.take_due(t0 + after, after), vec!["a".to_owned()]);
        assert!(t.take_due(t0 + after, after).is_empty());
        assert_eq!(t.len(), 1);
        assert_eq!(
            t.take_due(t0 + Duration::from_secs(150), after),
            vec!["b".to_owned()]
        );
        assert!(t.is_empty());
    }

    #[test]
    fn tracker_stops_growing_at_the_cap() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        for i in 0..TRACK_CAP + 10 {
            t.note(&format!("w{i}"), t0);
        }
        assert_eq!(t.len(), TRACK_CAP);
        assert!(t.take_due(t0, Duration::ZERO).len() <= JUDGE_BATCH);
    }

    #[test]
    fn event_carries_no_message_content() {
        let e = event(&Missed {
            wake_id: "w".into(),
            account_id: "a".into(),
            channel_id: None,
            thread_root_id: None,
            reason: "mention".into(),
            thread_busy: true,
            live_turns: 2,
        });
        assert_eq!(e.kind, "wake.redeliver");
        assert_eq!(e.value, Some(90));
        let d = e.detail.unwrap();
        assert_eq!(d["mode"], "shadow");
        assert_eq!(d["threadBusy"], true);
        assert_eq!(d["liveTurns"], 2);
    }
}
