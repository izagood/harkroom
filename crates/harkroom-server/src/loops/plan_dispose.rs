//! 단계 처분 판정(HD0′)의 그림자 훑기 — 최근 계획판마다 끝나지 않은 단계의 처분을 계산하고(`core::plan_dispose`),
//! **수와 꼴만** `measure_event` 에 남긴다. 계획 행·글·깨움은 쓰지 않는다. 계획 진행 루프(`loops::plan_progress`)의 같은 tick 에서 돈다.
//!
//! - 스위치: [`SWITCH_ENV`] 가 `shadow` 일 때만([`shadow_enabled`]). 기본은 꺼짐이고, 꺼져 있으면 아무것도 읽지 않는다.
//! - 읽기: 계획([`plan_progress::PLANS_SQL`]) → 단계에 단 카드 → 담당·관리자 중 에이전트 → 단계가 적힌 열린 위임
//!   ([`STEP_DELEGATIONS_SQL`]) → 살아 있는 턴 임대 → 그 스레드에 열린 PR 감시([`WATCHED_SQL`]) → 열린 멈춤 카드
//!   ([`STALL_CARDS_SQL`]) → 관리자의 뿌리 작업이 닫혔나([`CLOSED_ROOTS_SQL`], 그 권한이 있을 때만). 계획 수와 무관하게 조회는 고정 개수다.
//! - 기록: 한 계획의 요약이 **지난 기록과 달라졌을 때만** 한 줄(`kind` = [`KIND_PLAN_DISPOSE`], `value` = 미처분 수).
//!   `detail` 에 처분별 수·미처분 단계 id 와 꼴([`MAX_STEPS`] 개까지)·「관리자를 불렀을지」(`recall`)·뿌리 작업이 닫혔는지
//!   (`rootClosed`, 못 읽으면 null)·이 훑기에 든 시간(`sweepMs`)을 싣는다. 미처분이 0 이 된 계획은 0 한 줄을 남기고 기록에서 뺀다.
//! - 「불렀을지」는 훑기 시점의 근삿값이다 — 실제 다시 부름(턴 끝 검사)은 이 PR 에 없다.
use crate::core::measure::Event;
use crate::core::plan_dispose::{self as judge, Facts, Recall};
use crate::core::plan_progress::{self as progress, Card};
use crate::core::wake_deliver::is_uuid_shaped;
use crate::loops::plan_progress::{AGENTS_SQL, CARDS_SQL, LEASES_SQL, PLANS_SQL};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

/// 스위치 환경 변수 — `shadow` 만 켠다.
pub const SWITCH_ENV: &str = "HARKROOM_PLAN_DISPOSE";
pub const KIND_PLAN_DISPOSE: &str = "plan.dispose";
/// 한 줄에 싣는 미처분 단계 수.
pub const MAX_STEPS: usize = 20;

/// 스위치 값 → 그림자를 켜나. `shadow` 만 켠다(빈 값·모르는 값·`on` 은 꺼짐 — 켜는 갈래는 아직 없다).
pub fn shadow_enabled(raw: Option<&str>) -> bool {
    raw.map(str::trim) == Some("shadow")
}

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

/// 지난 기록의 한 줄 — 요약에서 시간을 뺀 것.
type Seen = (judge::Summary, &'static str, Option<bool>);

/// 훑기 설정과 지난 기록 — 계획 뿌리 id → 지난 요약.
#[derive(Default)]
pub struct DisposeState {
    /// 뿌리 작업을 읽을 권한이 있나([`PLAN_DISPOSE_ROOT_PRIVILEGES`]).
    pub roots: bool,
    seen: HashMap<String, Seen>,
}

impl DisposeState {
    pub fn new(roots: bool) -> Self {
        Self {
            roots,
            seen: HashMap::new(),
        }
    }
}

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

/// 훑기 한 번 — 남길 줄들. 읽기만 한다.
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
    if state.roots && !agent_ids.is_empty() {
        let found: Vec<(String, String, bool)> = sqlx::query_as(CLOSED_ROOTS_SQL)
            .bind(&roots)
            .bind(&agent_ids)
            .fetch_all(pool)
            .await?;
        for (root, account, open) in found {
            open_roots.insert((root, account), open);
        }
    }
    let sweep_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let mut out = vec![];
    for (root, channel, doc) in &plans {
        let facts = Facts {
            cards: cards.clone(),
            agents: agents.clone(),
            step_open: step_open.remove(root).unwrap_or_default(),
            turns: turns.remove(root).unwrap_or_default(),
            watched: watched.remove(root).unwrap_or_default(),
            now,
        };
        let summary = judge::summarize(&judge::dispose(doc, &facts), MAX_STEPS);
        let recall = judge::recall(
            doc,
            &facts,
            summary.undisposed_total,
            stall_cards.contains(root),
        );
        // 관리자의 뿌리 작업이 다 닫혔나 — 뿌리 작업이 없거나 못 읽으면 모름.
        let root_closed = doc["managerId"]
            .as_str()
            .map(str::to_lowercase)
            .filter(|_| state.roots)
            .and_then(|m| open_roots.get(&(root.clone(), m)).map(|open| !open));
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
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plan_dispose::{Shape, Summary};

    const ROOT: &str = "00000000-0000-4000-8000-000000000001";
    const CHANNEL: &str = "00000000-0000-4000-8000-000000000002";

    #[test]
    fn switch_only_takes_shadow() {
        assert!(shadow_enabled(Some("shadow")));
        assert!(shadow_enabled(Some(" shadow ")));
        for raw in [None, Some(""), Some("on"), Some("off"), Some("turn")] {
            assert!(!shadow_enabled(raw), "{raw:?}");
        }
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
}
