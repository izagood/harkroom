use super::*;
use serde_json::json;

fn bundle() -> DumpBundle {
    // 층 글자: 장부·사람 말·계획판·메모·작업 사실(서버 `turn.context` 모양 — doc 은 층을 빈 줄로 이은 것).
    let parts = [
        (
            "thread-decisions",
            "<thread-decisions>\n- [지시] 예시\n</thread-decisions>",
        ),
        ("human-words", "<human-words>\n사람 말 예시\n</human-words>"),
        (
            "thread-facts",
            "<thread-facts>\n- [결론] 예시\n</thread-facts>",
        ),
        ("thread-plan", "<thread-plan>\n계획 예시\n</thread-plan>"),
        ("thread-note", "<thread-note>\n메모 예시\n</thread-note>"),
        ("work-facts", "<work-facts>\n- 사실 예시\n</work-facts>"),
    ];
    let doc = parts.iter().map(|p| p.1).collect::<Vec<_>>().join("\n\n");
    let layers: Vec<Value> = parts
        .iter()
        .map(|(n, t)| json!({"name": n, "chars": t.encode_utf16().count()}))
        .collect();
    serde_json::from_value(json!({
        "meId": "00000000-0000-0000-0000-00000000000a",
        "handle": "dev",
        "channelId": "00000000-0000-0000-0000-0000000000c1",
        "channelName": "task",
        "threadRootId": "00000000-0000-0000-0000-0000000000r1",
        "mentionId": "00000000-0000-0000-0000-0000000000m2",
        "handles": {"00000000-0000-0000-0000-00000000000b": "alex"},
        "messages": [
            {"id": "00000000-0000-0000-0000-0000000000r1", "seq": 1, "channelId": "00000000-0000-0000-0000-0000000000c1",
             "threadRootId": null, "authorId": "00000000-0000-0000-0000-00000000000b", "body": "스레드 첫 글", "kind": "user",
             "createdAt": "2026-01-01T00:00:00Z", "lane": "human"},
            {"id": "00000000-0000-0000-0000-0000000000m2", "seq": 2, "channelId": "00000000-0000-0000-0000-0000000000c1",
             "threadRootId": "00000000-0000-0000-0000-0000000000r1", "authorId": "00000000-0000-0000-0000-00000000000b",
             "body": "@dev 덤프 토큰 ZETA-7 을 되적어", "kind": "user", "createdAt": "2026-01-01T00:01:00Z", "lane": "human"}
        ],
        "turnContext": {"doc": doc, "layers": layers},
        "instructions": "지시문 예시 줄",
        "guide": "규칙 예시 줄",
        "memoryCore": "core 예시 줄",
        "nowMs": 1_767_225_600_000i64,
        "timeZone": "Asia/Seoul",
        "utcOffsetMinutes": 540
    }))
    .unwrap()
}

#[test]
fn layers_go_in_turn_order_before_the_thread() {
    let d = dump(&bundle(), AgentHarness::ClaudeCode);
    assert_eq!(
        d.layers,
        [
            "thread-decisions",
            "human-words",
            "thread-facts",
            "thread-plan",
            "thread-note",
            "work-facts"
        ]
    );
    let at = |s: &str| d.turn.find(s).unwrap_or_else(|| panic!("{s} 없음"));
    assert!(at("<thread-decisions>") < at("<human-words>"));
    assert!(at("<human-words>") < at("<thread-facts>"));
    assert!(at("<thread-facts>") < at("<thread-plan>"));
    assert!(at("<thread-plan>") < at("<thread-note>"));
    assert!(at("<thread-note>") < at("<work-facts>"));
    // 스레드 글·부른 글은 층 뒤의 턴 본문에 있다.
    assert!(at("<work-facts>") < at("ZETA-7"));
    // 지시문에는 지시·규칙·core 가 실리고, 스레드 글은 실리지 않는다.
    assert!(d.system.contains("지시문 예시 줄") && d.system.contains("core 예시 줄"));
    assert!(!d.system.contains("ZETA-7"));
}

#[test]
fn harness_difference_is_reproduced() {
    let b = bundle();
    let claude = dump(&b, AgentHarness::ClaudeCode);
    let codex = dump(&b, AgentHarness::Codex);
    // 같은 묶음이면 지시문·턴 본문은 같다.
    assert_eq!(claude.system, codex.system);
    assert_eq!(claude.turn, codex.turn);
    // claude 는 지시문을 파일(플래그)로 받아 첫 입력이 턴 본문뿐, codex 는 지시문을 앞에 붙여 받는다.
    assert_eq!(claude.harness_input, claude.turn);
    assert_eq!(
        codex.harness_input,
        format!("{}\n\n{}", codex.system, codex.turn)
    );
}

#[test]
fn attach_head_matches_turn_prepare_shape() {
    let mem = vec!["<memory-index>".to_string(), "</memory-index>".to_string()];
    let a = vec!["A".to_string()];
    let empty: Vec<String> = Vec::new();
    assert_eq!(attach_head(&[], &[&empty], "본문"), "본문");
    assert_eq!(attach_head(&[], &[&a, &empty], "본문"), "A\n\n본문");
    assert_eq!(
        attach_head(&mem, &[&a], "본문"),
        "<memory-index>\n</memory-index>\n\nA\n\n본문"
    );
}

#[test]
fn bad_turn_context_falls_back_to_no_layers() {
    let mut b = bundle();
    b.turn_context =
        Some(json!({"doc": "짧음", "layers": [{"name": "human-words", "chars": 999}]}));
    let d = dump(&b, AgentHarness::ClaudeCode);
    assert!(d.layers.is_empty());
    assert!(d.turn.contains("ZETA-7"));
}

#[test]
fn cli_writes_three_files_and_rejects_unknown_harness() {
    let dir = std::env::temp_dir().join(format!("hr-dump-{}", std::process::id()));
    let input = dir.join("in.json");
    std::fs::create_dir_all(&dir).unwrap();
    let b = bundle();
    let raw = json!({
        "meId": b.me_id, "handle": b.handle, "channelId": b.channel_id, "channelName": b.channel_name,
        "threadRootId": b.thread_root_id, "messages": b.messages, "turnContext": b.turn_context
    });
    std::fs::write(&input, raw.to_string()).unwrap();
    let out = dir.join("out");
    let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let args = |h: &str| -> Vec<String> {
        ["--input", &s(&input), "--harness", h, "--out", &s(&out)]
            .iter()
            .map(|x| x.to_string())
            .collect()
    };
    let line = run_cli(&args("codex")).unwrap();
    assert!(line.contains("앞붙임 예"), "{line}");
    for f in ["system.md", "turn.md", "harness-input.md"] {
        assert!(out.join(f).exists(), "{f}");
    }
    assert!(run_cli(&args("nope")).is_err());
    assert!(run_cli(&[]).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
