use super::*;
use crate::core::a2ui_check::{UiTier, check_ui_tier};

fn ask_meta() -> Value {
    json!({
        "kind": "ask",
        "ask": {
            "prompt": "어느 쪽?",
            "options": [{ "id": "a", "label": "A 안" }, { "id": "b", "label": "B".repeat(60) }],
            "to": { "kind": "human" },
            "answeredWith": "a", "answeredBy": "acc-1"
        }
    })
}

fn bundle_meta() -> Value {
    json!({ "kind": "askBundle", "askBundle": { "items": [
        { "rootId": "11111111-1111-1111-1111-111111111111", "options": [{"id": "x", "label": "secret-x"}], "answeredWith": "x" },
        { "rootId": "22222222-2222-2222-2222-222222222222", "options": [] }
    ] } })
}

fn perm_meta(reason: &str) -> Value {
    json!({
        "kind": "ask",
        "ask": { "options": [{ "id": "approve", "label": "승인" }], "to": { "kind": "human" }, "prompt": "p" },
        "permissionRequest": {
            "requestId": "r1", "agentId": "ag-1", "kind": "merge", "target": "repo:o/n",
            "channelId": "ch-1", "reason": reason, "expiresAt": "2026-12-02T00:00:00.000Z",
            "once": { "number": 7, "headSha": "abc123", "reason": "ci_not_green" }
        }
    })
}

fn components(tree: &Value) -> Vec<Value> {
    tree[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .clone()
}

fn count(tree: &Value, name: &str) -> usize {
    components(tree)
        .iter()
        .filter(|c| c["component"] == name)
        .count()
}

#[test]
fn origin_order_is_fixed() {
    let ui = json!([{}]);
    // ui + 위조 meta → agent (B4 ②가 ③④보다 먼저).
    assert_eq!(ui_origin("user", &ui, &perm_meta("r")), Some(ORIGIN_AGENT));
    assert_eq!(ui_origin("user", &ui, &ask_meta()), Some(ORIGIN_AGENT));
    // kind != user → null, ui 가 있어도.
    assert_eq!(ui_origin("system", &ui, &perm_meta("r")), None);
    assert_eq!(
        ui_origin("user", &Value::Null, &perm_meta("r")),
        Some(ORIGIN_SERVER_GRANT)
    );
    assert_eq!(
        ui_origin("user", &Value::Null, &json!({ "blocked": { "code": "x" } })),
        Some(ORIGIN_SERVER_GRANT)
    );
    assert_eq!(
        ui_origin("user", &Value::Null, &json!({ "mergeDenial": {} })),
        Some(ORIGIN_SERVER_GRANT)
    );
    assert_eq!(
        ui_origin("user", &Value::Null, &ask_meta()),
        Some(ORIGIN_SERVER_CHOICE)
    );
    assert_eq!(
        ui_origin("user", &Value::Null, &bundle_meta()),
        Some(ORIGIN_SERVER_CHOICE)
    );
    assert_eq!(ui_origin("user", &Value::Null, &Value::Null), None);
    assert_eq!(
        ui_origin(
            "user",
            &Value::Null,
            &json!({ "kind": "ask", "ask": { "options": [] } })
        ),
        None
    );
}

#[test]
fn ask_tree_has_no_button_and_index_values() {
    let t = project_card_ui(&ask_meta(), Some(ORIGIN_SERVER_CHOICE)).unwrap();
    assert!(check_ui_tier(&t, UiTier::ServerChoice).is_ok());
    assert_eq!(count(&t, "Button"), 0);
    assert_eq!(count(&t, "TextField"), 1);
    let picker = components(&t)
        .into_iter()
        .find(|c| c["component"] == "ChoicePicker")
        .unwrap();
    assert!(picker.get("allowedClickers").is_none());
    assert_eq!(picker["options"][0]["value"], "0");
    assert_eq!(picker["options"][1]["value"], "1");
    assert_eq!(
        picker["options"][1]["label"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        60
    );
    // 보는 사람에 따른 값(답한 것)은 트리에 없다(B7).
    let s = t.to_string();
    assert!(!s.contains("acc-1") && !s.contains("answered"));
    // 에이전트 글은 agent-* Text 에만.
    let prompt = components(&t)
        .into_iter()
        .find(|c| c["text"] == "어느 쪽?")
        .unwrap();
    assert!(prompt["id"].as_str().unwrap().starts_with("agent-"));
}

#[test]
fn bundle_tree_holds_only_indices() {
    let t = project_card_ui(&bundle_meta(), Some(ORIGIN_SERVER_CHOICE)).unwrap();
    assert_eq!(count(&t, "Button"), 0);
    assert_eq!(count(&t, "BundleRow"), 2);
    // 원본 카드(못 볼 수도 있는)의 상태·id 는 싣지 않는다(B8).
    let s = t.to_string();
    for leak in ["1111", "2222", "secret-x", "answeredWith", "rootId"] {
        assert!(!s.contains(leak), "{leak}");
    }
}

#[test]
fn same_tree_for_every_viewer() {
    // 투영은 보는 사람을 인자로 받지 않는다 — 두 보는 사람에게 같은 바이트.
    for (m, o) in [
        (ask_meta(), ORIGIN_SERVER_CHOICE),
        (bundle_meta(), ORIGIN_SERVER_CHOICE),
        (perm_meta("r"), ORIGIN_SERVER_GRANT),
    ] {
        let mut a = json!({ "kind": "user", "ui": null, "meta": m }).to_string();
        let mut b = a.clone();
        attach(&mut a);
        attach(&mut b);
        assert_eq!(a, b);
        assert_eq!(serde_json::from_str::<Value>(&a).unwrap()["uiOrigin"], o);
    }
}

#[test]
fn grant_tree_scope_from_record_and_reason_only_in_agent_note() {
    let t = project_card_ui(&perm_meta("please <b>merge</b>"), Some(ORIGIN_SERVER_GRANT)).unwrap();
    assert!(check_ui_tier(&t, UiTier::ServerGrant).is_ok());
    let comps = components(&t);
    let scope = comps
        .iter()
        .find(|c| c["component"] == "ScopeList")
        .unwrap();
    assert!(!scope.to_string().contains("merge</b>"));
    assert!(scope.to_string().contains("o/n") && scope.to_string().contains("abc123"));
    let note = comps.iter().find(|c| c["id"] == "agent-note").unwrap();
    assert_eq!(note["text"], "please <b>merge</b>");
    let grants: Vec<&str> = comps.iter().filter_map(|c| c["grant"].as_str()).collect();
    assert_eq!(grants, ["approve", "decline", "approve_once"]);
    assert!(comps.iter().all(|c| c.get("allowedClickers").is_none()));
    assert_eq!(count(&t, "AccountSelect"), 1);
}

#[test]
fn merge_denial_and_blocked() {
    let t = project_card_ui(
        &json!({ "mergeDenial": { "repo": "o/n", "number": 3 } }),
        Some(ORIGIN_SERVER_GRANT),
    )
    .unwrap();
    assert_eq!(
        components(&t)
            .iter()
            .filter_map(|c| c["grant"].as_str())
            .collect::<Vec<_>>(),
        ["grant_7d"]
    );
    let g = project_card_ui(
        &json!({ "mergeDenial": { "repo": "o/n", "granted": { "at": "t" } } }),
        Some(ORIGIN_SERVER_GRANT),
    )
    .unwrap();
    assert_eq!(count(&g, "GrantButton"), 0);
    let b = project_card_ui(
        &json!({ "blocked": { "code": "not_granted", "agentId": "ag" } }),
        Some(ORIGIN_SERVER_GRANT),
    )
    .unwrap();
    assert_eq!(count(&b, "ScopeList"), 1);
}

/// 저장소와 위치가 적힌 카드와 그 거울은 앱의 카드가 그린다.
#[test]
fn cards_with_a_place_are_drawn_by_the_app() {
    for key in ["permissionRequest", "permissionMirror"] {
        let mut meta = perm_meta("r");
        let mut rec = meta["permissionRequest"].take();
        rec["kind"] = json!("tool");
        rec["target"] = json!("Bash(make a)");
        meta.as_object_mut().unwrap().remove("permissionRequest");
        meta[key] = rec;
        assert!(project_card_ui(&meta, Some(ORIGIN_SERVER_GRANT)).is_some());
        meta[key]["place"] = json!({ "repo": "o/n", "path": "." });
        assert!(project_card_ui(&meta, Some(ORIGIN_SERVER_GRANT)).is_none());
    }
}

/// 여러 스레드가 같이 기다리는 카드와 다른 스레드에 선 줄은 앱이 그린다.
#[test]
fn cards_shared_by_threads_are_drawn_by_the_app() {
    let mut card = perm_meta("r");
    card["permissionRequest"]["alsoThreads"] = json!([]);
    assert!(project_card_ui(&card, Some(ORIGIN_SERVER_GRANT)).is_some());
    card["permissionRequest"]["alsoThreads"] = json!(["t"]);
    assert!(project_card_ui(&card, Some(ORIGIN_SERVER_GRANT)).is_none());

    let mut line = json!({ "permissionMirror": { "rootId": "m", "neutral": false, "kind": "tool", "target": "Bash(git log:*)" } });
    assert!(project_card_ui(&line, Some(ORIGIN_SERVER_GRANT)).is_some());
    line["permissionMirror"]["sameRequest"] = json!(true);
    assert!(project_card_ui(&line, Some(ORIGIN_SERVER_GRANT)).is_none());
}

#[test]
fn huge_reason_gives_null() {
    assert!(project_card_ui(&perm_meta(&"x".repeat(2001)), Some(ORIGIN_SERVER_GRANT)).is_none());
    let mut row =
        json!({ "kind": "user", "ui": null, "meta": perm_meta(&"x".repeat(70_000)) }).to_string();
    attach(&mut row);
    let v: Value = serde_json::from_str(&row).unwrap();
    assert_eq!(v["uiOrigin"], ORIGIN_SERVER_GRANT);
    assert!(v["cardUi"].is_null());
}

#[test]
fn attach_never_writes_ui() {
    let mut row = json!({ "id": "m", "kind": "user", "ui": null, "meta": ask_meta() }).to_string();
    attach(&mut row);
    let v: Value = serde_json::from_str(&row).unwrap();
    assert!(v["ui"].is_null());
    assert!(v["cardUi"].is_array());
    // agent 출처면 cardUi 는 없다(트리는 기존 `ui`).
    let mut row = json!({ "kind": "user", "ui": [1], "meta": perm_meta("r") }).to_string();
    attach(&mut row);
    let v: Value = serde_json::from_str(&row).unwrap();
    assert_eq!(v["uiOrigin"], ORIGIN_AGENT);
    assert!(v["cardUi"].is_null());
    assert_eq!(v["ui"], json!([1]));
}

#[test]
fn agent_tier_refuses_server_trees() {
    // ask 트리의 서버 층 컴포넌트는 TextField 뿐이다 — v10 부터 에이전트 층에도 있어서, 바인딩 없는 ask 꼴은
    // 층(`unsupported`)이 아니라 `bad_binding` 으로 거절된다. 서버 트리를 에이전트 층으로 재는 실수는 여전히 빨갛다.
    // ask_meta 의 60자 선택지는 서버 층(200)에서는 그대로지만 에이전트 층 상한(40)을 넘어 먼저 `schema` 로 거절된다.
    let t = project_card_ui(&ask_meta(), Some(ORIGIN_SERVER_CHOICE)).unwrap();
    assert_eq!(check_ui_tier(&t, UiTier::Agent).unwrap_err().code, "schema");
    let short = json!({
        "kind": "ask",
        "ask": { "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }], "to": { "kind": "human" } }
    });
    let t2 = project_card_ui(&short, Some(ORIGIN_SERVER_CHOICE)).unwrap();
    assert_eq!(
        check_ui_tier(&t2, UiTier::Agent).unwrap_err().code,
        "bad_binding"
    );
    assert_eq!(
        a2ui_check::assert_server_tree(&t, UiUse::Agent)
            .unwrap_err()
            .code,
        "unsupported"
    );
}

#[test]
fn card_meta_for_ui_action() {
    for m in [
        ask_meta(),
        bundle_meta(),
        perm_meta("r"),
        json!({ "permissionMirror": { "rootId": "x" } }),
        json!({ "mergeDenial": {} }),
        json!({ "blocked": {} }),
    ] {
        assert!(is_card_meta(&m), "{m}");
    }
    assert!(!is_card_meta(&Value::Null));
    assert!(!is_card_meta(&json!({ "kind": "wake" })));
}

#[test]
fn realtime_event_carries_same_projection_as_read() {
    let meta = ask_meta();
    let row = json!({ "id": "m1", "kind": "user", "ui": null, "meta": meta });
    let mut body = row.to_string();
    attach(&mut body);
    let read: Value = serde_json::from_str(&body).unwrap();
    for ty in ["message.created", "message.updated"] {
        let mut e = json!({ "type": ty, "message": row, "audience": "all" });
        attach_event(&mut e);
        assert_eq!(e["message"]["uiOrigin"], read["uiOrigin"]);
        assert_eq!(e["message"]["cardUi"], read["cardUi"]);
        assert!(e["message"]["cardUi"].is_array());
        assert!(e["message"]["ui"].is_null(), "message.ui is never written");
    }
    let mut other = json!({ "type": "message.deleted", "message": row });
    attach_event(&mut other);
    assert!(other["message"].get("cardUi").is_none());
}

fn grants(tree: &Value) -> Vec<String> {
    components(tree)
        .iter()
        .filter(|c| c["component"] == "GrantButton")
        .map(|c| c["grant"].as_str().unwrap().to_string())
        .collect()
}

fn tool_perm_meta(options: Value) -> Value {
    json!({
        "kind": "ask",
        "ask": { "options": options, "to": { "kind": "human" }, "prompt": "p" },
        "permissionRequest": {
            "requestId": "r2", "agentId": "ag-1", "kind": "tool", "target": "Bash(git status)",
            "channelId": "ch-1", "reason": "why"
        }
    })
}

#[test]
fn approve_turn_button_only_when_ask_offers_it() {
    let with = tool_perm_meta(json!([
        { "id": "approve_mandate", "label": "m" },
        { "id": "approve_turn", "label": "t" },
        { "id": "deny", "label": "d" }
    ]));
    let tree = project_card_ui(&with, ui_origin("user", &Value::Null, &with)).unwrap();
    assert_eq!(grants(&tree), ["approve", "decline", "approve_turn"]);
    assert!(check_ui_tier(&tree, UiTier::ServerGrant).is_ok());

    let without = tool_perm_meta(json!([
        { "id": "approve_new_mandate", "label": "m" },
        { "id": "deny", "label": "d" }
    ]));
    let tree = project_card_ui(&without, ui_origin("user", &Value::Null, &without)).unwrap();
    assert_eq!(grants(&tree), ["approve", "decline"]);
}

#[test]
fn approve_turn_not_on_decided_cards() {
    let mut m = tool_perm_meta(
        json!([{ "id": "approve_turn", "label": "t" }, { "id": "deny", "label": "d" }]),
    );
    m["permissionRequest"]["status"] = json!("approved");
    let tree = project_card_ui(&m, ui_origin("user", &Value::Null, &m));
    assert!(tree.map(|t| grants(&t)).unwrap_or_default().is_empty());
}

/// 머지 거절 카드(once 칸 있음) — ask 선택지는 서버가 지은 그대로.
fn merge_once_meta(options: Value, status: Option<&str>) -> Value {
    let mut m = perm_meta("why");
    m["ask"]["options"] = options;
    if let Some(s) = status {
        m["permissionRequest"]["status"] = json!(s);
    }
    m
}

/// 선택지에 주 승인(`approve_mandate`·`approve_new_mandate`·`approve`)이 없는 카드 — CI 거절 카드, 그리고 위임장을 세울 수 없어
/// [위임장 만들고 더하기]를 뺀 카드(`drop_new_mandate`, 끝난 위임장 스레드 포함). 앱은 [승인]을 눌러도 답할 선택지가 없어 요청을
/// 보내지 않았다 — 서버가 [승인]을 싣지 않아 [이번 한 번]이 주 버튼으로 남는다.
#[test]
fn no_approve_button_without_standing_option() {
    for opts in [
        crate::core::permission_card::merge_card_options(true, false),
        json!([{ "id": "deny", "label": "거절" }]),
    ] {
        let m = merge_once_meta(opts, None);
        let tree = project_card_ui(&m, ui_origin("user", &Value::Null, &m)).unwrap();
        assert_eq!(grants(&tree), ["decline", "approve_once"]);
        assert!(check_ui_tier(&tree, UiTier::ServerGrant).is_ok());
        let exp = merge_once_meta(json!([{ "id": "deny", "label": "거절" }]), Some("expired"));
        let tree = project_card_ui(&exp, ui_origin("user", &Value::Null, &exp));
        assert!(tree.map(|t| grants(&t)).unwrap_or_default().is_empty());
    }
    // 주 승인 선택지가 있으면 그대로 [승인]·[다시 승인]이 선다.
    for id in ["approve_mandate", "approve_new_mandate", "approve"] {
        let opts = json!([{ "id": id, "label": "a" }, { "id": "deny", "label": "거절" }]);
        let m = merge_once_meta(opts.clone(), None);
        let tree = project_card_ui(&m, ui_origin("user", &Value::Null, &m)).unwrap();
        assert_eq!(grants(&tree), ["approve", "decline", "approve_once"]);
        let exp = merge_once_meta(opts, Some("expired"));
        let tree = project_card_ui(&exp, ui_origin("user", &Value::Null, &exp)).unwrap();
        assert_eq!(grants(&tree), ["reapprove"]);
    }
}

/// 12-09 선택지 잘림: 입구(200)가 받은 선택지는 카드에서 원문 그대로다(옛 40자 자르기 회귀 시험).
#[test]
fn ask_option_label_is_not_cut() {
    let long = "A+D + R 매핑: 대행 헤더 + 예시 기록 + 예시 테이블에 매핑 (예시 팀 R1~R4 요청, 끝까지 보여야 함)";
    assert!(long.chars().count() > 40);
    let meta = json!({
        "kind": "ask",
        "ask": { "prompt": "어느 쪽?", "options": [{ "id": "a", "label": long }, { "id": "b", "label": "가".repeat(200) }], "to": { "kind": "human" } }
    });
    let t = project_card_ui(&meta, Some(ORIGIN_SERVER_CHOICE)).unwrap();
    let picker = components(&t)
        .into_iter()
        .find(|c| c["component"] == "ChoicePicker")
        .unwrap();
    assert_eq!(picker["options"][0]["label"], long);
    assert_eq!(
        picker["options"][1]["label"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        200
    );
    // 같은 트리를 에이전트 층으로 재면 거절된다(에이전트 선택지 상한 40 은 그대로 — cases.json choice-option-label-41).
    assert!(check_ui_tier(&t, UiTier::Agent).is_err());
}

/// 입구 밖 옛 행이 200 을 넘으면 투영은 200 에서 자른다(방어) — 트리는 서버 층 검사를 지난다.
#[test]
fn ask_option_label_over_cap_is_clamped() {
    let meta = json!({
        "kind": "ask",
        "ask": { "options": [{ "id": "a", "label": "x".repeat(250) }, { "id": "b", "label": "y" }], "to": { "kind": "human" } }
    });
    let t = project_card_ui(&meta, Some(ORIGIN_SERVER_CHOICE)).unwrap();
    let picker = components(&t)
        .into_iter()
        .find(|c| c["component"] == "ChoicePicker")
        .unwrap();
    assert_eq!(picker["options"][0]["label"].as_str().unwrap().len(), 200);
}
