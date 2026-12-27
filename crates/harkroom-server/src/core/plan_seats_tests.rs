use super::*;
use crate::core::msg_list::derive_plan;
use serde_json::json;

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";
const H: &str = "33333333-3333-4333-8333-333333333333";
const NOW: i64 = 1_800_000_000_000;

fn dag_with(doc: &Value, humans: &[&str]) -> Dag {
    let d = derive_plan(doc, &HashMap::new());
    derive_dag(
        doc,
        &d,
        &humans.iter().map(|s| s.to_string()).collect(),
        &HashMap::new(),
        NOW,
    )
}

fn dag(doc: &Value) -> Dag {
    dag_with(doc, &[])
}

fn step(id: &str, state: &str, who: Option<&str>, deps: &[&str]) -> Value {
    json!({ "id": id, "title": id, "state": state, "assigneeId": who, "dependsOn": deps, "links": [] })
}

fn seat(d: &Dag, id: &str) -> Option<(usize, Option<String>)> {
    d.steps[id].waits.iter().find_map(|w| match w {
        Wait::Seat { pos, ahead, .. } => Some((*pos, ahead.clone())),
        _ => None,
    })
}

#[test]
fn ready_steps_of_one_assignee_queue_behind_the_active_one() {
    // 옛 판정으로는 s2·s3 가 둘 다 ready 다. 자리(기본 1)는 s1 이 쥐고 있다.
    let doc = json!({ "groups": [], "steps": [
        step("s1", "active", Some(A), &[]),
        step("s2", "pending", Some(A), &[]),
        step("s3", "pending", Some(A), &[]),
        step("s4", "pending", Some(B), &[]),
        step("s5", "pending", None, &[]),
    ]});
    let d = dag(&doc);
    assert_eq!(seat(&d, "s2"), Some((1, Some("s1".into()))));
    assert_eq!(seat(&d, "s3"), Some((2, Some("s2".into()))));
    assert!(!d.steps["s2"].startable && !d.steps["s3"].startable);
    // 다른 담당·담당 없는 단계는 줄과 무관하다.
    assert!(d.steps["s4"].startable && d.steps["s5"].startable);
    assert_eq!(d.queued, 2);
    assert_eq!(
        d.seats,
        vec![
            Seat {
                assignee: A.into(),
                used: 1,
                capacity: 1,
                queued: 2,
                source: Source::Default,
            },
            Seat {
                assignee: B.into(),
                used: 0,
                capacity: 1,
                queued: 0,
                source: Source::Default,
            },
        ]
    );
    // 옛 파생 값은 그대로다.
    let old = derive_plan(&doc, &HashMap::new());
    assert!(
        old.iter()
            .filter(|(k, _)| k != "s1")
            .all(|(_, n)| n.derived == "ready")
    );
}

#[test]
fn capacity_opens_seats_and_humans_never_queue() {
    let mut doc = json!({ "groups": [], "capacity": { A: 3 }, "steps": [
        step("s1", "active", Some(A), &[]),
        step("s2", "pending", Some(A), &[]),
        step("s3", "pending", Some(A), &[]),
        step("s4", "pending", Some(A), &[]),
        step("s5", "active", Some(H), &[]),
        step("s6", "pending", Some(H), &[]),
    ]});
    let d = dag_with(&doc, &[H]);
    assert!(d.steps["s2"].startable && d.steps["s3"].startable);
    assert_eq!(seat(&d, "s4"), Some((1, Some("s3".into()))));
    assert!(d.steps["s6"].startable, "사람은 자리를 세지 않는다");
    assert_eq!(d.seats.len(), 1);
    assert_eq!(
        (d.seats[0].used, d.seats[0].capacity, d.seats[0].queued),
        (1, 3, 1)
    );
    // 꼴이 틀린 용량은 기본 1, 너무 큰 값은 상한으로.
    doc["capacity"] = json!({ A: 0 });
    assert_eq!(capacity_of(&doc, A), 1);
    doc["capacity"] = json!({ A: 999 });
    assert_eq!(capacity_of(&doc, A), MAX_CAPACITY);
    // 진행이 용량보다 많아도 음수가 되지 않는다.
    doc["capacity"] = json!({ H: 1 });
    assert_eq!(
        dag(&doc)
            .seats
            .iter()
            .find(|s| s.assignee == H)
            .map(|s| s.queued),
        Some(1)
    );
}

#[test]
fn the_line_orders_by_blocks_then_document_order() {
    // s3 뒤에 미완 둘(s4·s5)이 달려 있다 → 문서에서는 뒤여도 줄 머리다.
    let doc = json!({ "groups": [], "steps": [
        step("s1", "pending", Some(A), &[]),
        step("s2", "pending", Some(A), &[]),
        step("s3", "pending", Some(A), &[]),
        step("s4", "pending", Some(B), &["s3"]),
        step("s5", "pending", Some(B), &["s4"]),
    ]});
    let d = dag(&doc);
    assert_eq!(d.steps["s3"].blocks, 2);
    assert!(d.steps["s3"].startable);
    assert_eq!(seat(&d, "s1"), Some((1, Some("s3".into()))));
    assert_eq!(seat(&d, "s2"), Some((2, Some("s1".into()))));
    // 앞 단계를 기다리는 단계는 줄에 서지 않는다(dep 만 있다).
    assert_eq!(d.steps["s4"].waits, vec![Wait::Dep { id: "s3".into() }]);
    assert_eq!(d.critical_path, vec!["s3", "s4", "s5"]);
    assert!(d.steps["s4"].critical && !d.steps["s1"].critical);
}

#[test]
fn held_steps_do_not_take_the_head_of_the_line() {
    let mut s1 = step("s1", "pending", Some(A), &[]);
    s1["hold"] = json!("지금 안 함");
    s1["reviewAt"] = json!("2099-01-01T00:00:00.000Z");
    let mut s2 = step("s2", "pending", Some(A), &[]);
    s2["reviewAt"] = json!("2001-01-01T00:00:00.000Z"); // 지난 시각은 기다림이 아니다
    let doc = json!({ "groups": [], "steps": [s1, s2] });
    let d = dag(&doc);
    assert_eq!(
        d.steps["s1"].waits,
        vec![
            Wait::Hold,
            Wait::Time {
                at: "2099-01-01T00:00:00.000Z".into()
            }
        ]
    );
    assert!(!d.steps["s1"].startable);
    assert!(d.steps["s2"].startable && d.steps["s2"].waits.is_empty());
    assert_eq!(d.queued, 0);
}

#[test]
fn blocks_and_critical_follow_group_edges_and_stop_at_done() {
    // g1(s1·s2) 이 끝나야 s3. s2 는 끝났다 → s2 는 아무것도 붙들지 않는다. s4 는 끝난 s2 에만 달려 있다.
    let mut s1 = step("s1", "pending", None, &[]);
    s1["groupId"] = json!("g1");
    let mut s2 = step("s2", "done", None, &[]);
    s2["groupId"] = json!("g1");
    let doc = json!({
        "groups": [{ "id": "g1", "title": "g", "dependsOn": [] }],
        "steps": [s1, s2, step("s3", "pending", None, &["g1"]), step("s4", "pending", None, &["s2"])],
    });
    let d = dag(&doc);
    assert_eq!(d.steps["s1"].blocks, 1);
    assert_eq!(d.steps["s2"], StepDag::default());
    assert_eq!(d.steps["s3"].waits, vec![Wait::Dep { id: "g1".into() }]);
    assert!(d.steps["s4"].startable);
    assert_eq!(d.critical_path, vec!["s1", "s3"]);
    // 사슬이 단계 하나뿐이면 임계 경로가 없다.
    let lone = json!({ "groups": [], "steps": [step("s1", "pending", None, &[])] });
    assert!(dag(&lone).critical_path.is_empty());
}

#[test]
fn a_cycle_does_not_hang_or_panic() {
    // 쓰기 길이 거절하는 꼴이지만, 읽는 쪽이 멎어서는 안 된다.
    let doc = json!({ "groups": [], "steps": [
        step("s1", "pending", None, &["s2"]),
        step("s2", "pending", None, &["s1"]),
        step("s3", "pending", None, &[]),
    ]});
    let d = dag(&doc);
    assert!(d.critical_path.is_empty());
    assert!(d.steps["s3"].startable);
}

#[test]
fn a_full_plan_stays_fast() {
    // 단계 1,000개가 한 줄로 이어진 최악(사슬 깊이 = 단계 수).
    let steps: Vec<Value> = (1..=1000)
        .map(|i| {
            let dep = if i > 1 { vec![format!("s{}", i - 1)] } else { vec![] };
            json!({ "id": format!("s{i}"), "title": "t", "state": "pending", "assigneeId": A, "dependsOn": dep, "links": [] })
        })
        .collect();
    let doc = json!({ "groups": [], "steps": steps });
    let t = std::time::Instant::now();
    let d = dag(&doc);
    assert_eq!(d.steps["s1"].blocks, 999);
    assert_eq!(d.critical_path.len(), 1000);
    assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
}

#[test]
fn json_shapes() {
    assert_eq!(
        Wait::Dep { id: "s1".into() }.json(),
        r#"{"kind":"dep","id":"s1"}"#
    );
    assert_eq!(
        Wait::Seat {
            assignee: A.into(),
            pos: 2,
            ahead: None
        }
        .json(),
        format!(r#"{{"kind":"seat","assigneeId":"{A}","pos":2,"ahead":null}}"#)
    );
    assert_eq!(Wait::Hold.json(), r#"{"kind":"hold"}"#);
    let s = StepDag {
        waits: vec![Wait::Hold],
        startable: false,
        blocks: 3,
        critical: true,
    };
    assert_eq!(
        s.fields_json(),
        r#","waits":[{"kind":"hold"}],"startable":false,"blocks":3,"critical":true"#
    );
}

#[test]
fn unlinked_refs_warn_only_about_open_unlinked_ids() {
    let t = |id: &str, title: &str, state: &str, deps: &[&str]| json!({ "id": id, "title": title, "state": state, "dependsOn": deps, "links": [] });
    let doc = json!({ "groups": [], "steps": [
        t("s1", "s1 첫 일", "pending", &[]),
        t("s2", "둘째 — s1 뒤, s3·s9 뒤(s35a·ids1·s0 은 아님)", "pending", &["s1"]),
        t("s3", "끝난 일", "done", &[]),
        t("s4", "s3 뒤 · s1 뒤 · s1 다시", "pending", &[]),
        t("s5", "끝난 단계는 안 본다 s1", "done", &[]),
    ]});
    // s2: s1 은 이어졌고 s3 은 끝났고 s9 는 없다. s4: 끝난 s3 은 빼고 s1 한 번만.
    assert_eq!(
        unlinked_refs(&doc, None),
        vec![("s4".to_string(), vec!["s1".to_string()])]
    );
    assert!(unlinked_refs(&doc, Some("s2")).is_empty());
    assert_eq!(hints_json(&doc, Some("s2")), "");
    assert_eq!(
        hints_json(&doc, None),
        r#","hints":{"unlinkedRefs":[{"id":"s4","refs":["s1"]}]}"#
    );
}

#[test]
fn capacity_comes_from_the_plan_then_the_operator_then_one() {
    let doc = json!({ "groups": [], "capacity": { A: 2 }, "steps": [
        step("s1", "active", Some(A), &[]),
        step("s2", "pending", Some(B), &[]),
        step("s3", "pending", Some(B), &[]),
        step("s4", "pending", Some(B), &[]),
        step("s5", "pending", Some(H), &[]),
    ]});
    let derived = derive_plan(&doc, &HashMap::new());
    // 오퍼레이터가 A 는 8, B 는 2 를 알렸다. H 는 맡은 오퍼레이터를 모른다.
    let dynamic: HashMap<String, usize> = [(A.to_string(), 8), (B.to_string(), 2)].into();
    let d = derive_dag(&doc, &derived, &HashSet::new(), &dynamic, NOW);
    let of = |a: &str| {
        d.seats
            .iter()
            .find(|s| s.assignee == a)
            .map(|s| (s.capacity, s.source, s.queued))
    };
    assert_eq!(of(A), Some((2, Source::Plan, 0)), "계획에 적은 값이 먼저다");
    assert_eq!(of(B), Some((2, Source::Operator, 1)));
    assert_eq!(of(H), Some((1, Source::Default, 0)));
    assert!(d.steps["s2"].startable && d.steps["s3"].startable);
    assert_eq!(seat(&d, "s4"), Some((1, Some("s3".into()))));
    assert!(
        d.seats_json()
            .contains(r#""capacity":2,"queued":1,"source":"operator""#)
    );
    assert!(d.seats_json().contains(r#""source":"default""#));
    assert!(d.seats_json().contains(r#""source":"plan""#));
}

#[test]
fn dynamic_capacity_is_the_smaller_cap_and_never_above_sixteen() {
    assert_eq!(dynamic_capacity(Some(4), Some(16)), 4);
    assert_eq!(dynamic_capacity(Some(40), Some(16)), 16);
    assert_eq!(dynamic_capacity(Some(40), Some(8)), 8);
    // 오퍼레이터 상한 없음(0 으로 알림) → 서버 상한, 그것도 없으면 16.
    assert_eq!(dynamic_capacity(None, Some(16)), 16);
    assert_eq!(dynamic_capacity(None, Some(3)), 3);
    assert_eq!(dynamic_capacity(None, None), MAX_CAPACITY);
    assert_eq!(dynamic_capacity(Some(200), Some(256)), MAX_CAPACITY);
    assert_eq!(dynamic_capacity(Some(u64::MAX), None), MAX_CAPACITY);
}

#[test]
fn capacity_keys_match_the_assignee_whatever_the_case() {
    let upper = A.to_ascii_uppercase().replace('1', "a");
    let lower = upper.to_ascii_lowercase();
    // 옛 판이 대문자 키로 적어 둔 문서 — 담당(소문자)과 맞는다.
    let doc = json!({ "groups": [], "capacity": { upper.clone(): 3 }, "steps": [
        step("s1", "pending", Some(&lower), &[]),
    ]});
    assert_eq!(capacity_of(&doc, &lower), 3);
    assert_eq!(dag(&doc).seats[0].source, Source::Plan);
    // 오퍼레이터 값의 열쇠는 소문자다 — 담당이 대문자로 적혀 있어도 찾는다.
    let doc = json!({ "groups": [], "steps": [step("s1", "pending", Some(&upper), &[])] });
    let derived = derive_plan(&doc, &HashMap::new());
    let d = derive_dag(&doc, &derived, &HashSet::new(), &[(lower, 5)].into(), NOW);
    assert_eq!(
        (d.seats[0].capacity, d.seats[0].source),
        (5, Source::Operator)
    );
}
