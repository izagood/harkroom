//! 가짜 링크로 MCP 절반을 본다 — 링크에 실리는 JSON-RPC 와 답 해석이 정본(`harkroom.ts`)과 같은지.
use super::*;
use std::collections::VecDeque;

/// 도구 결과 하나: `Ok(text)` 는 text 결과, `Err((status, msg))` 는 링크의 `mcp.error`.
type Reply = Result<String, (u16, String)>;

#[derive(Default)]
struct Fake {
    sent: Mutex<Vec<Value>>,
    tool_replies: Mutex<VecDeque<Reply>>,
    /// tools/call 의 JSON-RPC 오류(SDK McpError 로 오는 것).
    rpc_error: Mutex<Option<(i64, String)>>,
    is_error: Mutex<bool>,
}

impl Fake {
    fn with(replies: Vec<Reply>) -> Self {
        let f = Fake::default();
        *f.tool_replies.lock().unwrap() = replies.into();
        f
    }
    fn tool_calls(&self) -> Vec<Value> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["method"] == "tools/call")
            .map(|m| m["params"].clone())
            .collect()
    }
    fn methods(&self) -> Vec<String> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|m| m["method"].as_str().unwrap().to_string())
            .collect()
    }
}

impl RunnerLink for &Fake {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let LinkRequest::Mcp { payload, .. } = req else {
            panic!("http")
        };
        self.sent.lock().unwrap().push(payload.clone());
        let id = payload.get("id").cloned();
        let method = payload["method"].as_str().unwrap();
        let messages = match (method, id) {
            ("notifications/initialized", None) => vec![],
            ("initialize", Some(id)) => vec![json!({"jsonrpc":"2.0","id":id,"result":{
                "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {}, "serverInfo": {"name":"s","version":"1"}}})],
            ("tools/call", Some(id)) => {
                if let Some((code, msg)) = self.rpc_error.lock().unwrap().take() {
                    vec![json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})]
                } else {
                    match self.tool_replies.lock().unwrap().pop_front() {
                        Some(Ok(text)) => {
                            let is_error = *self.is_error.lock().unwrap();
                            vec![json!({"jsonrpc":"2.0","id":id,"result":{
                                "content":[{"type":"text","text":text}], "isError": is_error}})]
                        }
                        Some(Err((status, message))) => {
                            return RunnerLinkResponse::McpError {
                                id: "x".into(),
                                status,
                                message,
                            };
                        }
                        None => panic!("no reply for {payload}"),
                    }
                }
            }
            other => panic!("unexpected {other:?}"),
        };
        RunnerLinkResponse::McpResponse {
            id: "x".into(),
            messages,
        }
    }
}

fn ok(v: Value) -> Reply {
    Ok(v.to_string())
}

#[test]
fn initializes_once_then_calls_and_reset_reinitializes() {
    let f = Fake::with(vec![
        ok(json!({"id":"a1","handle":"h"})),
        ok(json!({"channels":[{"id":"c","name":"n"},{"bad":1}]})),
        ok(json!({"id":"a1","handle":"h2"})),
    ]);
    let c = HarkroomMcpClient::new(&f, "0.4.1");
    assert_eq!(c.me().unwrap(), ("a1".into(), "h".into()));
    assert_eq!(c.channels().unwrap(), vec![("c".into(), "n".into())]);
    c.reset();
    c.me().unwrap();
    assert_eq!(
        f.methods(),
        [
            "initialize",
            "notifications/initialized",
            "tools/call",
            "tools/call",
            "initialize",
            "notifications/initialized",
            "tools/call"
        ]
    );
    let init = &f.sent.lock().unwrap()[0];
    assert_eq!(init["params"]["protocolVersion"], MCP_PROTOCOL_VERSION);
    assert_eq!(init["params"]["clientInfo"]["name"], MCP_CLIENT_NAME);
    assert_eq!(init["params"]["clientInfo"]["version"], "0.4.1");
}

#[test]
fn transport_status_is_kept_and_zero_is_not_credential() {
    let f = Fake::with(vec![
        Err((401, "unauthorized".into())),
        Err((0, "operator link down".into())),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    let e = c.me().unwrap_err();
    assert_eq!(e.status, Some(401));
    assert!(e.is_credential());
    let e = c.me().unwrap_err();
    assert_eq!(e.status, None);
    assert!(!e.is_credential());
}

#[test]
fn tool_errors_and_validation_text() {
    let f = Fake::with(vec![
        ok(json!({"error":{"code":"forbidden","message":"no"}})),
        Ok("MCP error -32602: Invalid arguments".into()),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    let e = c.post("c", "b", None).unwrap_err();
    assert_eq!(e.message, "message.post: forbidden no");
    *f.is_error.lock().unwrap() = true;
    let e = c.post("c", "b", None).unwrap_err();
    assert_eq!(
        e.message,
        "message.post: MCP error -32602: Invalid arguments"
    );
}

#[test]
fn notice_falls_back_only_for_unknown_tool() {
    let f = Fake::default();
    let c = HarkroomMcpClient::new(&f, "v");
    // 옛 서버: 도구가 없다 → 일반 글.
    *f.rpc_error.lock().unwrap() = Some((-32602, "Tool message.notice not found".into()));
    f.tool_replies
        .lock()
        .unwrap()
        .push_back(ok(json!({"message":{"seq":7}})));
    let seq = c
        .notice("c", Some("r"), &json!({"key":"k","n":1}), "옛 본문")
        .unwrap();
    assert_eq!(seq, 7);
    let calls = f.tool_calls();
    assert_eq!(calls[0]["name"], "message.notice");
    assert_eq!(
        calls[0]["arguments"],
        json!({"channelId":"c","threadRootId":"r","key":"k","n":1})
    );
    assert_eq!(calls[1]["name"], "message.post");
    assert_eq!(calls[1]["arguments"]["body"], "옛 본문");
    // 다른 도구 이름의 -32602 는 물러나지 않는다.
    *f.rpc_error.lock().unwrap() = Some((-32602, "Tool message.post not found".into()));
    assert!(c.notice("c", None, &json!({"key":"k"}), "x").is_err());
}

#[test]
fn poll_inbox_args_and_shape() {
    let f = Fake::with(vec![
        ok(json!({"entries":[],"messages":[],"stopRequestedAt":null})),
        ok(json!({"entries":[]})),
    ]);
    let c = HarkroomMcpClient::new(&f, "0.4.9");
    let lease = PollLease {
        runner_id: "r1".into(),
        holding: vec![3],
    };
    c.poll_inbox(25_000, Some(&lease)).unwrap();
    assert_eq!(
        f.tool_calls()[0]["arguments"],
        json!({"timeoutMs":25000,"version":"0.4.9","inboxReasons":["delegation_update","call_update"],
               "lease":{"runnerId":"r1","holding":[3]}})
    );
    assert!(c.poll_inbox(1, None).is_err());
    assert!(
        !f.tool_calls()[1]["arguments"]
            .as_object()
            .unwrap()
            .contains_key("lease")
    );
}

#[test]
fn fail_carries_only_present_fields() {
    let f = Fake::with(vec![ok(json!({"message":{"seq":9}}))]);
    let c = HarkroomMcpClient::new(&f, "v");
    let opts = FailOpts {
        retryable: true,
        code: Some("account_gate".into()),
        mention_id: Some("m".into()),
        what: Some(String::new()),
        claude_pool_rank: Some(2),
        claude_account_rank: Some(1),
        ..Default::default()
    };
    assert_eq!(c.fail("c", "b", Some("r"), &opts).unwrap(), 9);
    assert_eq!(
        f.tool_calls()[0]["arguments"],
        json!({"channelId":"c","body":"b","retryable":true,"threadRootId":"r","code":"account_gate","mentionId":"m",
               "claudePoolRank":2,"claudeAccountRank":1})
    );
}

/// 429 로 접은 부름은 글 대신 대기 줄이 섰다는 답을 받는다. 서버의 거절은 오류다 — 러너가 읽음 처리하지 않는다.
#[test]
fn fail_takes_a_waiting_answer_and_a_refusal_is_an_error() {
    let f = Fake::with(vec![
        ok(json!({"waiting":true,"already":false})),
        ok(json!({"error":{"code":"wait_off","message":"quota wait is off"}})),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    let opts = FailOpts {
        retryable: true,
        code: Some("rate_limited".into()),
        ..Default::default()
    };
    assert!(c.fail("c", "b", Some("r"), &opts).is_ok());
    assert!(c.fail("c", "b", Some("r"), &opts).is_err());
}

#[test]
fn fail_carries_wait_until_when_present() {
    let f = Fake::with(vec![
        ok(json!({"message":{"seq":9}})),
        ok(json!({"message":{"seq":10}})),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    let opts = FailOpts {
        retryable: true,
        wait_until: Some("2026-09-28T19:00:00Z".into()),
        ..Default::default()
    };
    c.fail("c", "b", None, &opts).unwrap();
    assert_eq!(
        f.tool_calls()[0]["arguments"],
        json!({"channelId":"c","body":"b","retryable":true,"waitUntil":"2026-09-28T19:00:00Z"})
    );
    // 「이유는 전부 한도」는 참일 때만 싣는다.
    let opts = FailOpts {
        retryable: true,
        wait_until: Some("2026-09-28T19:00:00Z".into()),
        wait_only: true,
        ..Default::default()
    };
    c.fail("c", "b", None, &opts).unwrap();
    assert_eq!(
        f.tool_calls()[1]["arguments"],
        json!({"channelId":"c","body":"b","retryable":true,"waitUntil":"2026-09-28T19:00:00Z","waitOnly":true})
    );
}

#[test]
fn memory_and_reads() {
    let f = Fake::with(vec![
        ok(json!({"slugs":["mem/a","core"]})),
        ok(json!({"value":"CORE"})),
        ok(json!({"slugs":["mem/b"]})),
        ok(json!({"hits":[{"slug":"x"}],"terms":["t"]})),
        ok(json!({"messages":[{"seq":1}]})),
        ok(json!({"read":2})),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    assert_eq!(
        c.read_memory().unwrap(),
        (Some("CORE".into()), vec!["mem/a".to_string()])
    );
    assert_eq!(c.read_memory().unwrap(), (None, vec!["mem/b".to_string()]));
    let ex: Vec<String> = (0..250).map(|i| format!("s{i}")).collect();
    let r = c.search_memory("q", 2, &ex, Some(2), Some("f")).unwrap();
    assert_eq!(r, json!({"hits":[{"slug":"x"}],"terms":["t"]}));
    let a = &f.tool_calls()[3]["arguments"];
    assert_eq!(a["exclude"].as_array().unwrap().len(), 200);
    assert_eq!(a["exclude"][0], "s50");
    assert_eq!(c.read_thread("c", Some("r"), Some(5), 30).unwrap().len(), 1);
    assert_eq!(
        f.tool_calls()[4]["arguments"],
        json!({"channelId":"c","limit":30,"threadRootId":"r","since":5})
    );
    assert_eq!(c.mark_read(&[]).unwrap(), 0);
    assert_eq!(c.mark_read(&[1, 2]).unwrap(), 2);
    assert_eq!(f.tool_calls().len(), 6);
    c.record_recall(&[], "t").unwrap();
    assert_eq!(f.tool_calls().len(), 6);
}

#[test]
fn record_recall_sends_turn_and_trigger() {
    let f = Fake::with(vec![ok(json!({"ok": true}))]);
    let c = HarkroomMcpClient::new(&f, "v");
    let keys: Vec<String> = (0..6).map(|i| format!("mem/a{i}")).collect();
    c.record_recall(&keys, "turn-1").unwrap();
    let calls = f.tool_calls();
    assert_eq!(calls[0]["name"], "memory.recalled");
    assert_eq!(
        calls[0]["arguments"],
        json!({"slugs": &keys[..5], "turnId": "turn-1", "trigger": "turn_start"})
    );
}

#[test]
fn note_plan_bg_shapes() {
    let f = Fake::with(vec![
        ok(json!({"note":{"body":"b","updatedAt":"t","flagged":{}}})),
        ok(json!({"note":{"body":1}})),
        ok(json!({"plan":null})),
        ok(json!({"plan":{"doc":{"groups":[]}}})),
        ok(json!({"job":{"id":"j","kind":"k","input":"bad"}})),
        ok(json!({"job":{"kind":"k"}})),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    assert_eq!(
        c.read_thread_note("r", Some("c1")).unwrap(),
        Some(ThreadNote {
            body: "b".into(),
            updated_at: "t".into(),
            flagged: Some("flagged".into()),
            reference: false,
        })
    );
    assert_eq!(c.read_thread_note("r", Some("c1")).unwrap(), None);
    assert_eq!(c.read_thread_plan("r", Some("c1")).unwrap(), None);
    assert!(c.read_thread_plan("r", Some("c1")).is_err());
    let j = c.claim_bg().unwrap().unwrap();
    assert_eq!((j.day.as_str(), j.input.clone()), ("", json!({})));
    assert_eq!(c.claim_bg().unwrap(), None);
}

/// 서버의 `message.read` 를 흉내 내는 가짜 — since 뒤 오래된 순으로 limit 줄, `turnId` 를 알면(새 서버) 「작성자 = 부른 계정,
/// `meta.turnId` = 그 턴」으로 거른다. 옛 서버는 `turnId` 를 버린다(zod strip).
struct ThreadServer {
    rows: Vec<Value>,
    me: &'static str,
    knows_turn: bool,
    sent: Mutex<Vec<Value>>,
}

impl RunnerLink for &ThreadServer {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let LinkRequest::Mcp { payload, .. } = req else {
            panic!("http")
        };
        let id = payload.get("id").cloned();
        let messages = match (payload["method"].as_str().unwrap(), id) {
            ("notifications/initialized", None) => vec![],
            ("initialize", Some(id)) => vec![json!({"jsonrpc":"2.0","id":id,"result":{
                "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {}, "serverInfo": {"name":"s","version":"1"}}})],
            ("tools/call", Some(id)) => {
                let a = payload["params"]["arguments"].clone();
                self.sent.lock().unwrap().push(a.clone());
                let since = a["since"].as_i64().unwrap_or(0);
                let limit = a["limit"].as_u64().unwrap() as usize;
                let turn = a["turnId"].as_str().filter(|_| self.knows_turn);
                let page: Vec<Value> = self
                    .rows
                    .iter()
                    .filter(|m| m["seq"].as_i64().unwrap() > since)
                    .filter(|m| {
                        turn.is_none_or(|t| m["authorId"] == self.me && m["meta"]["turnId"] == t)
                    })
                    .take(limit)
                    .cloned()
                    .collect();
                let text = json!({ "messages": page }).to_string();
                vec![json!({"jsonrpc":"2.0","id":id,"result":{
                    "content":[{"type":"text","text":text}], "isError": false}})]
            }
            other => panic!("unexpected {other:?}"),
        };
        RunnerLinkResponse::McpResponse {
            id: "x".into(),
            messages,
        }
    }
}

/// 실측 꼴(2026-12-04 응답 시험): 턴 시작 뒤 남 32명이 먼저 답하고 내 답이 33번째 줄이었다. 스레드 첫 쪽(30줄)만 읽던 턴 뒤 확인은
/// 그 글을 못 보고 침묵 턴으로 판정해 대리 글을 한 번 더 올렸다.
fn crowded_thread() -> Vec<Value> {
    let mut rows: Vec<Value> = (1..=32)
        .map(|i| {
            json!({"id": format!("o{i}"), "seq": 100 + i, "channelId": "c", "threadRootId": "r",
                "authorId": format!("other-{i}"), "kind": "text", "meta": {"turnId": format!("t-other-{i}")}})
        })
        .collect();
    rows.push(
        json!({"id": "mine", "seq": 133, "channelId": "c", "threadRootId": "r",
        "authorId": "me", "kind": "text", "meta": {"turnId": "turn-me"}}),
    );
    rows
}

#[test]
fn turn_posts_see_the_33rd_row_of_a_crowded_thread() {
    use crate::turn_posts::count_own_posts_since;
    let thread_page = crate::turn_prepare_io::THREAD_PAGE;
    for knows_turn in [true, false] {
        let s = ThreadServer {
            rows: crowded_thread(),
            me: "me",
            knows_turn,
            sent: Mutex::default(),
        };
        let c = HarkroomMcpClient::new(&s, "v");
        let rows = c
            .read_turn_posts("c", Some("r"), 100, "turn-me", thread_page)
            .unwrap();
        assert_eq!(
            count_own_posts_since(&rows, "me", 100, Some("turn-me")),
            1,
            "knows_turn={knows_turn}"
        );
        assert_eq!(
            s.sent.lock().unwrap()[0],
            json!({"channelId":"c","threadRootId":"r","since":100,"limit":TURN_POSTS_LIMIT,"turnId":"turn-me"})
        );
        // 옛 길(스레드 첫 쪽)은 같은 스레드에서 내 글을 못 본다 — 이 시험이 막는 사고 그대로.
        let old = c
            .read_thread("c", Some("r"), Some(100), thread_page)
            .unwrap();
        assert_eq!(count_own_posts_since(&old, "me", 100, Some("turn-me")), 0);
    }
}

#[test]
fn turn_posts_fall_back_to_the_thread_page_without_a_turn_id() {
    let s = ThreadServer {
        rows: crowded_thread(),
        me: "me",
        knows_turn: true,
        sent: Mutex::default(),
    };
    let c = HarkroomMcpClient::new(&s, "v");
    c.read_turn_posts("c", Some("r"), 100, "", 30).unwrap();
    assert_eq!(
        s.sent.lock().unwrap()[0],
        json!({"channelId":"c","threadRootId":"r","since":100,"limit":30})
    );
}

#[test]
fn fail_message_returns_posted_id_for_gate_resolved_mark() {
    let f = Fake::with(vec![
        ok(json!({"message":{"seq":9,"id":"m-9"}})),
        ok(json!({"message":{"seq":10}})),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    let o = FailOpts::default();
    assert_eq!(
        c.fail_message("c", "b", Some("r"), &o).unwrap(),
        (9, Some("m-9".to_string()))
    );
    // id 가 없는 응답(옛 모양)은 seq 만 — 해소 표시는 달지 않는다.
    assert_eq!(c.fail_message("c", "b", None, &o).unwrap(), (10, None));
}

/// s20 TC12b — `turn.context` 답을 층별로 나눈다. `chars` 는 UTF-16 길이(그림 글자는 2), 층 사이는 빈 줄 하나.
/// 길이·구분이 틀리거나 남는 글자가 있으면 `None`(부르는 쪽이 로컬 조립으로 떨어진다).
#[test]
fn turn_context_splits_layers_by_utf16_length() {
    let note = "<thread-note>\n메모 😀 끝\n</thread-note>";
    let plan = "<thread-plan>\n계획\n</thread-plan>";
    let u = |t: &str| t.encode_utf16().count();
    let v = json!({"doc": format!("{note}\n\n{plan}"), "layers": [
        {"name": "thread-note", "chars": u(note)},
        {"name": "thread-plan", "chars": u(plan)},
    ]});
    let got = split_turn_context(&v).unwrap();
    assert_eq!(
        got,
        vec![
            TurnContextLayer {
                name: "thread-note".into(),
                text: note.into()
            },
            TurnContextLayer {
                name: "thread-plan".into(),
                text: plan.into()
            },
        ]
    );
    // 층이 없으면 빈 목록.
    assert_eq!(
        split_turn_context(&json!({"doc": "", "layers": []})),
        Some(vec![])
    );
    // 길이가 한 글자 모자람 → 구분이 어긋난다. 남는 글자. 그림 글자 반쪽에서 끊김. 모양 틀림.
    let short = json!({"doc": format!("{note}\n\n{plan}"), "layers": [
        {"name": "thread-note", "chars": u(note) - 1},
        {"name": "thread-plan", "chars": u(plan)},
    ]});
    assert_eq!(split_turn_context(&short), None);
    let extra =
        json!({"doc": format!("{note}X"), "layers": [{"name": "thread-note", "chars": u(note)}]});
    assert_eq!(split_turn_context(&extra), None);
    let half = json!({"doc": "😀", "layers": [{"name": "a", "chars": 1}]});
    assert_eq!(split_turn_context(&half), None);
    assert_eq!(split_turn_context(&json!({"doc": "x"})), None);
}

/// 옛 서버의 거절(`unsupported_call`)은 오류로 올라온다 — 부르는 쪽이 로컬 조립으로 떨어질 근거.
#[test]
fn turn_context_call_and_old_server_refusal() {
    let f = Fake::with(vec![
        ok(
            json!({"doc": "<thread-note>\nx\n</thread-note>", "layers": [{"name": "thread-note", "chars": 30}]}),
        ),
        ok(json!({"error": {"code": "unsupported_call", "message": "no"}})),
    ]);
    let c = HarkroomMcpClient::new(&f, "v");
    let l = c.read_turn_context("r", Some("c1")).unwrap();
    assert_eq!(l[0].name, "thread-note");
    let e = c.read_turn_context("r", Some("c1")).unwrap_err();
    assert!(e.message.contains("unsupported_call"), "{}", e.message);
    let calls = f.tool_calls();
    assert_eq!(calls[0]["name"], "turn.context");
    assert_eq!(calls[0]["arguments"], json!({"threadRootId": "r"}));
}

/// s23 TC9 — 서버 `work-facts` 층을 글자 그대로 받는다(골든 `fixtures/turn-context-doc/work-facts.json` 의 서버 출력), 없으면 빈 목록.
#[test]
fn work_facts_layer_is_taken_verbatim() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../fixtures/turn-context-doc/work-facts.json"
    ))
    .unwrap();
    let facts = cases.iter().find_map(|c| c["expected"].as_str()).unwrap();
    let note = "<thread-note>\nx\n</thread-note>";
    let u = |s: &str| s.encode_utf16().count();
    let v = json!({"doc": format!("{note}\n\n{facts}"), "layers": [
        {"name": "thread-note", "chars": u(note)}, {"name": "work-facts", "chars": u(facts)}]});
    let layers = split_turn_context(&v).unwrap();
    assert_eq!(work_facts_lines(&layers).join("\n"), facts);
    assert!(work_facts_lines(&layers[..1]).is_empty());
    let odd = vec![TurnContextLayer {
        name: "work-facts".into(),
        text: "<human-words>\nx".into(),
    }];
    assert!(work_facts_lines(&odd).is_empty());
}

/// s41 TC11 — 서버 `parent-plan` 층을 글자 그대로 받는다. 없거나 블록 꼴이 아니면 빈 목록(로컬 조립 없음).
#[test]
fn parent_plan_layer_is_taken_verbatim() {
    let parent = "<parent-plan>\n부모 목표: x\n▶ g2 하위\n</parent-plan>";
    let facts = "<work-facts>\ny\n</work-facts>";
    let u = |s: &str| s.encode_utf16().count();
    let v = json!({"doc": format!("{parent}\n\n{facts}"), "layers": [
        {"name": "parent-plan", "chars": u(parent)}, {"name": "work-facts", "chars": u(facts)}]});
    let layers = split_turn_context(&v).unwrap();
    assert_eq!(parent_plan_lines(&layers).join("\n"), parent);
    assert_eq!(work_facts_lines(&layers).join("\n"), facts);
    assert!(parent_plan_lines(&layers[1..]).is_empty());
    let odd = vec![TurnContextLayer {
        name: "parent-plan".into(),
        text: "<work-facts>\nx\n</work-facts>".into(),
    }];
    assert!(parent_plan_lines(&odd).is_empty());
}
