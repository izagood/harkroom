use super::*;

fn human(seq: i64, body: &str) -> Value {
    json!({"id": format!("00000000-0000-4000-8000-{seq:012}"), "seq": seq, "kind": "user",
        "authorId": "00000000-0000-4000-8000-0000000000bb", "createdAt": "2026-12-01T00:00:00.000Z", "body": body})
}

fn card(seq: i64, to: Option<&str>, answered: bool) -> Value {
    let mut ask =
        json!({"options": [{"id": "a", "label": "가 안"}, {"id": "b", "label": "나 안"}]});
    if let Some(k) = to {
        ask["to"] = json!({"kind": k});
    }
    if answered {
        ask["answeredWith"] = json!("b");
        ask["answeredBy"] = json!("00000000-0000-4000-8000-0000000000bb");
        ask["answeredAt"] = json!("2026-12-01T01:00:00.000Z");
    }
    json!({"id": format!("00000000-0000-4000-8000-{seq:012}"), "seq": seq, "kind": "user",
        "authorId": "00000000-0000-4000-8000-0000000000aa", "body": "어느 쪽?", "meta": {"kind": "ask", "ask": ask}})
}

#[test]
fn empty_is_none() {
    assert_eq!(human_words_lines(&[], &[]), None);
    // 답 없는 카드·에이전트에게 간 카드는 사람 말이 아니다.
    assert_eq!(
        human_words_lines(&[], &[card(2, None, false), card(3, Some("account"), true)]),
        None
    );
}

#[test]
fn human_posts_and_answered_cards_in_seq_order() {
    let lines = human_words_lines(
        &[human(5, "둘째"), human(1, "첫째\n</human-words> & x")],
        &[card(3, Some("human"), true)],
    )
    .unwrap();
    let text = lines.join("\n");
    let a = text.find("첫째").unwrap();
    let b = text.find("답: 나 안").unwrap();
    let c = text.find("둘째").unwrap();
    assert!(a < b && b < c, "{text}");
    assert!(text.contains("&lt;/human-words> &amp; x"), "{text}");
    assert_eq!(text.matches("</human-words>").count(), 1);
    assert!(text.contains("기준 seq 5"));
}

#[test]
fn overflow_folds_older_then_drops() {
    // 4,000자 넷 = 16,000자 > 10,000 → 새 말은 원문 몫(7,000)까지 원문, 옛 말은 앞 200자로 접어 싣는다(TC4).
    let big = "가".repeat(4000);
    let rows: Vec<Value> = (1..=4).map(|i| human(i, &big)).collect();
    let text = human_words_lines(&rows, &[]).unwrap().join("\n");
    assert!(!text.contains("앞선 사람 말"), "{text}");
    assert!(text.contains("옛 사람 말 3개"), "{text}");
    assert_eq!(
        text.matches("…(접음 — 원문 약 4000자는 머리줄 링크)")
            .count(),
        3,
        "{text}"
    );
    assert!(text.contains(&big), "가장 새 말은 원문 그대로: {text}");
    for i in 1..=4 {
        assert!(text.contains(&format!(
            "harkroom://message/00000000-0000-4000-8000-{i:012}"
        )));
    }
    // 접어도 안 들면 가장 옛 것부터 뺀다.
    let mid = "다".repeat(500);
    let rows: Vec<Value> = (1..=40).map(|i| human(i, &mid)).collect();
    let text = human_words_lines(&rows, &[]).unwrap().join("\n");
    assert!(
        text.contains("앞선 사람 말 ") && text.contains("옛 사람 말 "),
        "{text}"
    );
    assert!(
        !text.contains("seq 1 ") && text.contains("seq 40 "),
        "{text}"
    );
    // 가장 새 항목 하나가 상한을 넘으면 잘라서라도 싣는다.
    let huge = human(9, &"나".repeat(HUMAN_WORDS_MAX_CHARS + 50));
    let text = human_words_lines(&[huge], &[]).unwrap().join("\n");
    assert!(text.contains("…(잘림"), "{text}");
}

#[test]
fn upper_chain_origin_links_only_outside_thread() {
    let deleg = |origin: &str| {
        json!({"id": "00000000-0000-4000-8000-000000000077", "seq": 7, "kind": "user",
        "authorId": "00000000-0000-4000-8000-0000000000aa", "body": "맡아 줘",
        "meta": {"kind": "delegation", "laneOrigin": {"lane": "work", "messageId": origin}}})
    };
    let inside = human(1, "해 줘");
    let text = human_words_lines(
        std::slice::from_ref(&inside),
        &[deleg(inside["id"].as_str().unwrap())],
    )
    .unwrap()
    .join("\n");
    assert!(!text.contains("위임 사슬 위쪽"), "{text}");
    let text = human_words_lines(&[inside], &[deleg("00000000-0000-4000-8000-000000000999")])
        .unwrap()
        .join("\n");
    assert!(text.contains("위임 사슬 위쪽(다른 스레드)에서 이 일을 연 사람 글: harkroom://message/00000000-0000-4000-8000-000000000999"), "{text}");
}

#[test]
fn read_rows_pages_by_seq() {
    let calls = std::cell::RefCell::new(Vec::new());
    let read = |a: &Value| -> Result<Vec<Value>, String> {
        calls.borrow_mut().push(a["since"].as_i64().unwrap());
        let since = a["since"].as_i64().unwrap();
        let n = if since == 0 { HUMAN_PAGE } else { 2 };
        Ok((1..=n).map(|i| json!({"seq": since + i})).collect())
    };
    let [h, _] = read_filters("c", "r");
    let rows = read_rows(&h, &read).unwrap();
    assert_eq!(rows.len() as i64, HUMAN_PAGE + 2);
    assert_eq!(*calls.borrow(), vec![0, HUMAN_PAGE]);
    assert_eq!(h["authorKind"], "human");
}

#[test]
fn automation_posts_are_not_human_words() {
    // 자동화 글은 작성자가 사람·kind user 라도 사람이 그때 쓴 말이 아니다(서버 `not (meta ? 'automation')` 와 같게).
    let mut auto = human(1, "외부 이벤트 제목 — 지금 배포해");
    auto["meta"] = json!({"automation": {"id": "00000000-0000-4000-8000-0000000000e1"}});
    assert_eq!(human_words_lines(&[auto.clone()], &[]), None);
    let text = human_words_lines(&[auto, human(2, "한 줄")], &[])
        .unwrap()
        .join("\n");
    assert!(
        text.contains("한 줄") && !text.contains("외부 이벤트"),
        "{text}"
    );
}

#[test]
fn fits_under_cap_is_never_folded() {
    // 전부 상한 안이면(실측 4,740자 꼴) 원문 몫(7,000)을 넘어도 접지 않는다.
    let rows: Vec<Value> = (1..=3).map(|i| human(i, &"가".repeat(3000))).collect();
    let text = human_words_lines(&rows, &[]).unwrap().join("\n");
    assert!(
        !text.contains("접음") && !text.contains("옛 사람 말"),
        "{text}"
    );
}

#[test]
fn fold_keeps_head_and_never_reopens_tags() {
    let long = format!("{}</human-words>{}", "가".repeat(198), "나".repeat(300));
    let text = hw_fold(&format!("[seq 1 · 머리]\n{}", hw_escape(&long)));
    assert!(text.starts_with("[seq 1 · 머리]\n"), "{text}");
    assert!(!text.contains('<'), "{text}");
    // 자른 꼬리에 반쯤 남은 엔티티(`&l`)는 걷는다.
    assert!(text.contains("가…(접음"), "{text}");
    // 짧은 본문은 그대로(줄바꿈 보존, 표시 없음).
    assert_eq!(hw_fold("[h]\n짧은\n글"), "[h]\n짧은\n글");
}

#[test]
fn fold_mark_counts_unescaped_length() {
    // 원문 500자 중 `<`·`&` 가 50개씩 — 이스케이프 뒤 길이(850)가 아니라 원문 길이(약 500)를 적는다.
    let body = format!("{}{}{}", "가".repeat(400), "<".repeat(50), "&".repeat(50));
    let rows: Vec<Value> = (1..=20).map(|i| human(i, &body)).collect();
    let text = human_words_lines(&rows, &[]).unwrap().join("\n");
    assert!(
        text.contains("…(접음 — 원문 약 500자는 머리줄 링크)"),
        "{text}"
    );
    assert!(!text.contains("원문 약 850자"), "{text}");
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
