use super::*;
use serde_json::json;

const ROOT: &str = "9c3a7e51-2b4d-4f8a-a1c6-5d7e8f9a0b12";
const CHILD: &str = "11111111-2222-4333-8444-555555555555";
const ME: &str = "4527ba9a-ac07-4aba-b347-bddd972fb969";
const OTHER: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

fn locked(doc: Value) -> Locked {
    Locked {
        updated_at: "2026-11-18T03:00:00.123Z".into(),
        rev: 3,
        doc,
        auto_on: false,
    }
}

fn body(t: &str) -> Value {
    let v: Value = serde_json::from_str(t).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn guard_follows_set_thread_plan() {
    let doc = Some(json!({ "goal": "x", "groups": [], "steps": [] }));
    let now = locked(json!({}));
    // 계획이 있는데 guard 없음 → guard_required(updatedAt·rev 를 싣는다).
    let e = build_set(Some(&now), doc.clone(), None).unwrap_err();
    assert_eq!(e.code, "guard_required");
    assert_eq!(
        body(&e.text())["error"],
        json!({ "code": "guard_required", "updatedAt": now.updated_at, "rev": 3, "message": MESSAGES[3].1 })
    );
    // 판이 다르면 conflict, 없던 계획에 날짜 guard 도 conflict(updatedAt·rev null).
    let e = build_set(
        Some(&now),
        doc.clone(),
        Some(Some("2026-11-18T03:00:00.124Z".into())),
    )
    .unwrap_err();
    assert_eq!(e.code, "conflict");
    let e = build_set(None, doc.clone(), Some(Some(now.updated_at.clone()))).unwrap_err();
    assert_eq!(e.fields, r#""code":"conflict","updatedAt":null,"rev":null"#);
    let e = build_set(Some(&now), doc.clone(), Some(None)).unwrap_err();
    assert_eq!(e.code, "conflict");
    // 맞는 판·없던 계획 + null·guard 없음은 통과.
    assert_eq!(
        build_set(Some(&now), doc.clone(), Some(Some(now.updated_at.clone()))),
        Ok(doc.clone())
    );
    assert_eq!(build_set(None, doc.clone(), Some(None)), Ok(doc.clone()));
    assert_eq!(build_set(None, None, None), Ok(None));
}

#[test]
fn manager_defaults_and_keeps() {
    // 처음 세우고 비었으면 쓰는 에이전트.
    let mut d = json!({ "goal": "x" });
    assert_eq!(settle_manager(&mut d, None, ME), (Some(ME.into()), None));
    assert_eq!(d["managerId"], ME);
    // null 로 처음 세워도 쓰는 에이전트(TS `!manager`).
    let mut d = json!({ "goal": "x", "managerId": null });
    assert_eq!(settle_manager(&mut d, None, ME).0, Some(ME.into()));
    // 칸이 없으면 앞 판 유지, null 이면 비움(칸을 지운다), 값이면 그 값.
    let before = json!({ "managerId": OTHER });
    let mut d = json!({ "goal": "x" });
    assert_eq!(
        settle_manager(&mut d, Some(&before), ME),
        (Some(OTHER.into()), Some(OTHER.into()))
    );
    let mut d = json!({ "goal": "x", "managerId": null });
    assert_eq!(
        settle_manager(&mut d, Some(&before), ME),
        (None, Some(OTHER.into()))
    );
    assert!(d.get("managerId").is_none());
    let mut d = json!({ "goal": "x", "managerId": ME });
    assert_eq!(
        settle_manager(&mut d, Some(&before), ME),
        (Some(ME.into()), Some(OTHER.into()))
    );
}

/// 관리자를 적은 계정(`managerBy`)은 서버가 정한다 — 바뀌면 쓰는 계정, 그대로면 앞 판 값, 입력 값은 믿지 않는다.
#[test]
fn manager_writer_is_set_by_the_server() {
    // 처음 세움: 기본 관리자든 남을 적든 쓰는 계정.
    let mut d = json!({ "goal": "x" });
    settle_manager(&mut d, None, ME);
    assert_eq!(d["managerBy"], ME);
    let mut d = json!({ "goal": "x", "managerId": OTHER, "managerBy": OTHER });
    settle_manager(&mut d, None, ME);
    assert_eq!(d["managerBy"], ME, "입력의 managerBy 는 덮인다");
    // 그대로면 앞 판 값 — 입력에 없어도(전체 덮어쓰기), 남의 이름을 적어 와도.
    let before = json!({ "managerId": OTHER, "managerBy": OTHER });
    for mut d in [
        json!({ "goal": "x" }),
        json!({ "goal": "x", "managerId": OTHER, "managerBy": ME }),
    ] {
        settle_manager(&mut d, Some(&before), ME);
        assert_eq!(d["managerBy"], OTHER);
    }
    // 바뀌면 쓰는 계정. 비우면 지운다.
    let mut d = json!({ "goal": "x", "managerId": ME });
    settle_manager(&mut d, Some(&before), ME);
    assert_eq!(d["managerBy"], ME);
    let mut d = json!({ "goal": "x", "managerId": null });
    settle_manager(&mut d, Some(&before), ME);
    assert!(d.get("managerBy").is_none());
    // 이 칸이 생기기 전의 판: 남이 쓰면 그대로 비어 있고(깨우지 않는다), 관리자 자신이 쓰면 자신.
    let legacy = json!({ "managerId": OTHER });
    let mut d = json!({ "goal": "x" });
    settle_manager(&mut d, Some(&legacy), ME);
    assert!(d.get("managerBy").is_none());
    let mut d = json!({ "goal": "x" });
    settle_manager(&mut d, Some(&legacy), OTHER);
    assert_eq!(d["managerBy"], OTHER);
}

/// security 조건 — 연결 루트 꼴(`invalid_linked_root`)·자기 연결(`self_link`)은 그룹 순서로 첫 거절.
#[test]
fn link_shape_refuses_bad_and_self() {
    let g = |id: &str| json!({ "id": "g1", "title": "t", "linkedRootId": id });
    let doc = json!({ "groups": [g("not-a-uuid")] });
    assert_eq!(
        link_shape(&doc, ROOT),
        Some(Refusal::id("invalid_linked_root", "not-a-uuid"))
    );
    let doc = json!({ "groups": [g(&ROOT.to_uppercase())] });
    assert_eq!(
        link_shape(&doc, ROOT),
        Some(Refusal::id("self_link", &ROOT.to_uppercase()))
    );
    let doc = json!({ "groups": [g(CHILD), { "id": "g2", "title": "t", "linkedRootId": "x" }] });
    assert_eq!(
        link_shape(&doc, ROOT),
        Some(Refusal::id("invalid_linked_root", "x"))
    );
    assert_eq!(link_shape(&json!({ "groups": [g(CHILD)] }), ROOT), None);
    assert!(is_uuid_shape("ABCDEF01-2345-6789-abcd-ef0123456789"));
    assert!(!is_uuid_shape("ABCDEF01-2345-6789-abcd-ef012345678"));
    assert!(!is_uuid_shape("ABCDEF01x2345-6789-abcd-ef0123456789"));
}

/// 새로 더한 연결만 묻는다(R1) — 대소문자만 다른 것은 새 연결이 아니다.
#[test]
fn only_added_links_are_checked() {
    let doc = |ids: &[&str]| json!({ "groups": ids.iter().enumerate().map(|(i, id)| json!({ "id": format!("g{}", i + 1), "title": "t", "linkedRootId": id })).collect::<Vec<_>>() });
    let before = doc(&[CHILD]);
    assert_eq!(
        added_links(&doc(&[&CHILD.to_uppercase(), OTHER]), Some(&before)),
        vec![OTHER.to_string()]
    );
    assert_eq!(added_links(&doc(&[CHILD]), None), vec![CHILD.to_string()]);
    let child = |v: bool| Child {
        channel_id: "c".into(),
        public_channel: false,
        viewer_visible: v,
        progress: None,
    };
    let added = vec![CHILD.to_string(), OTHER.to_string()];
    // 못 보는 자식 → 거절. 없는 자식(행 없음) → 같은 거절(있다는 사실을 새지 않는다).
    assert_eq!(
        unavailable(
            &added,
            &vec![(CHILD.into(), child(true)), (OTHER.into(), child(false))]
        ),
        Some(Refusal::id("linked_thread_unavailable", OTHER))
    );
    assert_eq!(
        unavailable(&added, &vec![(CHILD.into(), child(true))]),
        Some(Refusal::id("linked_thread_unavailable", OTHER))
    );
    assert_eq!(
        unavailable(
            &added,
            &vec![(CHILD.into(), child(true)), (OTHER.into(), child(true))]
        ),
        None
    );
}

/// 보는 사람 맵과 청중 맵이 갈린다(R2) — 청중은 public 이거나 같은 채널인 자식만 연다.
#[test]
fn audience_and_viewer_maps_differ() {
    let doc =
        json!({ "groups": [{ "id": "g1", "title": "t", "linkedRootId": CHILD }], "steps": [] });
    let facts = vec![(
        CHILD.to_string(),
        Child {
            channel_id: "other".into(),
            public_channel: false,
            viewer_visible: true,
            progress: None,
        },
    )];
    assert!(matches!(
        linked_map(&doc, &facts, None)[CHILD],
        Linked::Shown(_)
    ));
    assert!(matches!(
        linked_map(&doc, &facts, Some("mine"))[CHILD],
        Linked::Hidden
    ));
    assert!(matches!(
        linked_map(&doc, &facts, Some("other"))[CHILD],
        Linked::Shown(_)
    ));
    assert!(matches!(
        linked_map(&doc, &Vec::new(), None)[CHILD],
        Linked::Hidden
    ));
}

#[test]
fn written_answer_follows_plan_written() {
    let before = json!({ "goal": "x", "groups": [], "steps": [
        { "id": "s1", "title": "a", "state": "active", "dependsOn": [] },
        { "id": "s2", "title": "b", "state": "pending", "dependsOn": ["s1"] }
    ] });
    let after = json!({ "goal": "x", "groups": [], "steps": [
        { "id": "s1", "title": "a", "state": "done", "dependsOn": [] },
        { "id": "s2", "title": "b", "state": "pending", "dependsOn": ["s1"] }
    ] });
    let t = written_text(
        4,
        "2026-11-18T03:00:00.124Z",
        &after,
        Some(&before),
        &Vec::new(),
        None,
        Some(("s1", false)),
    );
    let inner: Value = serde_json::from_str(&t).unwrap();
    let text = inner["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with(r#"{"ok":true,"rev":4,"updatedAt":"2026-11-18T03:00:00.124Z","progress":{"done":1,"total":2,"#),
        "{text}"
    );
    assert!(
        text.ends_with(r#","id":"s1","removed":false,"nowReady":["s2"],"nowWaiting":[]}"#),
        "{text}"
    );
    // 걸린 쓰기는 flagged·notice 를 끝에 붙인다.
    let hit = crate::core::content_scan::ScanHit {
        reason: "r".into(),
        rules: vec!["x"],
    };
    let t = written_text(1, "t", &after, None, &Vec::new(), Some(&hit), None);
    let text = body_text(&t);
    assert!(
        text.contains(
            r#""nowWaiting":[],"flagged":{"reason":"r","rules":["x"]},"notice":"저장했지만"#
        ),
        "{text}"
    );
}

fn body_text(t: &str) -> String {
    let v: Value = serde_json::from_str(t).unwrap();
    v["content"][0]["text"].as_str().unwrap().to_string()
}

/// 권한 상수가 쓰는 문장을 덮는다.
#[test]
fn privileges_cover_sql() {
    let has = |t: &str, p: &str| PLAN_WRITE_PRIVILEGES.contains(&(t, p));
    assert!(UPSERT_SQL.starts_with("insert into thread_plan ") && has("thread_plan", "INSERT"));
    assert!(UPSERT_SQL.contains("do update") && has("thread_plan", "UPDATE"));
    assert!(LOCK_SQL.ends_with("for update"));
    assert!(has("thread_plan", "DELETE"));
    assert!(has("thread_plan_link", "INSERT") && has("thread_plan_link", "DELETE"));
    assert!(has("event_outbox", "INSERT"));
    assert_eq!(
        PLAN_WRITE_SEQUENCE_PRIVILEGES,
        &[("event_outbox_id_seq", "USAGE")]
    );
    assert!(children_sql().contains("$2::uuid") && manager_sql().contains("a.kind = 'agent'"));
}

#[test]
fn link_plan_card_hook_out_like_ts() {
    assert_eq!(plan_hook_out(Ok(4)), r#"{"ok":true,"rev":4}"#);
    assert_eq!(
        plan_hook_out(Err(Refusal::plain("unchanged"))),
        r#"{"ok":true,"unchanged":true}"#
    );
    let v: Value =
        serde_json::from_str(&plan_hook_out(Err(Refusal::id("unknown_item", "s9")))).unwrap();
    assert_eq!(
        v,
        json!({ "ok": false, "error": { "code": "unknown_item", "id": "s9", "message": "그런 단계·그룹이 없다" } })
    );
}

#[test]
fn link_group_follows_link_plan_group() {
    // TS `linkPlanGroup` — 판이 없으면 no_plan.
    assert_eq!(
        build_link_group(None, "g1", CHILD).unwrap_err().code,
        "no_plan"
    );
    let doc = json!({ "goal": "x", "groups": [
        { "id": "g1", "title": "a" },
        { "id": "g2", "title": "b", "linkedRootId": CHILD.to_uppercase() },
        { "id": "g3", "title": "c", "linkedRootId": OTHER },
    ], "steps": [] });
    // 없는 그룹 → unknown_item(id 칸).
    let e = build_link_group(Some((&doc, 3)), "g9", CHILD).unwrap_err();
    assert_eq!(e.fields, r#""code":"unknown_item","id":"g9""#);
    // 이미 그 스레드(대소문자 무시) → unchanged — 성공으로 접힌다.
    let e = build_link_group(Some((&doc, 3)), "g2", CHILD).unwrap_err();
    assert_eq!(e.code, "unchanged");
    assert_eq!(plan_hook_out(Err(e)), r#"{"ok":true,"unchanged":true}"#);
    // 다른 스레드에 이어진 그룹은 갈아 끼우지 않는다.
    let e = build_link_group(Some((&doc, 3)), "g3", CHILD).unwrap_err();
    assert_eq!(e.fields, r#""code":"group_already_linked","id":"g3""#);
    assert!(plan_hook_out(Err(e)).contains("이미 다른 스레드에 이어져"));
    // 빈 그룹은 잇는다.
    let out = build_link_group(Some((&doc, 3)), "g1", CHILD).unwrap();
    assert_eq!(out["groups"][0]["linkedRootId"], json!(CHILD));
    // 단계를 가진 그룹(`linked_group_has_steps`)은 build 가 아니라 저장 앞 `validate_plan` 이 막는다 — 다른 쓰기와 같은 길.
}

#[test]
fn complete_step_follows_complete_plan_step() {
    // TS `completePlanStep` — 판이 없으면 no_plan.
    assert_eq!(
        build_complete_step(None, "s1", None, None)
            .unwrap_err()
            .code,
        "no_plan"
    );
    let doc = json!({ "goal": "x", "groups": [], "steps": [
        { "id": "s1", "title": "a", "state": "active" },
        { "id": "s2", "title": "b", "state": "done" },
        { "id": "s3", "title": "c", "state": "blocked", "blockedReason": "기다림" },
    ] });
    // 없는 단계 → unknown_item(id 칸).
    let e = build_complete_step(Some((&doc, 7)), "s9", None, None).unwrap_err();
    assert_eq!(e.fields, r#""code":"unknown_item","id":"s9""#);
    // 이미 done → unchanged — 성공으로 접힌다(rev 를 올리지 않는다).
    let e = build_complete_step(Some((&doc, 7)), "s2", None, None).unwrap_err();
    assert_eq!(e.code, "unchanged");
    assert_eq!(plan_hook_out(Err(e)), r#"{"ok":true,"unchanged":true}"#);
    // 그 단계만 done 으로 — 다른 단계는 그대로.
    let out = build_complete_step(Some((&doc, 7)), "s1", None, None).unwrap();
    let steps = out["steps"].as_array().unwrap();
    assert_eq!(steps[0]["state"], json!("done"));
    assert_eq!(steps[1]["state"], json!("done"));
    assert_eq!(steps[2]["state"], json!("blocked"));
    // 막힌 단계도 done 으로 닫힌다(applyPlanItem 과 같은 판정).
    let out = build_complete_step(Some((&doc, 7)), "s3", None, None).unwrap();
    assert_eq!(out["steps"][2]["state"], json!("done"));
    // TC8 — 보고의 「남은 것」으로 지은 인계 글은 같은 판에서 그 단계의 handoff 칸에 들어간다(쓴 이·때는 저장 앞 settle 몫).
    let out = build_complete_step(Some((&doc, 7)), "s1", Some("· 판올림".into()), None).unwrap();
    assert_eq!(out["steps"][0]["state"], json!("done"));
    assert_eq!(out["steps"][0]["handoff"], json!("· 판올림"));
    assert!(out["steps"][2].get("handoff").is_none());
}

#[test]
fn activate_step_only_moves_pending() {
    // HD4′ — 판이 없으면 no_plan, 없는 단계면 unknown_item.
    assert_eq!(build_activate_step(None, "s1").unwrap_err().code, "no_plan");
    let doc = json!({ "goal": "x", "groups": [], "steps": [
        { "id": "s1", "title": "a", "state": "pending" },
        { "id": "s2", "title": "b", "state": "active" },
        { "id": "s3", "title": "c", "state": "blocked", "blockedReason": "기다림" },
        { "id": "s4", "title": "d", "state": "done" },
    ] });
    let e = build_activate_step(Some((&doc, 7)), "s9").unwrap_err();
    assert_eq!(e.fields, r#""code":"unknown_item","id":"s9""#);
    // 이미 진행·막힘·끝 → unchanged(막힘 까닭을 지우지 않고, 끝난 단계를 되살리지 않는다).
    for id in ["s2", "s3", "s4"] {
        assert_eq!(
            build_activate_step(Some((&doc, 7)), id).unwrap_err().code,
            "unchanged",
            "{id}"
        );
    }
    // pending 만 active 로 — 다른 단계는 그대로.
    let out = build_activate_step(Some((&doc, 7)), "s1").unwrap();
    let steps = out["steps"].as_array().unwrap();
    assert_eq!(steps[0]["state"], json!("active"));
    assert_eq!(steps[1]["state"], json!("active"));
    assert_eq!(steps[2]["state"], json!("blocked"));
    assert_eq!(steps[2]["blockedReason"], json!("기다림"));
    assert_eq!(steps[3]["state"], json!("done"));
}

#[test]
fn call_active_switch_defaults_off() {
    assert!(!parse_call_active(None));
    assert!(!parse_call_active(Some("")));
    assert!(!parse_call_active(Some("shadow")));
    assert!(!parse_call_active(Some("off")));
    assert!(parse_call_active(Some("on")));
    assert!(parse_call_active(Some(" ON ")));
}

#[test]
fn new_assignees_only_counts_changed_steps() {
    let before = json!({ "steps": [
        { "id": "s1", "assigneeId": OTHER },
        { "id": "s2", "assigneeId": ME },
    ]});
    // s1 옛 담당 그대로(대소문자만 다름) · s2 담당 바뀜 · s3 새 단계 · s4 담당 없음.
    let doc = json!({ "steps": [
        { "id": "s1", "assigneeId": OTHER.to_ascii_uppercase() },
        { "id": "s2", "assigneeId": OTHER },
        { "id": "s3", "assigneeId": CHILD },
        { "id": "s4" },
    ]});
    assert_eq!(
        new_assignees(&doc, Some(&before)),
        vec![OTHER.to_string(), CHILD.to_string()]
    );
    // 처음 세우는 판은 담당 전부가 새것이다(같은 계정은 한 번만).
    let first = json!({ "steps": [
        { "id": "s1", "assigneeId": ME },
        { "id": "s2", "assigneeId": ME },
    ]});
    assert_eq!(new_assignees(&first, None), vec![ME.to_string()]);
    // 옛 사람 담당 단계의 다른 칸만 고치면 따지지 않는다.
    assert!(new_assignees(&before, Some(&before)).is_empty());
}

#[test]
fn assignee_not_agent_has_message() {
    assert!(
        MESSAGES
            .iter()
            .any(|(c, m)| *c == "assignee_not_agent" && m.contains("message.ask"))
    );
}

#[test]
fn event_progress_adds_undisposed_only_when_read() {
    let p = Progress {
        done: 1,
        total: 5,
        active: 2,
        blocked: 0,
        waiting: 1,
    };
    // 못 읽었으면 키가 없다 — 화면은 「모른다」로 읽는다. 다른 칸은 그대로다.
    let quiet = event_progress(&p, None);
    assert_eq!(quiet, progress_value(&p));
    assert!(quiet.get("undisposed").is_none());
    // 읽었으면 0 도 싣는다(「없다」와 「모른다」는 다르다).
    assert_eq!(event_progress(&p, Some(0))["undisposed"], 0);
    let shown = event_progress(&p, Some(2));
    assert_eq!(shown["undisposed"], 2);
    assert_eq!(
        (shown["done"].clone(), shown["total"].clone()),
        (json!(1), json!(5))
    );
}

/// TC13 — 인계 칸을 건드리는 `thread.plan.item` 은 `ifRev` 가 필수다. 거절은 지금 rev·그 단계의 지금 인계를 싣는다.
#[test]
fn handoff_write_requires_rev() {
    let doc = json!({ "goal": "g", "groups": [], "steps": [
        { "id": "s1", "title": "a", "state": "active", "handoff": "앞 턴 인계" },
        { "id": "s2", "title": "b", "state": "pending" },
    ] });
    let patch = |id: &str, h: Option<&str>, rev: Option<i64>| ItemPatch {
        id: Some(id.into()),
        handoff: Some(h.map(str::to_owned)),
        if_rev: rev,
        ..ItemPatch::default()
    };
    let now = Some((&doc, 7));
    // 없음 → rev_required + 지금 값.
    let e = handoff_guard(now, &patch("s1", Some("새 인계"), None)).unwrap_err();
    assert_eq!(e.code, "rev_required");
    assert_eq!(
        e.fields,
        r#""code":"rev_required","rev":7,"id":"s1","handoff":"앞 턴 인계""#
    );
    // 지우기(null)도 대조한다. 인계 없는 단계는 handoff: null.
    let e = handoff_guard(now, &patch("s2", None, None)).unwrap_err();
    assert_eq!(
        e.fields,
        r#""code":"rev_required","rev":7,"id":"s2","handoff":null"#
    );
    // 다른 판 → rev_conflict + 지금 값.
    let e = handoff_guard(now, &patch("s1", Some("x"), Some(6))).unwrap_err();
    assert_eq!(
        e.fields,
        r#""code":"rev_conflict","rev":7,"id":"s1","handoff":"앞 턴 인계""#
    );
    // 같은 판 → 통과.
    assert!(handoff_guard(now, &patch("s1", Some("x"), Some(7))).is_ok());
    // 인계를 안 건드리면 ifRev 없이도 그대로.
    let plain = ItemPatch {
        id: Some("s1".into()),
        state: Some("done".into()),
        ..ItemPatch::default()
    };
    assert!(handoff_guard(now, &plain).is_ok());
    // 판이 없으면 여기서 막지 않는다(no_plan 은 apply_plan_item 몫).
    assert!(handoff_guard(None, &patch("s1", Some("x"), None)).is_ok());
    // 거절 글은 메시지를 잇는다.
    let t = body(
        &handoff_guard(now, &patch("s1", Some("x"), None))
            .unwrap_err()
            .text(),
    );
    assert_eq!(t["error"]["code"], "rev_required");
    assert_eq!(t["error"]["rev"], 7);
    assert!(t["error"]["message"].as_str().unwrap().contains("ifRev"));
}
