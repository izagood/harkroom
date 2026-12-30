//! [`run_body`] — 멘션마다 스레드 안에서 그 멘션의 재료(읽기·지시문 입력·`CallInputs`)를 새로 지어 섞이지 않는지(security L2 ④),
//! 정의를 못 읽으면 띄우지 않고 장부·임대·자리·턴 끝을 한 번 놓는지.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use harkroom_proto::p1::RunnerLinkResponse;
use serde_json::json;

use super::*;
use crate::adapter::{AgentHarness, MentionPermission};
use crate::link::LinkRequest;
use crate::mcp::MCP_PROTOCOL_VERSION;
use crate::memory_pin::MemoryContext;
use crate::mention_admit::ThreadClaimHandle;
use crate::mention_admit_deps::{MentionLauncher, ThreadLauncher};
use crate::mention_call::{AfterData, BaseInputs, BundleParts, OwnedAfterInputs};
use crate::mention_hooks::LeaseHandoff;
use crate::mention_parts::MentionParts;
use crate::mention_sched::SchedEvent;
use crate::mention_watch::MentionWatchInputs;
use crate::pty_turn::{PromptHooks, PtyTurnOptions};
use crate::rest::RunnerLink;
use crate::session_store::SessionStore;
use crate::turn_attempt::LeaseNotice;
use crate::turn_command::TurnCommandOptions;
use crate::turn_end::EndConfig;
use crate::turn_notice::NudgeCaller;
use crate::turn_preset::TurnMode;
use crate::turn_success::{AfterTurnPlan, SilentPath};

/// 에이전트 링크 — 정의(`/agent/config`)는 `def_ok` 일 때만 읽힌다. 스레드 읽기는 오류(준비 실패 → 정상 끝).
struct Link {
    def_ok: AtomicBool,
    /// 임대가 실을 모델(없으면 칸 없음).
    lease_model: Option<&'static str>,
    /// 턴 임대를 청한 수.
    leases: AtomicU32,
    /// 오퍼레이터에 간 임대 끝 알림 수.
    lease_ends: AtomicU32,
    /// 정의를 읽을 때마다 부른다(시험이 그 순간에 끼어든다).
    on_config: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// 부른 MCP 도구 이름.
    tools: Mutex<Vec<String>>,
}

fn link(def_ok: bool) -> &'static Link {
    link_with(def_ok, None)
}

fn link_with(def_ok: bool, lease_model: Option<&'static str>) -> &'static Link {
    Box::leak(Box::new(Link {
        def_ok: AtomicBool::new(def_ok),
        lease_model,
        leases: AtomicU32::new(0),
        lease_ends: AtomicU32::new(0),
        on_config: std::sync::OnceLock::new(),
        tools: Mutex::default(),
    }))
}

impl RunnerLink for &'static Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        match req {
            LinkRequest::Http { path, .. } => {
                if let ("/agent/config", Some(f)) = (path.as_str(), self.on_config.get()) {
                    f();
                }
                let (status, body) = match path.as_str() {
                    "/agent/config" if !self.def_ok.load(Ordering::SeqCst) => (500, json!({})),
                    "/agent/config" => (200, json!({"instructions": "지시"})),
                    // 두 스레드의 머지 승인 — 지시문 입력에는 그 멘션 스레드 것만 실려야 한다.
                    "/agent/merge-grants" => (
                        200,
                        json!({"repos": [], "approvals": [
                            {"repo": "o/r", "number": 1, "channelId": "c", "threadRootId": "t1"},
                            {"repo": "o/r", "number": 2, "channelId": "c", "threadRootId": "t2"},
                        ]}),
                    ),
                    "/agent/turn-leases" => {
                        self.leases.fetch_add(1, Ordering::SeqCst);
                        let mut lease =
                            json!({"id": "L", "token": "TOK", "expiresAt": "2099-01-01T00:00:00Z"});
                        if let Some(m) = self.lease_model {
                            lease["model"] = json!(m);
                        }
                        (200, json!({ "lease": lease }))
                    }
                    _ => (200, json!({})),
                };
                RunnerLinkResponse::HttpResponse {
                    id: "x".into(),
                    status,
                    body: body.to_string(),
                }
            }
            LinkRequest::Mcp { payload, .. } => {
                let id = payload.get("id").cloned();
                let messages = match (payload["method"].as_str().unwrap(), id) {
                    ("notifications/initialized", None) => vec![],
                    ("initialize", Some(id)) => vec![json!({"jsonrpc":"2.0","id":id,"result":{
                        "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {}, "serverInfo": {"name":"s","version":"1"}}})],
                    ("tools/call", Some(id)) => {
                        let name = payload["params"]["name"].as_str().unwrap_or("");
                        self.tools.lock().unwrap().push(name.to_string());
                        if name == "message.read" {
                            vec![json!({"jsonrpc":"2.0","id":id,"result":{
                                "content":[{"type":"text","text":"SERVER_ERROR"}], "isError": true}})]
                        } else {
                            vec![json!({"jsonrpc":"2.0","id":id,"result":{
                                "content":[{"type":"text","text": json!({"message": {"seq": 1}, "read": 1}).to_string()}], "isError": false}})]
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
    }
}

impl LeaseNotice for Link {
    fn lease_ended(&self, _c: &str) {}
}
impl LeaseHandoff for Link {
    fn heartbeat(&self, _c: &str) {}
    fn lease(&self, _c: &str, _l: &str, _t: &str, _e: &str, _bg: bool) {}
    fn lease_ended(&self, _c: &str) {
        self.lease_ends.fetch_add(1, Ordering::SeqCst);
    }
}
impl AgentLink for &'static Link {
    type Operator = Link;
    fn operator(&self) -> &Link {
        self
    }
}

#[derive(Default)]
struct Sink;
impl PromptHooks for Sink {}
impl PtyTurnSink for Sink {}

fn no_report(_s: &[String], _t: i64) {}
fn quiet(_l: &str) {}

/// 받은 재료를 적는 짓개. 적는 값: (지은 자리, 멘션 id, 그 지시문 입력의 승인 PR 번호).
struct Maker {
    root: PathBuf,
    state: PathBuf,
    store: SessionStore,
    env: BTreeMap<String, String>,
    seen: Mutex<Vec<(&'static str, String, Vec<u64>)>>,
    /// 짓개에 닿은 대상의 작업 id(P2a C).
    works: Mutex<Vec<Option<String>>>,
    /// 짓개가 패닉할 자리(시험).
    panic_at: Option<&'static str>,
    /// 짓는 자리마다 부른다(시험이 그 순간의 장부를 본다). 받는 값은 지은 모델.
    on_build: Option<OnBuild>,
    /// 지은 모델을 임대와 견주게 싣는가 — `Some(false)` 면 늘 다른 모델로 지었다고 적는다.
    built: Option<bool>,
}

type OnBuild = Box<dyn Fn(Option<&str>) + Send + Sync>;

impl Drop for Maker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn maker(tag: &str) -> Maker {
    let root = std::env::temp_dir().join(format!("hk-mbody-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    Maker {
        store: SessionStore::new(root.join("sessions.json")),
        state,
        root,
        env: BTreeMap::new(),
        seen: Mutex::default(),
        works: Mutex::default(),
        panic_at: None,
        on_build: None,
        built: None,
    }
}

fn approved(s: &SystemInputs) -> Vec<u64> {
    s.merge
        .as_ref()
        .map(|m| m.approved.iter().map(|a| a.number).collect())
        .unwrap_or_default()
}

impl CallMaker<&'static Link, Sink> for Maker {
    fn system_context(&self, _t: &MentionTarget, _r: &MentionReads) -> SystemContext<'_> {
        if self.panic_at == Some("system_context") {
            panic!("짓개 패닉(시험)");
        }
        SystemContext {
            handle: "agent".into(),
            channel_name: "general".into(),
            memory: MemoryContext::Unavailable,
            operator_bin: "/bin/op",
            harness: AgentHarness::ClaudeCode,
            command_hook: false,
            post_tool_hook: false,
            lane: false,
            lane_model: None,
            turn_budget_ms: 60_000,
        }
    }

    #[allow(clippy::result_large_err)]
    fn call_inputs<'a>(
        &'a self,
        _clients: &'a AgentClients<&'static Link>,
        _book: &'a LeaseBook,
        target: &MentionTarget,
        reads: MentionReads,
        system: SystemInputs,
    ) -> CallInputs<'a, &'static Link, Sink> {
        let model = reads.turn_model.model.clone();
        if let Some(f) = &self.on_build {
            f(model.as_deref());
        }
        if self.panic_at == Some("call_inputs") {
            panic!("짓개 패닉(시험)");
        }
        let (mid, ch, root) = (
            target.mention_id.clone(),
            target.channel_id.clone(),
            target.thread_root_id.clone(),
        );
        self.works.lock().unwrap().push(target.work_id.clone());
        self.seen
            .lock()
            .unwrap()
            .push(("call_inputs", mid.clone(), approved(&system)));
        let key = format!("{ch}:{root}");
        let state: &'a std::path::Path = &self.state;
        let (mid2, key2) = (mid.clone(), key.clone());
        CallInputs {
            key: key.clone(),
            lane: Box::new(|_k, _a| vec![None]),
            now: || 1_000,
            claim_holder: None,
            log: &quiet,
            watch: MentionWatchInputs {
                pi_home: None,
                key: key.clone(),
                me_id: "me".into(),
                channel_id: ch.clone(),
                anchor: Some(root.clone()),
                harness: AgentHarness::ClaudeCode,
                home: None,
                omp_home: None,
                codex_home: None,
                opencode: None,
                workspace_dir: None,
                end_cfg: EndConfig::new(60_000),
                lane_tui: false,
                caller: NudgeCaller::Human,
                report_auth: &no_report,
                clock: || 1,
                probe_ms: Duration::from_millis(1),
            },
            after: Box::new(move |_a, _rows| AfterData {
                plan: AfterTurnPlan {
                    silent: SilentPath::WakeProgress,
                    post_count: 0,
                    check_report_promise: false,
                    watch_missed: false,
                },
                inputs: OwnedAfterInputs {
                    key: key2.clone(),
                    me_id: "me".into(),
                    channel_id: ch.clone(),
                    anchor: Some(root.clone()),
                    mention_id: mid2.clone(),
                    background_wait_ms: 1,
                    caller: NudgeCaller::Human,
                    proxy_head: String::new(),
                    record_proxy: false,
                    wake_reason: String::new(),
                    turn_start_seq: 0,
                    turn_id: "turn".into(),
                    promise: None,
                },
                last_said: None,
            }),
            build_parts: Box::new(move |b: BundleParts<'a, &'static Link>| {
                // 띄우는 자리에 닿은 지시문 입력이 이 멘션 것인지 적는다.
                self.seen
                    .lock()
                    .unwrap()
                    .push(("build_parts", mid.clone(), approved(&system)));
                let base = TurnCommandOptions::new(
                    AgentHarness::ClaudeCode,
                    TurnMode::Mention,
                    MentionPermission::Auto,
                    "/bin/op",
                );
                let mut p = MentionParts::with_parts(
                    b.io,
                    &self.store,
                    base,
                    system,
                    Box::new(|| PtyTurnOptions::at(std::env::temp_dir())),
                    Sink,
                    Box::new(|_a, _s, _l, _e, _o| Ok(crate::mention_run::TurnOk::default())),
                    b.after,
                    Box::new(|_| Ok(())),
                );
                p.key = key;
                p.me_id = "me".into();
                p.state_dir = state.to_path_buf();
                p.new_workspace_dir = "/ws/new".into();
                p.home = self.root.join("home");
                p.slot = b.slot;
                p.watch_loop = Some(b.watch_loop);
                p
            }),
            base: BaseInputs {
                harness: AgentHarness::ClaudeCode,
                built_model: self.built.map(|follows| crate::mention_deps::BuiltModel {
                    model: if follows { model } else { Some("other".into()) },
                    effort: None,
                }),
                can_register_turn_keys: false,
                state_dir: state,
                mcp_config_path: state,
                runner_env: &self.env,
                pat: "pat-value-0123456789",
                lane: None,
            },
        }
    }
}

/// 놓기 횟수를 세는 임대 손잡이.
struct Claim(Arc<AtomicU32>);
impl ThreadClaimHandle for Claim {
    fn release(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn shared(
    l: &'static Link,
    m: Maker,
) -> (Arc<BodyShared<&'static Link, Maker>>, Receiver<SchedEvent>) {
    let (tx, rx) = channel();
    let sh = BodyShared {
        ledger: Arc::new(Mutex::new(Ledger::new(&[], 0))),
        slots: MentionSlots::default(),
        book: Arc::new(LeaseBook::default()),
        clients: Arc::new(AgentClients::new(l, "t")),
        sched: ChannelScheduler(tx),
        maker: m,
    };
    (Arc::new(sh), rx)
}

fn launch_in(
    sh: &BodyShared<&'static Link, Maker>,
    entry: i64,
    mid: &str,
    root: &str,
    claim: Option<Box<dyn ThreadClaimHandle>>,
) -> Launch {
    let key = format!("c:{root}");
    let tried = sh.ledger.lock().unwrap().start(&[entry], &key);
    Launch {
        lead_entry: json!({"id": entry, "reason": "mention", "messageId": mid}),
        lead_mention: json!({"id": mid, "channelId": "c", "threadRootId": root}),
        bundled: vec![],
        anchor: root.into(),
        thread_key: key,
        tried,
        claim,
        slot_held: true,
        reservation: None,
    }
}

fn ended(rx: &Receiver<SchedEvent>, n: usize) -> Vec<SchedEvent> {
    let mut out = Vec::new();
    while out
        .iter()
        .filter(|e| matches!(e, SchedEvent::TurnEnded { .. }))
        .count()
        < n
    {
        out.push(rx.recv_timeout(Duration::from_secs(10)).expect("턴 끝"));
    }
    out
}

/// security L2 ④: 두 멘션(다른 스레드)을 실물 띄우개로 동시에 — 각 멘션의 `CallInputs` 짓기와 띄우는 자리에 닿은 지시문 입력이
/// 그 멘션 스레드의 승인만 싣는다(m1 = #1, m2 = #2). 한 멘션의 재료가 다른 멘션에 섞이지 않는다.
#[test]
fn two_mentions_build_their_own_inputs_in_their_own_threads() {
    let l = link(true);
    let (sh, rx) = shared(l, maker("two"));
    let mut tl = ThreadLauncher::new(sh.slots.clone(), body_fn::<_, Sink, _>(Arc::clone(&sh)));
    tl.launch(launch_in(&sh, 1, "m1", "t1", None), "m1".into());
    tl.launch(launch_in(&sh, 2, "m2", "t2", None), "m2".into());
    ended(&rx, 2);

    let mut seen = sh.maker.seen.lock().unwrap().clone();
    seen.sort();
    assert_eq!(
        seen,
        vec![
            ("build_parts", "m1".to_string(), vec![1]),
            ("build_parts", "m2".to_string(), vec![2]),
            ("call_inputs", "m1".to_string(), vec![1]),
            ("call_inputs", "m2".to_string(), vec![2]),
        ]
    );
    let ledger = sh.ledger.lock().unwrap();
    assert!(!ledger.thread_in_flight("c:t1") && !ledger.thread_in_flight("c:t2"));
}

/// 정의를 못 읽으면 띄우지 않는다 — 짓개를 부르지 않고, 장부에서 놓고, 임대 1회·자리 1회·턴 끝 1회.
#[test]
fn unreadable_definition_releases_without_launching() {
    let l = link(false);
    let (sh, rx) = shared(l, maker("nodef"));
    let released = Arc::new(AtomicU32::new(0));
    let launch = launch_in(
        &sh,
        7,
        "m7",
        "t",
        Some(Box::new(Claim(Arc::clone(&released)))),
    );
    assert!(sh.ledger.lock().unwrap().thread_in_flight("c:t"));

    assert_eq!(
        run_body::<_, Sink, _>(&sh, launch),
        BodyEnd::DefinitionUnreadable
    );

    assert!(
        sh.maker.seen.lock().unwrap().is_empty(),
        "짓개를 부르지 않았다"
    );
    assert!(
        !sh.ledger.lock().unwrap().thread_in_flight("c:t"),
        "장부에서 놓았다"
    );
    assert_eq!(released.load(Ordering::SeqCst), 1, "임대 1회");
    let ev: Vec<SchedEvent> = rx.try_iter().collect();
    assert_eq!(
        ev,
        vec![
            SchedEvent::SlotReleased("c:t".into()),
            SchedEvent::TurnEnded {
                thread_key: "c:t".into(),
                mention_id: "m7".into()
            },
        ],
        "자리·턴 끝 각 한 번"
    );
    assert!(sh.book.get("m7").is_none(), "턴 임대는 받지 않았다");
}

/// security L3 ①: 띄우기 전 준비(짓개)가 패닉해도 정의 못 읽음과 같이 놓는다 — 장부 「도는 중」 풀림·임대 1·자리 1·턴 끝 1,
/// 턴 임대는 받지 않았다. 지시문 문맥·`CallInputs` 두 자리 다.
#[test]
fn maker_panic_before_launch_releases_like_unreadable_definition() {
    for at in ["system_context", "call_inputs"] {
        let l = link(true);
        let mut m = maker(&format!("panic-{at}"));
        m.panic_at = Some(at);
        let (sh, rx) = shared(l, m);
        let released = Arc::new(AtomicU32::new(0));
        let launch = launch_in(
            &sh,
            7,
            "m7",
            "t",
            Some(Box::new(Claim(Arc::clone(&released)))),
        );

        assert_eq!(
            run_body::<_, Sink, _>(&sh, launch),
            BodyEnd::PreparePanicked,
            "{at}"
        );

        assert!(
            !sh.ledger.lock().unwrap().thread_in_flight("c:t"),
            "{at}: 장부에서 놓았다"
        );
        assert_eq!(released.load(Ordering::SeqCst), 1, "{at}: 임대 1회");
        let ev: Vec<SchedEvent> = rx.try_iter().collect();
        assert_eq!(
            ev,
            vec![
                SchedEvent::SlotReleased("c:t".into()),
                SchedEvent::TurnEnded {
                    thread_key: "c:t".into(),
                    mention_id: "m7".into()
                },
            ],
            "{at}: 자리·턴 끝 각 한 번"
        );
        assert!(sh.book.get("m7").is_none(), "{at}: 턴 임대는 받지 않았다");
    }
}

/// P2a C — 작업 턴(`채널/뿌리#작업` 키)은 짓개에 닿는 대상에 작업 id 를 싣는다. 몸통이 대상을 다시 지을 때 키를 잃으면
/// 세션·작업 폴더가 옛 스레드 키로 뜬다(실물 시험에서 잡힌 길).
#[test]
fn work_turn_key_reaches_the_maker_target() {
    let l = link(true);
    let (sh, rx) = shared(l, maker("work"));
    let mut tl = ThreadLauncher::new(sh.slots.clone(), body_fn::<_, Sink, _>(Arc::clone(&sh)));
    let mut work = launch_in(&sh, 1, "m1", "t1", None);
    work.thread_key = "c/t1#w1".into();
    tl.launch(work, "m1".into());
    tl.launch(launch_in(&sh, 2, "m2", "t2", None), "m2".into());
    ended(&rx, 2);
    let mut works = sh.maker.works.lock().unwrap().clone();
    works.sort();
    assert_eq!(works, vec![None, Some("w1".to_string())]);
}

/// 임대 모델이 지은 것과 달라 다시 짓는 동안에도 그 멘션은 「도는 턴」이다. 놓으면 그 사이 물러나는 러너가 기다리지 않고 끝나며
/// 임대를 놓아, 답 없이 끊기고 다시 청해도 409 다. 다시 짓기는 같은 몸통 안에서 끝나고 임대는 한 번만 청한다.
#[test]
fn rebuild_for_the_lease_model_stays_in_flight_and_runs_once() {
    let l = link_with(true, Some("m-key"));
    let mut m = maker("rebuild");
    m.built = Some(true);
    let (sh, rx) = shared(l, m);
    // 짓는 순간마다: (지은 모델, 러너가 쥔 entry, 멘션 자리가 열렸나).
    type Built = (Option<String>, Vec<i64>, bool);
    let seen: Arc<Mutex<Vec<Built>>> = Arc::default();
    let sh = {
        let mut sh = Arc::into_inner(sh).unwrap();
        let (ledger, slots, seen) = (Arc::clone(&sh.ledger), sh.slots.clone(), Arc::clone(&seen));
        sh.maker.on_build = Some(Box::new(move |model| {
            seen.lock().unwrap().push((
                model.map(str::to_string),
                ledger.lock().unwrap().holding_entries(),
                slots.is_open("m7"),
            ));
        }));
        Arc::new(sh)
    };
    let released = Arc::new(AtomicU32::new(0));
    let claim = Box::new(Claim(Arc::clone(&released)));
    let launch = launch_in(&sh, 7, "m7", "t", Some(claim));

    assert_eq!(
        run_body::<_, Sink, _>(&sh, launch),
        BodyEnd::Ran { panicked: false }
    );

    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (None, vec![7], false),
            (Some("m-key".to_string()), vec![7], true),
        ],
        "다시 지을 때도 쥔 채이고, [중단] 을 받을 자리가 열려 있다"
    );
    assert_eq!(l.leases.load(Ordering::SeqCst), 1, "임대는 한 번만 청한다");
    assert_eq!(released.load(Ordering::SeqCst), 1, "스레드 임대 1회");
    let ev: Vec<SchedEvent> = rx
        .try_iter()
        .filter(|e| {
            matches!(
                e,
                SchedEvent::SlotReleased(_) | SchedEvent::TurnEnded { .. }
            )
        })
        .collect();
    assert_eq!(
        ev,
        vec![
            SchedEvent::SlotReleased("c:t".into()),
            SchedEvent::TurnEnded {
                thread_key: "c:t".into(),
                mention_id: "m7".into()
            },
        ],
        "자리·턴 끝은 다 끝난 뒤 한 번"
    );
    assert!(!sh.ledger.lock().unwrap().thread_in_flight("c:t"));
    assert!(!sh.slots.is_open("m7"), "끝나면 자리도 닫힌다");
}

/// 다시 짓는 사이 사람이 [중단] 하면 되살아나지 않는다 — 자리가 이어져 다음 시도가 막히고, 읽음·임대 놓기로 닫힌다.
#[test]
fn human_cancel_during_rebuild_ends_the_mention() {
    let l = link_with(true, Some("m-key"));
    let mut m = maker("rebuild-cancel");
    m.built = Some(true);
    let (sh, rx) = shared(l, m);
    let sh = {
        let mut sh = Arc::into_inner(sh).unwrap();
        let slots = sh.slots.clone();
        sh.maker.on_build = Some(Box::new(move |model| {
            if model.is_some() {
                assert!(slots.cancel("m7", "human-1"), "다시 짓는 중에도 받는다");
            }
        }));
        Arc::new(sh)
    };
    let launch = launch_in(&sh, 7, "m7", "t", None);
    assert_eq!(
        run_body::<_, Sink, _>(&sh, launch),
        BodyEnd::Ran { panicked: false }
    );
    ended(&rx, 1);
    assert_eq!(l.lease_ends.load(Ordering::SeqCst), 1, "임대를 놓았다");
    assert!(sh.book.is_empty());
    assert!(
        sh.ledger.lock().unwrap().attempt(7).is_none(),
        "다시 띄울 기록이 남지 않는다"
    );
}

/// 다시 지어도 계속 어긋나면 그 자리에서 되풀이하지 않는다 — 정해진 횟수 뒤 미루고, 자리·턴 끝은 한 번.
#[test]
fn endless_mismatch_stops_rebuilding_in_place() {
    let l = link_with(true, Some("m-key"));
    let mut m = maker("rebuild-loop");
    m.built = Some(false);
    let (sh, rx) = shared(l, m);
    let launch = launch_in(&sh, 7, "m7", "t", None);
    assert_eq!(
        run_body::<_, Sink, _>(&sh, launch),
        BodyEnd::Ran { panicked: false }
    );
    let builds = sh.maker.works.lock().unwrap().len();
    assert_eq!(builds as u32, 1 + crate::mention_ledger::REBUILD_FAST_MAX);
    assert_eq!(l.leases.load(Ordering::SeqCst), 1);
    assert_eq!(ended(&rx, 1).len(), 2, "자리 1·턴 끝 1");
    assert!(rx.try_recv().is_err());
    let ledger = sh.ledger.lock().unwrap();
    assert!(ledger.holding_entries().is_empty());
    assert!(ledger.attempt(7).unwrap().not_before > 0, "미뤘다");
}

/// 다시 짓는 사이 [중단] 이 왔는데 그 준비가 실패하거나(정의 못 읽음·패닉) 바로 짓기를 다 써서 미룰 참이어도, 중단으로 닫힌다 —
/// 「중단했다」 글·읽음 각 한 번, 임대·자리·턴 끝도 한 번씩, 다시 띄울 기록 없음.
#[test]
fn human_cancel_survives_a_failed_or_deferred_rebuild() {
    for case in ["unreadable", "panic", "deferred"] {
        let l = link_with(true, Some("m-key"));
        let mut m = maker(&format!("cancel-{case}"));
        m.built = Some(case != "deferred");
        let (sh, rx) = shared(l, m);
        let sh = {
            let mut sh = Arc::into_inner(sh).unwrap();
            let slots = sh.slots.clone();
            if case == "unreadable" {
                let set = l.on_config.set(Box::new(move || {
                    // 자리가 열려 있으면(= 다시 짓는 중) 중단하고, 이번 읽기부터 실패시킨다.
                    if slots.cancel("m7", "human-1") {
                        l.def_ok.store(false, Ordering::SeqCst);
                    }
                }));
                assert!(set.is_ok());
            } else {
                let builds = AtomicU32::new(0);
                sh.maker.on_build = Some(Box::new(move |_| {
                    let n = builds.fetch_add(1, Ordering::SeqCst);
                    if case == "panic" && n == 1 {
                        assert!(slots.cancel("m7", "human-1"));
                        panic!("짓개 패닉(시험)");
                    }
                    if case == "deferred" && n == crate::mention_ledger::REBUILD_FAST_MAX {
                        assert!(slots.cancel("m7", "human-1"));
                    }
                }));
            }
            Arc::new(sh)
        };
        let released = Arc::new(AtomicU32::new(0));
        let claim = Box::new(Claim(Arc::clone(&released)));
        let launch = launch_in(&sh, 7, "m7", "t", Some(claim));
        let want = if case == "deferred" {
            BodyEnd::Ran { panicked: false }
        } else {
            BodyEnd::Canceled
        };
        assert_eq!(run_body::<_, Sink, _>(&sh, launch), want, "{case}");

        let tools = l.tools.lock().unwrap().clone();
        let count = |n: &str| tools.iter().filter(|t| *t == n).count();
        assert_eq!(count("message.fail"), 1, "{case}: 중단 글 {tools:?}");
        assert_eq!(count("inbox.read"), 1, "{case}: 읽음 {tools:?}");
        assert_eq!(l.leases.load(Ordering::SeqCst), 1, "{case}");
        assert_eq!(l.lease_ends.load(Ordering::SeqCst), 1, "{case}: 턴 임대");
        assert!(sh.book.is_empty(), "{case}");
        assert_eq!(released.load(Ordering::SeqCst), 1, "{case}: 스레드 임대");
        let ev: Vec<SchedEvent> = rx
            .try_iter()
            .filter(|e| {
                matches!(
                    e,
                    SchedEvent::SlotReleased(_) | SchedEvent::TurnEnded { .. }
                )
            })
            .collect();
        assert_eq!(ev.len(), 2, "{case}: 자리 1·턴 끝 1 {ev:?}");
        let ledger = sh.ledger.lock().unwrap();
        assert!(!ledger.thread_in_flight("c:t"), "{case}");
        assert!(ledger.attempt(7).is_none(), "{case}: 다시 띄울 기록 없음");
        assert!(!sh.slots.is_open("m7"), "{case}");
    }
}
