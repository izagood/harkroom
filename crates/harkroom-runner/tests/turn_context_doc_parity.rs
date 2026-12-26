//! TC12a 그림자 대조 — 서버 턴 맥락 문서(`harkroom-server` `core::turn_context_doc`)가 러너 층 함수와 같은 글자를 내는지,
//! 두 크레이트가 같은 골든(`crates/fixtures/turn-context-doc/cases.json`)을 대조한다. 이쪽이 정본(러너가 지금 싣는 글)이다.
//! 골든을 다시 뜰 때만 `TURN_CONTEXT_DOC_BLESS=1` 로 돌린다.
use harkroom_runner::human_words_pin::human_words_lines;
use harkroom_runner::mcp::ThreadNote;
use harkroom_runner::thread_note_pin::thread_note_lines;
use harkroom_runner::thread_plan_pin::{ThreadPlanSnapshot, thread_plan_lines};
use serde_json::Value;

const CASES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../fixtures/turn-context-doc/cases.json"
);

/// 러너 `read_thread_note` 와 같은 꼴 해석.
fn note_of(n: &Value) -> Option<ThreadNote> {
    Some(ThreadNote {
        body: n.get("body")?.as_str()?.into(),
        updated_at: n.get("updatedAt")?.as_str()?.into(),
        flagged: n.get("flagged").filter(|f| f.is_object()).map(|f| {
            f.get("reason")
                .and_then(Value::as_str)
                .unwrap_or("flagged")
                .to_string()
        }),
        reference: n.get("reference").and_then(Value::as_bool) == Some(true),
    })
}

fn runner_doc(c: &Value) -> String {
    let me = c["me"].as_str().unwrap();
    let mut blocks = Vec::new();
    let rows = |k: &str| {
        c.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if let Some(l) = human_words_lines(&rows("humanRows"), &rows("cardRows")) {
        blocks.push(l.join("\n"));
    }
    if let Some(n) = c.get("note").and_then(note_of) {
        blocks.push(thread_note_lines(&n, false).join("\n"));
    }
    if let Some(p) = c.get("plan").filter(|p| !p.is_null()) {
        let snap: ThreadPlanSnapshot = serde_json::from_value(p.clone()).unwrap();
        blocks.push(thread_plan_lines(&snap, me, false).join("\n"));
    }
    blocks.join("\n\n")
}

#[test]
fn runner_layers_match_turn_context_golden() {
    let raw = std::fs::read_to_string(CASES).unwrap();
    let mut cases: Vec<Value> = serde_json::from_str(&raw).unwrap();
    if std::env::var("TURN_CONTEXT_DOC_BLESS").as_deref() == Ok("1") {
        for c in &mut cases {
            c["expected"] = Value::String(runner_doc(c));
        }
        std::fs::write(CASES, serde_json::to_string_pretty(&cases).unwrap() + "\n").unwrap();
        return;
    }
    for c in &cases {
        assert_eq!(
            runner_doc(c),
            c["expected"].as_str().unwrap(),
            "case {}",
            c["name"]
        );
    }
}
