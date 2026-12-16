//! 깨움 재전달(N4-1 그림자 → R2 켬) — 「전달됨」을 ack 가 아니라 **그 원인 글의 턴 임대 발급**으로 볼 때, ack 뒤
//! [`REDELIVER_AFTER_SECS`] 초 안에 임대가 서지 않은 깨움을 가려 `shadow` 는 「되돌렸을 것」으로 **기록만** 하고, `on` 은 그 행을
//! `pending` 으로 되돌려 전달 일꾼([`super::wake_deliver`])이 프레임을 **다시 보내게** 한다.
//!
//! - 스위치 [`super::switches::WAKE_REDELIVER`](`HARKROOM_WAKE_REDELIVER`, `off`(기본) | `shadow` | `on`) — 스위치 등록부로 읽는다
//!   (표 → env → 기본값, 시험 범위는 그 깨움의 에이전트). 둘 다 꺼져 있고 시험 장치도 꺼져 있으면 판정 읽기조차 하지 않는다.
//! - **되돌리기는 알림을 한 번 더 보내는 것뿐이다.** 프레임은 힌트이고 일을 잡는 정본은 pull 이다 — 턴이 하나만 서는 것은 지금처럼
//!   스레드 임대·턴 임대가 지킨다. `pending`·`delivered` 는 다른 읽는 자리 모두에서 같은 「열림」이라 되돌려도 폴·잡기·닫기가 그대로다.
//!   `inbox`·임대는 고치지 않는다. 되돌리는 쓰기([`REVERT_SQL`])는 판정과 같은 조건을 한 문장 안에서 다시 본다(그 사이 임대가
//!   섰거나 읽혀 닫혔으면 0줄).
//! - **줄 서 있는 깨움은 되돌리지 않는다.** 판정 순간 그 스레드의 스레드 임대가 살아 있거나(`threadBusy`) 그 에이전트의 살아 있는
//!   턴 임대가 하나라도 있으면(`liveTurns > 0`) 「놓침」이 아니라 「줄 섬」으로 보고 다음 창에 다시 본다([`MAX_DEFERS`] 번까지).
//!   이 가르기는 근삿값이다 — 409 로 거절된 잡기 자체(턴 상한·경로 대기)는 남는 기록이 없다. 그래서 닫는 쪽으로 둔다: 그 에이전트의
//!   러너가 무엇이든 돌리고 있으면 그 러너의 폴이 이 깨움을 본다고 믿고 다시 보내지 않는다.
//! - **되풀이 상한**: 깨움 하나는 [`MAX_REDELIVERS`] 번까지만 되돌린다(넘으면 `gave_up` 한 줄). 전달 일꾼은 만든 지
//!   `wake_deliver::MAX_AGE_MINUTES` 분이 넘은 행을 보내지 않으므로 그보다 오래된 깨움은 되돌리지 않는다(`stale`) — 그 뒤는 훑기·폴 몫이다.
//! - ack 시각·되돌린 수는 깨움 전달 일꾼의 메모리에 쥔다(표에 칸을 더하지 않는다). 프로세스가 다시 뜨면 그 사이 ack 는 재지 못하고
//!   되돌린 수도 0 에서 다시 센다 — 나이 제한이 상한을 대신한다.
//! - 권한([`WAKE_REDELIVER_PRIVILEGES`])이 없으면 켜지 않는다(한 줄만 남긴다). 기록은 측정([`super::measure`])이 켜져 있을 때만 남는다.
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 깨움 하나를 되돌리는 최대 횟수(`on`).
pub const MAX_REDELIVERS: u32 = 3;
/// 줄 서 있는 것으로 보여 판정을 다음 창으로 미루는 최대 횟수(`on`).
pub const MAX_DEFERS: u32 = 4;
/// ack 뒤 이만큼 안에 턴 임대가 없으면 「되돌렸을 것」(초) — 스레드 임대 길이와 같다.
pub const REDELIVER_AFTER_SECS: u64 = 90;
/// 쥐고 있는 ack 수 상한 — 넘으면 새 ack 를 재지 않는다(메모리가 자라지 않게).
pub const TRACK_CAP: usize = 5000;
/// 한 번에 판정하는 최대 수.
pub const JUDGE_BATCH: usize = 200;
/// 측정 종류 — `ref_id` 는 깨움 id, `value` 는 기다린 초, `detail` 에 `mode`·`outcome`·`tries`·`reason`·`threadBusy`·`liveTurns`.
/// 되돌린 뒤를 따라가 적는 줄(`outcome` = `turned`·`no_turn`)은 `threadBusy`·`liveTurns` 대신 `leases`·`otherWakes` 를 싣는다.
pub const KIND_WAKE_REDELIVER: &str = "wake.redeliver";
/// 되돌린 깨움에 턴 임대가 처음 보인 뒤 이만큼 더 지켜보고 한 줄 적는다(초) — 그 사이 둘째 임대가 서면 `leases` 에 잡힌다.
pub const FOLLOW_SETTLE_SECS: u64 = 90;
/// 되돌린 뒤 이만큼 지나도 임대가 없으면 `no_turn` 한 줄을 적고 더 보지 않는다(초).
pub const FOLLOW_GIVE_UP_SECS: u64 = 20 * 60;

/// 되돌린 깨움의 뒤 — 그 (에이전트, 원인 글)의 턴 임대 수와, 같은 (에이전트, 원인 글)의 다른 깨움 행 수. 읽기뿐이다.
pub const FOLLOW_SQL: &str = "select w.id::text, \
            (select count(*) from secret_turn_lease l \
              where l.agent_id = w.account_id and l.cause_message_id = w.message_id), \
            (select count(*) from wake o \
              where o.account_id = w.account_id and o.message_id = w.message_id and o.id <> w.id) \
       from wake w where w.id = any($1::uuid[])";

/// 판정 — `$1` 의 깨움 가운데 아직 `delivered` 이고 그 (에이전트, 원인 글)의 턴 임대가 없는 것.
pub const JUDGE_SQL: &str = "select w.id::text, w.account_id::text, w.channel_id::text, w.thread_root_id::text, w.reason, \
            exists (select 1 from agent_thread_claim c \
                     where c.agent_id = w.account_id and c.channel_id = w.channel_id \
                       and c.thread_root_id = w.thread_root_id and c.expires_at > now()), \
            (select count(*) from secret_turn_lease l \
              where l.agent_id = w.account_id and l.ended_at is null and l.expires_at > now()), \
            w.created_at > now() - interval '10 minutes' \
       from wake w \
      where w.id = any($1::uuid[]) and w.state = 'delivered' \
        and not exists (select 1 from secret_turn_lease l \
                         where l.agent_id = w.account_id and l.cause_message_id = w.message_id)";

/// 되돌리기(`on`) — 그 깨움이 아직 `delivered` 이고, 그 (에이전트, 원인 글)의 턴 임대가 없고, 그 스레드의 스레드 임대도 그 에이전트의
/// 살아 있는 턴 임대도 없고, 전달 일꾼이 아직 보내는 나이일 때만 `pending` 으로. 판정([`JUDGE_SQL`])과 같은 조건을 쓰는 순간 다시 본다.
pub const REVERT_SQL: &str = "update wake w set state = 'pending' \
      where w.id = $1::uuid and w.state = 'delivered' \
        and w.created_at > now() - interval '10 minutes' \
        and not exists (select 1 from secret_turn_lease l \
                         where l.agent_id = w.account_id and l.cause_message_id = w.message_id) \
        and not exists (select 1 from secret_turn_lease l \
                         where l.agent_id = w.account_id and l.ended_at is null and l.expires_at > now()) \
        and not exists (select 1 from agent_thread_claim c \
                         where c.agent_id = w.account_id and c.channel_id = w.channel_id \
                           and c.thread_root_id = w.thread_root_id and c.expires_at > now())";

/// 판정이 읽는 권한(표.칸, 권한) — 전부 읽기다. 되돌리는 쓰기(`wake` UPDATE)는 전달 일꾼의 권한
/// (`wake_deliver::WAKE_DELIVER_PRIVILEGES`)에 이미 있다 — 이 모듈은 그 일꾼 안에서만 돈다.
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

/// 스위치 값의 뜻.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// 기록만.
    Shadow,
    /// 되돌린다.
    On,
}

/// 스위치 글자 → 뜻(순수). 없거나 모르는 값이면 꺼짐.
pub fn parse_mode(raw: Option<&str>) -> Mode {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("shadow") => Mode::Shadow,
        Some("on") => Mode::On,
        _ => Mode::Off,
    }
}

/// 걸린 깨움 하나를 어떻게 할지.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 기록만(`shadow`) — 한 번 적고 끝.
    Would,
    /// `pending` 으로 되돌린다.
    Resend,
    /// 줄 서 있는 것으로 보인다 — 다음 창에 다시 본다.
    Queued,
    /// 줄 서 있는 채로 [`MAX_DEFERS`] 번을 넘겼다 — 더 보지 않는다(그 러너의 폴이 본다).
    QueuedDropped,
    /// [`MAX_REDELIVERS`] 번 되돌렸는데도 임대가 없다 — 더 되돌리지 않는다.
    GaveUp,
    /// 전달 일꾼이 더는 보내지 않는 나이다.
    Stale,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Would => "would",
            Verdict::Resend => "resent",
            Verdict::Queued => "queued",
            Verdict::QueuedDropped => "queued_dropped",
            Verdict::GaveUp => "gave_up",
            Verdict::Stale => "stale",
        }
    }
}

/// 판정(순수) — `tries` 는 이 깨움을 이미 되돌린 수, `defers` 는 줄 섬으로 미룬 수. `mode` 가 꺼짐이면 없음.
/// 차례: 나이 → 줄 섬(되돌리지 않는다) → 되풀이 상한 → 되돌림.
pub fn decide(mode: Mode, m: &Missed, tries: u32, defers: u32) -> Option<Verdict> {
    match mode {
        Mode::Off => None,
        Mode::Shadow => Some(Verdict::Would),
        Mode::On if !m.fresh => Some(Verdict::Stale),
        Mode::On if m.thread_busy || m.live_turns > 0 => Some(if defers < MAX_DEFERS {
            Verdict::Queued
        } else {
            Verdict::QueuedDropped
        }),
        Mode::On if tries >= MAX_REDELIVERS => Some(Verdict::GaveUp),
        Mode::On => Some(Verdict::Resend),
    }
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
    /// 전달 일꾼이 아직 보내는 나이인가(`wake_deliver::MAX_AGE_MINUTES`).
    pub fresh: bool,
}

/// 되돌린 깨움 하나를 따라가는 줄 — 턴이 실제로 섰는지, 몇 번 섰는지를 본다.
#[derive(Debug, Clone, PartialEq)]
pub struct Follow {
    /// 마지막으로 되돌린 때.
    pub resent_at: Instant,
    /// 턴 임대가 처음 보인 때.
    pub lease_seen_at: Option<Instant>,
    /// 되돌린 수.
    pub tries: u32,
    pub account_id: String,
    pub channel_id: Option<String>,
    pub thread_root_id: Option<String>,
    pub reason: String,
    /// 시험 값으로 되돌린 것인가.
    pub trial: bool,
}

/// 따라가던 깨움의 결말.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowEnd {
    /// 턴 임대가 섰고 [`FOLLOW_SETTLE_SECS`] 를 더 지켜봤다.
    Turned,
    /// [`FOLLOW_GIVE_UP_SECS`] 안에 임대가 서지 않았다.
    NoTurn,
}

impl FollowEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            FollowEnd::Turned => "turned",
            FollowEnd::NoTurn => "no_turn",
        }
    }
}

/// 따라가기 판정(순수) — `leases` 는 지금 그 (에이전트, 원인 글)의 턴 임대 수. 임대를 처음 봤으면 `f.lease_seen_at` 을 적는다.
pub fn follow_step(f: &mut Follow, leases: i64, now: Instant) -> Option<FollowEnd> {
    if leases > 0 {
        let seen = *f.lease_seen_at.get_or_insert(now);
        return (now.saturating_duration_since(seen) >= Duration::from_secs(FOLLOW_SETTLE_SECS))
            .then_some(FollowEnd::Turned);
    }
    (now.saturating_duration_since(f.resent_at) >= Duration::from_secs(FOLLOW_GIVE_UP_SECS))
        .then_some(FollowEnd::NoTurn)
}

/// ack 시각을 쥐는 판 — 깨움 전달 일꾼 하나가 혼자 쓴다.
#[derive(Debug, Default)]
pub struct Tracker {
    acked: HashMap<String, Instant>,
    /// 깨움 → (되돌린 수, 줄 섬으로 미룬 수). 되돌렸거나 미룬 깨움만 있다 — 끝난 깨움은 [`Tracker::forget`] 이 뺀다.
    counts: HashMap<String, (u32, u32)>,
    /// 되돌린 깨움 → 따라가는 줄. ack 와 상관없이 훑을 때마다 본다 — 결말을 적으면 뺀다.
    followups: HashMap<String, Follow>,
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

    /// 그 깨움의 (되돌린 수, 미룬 수).
    pub fn counts(&self, wake_id: &str) -> (u32, u32) {
        self.counts.get(wake_id).copied().unwrap_or((0, 0))
    }

    /// 되돌렸다 — 수를 하나 올린다. 다시 재는 것은 다음 ack 가 [`Tracker::note`] 로 건다(ack 가 안 오면 전달 일꾼의
    /// 「ack 없음」 관측이 잡는다).
    pub fn resent(&mut self, wake_id: &str) {
        // 되돌린 뒤 ack 가 다시 오지 않은 깨움의 수가 남을 수 있다 — 상한을 넘으면 통째로 비운다(나이 제한이 되풀이를 막는다).
        if self.counts.len() >= TRACK_CAP {
            self.counts.clear();
        }
        self.counts.entry(wake_id.to_owned()).or_insert((0, 0)).0 += 1;
    }

    /// 줄 섬으로 미룬다 — 수를 올리고 `at` 부터 창을 다시 잰다.
    pub fn defer(&mut self, wake_id: &str, at: Instant) {
        self.counts.entry(wake_id.to_owned()).or_insert((0, 0)).1 += 1;
        self.acked.insert(wake_id.to_owned(), at);
    }

    /// 끝난 깨움의 수를 버린다.
    pub fn forget(&mut self, wake_id: &str) {
        self.counts.remove(wake_id);
    }

    /// 되돌린 깨움을 따라가기 시작한다. 이미 따라가는 깨움이면 되돌린 때와 수만 고친다(임대를 본 때는 지킨다).
    /// 상한을 넘으면 새 깨움은 따라가지 않는다.
    pub fn follow(&mut self, m: &Missed, tries: u32, trial: bool, at: Instant) {
        if let Some(f) = self.followups.get_mut(&m.wake_id) {
            f.resent_at = at;
            f.tries = tries;
            f.trial |= trial;
            return;
        }
        if self.followups.len() >= TRACK_CAP {
            return;
        }
        self.followups.insert(
            m.wake_id.clone(),
            Follow {
                resent_at: at,
                lease_seen_at: None,
                tries,
                account_id: m.account_id.clone(),
                channel_id: m.channel_id.clone(),
                thread_root_id: m.thread_root_id.clone(),
                reason: m.reason.clone(),
                trial,
            },
        );
    }

    /// 따라가는 깨움 수.
    pub fn following(&self) -> usize {
        self.followups.len()
    }

    /// 수를 쥔 깨움 수.
    pub fn counted(&self) -> usize {
        self.counts.len()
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
    bool,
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
            fresh: r.7,
        })
        .collect())
}

/// 측정 한 줄 — 글 내용은 싣지 않는다. `trial` 이면 시험 표지([`super::switch_trial::TRIAL_MARK`])를 붙인다.
pub fn event(
    m: &Missed,
    mode: Mode,
    verdict: Verdict,
    tries: u32,
    trial: bool,
) -> super::measure::Event {
    let mut detail = json!({
        "mode": if mode == Mode::On { "on" } else { "shadow" },
        "outcome": verdict.as_str(),
        "tries": tries,
        "reason": m.reason,
        "threadBusy": m.thread_busy,
        "liveTurns": m.live_turns,
    });
    if trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_WAKE_REDELIVER,
        account_id: Some(m.account_id.clone()),
        channel_id: m.channel_id.clone(),
        thread_root_id: m.thread_root_id.clone(),
        ref_id: Some(m.wake_id.clone()),
        value: Some(REDELIVER_AFTER_SECS as i64),
        detail: Some(detail),
    }
}

/// 따라가던 깨움의 결말 한 줄 — `secs` 는 되돌린 뒤 임대가 처음 보일 때까지(`no_turn` 은 지켜본 시간).
pub fn follow_event(
    wake_id: &str,
    f: &Follow,
    end: FollowEnd,
    leases: i64,
    other_wakes: i64,
    secs: u64,
) -> super::measure::Event {
    let mut detail = json!({
        "mode": "on",
        "outcome": end.as_str(),
        "tries": f.tries,
        "reason": f.reason,
        "leases": leases,
        "otherWakes": other_wakes,
    });
    if f.trial {
        detail[super::switch_trial::TRIAL_MARK] = json!(true);
    }
    super::measure::Event {
        kind: KIND_WAKE_REDELIVER,
        account_id: Some(f.account_id.clone()),
        channel_id: f.channel_id.clone(),
        thread_root_id: f.thread_root_id.clone(),
        ref_id: Some(wake_id.to_owned()),
        value: Some(secs as i64),
        detail: Some(detail),
    }
}

/// 따라가는 깨움을 한 번 본다 — 결말이 난 것은 한 줄 적고 뺀다. 아무것도 고치지 않는다. 돌려주는 것은 적은 결말들.
pub async fn follow_up(
    pool: &PgPool,
    tracker: &mut Tracker,
    now: Instant,
) -> Result<Vec<(String, FollowEnd, i64)>, sqlx::Error> {
    if tracker.followups.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = tracker
        .followups
        .keys()
        .take(JUDGE_BATCH)
        .cloned()
        .collect();
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(FOLLOW_SQL)
        .bind(&ids)
        .fetch_all(pool)
        .await?;
    let seen: HashMap<String, (i64, i64)> = rows.into_iter().map(|r| (r.0, (r.1, r.2))).collect();
    let mut out = Vec::new();
    for id in ids {
        let Some((leases, others)) = seen.get(&id).copied() else {
            // 깨움 행이 없어졌다 — 더 볼 것이 없다.
            tracker.followups.remove(&id);
            continue;
        };
        let Some(f) = tracker.followups.get_mut(&id) else {
            continue;
        };
        let Some(end) = follow_step(f, leases, now) else {
            continue;
        };
        let until = f.lease_seen_at.unwrap_or(now);
        let secs = until.saturating_duration_since(f.resent_at).as_secs();
        super::measure::record(follow_event(&id, f, end, leases, others, secs));
        tracker.followups.remove(&id);
        out.push((id, end, leases));
    }
    Ok(out)
}

/// 한 번 훑은 결과.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Swept {
    /// 걸린 수(기록한 줄 수).
    pub missed: usize,
    /// 따라가던 깨움 가운데 이번에 결말을 적은 수.
    pub followed: usize,
    /// `pending` 으로 되돌린 깨움 — 전달 일꾼이 이 깨움의 「보낸 쌍」을 버려야 다시 보낸다.
    pub resent: Vec<String>,
}

/// 그 깨움을 `pending` 으로 되돌린다 — 바뀐 행 수(0 또는 1).
pub async fn revert(pool: &PgPool, wake_id: &str) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(REVERT_SQL)
        .bind(wake_id)
        .execute(pool)
        .await?
        .rows_affected())
}

/// 지금 판정을 돌릴 까닭이 있나 — 전체 값이 꺼짐이 아니거나, 시험 장치가 켜져 있다(시험 범위 줄이 있을 수 있다).
pub fn armed() -> bool {
    parse_mode(Some(super::switches::read(
        &super::switches::WAKE_REDELIVER,
    ))) != Mode::Off
        || super::switch_trial::device().on
}

/// 한 번 훑는다 — 때가 된 ack 를 판정하고, 깨움마다 그 에이전트에게 유효한 스위치 값으로 기록하거나 되돌린다.
pub async fn sweep(
    pool: &PgPool,
    tracker: &mut Tracker,
    now: Instant,
) -> Result<Swept, sqlx::Error> {
    if !armed() {
        // 꺼져 있으면 읽지도 않는다 — 때가 된 ack 만 버린다.
        for id in tracker.take_due(now, Duration::from_secs(REDELIVER_AFTER_SECS)) {
            tracker.forget(&id);
        }
        // 이미 되돌린 깨움의 결말은 스위치가 꺼진 뒤에도 마저 적는다(읽기뿐이고 되돌린 것이 없으면 읽지도 않는다).
        let followed = follow_up(pool, tracker, now).await?.len();
        return Ok(Swept {
            followed,
            ..Swept::default()
        });
    }
    sweep_with(pool, tracker, now, |account_id| {
        let t = super::switches::read_traced(&super::switches::WAKE_REDELIVER, Some(account_id));
        (parse_mode(Some(t.value)), t.trial)
    })
    .await
}

/// [`sweep`] 의 몸 — `mode_of` 는 그 깨움의 에이전트 id 로 (뜻, 시험 값인가)를 준다(시험은 고정 값을 준다).
pub async fn sweep_with(
    pool: &PgPool,
    tracker: &mut Tracker,
    now: Instant,
    mode_of: impl Fn(&str) -> (Mode, bool),
) -> Result<Swept, sqlx::Error> {
    let due = tracker.take_due(now, Duration::from_secs(REDELIVER_AFTER_SECS));
    let missed = judge(pool, &due).await?;
    let mut out = Swept::default();
    let mut open = std::collections::HashSet::new();
    for m in &missed {
        let (mode, trial) = mode_of(&m.account_id);
        let (tries, defers) = tracker.counts(&m.wake_id);
        let Some(verdict) = decide(mode, m, tries, defers) else {
            continue;
        };
        match verdict {
            Verdict::Resend => match revert(pool, &m.wake_id).await {
                Ok(1) => {
                    tracker.resent(&m.wake_id);
                    tracker.follow(m, tries + 1, trial, now);
                    out.resent.push(m.wake_id.clone());
                    open.insert(m.wake_id.clone());
                }
                // 그 사이 임대가 섰거나 읽혀 닫혔다 — 놓친 것이 아니다. 적지 않는다.
                Ok(_) => continue,
                Err(_) => {
                    eprintln!("core: wake redeliver revert failed");
                    continue;
                }
            },
            Verdict::Queued => {
                tracker.defer(&m.wake_id, now);
                open.insert(m.wake_id.clone());
                // 미룬 것은 처음 한 번만 적는다(같은 깨움의 줄이 창마다 늘지 않게).
                if defers > 0 {
                    continue;
                }
            }
            _ => {}
        }
        // `tries` 칸은 이 줄까지 되돌린 수다.
        let n = tries + u32::from(verdict == Verdict::Resend);
        super::measure::record(event(m, mode, verdict, n, trial));
        out.missed += 1;
    }
    // 판정에서 빠진 것(임대가 섰다·닫혔다)과 끝난 것의 수를 버린다.
    for id in &due {
        if !open.contains(id) {
            tracker.forget(id);
        }
    }
    out.followed = follow_up(pool, tracker, now).await?.len();
    Ok(out)
}

/// 켤 수 있나 — 권한을 본다. 깨움 전달 일꾼이 뜰 때 한 번 부른다. 스위치 값은 훑을 때마다 읽는다([`sweep`]).
pub async fn start(pool: &PgPool) -> bool {
    match crate::write::missing_in(pool, WAKE_REDELIVER_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => true,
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

    fn missed(thread_busy: bool, live_turns: i64, fresh: bool) -> Missed {
        Missed {
            wake_id: "w".into(),
            account_id: "a".into(),
            channel_id: None,
            thread_root_id: None,
            reason: "mention".into(),
            thread_busy,
            live_turns,
            fresh,
        }
    }

    #[test]
    fn mode_is_off_unless_shadow_or_on() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("")), Mode::Off);
        assert_eq!(parse_mode(Some("off")), Mode::Off);
        assert_eq!(parse_mode(Some("1")), Mode::Off);
        assert_eq!(parse_mode(Some(" Shadow ")), Mode::Shadow);
        assert_eq!(parse_mode(Some("on")), Mode::On);
        let sw = &crate::core::switches::WAKE_REDELIVER;
        assert_eq!(sw.key, "HARKROOM_WAKE_REDELIVER");
        assert_eq!(sw.default, "off");
        for v in sw.values {
            assert_eq!(parse_mode(Some(v)) == Mode::Off, *v == "off");
        }
    }

    /// 줄 서 있는 깨움은 되돌리지 않고, 되돌리기에는 상한이 있다.
    #[test]
    fn only_idle_fresh_wakes_are_resent_and_only_a_few_times() {
        let lost = missed(false, 0, true);
        assert_eq!(decide(Mode::Off, &lost, 0, 0), None);
        assert_eq!(decide(Mode::Shadow, &lost, 9, 9), Some(Verdict::Would));
        assert_eq!(decide(Mode::On, &lost, 0, 0), Some(Verdict::Resend));
        assert_eq!(
            decide(Mode::On, &lost, MAX_REDELIVERS - 1, 0),
            Some(Verdict::Resend)
        );
        assert_eq!(
            decide(Mode::On, &lost, MAX_REDELIVERS, 0),
            Some(Verdict::GaveUp)
        );
        // 그 스레드가 돌고 있거나 그 에이전트가 무엇이든 돌리고 있으면 줄 선 것이다 — 상한에 닿기 전이어도 되돌리지 않는다.
        for q in [missed(true, 0, true), missed(false, 1, true)] {
            assert_eq!(decide(Mode::On, &q, 0, 0), Some(Verdict::Queued));
            assert_eq!(
                decide(Mode::On, &q, 0, MAX_DEFERS),
                Some(Verdict::QueuedDropped)
            );
            // 그림자는 지금처럼 한 번 적는다(표지는 칸으로).
            assert_eq!(decide(Mode::Shadow, &q, 0, 0), Some(Verdict::Would));
        }
        // 전달 일꾼이 더는 보내지 않는 나이면 되돌려도 소용없다.
        assert_eq!(
            decide(Mode::On, &missed(false, 0, false), 0, 0),
            Some(Verdict::Stale)
        );
        // 상한 × (창 + 훑는 주기)가 전달 일꾼의 나이 제한 안에 든다.
        let per =
            REDELIVER_AFTER_SECS + crate::core::wake_deliver::WAKE_DELIVER_INTERVAL.as_secs() * 2;
        assert!(
            u64::from(MAX_REDELIVERS) * per
                < crate::core::wake_deliver::MAX_AGE_MINUTES as u64 * 60
        );
    }

    #[test]
    fn judge_reads_only_and_revert_rechecks_everything() {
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
        assert!(REVERT_SQL.starts_with("update wake w set state = 'pending' "));
        for w in [
            "w.id = $1::uuid and w.state = 'delivered'",
            "l.cause_message_id = w.message_id",
            "l.ended_at is null and l.expires_at > now()",
            "c.thread_root_id = w.thread_root_id and c.expires_at > now()",
        ] {
            assert!(REVERT_SQL.contains(w), "{w}");
        }
        let age = format!(
            "interval '{} minutes'",
            crate::core::wake_deliver::MAX_AGE_MINUTES
        );
        assert!(REVERT_SQL.contains(&age) && JUDGE_SQL.contains(&age));
        for w in ["inbox", "closed_at", "delete "] {
            assert!(!REVERT_SQL.contains(w), "{w}");
        }
        assert!(crate::core::wake_deliver::WAKE_DELIVER_PRIVILEGES.contains(&("wake", "UPDATE")));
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
    fn tracker_counts_resends_and_defers_per_wake() {
        let t0 = Instant::now();
        let after = Duration::from_secs(REDELIVER_AFTER_SECS);
        let mut t = Tracker::default();
        assert_eq!(t.counts("a"), (0, 0));
        t.resent("a");
        t.resent("a");
        assert_eq!(t.counts("a"), (2, 0));
        // 미루면 그때부터 창을 다시 잰다.
        t.defer("b", t0);
        assert_eq!(t.counts("b"), (0, 1));
        assert!(t.take_due(t0 + Duration::from_secs(89), after).is_empty());
        assert_eq!(t.take_due(t0 + after, after), vec!["b".to_owned()]);
        t.forget("a");
        t.forget("b");
        assert_eq!(t.counted(), 0);
    }

    #[test]
    fn tracker_stops_growing_at_the_cap() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        for i in 0..TRACK_CAP + 10 {
            t.note(&format!("w{i}"), t0);
            t.resent(&format!("w{i}"));
        }
        assert_eq!(t.len(), TRACK_CAP);
        assert!(t.counted() <= TRACK_CAP);
        assert!(t.take_due(t0, Duration::ZERO).len() <= JUDGE_BATCH);
    }

    /// 되돌린 깨움은 임대가 처음 보인 뒤 한 창을 더 지켜보고 한 줄, 끝내 안 서면 `no_turn` 한 줄이다.
    #[test]
    fn follow_waits_a_window_after_the_first_lease() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut t = Tracker::default();
        let m = missed(false, 0, true);
        t.follow(&m, 1, true, t0);
        // 다시 되돌려도 줄은 하나이고 수와 때만 바뀐다.
        t.follow(&m, 2, false, t0 + s(100));
        assert_eq!(t.following(), 1);
        let mut f = t.followups["w"].clone();
        assert_eq!((f.tries, f.trial, f.resent_at), (2, true, t0 + s(100)));
        assert_eq!(follow_step(&mut f, 0, t0 + s(200)), None);
        assert_eq!(follow_step(&mut f, 1, t0 + s(210)), None);
        assert_eq!(f.lease_seen_at, Some(t0 + s(210)));
        assert_eq!(follow_step(&mut f, 2, t0 + s(299)), None);
        assert_eq!(
            follow_step(&mut f, 2, t0 + s(210 + FOLLOW_SETTLE_SECS)),
            Some(FollowEnd::Turned)
        );
        let mut g = t.followups["w"].clone();
        assert_eq!(
            follow_step(&mut g, 0, t0 + s(100 + FOLLOW_GIVE_UP_SECS - 1)),
            None
        );
        assert_eq!(
            follow_step(&mut g, 0, t0 + s(100 + FOLLOW_GIVE_UP_SECS)),
            Some(FollowEnd::NoTurn)
        );
        // 줄: 임대 수와 같은 글의 다른 깨움 수를 싣고, 글 내용은 싣지 않는다.
        let d = follow_event("w", &f, FollowEnd::Turned, 1, 0, 110)
            .detail
            .unwrap();
        assert_eq!(
            (d["outcome"].as_str(), d["mode"].as_str()),
            (Some("turned"), Some("on"))
        );
        assert_eq!(
            (d["leases"].as_i64(), d["otherWakes"].as_i64()),
            (Some(1), Some(0))
        );
        assert_eq!(d["tries"], 2);
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
        assert!(FOLLOW_SQL.starts_with("select "));
        for w in ["update ", "insert ", "delete ", "inbox"] {
            assert!(!FOLLOW_SQL.contains(w), "{w}");
        }
        // 상한을 넘으면 새 깨움은 따라가지 않는다.
        for i in 0..TRACK_CAP + 5 {
            let mut x = missed(false, 0, true);
            x.wake_id = format!("f{i}");
            t.follow(&x, 1, false, t0);
        }
        assert_eq!(t.following(), TRACK_CAP);
    }

    #[test]
    fn event_carries_no_message_content() {
        let m = missed(true, 2, true);
        let e = event(&m, Mode::Shadow, Verdict::Would, 0, false);
        assert_eq!(e.kind, "wake.redeliver");
        assert_eq!(e.value, Some(90));
        let d = e.detail.unwrap();
        assert_eq!(d["mode"], "shadow");
        assert_eq!(d["outcome"], "would");
        assert_eq!(d["threadBusy"], true);
        assert_eq!(d["liveTurns"], 2);
        assert!(d.get(crate::core::switch_trial::TRIAL_MARK).is_none());
        let d = event(&m, Mode::On, Verdict::Resend, 1, true)
            .detail
            .unwrap();
        assert_eq!(d["mode"], "on");
        assert_eq!(d["outcome"], "resent");
        assert_eq!(d["tries"], 1);
        assert_eq!(d[crate::core::switch_trial::TRIAL_MARK], true);
    }
}
