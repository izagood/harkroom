//! 깨움 전달(E2a) — `wake` 표(181)의 대기 행을 그 에이전트가 배정된 오퍼레이터에게 `wake` 프레임으로 보내고,
//! `wake.ack` 가 오면 그 행을 `delivered` 로 적는다.
//!
//! - **프레임은 오퍼레이터에서 실제로 쓰인다**(그림자가 아니다): 러너를 반납한 풀 에이전트의 러너 빌려 띄우기(I1b)와 작업 잡기(I2b)가
//!   이 프레임으로 시작하고, 오퍼레이터의 `HARKROOM_WAKE_TURN=on` 이면 러너로 넘겨 폴 쉼을 끊는다(E2b). `inbox` 줄은 그대로 남고
//!   상주 러너의 폴링은 이 일꾼과 무관하게 돈다 — 이 일꾼이 꺼지거나 실패하면 프레임에 기대는 위 길들만 신호를 받지 못한다.
//! - **단계 문지기(X4a-2)**: `HARKROOM_CRED_TIER=on` 이면 보낼 (깨움, 기기)마다 잡기·임대 발급과 같은 판정(`cred_tier::gate_with`,
//!   `T_o = T*`)을 보고 기다림인 기기에는 보내지 않는다. 꺼짐·그림자는 그대로다. 10분 제한은 그대로 둔다 — 깨움은 알림이고
//!   일을 잡는 정본은 pull(`work_claim::pull_open_wake!`, 나이 제한 없음)이다. 오래 기다린 일은 기기의 pull 주기와 반납 알림(X4b)이 줍는다.
//! - **받겠다고 밝힌 오퍼레이터에게만** 보낸다(hello 의 `wakeFrames: true` — [`OperatorHub::send_wake`]). 옛 오퍼레이터는 받지 않는다.
//! - `inbox` 를 고치지 않고 이벤트를 내지 않는다. 글 내용은 싣지 않는다(id·사유뿐).
//! - 루프 문지기(`loops::run_gated`)를 쓰지 않는다 — 붙어 있는 소켓은 이 프로세스의 것이라 서버가 여럿이면 저마다 자기 소켓에 보내야
//!   한다. 문지기 연결도 늘지 않는다. ack 쓰기는 `state = 'pending'` 일 때만이라 겹쳐도 한 번만 바뀐다.
//! - 다시 보내지 않기: 보낸 (깨움, 오퍼레이터) 쌍을 메모리에 쥔다(프로세스가 사는 동안 쌍마다 한 번). 후보에서 빠진 쌍은 버린다.
//!   거기에 [`PENDING_SQL`] 이 [`MAX_AGE_MINUTES`] 분보다 오래된 행을 보지 않으므로, 재시작해도 옛 행을 몰아 보내지 않는다.
//!   ack 를 놓친 행(구독이 밀렸거나 오퍼레이터가 답하지 않음)은 `pending` 으로 남고, inbox 가 읽히면 거울의 `CLOSE_SQL` 이 닫는다.
//! - **바로 보내기**: 풀 에이전트의 `inbox.updated` 가 오면 주기를 기다리지 않고 훑는다([`Hint`]). 그 이벤트는 깨움 행과 같은
//!   트랜잭션에서 outbox 로 나가므로 들었을 때는 행이 이미 커밋돼 있다. 몰려도 훑기 한 번으로 합치고([`HINT_DEBOUNCE`]) 사이를
//!   [`HINT_MIN_GAP`] 보다 좁히지 않는다(앞 훑기가 **끝난** 때부터) — 훑기는 깨움 수와 상관없이 초당 한 번 아래고, 이 일꾼 하나가 차례로
//!   하니 한꺼번에 쓰는 연결도 늘지 않는다. 주기 훑기는 놓친 것을 줍는 안전망으로 그대로 돈다.
//! - 권한([`WAKE_DELIVER_PRIVILEGES`])이 없으면 띄우지 않는다(한 줄 남기고 꺼진다). 떴으면 `core: wake delivery on` 한 줄을 남긴다.
//! - 관측(N4-4) — 동작은 그대로 두고 측정([`super::measure`], 켜져 있을 때만)에 적는다. 글 내용은 싣지 않는다.
//!   보낸 프레임마다 [`KIND_WAKE_FRAME_SENT`], 보낸 뒤 [`UNACKED_AFTER_SECS`] 초가 지나도 그 행이 `pending` 인 쌍은 한 번
//!   [`KIND_WAKE_FRAME_UNACKED`](ack 프레임은 왔는데 행이 안 바뀐 것은 `ackSeen: true`), ack 구독이 밀려 건너뛴 프레임 수는
//!   [`KIND_WAKE_ACK_LAGGED`]. 보낸 시각은 메모리에 쥐므로 프로세스가 다시 뜨면 그 전에 보낸 쌍은 재지 못한다.
use super::operator_hub::OperatorHub;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// 훑는 주기 — 거울(`loops::wake_mirror`)과 같다.
pub const WAKE_DELIVER_INTERVAL: Duration = Duration::from_secs(15);
/// 이벤트를 들은 뒤 이만큼 모았다가 훑는다 — 글 하나가 여럿을 깨우면 이벤트도 여럿이다.
pub const HINT_DEBOUNCE: Duration = Duration::from_millis(50);
/// 이벤트로 훑는 사이의 최소 간격 — 앞 훑기가 끝난 때부터 잰다.
pub const HINT_MIN_GAP: Duration = Duration::from_secs(1);
/// 한 번에 보는 최대 행 수. [`PENDING_SQL`] 의 `limit` 과 같아야 한다(시험이 본다).
pub const DELIVER_BATCH: i64 = 200;
/// 이보다 오래된 대기 행은 보내지 않는다(분). [`PENDING_SQL`] 의 수와 같아야 한다(시험이 본다).
pub const MAX_AGE_MINUTES: i64 = 10;

/// 보낸 뒤 이만큼 지나도 `pending` 이면 「ack 없음」으로 한 번 적는다(초) — 훑는 주기의 두 배.
pub const UNACKED_AFTER_SECS: u64 = 30;
/// 측정 종류 — 보낸 프레임 하나. `ref_id` 는 깨움 id, `detail` 에 `operatorId`·`reason`.
pub const KIND_WAKE_FRAME_SENT: &str = "wake.frame_sent";
/// 측정 종류 — 보냈는데 [`UNACKED_AFTER_SECS`] 초 뒤에도 `pending` 인 (깨움, 오퍼레이터). `value` 는 기다린 초,
/// `detail` 에 `operatorId`·`reason`·`ackSeen`(그 오퍼레이터의 ack 프레임을 받았는가).
pub const KIND_WAKE_FRAME_UNACKED: &str = "wake.frame_unacked";
/// 측정 종류 — ack 구독이 밀려 건너뛴 프레임 수(`value`). 구독은 오퍼레이터 프레임 전부를 받으므로 ack 만의 수는 아니다.
pub const KIND_WAKE_ACK_LAGGED: &str = "wake.ack_lagged";

/// 보낼 후보 — 붙어 있고 받겠다고 밝힌 오퍼레이터(`$1`)에 배정된 에이전트의 대기 깨움. 오래된 순.
pub const PENDING_SQL: &str = "select w.id::text, w.account_id::text, w.message_id::text, w.channel_id::text, \
            w.thread_root_id::text, w.work_id::text, w.reason, a.operator_id::text \
       from wake w \
       join agent_assignment a on a.agent_id = w.account_id \
      where w.state = 'pending' and a.operator_id = any($1::uuid[]) \
        and w.channel_id is not null and w.thread_root_id is not null \
        and w.created_at > now() - interval '10 minutes' \
      order by w.created_at, w.id limit 200";

/// ack — 그 오퍼레이터(`$2`)에 지금 배정된 에이전트의 깨움이고 아직 `pending` 일 때만 `delivered` 로.
pub const ACK_SQL: &str = "update wake w set state = 'delivered' \
       from agent_assignment a \
      where w.id = $1::uuid and w.state = 'pending' \
        and a.agent_id = w.account_id and a.operator_id = $2::uuid";

/// 이 일꾼이 쓰는 권한(표, 권한). 없으면 띄우지 않는다.
pub const WAKE_DELIVER_PRIVILEGES: &[(&str, &str)] = &[
    ("wake", "SELECT"),
    ("wake", "UPDATE"),
    ("agent_assignment", "SELECT"),
];

type PendingRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
);

#[derive(Debug)]
struct SentAt {
    at: Instant,
    ack_seen: bool,
    reported: bool,
}

/// 이미 보낸 (깨움, 오퍼레이터) 쌍 — 다시 보내지 않는 데 쓰고, 보낸 시각과 ack 프레임을 받았는지를 같이 쥔다(N4-4 관측).
/// 깨움 전달 일꾼 하나가 혼자 쓴다. 크기는 후보 수([`DELIVER_BATCH`]) × 붙은 오퍼레이터 수를 넘지 않는다(후보에서 빠지면 버린다).
#[derive(Debug, Default)]
pub struct Sent {
    pairs: HashMap<(String, String), SentAt>,
    /// 아직 보내지 않은 쌍의 기기 판정([`pick_go`]) — 주기 훑기가 새로 읽고, 이벤트로 당긴 훑기는 이것을 다시 쓴다.
    picks: HashMap<(String, String), Option<bool>>,
}

impl Sent {
    pub fn clear(&mut self) {
        self.pairs.clear();
        self.picks.clear();
    }

    /// 후보(`current`)에서 빠진 쌍을 버린다.
    pub fn retain(&mut self, current: &HashSet<(String, String)>) {
        self.pairs.retain(|k, _| current.contains(k));
        self.picks.retain(|k, _| current.contains(k));
    }

    pub fn contains(&self, key: &(String, String)) -> bool {
        self.pairs.contains_key(key)
    }

    pub fn insert(&mut self, key: (String, String), at: Instant) {
        self.picks.remove(&key);
        self.pairs.insert(
            key,
            SentAt {
                at,
                ack_seen: false,
                reported: false,
            },
        );
    }

    /// 그 깨움의 쌍을 모두 버린다 — `pending` 으로 되돌린 깨움을 다시 보내게 한다([`super::wake_redeliver`]).
    pub fn forget_wake(&mut self, wake_id: &str) {
        self.pairs.retain(|(w, _), _| w != wake_id);
        self.picks.retain(|(w, _), _| w != wake_id);
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// 그 오퍼레이터가 그 깨움의 ack 프레임을 보냈다 — 보낸 적 없는 쌍이면 아무것도 안 한다.
    pub fn note_ack(&mut self, operator_id: &str, wake_id: &str) {
        if let Some(s) = self
            .pairs
            .get_mut(&(wake_id.to_owned(), operator_id.to_owned()))
        {
            s.ack_seen = true;
        }
    }

    /// 아직 후보인 쌍이 보낸 지 `after` 를 넘겼으면 (기다린 초, ack 프레임을 받았는가) — 쌍마다 한 번만 돌려준다.
    pub fn take_unacked(
        &mut self,
        key: &(String, String),
        now: Instant,
        after: Duration,
    ) -> Option<(u64, bool)> {
        let s = self.pairs.get_mut(key)?;
        let waited = now.saturating_duration_since(s.at);
        if s.reported || waited < after {
            return None;
        }
        s.reported = true;
        Some((waited.as_secs(), s.ack_seen))
    }
}

/// 측정 한 줄(보냄) — 글 내용은 싣지 않는다.
pub fn sent_event(
    wake_id: &str,
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    reason: &str,
    operator_id: &str,
) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_WAKE_FRAME_SENT,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(wake_id.to_owned()),
        value: None,
        detail: Some(json!({ "operatorId": operator_id, "reason": reason })),
    }
}

/// 측정 한 줄(ack 없음) — `waited` 는 보낸 뒤 지난 초.
#[allow(clippy::too_many_arguments)]
pub fn unacked_event(
    wake_id: &str,
    agent_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    reason: &str,
    operator_id: &str,
    waited: u64,
    ack_seen: bool,
) -> super::measure::Event {
    super::measure::Event {
        kind: KIND_WAKE_FRAME_UNACKED,
        account_id: Some(agent_id.to_owned()),
        channel_id: Some(channel_id.to_owned()),
        thread_root_id: Some(thread_root_id.to_owned()),
        ref_id: Some(wake_id.to_owned()),
        value: Some(waited.min(i64::MAX as u64) as i64),
        detail: Some(json!({ "operatorId": operator_id, "reason": reason, "ackSeen": ack_seen })),
    }
}

/// 프레임 하나(P2 `wake`) — `workId` 는 있을 때만 싣는다.
pub fn wake_frame(
    wake_id: &str,
    agent_id: &str,
    message_id: &str,
    channel_id: &str,
    thread_root_id: &str,
    work_id: Option<&str>,
    reason: &str,
) -> Value {
    let mut f = json!({
        "type": "wake", "wakeId": wake_id, "agentId": agent_id, "messageId": message_id,
        "channelId": channel_id, "threadRootId": thread_root_id, "reason": reason,
    });
    if let Some(w) = work_id {
        f["workId"] = json!(w);
    }
    f
}

/// uuid 모양(36자, hex 와 `-`)인가 — 오퍼레이터가 보낸 `wakeId` 를 `::uuid` 로 넘기기 전에 거른다.
pub fn is_uuid_shaped(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// 무엇이 당긴 훑기인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// 주기([`WAKE_DELIVER_INTERVAL`]) — 기기 판정을 새로 읽는다.
    Full,
    /// 이벤트([`Hint`]) — 처음 보는 쌍만 기기 판정을 읽는다. 보내지 않은 쌍이 쌓여도 읽기가 이벤트만큼 늘지 않는다.
    Hinted,
}

/// 한 번 훑는다 — 보낸 수. `sent` 는 이미 보낸 (깨움, 오퍼레이터) 쌍이다(후보에서 빠진 쌍은 여기서 버린다).
/// 보낸 것과, 보낸 지 [`UNACKED_AFTER_SECS`] 초가 넘도록 후보에 남은 쌍을 측정에 적는다(`now` 기준).
pub async fn deliver(
    pool: &PgPool,
    hub: &OperatorHub,
    sent: &mut Sent,
    now: Instant,
    sweep: Sweep,
) -> Result<usize, sqlx::Error> {
    let operators = hub.wake_capable_ids();
    if operators.is_empty() {
        sent.clear();
        return Ok(0);
    }
    // MO2b 켬: 배정 ∪ 허용 표에 유효한 기기 전부에 보낸다(깨움은 힌트라 여러 기기에 가도 턴은 하나다 — 스레드·턴 임대).
    // 도는 기기를 줄에서 정하면 그 기기들에만 보낸다(배정은 보지 않는다).
    let sql = if super::run_device::on() {
        super::run_device::PENDING_SQL
    } else if super::gate_shadow::gate_on() {
        super::gate_shadow::PENDING_ON_SQL
    } else {
        PENDING_SQL
    };
    let rows: Vec<PendingRow> = sqlx::query_as(sql).bind(&operators).fetch_all(pool).await?;
    let current: HashSet<(String, String)> =
        rows.iter().map(|r| (r.0.clone(), r.7.clone())).collect();
    sent.retain(&current);
    let after = Duration::from_secs(UNACKED_AFTER_SECS);
    // X4a-2 깨움 대상 고르기 — 단계 고르기가 `on` 이면 잡기·발급과 같은 문지기(`T_o = T*`)가 여는 기기에만 보낸다.
    // 기다림인 기기는 깨워도 그 일을 잡지 못한다(잡기가 건너뛰고 발급이 409). 이번 훑기 안에서 (에이전트, 스레드, 기기)마다 한 번 본다.
    let tier_on = super::cred_tier::mode() == Some(super::cred_tier::Mode::On);
    let mut gates: HashMap<(String, String, String, bool), bool> = HashMap::new();
    let mut n = 0;
    for (id, agent, message, channel, root, work, reason, operator) in rows {
        let key = (id, operator);
        if sent.contains(&key) {
            // 보냈는데 아직 `pending` — ack 가 안 왔거나(구독 밀림·오퍼레이터 무응답) 왔어도 행을 못 바꿨다.
            if let Some((waited, ack_seen)) = sent.take_unacked(&key, now, after) {
                super::measure::record(unacked_event(
                    &key.0, &agent, &channel, &root, &reason, &key.1, waited, ack_seen,
                ));
            }
            continue;
        }
        // 이 부름이 갈 기기가 아니면 보내지 않는다 — 부름마다 다를 수 있어 글로 본다. 다음 주기 훑기에서 다시 읽는다.
        // 판정이 조금 낡아도 된다 — 깨움은 알림이고 임대를 낼 때 기기를 다시 본다.
        let pick = if super::device_pick::mode(&agent).is_none() {
            Some(false)
        } else {
            match sent.picks.get(&key) {
                Some(p) if sweep == Sweep::Hinted => *p,
                _ => {
                    let p = pick_go(pool, &agent, &root, &message, &key.1).await;
                    sent.picks.insert(key.clone(), p);
                    p
                }
            }
        };
        let Some(pinned) = pick else {
            continue;
        };
        if tier_on {
            let gk = (agent.clone(), root.clone(), key.1.clone(), pinned);
            let go = match gates.get(&gk) {
                Some(g) => *g,
                None => {
                    let g = tier_go(pool, &agent, &root, &key.1, &channel, pinned).await;
                    gates.insert(gk, g);
                    g
                }
            };
            if !go {
                // 보내지 않은 쌍은 `sent` 에 넣지 않는다 — 다음 훑기에서 다시 본다(그 사이 1단계 줄이 풀렸을 수 있다).
                continue;
            }
        }
        let frame = wake_frame(
            &key.0,
            &agent,
            &message,
            &channel,
            &root,
            work.as_deref(),
            &reason,
        );
        // 받겠다고 밝힌 연결이 아니면(그 사이 다시 붙었으면) 보내지 않는다 — 다음에 다시 본다.
        if hub.send_wake(&key.1, &frame) {
            super::measure::record(sent_event(&key.0, &agent, &channel, &root, &reason, &key.1));
            sent.insert(key, now);
            n += 1;
        }
    }
    Ok(n)
}

/// 이 부름을 이 기기에 보내도 되나([`super::device_pick`]) — 되면 이 기기로 정해졌는지, 아니면 `None`. 켜져 있을 때만 부른다.
async fn pick_go(
    pool: &PgPool,
    agent: &str,
    thread: &str,
    message: &str,
    operator: &str,
) -> Option<bool> {
    use super::device_pick::{self as dp, Call, Place};
    let res = async {
        let mut c = pool.acquire().await?;
        dp::gate(
            &mut c,
            Place::WakeSend,
            agent,
            thread,
            Call::Message(message),
            operator,
        )
        .await
    }
    .await;
    match res {
        Ok(g) => g.go().then(|| g.pinned()),
        Err(e) => {
            eprintln!("core: wake device gate failed: {e}");
            None
        }
    }
}

/// 깨움을 이 기기에 보내도 되나(단계 `on` 일 때만 부른다) — [`super::cred_tier::gate_with`] 가 [`Go`](super::cred_tier::Gate::Go) 일 때만.
/// 읽기가 실패하면 보내지 않는다(깨움은 알림일 뿐이고 잡기 정본은 pull 이다 — 닫는 쪽) — 로그 한 줄.
async fn tier_go(
    pool: &PgPool,
    agent: &str,
    thread: &str,
    operator: &str,
    channel: &str,
    pinned: bool,
) -> bool {
    let res = async {
        let mut conn = pool.acquire().await?;
        super::cred_tier::gate_pinned(
            &mut conn,
            Some(super::cred_tier::Mode::On),
            agent,
            thread,
            operator,
            channel,
            pinned,
        )
        .await
    }
    .await;
    match res {
        Ok(g) => wake_admits(g),
        Err(e) => {
            eprintln!("core: wake tier gate failed: {e}");
            false
        }
    }
}

/// 문지기 판정 → 보내나(순수). 기다림이면 보내지 않는다.
pub fn wake_admits(g: super::cred_tier::Gate) -> bool {
    matches!(g, super::cred_tier::Gate::Go)
}

/// ack 하나를 적는다 — 바뀐 행 수(0 또는 1).
pub async fn ack(pool: &PgPool, operator_id: &str, wake_id: &str) -> Result<u64, sqlx::Error> {
    if !is_uuid_shaped(wake_id) {
        return Ok(0);
    }
    let sql = if super::run_device::on() {
        super::run_device::ACK_SQL
    } else if super::gate_shadow::gate_on() {
        super::gate_shadow::ACK_ON_SQL
    } else {
        ACK_SQL
    };
    Ok(sqlx::query(sql)
        .bind(wake_id)
        .bind(operator_id)
        .execute(pool)
        .await?
        .rows_affected())
}

static KNOWN_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 이 프로세스가 깨움을 보내지 못하는 것을 안다(권한 없음·확인 실패). 아직 확인하는 중이면 아니다.
pub fn known_off() -> bool {
    KNOWN_OFF.load(std::sync::atomic::Ordering::SeqCst)
}

/// 이벤트가 당긴 훑기의 때(순수) — 기다리는 훑기는 많아야 하나다.
#[derive(Debug, Default)]
pub struct Hint {
    due: Option<Instant>,
    last: Option<Instant>,
}

impl Hint {
    /// 깨움이 있을 수 있다 — 이미 기다리는 훑기가 있으면 거기에 합친다.
    pub fn note(&mut self, now: Instant) {
        if self.due.is_none() {
            let soon = now + HINT_DEBOUNCE;
            self.due = Some(self.last.map_or(soon, |l| soon.max(l + HINT_MIN_GAP)));
        }
    }

    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// 훑고 나서 그 끝을 적는다(이벤트로든 주기로든). 간격을 끝난 때부터 재야 DB 가 느릴 때 쉬지 않고 이어 훑지 않는다.
    /// 훑는 동안 온 이벤트는 구독에 쌓여 있다가 그 뒤에 읽히므로 잃지 않는다.
    pub async fn sweep<T>(&mut self, run: impl Future<Output = T>) -> T {
        let out = run.await;
        self.swept(Instant::now());
        out
    }

    /// 훑기가 지금 끝났다 — 기다리던 훑기를 걷는다.
    pub fn swept(&mut self, now: Instant) {
        self.due = None;
        self.last = Some(now);
    }
}

/// 바로 훑을 이벤트인가 — 러너가 내려가 있을 수 있는 풀 에이전트의 인박스만. 사람과 상주 에이전트의 것은 훑기를 부르지 않는다
/// (상주 러너는 폴이 같은 이벤트로 깬다).
fn hints(hub: &OperatorHub, e: &Value) -> bool {
    e.get("type").and_then(Value::as_str) == Some("inbox.updated")
        && e.get("accountId")
            .and_then(Value::as_str)
            .is_some_and(|a| hub.any_wakes_pool_agent(a))
}

/// 일꾼을 띄운다 — `every` 마다, 그리고 풀 에이전트의 인박스가 바뀌면 바로 보낸다. 그 사이 오는 `wake.ack` 를 적는다.
pub fn spawn(write: PgPool, hub: OperatorHub, events: super::events::Hub, every: Duration) {
    let mut frames = hub.subscribe_frames();
    let mut inbox = events.subscribe();
    tokio::spawn(async move {
        match crate::write::missing_in(&write, WAKE_DELIVER_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {}
            // 꺼질 때도 한 줄은 남긴다.
            Ok(m) => {
                KNOWN_OFF.store(true, std::sync::atomic::Ordering::SeqCst);
                eprintln!("core: wake delivery off (missing {})", m.join(", "));
                return;
            }
            Err(_) => {
                KNOWN_OFF.store(true, std::sync::atomic::Ordering::SeqCst);
                eprintln!("core: wake delivery off (privilege check failed)");
                return;
            }
        }
        // N4-4 — 켜졌다는 줄. 없으면 「off 줄이 없으니 켜졌을 것」으로만 알 수 있었다.
        eprintln!("core: wake delivery on (every {}s)", every.as_secs());
        let mut sent = Sent::default();
        // N4-1·R2 재전달 — 권한이 없으면 꺼진 채로 아래는 지금과 같다. 스위치 값은 훑을 때마다 등록부에서 읽는다.
        let redeliver = super::wake_redeliver::start(&write).await;
        let mut tracker = super::wake_redeliver::Tracker::default();
        let mut hint = Hint::default();
        // 허브가 닫히면 그 줄만 내린다 — 주기 훑기는 계속 돈다.
        let mut inbox_open = true;
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                got = frames.recv() => match got {
                    Ok((operator_id, frame)) => {
                        if frame.get("type").and_then(Value::as_str) != Some("wake.ack") {
                            continue;
                        }
                        let Some(wake_id) = frame.get("wakeId").and_then(Value::as_str) else {
                            continue;
                        };
                        sent.note_ack(&operator_id, wake_id);
                        match ack(&write, &operator_id, wake_id).await {
                            // N4-1 — 이 ack 가 `delivered` 로 바꾼 깨움만 잰다(권한이 있을 때).
                            Ok(1) if redeliver => tracker.note(wake_id, std::time::Instant::now()),
                            Ok(_) => {}
                            Err(_) => eprintln!("core: wake ack write failed"),
                        }
                    }
                    // 놓친 ack 는 `pending` 으로 남는다(머리말) — 건너뛴 프레임 수를 남긴다(N4-4).
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        eprintln!("core: wake ack subscription lagged ({skipped} frames skipped)");
                        super::measure::record(super::measure::Event {
                            kind: KIND_WAKE_ACK_LAGGED,
                            value: Some(skipped.min(i64::MAX as u64) as i64),
                            ..Default::default()
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                got = inbox.recv(), if inbox_open => match got {
                    Ok(e) if hints(&hub, &e) => hint.note(Instant::now()),
                    Ok(_) => {}
                    // 놓친 것 가운데 깨움이 있었을 수 있다.
                    Err(broadcast::error::RecvError::Lagged(_)) => hint.note(Instant::now()),
                    Err(broadcast::error::RecvError::Closed) => inbox_open = false,
                },
                _ = tokio::time::sleep_until(hint.due().unwrap_or_else(Instant::now).into()), if hint.due().is_some() => {
                    if hint.sweep(deliver(&write, &hub, &mut sent, Instant::now(), Sweep::Hinted)).await.is_err() {
                        eprintln!("core: wake delivery (hinted) failed");
                    }
                }
                _ = tick.tick() => {
                    if hint.sweep(deliver(&write, &hub, &mut sent, Instant::now(), Sweep::Full)).await.is_err() {
                        eprintln!("core: wake delivery sweep failed");
                    }
                    // MO2a 그림자: 허용 표로 골랐다면 어느 기기에 더·덜 보냈을지 잰다(보낸 것은 그대로).
                    if super::gate_shadow::on() {
                        super::gate_shadow::note_wakes(&hub.wake_capable_ids()).await;
                    }
                    if redeliver {
                        match super::wake_redeliver::sweep(&write, &mut tracker, std::time::Instant::now()).await {
                            // R2 — 되돌린 깨움은 「보낸 쌍」을 버려 다음 훑기에서 다시 나가게 한다.
                            Ok(swept) => {
                                for id in &swept.resent {
                                    sent.forget_wake(id);
                                }
                            }
                            Err(_) => eprintln!("core: wake redeliver sweep failed"),
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// X4a-2 — 기다림인 기기에는 깨움을 보내지 않는다.
    #[test]
    fn wake_goes_only_where_the_tier_gate_opens() {
        use crate::core::cred_tier::Gate;
        assert!(wake_admits(Gate::Go));
        assert!(!wake_admits(Gate::Wait { t_star: 1 }));
    }

    /// 이벤트가 아무리 몰려도 훑기는 간격마다 한 번이고, 마지막 이벤트 뒤에는 반드시 한 번 더 훑는다.
    #[test]
    fn a_burst_of_events_becomes_one_sweep_per_gap() {
        let t0 = Instant::now();
        let mut h = Hint::default();
        assert_eq!(h.due(), None);
        let (mut sweeps, mut last_sweep) = (vec![], t0);
        // 3초 동안 1ms 마다 이벤트.
        for ms in 0..3000u64 {
            let now = t0 + Duration::from_millis(ms);
            if h.due().is_some_and(|d| d <= now) {
                h.swept(now);
                sweeps.push(now);
                last_sweep = now;
            }
            h.note(now);
        }
        assert_eq!(sweeps[0], t0 + HINT_DEBOUNCE);
        assert!(sweeps.windows(2).all(|w| w[1] - w[0] >= HINT_MIN_GAP));
        assert!(sweeps.len() <= 3, "{}", sweeps.len());
        assert!(h.due().is_some_and(|d| d > last_sweep));
        // 주기 훑기가 먼저 돌면 기다리던 것도 걷힌다.
        h.swept(t0 + Duration::from_secs(4));
        assert_eq!(h.due(), None);
    }

    /// 훑기가 간격보다 오래 걸려도 끝난 뒤 간격만큼 쉰다.
    #[tokio::test]
    async fn the_gap_is_measured_from_the_end_of_a_slow_sweep() {
        let mut h = Hint::default();
        h.note(Instant::now());
        let end = h
            .sweep(async {
                tokio::time::sleep(HINT_MIN_GAP + Duration::from_millis(200)).await;
                Instant::now()
            })
            .await;
        assert_eq!(h.due(), None);
        h.note(Instant::now());
        assert!(h.due().is_some_and(|d| d >= end + HINT_MIN_GAP));
    }

    #[test]
    fn only_inbox_events_of_reachable_pool_agents_hint() {
        let hub = OperatorHub::new();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let reg = hub.add_operator("op", tx);
        let e = |ty: &str, a: &str| json!({ "type": ty, "accountId": a });
        assert!(!hints(&hub, &e("inbox.updated", "a1")));
        hub.on_operator_message(
            &reg,
            r#"{"type":"hello","protocol":1,"capabilities":{},"runners":[],"sessions":[],"wakeFrames":true,"poolAgents":["a1"]}"#,
        );
        assert!(hints(&hub, &e("inbox.updated", "a1")));
        assert!(!hints(&hub, &e("inbox.updated", "human")));
        assert!(!hints(&hub, &e("message.created", "a1")));
        assert!(!hints(&hub, &json!({ "type": "inbox.updated" })));
    }

    #[test]
    fn sql_matches_constants() {
        assert_eq!(WAKE_DELIVER_INTERVAL.as_secs(), 15);
        assert!(PENDING_SQL.ends_with(&format!("limit {DELIVER_BATCH}")));
        assert!(PENDING_SQL.contains(&format!("interval '{MAX_AGE_MINUTES} minutes'")));
    }

    #[test]
    fn pending_reads_only_assigned_pending_rows_and_writes_nothing() {
        assert!(PENDING_SQL.starts_with("select "));
        assert!(PENDING_SQL.contains("w.state = 'pending'"));
        assert!(PENDING_SQL.contains("join agent_assignment a on a.agent_id = w.account_id"));
        assert!(PENDING_SQL.contains("a.operator_id = any($1::uuid[])"));
        assert!(!PENDING_SQL.contains("inbox"));
    }

    #[test]
    fn ack_only_moves_pending_rows_of_that_operator() {
        assert!(ACK_SQL.starts_with("update wake w set state = 'delivered' "));
        assert!(ACK_SQL.contains("w.state = 'pending'"));
        assert!(ACK_SQL.contains("a.operator_id = $2::uuid"));
        assert!(!ACK_SQL.contains("inbox"));
        assert!(!ACK_SQL.contains("closed_at"));
    }

    #[test]
    fn privileges_never_write_outside_wake() {
        assert!(
            WAKE_DELIVER_PRIVILEGES
                .iter()
                .all(|(t, p)| *t == "wake" || *p == "SELECT")
        );
        assert!(!WAKE_DELIVER_PRIVILEGES.iter().any(|(t, _)| *t == "inbox"));
    }

    #[test]
    fn frame_shape_matches_proto() {
        let f = wake_frame("w1", "a1", "m1", "c1", "r1", None, "mention");
        assert!(f.get("workId").is_none());
        assert!(super::super::operator_hub::parse_server_frame(&f.to_string()).is_some());
        let f = wake_frame("w1", "a1", "m1", "c1", "r1", Some("k1"), "mention");
        let p: harkroom_proto::p2::ServerToOperatorFrame = serde_json::from_value(f).unwrap();
        assert_eq!(
            p,
            harkroom_proto::p2::ServerToOperatorFrame::Wake {
                wake_id: "w1".into(),
                agent_id: "a1".into(),
                message_id: "m1".into(),
                channel_id: "c1".into(),
                thread_root_id: "r1".into(),
                work_id: Some("k1".into()),
                reason: "mention".into(),
            }
        );
    }

    #[test]
    fn unacked_is_reported_once_after_the_window_and_only_for_sent_pairs() {
        let t0 = Instant::now();
        let after = Duration::from_secs(UNACKED_AFTER_SECS);
        let key = |w: &str, o: &str| (w.to_owned(), o.to_owned());
        let mut s = Sent::default();
        // 보낸 적 없는 쌍은 재지 않는다.
        assert_eq!(s.take_unacked(&key("w1", "op"), t0 + after, after), None);
        s.insert(key("w1", "op"), t0);
        s.insert(key("w2", "op"), t0);
        assert_eq!(
            s.take_unacked(&key("w1", "op"), t0 + Duration::from_secs(29), after),
            None
        );
        assert_eq!(
            s.take_unacked(&key("w1", "op"), t0 + Duration::from_secs(45), after),
            Some((45, false))
        );
        // 한 번만.
        assert_eq!(
            s.take_unacked(&key("w1", "op"), t0 + Duration::from_secs(60), after),
            None
        );
        // ack 프레임은 왔는데 행이 `pending` 으로 남은 쌍 — 다른 오퍼레이터의 ack 는 섞이지 않는다.
        s.note_ack("other", "w2");
        s.note_ack("op", "w9");
        assert_eq!(s.len(), 2);
        s.note_ack("op", "w2");
        assert_eq!(
            s.take_unacked(&key("w2", "op"), t0 + after, after),
            Some((30, true))
        );
        // 후보에서 빠지면 버리고, 다시 후보가 되어 보내면 새로 잰다.
        s.retain(&HashSet::from([key("w2", "op")]));
        assert_eq!(s.len(), 1);
        assert!(!s.contains(&key("w1", "op")));
        s.insert(key("w1", "op"), t0 + Duration::from_secs(100));
        assert_eq!(
            s.take_unacked(&key("w1", "op"), t0 + Duration::from_secs(131), after),
            Some((31, false))
        );
        // 되돌린 깨움은 그 깨움의 쌍만 버린다.
        s.insert(key("w2", "op2"), t0);
        s.forget_wake("w2");
        assert!(!s.contains(&key("w2", "op")) && !s.contains(&key("w2", "op2")));
        assert!(s.contains(&key("w1", "op")));
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn events_carry_ids_and_reason_only() {
        let e = sent_event("w", "a", "c", "r", "mention", "op");
        assert_eq!(e.kind, "wake.frame_sent");
        assert_eq!(e.ref_id.as_deref(), Some("w"));
        assert_eq!(e.account_id.as_deref(), Some("a"));
        assert_eq!(e.value, None);
        assert_eq!(
            e.detail.unwrap(),
            json!({"operatorId": "op", "reason": "mention"})
        );
        let e = unacked_event("w", "a", "c", "r", "delegation", "op", 45, true);
        assert_eq!(e.kind, "wake.frame_unacked");
        assert_eq!(e.value, Some(45));
        assert_eq!(
            e.detail.unwrap(),
            json!({"operatorId": "op", "reason": "delegation", "ackSeen": true})
        );
        // 훑는 주기보다 길어야 한 번 훑는 사이의 정상 ack 를 「없음」으로 세지 않는다.
        assert!(UNACKED_AFTER_SECS > WAKE_DELIVER_INTERVAL.as_secs());
    }

    #[test]
    fn uuid_shape() {
        assert!(is_uuid_shaped("00000000-0000-4000-8000-00000000000a"));
        assert!(!is_uuid_shaped("w1"));
        assert!(!is_uuid_shaped("00000000-0000-4000-8000-00000000000'"));
    }
}
