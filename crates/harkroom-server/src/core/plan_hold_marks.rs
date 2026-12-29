//! V7 — 계획판 단계의 「멈춤?」·「한도 대기」 표시. 계획판 읽기 답(`core::thread_plan_read`)이 단계마다 덧붙이는 `holds` 칸의
//! 읽기 문장과 순수 조립이다. 저장하지 않는다 — 읽을 때마다 살아 있는 사실에서 만든다.
//!
//! - 스위치 `HARKROOM_PLAN_HOLD_MARKS=on`(기본 꺼짐, 등록부 [`super::switches::PLAN_HOLD_MARKS`]). 꺼져 있으면 읽지도 싣지도 않아
//!   답이 전과 같다. 읽기가 실패해도(그 표 권한이 없는 풀 등) 계획 답은 그대로 나간다 — 표시만 빠진다.
//!   주체는 보는 사람이 아니라 **그 표시가 걸린 에이전트**(멈춘 작업의 담당·대기 예약의 계정)다([`on_for`]) — 이 답을 읽는 것은
//!   사람의 화면이라, 읽는 이로 가르면 시험 계정(에이전트)의 시험이 영영 서지 않는다(`work::cost_for` 와 같다).
//! - 측정([`KIND_PLAN_HOLD_READ`]): 시험 값이 닿은 표시를 실은 답마다 (스레드, 계정, 갈래)에 1분에 한 번. 전체에 켜진 뒤에는 남기지 않는다.
//! - 「멈춤?」([`STALLS_SQL`]): 그 스레드에서 **단계가 적힌 위임**으로 선 열린 작업 가운데 목적 루프가 진전 없는 회차를 세고 있는 것
//!   (`work.loop_idle >= 1`). `since` 는 마지막으로 진전이 있던 때(진전 있는 다시 부름, 없으면 작업이 선 때), `cardId` 는 그 작업의
//!   열린 멈춤 카드(`meta.loopStall`)다. 단계가 안 적힌 작업(뿌리 작업 등)은 어느 단계의 것인지 몰라 싣지 않는다.
//! - 「한도 대기」([`QUOTA_SQL`]): 그 스레드에 걸린 한도 대기 예약(`quota_wait` 의 대기 줄, `meta.wake.quotaWait`). 그 계정에게
//!   단계가 적힌 열린 위임이 있으면 그 단계에, 없으면 그 계정이 담당인 `active` 단계에 싣는다([`STEP_DELEGATES_SQL`]).
//! - 끝난 단계·문서에 없는 단계에는 싣지 않는다. 한 단계에 같은 표시가 여럿이면 「멈춤?」은 진전 없는 회차가 많은 것,
//!   「한도 대기」는 가장 늦게 풀리는 것 하나다.
//! - 싣는 것은 시각·수·카드 글 id 뿐이다 — 그 스레드를 볼 수 있는 사람에게만 나가는 답이고(루트·가시성 판정 뒤), 글 본문·핸들은 없다.
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// 진전 없는 작업 — `$1` 스레드 뿌리. 돌려주는 칸: 단계 id, 담당, 진전 없는 회차 수, 마지막 진전 시각(epoch ms), 열린 멈춤 카드 글.
pub const STALLS_SQL: &str = "select d.plan_step_id, w.assignee_account_id::text, w.loop_idle::int8, \
       (extract(epoch from coalesce((select max(r.created_at) from work_event r where r.work_id = w.id \
              and r.kind = 'loop.recalled' and r.payload->>'idle' = '0'), w.created_at)) * 1000)::int8, \
       (select q.id::text from message q where q.thread_root_id = w.thread_root_id and q.author_id = w.assignee_account_id \
              and q.deleted_at is null and q.meta->'loopStall'->>'workId' = w.id::text \
              and q.meta->'ask'->>'answeredWith' is null and q.meta->'ask'->>'closedAt' is null \
              order by q.created_at desc limit 1) \
      from work w join team_delegation d on d.id = w.delegation_id \
     where w.thread_root_id = $1::uuid and w.closed_at is null and d.plan_step_id is not null and w.loop_idle >= 1";

/// 걸린 한도 대기 예약 — `$1` 스레드 뿌리. 돌려주는 칸: 계정, 깨울 시각(epoch ms), 갈래(`quota` | `rate_limit` | 옛 줄의 `key_cap`).
pub const QUOTA_SQL: &str = "select k.account_id::text, (extract(epoch from k.wake_at) * 1000)::int8, \
       m.meta->'wake'->>'quotaWait' \
      from agent_wake k join message m on m.id = k.message_id \
     where k.fired_at is null and k.canceled_at is null \
       and coalesce(m.thread_root_id, m.id) = $1::uuid and m.meta->'wake' ? 'quotaWait'";

/// 단계가 적힌 열린 위임의 담당 — `$1` 스레드 뿌리. 돌려주는 칸: 단계 id, 담당 계정.
pub const STEP_DELEGATES_SQL: &str = "select distinct d.plan_step_id, i.delegate_account_id::text \
      from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
     where i.outcome is null and d.plan_step_id is not null and d.thread_root_id = $1::uuid";

/// [`STALLS_SQL`] 한 줄.
pub type StallRow = (String, String, i64, i64, Option<String>);
/// [`QUOTA_SQL`] 한 줄.
pub type QuotaRow = (String, i64, Option<String>);
/// [`STEP_DELEGATES_SQL`] 한 줄.
pub type DelegateRow = (String, String);

/// 측정 종류 — 시험 값으로 표시를 실은 한 건. `account_id` 는 그 표시가 걸린 에이전트, `detail.outcome` 은 `stall` | `quota_wait`.
pub const KIND_PLAN_HOLD_READ: &str = "plan.hold_read";
/// 측정 줄의 되풀이 간격.
pub const READ_NOTE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// 그 에이전트의 표시를 싣는가와, 그 값이 시험 범위 줄에서 왔는가. `agent` 는 서버가 아는 주체(작업의 담당·예약의 계정·임대의
/// 에이전트)에서만 준다.
pub fn on_for(agent: Option<&str>) -> (bool, bool) {
    let r = super::switches::read_traced(&super::switches::PLAN_HOLD_MARKS, agent);
    (r.value == "on", r.trial)
}

/// 이 계획에 표시를 읽어 볼 까닭이 있는가(순수) — 끝나지 않은 단계의 담당 가운데 스위치가 닿는 계정이 하나라도 있을 때.
/// 없으면 읽기 문장을 하나도 돌리지 않는다(꺼진 길의 답과 비용이 전과 같다).
pub fn worth_reading(doc: &Value, on: impl Fn(Option<&str>) -> (bool, bool)) -> bool {
    open_steps(doc)
        .iter()
        .any(|(_, _, who)| who.is_some() && on(*who).0)
}

/// 스위치가 닿지 않는 계정의 줄을 뺀다(순수).
pub fn keep_on(
    stalls: Vec<StallRow>,
    quota: Vec<QuotaRow>,
    on: impl Fn(Option<&str>) -> (bool, bool),
) -> (Vec<StallRow>, Vec<QuotaRow>) {
    (
        stalls.into_iter().filter(|r| on(Some(&r.1)).0).collect(),
        quota.into_iter().filter(|r| on(Some(&r.0)).0).collect(),
    )
}

/// 시험 값으로 실은 표시의 측정 줄(순수) — (계정, 갈래)마다 한 줄, `value` 는 줄 수. 글 본문·핸들·단계 제목은 싣지 않는다.
pub fn read_events(
    thread_root_id: &str,
    stalls: &[StallRow],
    quota: &[QuotaRow],
    on: impl Fn(Option<&str>) -> (bool, bool),
) -> Vec<super::measure::Event> {
    let mut seen: BTreeMap<(String, &'static str), i64> = BTreeMap::new();
    let accounts = stalls
        .iter()
        .map(|r| (r.1.as_str(), "stall"))
        .chain(quota.iter().map(|r| (r.0.as_str(), "quota_wait")));
    for (account, outcome) in accounts {
        if on(Some(account)) == (true, true) {
            *seen.entry((account.to_owned(), outcome)).or_default() += 1;
        }
    }
    seen.into_iter()
        .map(|((account, outcome), n)| super::measure::Event {
            kind: KIND_PLAN_HOLD_READ,
            account_id: Some(account),
            thread_root_id: Some(thread_root_id.to_owned()),
            value: Some(n),
            detail: Some(json!({ "outcome": outcome, super::switch_trial::TRIAL_MARK: true })),
            ..Default::default()
        })
        .collect()
}

/// 갈래 글자 — 모르는 값은 구독 한도로 읽는다(대기 줄은 서버만 세운다).
fn wait_tag(raw: Option<&str>) -> &'static str {
    match raw {
        Some("key_cap") => "key_cap",
        Some("rate_limit") => "rate_limit",
        _ => "quota",
    }
}

/// 문서의 끝나지 않은 단계 — (id, 상태, 담당).
fn open_steps(doc: &Value) -> Vec<(&str, &str, Option<&str>)> {
    doc["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s["id"].as_str()?;
            let state = s["state"].as_str().unwrap_or("pending");
            (state != "done").then_some((id, state, s["assigneeId"].as_str()))
        })
        .collect()
}

/// `holds` 칸의 JSON(순수) — `{"<단계 id>": {"stall"?: {idle, since, cardId?}, "quotaWait"?: {wakeAt, wait}}}`.
/// 실을 단계가 없으면 `None`(키 자체를 싣지 않는다).
pub fn view_json(
    doc: &Value,
    stalls: &[StallRow],
    quota: &[QuotaRow],
    delegates: &[DelegateRow],
) -> Option<String> {
    let open = open_steps(doc);
    let mut out: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
    for (id, _, _) in &open {
        let Some((_, _, idle, since, card)) = stalls
            .iter()
            .filter(|(step, _, idle, _, _)| step == id && *idle >= 1)
            .max_by_key(|(_, _, idle, since, _)| (*idle, -*since))
        else {
            continue;
        };
        let mut stall = Map::new();
        stall.insert("idle".into(), json!(idle));
        stall.insert("since".into(), json!(super::msg_post::iso_ms(*since)));
        if let Some(c) = card {
            stall.insert("cardId".into(), json!(c));
        }
        out.entry(id)
            .or_default()
            .insert("stall".into(), Value::Object(stall));
    }
    for (account, wake_at, tag) in quota {
        // 그 계정에게 단계가 적힌 열린 위임이 있으면 그 단계, 없으면 그 계정이 담당인 `active` 단계.
        let delegated: Vec<&str> = open
            .iter()
            .filter(|(id, _, _)| delegates.iter().any(|(s, a)| s == id && a == account))
            .map(|(id, _, _)| *id)
            .collect();
        let targets: Vec<&str> = if delegated.is_empty() {
            open.iter()
                .filter(|(_, state, who)| *state == "active" && *who == Some(account.as_str()))
                .map(|(id, _, _)| *id)
                .collect()
        } else {
            delegated
        };
        for id in targets {
            let slot = out.entry(id).or_default();
            let later = slot
                .get("quotaWait")
                .and_then(|q| q["wakeAtMs"].as_i64())
                .is_none_or(|prev| *wake_at > prev);
            if later {
                slot.insert(
                    "quotaWait".into(),
                    json!({
                        "wakeAt": super::msg_post::iso_ms(*wake_at),
                        "wakeAtMs": wake_at,
                        "wait": wait_tag(tag.as_deref()),
                    }),
                );
            }
        }
    }
    if out.is_empty() {
        return None;
    }
    let body: Map<String, Value> = out
        .into_iter()
        .map(|(id, mut marks)| {
            // 견주는 데만 쓴 칸은 답에 싣지 않는다.
            if let Some(q) = marks.get_mut("quotaWait").and_then(Value::as_object_mut) {
                q.remove("wakeAtMs");
            }
            (id.to_owned(), Value::Object(marks))
        })
        .collect();
    Some(Value::Object(body).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Value {
        json!({"goal": "g", "steps": [
            {"id": "s1", "title": "a", "state": "done", "assigneeId": "acc-a"},
            {"id": "s2", "title": "b", "state": "active", "assigneeId": "acc-a"},
            {"id": "s3", "title": "c", "state": "active", "assigneeId": "acc-b"},
            {"id": "s4", "title": "d", "state": "pending", "assigneeId": "acc-b"},
        ]})
    }

    #[test]
    fn nothing_to_show_means_no_key() {
        assert_eq!(view_json(&doc(), &[], &[], &[]), None);
        // 끝난 단계·문서에 없는 단계의 사실은 싣지 않는다.
        let stalls = vec![
            ("s1".to_owned(), "acc-a".to_owned(), 3, 1_000, None),
            ("s9".to_owned(), "acc-a".to_owned(), 2, 1_000, None),
        ];
        assert_eq!(view_json(&doc(), &stalls, &[], &[]), None);
    }

    #[test]
    fn stall_carries_the_count_the_last_progress_time_and_the_open_card() {
        let stalls = vec![
            ("s2".to_owned(), "acc-a".to_owned(), 1, 60_000, None),
            (
                "s2".to_owned(),
                "acc-a".to_owned(),
                3,
                120_000,
                Some("card-1".to_owned()),
            ),
        ];
        let v: Value =
            serde_json::from_str(&view_json(&doc(), &stalls, &[], &[]).unwrap()).unwrap();
        assert_eq!(v["s2"]["stall"]["idle"], 3);
        assert_eq!(v["s2"]["stall"]["since"], "1970-01-01T00:02:00.000Z");
        assert_eq!(v["s2"]["stall"]["cardId"], "card-1");
        assert!(v["s2"].get("quotaWait").is_none());
        assert!(v.get("s3").is_none());
    }

    #[test]
    fn quota_wait_lands_on_the_delegated_step_or_else_the_assignees_active_steps() {
        // acc-b 는 s4 의 열린 위임이 있다 → s4 에만(자기가 담당인 active s3 에는 싣지 않는다).
        let quota = vec![("acc-b".to_owned(), 3_600_000, Some("key_cap".to_owned()))];
        let delegates = vec![("s4".to_owned(), "acc-b".to_owned())];
        let v: Value =
            serde_json::from_str(&view_json(&doc(), &[], &quota, &delegates).unwrap()).unwrap();
        assert_eq!(v["s4"]["quotaWait"]["wait"], "key_cap");
        assert_eq!(v["s4"]["quotaWait"]["wakeAt"], "1970-01-01T01:00:00.000Z");
        assert!(v["s4"]["quotaWait"].get("wakeAtMs").is_none());
        assert!(v.get("s3").is_none());
        // 위임이 없으면 그 계정이 담당인 active 단계에(pending·done 은 아니다).
        let v: Value = serde_json::from_str(&view_json(&doc(), &[], &quota, &[]).unwrap()).unwrap();
        assert_eq!(v["s3"]["quotaWait"]["wait"], "key_cap");
        assert!(v.get("s4").is_none());
    }

    #[test]
    fn the_latest_wake_wins_and_an_unknown_tag_reads_as_quota() {
        let quota = vec![
            ("acc-a".to_owned(), 9_000_000, Some("other".to_owned())),
            ("acc-a".to_owned(), 3_600_000, Some("key_cap".to_owned())),
        ];
        let v: Value = serde_json::from_str(&view_json(&doc(), &[], &quota, &[]).unwrap()).unwrap();
        assert_eq!(v["s2"]["quotaWait"]["wait"], "quota");
        assert_eq!(v["s2"]["quotaWait"]["wakeAt"], "1970-01-01T02:30:00.000Z");
    }

    #[test]
    fn one_step_can_carry_both_marks() {
        let stalls = vec![("s2".to_owned(), "acc-a".to_owned(), 2, 0, None)];
        let quota = vec![("acc-a".to_owned(), 3_600_000, None)];
        let v: Value =
            serde_json::from_str(&view_json(&doc(), &stalls, &quota, &[]).unwrap()).unwrap();
        assert_eq!(v["s2"]["stall"]["idle"], 2);
        assert_eq!(v["s2"]["quotaWait"]["wait"], "quota");
    }

    #[test]
    fn off_reads_nothing_and_a_trial_reaches_only_the_trial_accounts_marks() {
        let off = |_: Option<&str>| (false, false);
        let trial_a = |a: Option<&str>| (a == Some("acc-a"), a == Some("acc-a"));
        let all = |_: Option<&str>| (true, false);
        assert!(!worth_reading(&doc(), off));
        assert!(worth_reading(&doc(), trial_a));
        // 끝난 단계의 담당만 닿으면 읽지 않는다.
        let done_only = json!({"steps": [{"id": "s1", "state": "done", "assigneeId": "acc-a"}]});
        assert!(!worth_reading(&done_only, trial_a));
        let stalls = vec![
            ("s2".to_owned(), "acc-a".to_owned(), 2, 0, None),
            ("s3".to_owned(), "acc-b".to_owned(), 2, 0, None),
        ];
        let quota = vec![("acc-b".to_owned(), 1, None), ("acc-a".to_owned(), 1, None)];
        let (s, q) = keep_on(stalls.clone(), quota.clone(), trial_a);
        assert_eq!((s.len(), q.len()), (1, 1));
        assert_eq!((s[0].1.as_str(), q[0].0.as_str()), ("acc-a", "acc-a"));
        // 측정 줄은 시험 값이 닿은 것만 — 전체에 켜진 값으로는 남기지 않는다.
        let ev = read_events("th", &stalls, &quota, trial_a);
        assert_eq!(ev.len(), 2);
        assert!(ev.iter().all(|e| e.kind == KIND_PLAN_HOLD_READ
            && e.account_id.as_deref() == Some("acc-a")
            && e.thread_root_id.as_deref() == Some("th")));
        assert_eq!(
            ev[0].detail,
            Some(json!({ "outcome": "quota_wait", "trial": true }))
        );
        assert_eq!(
            ev[1].detail,
            Some(json!({ "outcome": "stall", "trial": true }))
        );
        assert!(read_events("th", &stalls, &quota, all).is_empty());
    }

    #[test]
    fn statements_stay_inside_the_thread() {
        for sql in [STALLS_SQL, QUOTA_SQL, STEP_DELEGATES_SQL] {
            assert!(sql.contains("$1::uuid"), "{sql}");
            assert!(!sql.to_lowercase().contains("update "), "{sql}");
        }
        assert!(STALLS_SQL.contains("w.thread_root_id = $1::uuid"));
        assert!(STALLS_SQL.contains("w.closed_at is null"));
        assert!(QUOTA_SQL.contains("k.fired_at is null and k.canceled_at is null"));
        assert!(STEP_DELEGATES_SQL.contains("d.thread_root_id = $1::uuid"));
    }
}
