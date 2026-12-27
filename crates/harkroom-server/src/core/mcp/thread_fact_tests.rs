use super::*;

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";

fn code(refusal: &str) -> String {
    let v: Value = serde_json::from_str(refusal).unwrap();
    let inner: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
    inner["error"]["code"].as_str().unwrap().to_owned()
}

#[test]
fn parse_absent_is_empty() {
    assert_eq!(parse(&json!({})).unwrap(), Vec::new());
    assert_eq!(parse(&json!({ "facts": null })).unwrap(), Vec::new());
    assert_eq!(parse(&json!({ "facts": [] })).unwrap(), Vec::new());
}

#[test]
fn parse_reads_a_line_and_trims() {
    let got = parse(&json!({
        "threadRootId": A,
        "facts": [{ "kind": "measure", "text": "  p95 120ms ", "condition": " 로컬 · 표본 50 ", "supersedes": [B, B] }],
    }))
    .unwrap();
    assert_eq!(
        got,
        vec![Fact {
            kind: "measure".into(),
            text: "p95 120ms".into(),
            condition: Some("로컬 · 표본 50".into()),
            supersedes: vec![B.into()],
        }]
    );
}

#[test]
fn measure_and_conclusion_need_a_condition() {
    for kind in ["measure", "conclusion"] {
        for cond in [json!(null), json!("   ")] {
            let r = parse(&json!({
                "threadRootId": A,
                "facts": [{ "kind": kind, "text": "x", "condition": cond }],
            }));
            assert_eq!(code(&r.unwrap_err()), "condition_required", "{kind}");
        }
    }
    for kind in ["state", "caution"] {
        let got = parse(&json!({ "threadRootId": A, "facts": [{ "kind": kind, "text": "x" }] }));
        assert_eq!(got.unwrap()[0].condition, None, "{kind}");
    }
}

#[test]
fn needs_condition_kinds_are_kinds() {
    for k in NEEDS_CONDITION {
        assert!(KINDS.contains(k));
    }
}

#[test]
fn parse_refuses_bad_shapes() {
    let long = "가".repeat(TEXT_MAX + 1);
    let cases = [
        (json!({ "threadRootId": A, "facts": "x" }), "bad_request"),
        (json!({ "threadRootId": A, "facts": ["x"] }), "bad_request"),
        (
            json!({ "threadRootId": A, "facts": [{ "kind": "rumor", "text": "x" }] }),
            "bad_request",
        ),
        (
            json!({ "threadRootId": A, "facts": [{ "kind": "state", "text": " " }] }),
            "bad_request",
        ),
        (
            json!({ "threadRootId": A, "facts": [{ "kind": "state", "text": long }] }),
            "fact_too_long",
        ),
        (
            json!({ "threadRootId": A, "facts": [{ "kind": "state", "text": "x", "supersedes": ["no"] }] }),
            "bad_request",
        ),
        (
            json!({ "facts": [{ "kind": "state", "text": "x" }] }),
            "facts_need_thread",
        ),
    ];
    for (args, want) in cases {
        assert_eq!(code(&parse(&args).unwrap_err()), want, "{args}");
    }
    let many: Vec<Value> = (0..=FACTS_MAX)
        .map(|_| json!({ "kind": "state", "text": "x" }))
        .collect();
    let r = parse(&json!({ "threadRootId": A, "facts": many }));
    assert_eq!(code(&r.unwrap_err()), "bad_request");
}

#[test]
fn text_limit_counts_characters_not_bytes() {
    let exact = "가".repeat(TEXT_MAX);
    let got = parse(&json!({ "threadRootId": A, "facts": [{ "kind": "state", "text": exact }] }));
    assert_eq!(got.unwrap()[0].text.chars().count(), TEXT_MAX);
}

fn row(id: &str, kind: &str) -> Row {
    Row {
        id: id.into(),
        kind: kind.into(),
        text: "글".into(),
        condition: None,
        source: A.into(),
        by: B.into(),
        supersedes: Vec::new(),
        superseded_by: None,
        at: "2026-01-01T00:00:00.000Z".into(),
        source_deleted: false,
    }
}

#[test]
fn render_drops_superseded_and_deleted_sources() {
    let mut old = row("a", "state");
    old.superseded_by = Some("b".into());
    let mut new = row("b", "measure");
    new.condition = Some("표본 50".into());
    new.supersedes = vec!["a".into()];
    let mut gone = row("c", "caution");
    gone.source_deleted = true;
    let rows = [old, new, gone];
    let v = render(&rows, false);
    let ids: Vec<&str> = v["facts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["b"]);
    assert_eq!(v["facts"][0]["condition"], "표본 50");
    assert_eq!(v["omitted"], json!({ "superseded": 1, "sourceDeleted": 1 }));
    let all = render(&rows, true);
    assert_eq!(all["facts"].as_array().unwrap().len(), 2);
    assert_eq!(all["facts"][0]["supersededBy"], "b");
}

#[test]
fn render_masks_secret_shapes() {
    let mut r = row("a", "state");
    r.text = "토큰 ghp_abcdefghijklmnopqrstuvwxyz0123456789 를 씀".into();
    let v = render(&[r], false);
    assert!(!v["facts"][0]["text"].as_str().unwrap().contains("ghp_abc"));
}

#[test]
fn posted_id_reads_only_a_stood_message() {
    let wrap = |inner: Value| {
        json!({ "content": [{ "type": "text", "text": inner.to_string() }] }).to_string()
    };
    assert_eq!(
        posted_id(&wrap(json!({ "message": { "id": A } }))).as_deref(),
        Some(A)
    );
    assert_eq!(
        posted_id(&wrap(
            json!({ "error": { "code": "x" }, "message": { "id": A } })
        )),
        None
    );
    assert_eq!(posted_id(&wrap(json!({ "message": { "id": "x" } }))), None);
    assert_eq!(posted_id("nope"), None);
}

#[test]
fn privileges_cover_the_sql() {
    for p in ["SELECT", "INSERT", "UPDATE"] {
        assert!(THREAD_FACT_PRIVILEGES.contains(&("thread_fact", p)));
    }
}
