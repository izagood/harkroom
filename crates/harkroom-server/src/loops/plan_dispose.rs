//! 단계 처분 판정(HD0′)의 훑기 — 최근 계획판마다 끝나지 않은 단계의 처분을 계산하고(`core::plan_dispose`),
//! 수와 꼴을 `measure_event` 에 남긴다. 계획 진행 루프(`loops::plan_progress`)의 tick 에서 돈다.
//!
//! - 스냅숏(스위치 `turn` 부터, [`PLAN_DISPOSE_SNAPSHOT_PRIVILEGES`] 가 있을 때): 미처분 단계를 계획 행의 `dispose` 칸에 적는다
//!   (`core::plan_dispose_snapshot` — 바뀔 때와 심박에만). 읽기 답(`core::thread_plan_read`·`core::msg_list`)이 그것을 싣는다.
//!   `doc`·`rev`·`updated_at` 은 건드리지 않는다. 그림자(`shadow`)에서는 아무 행도 쓰지 않는다.
//!
//! - 스위치: [`SWITCH_ENV`] 가 `shadow`·`turn`·`on` 일 때([`mode`]). 기본은 꺼짐이고, 꺼져 있으면 아무것도 읽지 않는다.
//!   `turn` 부터는 턴 끝 검사(HD2′, `core::objective_loop`)가 [`undisposed_for`] 로 한 스레드를 읽어 관리자를 다시 부른다.
//! - 읽기: 계획([`plan_progress::PLANS_SQL`]) → 단계에 단 카드 → 담당·관리자 중 에이전트 → 단계가 적힌 열린 위임
//!   ([`STEP_DELEGATIONS_SQL`]) → 살아 있는 턴 임대 → 그 스레드에 열린 PR 감시([`WATCHED_SQL`]) → 열린 멈춤 카드
//!   ([`STALL_CARDS_SQL`]) → 관리자의 뿌리 작업이 닫혔나([`CLOSED_ROOTS_SQL`], 그 권한이 있을 때만). 계획 수와 무관하게 조회는 고정 개수다.
//! - 기록: 한 계획의 요약이 **지난 기록과 달라졌을 때만** 한 줄(`kind` = [`KIND_PLAN_DISPOSE`], `value` = 미처분 수).
//!   `detail` 에 처분별 수·미처분 단계 id 와 꼴([`MAX_STEPS`] 개까지)·「관리자를 불렀을지」(`recall`)·뿌리 작업이 닫혔는지
//!   (`rootClosed`, 못 읽으면 null)·이 훑기에 든 시간(`sweepMs`)을 싣는다. 미처분이 0 이 된 계획은 0 한 줄을 남기고 기록에서 뺀다.
//! - 「불렀을지」는 훑기 시점의 근삿값이다 — 실제 다시 부름은 턴 끝 검사가 한다(스위치 `turn` 부터).
use crate::core::measure::Event;
use crate::core::plan_dispose::{self as judge, Facts, Recall};
use crate::core::plan_dispose_snapshot::{self as snapshot, Snapshot};
use crate::core::plan_progress::{self as progress, Card};
use crate::core::wake_deliver::is_uuid_shaped;
use crate::loops::plan_progress::{AGENTS_SQL, CARDS_SQL, LEASES_SQL, PLANS_SQL};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// 스위치 환경 변수 — `shadow` 만 켠다.
pub const SWITCH_ENV: &str = "HARKROOM_PLAN_DISPOSE";
pub const KIND_PLAN_DISPOSE: &str = "plan.dispose";
/// 한 줄에 싣는 미처분 단계 수.
pub const MAX_STEPS: usize = 20;

/// 스위치 단계 — 뒤로 갈수록 앞 단계를 포함한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    /// 아무것도 읽지 않는다(기본).
    Off,
    /// 그림자 기록만(HD0′).
    Shadow,
    /// 그림자 + 턴 끝 검사(HD2′) — 관리자의 뿌리 턴이 끝날 때 미처분 단계가 있으면 예약이 있어도 다시 부른다.
    Turn,
    /// `turn` + 훑기 깨움(HD3′) — 턴 밖에서 새로 미처분이 된 단계(시스템이 고쳐 시작 가능해짐·보류 시각 지남)가 생기면 관리자를 한 번 부른다.
    On,
}

/// 스위치 값 → 단계. 빈 값·모르는 값은 꺼짐.
pub fn mode(raw: Option<&str>) -> Mode {
    match raw.map(str::trim) {
        Some("shadow") => Mode::Shadow,
        Some("turn") => Mode::Turn,
        Some("on") => Mode::On,
        _ => Mode::Off,
    }
}

/// 스위치 값 → 그림자를 켜나. `shadow`·`turn`·`on` 이 켠다(턴 끝 검사를 켜도 그림자 기록은 그대로 남긴다).
pub fn shadow_enabled(raw: Option<&str>) -> bool {
    mode(raw) != Mode::Off
}

/// 턴 끝 검사(HD2′)가 켜졌나 — 기동 때 한 번 정한다([`enable_turn`]).
static TURN: OnceLock<()> = OnceLock::new();

/// 턴 끝 검사를 켠다(프로세스에 한 번). 스위치가 `turn`·`on` 이고 [`PLAN_DISPOSE_PRIVILEGES`] 가 있을 때 `main.rs` 가 부른다.
pub fn enable_turn() {
    let _ = TURN.set(());
}

/// 턴 끝 검사가 켜졌나.
pub fn turn_enabled() -> bool {
    TURN.get().is_some()
}

/// 턴 끝 다시 부름 줄에 싣는 미처분 단계 수.
pub const RECALL_STEPS: usize = 10;

/// 한 스레드 계획판(관리자 = `manager`)의 미처분 단계 — 관리자를 다시 불러야 할 때만 채운다(문서 순서, [`RECALL_STEPS`] 개까지).
/// 계획이 없거나 관리자가 다르거나 멈춤 카드가 열려 있으면 빈 목록이다. 읽기만 한다.
pub async fn undisposed_for(
    pool: &PgPool,
    root: &str,
    manager: &str,
) -> Result<Vec<(String, judge::Shape)>, sqlx::Error> {
    if !is_uuid_shaped(root) || !is_uuid_shaped(manager) {
        return Ok(vec![]);
    }
    let row: Option<(String, String)> = sqlx::query_as(PLAN_ONE_SQL)
        .bind(root)
        .fetch_optional(pool)
        .await?;
    let Some((channel, doc)) = row else {
        return Ok(vec![]);
    };
    let Ok(doc) = serde_json::from_str::<Value>(&doc) else {
        return Ok(vec![]);
    };
    let managed = doc["managerId"]
        .as_str()
        .is_some_and(|m| m.eq_ignore_ascii_case(manager));
    if !managed {
        return Ok(vec![]);
    }
    let plans = vec![(root.to_string(), channel, doc)];
    let mut g = gather(pool, &plans, false).await?;
    let facts = g.facts(root);
    let doc = &plans[0].2;
    let summary = judge::summarize(&judge::dispose(doc, &facts), RECALL_STEPS);
    let recall = judge::recall(
        doc,
        &facts,
        summary.undisposed_total,
        g.stall_cards.contains(root),
    );
    Ok(if recall == Recall::Would {
        summary.undisposed
    } else {
        vec![]
    })
}

/// 계획 한 장 — (채널, 문서). 표시 금지된 계획은 읽지 않는다.
pub const PLAN_ONE_SQL: &str = "select channel_id::text, doc::text from thread_plan \
      where root_id = $1::uuid and flag_reason is null";

/// 단계가 적힌 열린 위임 — (스레드, 단계 id). 누구에게 갔든 읽는다.
pub const STEP_DELEGATIONS_SQL: &str = "select distinct d.thread_root_id::text, d.plan_step_id \
      from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
      where i.outcome is null and d.plan_step_id is not null and d.thread_root_id = any($1::uuid[])";

/// 그 스레드에 열린 감시가 걸린 PR — (스레드, 저장소 소문자, 번호).
pub const WATCHED_SQL: &str = "select distinct s.thread_root_id::text, lower(w.repo), w.number::int8 \
      from pr_watch_subscriber s join pr_watch w on w.id = s.watch_id \
      where w.state = 'open' and s.thread_root_id = any($1::uuid[])";

/// 열린 멈춤 카드(`meta.loopStall`)가 있는 스레드.
pub const STALL_CARDS_SQL: &str = "select distinct thread_root_id::text from message \
      where thread_root_id = any($1::uuid[]) and deleted_at is null and meta ? 'loopStall' and meta ? 'ask' \
        and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null";

/// 계정 `$2` 들이 맡은 뿌리 작업 — (스레드, 계정, 열린 것이 있나). 뿌리 작업이 하나도 없는 (스레드, 계정)은 줄이 없다.
pub const CLOSED_ROOTS_SQL: &str = "select thread_root_id::text, assignee_account_id::text, bool_or(closed_at is null) \
      from work where parent_id is null and thread_root_id = any($1::uuid[]) and assignee_account_id = any($2::uuid[]) \
      group by 1, 2";

/// DB 의 지금(epoch 초).
pub const NOW_SQL: &str = "select extract(epoch from now())::int8";

/// 이 훑기가 계획 진행 루프 권한(`plan_progress::PLAN_PROGRESS_PRIVILEGES`) 위에 더 쓰는 권한 — 읽기뿐이다. 없으면 훑지 않는다.
pub const PLAN_DISPOSE_PRIVILEGES: &[(&str, &str)] = &[
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
];

/// 뿌리 작업이 닫혔는지 읽는 권한 — 없으면 그 칸만 null 로 남긴다.
pub const PLAN_DISPOSE_ROOT_PRIVILEGES: &[(&str, &str)] = &[
    ("work.thread_root_id", "SELECT"),
    ("work.parent_id", "SELECT"),
    ("work.assignee_account_id", "SELECT"),
    ("work.closed_at", "SELECT"),
];

/// 스냅숏 칸을 읽고 쓰는 권한 — 없으면 스냅숏만 빠진다(화면 표시가 없다).
pub const PLAN_DISPOSE_SNAPSHOT_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan.dispose", "SELECT"),
    ("thread_plan.dispose", "UPDATE"),
];

/// 계획들의 스냅숏 칸 — (스레드, 칸).
pub const SNAPS_SQL: &str =
    "select root_id::text, dispose::text from thread_plan where root_id = any($1::uuid[])";

/// 스냅숏 칸만 고친다 — `rev`·`updated_at`·`doc` 은 건드리지 않는다.
pub const SNAP_WRITE_SQL: &str =
    "update thread_plan set dispose = $2::jsonb where root_id = $1::uuid";

/// 관리자를 부른 때를 스냅숏에 적는다(HD2′·HD3′) — 스냅숏에 있는 단계만, 한 문장으로(읽고 고쳐 쓰는 사이 훑기가 끼어들지 않게).
/// `$2` 단계 id 들. 적힌 스냅숏이 없으면 아무 행도 바뀌지 않는다.
pub const SNAP_WOKEN_SQL: &str = "update thread_plan p set dispose = jsonb_set(p.dispose, '{steps}',       (select coalesce(jsonb_object_agg(e.key, case when e.key = any($2::text[])                 then e.value || jsonb_build_object('wokenAt', extract(epoch from now())::int8) else e.value end), '{}'::jsonb)          from jsonb_each(p.dispose->'steps') e))       where p.root_id = $1::uuid and jsonb_typeof(p.dispose->'steps') = 'object'         and p.dispose->'steps' ?| $2::text[]";

/// 스냅숏이 켜졌나 — 기동 때 한 번 정한다([`enable_snapshot`]). 턴 끝 검사가 부른 때를 적을지에 쓴다.
static SNAP: OnceLock<()> = OnceLock::new();

/// 스냅숏을 켠다(프로세스에 한 번). 스위치가 `turn`·`on` 이고 [`PLAN_DISPOSE_SNAPSHOT_PRIVILEGES`] 가 있을 때 `main.rs` 가 부른다.
pub fn enable_snapshot() {
    let _ = SNAP.set(());
}

/// 스냅숏이 켜졌나.
pub fn snapshot_enabled() -> bool {
    SNAP.get().is_some()
}

/// 관리자를 부른 때를 적는다 — 스냅숏이 꺼져 있거나 단계가 없으면 아무것도 하지 않는다. 실패는 로그 한 줄로 삼킨다(표시가 빠질 뿐이다).
pub async fn note_woken(pool: &PgPool, root: &str, steps: &[(String, judge::Shape)]) {
    if !snapshot_enabled() || steps.is_empty() || !is_uuid_shaped(root) {
        return;
    }
    let ids: Vec<String> = steps.iter().map(|(id, _)| id.clone()).collect();
    if let Err(e) = sqlx::query(SNAP_WOKEN_SQL)
        .bind(root)
        .bind(&ids)
        .execute(pool)
        .await
    {
        eprintln!("loop plan.progress: dispose woken note failed: {e}");
    }
}

/// 지난 기록의 한 줄 — 요약에서 시간을 뺀 것.
type Seen = (judge::Summary, &'static str, Option<bool>);

/// 훑기 설정과 지난 기록 — 계획 뿌리 id → 지난 요약.
#[derive(Default)]
pub struct DisposeState {
    /// 뿌리 작업을 읽을 권한이 있나([`PLAN_DISPOSE_ROOT_PRIVILEGES`]).
    pub roots: bool,
    seen: HashMap<String, Seen>,
    /// 훑기 깨움(HD3′, 스위치 `on`)을 하나.
    pub wake: bool,
    /// 첫 훑기를 마쳤나 — 첫 훑기는 기준만 적고 깨우지 않는다(켜는 날 모든 계획이 한꺼번에 깨지 않게).
    primed: bool,
    /// 계획 뿌리 id → 지난 훑기의 미처분 단계 id.
    known: HashMap<String, HashSet<String>>,
    /// 이번 훑기에서 깨울 것 — [`take_wakes`] 가 꺼내 간다.
    wakes: Vec<Wake>,
    /// 스냅숏을 적나([`PLAN_DISPOSE_SNAPSHOT_PRIVILEGES`], 스위치 `turn` 부터).
    pub snap: bool,
}

impl DisposeState {
    pub fn new(roots: bool) -> Self {
        Self {
            roots,
            ..Self::default()
        }
    }

    /// 스냅숏 쓰기를 켠다.
    pub fn with_snapshot(mut self, on: bool) -> Self {
        self.snap = on;
        self
    }

    /// [`new`](Self::new) 에 훑기 깨움을 켠 것.
    pub fn waking(roots: bool) -> Self {
        Self {
            roots,
            wake: true,
            ..Self::default()
        }
    }
}

/// 훑기 깨움 한 건 — 관리자를 그 스레드 뿌리 작업의 목적 루프 길로 한 번 부른다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wake {
    pub root: String,
    pub manager: String,
    /// 관리자를 적은 계정(`managerBy`) — 그 계정이 관리자를 부를 수 있을 때만 깨운다([`may_wake`]).
    pub manager_by: String,
    /// 미처분 단계 — 새로 생긴 것이 앞이다, [`RECALL_STEPS`] 개까지.
    pub steps: Vec<(String, judge::Shape)>,
}

/// 이번 훑기에서 깨울 것을 꺼낸다.
pub fn take_wakes(state: &mut DisposeState) -> Vec<Wake> {
    std::mem::take(&mut state.wakes)
}

/// 깨울 것인가(순수, HD3′) — 지난 훑기에 없던 미처분 단계가 생겼고, 관리자를 불렀을 것이고(`Would`), 관리자의 턴이 안 돌고,
/// 자동 진행이 꺼져 있을 때. 첫 훑기(`primed` 아님)는 깨우지 않는다. 새로 생긴 단계 id 를 돌려준다.
pub fn fresh_undisposed(
    known: Option<&HashSet<String>>,
    undisposed: &[(String, judge::Shape)],
    recall: Recall,
    manager_turn: bool,
    auto: bool,
    primed: bool,
) -> Vec<String> {
    if !primed || recall != Recall::Would || manager_turn || auto {
        return vec![];
    }
    undisposed
        .iter()
        .filter(|(id, _)| known.is_none_or(|k| !k.contains(id)))
        .map(|(id, _)| id.clone())
        .collect()
}

/// 훑기 깨움의 호출 판정([`may_wake`])이 읽는 권한 — `invoke_gate::may_invoke`(멘션 판정)가 읽는 표다. 없으면 깨움을 켜지 않는다.
pub const WAKE_GATE_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("agent_owner_delegate", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
];

/// 서버가 관리자를 스스로 깨워도 되나 — 관리자를 적은 계정(`managerBy`)이 그 채널에서 관리자를 부를 수 있을 때만
/// (`thread_plan_start` 의 「시작」 판정과 같은 꼴, 글 멘션과 같은 `may_invoke`). 관리자가 스스로 적었으면 통과다.
/// `managerBy` 가 없거나 관리자가 에이전트가 아니면 깨우지 않는다. 판정 오류는 호출부가 깨우지 않는 쪽으로 읽는다.
pub async fn may_wake(
    pool: &PgPool,
    channel: &str,
    manager_by: Option<&str>,
    manager: &str,
) -> sqlx::Result<bool> {
    use crate::core::invoke_gate::{Ctx, Via, invoke_facts, may_invoke};
    let Some(by) = manager_by.filter(|b| is_uuid_shaped(b)) else {
        return Ok(false);
    };
    if by.eq_ignore_ascii_case(manager) {
        return Ok(true);
    }
    let mut conn = pool.acquire().await?;
    let facts = invoke_facts(&mut conn, &[manager.to_string()]).await?;
    let Some(f) = facts.get(manager) else {
        return Ok(false);
    };
    let ctx = Ctx {
        caller_id: by,
        channel_id: channel,
        via: Via::Mention,
        reply_grant_thread_id: None,
    };
    may_invoke(&mut conn, f, &ctx).await
}

/// 자동 진행이 켜진 계획.
pub const AUTO_SQL: &str = "select root_id::text from thread_plan where root_id = any($1::uuid[]) and auto_until is not null";

/// 문서의 끝나지 않은 단계 담당(그룹 것 포함)과 관리자 id — 소문자, 겹칠 수 있다.
pub fn account_ids(doc: &Value) -> Vec<String> {
    let arr = |k: &str| doc[k].as_array().into_iter().flatten();
    arr("steps")
        .filter(|s| s["state"].as_str() != Some("done"))
        .chain(arr("groups"))
        .filter_map(|n| n["assigneeId"].as_str())
        .chain(doc["managerId"].as_str())
        .map(str::to_lowercase)
        .collect()
}

/// 한 계획의 요약 → 남길 줄. 지난 기록과 같으면 없다. 한 번도 미처분이 없던 계획은 줄을 내지 않는다.
pub fn event_for(
    state: &mut DisposeState,
    root: &str,
    channel: &str,
    summary: judge::Summary,
    recall: Recall,
    root_closed: Option<bool>,
    sweep_ms: i64,
) -> Option<Event> {
    let now: Seen = (summary, recall.as_str(), root_closed);
    let clear = now.0.undisposed_total == 0;
    match state.seen.get(root) {
        Some(prev) if *prev == now => return None,
        None if clear => return None,
        _ => {}
    }
    let (s, recall, root_closed) = &now;
    let steps: Vec<Value> = s
        .undisposed
        .iter()
        .map(|(id, shape)| json!({ "id": id, "shape": shape.as_str() }))
        .collect();
    let shapes: serde_json::Map<String, Value> = s
        .shapes()
        .into_iter()
        .map(|(k, n)| (k.to_string(), json!(n)))
        .collect();
    let event = Event {
        kind: KIND_PLAN_DISPOSE,
        channel_id: Some(channel.to_string()),
        thread_root_id: Some(root.to_string()),
        value: Some(s.undisposed_total as i64),
        detail: Some(json!({
            "moving": s.moving, "waiting": s.waiting, "held": s.held, "heldUntimed": s.held_untimed,
            "shapes": shapes, "steps": steps, "truncated": s.undisposed_total > s.undisposed.len(),
            "recall": recall, "rootClosed": root_closed, "sweepMs": sweep_ms,
        })),
        ..Event::default()
    };
    if clear {
        state.seen.remove(root);
    } else {
        state.seen.insert(root.to_string(), now);
    }
    Some(event)
}

fn uuids(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let set: HashSet<String> = ids.into_iter().filter(|s| is_uuid_shaped(s)).collect();
    set.into_iter().collect()
}

/// 계획들의 살아 있는 사실 — 계획 수와 무관하게 조회는 고정 개수다.
struct Gathered {
    now: i64,
    cards: HashMap<String, Card>,
    agents: HashSet<String>,
    step_open: HashMap<String, HashSet<String>>,
    turns: HashMap<String, HashSet<String>>,
    watched: HashMap<String, HashSet<(String, i64)>>,
    stall_cards: HashSet<String>,
    /// (스레드, 계정) → 열린 뿌리 작업이 있나. `roots_priv` 가 없으면 비어 있다.
    open_roots: HashMap<(String, String), bool>,
}

impl Gathered {
    /// 한 계획의 사실 — 스레드 몫은 꺼내 간다.
    fn facts(&mut self, root: &str) -> Facts {
        Facts {
            cards: self.cards.clone(),
            agents: self.agents.clone(),
            step_open: self.step_open.remove(root).unwrap_or_default(),
            turns: self.turns.remove(root).unwrap_or_default(),
            watched: self.watched.remove(root).unwrap_or_default(),
            now: self.now,
        }
    }
}

async fn gather(
    pool: &PgPool,
    plans: &[(String, String, Value)],
    roots_priv: bool,
) -> Result<Gathered, sqlx::Error> {
    let roots: Vec<String> = plans.iter().map(|(r, _, _)| r.clone()).collect();
    let now: i64 = sqlx::query_scalar(NOW_SQL).fetch_one(pool).await?;
    let card_ids = uuids(plans.iter().flat_map(|(_, _, d)| progress::card_ids(d)));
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
            cards.insert(id, progress::card_state(&ask));
        }
    }
    let accounts = uuids(plans.iter().flat_map(|(_, _, d)| account_ids(d)));
    let agents: HashSet<String> = if accounts.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar(AGENTS_SQL)
            .bind(&accounts)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    };
    let agent_ids: Vec<String> = agents.iter().cloned().collect();
    let mut step_open: HashMap<String, HashSet<String>> = HashMap::new();
    let found: Vec<(String, String)> = sqlx::query_as(STEP_DELEGATIONS_SQL)
        .bind(&roots)
        .fetch_all(pool)
        .await?;
    for (root, step) in found {
        step_open.entry(root).or_default().insert(step);
    }
    let mut turns: HashMap<String, HashSet<String>> = HashMap::new();
    if !agent_ids.is_empty() {
        let found: Vec<(String, String)> = sqlx::query_as(LEASES_SQL)
            .bind(&roots)
            .bind(&agent_ids)
            .fetch_all(pool)
            .await?;
        for (root, account) in found {
            turns.entry(root).or_default().insert(account);
        }
    }
    let mut watched: HashMap<String, HashSet<(String, i64)>> = HashMap::new();
    let found: Vec<(String, String, i64)> = sqlx::query_as(WATCHED_SQL)
        .bind(&roots)
        .fetch_all(pool)
        .await?;
    for (root, repo, number) in found {
        watched.entry(root).or_default().insert((repo, number));
    }
    let stall_cards: HashSet<String> = sqlx::query_scalar(STALL_CARDS_SQL)
        .bind(&roots)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
    // (스레드, 계정) → 열린 뿌리 작업이 있나.
    let mut open_roots: HashMap<(String, String), bool> = HashMap::new();
    if roots_priv && !agent_ids.is_empty() {
        let found: Vec<(String, String, bool)> = sqlx::query_as(CLOSED_ROOTS_SQL)
            .bind(&roots)
            .bind(&agent_ids)
            .fetch_all(pool)
            .await?;
        for (root, account, open) in found {
            open_roots.insert((root, account), open);
        }
    }
    Ok(Gathered {
        now,
        cards,
        agents,
        step_open,
        turns,
        watched,
        stall_cards,
        open_roots,
    })
}

/// 훑기 한 번 — 남길 줄들. 스냅숏이 켜져 있으면([`DisposeState::snap`]) 바뀐 계획의 `dispose` 칸을 고친다. 그 밖에는 읽기만 한다.
pub async fn sweep(pool: &PgPool, state: &mut DisposeState) -> Result<Vec<Event>, sqlx::Error> {
    let started = std::time::Instant::now();
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as(PLANS_SQL).fetch_all(pool).await?;
    let plans: Vec<(String, String, Value)> = rows
        .into_iter()
        .filter(|(root, _, _, _)| is_uuid_shaped(root))
        .filter_map(|(root, channel, doc, _)| {
            Some((root, channel, serde_json::from_str(&doc).ok()?))
        })
        .collect();
    state
        .seen
        .retain(|root, _| plans.iter().any(|(r, _, _)| r == root));
    if plans.is_empty() {
        return Ok(vec![]);
    }
    let mut g = gather(pool, &plans, state.roots).await?;
    state
        .known
        .retain(|root, _| plans.iter().any(|(r, _, _)| r == root));
    let auto: HashSet<String> = if state.wake {
        sqlx::query_scalar(AUTO_SQL)
            .bind(plans.iter().map(|(r, _, _)| r.clone()).collect::<Vec<_>>())
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };
    let mut snaps: HashMap<String, Snapshot> = if state.snap {
        let rows: Vec<(String, String)> = sqlx::query_as(SNAPS_SQL)
            .bind(plans.iter().map(|(r, _, _)| r.clone()).collect::<Vec<_>>())
            .fetch_all(pool)
            .await?;
        rows.into_iter()
            .map(|(root, raw)| {
                let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                (root, Snapshot::parse(&v))
            })
            .collect()
    } else {
        HashMap::new()
    };
    let sweep_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let mut out = vec![];
    for (root, channel, doc) in &plans {
        let facts = g.facts(root);
        // 스냅숏 — 그 사이 지워진 계획(행이 없다)은 건너뛴다.
        if let Some(prev) = snaps.remove(root) {
            let (next, dirty) = snapshot::tick(&prev, g.now, &judge::details(doc, &facts));
            if dirty {
                sqlx::query(SNAP_WRITE_SQL)
                    .bind(root)
                    .bind(next.to_json().to_string())
                    .execute(pool)
                    .await?;
            }
        }
        let summary = judge::summarize(&judge::dispose(doc, &facts), MAX_STEPS);
        let recall = judge::recall(
            doc,
            &facts,
            summary.undisposed_total,
            g.stall_cards.contains(root),
        );
        if state.wake
            && let Some(manager) = doc["managerId"].as_str().map(str::to_lowercase)
        {
            let ids: HashSet<String> = summary.undisposed.iter().map(|(i, _)| i.clone()).collect();
            let fresh = fresh_undisposed(
                state.known.get(root),
                &summary.undisposed,
                recall,
                manager_turn(&facts, &manager),
                auto.contains(root),
                state.primed,
            );
            let manager_by = doc["managerBy"].as_str().map(str::to_lowercase);
            let allowed = if fresh.is_empty() || !is_uuid_shaped(&manager) {
                false
            } else {
                // 판정 오류는 깨우지 않는다(fail-closed) — 그림자 기록은 그대로 남긴다.
                may_wake(pool, channel, manager_by.as_deref(), &manager)
                    .await
                    .unwrap_or_else(|e| {
                        eprintln!("loop plan.progress: dispose wake gate failed: {e}");
                        false
                    })
            };
            if allowed && let Some(manager_by) = manager_by {
                let mut steps: Vec<(String, judge::Shape)> = summary
                    .undisposed
                    .iter()
                    .filter(|(i, _)| fresh.contains(i))
                    .chain(
                        summary
                            .undisposed
                            .iter()
                            .filter(|(i, _)| !fresh.contains(i)),
                    )
                    .cloned()
                    .collect();
                steps.truncate(RECALL_STEPS);
                state.wakes.push(Wake {
                    root: root.clone(),
                    manager,
                    manager_by,
                    steps,
                });
            }
            state.known.insert(root.clone(), ids);
        }
        // 관리자의 뿌리 작업이 다 닫혔나 — 뿌리 작업이 없거나 못 읽으면 모름.
        let root_closed = doc["managerId"]
            .as_str()
            .map(str::to_lowercase)
            .filter(|_| state.roots)
            .and_then(|m| g.open_roots.get(&(root.clone(), m)).map(|open| !open));
        out.extend(event_for(
            state,
            root,
            channel,
            summary,
            recall,
            root_closed,
            sweep_ms,
        ));
    }
    state.primed = true;
    Ok(out)
}

/// 관리자의 턴이 그 스레드에서 돌고 있나 — 돌면 그 턴 끝 검사(HD2′)가 맡는다.
fn manager_turn(f: &Facts, manager: &str) -> bool {
    f.turns.contains(manager)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plan_dispose::{Shape, Summary};

    const ROOT: &str = "00000000-0000-4000-8000-000000000001";
    const CHANNEL: &str = "00000000-0000-4000-8000-000000000002";

    #[test]
    fn switch_steps_off_shadow_turn_on() {
        assert_eq!(mode(Some("shadow")), Mode::Shadow);
        assert_eq!(mode(Some(" turn ")), Mode::Turn);
        assert_eq!(mode(Some("on")), Mode::On);
        for raw in [None, Some(""), Some("off"), Some("ON"), Some("yes")] {
            assert_eq!(mode(raw), Mode::Off, "{raw:?}");
            assert!(!shadow_enabled(raw), "{raw:?}");
        }
        // 턴 끝 검사를 켜도 그림자 기록은 남는다.
        for raw in ["shadow", "turn", "on"] {
            assert!(shadow_enabled(Some(raw)), "{raw}");
        }
        assert!(Mode::Turn > Mode::Shadow && Mode::On > Mode::Turn);
    }

    #[test]
    fn sweep_wakes_only_on_fresh_undisposed_after_the_first_sweep() {
        use crate::core::plan_dispose::Shape;
        let u = vec![
            ("s1".to_string(), Shape::Startable),
            ("s2".to_string(), Shape::Idle),
        ];
        let known: HashSet<String> = ["s1".to_string()].into_iter().collect();
        let fresh = |k, r, turn, auto, primed| fresh_undisposed(k, &u, r, turn, auto, primed);
        // 새로 생긴 s2 만.
        assert_eq!(
            fresh(Some(&known), Recall::Would, false, false, true),
            vec!["s2"]
        );
        // 처음 보는 계획이면 전부.
        assert_eq!(
            fresh(None, Recall::Would, false, false, true),
            vec!["s1", "s2"]
        );
        // 첫 훑기·멈춤 카드·사람 관리자·도는 턴·자동 진행이면 깨우지 않는다.
        assert!(fresh(None, Recall::Would, false, false, false).is_empty());
        assert!(fresh(None, Recall::StallCard, false, false, true).is_empty());
        assert!(fresh(None, Recall::NoAgentManager, false, false, true).is_empty());
        assert!(fresh(None, Recall::Would, true, false, true).is_empty());
        assert!(fresh(None, Recall::Would, false, true, true).is_empty());
        // 이미 알던 것뿐이면 다시 깨우지 않는다.
        let all: HashSet<String> = ["s1".to_string(), "s2".to_string()].into_iter().collect();
        assert!(fresh(Some(&all), Recall::Would, false, false, true).is_empty());
    }

    #[test]
    fn account_ids_cover_steps_groups_and_manager() {
        let doc = json!({ "managerId": "M", "groups": [{ "id": "g1", "assigneeId": "G" }], "steps": [
            { "id": "s1", "state": "pending", "assigneeId": "A" },
            { "id": "s2", "state": "done", "assigneeId": "B" },
            { "id": "s3", "state": "active" },
        ] });
        assert_eq!(account_ids(&doc), vec!["a", "g", "m"]);
        assert!(account_ids(&json!({})).is_empty());
    }

    #[test]
    fn records_only_when_the_summary_changes() {
        let mut st = DisposeState::new(true);
        let two = Summary {
            moving: 1,
            undisposed: vec![("s1".into(), Shape::Startable), ("s2".into(), Shape::Idle)],
            undisposed_total: 2,
            ..Summary::default()
        };
        // 미처분이 한 번도 없던 계획은 줄이 없다.
        let none = event_for(
            &mut st,
            ROOT,
            CHANNEL,
            Summary::default(),
            Recall::Nothing,
            None,
            3,
        );
        assert!(none.is_none());
        let e = event_for(
            &mut st,
            ROOT,
            CHANNEL,
            two.clone(),
            Recall::Would,
            Some(false),
            3,
        )
        .unwrap();
        assert_eq!(e.kind, KIND_PLAN_DISPOSE);
        assert_eq!(e.value, Some(2));
        let d = e.detail.unwrap();
        assert_eq!(d["recall"], "would");
        assert_eq!(d["rootClosed"], false);
        assert_eq!(d["shapes"], json!({ "startable": 1, "idle": 1 }));
        assert_eq!(d["steps"][1], json!({ "id": "s2", "shape": "idle" }));
        assert_eq!(d["truncated"], false);
        // 같은 요약은 시간이 달라도 다시 남기지 않는다.
        assert!(
            event_for(
                &mut st,
                ROOT,
                CHANNEL,
                two.clone(),
                Recall::Would,
                Some(false),
                9
            )
            .is_none()
        );
        // 불렀을지·뿌리 닫힘이 바뀌면 남긴다.
        let e = event_for(
            &mut st,
            ROOT,
            CHANNEL,
            two.clone(),
            Recall::StallCard,
            Some(true),
            3,
        )
        .unwrap();
        assert_eq!(e.detail.unwrap()["recall"], "stall_card");
        // 0 이 되면 0 한 줄을 남기고 기록에서 뺀다 — 그 뒤 0 은 조용하다.
        let e = event_for(
            &mut st,
            ROOT,
            CHANNEL,
            Summary::default(),
            Recall::Nothing,
            Some(true),
            3,
        )
        .unwrap();
        assert_eq!(e.value, Some(0));
        assert!(
            event_for(
                &mut st,
                ROOT,
                CHANNEL,
                Summary::default(),
                Recall::Nothing,
                Some(true),
                3
            )
            .is_none()
        );
    }

    #[test]
    fn privileges_cover_sql() {
        let has = |t: &str| {
            PLAN_DISPOSE_PRIVILEGES
                .iter()
                .any(|(n, p)| (*n == t || n.starts_with(&format!("{t}."))) && *p == "SELECT")
        };
        for t in [
            "team_delegation",
            "team_delegation_item",
            "secret_turn_lease",
            "pr_watch",
            "pr_watch_subscriber",
        ] {
            assert!(has(t), "{t}");
        }
        for sql in [
            STEP_DELEGATIONS_SQL,
            WATCHED_SQL,
            STALL_CARDS_SQL,
            CLOSED_ROOTS_SQL,
        ] {
            assert!(
                !sql.to_lowercase().contains("insert ") && !sql.to_lowercase().contains("update ")
            );
        }
        assert!(
            PLAN_DISPOSE_ROOT_PRIVILEGES
                .iter()
                .all(|(n, p)| n.starts_with("work.") && *p == "SELECT")
        );
    }

    #[test]
    fn snapshot_writes_touch_only_the_dispose_column() {
        assert_eq!(
            SNAP_WRITE_SQL,
            "update thread_plan set dispose = $2::jsonb where root_id = $1::uuid"
        );
        assert!(SNAPS_SQL.starts_with("select ") && SNAPS_SQL.contains("any($1::uuid[])"));
        for sql in [SNAP_WRITE_SQL, SNAP_WOKEN_SQL] {
            assert!(sql.starts_with("update thread_plan"));
            assert!(sql.contains("root_id = $1::uuid"));
            // 판(`rev`)·고친 때·문서는 건드리지 않는다.
            for w in ["rev", "updated_at", "doc"] {
                assert!(!sql.contains(w), "{w}");
            }
        }
        // 부른 때는 스냅숏에 이미 있는 단계에만 적는다.
        assert!(SNAP_WOKEN_SQL.contains("p.dispose->'steps' ?| $2::text[]"));
        assert_eq!(
            PLAN_DISPOSE_SNAPSHOT_PRIVILEGES,
            [
                ("thread_plan.dispose", "SELECT"),
                ("thread_plan.dispose", "UPDATE")
            ]
        );
        // 그림자 상태는 스냅숏을 쓰지 않는다.
        assert!(!DisposeState::new(true).snap && !DisposeState::waking(true).snap);
        assert!(DisposeState::new(true).with_snapshot(true).snap);
    }
}
