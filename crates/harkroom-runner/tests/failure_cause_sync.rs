//! 러너가 쓰는 실패 문구가 원인 이름 표(`harkroom_proto::failure_cause`)에 있는지 본다.
//! 문구를 새로 쓰거나 고치고 표를 안 고치면 그 실패는 「분류 안 됨」으로 묶인다 — 여기서 먼저 빨갛다.
use harkroom_proto::failure_cause::{UNCLASSIFIED, cause_of};
use serde_json::json;

const SOURCES: [&str; 2] = [
    include_str!("../src/mention_settle.rs"),
    include_str!("../src/turn_after.rs"),
];

/// `what: "…"`·`what: Some("…"` 의 글자. 표지와 같이 가는 문구는 변수라 여기 걸리지 않는다(표지로 가른다).
fn literals(src: &str) -> Vec<&str> {
    ["what: \"", "what: Some(\""]
        .iter()
        .flat_map(|head| src.split(head).skip(1))
        .filter_map(|rest| rest.split('"').next())
        .collect()
}

#[test]
fn every_fixed_what_has_a_cause() {
    let mut whats: Vec<&str> = SOURCES.iter().flat_map(|s| literals(s)).collect();
    // 변수로 넘기는 표지 없는 문구.
    whats.extend([
        "하네스가 답을 올리지 않고 차례를 끝냈다",
        "하네스가 서 있어 답하지 못했다",
        "약속한 스레드에 보고하지 않고 깨움 턴이 끝났다",
        "부름의 보고처에 보고하지 않고 결말 턴이 끝났다",
    ]);
    assert!(whats.len() >= 12, "{whats:?}");
    for what in whats {
        // 턴이 끝났다는 문구는 `reason` 이 원인이다. 스레드 모델 거절은 표지로 가른다.
        if what == "멘션에 답하지 못하고 턴이 끝났다"
            || what == "이 스레드에 지정한 모델을 하네스가 받지 않았다"
        {
            continue;
        }
        let meta = json!({"kind":"failure","failure":{"what":what,"reason":"r","retryable":true}});
        let cause = cause_of(&meta).expect("counted");
        assert_ne!(cause.name, UNCLASSIFIED, "표에 없는 문구: {what}");
    }
}
