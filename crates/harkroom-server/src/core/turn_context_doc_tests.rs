use super::*;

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
