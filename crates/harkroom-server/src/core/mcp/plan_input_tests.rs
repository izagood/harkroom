use super::*;
use serde_json::json;

const R: &str = "9c3a7e51-2b4d-4f8a-a1c6-5d7e8f9a0b12";
const U: &str = "192adb53-d03e-4e1c-a3ef-d898444d1922";

#[test]
fn doc_fills_defaults_trims_and_strips() {
    let got = parse_doc(&json!({
        "goal": "  목표  ", "seq": { "s": 9 }, "junk": 1,
        "groups": [{ "id": "g1", "title": " 묶음 ", "x": true }],
        "steps": [{ "id": "s1", "title": "할 일", "state": "active", "groupId": "g1",
                    "links": [{ "kind": "pr", "repo": "izagood/harkroom", "number": 7, "extra": 1 }] }],
        "next": null, "managerId": U,
    }))
    .unwrap();
    assert_eq!(
        got,
        json!({
            "goal": "목표",
            "groups": [{ "id": "g1", "title": "묶음", "dependsOn": [] }],
            "steps": [{ "id": "s1", "groupId": "g1", "title": "할 일", "state": "active",
                        "links": [{ "kind": "pr", "repo": "izagood/harkroom", "number": 7 }], "dependsOn": [] }],
            "next": null, "managerId": U,
        })
    );
    assert_eq!(
        parse_doc(&json!({ "goal": "g" })).unwrap(),
        json!({ "goal": "g", "groups": [], "steps": [] })
    );
}

#[test]
fn doc_rejects_or_defers_what_zod_would_not_take_the_same_way() {
    for bad in [
        json!({}),
        json!({ "goal": "   " }),
        json!({ "goal": "a\u{feff}" }),
        json!({ "goal": "a\u{85}" }),
        json!({ "goal": "x".repeat(401) }),
        json!({ "goal": "g", "groups": [{ "id": "s1", "title": "t" }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t" }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "doing" }] }),
        json!({ "goal": "g", "steps": [{ "id": "s0", "title": "t", "state": "done" }] }),
        json!({ "goal": "g", "steps": [{ "id": "s10000", "title": "t", "state": "done" }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "done", "groupId": "s1" }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "done", "dependsOn": ["x1"] }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "done",
                "links": [{ "kind": "pr", "repo": "a/b", "number": 1.5 }] }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "done",
                "links": [{ "kind": "pr", "repo": "a/b", "number": 9_007_199_254_740_992u64 }] }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "done",
                "links": [{ "kind": "pr", "repo": "a/b/c", "number": 1 }] }] }),
        json!({ "goal": "g", "steps": [{ "id": "s1", "title": "t", "state": "done",
                "links": [{ "kind": "url", "id": U }] }] }),
        json!({ "goal": "g", "managerId": "x" }),
        json!({ "goal": "g", "next": 1 }),
    ] {
        assert_eq!(parse_doc(&bad), None, "{bad}");
    }
    // 그룹 200·단계 1,000 까지 받고, 201 번째 그룹·1,001 번째 단계가 든 문서는 읽어 들이지 않는다.
    let groups = |k: usize| -> Vec<Value> {
        (1..=k)
            .map(|i| json!({ "id": format!("g{i}"), "title": "t" }))
            .collect()
    };
    let steps = |k: usize| -> Vec<Value> {
        (1..=k)
            .map(|i| json!({ "id": format!("s{i}"), "title": "t", "state": "done" }))
            .collect()
    };
    assert!(
        parse_doc(&json!({ "goal": "g", "groups": groups(200), "steps": steps(1000) })).is_some()
    );
    assert_eq!(
        parse_doc(&json!({ "goal": "g", "groups": groups(201) })),
        None
    );
    assert_eq!(
        parse_doc(&json!({ "goal": "g", "steps": steps(1001) })),
        None
    );
}

#[test]
fn plan_set_args() {
    let set = parse_plan_set(&json!({ "threadRootId": R, "plan": null })).unwrap();
    assert_eq!(set.doc, None);
    assert_eq!(set.guard, None);
    let set =
        parse_plan_set(&json!({ "threadRootId": R, "plan": { "goal": "g" }, "ifUpdatedAt": null }))
            .unwrap();
    assert_eq!(set.guard, Some(None));
    let set = parse_plan_set(
        &json!({ "threadRootId": R, "plan": null, "ifUpdatedAt": "2026-11-18T12:00:00.123456+09:00" }),
    )
    .unwrap();
    assert_eq!(set.guard, Some(Some("2026-11-18T03:00:00.123Z".into())));
    for bad in [
        json!({ "threadRootId": R }),
        json!({ "threadRootId": "x", "plan": null }),
        json!({ "threadRootId": R, "plan": 1 }),
        json!({ "threadRootId": R, "plan": null, "ifUpdatedAt": "yesterday" }),
        json!({ "threadRootId": R, "plan": null, "ifUpdatedAt": 1 }),
    ] {
        assert_eq!(parse_plan_set(&bad), None, "{bad}");
    }
}

#[test]
fn item_args() {
    let (root, p) = parse_item(&json!({
        "threadRootId": R, "type": "step", "id": "s3", "title": "  고침 ", "after": null, "groupId": null,
        "state": "done", "assigneeId": null, "addLinks": [{ "kind": "card", "messageId": U, "z": 0 }],
        "blockedReason": null, "ifRev": 4, "unknown": "x",
    }))
    .unwrap();
    assert_eq!(root, R);
    assert_eq!(p.type_.as_deref(), Some("step"));
    assert_eq!(p.title.as_deref(), Some("고침"));
    assert_eq!(p.after, Some(None));
    assert_eq!(p.group_id, Some(None));
    assert_eq!(p.assignee_id, Some(None));
    assert_eq!(p.blocked_reason, Some(None));
    assert_eq!(
        p.add_links,
        Some(vec![json!({ "kind": "card", "messageId": U })])
    );
    assert_eq!(p.if_rev, Some(4));
    assert_eq!(p.remove, None);
    assert_eq!(p.linked_root_id, None);

    let (_, p) = parse_item(&json!({ "threadRootId": R, "type": "plan", "managerId": U })).unwrap();
    assert_eq!(p.manager_id, Some(Some(U.into())));

    for bad in [
        json!({ "threadRootId": R, "type": "plan", "auto": null }),
        json!({ "threadRootId": R, "type": "x" }),
        json!({ "threadRootId": R, "id": "a1" }),
        json!({ "threadRootId": R, "remove": "yes" }),
        json!({ "threadRootId": R, "title": " " }),
        json!({ "threadRootId": R, "groupId": "s1" }),
        json!({ "threadRootId": R, "ifRev": 0 }),
        json!({ "threadRootId": R, "ifRev": 1.5 }),
        json!({ "threadRootId": R, "linkedRootId": "x" }),
        json!({ "threadRootId": R, "addDependsOn": ["s1", 2] }),
        json!({ "threadRootId": "x" }),
    ] {
        assert!(parse_item(&bad).is_none(), "{bad}");
    }
}

/// zod 원본이 바뀌면 여기가 깨진다 — 바뀐 꼴을 이 파서에 옮긴 뒤 고친다.
#[test]
fn schema_follows_ts_source() {
    let shared = include_str!("../../../../../packages/shared/src/planGraph.ts");
    assert!(shared.contains("export const PLAN_GROUP_ID_RE = /^g[1-9][0-9]{0,3}$/;"));
    assert!(shared.contains("export const PLAN_STEP_ID_RE = /^s[1-9][0-9]{0,3}$/;"));
}

#[test]
fn auto_arg_like_zod() {
    const R: &str = "00000000-0000-4000-8000-000000000001";
    const M: &str = "00000000-0000-4000-8000-000000000002";
    let off = parse_auto(&json!({ "threadRootId": R, "type": "plan", "auto": null })).unwrap();
    assert_eq!(
        (off.auto, off.alone, off.root.as_str()),
        (AutoArg::Off, true, R)
    );
    let on = parse_auto(&json!({ "threadRootId": R, "type": "plan", "auto": { "until": "g2", "sourceMessageId": M, "x": 1 } }))
        .unwrap();
    assert_eq!(
        on.auto,
        AutoArg::On {
            until: "g2".into(),
            source: M.into()
        }
    );
    assert!(on.alone);
    // 다른 칸이 있거나 type 이 plan 이 아니면 `auto_alone` 거절감이다(zod 는 지난다).
    for v in [
        json!({ "threadRootId": R, "auto": null }),
        json!({ "threadRootId": R, "type": "step", "auto": null }),
        json!({ "threadRootId": R, "type": "plan", "managerId": null, "auto": null }),
    ] {
        assert!(!parse_auto(&v).unwrap().alone, "{v}");
    }
    // 모르는 키는 zod 가 벗긴다.
    assert!(
        parse_auto(&json!({ "threadRootId": R, "type": "plan", "auto": null, "zzz": 1 }))
            .unwrap()
            .alone
    );
    // zod 가 거절할 꼴 — TS 가 답한다.
    for v in [
        json!({ "threadRootId": R, "type": "plan" }),
        json!({ "threadRootId": "x", "type": "plan", "auto": null }),
        json!({ "threadRootId": R, "type": "plan", "auto": 1 }),
        json!({ "threadRootId": R, "type": "plan", "auto": { "until": "s0", "sourceMessageId": M } }),
        json!({ "threadRootId": R, "type": "plan", "auto": { "until": "s1", "sourceMessageId": "m" } }),
        json!({ "threadRootId": R, "type": "plan", "auto": { "until": "s1" } }),
        json!({ "threadRootId": R, "type": "x", "auto": null }),
    ] {
        assert!(parse_auto(&v).is_none(), "{v}");
    }
    // `auto` 가 있으면 보통 칸 갈래는 받지 않는다.
    assert!(parse_item(&json!({ "threadRootId": R, "type": "plan", "auto": null })).is_none());
}

// ── HD1′: 보류 칸 ──

#[test]
fn hold_and_review_time_are_read_and_held_at_is_not() {
    let got = parse_doc(&json!({
        "goal": "목표",
        "steps": [{ "id": "s1", "title": "할 일", "state": "pending", "hold": "다음 주에",
                    "reviewAt": "2026-03-01T09:00:00+09:00", "heldAt": "1999-01-01T00:00:00Z" }],
    }))
    .unwrap();
    let s = &got["steps"][0];
    assert_eq!(s["hold"], "다음 주에");
    assert_eq!(s["reviewAt"], "2026-03-01T00:00:00.000Z");
    assert!(s.get("heldAt").is_none());

    let (_, p) = parse_item(&json!({
        "threadRootId": R, "id": "s1", "hold": "미룸", "reviewAt": "2026-03-01T00:00:00Z", "heldAt": "x",
    }))
    .unwrap();
    assert_eq!(p.hold, Some(Some("미룸".into())));
    assert_eq!(p.review_at, Some(Some("2026-03-01T00:00:00.000Z".into())));
    let (_, p) =
        parse_item(&json!({ "threadRootId": R, "id": "s1", "hold": null, "reviewAt": null }))
            .unwrap();
    assert_eq!((p.hold, p.review_at), (Some(None), Some(None)));
    let (_, p) = parse_item(&json!({ "threadRootId": R, "id": "s1" })).unwrap();
    assert_eq!((p.hold, p.review_at), (None, None));
    // 못 읽는 시각·너무 긴 까닭은 받지 않는다.
    assert!(parse_item(&json!({ "threadRootId": R, "id": "s1", "reviewAt": "내일" })).is_none());
    assert!(
        parse_item(&json!({ "threadRootId": R, "id": "s1", "reviewAt": "2026-03-01" })).is_none()
    );
    assert!(
        parse_item(&json!({ "threadRootId": R, "id": "s1", "hold": "가".repeat(601) })).is_none()
    );
}

// ── DG2a: 담당 용량 ──

#[test]
fn capacity_is_a_map_of_account_to_lines() {
    const A: &str = "11111111-1111-4111-8111-111111111111";
    let got = parse_doc(&json!({ "goal": "목표", "capacity": { A: 3 } })).unwrap();
    assert_eq!(got["capacity"], json!({ A: 3 }));
    // 칸이 없으면 싣지 않는다 — 쓰기 길이 앞 판 값을 잇는다.
    assert!(
        parse_doc(&json!({ "goal": "목표" }))
            .unwrap()
            .get("capacity")
            .is_none()
    );
    // 통째 쓰기는 숫자만 — null·0·17·소수·글자·계정 id 가 아닌 키는 받지 않는다.
    for bad in [
        json!({ A: null }),
        json!({ A: 0 }),
        json!({ A: 17 }),
        json!({ A: 1.5 }),
        json!({ A: "3" }),
        json!({ "harkroom": 3 }),
        json!([3]),
    ] {
        assert!(
            parse_doc(&json!({ "goal": "목표", "capacity": bad })).is_none(),
            "{bad}"
        );
    }

    // 단계 하나 쓰기(type: plan)는 null 로 그 담당을 지운다.
    let (_, p) = parse_item(&json!({
        "threadRootId": R, "type": "plan", "capacity": { A: 16 },
    }))
    .unwrap();
    assert_eq!(p.capacity, Some(vec![(A.to_string(), Some(16))]));
    let (_, p) = parse_item(&json!({
        "threadRootId": R, "type": "plan", "capacity": { A: null },
    }))
    .unwrap();
    assert_eq!(p.capacity, Some(vec![(A.to_string(), None)]));
    assert!(
        parse_item(&json!({ "threadRootId": R, "type": "plan", "capacity": { A: 17 } })).is_none()
    );
    let (_, p) = parse_item(&json!({ "threadRootId": R, "id": "s1" })).unwrap();
    assert_eq!(p.capacity, None);
    // 계정 id 는 소문자로 맞춘다.
    let upper = "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA";
    let (_, p) = parse_item(&json!({
        "threadRootId": R, "type": "plan", "capacity": { upper: 2 },
    }))
    .unwrap();
    assert_eq!(
        p.capacity,
        Some(vec![(upper.to_ascii_lowercase(), Some(2))])
    );
}

#[test]
fn handoff_is_read_and_stamps_are_not() {
    // 통째 쓰기 — handoff 는 받고, 서버가 찍는 handoffBy·handoffAt 은 버린다. 키가 없으면 칸도 없다(앞 판을 잇는 표지).
    let d = parse_doc(&json!({ "goal": "g",
        "steps": [{ "id": "s1", "title": "a", "state": "active", "handoff": "head abc",
                    "handoffBy": U, "handoffAt": "2026-01-01T00:00:00Z" },
                  { "id": "s2", "title": "b", "state": "pending" }] }))
    .unwrap();
    let s = d["steps"][0].as_object().unwrap();
    assert_eq!(s["handoff"], "head abc");
    assert!(!s.contains_key("handoffBy") && !s.contains_key("handoffAt"));
    assert!(!d["steps"][1].as_object().unwrap().contains_key("handoff"));
    // thread.plan.item — 글·null(지움)·없음.
    let (_, p) =
        parse_item(&json!({ "threadRootId": R, "id": "s1", "handoff": "다음 CI" })).unwrap();
    assert_eq!(p.handoff, Some(Some("다음 CI".into())));
    let (_, p) = parse_item(&json!({ "threadRootId": R, "id": "s1", "handoff": null })).unwrap();
    assert_eq!(p.handoff, Some(None));
    let (_, p) = parse_item(&json!({ "threadRootId": R, "id": "s1" })).unwrap();
    assert_eq!(p.handoff, None);
    // 바깥 울타리(1,200)를 넘으면 zod 거절 꼴 — 600~1,200 은 받고 limit_exceeded 는 쓰기 검사가 낸다.
    assert!(
        parse_item(&json!({ "threadRootId": R, "id": "s1", "handoff": "가".repeat(1201) }))
            .is_none()
    );
    assert!(
        parse_item(&json!({ "threadRootId": R, "id": "s1", "handoff": "가".repeat(700) }))
            .is_some()
    );
}

/// EC8 — `closed` 칸: 닫기(근거 글 id)·다시 열기(null)·다른 칸과 섞이면 alone=false. `parse_item` 은 그 꼴을 받지 않는다.
#[test]
fn closed_arg_parses_alone_or_not() {
    let root = "00000000-0000-4000-8000-000000000001";
    let src = "00000000-0000-4000-8000-000000000002";
    let c = parse_closed(
        &json!({ "threadRootId": root, "type": "plan", "closed": { "sourceMessageId": src } }),
    )
    .unwrap();
    assert_eq!(
        c,
        CloseItem {
            root: root.into(),
            source: Some(src.into()),
            alone: true
        }
    );
    let c = parse_closed(&json!({ "threadRootId": root, "type": "plan", "closed": null })).unwrap();
    assert_eq!((c.source, c.alone), (None, true));
    let c = parse_closed(
        &json!({ "threadRootId": root, "type": "plan", "closed": null, "auto": null }),
    )
    .unwrap();
    assert!(!c.alone);
    let c = parse_closed(&json!({ "threadRootId": root, "type": "step", "closed": null })).unwrap();
    assert!(!c.alone);
    assert!(
        parse_closed(
            &json!({ "threadRootId": root, "type": "plan", "closed": { "sourceMessageId": "x" } })
        )
        .is_none()
    );
    assert!(
        parse_closed(&json!({ "threadRootId": root, "type": "plan", "closed": true })).is_none()
    );
    assert!(parse_closed(&json!({ "threadRootId": root, "type": "plan" })).is_none());
    assert!(parse_item(&json!({ "threadRootId": root, "type": "plan", "closed": null })).is_none());
    // auto 갈래도 closed 가 섞이면 혼자가 아니다.
    let a =
        parse_auto(&json!({ "threadRootId": root, "type": "plan", "auto": null, "closed": null }))
            .unwrap();
    assert!(!a.alone);
}
