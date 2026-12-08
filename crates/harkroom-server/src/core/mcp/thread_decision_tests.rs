use super::*;

const R: &str = "00000000-0000-4000-8000-0000000000aa";
const S: &str = "00000000-0000-4000-8000-0000000000bb";

#[test]
fn parse_read_and_write() {
    assert_eq!(
        parse(&json!({ "threadRootId": R })).unwrap(),
        Args::Read {
            root: R.into(),
            include_superseded: false
        }
    );
    let a = parse(&json!({ "threadRootId": R, "add": {
        "kind": "directive", "sourceMessageId": S, "label": "  push 금지  ",
        "span": { "start": 2, "end": 9 }, "stepId": "s12", "supersedes": [S, S]
    }}))
    .unwrap();
    let Args::Write { add, .. } = a else { panic!() };
    assert_eq!(add.label, "push 금지");
    assert_eq!(add.span, Some((2, 9)));
    assert_eq!(add.step.as_deref(), Some("s12"));
    assert_eq!(add.supersedes, vec![S.to_owned()], "같은 id 는 한 번만");
}

#[test]
fn parse_refusals() {
    let w = |add: Value| {
        parse(&json!({ "threadRootId": R, "add": add }))
            .unwrap_err()
            .0
    };
    assert_eq!(
        w(json!({ "kind": "memo", "sourceMessageId": S, "label": "x" })),
        "bad_request"
    );
    assert_eq!(
        w(json!({ "kind": "decision", "sourceMessageId": S, "label": "   " })),
        "bad_request"
    );
    assert_eq!(
        w(json!({ "kind": "decision", "sourceMessageId": S, "label": "가".repeat(41) })),
        "label_too_long"
    );
    assert!(parse(&json!({ "threadRootId": R, "add": { "kind": "decision", "sourceMessageId": S, "label": "가".repeat(40) }})).is_ok());
    assert_eq!(
        w(
            json!({ "kind": "decision", "sourceMessageId": S, "label": "x", "span": { "start": 5, "end": 5 } })
        ),
        "bad_span"
    );
    assert_eq!(
        w(
            json!({ "kind": "decision", "sourceMessageId": S, "label": "x", "span": { "start": 0, "end": 2001 } })
        ),
        "bad_span"
    );
    assert_eq!(
        w(json!({ "kind": "scope", "sourceMessageId": S, "label": "x", "stepId": "s0" })),
        "bad_request"
    );
}

#[test]
fn cut_counts_characters() {
    assert_eq!(cut("가나다라", 1, 3).as_deref(), Some("나다"));
    assert_eq!(cut("가나다라", 1, 5), None);
    assert_eq!(cut("abc", 2, 2), None);
}

#[test]
fn span_defaults_to_whole_short_body() {
    assert_eq!(resolve_span("머지해", None), Ok((0, 3)));
    assert_eq!(
        resolve_span(&"가".repeat(SPAN_MAX + 1), None),
        Err("span_required")
    );
    assert_eq!(resolve_span("a   b", Some((1, 4))), Err("bad_span"));
    assert_eq!(resolve_span("abc", Some((1, 9))), Err("bad_span"));
}

#[test]
fn step_scope() {
    let doc =
        json!({ "steps": [ { "id": "s1", "state": "done" }, { "id": "s2", "state": "active" } ] });
    assert!(step_closed(Some(&doc), "s1"));
    assert!(!step_closed(Some(&doc), "s2"));
    assert!(step_closed(Some(&doc), "s9"), "지운 단계");
    assert!(!step_closed(None, "s1"), "계획판이 없으면 빼지 않는다");
    assert!(step_known(Some(&doc), "s2"));
    assert!(!step_known(Some(&doc), "s9"));
    assert!(!step_known(None, "s1"));
}

fn row(id: &str) -> Row {
    Row {
        id: id.into(),
        kind: "directive".into(),
        source: S.into(),
        span: (0, 2),
        label: "l".into(),
        step: None,
        by: "a".into(),
        supersedes: vec![],
        superseded_by: None,
        at: "t".into(),
        source_channel: "c1".into(),
        source_author: "h".into(),
        source_body: "가나다".into(),
        source_deleted: false,
        stale: false,
    }
}

#[test]
fn render_drops_superseded_closed_and_hides_unseen_channels() {
    let doc = json!({ "steps": [ { "id": "s1", "state": "done" } ] });
    let mut old = row("1");
    old.superseded_by = Some("2".into());
    let new = row("2");
    let mut scoped = row("3");
    scoped.step = Some("s1".into());
    let mut other = row("4");
    other.source_channel = "c2".into();
    let mut gone = row("5");
    gone.source_deleted = true;
    let mut edited = row("6");
    edited.stale = true;
    let rows = [old, new, scoped, other, gone, edited];
    let v = render(&rows, Some(&doc), false, &|c| c == "c1");
    let ds = v["decisions"].as_array().unwrap();
    let ids: Vec<&str> = ds.iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["2", "4", "6"]);
    assert_eq!(ds[0]["text"], "가나");
    assert_eq!(ds[1]["text"], Value::Null);
    assert_eq!(ds[1]["hidden"], true);
    assert_eq!(ds[2]["stale"], true);
    assert_eq!(
        v["omitted"],
        json!({ "superseded": 1, "stepDone": 1, "sourceDeleted": 1 })
    );
    let all = render(&rows, Some(&doc), true, &|_| true);
    assert_eq!(all["decisions"].as_array().unwrap().len(), 5);
}

/// s108 — 읽기 답의 원문 구간은 근거 글 전체에서 비밀 꼴을 찾아 가린 뒤 자른다(경계에 걸린 값 조각도 가림).
#[test]
fn render_masks_secret_even_when_span_cuts_it() {
    let tok = ["gh", "p_", &"Q".repeat(36)].concat();
    let mut r = row("1");
    r.source_body = format!("이거 써 {tok} 끝");
    let q = r.source_body.chars().position(|c| c == 'Q').unwrap();
    r.span = (0, (q + 5) as i32);
    let v = render(&[r], None, false, &|_| true);
    let text = v["decisions"][0]["text"].as_str().unwrap();
    assert_eq!(text, "이거 써 [비밀 가림: GitHub 토큰]");
    assert!(!text.contains("QQ"));
}

#[test]
fn privileges_cover_writes() {
    for p in ["SELECT", "INSERT", "UPDATE"] {
        assert!(THREAD_DECISION_PRIVILEGES.contains(&("thread_decision", p)));
    }
}

#[test]
fn ec10b_card_branch_requires_human_answer_and_skips_permission_cards() {
    // 쓰기·읽기가 같은 원문 식을 쓴다(구간이 어긋나지 않게).
    let body = source_body!();
    assert!(SOURCE_SQL.contains(body) && LIST_SQL.contains(body));
    let author = source_author!();
    assert!(SOURCE_SQL.contains(author) && LIST_SQL.contains(author));
    // 카드 갈래: 답한 이가 살아 있는 사람 · 권한 카드 아님 · 글쓴이가 사람이 아님.
    assert!(
        SOURCE_SQL.contains("b.kind = 'human' and b.deleted_at is null and b.disabled_at is null")
    );
    // 결정이 TS 길로 가는 표지(권한·머지류 카드)는 하나도 빠짐없이 뺀다 — 상수에 표지가 늘면 이 시험이 깨진다.
    let card = card_answered!();
    for k in crate::core::ask::TS_ONLY_MARKERS {
        assert!(card.contains(&format!("'{k}'")), "{k} not excluded");
    }
    assert!(card.contains("jsonb_exists_any(m.meta, array["));
    // 거울 카드는 근거가 아니다(원본 카드를 쓴다).
    assert!(card.contains("m.meta->'ask'->>'mirrorOf' is null"));
    assert!(SOURCE_SQL.contains(card));
    // 묶음 일괄 답은 표지를 붙인다.
    assert!(body.contains("' (일괄 답)'"));
    assert!(SOURCE_SQL.contains("c.id = m.author_id and c.kind = 'human'"));
    // 지워진 글·자동화 글은 여전히 거른다.
    assert!(SOURCE_SQL.contains("m.deleted_at is null and m.kind = 'user'"));
    assert!(SOURCE_SQL.contains("not jsonb_exists(m.meta, 'automation')"));
}
