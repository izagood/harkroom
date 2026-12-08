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

#[test]
fn privileges_cover_writes() {
    for p in ["SELECT", "INSERT", "UPDATE"] {
        assert!(THREAD_DECISION_PRIVILEGES.contains(&("thread_decision", p)));
    }
}
