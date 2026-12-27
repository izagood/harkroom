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
        until: "standing".into(),
        answered: false,
        asker_side: None,
        step_closed_by: None,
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
        json!({ "superseded": 1, "stepDone": 1, "sourceDeleted": 1, "answered": 0 })
    );
    let all = render(&rows, Some(&doc), true, &|_| true);
    assert_eq!(all["decisions"].as_array().unwrap().len(), 5);
}

#[test]
fn a_step_someone_else_closed_keeps_the_line() {
    let doc =
        json!({ "steps": [ { "id": "s1", "state": "done" }, { "id": "s2", "state": "active" } ] });
    let line = |step: &str, by: Option<&str>| {
        let mut r = row("1");
        r.step = Some(step.into());
        r.step_closed_by = by.map(str::to_owned);
        r.step_over(Some(&doc))
    };
    assert!(line("s1", None) && line("s1", Some("h")));
    assert!(!line("s1", Some("other")) && !line("s1", Some("unknown")));
    assert!(!line("s2", None) && line("s9", None) && !line("s9", Some("other")));
    assert_eq!(closed_by(&Side::Off), None);
    assert_eq!(closed_by(&Side::Owner("a".into())).as_deref(), Some("a"));
    assert_eq!(closed_by(&Side::Others(vec![])).as_deref(), Some("unknown"));
    assert_eq!(
        closed_by(&Side::Others(vec!["b".into()])).as_deref(),
        Some("b")
    );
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

const TOKEN: &str = "<@fe7719ae-7d8c-412b-9e4d-a5d595a16fb8>";

fn quoted(body: &str, quote: &str) -> Result<String, &'static str> {
    find_quote(body, quote).map(|(s, e)| cut(body, s, e).unwrap())
}

#[test]
fn quote_finds_the_span_whatever_the_mention_looks_like() {
    // 저장된 원문은 멘션 토큰(40자), 에이전트가 보는 글은 `@이름` — 좌표는 어긋나도 옮긴 글자는 같은 자리를 가리킨다.
    let body = format!("{TOKEN} 리커넥트 원인 파악해.\n그리고 {TOKEN} 에게 넘겨");
    assert_eq!(
        quoted(&body, "리커넥트 원인 파악해").unwrap(),
        "리커넥트 원인 파악해"
    );
    let whole = quoted(
        &body,
        "@task_manager 리커넥트 원인 파악해. 그리고 @other.name 에게",
    )
    .unwrap();
    assert!(
        whole.starts_with(TOKEN) && whole.ends_with("에게"),
        "{whole}"
    );
    // 프롬프트에 이스케이프돼 실린 토큰 꼴도 같다.
    let esc = format!("&lt;@{} 리커넥트", &TOKEN[2..]);
    assert_eq!(quoted(&body, &esc).unwrap(), format!("{TOKEN} 리커넥트"));
    // 구간이 토큰 가운데를 자르지 않는다.
    let (s, _) = find_quote(&body, "@x 리커넥트").unwrap();
    assert_eq!(s, 0);
}

#[test]
fn quote_folds_whitespace_and_unescapes_once() {
    let body = "첫 줄\n\n  둘째   줄 a < b & c";
    assert_eq!(
        quoted(body, "첫 줄 둘째 줄").unwrap(),
        "첫 줄\n\n  둘째   줄"
    );
    assert_eq!(quoted(body, "  a &lt; b &amp; c ").unwrap(), "a < b & c");
    // 원문이 글자 그대로 `&lt;` 를 담고 있으면 풀지 않은 꼴이 먼저 맞는다.
    assert_eq!(
        quoted("글자 &lt; 그대로", "&lt; 그대로").unwrap(),
        "&lt; 그대로"
    );
}

#[test]
fn quote_must_match_exactly_one_place() {
    assert_eq!(
        find_quote("진행해. 계속 진행해", "진행해"),
        Err("quote_ambiguous")
    );
    assert_eq!(
        quoted("진행해. 계속 진행해", "계속 진행해").unwrap(),
        "계속 진행해"
    );
    assert_eq!(find_quote("원문", "없는 글"), Err("quote_not_found"));
    assert_eq!(find_quote("원문", "원문보다 긴 글"), Err("quote_not_found"));
    assert_eq!(find_quote("aaa", "aa"), Err("quote_ambiguous"));
    let long = "가".repeat(SPAN_MAX + 1);
    assert_eq!(find_quote(&long, &long), Err("bad_span"));
}

#[test]
fn parse_takes_quote_or_span_but_not_both() {
    let base = |extra: Value| {
        let mut o = json!({"kind": "directive", "sourceMessageId": "00000000-0000-4000-8000-000000000001", "label": "이름표"});
        o.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        parse_add(o.as_object().unwrap(), "add")
    };
    assert_eq!(
        base(json!({"quote": "옮긴 글"})).unwrap().quote.as_deref(),
        Some("옮긴 글")
    );
    assert_eq!(base(json!({})).unwrap().quote, None);
    assert_eq!(base(json!({"quote": "  "})).unwrap_err().0, "bad_quote");
    assert_eq!(base(json!({"quote": 3})).unwrap_err().0, "bad_quote");
    assert_eq!(
        base(json!({"quote": "a", "span": {"start": 0, "end": 1}}))
            .unwrap_err()
            .0,
        "bad_request"
    );
}

#[test]
fn cuts_mention_flags_spans_that_end_inside_a_stored_token() {
    let body = format!("{TOKEN} 원인 파악해 @literal");
    // 표시 글(「@task_manager 」 14자)에서 센 좌표 14–30 은 저장 글에서 토큰 가운데다.
    assert!(cuts_mention(&body, 14, 30));
    assert!(cuts_mention(&body, 0, 20));
    // 토큰 경계·토큰 밖은 멀쩡하다. 글자 그대로의 `@이름` 은 토큰이 아니라 보지 않는다.
    assert!(!cuts_mention(&body, 0, 39));
    assert!(!cuts_mention(&body, 40, 46));
    assert!(!cuts_mention(&body, 48, 51));
    let (s, e) = find_quote(&body, "@x 원인 파악해").unwrap();
    assert!(!cuts_mention(&body, s, e));
}

/// C3 — 수명 칸: 기본은 standing, 모르는 값은 거절.
#[test]
fn parse_reads_until_with_standing_default() {
    let base = |extra: Value| {
        let mut o = json!({"kind": "directive", "sourceMessageId": "00000000-0000-4000-8000-000000000001", "label": "이름표"});
        o.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        parse_add(o.as_object().unwrap(), "add")
    };
    assert_eq!(base(json!({})).unwrap().until, "standing");
    assert_eq!(
        base(json!({"until": "answered"})).unwrap().until,
        "answered"
    );
    assert_eq!(
        base(json!({"until": "forever"})).unwrap_err().0,
        "bad_request"
    );
    assert_eq!(base(json!({"until": 1})).unwrap_err().0, "bad_request");
}

/// C3 — 답이 선 한 번짜리 줄은 읽기에서 빠지고 수를 센다. 답이 아직 없으면 수명 표지와 함께 실린다. standing 줄은 그대로.
#[test]
fn render_drops_answered_one_off_lines() {
    let standing = row("1");
    let mut open = row("2");
    open.until = "answered".into();
    let mut closed = row("3");
    closed.until = "answered".into();
    closed.answered = true;
    let rows = [standing, open, closed];
    let v = render(&rows, None, false, &|_| true);
    let ds = v["decisions"].as_array().unwrap();
    let ids: Vec<&str> = ds.iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["1", "2"]);
    assert!(ds[0].get("until").is_none());
    assert_eq!(ds[1]["until"], "answered");
    assert!(ds[1].get("answered").is_none());
    assert_eq!(v["omitted"]["answered"], 1);
    let all = render(&rows, None, true, &|_| true);
    let ds = all["decisions"].as_array().unwrap();
    assert_eq!(ds.len(), 3);
    assert_eq!(ds[2]["answered"], true);
    assert_eq!(all["omitted"]["answered"], 0);
}
