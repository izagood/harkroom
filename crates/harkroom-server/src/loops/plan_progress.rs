//! 계획 멈춤 판정 루프(s64 그림자 → s65 드러내기). 최근 계획판(`thread_plan`)의 `active` 단계 가운데 아무도 움직이지 않는 것을
//! 본다(`core::plan_progress`). 갈래 둘: `quiet`(신호 없음)·`would_stall`(신호 없음 + 담당의 최근 글 없음 + 단계별 시계가
//! [`StallState::after_sec`] 를 넘김). **글을 올리거나 누구를 깨우지 않는다** — 멈춘 일을 다시 움직이는 것은 목적 루프
//! (`core::objective`) 몫이고, 여기서는 시계와 화면 표시만 맡는다. 루프 이름(`plan.progress`)과 측정 갈래 이름은 옛 것을 그대로 쓴다.
//!
//! - 스위치: [`STALL_SWITCH_ENV`] — 꺼짐(기본)·`shadow`·`on`([`stall_mode`]). 꺼져 있으면 아래 어느 것도 읽거나 쓰지 않는다.
//!   - `shadow`: 단계별 시계(`thread_plan.stall`)를 적고 수와 단계 id 를 기록한다. 화면 표시는 없다.
//!   - `on`: 거기에 더해 읽기 답이 멈춘 단계를 싣는다(`core::thread_plan_read`).
//! - 읽기: 계획([`PLANS_SQL`]) → 단계에 달린 카드 글의 `meta.ask`([`CARDS_SQL`]) → 담당 중 에이전트 계정([`AGENTS_SQL`]) →
//!   열린 위임([`DELEGATIONS_SQL`] — 단계가 적힌 것은 누구에게 갔든)·살아 있는 턴 임대([`LEASES_SQL`])·걸린 예약
//!   ([`WAKES_SQL`])·열린 PR 감시([`PR_WATCHES_SQL`])·담당이 그 스레드에 세운 열린 카드([`ASKING_SQL`]). 조용한 단계가 하나라도
//!   있을 때만 담당의 최근 글([`ACTIVITY_SQL`])을 더 읽는다. 권한 카드(`meta.permissionRequest`)는 보지 않는다(없는 카드로 친다).
//! - 상한: 한 번에 [`MAX_PLANS`] 장(최근에 고친 순, [`PLAN_WINDOW_DAYS`] 일 안), 한 계획에서 판정 [`MAX_VERDICTS`] 개.
//! - 시계: 단계를 `active` 로 처음 본 때부터 잰다(스위치를 켠 순간 이미 `active` 인 단계는 켠 때부터). 신호가 보이면 다시 시작한다.
//!   시각은 DB 의 `now()` 하나만 쓴다. 칸을 고쳐도 `rev`·`updated_at` 은 그대로다(판이 바뀐 것이 아니다).
//! - 기록: 한 계획의 (조용한, 멈춘) 단계가 **지난 기록과 달라졌을 때만** 갈래마다 한 줄(`kind` = `plan.progress`). 지난 기록은
//!   프로세스 메모리에만 둔다 — 다시 뜨면 한 번 더 남는다.
//! - 권한: 계획 읽기([`PLAN_PROGRESS_PRIVILEGES`]) 위에 [`PLAN_STALL_PRIVILEGES`]·[`PLAN_STALL_CLOCK_PRIVILEGES`] — 없으면 판정하지 않는다.
//! - 시간: [`STALL_HOURS_ENV`](기본 [`DEFAULT_STALL_HOURS`] 시간, 위임 유휴 기한과 같다).
//! - 같은 tick 에 단계 처분 판정(HD0′ 그림자, `loops::plan_dispose`)이 얹힌다.
use super::{GateResult, run_gated};
use crate::core::measure::{self, Event};
use crate::core::plan_progress::{self as judge, Card, Clock};
use crate::core::wake_deliver::is_uuid_shaped;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// sweep 주기.
pub const PLAN_PROGRESS_INTERVAL: Duration = Duration::from_secs(60);
/// 한 sweep 이 보는 최대 계획 수. [`PLANS_SQL`] 의 `limit` 과 같아야 한다(시험이 본다).
pub const MAX_PLANS: i64 = 50;
/// 이 일수 안에 고쳐진 계획만 본다. [`PLANS_SQL`] 의 수와 같아야 한다(시험이 본다).
pub const PLAN_WINDOW_DAYS: i64 = 14;
/// 한 계획에서 내는 최대 판정 수.
pub const MAX_VERDICTS: usize = 20;
/// 측정 갈래 이름.
pub const KIND_PLAN_PROGRESS: &str = "plan.progress";
/// 멈춤 판정 스위치 env — 꺼짐(기본)·`shadow`·`on`.
pub const STALL_SWITCH_ENV: &str = "HARKROOM_PLAN_STALL";
/// 멈춤으로 볼 시간(시간 단위) env.
pub const STALL_HOURS_ENV: &str = "HARKROOM_PLAN_STALL_HOURS";
/// 멈춤으로 볼 시간의 기본값 — 위임 유휴 기한(`delegation_deadline::DELEGATION_IDLE_SEC`)과 같다.
pub const DEFAULT_STALL_HOURS: i64 = 6;
/// 멈춤으로 볼 시간의 상한(30일).
pub const MAX_STALL_HOURS: i64 = 24 * 30;

/// 한 sweep 이 읽는 문서의 총량 상한(바이트, `thread_plan.doc_bytes` 합). [`PLANS_SQL`] 의 수와 같아야 한다(시험이 본다).
/// 최근 순으로 이 총량에 드는 계획까지만 문서를 읽는다 — 맨 앞 한 장은 크기와 상관없이 읽는다.
pub const MAX_PLAN_BYTES: i64 = 16 * 1024 * 1024;

/// 최근에 고친 계획 — 검사에 걸린 판(`flag_reason`)은 뺀다. 후보([`MAX_PLANS`] 장)는 문서를 풀지 않고 크기 칸으로 고르고,
/// 총량([`MAX_PLAN_BYTES`])에 드는 것만 문서를 읽는다. 넷째 칸은 후보 수다(읽은 수보다 크면 총량에 밀린 계획이 있다).
pub const PLANS_SQL: &str = "select p.root_id::text, p.channel_id::text, p.doc::text, b.candidates::int8 \
      from (select c.root_id, c.updated_at, c.doc_bytes, count(*) over () as candidates, \
                   sum(c.doc_bytes::int8) over (order by c.updated_at desc, c.root_id) as run \
              from (select root_id, updated_at, doc_bytes from thread_plan \
                     where flag_reason is null and updated_at > now() - make_interval(days => 14) \
                     order by updated_at desc, root_id limit 50) c) b \
      join thread_plan p on p.root_id = b.root_id \
     where b.run <= 16777216 or b.run = b.doc_bytes \
     order by b.updated_at desc, b.root_id";

/// 카드 글의 `meta.ask` — 지워진 글·권한 카드는 뺀다.
pub const CARDS_SQL: &str = "select id::text, (meta->'ask')::text from message \
      where id = any($1::uuid[]) and deleted_at is null and meta ? 'ask' and not (meta ? 'permissionRequest')";

/// 담당 중 에이전트 계정.
pub const AGENTS_SQL: &str =
    "select id::text from account where id = any($1::uuid[]) and kind = 'agent'";

/// 이 루프가 쓰는 권한(표, 권한) — 읽기뿐이다. 없으면 `main.rs` 가 루프를 띄우지 않는다. 기록은 `core::measure` 몫이다.
pub const PLAN_PROGRESS_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
];

/// 열린 위임 — (스레드, 받은 계정, 단계 id). `$1` 스레드들, `$2` 담당들. 결과가 온 뒤 닫히기를 기다리는 것(`reported`)은 열린 것이 아니다.
/// 단계가 적힌 위임은 **누구에게 갔든** 읽는다(그 단계의 신호다). 단계가 안 적힌 위임은 담당에게 간 것만 읽는다.
pub const DELEGATIONS_SQL: &str = "select d.thread_root_id::text, i.delegate_account_id::text, d.plan_step_id \
      from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
      where i.outcome is null and d.thread_root_id = any($1::uuid[]) \
        and (d.plan_step_id is not null or i.delegate_account_id = any($2::uuid[]))";

/// 살아 있는 턴 임대 — (스레드, 담당).
pub const LEASES_SQL: &str = "select thread_root_id::text, agent_id::text from secret_turn_lease \
      where ended_at is null and expires_at > now() and agent_id = any($2::uuid[]) and thread_root_id = any($1::uuid[])";

/// 걸려 있는 예약 — (스레드, 담당). 앵커는 예약 글에서 되찾는다.
pub const WAKES_SQL: &str = "select coalesce(m.thread_root_id, m.id)::text, w.account_id::text \
      from agent_wake w join message m on m.id = w.message_id \
      where w.fired_at is null and w.canceled_at is null and w.account_id = any($2::uuid[]) \
        and coalesce(m.thread_root_id, m.id) = any($1::uuid[])";

/// 열린 PR 감시 — (스레드, 건 계정).
pub const PR_WATCHES_SQL: &str = "select s.thread_root_id::text, s.account_id::text \
      from pr_watch_subscriber s join pr_watch w on w.id = s.watch_id \
      where w.state = 'open' and s.account_id = any($2::uuid[]) and s.thread_root_id = any($1::uuid[])";

/// 담당이 그 스레드에 세운 열린 카드 — (스레드, 세운 계정). 답했거나 닫힌 카드·지워진 글·권한 카드는 뺀다.
pub const ASKING_SQL: &str = "select distinct thread_root_id::text, author_id::text from message \
      where thread_root_id = any($1::uuid[]) and author_id = any($2::uuid[]) and deleted_at is null \
        and meta ? 'ask' and not (meta ? 'permissionRequest') \
        and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null";

/// `$3` 초 안에 그 스레드에 글을 쓴 (스레드, 계정). 서버가 그 계정 이름으로 세운 줄(`system` — PR 감시·멈춤 깨움 줄)은 글이 아니다.
pub const ACTIVITY_SQL: &str = "select distinct thread_root_id::text, author_id::text from message \
      where thread_root_id = any($1::uuid[]) and author_id = any($2::uuid[]) and kind <> 'system' \
        and created_at > now() - make_interval(secs => $3::double precision)";

/// 계획들의 시계 칸과 DB 의 지금(epoch 초) — (스레드, 칸, 지금).
pub const CLOCKS_SQL: &str = "select root_id::text, stall::text, extract(epoch from now())::int8 from thread_plan \
      where root_id = any($1::uuid[])";

/// 시계 칸만 고친다 — `rev`·`updated_at`·`doc` 은 건드리지 않는다.
pub const CLOCK_WRITE_SQL: &str =
    "update thread_plan set stall = $2::jsonb where root_id = $1::uuid";

/// 멈춤 판정이 더 쓰는 권한 — 읽기뿐이다. 없으면 멈춤 판정만 빠진다. 턴 임대는 토큰 칸을 읽지 않으므로 칸 단위로 적는다.
pub const PLAN_STALL_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("agent_wake", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
];

/// 시계 칸을 읽고 쓰는 권한 — 없으면 멈춤 판정이 빠진다(시계 없이 판정하지 않는다).
pub const PLAN_STALL_CLOCK_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan.stall", "SELECT"),
    ("thread_plan.stall", "UPDATE"),
];

/// 멈춤 판정 스위치.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallMode {
    Off,
    /// 시계를 적고 수만 기록한다.
    Shadow,
    /// 거기에 더해 읽기 답이 멈춘 단계를 싣는다.
    On,
}

/// 스위치 값 → 모드. `shadow`·`on` 만 켠다(빈 값·모르는 값은 꺼짐).
pub fn stall_mode(raw: Option<&str>) -> StallMode {
    match raw.map(str::trim) {
        Some("shadow") => StallMode::Shadow,
        Some("on") => StallMode::On,
        _ => StallMode::Off,
    }
}

/// env 값 → 멈춤으로 볼 초. 1~[`MAX_STALL_HOURS`] 의 정수만 받고, 그 밖(빈 값·0·음수·글자)은 기본값이다.
pub fn stall_after_sec(raw: Option<&str>) -> i64 {
    raw.and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|h| (1..=MAX_STALL_HOURS).contains(h))
        .unwrap_or(DEFAULT_STALL_HOURS)
        * 3600
}

/// 지난 기록의 한 줄 — (조용한 단계들, 멈춘 단계들).
pub type StallSeen = (Vec<String>, Vec<String>);

/// 멈춤 판정의 설정과 지난 기록 — 계획 뿌리 id → 지난 판정.
pub struct StallState {
    pub after_sec: i64,
    pub seen: HashMap<String, StallSeen>,
}

impl StallState {
    pub fn new(after_sec: i64) -> Self {
        Self {
            after_sec,
            seen: HashMap::new(),
        }
    }
}

/// 한 계획의 멈춤 판정 → 남길 줄. 지난 기록과 **단계가 같으면** 없다. 빈 갈래는 줄을 내지 않는다. 줄에는 단계 id 가 실린다.
pub fn stall_events_for(
    state: &mut StallState,
    root: &str,
    channel: &str,
    v: &judge::Stall,
) -> Vec<Event> {
    let now = (v.quiet.clone(), v.would_stall.clone());
    if state.seen.get(root).cloned().unwrap_or_default() == now {
        return vec![];
    }
    if now.0.is_empty() && now.1.is_empty() {
        state.seen.remove(root);
    } else {
        state.seen.insert(root.to_string(), now);
    }
    let after_sec = state.after_sec;
    [("quiet", &v.quiet), ("would_stall", &v.would_stall)]
        .into_iter()
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(branch, ids)| Event {
            kind: KIND_PLAN_PROGRESS,
            channel_id: Some(channel.to_string()),
            thread_root_id: Some(root.to_string()),
            value: Some(ids.len() as i64),
            detail: Some(json!({
                "branch": branch, "truncated": v.truncated, "afterSec": after_sec, "steps": ids,
            })),
            ..Event::default()
        })
        .collect()
}

fn uuids(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let set: HashSet<String> = ids.into_iter().filter(|s| is_uuid_shaped(s)).collect();
    set.into_iter().collect()
}

type Pairs = Vec<(String, String)>;

/// 멈춤 판정 한 번 — 남길 줄들. 시계 칸을 고친다. 글을 올리거나 누구를 깨우지 않는다.
/// `active` 단계에 에이전트 담당이 없고 남은 시계도 없으면 신호를 읽지 않는다.
async fn sweep_stall(
    pool: &PgPool,
    state: &mut StallState,
    plans: &[(String, String, Value)],
    cards: &HashMap<String, Card>,
    agents: &HashSet<String>,
) -> Result<Vec<Event>, sqlx::Error> {
    state
        .seen
        .retain(|root, _| plans.iter().any(|(r, _, _)| r == root));
    // 판정할 단계가 있는 계획만 — (스레드, 담당).
    let mut roots = vec![];
    let mut who = HashSet::new();
    for (root, _, doc) in plans {
        let mine: Vec<String> = judge::active_steps(doc)
            .into_iter()
            .map(|(_, a)| a)
            .filter(|a| agents.contains(a))
            .collect();
        if !mine.is_empty() && is_uuid_shaped(root) {
            roots.push(root.clone());
            who.extend(mine);
        }
    }
    let mut signals: HashMap<String, judge::Signals> = HashMap::new();
    if !roots.is_empty() {
        let who: Vec<String> = who.into_iter().collect();
        let delegations: Vec<(String, String, Option<String>)> = sqlx::query_as(DELEGATIONS_SQL)
            .bind(&roots)
            .bind(&who)
            .fetch_all(pool)
            .await?;
        for (root, account, step) in delegations {
            let s = signals.entry(root).or_default();
            match step {
                Some(step) => {
                    s.step_open.insert(step.clone());
                    s.step_delegations.insert((account, step));
                }
                None => {
                    s.loose_delegations.insert(account);
                }
            };
        }
        for sql in [LEASES_SQL, WAKES_SQL, PR_WATCHES_SQL] {
            let rows: Pairs = sqlx::query_as(sql)
                .bind(&roots)
                .bind(&who)
                .fetch_all(pool)
                .await?;
            for (root, account) in rows {
                signals.entry(root).or_default().turns.insert(account);
            }
        }
        let rows: Pairs = sqlx::query_as(ASKING_SQL)
            .bind(&roots)
            .bind(&who)
            .fetch_all(pool)
            .await?;
        for (root, account) in rows {
            signals.entry(root).or_default().asking.insert(account);
        }
        // 조용한 단계가 있는 스레드만 담당의 최근 글을 더 읽는다.
        let none = judge::Signals::default();
        let quiet: Vec<String> = plans
            .iter()
            .filter(|(root, _, _)| roots.contains(root))
            .filter(|(root, _, doc)| {
                let s = signals.get(root).unwrap_or(&none);
                judge::stall_views(doc, cards, agents, s)
                    .iter()
                    .any(|v| !v.signal)
            })
            .map(|(root, _, _)| root.clone())
            .collect();
        if !quiet.is_empty() {
            let rows: Pairs = sqlx::query_as(ACTIVITY_SQL)
                .bind(&quiet)
                .bind(&who)
                .bind(state.after_sec as f64)
                .fetch_all(pool)
                .await?;
            for (root, account) in rows {
                signals.entry(root).or_default().recent.insert(account);
            }
        }
    }
    // 시계 — 판정할 단계가 없는 계획도 읽는다(남은 시계를 지워야 한다).
    let all: Vec<String> = plans
        .iter()
        .map(|(r, _, _)| r.clone())
        .filter(|r| is_uuid_shaped(r))
        .collect();
    let rows: Vec<(String, String, i64)> = if all.is_empty() {
        vec![]
    } else {
        sqlx::query_as(CLOCKS_SQL)
            .bind(&all)
            .fetch_all(pool)
            .await?
    };
    let clocks: HashMap<String, (Clock, i64)> = rows
        .into_iter()
        .map(|(root, raw, now)| {
            let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            (root, (Clock::parse(&v), now))
        })
        .collect();
    let none = judge::Signals::default();
    let after = state.after_sec;
    let mut out = vec![];
    for (root, channel, doc) in plans {
        // 그 사이 지워진 계획은 건너뛴다.
        let Some((prev, now)) = clocks.get(root) else {
            continue;
        };
        let now = *now;
        let views = if roots.contains(root) {
            judge::stall_views(doc, cards, agents, signals.get(root).unwrap_or(&none))
        } else {
            vec![]
        };
        let (mut clock, mut dirty) = judge::tick_clock(prev, now, &views);
        let v = judge::stall_of(&views, Some((&clock, now, after)), MAX_VERDICTS);
        dirty |= judge::mark_stalled(&mut clock, &v.would_stall, now);
        if dirty {
            sqlx::query(CLOCK_WRITE_SQL)
                .bind(root)
                .bind(clock.to_json().to_string())
                .execute(pool)
                .await?;
        }
        out.extend(stall_events_for(state, root, channel, &v));
    }
    Ok(out)
}

/// sweep 한 번 — 남길 줄들. `stall` 이 없으면 아무것도 읽지 않는다. 있으면 멈춤 판정을 한다(시계 칸을 고친다).
pub async fn sweep(
    pool: &PgPool,
    stall: Option<&mut StallState>,
) -> Result<Vec<Event>, sqlx::Error> {
    let Some(state) = stall else {
        return Ok(vec![]);
    };
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as(PLANS_SQL).fetch_all(pool).await?;
    if let Some(candidates) = rows.first().map(|r| r.3)
        && candidates > rows.len() as i64
    {
        eprintln!(
            "loop plan.progress: byte budget ({MAX_PLAN_BYTES}) — read {} of {candidates} plans this sweep",
            rows.len()
        );
    }
    let plans: Vec<(String, String, Value)> = rows
        .into_iter()
        .filter_map(|(root, channel, doc, _)| {
            Some((root, channel, serde_json::from_str(&doc).ok()?))
        })
        .collect();
    let card_ids = uuids(plans.iter().flat_map(|(_, _, d)| judge::card_ids(d)));
    let mut cards: HashMap<String, Card> = HashMap::new();
    if !card_ids.is_empty() {
        let found: Vec<(String, Option<String>)> = sqlx::query_as(CARDS_SQL)
            .bind(&card_ids)
            .fetch_all(pool)
            .await?;
        for (id, ask) in found {
            let ask: Value = ask
                .and_then(|a| serde_json::from_str(&a).ok())
                .unwrap_or(Value::Null);
            cards.insert(id, judge::card_state(&ask));
        }
    }
    // 멈춤 판정은 `active` 단계의 담당 중 에이전트만 본다.
    let assignees = uuids(
        plans
            .iter()
            .flat_map(|(_, _, d)| judge::active_steps(d).into_iter().map(|(_, a)| a)),
    );
    let agents: HashSet<String> = if assignees.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar(AGENTS_SQL)
            .bind(&assignees)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    };
    sweep_stall(pool, state, &plans, &cards, &agents).await
}

/// 멈춤 판정 설정 — `main.rs` 가 스위치와 권한을 보고 만든다.
pub struct StallConfig {
    pub after_sec: i64,
    /// `on` — 측정 기록이 꺼져 있어도 돈다(화면 표시는 기록과 상관없다).
    pub on: bool,
}

/// 루프를 띄운다 — 60초마다. 주인이 `rust` 일 때만 실제로 돈다. `gate` 는 문지기(잠금) 연결 전용 풀, `pool` 은 sweep 풀이다.
/// `stall` 이 있으면 멈춤 판정을 한다(그 권한이 있을 때만 준다).
/// `dispose` 가 있으면 단계 처분 판정(HD0′ 그림자, `loops::plan_dispose`)도 같은 tick 에서 훑는다.
pub fn spawn(
    gate: PgPool,
    pool: PgPool,
    stall: Option<StallConfig>,
    mut dispose: Option<super::plan_dispose::DisposeState>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PLAN_PROGRESS_INTERVAL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let always = stall.as_ref().is_some_and(|c| c.on);
        let mut stall = stall.map(|c| StallState::new(c.after_sec));
        loop {
            every.tick().await;
            // 남길 곳이 없으면 읽지도 않는다 — 멈춤 판정이 켜져(`on`) 있을 때만 기록 없이도 돈다.
            let record = measure::pool();
            if record.is_none() && !always {
                continue;
            }
            let (p, st, ds) = (&pool, stall.as_mut(), dispose.as_mut());
            match run_gated(&gate, "plan.progress", || async move {
                for e in sweep(p, st).await? {
                    if let Some(record) = record {
                        measure::record_with(record, e).await;
                    }
                }
                // 처분 판정(그림자) — 남길 곳이 있을 때만 읽는다.
                if let (Some(ds), Some(record)) = (ds, record) {
                    for e in super::plan_dispose::sweep(p, ds).await? {
                        measure::record_with(record, e).await;
                    }
                    // HD3′ — 훑기 깨움(스위치 `on`). 실패는 한 건씩 삼킨다.
                    for w in super::plan_dispose::take_wakes(ds) {
                        crate::core::objective_loop::sweep_recall(&w.root, &w.manager, &w.steps)
                            .await;
                    }
                }
                Ok::<(), sqlx::Error>(())
            })
            .await
            {
                // 실패는 다음 시각에 다시 한다 — 늦어도 해가 없다. 오류 문구만(행 내용 없음).
                GateResult::Gate(e) => eprintln!("loop plan.progress: gate failed: {e}"),
                GateResult::Sweep(e) => eprintln!("loop plan.progress: sweep failed: {e}"),
                _ => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_matches_constants_and_only_reads() {
        assert!(PLANS_SQL.contains(&format!("limit {MAX_PLANS}) c")));
        // 문서는 크기 칸으로 고른 뒤에만 읽고, 총량 상한이 문장에 그대로 있다.
        assert!(PLANS_SQL.contains(&format!("b.run <= {MAX_PLAN_BYTES} or b.run = b.doc_bytes")));
        assert_eq!(PLANS_SQL.matches("doc::text").count(), 1);
        assert!(PLANS_SQL.contains(&format!("make_interval(days => {PLAN_WINDOW_DAYS})")));
        assert!(PLANS_SQL.contains("flag_reason is null"));
        for sql in [
            PLANS_SQL,
            CARDS_SQL,
            AGENTS_SQL,
            DELEGATIONS_SQL,
            LEASES_SQL,
            WAKES_SQL,
            PR_WATCHES_SQL,
            ASKING_SQL,
            ACTIVITY_SQL,
            CLOCKS_SQL,
        ] {
            assert!(sql.starts_with("select "));
            for w in ["insert ", "update ", "delete "] {
                assert!(!sql.contains(w), "{sql}");
            }
        }
        assert!(CARDS_SQL.contains("deleted_at is null"));
        assert!(CARDS_SQL.contains("not (meta ? 'permissionRequest')"));
        assert!(AGENTS_SQL.contains("kind = 'agent'"));
    }

    #[test]
    fn privileges_are_select_only() {
        assert!(PLAN_PROGRESS_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        let tables: Vec<&str> = PLAN_PROGRESS_PRIVILEGES.iter().map(|(t, _)| *t).collect();
        assert_eq!(tables, ["thread_plan", "message", "account"]);
    }

    #[test]
    fn stall_reads_only_open_things_and_never_the_lease_token() {
        assert!(DELEGATIONS_SQL.contains("i.outcome is null"));
        assert!(LEASES_SQL.contains("ended_at is null and expires_at > now()"));
        assert!(!LEASES_SQL.contains("token"));
        assert!(WAKES_SQL.contains("w.fired_at is null and w.canceled_at is null"));
        assert!(PR_WATCHES_SQL.contains("w.state = 'open'"));
        assert!(ACTIVITY_SQL.contains("make_interval(secs => $3"));
        // 스레드·계정으로 좁히지 않는 읽기는 없다.
        for sql in [
            DELEGATIONS_SQL,
            LEASES_SQL,
            WAKES_SQL,
            PR_WATCHES_SQL,
            ASKING_SQL,
            ACTIVITY_SQL,
        ] {
            assert!(
                sql.contains("any($1::uuid[])") && sql.contains("any($2::uuid[])"),
                "{sql}"
            );
        }
        assert!(PLAN_STALL_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
        let lease: Vec<&str> = PLAN_STALL_PRIVILEGES
            .iter()
            .map(|(t, _)| *t)
            .filter(|t| t.starts_with("secret_turn_lease"))
            .collect();
        assert_eq!(
            lease,
            [
                "secret_turn_lease.agent_id",
                "secret_turn_lease.thread_root_id",
                "secret_turn_lease.ended_at",
                "secret_turn_lease.expires_at"
            ]
        );
        // 임대 읽기가 쓰는 칸은 권한에 적힌 칸뿐이다.
        for col in ["agent_id", "thread_root_id", "ended_at", "expires_at"] {
            assert!(LEASES_SQL.contains(col), "{col}");
        }
    }

    #[test]
    fn stall_hours_default_and_bounds() {
        assert_eq!(DEFAULT_STALL_HOURS, 6);
        assert_eq!(stall_after_sec(None), 6 * 3600);
        for bad in ["", "0", "-1", "x", "1.5", "721"] {
            assert_eq!(stall_after_sec(Some(bad)), 6 * 3600, "{bad}");
        }
        assert_eq!(stall_after_sec(Some("1")), 3600);
        assert_eq!(stall_after_sec(Some(" 12\n")), 12 * 3600);
        assert_eq!(stall_after_sec(Some("720")), 720 * 3600);
    }

    #[test]
    fn stall_switch_is_off_unless_shadow_or_on() {
        assert_eq!(stall_mode(None), StallMode::Off);
        for off in ["", "0", "1", "true", "On", "live", "Shadow"] {
            assert_eq!(stall_mode(Some(off)), StallMode::Off, "{off}");
        }
        assert_eq!(stall_mode(Some("shadow")), StallMode::Shadow);
        assert_eq!(stall_mode(Some(" on\n")), StallMode::On);
    }

    #[test]
    fn stall_writes_touch_only_the_clock_column_and_the_managers_own_inbox() {
        assert_eq!(
            CLOCK_WRITE_SQL,
            "update thread_plan set stall = $2::jsonb where root_id = $1::uuid"
        );
        for w in ["rev", "updated_at", "doc"] {
            assert!(!CLOCK_WRITE_SQL.contains(w), "{w}");
        }
        // 열린 카드만, 권한 카드는 빼고. 서버가 세운 줄은 담당의 글이 아니다.
        assert!(ASKING_SQL.contains("not (meta ? 'permissionRequest')"));
        assert!(
            ASKING_SQL.contains("answeredWith' is null")
                && ASKING_SQL.contains("closedAt' is null")
        );
        assert!(ACTIVITY_SQL.contains("kind <> 'system'"));
        // 단계가 적힌 위임은 받은 사람을 가리지 않는다.
        assert!(
            DELEGATIONS_SQL
                .contains("d.plan_step_id is not null or i.delegate_account_id = any($2::uuid[])")
        );
        assert_eq!(
            PLAN_STALL_CLOCK_PRIVILEGES,
            [
                ("thread_plan.stall", "SELECT"),
                ("thread_plan.stall", "UPDATE")
            ]
        );
    }

    #[test]
    fn stall_events_carry_branch_count_window_and_step_ids() {
        let mut st = StallState::new(3600);
        let v = |quiet: &[&str], stall: &[&str]| judge::Stall {
            quiet: quiet.iter().map(|s| s.to_string()).collect(),
            would_stall: stall.iter().map(|s| s.to_string()).collect(),
            truncated: false,
        };
        let ev = stall_events_for(&mut st, "r1", "c1", &v(&["s1", "s2"], &["s2"]));
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].value, Some(2));
        assert_eq!(
            ev[0].detail,
            Some(
                json!({"branch": "quiet", "truncated": false, "afterSec": 3600, "steps": ["s1", "s2"]})
            )
        );
        assert_eq!(ev[1].value, Some(1));
        assert_eq!(ev[1].detail.as_ref().unwrap()["branch"], "would_stall");
        assert_eq!(ev[1].detail.as_ref().unwrap()["steps"], json!(["s2"]));
        assert!(ev.iter().all(|e| e.kind == KIND_PLAN_PROGRESS));
        assert!(ev[0].account_id.is_none() && ev[0].ref_id.is_none());
        // 같은 단계들은 한 번만. 수가 같아도 단계가 바뀌면 다시 남긴다. 비면 지난 기록을 지운다.
        assert!(stall_events_for(&mut st, "r1", "c1", &v(&["s1", "s2"], &["s2"])).is_empty());
        assert_eq!(
            stall_events_for(&mut st, "r1", "c1", &v(&["s1", "s3"], &["s3"])).len(),
            2
        );
        assert_eq!(
            stall_events_for(&mut st, "r1", "c1", &v(&["s1", "s3"], &[])).len(),
            1
        );
        assert!(stall_events_for(&mut st, "r1", "c1", &v(&[], &[])).is_empty());
        assert!(st.seen.is_empty());
        assert_eq!(
            stall_events_for(&mut st, "r1", "c1", &v(&["s1"], &["s1"])).len(),
            2
        );
    }

    #[test]
    fn loop_name_is_registered() {
        assert!(super::super::LOOP_NAMES.contains(&"plan.progress"));
    }

    #[test]
    fn only_uuid_shaped_ids_reach_the_cast() {
        let got = uuids([
            "a0000000-0000-0000-0000-000000000001".to_string(),
            "a0000000-0000-0000-0000-000000000001".to_string(),
            "not-a-uuid".to_string(),
        ]);
        assert_eq!(got, ["a0000000-0000-0000-0000-000000000001"]);
    }
}
