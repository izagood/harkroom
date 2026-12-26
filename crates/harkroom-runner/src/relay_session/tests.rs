//! 정본 `relay.test.ts` 의 세션 약속을 가짜 sink 로 본다(링크·소켓 없이).

use super::*;
use std::sync::mpsc;
use std::time::Duration;

fn ledger(handler: Option<InteractiveOpenHandler>) -> (Arc<RelaySessions>, Arc<Mutex<Vec<Value>>>) {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let l = RelaySessions::new(handler, Box::new(|_| {}));
    let s = sent.clone();
    l.set_sink(Arc::new(move |f: &Value| s.lock().unwrap().push(f.clone())));
    (l, sent)
}

fn types(sent: &Arc<Mutex<Vec<Value>>>) -> Vec<String> {
    sent.lock()
        .unwrap()
        .iter()
        .map(|f| f["type"].as_str().unwrap().to_string())
        .collect()
}

#[derive(Default)]
struct FakePty {
    written: Mutex<Vec<u8>>,
    sizes: Mutex<Vec<(u16, u16)>>,
}
impl PtyInput for FakePty {
    fn write(&self, chunk: &[u8]) {
        self.written.lock().unwrap().extend_from_slice(chunk);
    }
    fn resize(&self, cols: u16, rows: u16) {
        self.sizes.lock().unwrap().push((cols, rows));
    }
}

fn input() -> OpenSessionInput {
    OpenSessionInput {
        agent_account_id: "a1".into(),
        channel_id: "c1".into(),
        thread_root_id: Some("t1".into()),
        harness: "claude".into(),
        accepts_input: true,
        ..Default::default()
    }
}

#[test]
fn open_push_close_frames_and_announce() {
    let (l, sent) = ledger(None);
    let h = l.open_session(OpenSessionInput {
        claude_account_rank: Some(None),
        claude_pool_rank: Some(2),
        ..input()
    });
    let started = sent.lock().unwrap()[0].clone();
    assert_eq!(started["type"], "session.started");
    let s = &started["session"];
    assert_eq!(s["sessionId"], h.session_id());
    assert_eq!(s["mode"], "mention");
    assert_eq!(s["acceptsInput"], true);
    assert_eq!(s["threadRootId"], "t1");
    // null(시스템 기본)은 싣고, 모르는 풀은 생략한다.
    // 기본 로그인은 null 순번, 계정·풀 이름 칸은 없다(계정 칩 A).
    assert!(
        s["claudeAccountRank"].is_null()
            && s.as_object().unwrap().contains_key("claudeAccountRank")
    );
    assert!(!s.as_object().unwrap().contains_key("claudeAccount"));
    assert!(!s.as_object().unwrap().contains_key("claudePool"));
    assert_eq!(s["claudePoolRank"], 2);
    assert!(s["startedAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(l.announce(), vec![s.clone()]);

    h.push(b"hi");
    assert_eq!(sent.lock().unwrap()[1]["data"], B64.encode(b"hi"));
    h.close();
    h.close();
    h.push(b"late");
    assert_eq!(types(&sent), ["session.started", "output", "session.ended"]);
    assert!(l.is_empty());
}

#[test]
fn drop_closes_once() {
    let (l, sent) = ledger(None);
    {
        let h = l.open_session(input());
        h.close();
    }
    {
        let _h = l.open_session(input());
    }
    assert_eq!(
        types(&sent),
        [
            "session.started",
            "session.ended",
            "session.started",
            "session.ended"
        ]
    );
}

#[test]
fn replay_answers_only_known_sessions_with_ring() {
    let (l, sent) = ledger(None);
    let h = l.open_session(input());
    h.push(b"abc");
    h.push(b"def");
    l.on_frame(json!({"type": "replay.request", "sessionId": "nope"}));
    l.on_frame(json!({"type": "replay.request", "sessionId": h.session_id()}));
    let last = sent.lock().unwrap().last().unwrap().clone();
    assert_eq!(last["type"], "replay");
    assert_eq!(last["data"], B64.encode(b"abcdef"));
    assert_eq!(types(&sent).iter().filter(|t| *t == "replay").count(), 1);
}

#[test]
fn ring_fills_without_sink() {
    // 링크가 끊겨 있어도(sink 없음) ring 은 쌓인다 — 재접속 뒤 재생.
    let l = RelaySessions::new(None, Box::new(|_| {}));
    let h = l.open_session(input());
    h.push(b"while-down");
    let sent = Arc::new(Mutex::new(Vec::new()));
    let s = sent.clone();
    l.set_sink(Arc::new(move |f: &Value| s.lock().unwrap().push(f.clone())));
    l.on_frame(json!({"type": "replay.request", "sessionId": h.session_id()}));
    assert_eq!(sent.lock().unwrap()[0]["data"], B64.encode(b"while-down"));
}

#[test]
fn input_and_resize_dropped_before_bind_then_routed() {
    let (l, _) = ledger(None);
    let h = l.open_session(input());
    let sid = h.session_id().to_string();
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": B64.encode(b"early")}));
    l.on_frame(json!({"type": "resize", "sessionId": sid, "cols": 80, "rows": 24}));
    let pty = Arc::new(FakePty::default());
    h.bind_input(pty.clone());
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": B64.encode(b"yes\r")}));
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": "%%not-b64"}));
    l.on_frame(json!({"type": "input", "sessionId": "other", "data": B64.encode(b"x")}));
    l.on_frame(json!({"type": "resize", "sessionId": sid, "cols": 100, "rows": 30}));
    l.on_frame(json!({"type": "resize", "sessionId": sid, "cols": 0, "rows": 30}));
    l.on_frame(json!({"type": "resize", "sessionId": sid, "cols": 70000, "rows": 30}));
    assert_eq!(&*pty.written.lock().unwrap(), b"yes\r");
    assert_eq!(&*pty.sizes.lock().unwrap(), &[(100, 30)]);
    h.close();
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": B64.encode(b"after")}));
    assert_eq!(&*pty.written.lock().unwrap(), b"yes\r");
}

#[test]
fn viewer_count_cancel_and_link_down() {
    let (l, _) = ledger(None);
    let views = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (v, c) = (views.clone(), cancels.clone());
    let h = l.open_session(OpenSessionInput {
        on_viewer_count: Some(Arc::new(move |n| v.lock().unwrap().push(n))),
        on_cancel: Some(Arc::new(move |by: &str| {
            c.lock().unwrap().push(by.to_string());
            true
        })),
        ..input()
    });
    // 패닉하는 다른 세션의 콜백이 장부를 죽이지 않는다.
    let _bad = l.open_session(OpenSessionInput {
        on_viewer_count: Some(Arc::new(|_| panic!("boom"))),
        on_cancel: Some(Arc::new(|_| panic!("boom"))),
        ..input()
    });
    let sid = h.session_id().to_string();
    l.on_frame(json!({"type": "viewer.count", "sessionId": sid, "count": 2}));
    l.on_frame(json!({"type": "session.cancel", "sessionId": sid, "byHandle": "jb"}));
    l.on_frame(json!({"type": "session.cancel", "sessionId": "gone", "byHandle": "jb"}));
    l.on_link_down();
    l.cancel_sessions();
    assert_eq!(&*views.lock().unwrap(), &[2, 0]);
    assert_eq!(
        &*cancels.lock().unwrap(),
        &["jb".to_string(), "operator".to_string()]
    );
}

/// F1: `session.cancel` 은 갈고리가 종료 신호를 보냈으면 `reached: true`, 모르는 세션·보낼 프로세스가 없는 세션이면 `reached: false` 로 답한다.
/// 받은 것과 세션 시작(relay 세션 id)은 로그 줄로 남는다 — 「서버가 보냈다」와 「러너가 받았다」를 로컬 로그로 가르려고.
#[test]
fn session_cancel_acks_and_logs() {
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let lg = logs.clone();
    let l = RelaySessions::new(
        None,
        Box::new(move |line: &str| lg.lock().unwrap().push(line.to_string())),
    );
    let sent = Arc::new(Mutex::new(Vec::new()));
    let s = sent.clone();
    l.set_sink(Arc::new(move |f: &Value| s.lock().unwrap().push(f.clone())));
    let cancels = Arc::new(Mutex::new(Vec::<String>::new()));
    let c = cancels.clone();
    let h = l.open_session(OpenSessionInput {
        on_cancel: Some(Arc::new(move |by: &str| {
            c.lock().unwrap().push(by.to_string());
            true
        })),
        ..input()
    });
    // 세션은 열려 있지만 도는 프로세스가 없는 턴(띄우기 전·시도 사이) — 갈고리가 「못 보냈다」로 답한다.
    let idle = l.open_session(OpenSessionInput {
        on_cancel: Some(Arc::new(|_| false)),
        ..input()
    });
    let idle_sid = idle.session_id().to_string();
    let sid = h.session_id().to_string();
    l.on_frame(json!({"type": "session.cancel", "sessionId": sid, "byHandle": "lead"}));
    l.on_frame(json!({"type": "session.cancel", "sessionId": "gone", "byHandle": "lead"}));
    l.on_frame(json!({"type": "session.cancel", "sessionId": idle_sid, "byHandle": "lead"}));
    assert_eq!(&*cancels.lock().unwrap(), &["lead".to_string()]);
    let acks: Vec<Value> = sent
        .lock()
        .unwrap()
        .iter()
        .filter(|f| f["type"] == "session.cancel.ack")
        .cloned()
        .collect();
    assert_eq!(
        acks,
        vec![
            json!({"type": "session.cancel.ack", "sessionId": sid, "reached": true}),
            json!({"type": "session.cancel.ack", "sessionId": "gone", "reached": false}),
            json!({"type": "session.cancel.ack", "sessionId": idle_sid, "reached": false}),
        ]
    );
    let logs = logs.lock().unwrap();
    assert!(
        logs.iter()
            .any(|x| x.contains("세션 시작") && x.contains(&sid)),
        "{logs:?}"
    );
    assert!(
        logs.iter().any(|x| x.contains("session.cancel 받음")
            && x.contains(&sid)
            && x.contains("종료 신호를 보냄")),
        "{logs:?}"
    );
    assert!(
        logs.iter().any(|x| x.contains("session.cancel 받음")
            && x.contains(&idle_sid)
            && x.contains("표지만")),
        "{logs:?}"
    );
    assert!(
        logs.iter()
            .any(|x| x.contains("session.cancel 받음") && x.contains("gone") && x.contains("버림")),
        "{logs:?}"
    );
}

#[test]
fn attention_screen_is_capped_tail() {
    let (l, sent) = ledger(None);
    let h = l.open_session(input());
    let long = format!("{}끝", "가".repeat(2_000));
    h.needs_attention(&long, Some(2), Some(Some(1)));
    let f = sent.lock().unwrap().last().unwrap().clone();
    assert_eq!(f["type"], "attention.required");
    // 계정은 순번만(칩 ③) — 이름 칸은 없다.
    assert_eq!(
        (
            f["claudePoolRank"].as_u64(),
            f["claudeAccountRank"].as_u64()
        ),
        (Some(2), Some(1))
    );
    assert!(f.get("accountLabel").is_none());
    let screen = String::from_utf8(B64.decode(f["screen"].as_str().unwrap()).unwrap()).unwrap();
    assert!(screen.len() <= ATTENTION_SCREEN_MAX_BYTES);
    assert!(screen.ends_with("가끝"));
}

#[test]
fn attention_ranks_default_login_and_unknown() {
    let (l, sent) = ledger(None);
    let h = l.open_session(input());
    h.needs_attention("s", None, Some(None));
    let f = sent.lock().unwrap().last().unwrap().clone();
    assert!(f["claudeAccountRank"].is_null() && f.get("claudeAccountRank").is_some());
    assert!(f.get("claudePoolRank").is_none());
    let h2 = l.open_session(input());
    h2.needs_attention("s", None, None);
    let f2 = sent.lock().unwrap().last().unwrap().clone();
    assert!(f2.get("claudeAccountRank").is_none() && f2.get("accountLabel").is_none());
}

#[test]
fn interactive_open_without_handler_errors() {
    let (l, sent) = ledger(None);
    l.on_frame(json!({"type": "interactive.open", "requestId": "q1", "channelId": "c", "threadRootId": "t", "openedByHandle": "jb"}));
    let f = sent.lock().unwrap()[0].clone();
    assert_eq!(
        f,
        json!({"type": "interactive.error", "requestId": "q1", "message": INTERACTIVE_NOT_WIRED})
    );
}

#[test]
fn interactive_open_runs_handler_off_thread() {
    let (tx, rx) = mpsc::channel();
    let handler: InteractiveOpenHandler = Arc::new(move |req: InteractiveOpenRequest| {
        tx.send(req.clone()).unwrap();
        if req.thread_root_id == "bad" {
            Err("codex 는 인터랙티브를 지원하지 않는다".into())
        } else {
            Ok(("s9".into(), true))
        }
    });
    let (l, sent) = ledger(Some(handler));
    l.on_frame(json!({"type": "interactive.open", "requestId": "q1", "channelId": "c", "threadRootId": "t", "openedByHandle": "jb", "cols": 90, "rows": 20}));
    let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        req,
        InteractiveOpenRequest {
            channel_id: "c".into(),
            thread_root_id: "t".into(),
            opened_by_handle: "jb".into(),
            cols: Some(90),
            rows: Some(20),
        }
    );
    l.on_frame(json!({"type": "interactive.open", "requestId": "q2", "channelId": "c", "threadRootId": "bad", "openedByHandle": "jb"}));
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    for _ in 0..200 {
        if sent.lock().unwrap().len() >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut got = sent.lock().unwrap().clone();
    got.sort_by_key(|f| f["requestId"].as_str().unwrap().to_string());
    assert_eq!(
        got,
        vec![
            json!({"type": "interactive.opened", "requestId": "q1", "sessionId": "s9", "created": true}),
            json!({"type": "interactive.error", "requestId": "q2", "message": "codex 는 인터랙티브를 지원하지 않는다"}),
        ]
    );
}

#[test]
fn tail_str_respects_char_boundary() {
    assert_eq!(tail_str("abc", 5), "abc");
    assert_eq!(tail_str("가나", 4), "나");
    assert_eq!(tail_str("가나", 3), "나");
}

#[test]
fn wire_give_up_cancels_sessions_then_calls_previous_hook() {
    use crate::config::OperatorLink;
    let (l, _) = ledger(None);
    let order = Arc::new(Mutex::new(Vec::new()));
    let o1 = order.clone();
    let _h = l.open_session(OpenSessionInput {
        on_cancel: Some(Arc::new(move |by: &str| {
            o1.lock().unwrap().push(format!("cancel:{by}"));
            true
        })),
        on_viewer_count: Some(Arc::new({
            let o = order.clone();
            move |n| o.lock().unwrap().push(format!("view:{n}"))
        })),
        ..input()
    });
    let mut opts = LinkOptions::new(OperatorLink {
        socket_path: "/nonexistent".into(),
        runner_id: "r".into(),
        secret: "s".into(),
    });
    let o2 = order.clone();
    opts.on_rejected_give_up = Box::new(move || o2.lock().unwrap().push("prev-give-up".into()));
    let o3 = order.clone();
    opts.on_link_down = Box::new(move || o3.lock().unwrap().push("prev-down".into()));
    let opts = l.wire(opts);
    assert_eq!((opts.announce_sessions)().len(), 1);
    (opts.on_link_down)();
    (opts.on_rejected_give_up)();
    assert_eq!(
        &*order.lock().unwrap(),
        &["view:0", "prev-down", "cancel:operator", "prev-give-up"]
    );
}

#[test]
fn interactive_error_text_hides_paths_and_control_chars() {
    assert_eq!(
        public_error_text("codex 는 인터랙티브를 지원하지 않는다"),
        "codex 는 인터랙티브를 지원하지 않는다"
    );
    let shown = public_error_text(
        "spawn 실패: /Users/someone/secret/bin/claude (\"~/x\") \u{1b}[31m빨강\n둘째 줄",
    );
    assert!(!shown.contains("/Users"), "{shown}");
    assert!(!shown.contains("~/x"), "{shown}");
    assert!(!shown.chars().any(char::is_control), "{shown}");
    assert!(shown.contains("<경로>"), "{shown}");
    let long = "가".repeat(INTERACTIVE_ERROR_MAX_CHARS + 50);
    assert_eq!(
        public_error_text(&long).chars().count(),
        INTERACTIVE_ERROR_MAX_CHARS + 1
    );
    assert_eq!(public_error_text(" \n\t"), "인터랙티브 열기가 실패했다");
}

/// 멘션 단위 세션: 시도가 끝나면 그 시도의 입력 통로를 놓고(사이에 온 입력은 버림), 다음 시도의 통로로만 간다.
#[test]
fn unbind_input_between_attempts() {
    let (l, _sent) = ledger(None);
    let h = l.open_session(input());
    let sid = h.session_id().to_string();
    let a1 = Arc::new(FakePty::default());
    h.bind_input(a1.clone());
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": B64.encode(b"one")}));
    h.unbind_input();
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": B64.encode(b"between")}));
    let a2 = Arc::new(FakePty::default());
    h.bind_input(a2.clone());
    l.on_frame(json!({"type": "input", "sessionId": sid, "data": B64.encode(b"two")}));
    assert_eq!(*a1.written.lock().unwrap(), b"one");
    assert_eq!(*a2.written.lock().unwrap(), b"two");
}

/// 계정 칩은 시도마다 고쳐 같은 세션 id 로 다시 알린다(순번만, 이름 없음).
#[test]
fn restate_account_resends_started_with_new_rank() {
    let (l, sent) = ledger(None);
    let h = l.open_session(OpenSessionInput {
        claude_account_rank: Some(Some(1)),
        claude_pool_rank: Some(1),
        ..input()
    });
    h.restate_account(Some(Some(2)), None);
    let frames = sent.lock().unwrap().clone();
    let last = frames.last().unwrap();
    assert_eq!(last["type"], "session.started");
    assert_eq!(last["session"]["sessionId"], h.session_id());
    assert_eq!(last["session"]["claudeAccountRank"], 2);
    assert!(last["session"].get("claudePoolRank").is_none());
    assert_eq!(
        l.announce()[0]["claudeAccountRank"],
        2,
        "재접속 알림도 새 값"
    );
    h.close();
    h.restate_account(Some(None), None);
    assert_eq!(
        sent.lock().unwrap().last().unwrap()["type"],
        "session.ended"
    );
}

#[test]
fn accepts_input_restated_from_plan_only_on_change() {
    // security 후속: 첫 값(참)은 계획 전 값이다 — 시도의 계획이 stdin 파일을 쓰면 거짓으로 고쳐 알리고(announce 도),
    // 같은 값이면 다시 보내지 않는다.
    let (l, sent) = ledger(None);
    let h = l.open_session(input());
    h.restate_accepts_input(crate::pty::accepts_pty_input(None::<&str>));
    assert_eq!(types(&sent), ["session.started"]);
    h.restate_accepts_input(crate::pty::accepts_pty_input(Some("/tmp/prompt")));
    assert_eq!(types(&sent), ["session.started", "session.started"]);
    assert_eq!(sent.lock().unwrap()[1]["session"]["acceptsInput"], false);
    assert_eq!(l.announce()[0]["acceptsInput"], false);
    h.restate_accepts_input(false);
    assert_eq!(types(&sent).len(), 2);
    h.close();
    h.restate_accepts_input(true);
    assert_eq!(
        types(&sent),
        ["session.started", "session.started", "session.ended"]
    );
}

/// P2a C — 작업 턴은 세션 정보에 `workId` 를 싣는다([중단] 뒤 서버 settle 이 그 작업 범위로만 정리한다).
/// 작업이 없거나 빈 값이면 칸 자체가 없다(꺼짐 = 옛 세션 정보와 같다). 재알림(restate)도 같은 정보를 쓴다.
#[test]
fn session_info_carries_work_id_only_for_work_turns() {
    let (l, sent) = ledger(None);
    let _a = l.open_session(OpenSessionInput {
        work_id: Some("w1".into()),
        ..input()
    });
    let _b = l.open_session(input());
    let _c = l.open_session(OpenSessionInput {
        work_id: Some(String::new()),
        ..input()
    });
    let frames = sent.lock().unwrap().clone();
    assert_eq!(frames[0]["session"]["workId"], "w1");
    for f in &frames[1..3] {
        assert!(!f["session"].as_object().unwrap().contains_key("workId"));
    }
    let announced = l.announce();
    let with_work: Vec<_> = announced
        .iter()
        .filter(|s| s.get("workId").is_some())
        .collect();
    assert_eq!(with_work.len(), 1);
    assert_eq!(with_work[0]["workId"], "w1");
}

/// 멘션 턴은 띄운 글의 id 를 `causeMessageId` 로 싣는다(서버가 세션과 턴 임대를 잇는 값). 재접속 알림에도 같은 값이 남고,
/// 없거나 빈 값이면 칸 자체가 없다.
#[test]
fn session_info_carries_the_cause_message_only_when_given() {
    let (l, sent) = ledger(None);
    let _a = l.open_session(OpenSessionInput {
        cause_message_id: Some("m1".into()),
        ..input()
    });
    let _b = l.open_session(input());
    let _c = l.open_session(OpenSessionInput {
        cause_message_id: Some(String::new()),
        ..input()
    });
    let frames = sent.lock().unwrap().clone();
    assert_eq!(frames[0]["session"]["causeMessageId"], "m1");
    for f in &frames[1..3] {
        assert!(f["session"].get("causeMessageId").is_none());
    }
    let announced = l.announce();
    let with: Vec<_> = announced
        .iter()
        .filter_map(|s| s.get("causeMessageId"))
        .collect();
    assert_eq!(with, ["m1"]);
}
