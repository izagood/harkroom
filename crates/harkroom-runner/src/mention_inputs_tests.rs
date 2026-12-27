//! [`report_promise`]·[`system_inputs`] — 보고처 약속은 그 멘션의 예약 깨움에서만, 머지 승인은 그 스레드 것만.
use serde_json::json;

use super::*;
use crate::mention_scheduler::{WakeReportTo, WakeTarget};
use crate::rest::MergeApproval;
use crate::thread_model::{AxisSource, TurnModelSource};

fn target(wake: Option<TargetWake>) -> MentionTarget {
    MentionTarget {
        channel_id: "c".into(),
        thread_root_id: "root".into(),
        mention_id: "m".into(),
        mention_row: json!({}),
        bundled_rows: vec![],
        wake,
        canceled_wakes: vec![],
        started_in: None,
        team: None,
        delegation: None,
        delegation_followup: None,
        delegation_update: None,
        delegations: vec![],
        delegated_by: None,
        edited_mention: None,
        bg_round: None,
        work_id: None,
        principal_account_id: None,
        thread_called_by_others: None,
        memory_withheld: false,
        context_asker: None,
    }
}

fn scheduled(report: bool, seq: Option<i64>) -> TargetWake {
    TargetWake::Scheduled(WakeTarget {
        reason: "CI 확인".into(),
        report_to: report.then(|| WakeReportTo {
            channel_id: "c2".into(),
            thread_root_id: "r2".into(),
        }),
        scheduled_seq: seq,
        scheduled_turn_id: Some("t-prev".into()),
        watch: false,
        origin: None,
    })
}

#[test]
fn promise_only_from_this_mentions_scheduled_wake() {
    let p = report_promise(&target(Some(scheduled(true, Some(42))))).unwrap();
    assert_eq!(p.report_to.thread_root_id, "r2");
    assert_eq!((p.base_seq, p.reason.as_str()), (42, "CI 확인"));
    assert_eq!(p.scheduled_turn_id.as_deref(), Some("t-prev"));
    assert_eq!(report_promise(&target(None)), None, "깨움이 아니면 없다");
    assert_eq!(
        report_promise(&target(Some(scheduled(false, Some(42))))),
        None,
        "보고처 없음"
    );
    assert_eq!(
        report_promise(&target(Some(scheduled(true, None)))),
        None,
        "예약 seq 없으면 판정을 접는다"
    );
    assert_eq!(
        report_promise(&target(Some(TargetWake::AskClosed("x")))),
        None,
        "카드 깨움은 아니다"
    );
}

/// 부름 재설계 P3 — 보고처 있는 부름의 결말로 깬 턴도 약속을 짓는다(기준선 = 결말 글 seq, 사유 없음).
#[test]
fn promise_from_call_outcome_with_other_report_thread() {
    let call = |report_to: Value, seq: Value| MentionTarget {
        mention_row: json!({ "id": "m", "seq": seq }),
        delegation: Some(json!({ "callId": "d1", "reportTo": report_to })),
        ..target(None)
    };
    let p = report_promise(&call(
        json!({"channelId": "ctask", "threadRootId": "rtask"}),
        json!(77),
    ))
    .unwrap();
    assert_eq!(p.kind, PromiseKind::Call);
    assert_eq!(
        (
            p.report_to.channel_id.as_str(),
            p.report_to.thread_root_id.as_str()
        ),
        ("ctask", "rtask")
    );
    assert_eq!((p.base_seq, p.reason.as_str()), (77, ""));
    assert_eq!(p.scheduled_turn_id, None);
    assert_eq!(
        report_promise(&call(
            json!({"channelId": "c", "threadRootId": "root"}),
            json!(77)
        )),
        None,
        "보고처가 이 앵커면 약속이 아니다"
    );
    assert_eq!(
        report_promise(&call(json!(null), json!(77))),
        None,
        "보고처 없음"
    );
    assert_eq!(
        report_promise(&call(
            json!({"channelId": "ctask", "threadRootId": "rtask"}),
            json!(null)
        )),
        None,
        "결말 글 seq 가 없으면 판정을 접는다"
    );
    let p = report_promise(&target(Some(scheduled(true, Some(42))))).unwrap();
    assert_eq!(p.kind, PromiseKind::Wake, "예약 갈래는 그대로");
}

fn reads() -> MentionReads {
    MentionReads {
        def: json!({"instructions": "지시", "mentionPermission": "auto"}),
        guide: "가이드".into(),
        merge: MergeGrantInfo {
            repos: vec!["o/a".into()],
            approvals: vec![
                MergeApproval {
                    repo: "o/b".into(),
                    number: 7,
                    channel_id: "c".into(),
                    thread_root_id: "root".into(),
                },
                MergeApproval {
                    repo: "o/x".into(),
                    number: 9,
                    channel_id: "c".into(),
                    thread_root_id: "other".into(),
                },
            ],
        },
        api: ApiGrantInfo::default(),
        secret_create: true,
        rules: ToolRuleSets::default(),
        turn_model: TurnModel {
            model: None,
            effort: None,
            source: TurnModelSource {
                model: AxisSource::Agent,
                effort: AxisSource::Agent,
            },
        },
    }
}

#[test]
fn merge_approvals_are_this_threads_only() {
    let s = system_inputs(
        &reads(),
        &target(None),
        SystemContext {
            handle: "h".into(),
            channel_name: "task".into(),
            memory: MemoryContext::Unavailable,
            operator_bin: "/bin/op",
            harness: AgentHarness::ClaudeCode,
            command_hook: false,
            post_tool_hook: false,
            lane: false,
            lane_model: None,
            turn_budget_ms: 1_800_000,
        },
    );
    let m = s.merge.unwrap();
    assert_eq!(m.repos, vec!["o/a".to_string(), "o/b".to_string()]);
    assert_eq!(m.approved.len(), 1, "다른 스레드 승인은 싣지 않는다");
    assert_eq!(m.approved[0].repo, "o/b");
    assert_eq!(
        (s.instructions.as_str(), s.secret_create, s.read_only),
        ("지시", true, false)
    );
}

/// 명령 전체 규칙만 열리는 문장은 **lane 턴이면** 붙는다 — 모델 id 가 비어도(정본 `Boolean(deps.providerEnv) && usesXdgHome`).
#[test]
fn exact_shell_only_follows_lane_not_model_id() {
    let ctx = |harness, lane, lane_model: Option<&str>| SystemContext {
        handle: "h".into(),
        channel_name: "task".into(),
        memory: MemoryContext::Unavailable,
        operator_bin: "/bin/op",
        harness,
        command_hook: false,
        post_tool_hook: false,
        lane,
        lane_model: lane_model.map(str::to_string),
        turn_budget_ms: 1_800_000,
    };
    let exact = |c| {
        system_inputs(&reads(), &target(None), c)
            .permissions
            .unwrap()
            .exact_shell_only
    };
    assert!(
        exact(ctx(AgentHarness::Opencode, true, None)),
        "lane·모델 없음"
    );
    assert!(
        exact(ctx(AgentHarness::Opencode, true, Some("harkroom-lane/m"))),
        "lane·모델 있음"
    );
    assert!(
        !exact(ctx(AgentHarness::Opencode, false, None)),
        "기본 로그인"
    );
    assert!(
        !exact(ctx(AgentHarness::ClaudeCode, true, None)),
        "xdg 아닌 하네스"
    );
}

// ---- read_mention: 일곱 읽기를 한꺼번에 ----

use crate::link::LinkRequest;
use crate::mcp::MCP_PROTOCOL_VERSION;
use crate::rest::RunnerLink;
use harkroom_proto::p1::RunnerLinkResponse;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// 요청마다 잠깐 머무는 서버 — 동시에 걸린 요청 수의 최고값과 받은 호출 이름을 적는다.
#[derive(Default)]
struct SlowLink {
    seen: Mutex<Vec<String>>,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
    /// 정의(`/agent/config`)에 줄 상태.
    config_status: u16,
}

impl RunnerLink for &SlowLink {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(60));
        let res = match req {
            LinkRequest::Http { path, .. } => {
                let name = path.split('?').next().unwrap_or("").to_string();
                let (status, body) = match name.as_str() {
                    "/agent/config" => (
                        self.config_status,
                        json!({"instructions": "지시", "model": "m-def"}).to_string(),
                    ),
                    "/agent/thread-model" => (
                        200,
                        json!({"model": "m-thread", "effort": null,
                               "source": {"model": "thread", "effort": "agent"}})
                        .to_string(),
                    ),
                    _ => (200, "{}".to_string()),
                };
                self.seen.lock().unwrap().push(name);
                RunnerLinkResponse::HttpResponse {
                    id: "x".into(),
                    status,
                    body,
                }
            }
            LinkRequest::Mcp { payload, .. } => {
                let id = payload.get("id").cloned();
                let messages = match (payload["method"].as_str().unwrap(), id) {
                    ("notifications/initialized", None) => vec![],
                    ("initialize", Some(id)) => vec![json!({"jsonrpc":"2.0","id":id,"result":{
                        "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {},
                        "serverInfo": {"name":"s","version":"1"}}})],
                    ("tools/call", Some(id)) => {
                        let name = payload["params"]["name"].as_str().unwrap_or("").to_string();
                        self.seen.lock().unwrap().push(name);
                        vec![json!({"jsonrpc":"2.0","id":id,"result":{
                            "content":[{"type":"text","text": json!({"guide": "가이드"}).to_string()}],
                            "isError": false}})]
                    }
                    other => panic!("unexpected {other:?}"),
                };
                RunnerLinkResponse::McpResponse {
                    id: "x".into(),
                    messages,
                }
            }
        };
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        res
    }
}

impl crate::turn_attempt::LeaseNotice for SlowLink {
    fn lease_ended(&self, _cause: &str) {}
}
impl crate::mention_hooks::LeaseHandoff for SlowLink {
    fn heartbeat(&self, _cause: &str) {}
    fn lease(&self, _cause: &str, _lease_id: &str, _token: &str, _expires_at: &str, _bg: bool) {}
    fn lease_ended(&self, _cause: &str) {}
}
impl AgentLink for &SlowLink {
    type Operator = SlowLink;
    fn operator(&self) -> &SlowLink {
        self
    }
}

#[test]
fn read_mention_calls_all_seven_at_once_and_keeps_every_answer() {
    let link = SlowLink {
        config_status: 200,
        ..Default::default()
    };
    let clients = AgentClients::new(&link, "t");
    let r = read_mention(&clients, &target(None)).expect("정의를 읽었다");

    let mut seen = link.seen.lock().unwrap().clone();
    seen.sort();
    assert_eq!(
        seen,
        [
            "/agent/api-grants",
            "/agent/config",
            "/agent/merge-grants",
            "/agent/secret-create",
            "/agent/thread-model",
            "/agent/tool-allows",
            "workspace.guide",
        ],
        "일곱 읽기가 빠짐없이, 한 번씩"
    );
    // 차례로 부르면 최고값은 1 이다. 서로 겹쳐야 왕복 일곱 번이 한 번 남짓으로 줄어든다.
    assert!(
        link.peak.load(Ordering::SeqCst) >= 4,
        "동시에 걸린 요청 최고 {}",
        link.peak.load(Ordering::SeqCst)
    );
    // 답은 차례로 부를 때와 같은 칸에 들어간다 — 스레드 모델은 미리 읽은 값을 정의 값과 합친다.
    assert_eq!(r.guide, "가이드");
    assert_eq!(r.def["instructions"], "지시");
    assert_eq!(r.turn_model.model.as_deref(), Some("m-thread"));
    assert_eq!(r.turn_model.source.model, AxisSource::Thread);
}

#[test]
fn read_mention_without_a_definition_does_not_launch() {
    let link = SlowLink {
        config_status: 500,
        ..Default::default()
    };
    let clients = AgentClients::new(&link, "t");
    assert_eq!(
        read_mention(&clients, &target(None)).unwrap_err(),
        DefinitionUnreadable
    );
}

#[test]
fn bg_round_swaps_instructions_read_only_and_budget() {
    let ctx = || SystemContext {
        handle: "h".into(),
        channel_name: "sys".into(),
        memory: MemoryContext::Unavailable,
        operator_bin: "/bin/op",
        harness: AgentHarness::Codex,
        command_hook: false,
        post_tool_hook: false,
        lane: true,
        lane_model: None,
        turn_budget_ms: 1_800_000,
    };
    let mut t = target(None);
    t.bg_round = Some(crate::bg_executor::BgJob {
        id: "j1".into(),
        kind: "cleanup".into(),
        day: "2026-12-06".into(),
        input: Default::default(),
    });
    let s = system_inputs(&reads(), &t, ctx());
    assert_eq!(s.instructions, crate::bg_executor::BG_ROUND_INSTRUCTIONS);
    assert!(s.read_only);
    assert_eq!(s.turn_budget_ms, Some(15 * 60_000));
    // 보통 턴은 그대로.
    let s = system_inputs(&reads(), &target(None), ctx());
    assert_ne!(s.instructions, crate::bg_executor::BG_ROUND_INSTRUCTIONS);
    assert_eq!(s.turn_budget_ms, Some(1_800_000));
}

/// H6: 임대가 모델·effort 를 실었으면 그 축을 임대 값으로(출처 Agent — 스레드 고정이 졌다) · 같으면 출처 그대로 · 칸이 없으면
/// 지금 길 · 하네스가 바뀌고 모델이 실렸으면 그 하네스의 그 모델.
#[test]
fn lease_pick_onto_takes_lease_model_and_effort() {
    use crate::adapter::AgentHarness;
    use crate::mention_body::lease_pick_onto;
    use crate::mention_hooks::LeasePick;
    let base = || {
        let mut r = reads();
        r.def = json!({"harness": "claude-code", "model": "opus", "effort": "high"});
        r.turn_model.model = Some("opus".into());
        r.turn_model.effort = Some("high".into());
        r.turn_model.source.model = AxisSource::Thread;
        r.turn_model.source.effort = AxisSource::Thread;
        r
    };
    // 같은 하네스, 다른 모델(키 줄 모델) — 모델만 바뀌고 출처는 Agent, effort 는 그대로(Thread).
    let mut r = base();
    lease_pick_onto(
        &mut r,
        &LeasePick {
            harness: Some(AgentHarness::ClaudeCode),
            model: Some("sonnet".into()),
            effort: None,
        },
    );
    assert_eq!(r.turn_model.model.as_deref(), Some("sonnet"));
    assert_eq!(r.turn_model.source.model, AxisSource::Agent);
    assert_eq!(r.turn_model.effort.as_deref(), Some("high"));
    assert_eq!(r.turn_model.source.effort, AxisSource::Thread);
    // 같은 값이면 출처를 지킨다(스레드 고정을 서버가 그대로 돌려줌).
    let mut r = base();
    lease_pick_onto(
        &mut r,
        &LeasePick {
            harness: None,
            model: Some("opus".into()),
            effort: Some("high".into()),
        },
    );
    assert_eq!(r.turn_model.source.model, AxisSource::Thread);
    assert_eq!(r.turn_model.source.effort, AxisSource::Thread);
    // 빈 임대(옛 서버) — 그대로.
    let mut r = base();
    lease_pick_onto(&mut r, &LeasePick::default());
    assert_eq!(r.turn_model, base().turn_model);
    assert_eq!(r.def, base().def);
    // 하네스가 바뀌고 모델·effort 가 실림 — 그 하네스의 그 모델로 짓는다(옛 하네스 값은 버림).
    let mut r = base();
    lease_pick_onto(
        &mut r,
        &LeasePick {
            harness: Some(AgentHarness::Codex),
            model: Some("gpt-5".into()),
            effort: Some("medium".into()),
        },
    );
    assert_eq!(r.def["harness"], "codex");
    assert_eq!(r.turn_model.model.as_deref(), Some("gpt-5"));
    assert_eq!(r.turn_model.effort.as_deref(), Some("medium"));
    assert_eq!(r.turn_model.source.model, AxisSource::Agent);
    // 하네스가 바뀌고 모델이 없음 — 그 하네스의 기본(X5c 그대로).
    let mut r = base();
    lease_pick_onto(
        &mut r,
        &LeasePick {
            harness: Some(AgentHarness::Codex),
            ..LeasePick::default()
        },
    );
    assert_eq!((r.turn_model.model, r.turn_model.effort), (None, None));
}

/// X5c: 임대 하네스가 정의와 다르면 정의 하네스를 갈고 모델·effort 를 비운다(그 하네스의 기본) · 같거나 없으면 그대로.
#[test]
fn lease_harness_onto_swaps_harness_and_clears_model() {
    use crate::adapter::AgentHarness;
    use crate::mention_body::lease_harness_onto;
    let with_model = || {
        let mut r = reads();
        r.def = json!({"harness": "claude-code", "model": "opus", "effort": "high"});
        r.turn_model.model = Some("opus".into());
        r.turn_model.effort = Some("high".into());
        r.turn_model.source.model = AxisSource::Thread;
        r
    };
    let mut r = with_model();
    lease_harness_onto(&mut r, Some(AgentHarness::Codex));
    assert_eq!(r.def["harness"], "codex");
    assert!(r.def.get("model").is_none() && r.def.get("effort").is_none());
    assert_eq!((r.turn_model.model, r.turn_model.effort), (None, None));
    assert_eq!(r.turn_model.source.model, AxisSource::Agent);
    for h in [Some(AgentHarness::ClaudeCode), None] {
        let mut r = with_model();
        lease_harness_onto(&mut r, h);
        assert_eq!(r.def["model"], "opus");
        assert_eq!(r.turn_model.model.as_deref(), Some("opus"));
        assert_eq!(r.turn_model.source.model, AxisSource::Thread);
    }
}

/// H4: 임대 하네스가 아직 없으면 칸 답의 줄 하네스로 짓는다 · 임대 하네스가 있으면 그것이 이긴다 · 모델 축은 임대 것만.
#[test]
fn slot_harness_fills_only_a_missing_lease_harness() {
    use crate::adapter::AgentHarness;
    use crate::mention_body::with_slot_harness;
    use crate::mention_hooks::LeasePick;
    let p = with_slot_harness(LeasePick::default(), Some(AgentHarness::Codex));
    assert_eq!(p.harness, Some(AgentHarness::Codex));
    assert_eq!((p.model, p.effort), (None, None));
    let leased = LeasePick {
        harness: Some(AgentHarness::ClaudeCode),
        model: Some("opus".into()),
        effort: None,
    };
    assert_eq!(
        with_slot_harness(leased.clone(), Some(AgentHarness::Codex)),
        leased
    );
    assert_eq!(
        with_slot_harness(LeasePick::default(), None),
        LeasePick::default()
    );
}
