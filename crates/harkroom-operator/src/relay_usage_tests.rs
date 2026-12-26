use super::*;

fn used(input: u64, output: u64, read: u64, write: u64) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: read,
        cache_write_tokens: write,
        ..Usage::default()
    }
}

fn scan_for(text: &str, clean: bool, took: Duration) -> Usage {
    let mut s = UsageScan::default();
    // 조각이 아무 데서나 잘려도 같다.
    for c in text.as_bytes().chunks(7) {
        s.feed(c);
    }
    s.finish(clean, 1000, took)
}

fn scan(text: &str, clean: bool) -> Usage {
    scan_for(text, clean, Duration::ZERO)
}

const START: &str = r#"data: {"type":"message_start","message":{"usage":{"input_tokens":11,"output_tokens":1,"cache_read_input_tokens":300,"cache_creation_input_tokens":40}}}"#;

#[test]
fn anthropic_input_does_not_hold_the_cache() {
    let end = r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":70}}"#;
    let text = format!("event: message_start\n{START}\n\n{end}\n\n");
    assert_eq!(scan(&text, true), used(11, 70, 300, 40));
}

#[test]
fn openai_input_holds_the_cache() {
    let responses = r#"data: {"type":"response.completed","response":{"usage":{"input_tokens":500,"input_tokens_details":{"cached_tokens":300,"cache_write_tokens":50},"output_tokens":9}}}"#;
    assert_eq!(scan(responses, true), used(150, 9, 300, 50));
    let chat = "{\n  \"usage\": {\"prompt_tokens\": 30,\n \"completion_tokens\": 4,\n \"prompt_tokens_details\": {\"cached_tokens\": 10}}\n}";
    assert_eq!(scan(chat, true), used(20, 4, 10, 0));
    // 칸이 어긋나도 음수로 넘치지 않는다.
    let odd = r#"{"usage":{"prompt_tokens":3,"prompt_tokens_details":{"cached_tokens":9}}}"#;
    assert_eq!(scan(odd, true), used(0, 0, 9, 0));
}

#[test]
fn several_calls_in_one_answer_are_summed() {
    let v = r#"{"usage":{"input_tokens":5,"output_tokens":6,"iterations":[{"input_tokens":100,"output_tokens":20},{"input_tokens":5,"output_tokens":6}]}}"#;
    assert_eq!(scan(v, true), used(105, 26, 0, 0));
}

#[test]
fn a_cut_answer_is_guessed_from_what_was_seen() {
    let part =
        r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"0123456789"}}"#;
    // 입력은 첫머리의 값, 출력은 받은 글.
    let got = scan(&format!("{START}\n{part}\n{part}\n"), false);
    let want = used(11, 10, 300, 40);
    assert_eq!(
        got,
        Usage {
            estimated: 1,
            ..want
        }
    );
    // 위쪽이 조용히 끝나도 마지막 값이 없었으면 어림한다.
    assert_eq!(scan(&format!("{START}\n{part}\n{part}\n"), true), got);
    // 사용량이 하나도 없으면 입력도 어림한다.
    let chat = r#"data: {"choices":[{"delta":{"content":"0123456789"}}]}"#;
    let got = scan(&format!("{chat}\ndata: [DONE]\n"), true);
    assert_eq!((got.input_tokens, got.output_tokens), (1000, 5));
    assert_eq!(scan("", false).input_tokens, 1000);
    // 잘린 한 덩이 답은 받은 글자 전부.
    assert_eq!(scan(r#"{"content":"01234"#, false).output_tokens, 9);
    // 가려진 생각은 끝난 항목의 길이로.
    let hidden = r#"data: {"type":"response.output_item.done","item":{"type":"reasoning","encrypted_content":"01234567"}}"#;
    assert_eq!(scan(hidden, false).output_tokens, 4);
}

#[test]
fn a_cut_answer_costs_at_least_its_time() {
    let ten = Duration::from_secs(10);
    // 생각하는 동안에는 글이 안 온다.
    let got = scan_for(&format!("{START}\n"), false, ten);
    assert_eq!((got.estimated, got.output_tokens), (1, 3000));
    assert_eq!(scan_for("", false, ten).output_tokens, 3000);
    // 받은 글이 더 크면 그 값이다(더하지 않는다).
    let long = format!(
        r#"data: {{"type":"content_block_delta","delta":{{"text":"{}"}}}}"#,
        "x".repeat(8000)
    );
    let got = scan_for(&format!("{START}\n{long}\n"), false, ten);
    assert_eq!(got.output_tokens, 4000);
    // 끝까지 온 답은 오래 걸려도 그 답이 말한 값이다.
    let end = r#"data: {"type":"message_delta","delta":{},"usage":{"output_tokens":7}}"#;
    let got = scan_for(&format!("{START}\n{end}\n"), true, ten);
    assert_eq!(got, used(11, 7, 300, 40));
}

#[test]
fn an_answer_that_said_it_ended_is_not_guessed() {
    let end = r#"data: {"type":"message_delta","delta":{},"usage":{"output_tokens":7}}"#;
    let stop = r#"data: {"type":"message_stop"}"#;
    // 받는 쪽이 끝 줄을 보고 먼저 끊은 경우.
    assert_eq!(
        scan(&format!("{START}\n{end}\n{stop}\n"), false).estimated,
        0
    );
    assert_eq!(scan(&format!("{START}\n{end}\n"), false).estimated, 1);
}

#[test]
fn a_line_too_long_to_hold_is_counted_by_length() {
    let long = format!("data: {{\"delta\":\"{}\"}}\n", "x".repeat(LINE_MAX * 2));
    let got = scan(&long, true);
    assert!(got.output_tokens >= LINE_MAX as u64, "{got:?}");
}

#[test]
fn pictures_do_not_count_by_length() {
    assert_eq!(guess_input(b"0123456789"), 5);
    let pic = format!(
        r#"{{"a":"dd","image_url":"data:image/png;base64,{}","b":"c"}}"#,
        "A".repeat(1_000_000)
    );
    let got = guess_input(pic.as_bytes());
    assert!(
        (IMAGE_TOKENS_MAX..IMAGE_TOKENS_MAX + 50).contains(&got),
        "{got}"
    );
    assert_eq!(guess_input("A".repeat(1_000_000).as_bytes()), 500_000);
    assert_eq!(guess_input(b"data:image/"), 6);
}

#[test]
fn a_row_stays_until_it_is_received() {
    let l = Ledger::default();
    let row = l.row("a", Some("s"));
    row.add(used(1, 0, 0, 0));
    // 같은 임대·비밀은 이어 세고, 다른 비밀은 따로 센다.
    l.row("a", Some("s")).add(used(1, 0, 0, 0));
    l.row("a", Some("t")).add(used(5, 0, 0, 0));
    let first = l.counted()[0].clone();
    assert_eq!(first.usage, used(2, 0, 0, 0));
    assert_eq!(l.of("a"), used(7, 0, 0, 0));
    // 임대가 살아 있으면 받았어도 남는다.
    l.settled(&first, true, None);
    assert_eq!(l.counted().len(), 2);
    l.close("a");
    // 도는 요청이 쥐고 있으면 남고, 그 뒤에 쓴 것도 실린다.
    l.settled(&first, true, None);
    assert_eq!(l.counted().len(), 2);
    row.add(used(1, 0, 0, 0));
    drop(row);
    // 받은 값이 낡았으면 남는다.
    l.settled(&first, true, None);
    assert_eq!(l.counted()[0].usage, used(3, 0, 0, 0));
    for c in l.counted() {
        l.settled(&c, true, None);
    }
    assert!(l.counted().is_empty());
}

#[test]
fn a_full_ledger_drops_only_finished_rows() {
    let l = Ledger::default();
    l.row("live", None).add(used(1, 0, 0, 0));
    for i in 1..ROWS_MAX {
        l.row(&format!("l{i}"), None).add(used(1, 0, 0, 0));
    }
    l.close("l1");
    l.row("new", None);
    let ids: Vec<_> = l.counted().into_iter().map(|c| c.lease_id).collect();
    assert_eq!(
        (ids.len(), ids[0].as_str(), ids[1].as_str()),
        (ROWS_MAX, "live", "l2")
    );
    // 쓴 것이 없는 줄은 임대가 끝날 때 지운다.
    l.close("new");
    assert_eq!(l.counted().len(), ROWS_MAX - 1);
}

fn to(server: &str) -> To {
    To {
        server: server.into(),
        agent_id: "ag".into(),
    }
}

#[test]
fn what_is_left_runs_down_from_the_last_received_count() {
    let l = Ledger::default();
    let row = l.row("a", Some("s"));
    row.add(used(1_000_000, 0, 0, 0));
    assert!(!row.spent(), "상한을 모르면 멈추지 않는다");
    l.settled(&l.counted()[0], true, None);
    l.granted("a", "s", to("h"), Some(100));
    assert!(!row.spent());
    // 입력 1 · 출력 5 · 캐시 읽기 0.1 · 캐시 쓰기 1.25: 50 + 40 + 1 + 8.75 = 99.75.
    row.add(used(50, 8, 10, 7));
    assert!(!row.spent());
    row.add(used(1, 0, 0, 0));
    assert!(row.spent());
    // 서버가 받은 값까지 셈한 새 값에서 다시 준다.
    l.settled(&l.counted()[0], true, Some(5));
    assert!(!row.spent());
    row.add(used(0, 1, 0, 0));
    assert!(row.spent());
    // 안 받은 답은 남은 양을 풀지 않는다.
    l.settled(&l.counted()[0], false, None);
    assert!(row.spent());
}

#[test]
fn only_changed_or_stopped_rows_of_that_server_are_pending() {
    let l = Ledger::default();
    let row = l.row("a", Some("s"));
    row.add(used(1, 0, 0, 0));
    l.row("plain", Some("s")).add(used(1, 0, 0, 0));
    assert!(l.pending("h").is_empty(), "서버가 청하지 않은 임대");
    l.granted("a", "s", to("h"), Some(10));
    assert!(l.pending("elsewhere").is_empty());
    let sent = l.pending("h")["ag"][0].clone();
    assert_eq!((sent.lease_id.as_str(), sent.closed), ("a", false));
    l.settled(&sent, true, Some(9));
    assert!(l.pending("h").is_empty(), "바뀐 것이 없다");
    // 다 써서 멈춘 줄은 바뀐 것이 없어도 다시 묻는다(자정이 지나면 풀린다).
    l.settled(&sent, true, Some(0));
    assert_eq!(l.pending("h").len(), 1);
    // 끝난 줄은 다시 묻지 않고, 보낼 것도 없으면 지운다.
    drop(row);
    l.close("a");
    l.close("plain");
    assert!(l.pending("h").is_empty());
    assert!(l.counted().is_empty());
}

#[test]
fn a_row_the_server_does_not_know_is_not_sent_again() {
    let l = Ledger::default();
    let row = l.row("a", Some("s"));
    row.add(used(1, 0, 0, 0));
    l.granted("a", "s", to("h"), None);
    l.settled(&l.counted()[0], false, None);
    row.add(used(1, 0, 0, 0));
    assert!(l.pending("h").is_empty());
    // 새 줄은 새 번호로 센다.
    assert_ne!(row.counter_id, l.row("a", Some("t")).counter_id);
}
