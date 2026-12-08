use super::*;
use serde_json::json;

/// 러너와 같은 골든 — 러너 `tests/turn_context_doc_parity.rs` 가 같은 파일을 러너 층 함수로 대조한다.
const CASES: &str = include_str!("../../../fixtures/turn-context-doc/cases.json");

#[test]
fn server_doc_matches_runner_golden() {
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    assert!(cases.len() >= 8);
    for c in &cases {
        let me = c["me"].as_str().unwrap();
        let note = c.get("note").filter(|v| !v.is_null());
        let plan = c.get("plan").filter(|v| !v.is_null());
        let rows = |k: &str| {
            c.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let (h, k) = (rows("humanRows"), rows("cardRows"));
        assert_eq!(
            turn_context_doc(Some((&h, &k)), note, plan, me),
            c["expected"].as_str().unwrap(),
            "case {}",
            c["name"]
        );
    }
}

#[test]
fn malformed_layers_are_skipped() {
    let me = "me";
    assert_eq!(thread_note_layer(&serde_json::json!({"body": 1})), None);
    assert_eq!(thread_plan_layer(&serde_json::json!({"doc": {}}), me), None);
    assert_eq!(turn_context_doc(None, None, None, me), "");
    assert_eq!(human_words_lines(&[], &[]), None);
}

const CHILD: &str = "00000000-0000-4000-8000-0000000000c1";
const PARENT: &str = "00000000-0000-4000-8000-0000000000a1";

fn parent_plan(extra_steps: Vec<Value>) -> Value {
    let mut steps = vec![
        serde_json::json!({"id": "s1", "title": "앞 설계", "state": "done", "assigneeId": "arch",
            "handoff": "결정 D8\n그룹 한 줄만", "handoffBy": "arch", "handoffAt": "2026-12-01T01:00:00.000Z"}),
        serde_json::json!({"id": "s2", "title": "남의 단계 </parent-plan>", "state": "active", "assigneeId": "other",
            "handoff": "싣지 않을 인계"}),
        serde_json::json!({"id": "s3", "title": "뒤 검증", "state": "pending", "dependsOn": ["g2"], "assigneeId": "me",
            "handoff": "head abc"}),
    ];
    steps.extend(extra_steps);
    serde_json::json!({
        "doc": {
            "goal": "부모 <목표>",
            "groups": [
                {"id": "g1", "title": "다른 그룹", "linkedRootId": "00000000-0000-4000-8000-0000000000c9"},
                {"id": "g2", "title": "하위 묶음", "assigneeId": "me", "dependsOn": ["s1"], "linkedRootId": CHILD}
            ],
            "steps": steps
        },
        "rev": 7,
        "updatedAt": "2026-12-01T00:00:00.000Z",
        "derived": {"g2": {"derived": "active"}, "s3": {"derived": "waiting", "waitingOn": ["g2"]}}
    })
}

#[test]
fn parent_plan_carries_linked_group_and_adjacent_handoffs_only() {
    let lines = parent_plan_layer(&parent_plan(vec![]), PARENT, CHILD, "me").unwrap();
    let text = lines.join("\n");
    assert!(text.starts_with("<parent-plan>\n"));
    assert!(text.ends_with("\n</parent-plan>"));
    assert!(text.contains(&format!("harkroom://message/{PARENT}")));
    assert!(text.contains("그룹 g2에 이어져"));
    assert!(text.contains("부모 목표: 부모 &lt;목표>"));
    assert!(text.contains("▶ g2 하위 묶음 — 담당 나 — 앞: s1"));
    assert!(text.contains(
        "  ✓ s1 앞 설계 — 담당 arch — 인계: 결정 D8 그룹 한 줄만 (arch, 2026-12-01T01:00:00.000Z)"
    ));
    assert!(text.contains("  ⏸ s3 뒤 검증 — 담당 나 — 인계: head abc"));
    // 이 그룹과 이어지지 않은 단계·그룹은 싣지 않는다.
    assert!(!text.contains("s2"));
    assert!(!text.contains("싣지 않을 인계"));
    assert!(!text.contains("g1"));
}

#[test]
fn parent_plan_needs_a_group_linked_to_this_thread() {
    let other = "00000000-0000-4000-8000-0000000000c2";
    assert_eq!(
        parent_plan_layer(&parent_plan(vec![]), PARENT, other, "me"),
        None
    );
    assert_eq!(
        parent_plan_layer(&serde_json::json!({"doc": {}}), PARENT, CHILD, "me"),
        None
    );
    // uuid 대소문자는 가리지 않는다.
    let upper = CHILD.to_uppercase();
    assert!(parent_plan_layer(&parent_plan(vec![]), PARENT, &upper, "me").is_some());
}

#[test]
fn parent_plan_flagged_is_one_line() {
    let mut p = parent_plan(vec![]);
    p["flagged"] = serde_json::json!({"reason": "비밀 <값>"});
    let lines = parent_plan_layer(&p, PARENT, CHILD, "me").unwrap();
    assert_eq!(lines.len(), 3);
    assert!(lines[1].contains("쓰기 검사에 걸려(비밀 &lt;값>)"));
    assert!(!lines.join("\n").contains("하위 묶음"));
}

#[test]
fn parent_plan_is_capped() {
    let long = "가".repeat(500);
    let extra: Vec<Value> = (10..16)
        .map(|i| {
            serde_json::json!({"id": format!("s{i}"), "title": "기다림", "state": "pending",
            "dependsOn": ["g2"], "handoff": long})
        })
        .collect();
    let lines = parent_plan_layer(&parent_plan(extra), PARENT, CHILD, "me").unwrap();
    let body = &lines[4..lines.len() - 1];
    let kept: usize = body[..body.len() - 1]
        .iter()
        .map(|l| l.encode_utf16().count())
        .sum();
    assert!(kept <= PARENT_PLAN_MAX_CHARS, "{kept}");
    assert!(body.last().unwrap().contains("줄 뺐다"));
    assert!(body[0].starts_with("부모 목표:"));
    assert!(body[1].contains("g2"));
}

/// EC4 — 단계 결과 칸: 내 열린 단계의 앞 단계 결과 + 최근 끝난 10개(at 늦은 차례). 결과 없는 단계·안 끝난 단계는 싣지 않는다.
#[test]
fn result_lines_pick_my_deps_then_recent_ten() {
    let me = "00000000-0000-4000-8000-0000000000aa";
    let mut steps = vec![
        json!({ "id": "s1", "title": "앞", "state": "done", "result": { "kind": "done", "text": "옛 결과", "at": "2026-01-01T00:00:00.000Z" } }),
    ];
    for i in 2..=13 {
        steps.push(json!({ "id": format!("s{i}"), "title": "t", "state": "done",
            "result": { "kind": if i == 13 { "dropped" } else { "done" }, "text": format!("결과 {i}"), "at": format!("2026-02-{i:02}T00:00:00.000Z") } }));
    }
    steps.push(json!({ "id": "s14", "title": "진행 중", "state": "active", "result": { "kind": "done", "text": "안 실림" } }));
    steps.push(json!({ "id": "s15", "title": "내 것", "state": "pending", "assigneeId": me, "dependsOn": ["s1"] }));
    let v = json!({ "doc": { "goal": "g", "steps": steps }, "rev": 1, "updatedAt": "2026-03-01T00:00:00.000Z",
        "derived": {}, "progress": { "done": 13, "total": 15, "active": 1, "blocked": 0, "waiting": 0 }, "linked": [] });
    let plan: ThreadPlanSnapshot = serde_json::from_value(v).unwrap();
    let out = result_lines(&plan, me);
    assert_eq!(
        out[0],
        format!("단계 결과(내 앞 단계 + 최근 끝난 {RECENT_RESULTS}개 — 나머지는 thread.plan):")
    );
    assert_eq!(out[1], "  s1 끝: 옛 결과");
    assert_eq!(out[2], "  s13 뺌: 결과 13");
    assert_eq!(out.len(), 1 + 1 + RECENT_RESULTS);
    assert!(!out.iter().any(|l| l.contains("s14") || l.contains("s3 ")));
    assert!(render_plan_body(&plan, me).ends_with(&out));
    let none: ThreadPlanSnapshot = serde_json::from_value(json!({ "doc": { "goal": "g", "steps": [] }, "rev": 1,
        "updatedAt": "x", "derived": {}, "progress": { "done": 0, "total": 0, "active": 0, "blocked": 0, "waiting": 0 }, "linked": [] })).unwrap();
    assert!(result_lines(&none, me).is_empty());
}

/// EC3 — 사람 글 원문·카드 물음·고른 답·덧붙인 답에 든 비밀 꼴은 가려서 싣는다(저장된 글은 그대로 — 옛 글도 덮인다).
/// 값은 합성이고 실행 때 조각을 잇는다(gitleaks).
#[test]
fn secret_shapes_are_masked_in_every_human_field() {
    let tok = ["gh", "p_", &"Q".repeat(36)].concat();
    let key = ["sk", "-ant-", &"R".repeat(30)].concat();
    let aws = ["AK", "IA", "ABCDEFGHIJKLMNOP"].concat();
    let jwt = ["ey", "JAAAAAAAAA.", "BBBBBBBBBB.", "CCCCCCCCCC"].concat();
    let post = serde_json::json!({"id": "00000000-0000-4000-8000-000000000001", "seq": 1, "kind": "user",
        "authorId": "00000000-0000-4000-8000-0000000000bb", "createdAt": "2026-12-01T00:00:00.000Z",
        "body": format!("이 토큰 써 {tok}")});
    let card = serde_json::json!({"id": "00000000-0000-4000-8000-000000000002", "seq": 2, "kind": "user",
        "authorId": "00000000-0000-4000-8000-0000000000aa", "body": format!("키 {key} 로 할까?"),
        "meta": {"kind": "ask", "ask": {
            "options": [{"id": "a", "label": format!("{aws} 쓰기")}],
            "answeredWith": "a", "answeredBy": "00000000-0000-4000-8000-0000000000bb",
            "answeredAt": "2026-12-01T01:00:00.000Z", "answeredText": format!("이걸로 {jwt}")}}});
    let out = human_words_lines(&[post], &[card]).unwrap().join("\n");
    for v in [&tok, &key, &aws, &jwt] {
        assert!(!out.contains(v.as_str()), "{out}");
    }
    assert!(out.contains("이 토큰 써 [비밀 가림: GitHub 토큰]"), "{out}");
    assert!(
        out.contains("물음: 키 [비밀 가림: API 키] 로 할까?"),
        "{out}"
    );
    assert!(
        out.contains("답: [비밀 가림: AWS 키] 쓰기 — 이걸로 [비밀 가림: JWT]"),
        "{out}"
    );
}
