use super::*;

const C: &str = "00000000-0000-4000-8000-0000000000cc";
const R: &str = "00000000-0000-4000-8000-0000000000aa";
const S: &str = "00000000-0000-4000-8000-0000000000bb";
const T: &str = "00000000-0000-4000-8000-0000000000dd";

fn code(r: &str) -> String {
    let outer: Value = serde_json::from_str(r).unwrap();
    let inner: Value =
        serde_json::from_str(outer.pointer("/content/0/text").unwrap().as_str().unwrap()).unwrap();
    inner["error"]["code"].as_str().unwrap().to_owned()
}

fn ok(inner: Value) -> String {
    json!({ "content": [{ "type": "text", "text": inner.to_string() }] }).to_string()
}

fn inner(r: &str) -> Value {
    let outer: Value = serde_json::from_str(r).unwrap();
    serde_json::from_str(outer.pointer("/content/0/text").unwrap().as_str().unwrap()).unwrap()
}

#[test]
fn no_fields_is_empty() {
    let d = parse(&json!({ "channelId": C, "body": "x" })).unwrap();
    assert!(d.is_empty());
    let d = parse(&json!({ "channelId": C, "body": "x", "decisions": null, "noDecision": null }))
        .unwrap();
    assert!(d.is_empty());
}

#[test]
fn parses_decisions_and_no_decision() {
    let d = parse(&json!({
        "channelId": C, "body": "x", "threadRootId": R,
        "decisions": [{ "kind": "directive", "sourceMessageId": S, "label": " push 금지 " }],
        "noDecision": [T, T.to_uppercase()],
    }))
    .unwrap();
    assert_eq!(d.decisions.len(), 1);
    assert_eq!(d.decisions[0].label, "push 금지");
    assert_eq!(
        d.no_decision,
        vec![T.to_owned()],
        "대소문자만 다른 같은 id 는 한 번만"
    );
}

#[test]
fn refusals() {
    let r = |v: Value| code(&parse(&v).unwrap_err());
    // 스레드 밖 글에는 처분 칸을 붙이지 않는다.
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "noDecision": [S] })),
        "disposal_needs_thread"
    );
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R, "decisions": {} })),
        "bad_request"
    );
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R, "decisions": [1] })),
        "bad_request"
    );
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R, "noDecision": ["nope"] })),
        "bad_request"
    );
    // 장부 줄 검증은 thread.decision 의 add 와 같다.
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R,
            "decisions": [{ "kind": "decision", "sourceMessageId": S, "label": "가".repeat(41) }] })),
        "label_too_long"
    );
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R,
            "decisions": [{ "kind": "decision", "sourceMessageId": S, "label": "x", "span": { "start": 5, "end": 5 } }] })),
        "bad_span"
    );
    let many: Vec<Value> = (0..=DECISIONS_MAX)
        .map(|_| json!({ "kind": "decision", "sourceMessageId": S, "label": "x" }))
        .collect();
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R, "decisions": many })),
        "bad_request"
    );
    let ids: Vec<String> = (0..=NO_DECISION_MAX)
        .map(|i| format!("00000000-0000-4000-8000-{i:012}"))
        .collect();
    assert_eq!(
        r(json!({ "channelId": C, "body": "x", "threadRootId": R, "noDecision": ids })),
        "bad_request"
    );
}

#[test]
fn refusal_names_the_entry() {
    let e = parse(&json!({ "channelId": C, "body": "x", "threadRootId": R,
        "decisions": [
            { "kind": "decision", "sourceMessageId": S, "label": "x" },
            { "kind": "memo", "sourceMessageId": S, "label": "x" },
        ] }))
    .unwrap_err();
    assert!(
        inner(&e)["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("decisions[1].")
    );
}

#[test]
fn meta_only_when_no_decision() {
    let mut m = Map::new();
    put_meta(&mut m, &Disposal::default());
    assert!(m.is_empty());
    let d = Disposal {
        decisions: vec![],
        no_decision: vec![S.into()],
    };
    put_meta(&mut m, &d);
    assert_eq!(m[META_KEY], json!({ "noDecision": [S] }));
}

#[test]
fn merge_adds_without_overwriting() {
    let r = ok(json!({ "message": { "id": "m" }, "decisions": "keep" }));
    let mut add = Map::new();
    add.insert("decisions".into(), json!("new"));
    add.insert("undisposed".into(), json!({ "count": 2, "ids": [S] }));
    let v = inner(&merge(r, add));
    assert_eq!(v["decisions"], "keep");
    assert_eq!(v["undisposed"]["count"], 2);
    assert_eq!(v["message"]["id"], "m");
}

#[test]
fn refusal_is_left_alone() {
    let r = super::super::tools::err("forbidden", "no");
    assert!(is_refusal(&r));
    assert!(!is_refusal(&ok(json!({ "message": {} }))));
    assert!(is_refusal("not json"));
}

#[test]
fn hint_names_both_fields() {
    let h = hint(3);
    assert!(h.contains("3개"));
    assert!(h.contains("decisions") && h.contains("noDecision") && h.contains("undisposed.ids"));
}

#[test]
fn undisposed_sql_matches_ledger_source_filter() {
    // 장부 근거 글과 같은 거름 — 사람 계정의 지워지지 않은 user 글, 자동화 아님.
    for part in [
        "m.kind = 'user'",
        "a.kind = 'human'",
        "m.deleted_at is null",
        "not jsonb_exists(m.meta, 'automation')",
        "thread_decision d where d.source_message_id = m.id",
        "'disposal'->'noDecision'",
    ] {
        assert!(UNDISPOSED_SQL.contains(part), "{part}");
    }
    assert_eq!(META_KEY, "disposal");
}

#[test]
fn recall_tail_only_when_left() {
    assert_eq!(recall_tail(0), "");
    let t = recall_tail(4);
    assert!(t.starts_with(" · 처분 안 된 사람 말 4개"));
    assert!(!t.contains('@') && !t.contains("harkroom://"));
}
