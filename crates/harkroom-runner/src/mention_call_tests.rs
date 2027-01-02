//! [`run_mention_call`] — 호출 자리의 손님이 모두 그 에이전트 묶음 것인지(security ③b-2c ①), 멘션 하나의 deps 가 그 호출
//! 안에서 지어지고 떨어져 정상·패닉 모두에서 슬롯·턴 끝이 각 한 번인지(②), 턴 임대는 러너 수명 장부가 쥐어 재시도 갈래에서
//! 놓지도 다시 청하지도 않고, 결말이 놓는 갈래·패닉에서 한 번 놓는지(정본 `secretLeases`).
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use harkroom_proto::p1::RunnerLinkResponse;
use serde_json::json;

use super::*;
use crate::adapter::{AgentHarness, MentionPermission};
use crate::link::LinkRequest;
use crate::mcp::MCP_PROTOCOL_VERSION;
use crate::memory_pin::MemoryContext;
use crate::mention_hooks::{Booked, LeaseHandoff};
use crate::mention_parts::SystemInputs;
use crate::pty_turn::{PromptHooks, PtyTurnOptions};
use crate::rest::RunnerLink;
use crate::session_store::SessionStore;
use crate::turn_attempt::LeaseNotice;
use crate::turn_command::TurnCommandOptions;
use crate::turn_end::EndConfig;
use crate::turn_notice::NudgeCaller;
use crate::turn_preset::TurnMode;
use crate::turn_success::SilentPath;

/// 스레드 읽기(`message.read`)에서 어떻게 할지.
#[derive(Clone, Copy, PartialEq)]
enum Read {
    /// 오류 결과 — 준비 실패로 접힌다(정상 길).
    Error,
    /// 턴 임대 발급이 거절된다(403).
    LeaseDenied,
    /// 패닉 — 호출 자리 안에서 패닉이 난다.
    Panic,
}

/// 받은 요청·오퍼레이터 알림을 세는 에이전트 링크.
struct Link {
    read: Read,
    tools: Mutex<Vec<String>>,
    http: Mutex<Vec<String>>,
    leased: Mutex<Vec<String>>,
    lease_ended: Mutex<Vec<String>>,
}

fn link(read: Read) -> Link {
    Link {
        read,
        tools: Mutex::default(),
        http: Mutex::default(),
        leased: Mutex::default(),
        lease_ended: Mutex::default(),
    }
}

fn got<T: Clone>(m: &Mutex<Vec<T>>) -> Vec<T> {
    m.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn n<T: Clone>(m: &Mutex<Vec<T>>) -> usize {
    got(m).len()
}

fn push(m: &Mutex<Vec<String>>, s: String) {
    m.lock().unwrap_or_else(|p| p.into_inner()).push(s);
}

impl RunnerLink for &Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        match req {
            LinkRequest::Http { method, path, .. } => {
                push(&self.http, format!("{method} {path}"));
                let body = if path == "/agent/turn-leases" {
                    json!({ "lease": { "id": "L1", "token": "LEASE_TOKEN_VALUE", "expiresAt": "2099-01-01T00:00:00Z" } })
                } else {
                    json!({})
                };
                if path == "/agent/turn-leases" && self.read == Read::LeaseDenied {
                    return RunnerLinkResponse::HttpResponse {
                        id: "x".into(),
                        status: 403,
                        body: json!({ "error": "not_granted" }).to_string(),
                    };
                }
                RunnerLinkResponse::HttpResponse {
                    id: "x".into(),
                    status: 200,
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
                        let name = payload["params"]["name"].as_str().unwrap_or("").to_string();
                        push(&self.tools, name.clone());
                        match (name.as_str(), self.read) {
                            ("message.read", Read::Panic) => panic!("호출 자리 안 패닉(시험)"),
                            ("message.read", Read::Error) => {
                                vec![json!({"jsonrpc":"2.0","id":id,"result":{
                                "content":[{"type":"text","text":"SERVER_ERROR"}], "isError": true}})]
                            }
                            _ => vec![json!({"jsonrpc":"2.0","id":id,"result":{
                                "content":[{"type":"text","text": json!({"messages": [], "message": {"seq": 1}, "read": 1}).to_string()}], "isError": false}})],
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
    fn lease_ended(&self, cause: &str) {
        push(&self.lease_ended, cause.into());
    }
}
impl LeaseHandoff for Link {
    fn heartbeat(&self, _cause: &str) {}
    fn lease(&self, cause: &str, _lease_id: &str, _token: &str, _expires_at: &str, _bg: bool) {
        push(&self.leased, cause.into());
    }
    fn lease_ended(&self, cause: &str) {
        push(&self.lease_ended, cause.into());
    }
}
impl AgentLink for &Link {
    type Operator = Link;
    fn operator(&self) -> &Link {
        self
    }
}

/// 스케줄러 몫 기록.
#[derive(Clone, Default)]
struct Sched(Arc<Mutex<Vec<String>>>);
impl SchedulerHooks for Sched {
    fn notice_fenced(&mut self, _thread_key: &str) {}
    fn turn_outcome(&mut self, _ok: bool) {}
    fn stop_requested(&mut self, _at: &str) {}
    fn executable_missing(&mut self) {}
    fn release_slot(&mut self, k: &str) {
        push(&self.0, format!("slot {k}"));
    }
    fn turn_ended(&mut self, k: &str, m: &str) {
        push(&self.0, format!("ended {k} {m}"));
    }
}

#[derive(Default)]
struct Sink;
impl PromptHooks for Sink {}
impl PtyTurnSink for Sink {}

fn launch(ledger: &Mutex<Ledger>) -> Launch {
    let tried = ledger.lock().unwrap().start(&[7], "c:t");
    Launch {
        lead_entry: json!({ "id": 7, "reason": "mention", "messageId": "m7" }),
        lead_mention: json!({ "id": "m7", "channelId": "c", "threadRootId": "t" }),
        bundled: vec![],
        anchor: "t".into(),
        thread_key: "c:t".into(),
        tried,
        claim: None,
        slot_held: true,
        reservation: None,
    }
}

fn fresh() -> Mutex<Ledger> {
    Mutex::new(Ledger::new(&[], 0))
}

fn no_report(_s: &[String], _t: i64) {}

fn watch<'a>() -> MentionWatchInputs<'a> {
    MentionWatchInputs {
        pi_home: None,
        key: "k".into(),
        me_id: "me".into(),
        channel_id: "c".into(),
        anchor: Some("t".into()),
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
    }
}

fn system() -> SystemInputs {
    SystemInputs {
        handle: "agent".into(),
        channel_name: "general".into(),
        instructions: String::new(),
        guide: String::new(),
        memory: MemoryContext::Unavailable,
        read_only: false,
        turn_budget_ms: None,
        merge: None,
        permissions: None,
        api: None,
        secret_create: false,
        lane_model: None,
        mcp_left_out: Vec::new(),
    }
}

/// 묶음이 넘긴 몫을 본 결과.
#[derive(Default)]
struct Seen {
    /// 준비 손님 = 묶음의 MCP 손님.
    prepare_is_bundle: Option<bool>,
    /// after 닫개를 불렀을 때 (내 링크 tools 증가, 다른 링크 tools 증가).
    after_calls: Option<(usize, usize)>,
}

struct World {
    root: PathBuf,
    state: PathBuf,
    store: SessionStore,
    env: BTreeMap<String, String>,
}
impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("hk-mcall-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    World {
        store: SessionStore::new(root.join("sessions.json")),
        state,
        root,
        env: BTreeMap::new(),
    }
}

fn plan() -> AfterTurnPlan {
    AfterTurnPlan {
        silent: SilentPath::WakeProgress,
        post_count: 0,
        check_report_promise: false,
        watch_missed: false,
    }
}

fn quiet(_l: &str) {}

#[allow(clippy::result_large_err, clippy::too_many_arguments)]
/// 멘션 하나를 호출 자리로 돌린다. `call_after` 면 묶음이 넘긴 after 닫개를 한 번 불러 어느 링크로 가는지 본다.
fn call<'a>(
    w: &'a World,
    ledger: &Mutex<Ledger>,
    book: &'a LeaseBook,
    links: (&'a Link, &'a Link),
    clients: &'a AgentClients<&'a Link>,
    sched: Sched,
    seen: &'a RefCell<Seen>,
    call_after: bool,
) -> bool {
    let (mine, other) = links;
    let slots = MentionSlots::default();
    let l = launch(ledger);
    let state: &'a Path = &w.state;
    let inputs = CallInputs {
        key: "c:t".into(),
        lane: Box::new(|_k, _a| vec![None]),
        now: || 1_000,
        claim_holder: None,
        log: &quiet,
        watch: watch(),
        after: Box::new(|_a, _rows| AfterData {
            plan: plan(),
            inputs: OwnedAfterInputs {
                key: "k".into(),
                me_id: "me".into(),
                channel_id: "c".into(),
                anchor: Some("t".into()),
                mention_id: "m7".into(),
                background_wait_ms: 1,
                caller: crate::turn_notice::NudgeCaller::Human,
                proxy_head: String::new(),
                record_proxy: false,
                wake_reason: String::new(),
                turn_start_seq: 0,
                turn_id: "turn".into(),
                promise: None,
            },
            last_said: None,
        }),
        build_parts: Box::new(move |mut b: BundleParts<'a, &'a Link>| {
            let mut s = seen.borrow_mut();
            s.prepare_is_bundle = Some(std::ptr::eq(b.io.client, clients.mcp()));
            if call_after {
                let (m0, o0) = (n(&mine.tools), n(&other.tools));
                let secrets = TurnSecrets::build("pat-value-0123456789", &[], None);
                let _ = (b.after)(&secrets, &crate::mention_parts::AfterCtx::default());
                s.after_calls = Some((n(&mine.tools) - m0, n(&other.tools) - o0));
            }
            let base = TurnCommandOptions::new(
                AgentHarness::ClaudeCode,
                TurnMode::Mention,
                MentionPermission::Auto,
                "/bin/op",
            );
            let mut p = MentionParts::with_parts(
                b.io,
                &w.store,
                base,
                system(),
                Box::new(|| PtyTurnOptions::at(std::env::temp_dir())),
                Sink,
                Box::new(|_a, _s, _l, _e, _o| Ok(crate::mention_run::TurnOk::default())),
                b.after,
                Box::new(|_| Ok(())),
            );
            p.key = "c:t".into();
            p.me_id = "me".into();
            p.state_dir = state.to_path_buf();
            p.new_workspace_dir = "/ws/new".into();
            p.home = w.root.join("home");
            p.slot = b.slot;
            p.watch_loop = Some(b.watch_loop);
            p
        }),
        base: BaseInputs {
            harness: AgentHarness::ClaudeCode,
            built_model: None,
            can_register_turn_keys: false,
            state_dir: state,
            mcp_config_path: state,
            runner_env: &w.env,
            pat: "pat-value-0123456789",
            lane: None,
        },
    };
    // C5 스케줄러가 부르는 입구(패닉 지킴)로 부른다.
    let end = run_mention_guarded(
        ledger,
        &slots,
        book,
        clients,
        l,
        sched,
        inputs,
        None,
        |_| None,
    );
    let panicked = matches!(end, Guarded::Panicked);
    drop(end);
    assert!(!slots.is_open("m7"), "멘션 자리는 호출 안에서 닫혔다");
    panicked
}

/// ① 호출 자리가 쓰는 손님이 모두 묶음 것이다 — 준비 손님은 묶음의 MCP 손님(`ptr::eq`), after 닫개는 묶음의 MCP 손님(내 링크)으로만
/// 가고, 턴 임대·준비 읽기·임대 넘기기도 내 링크로만 간다. 다른 에이전트 링크는 0건.
#[test]
fn call_site_uses_only_the_bundle() {
    let w = world("bundle");
    let (mine, other) = (link(Read::Error), link(Read::Error));
    let clients = AgentClients::new(&mine, "t");
    let _b = AgentClients::new(&other, "t");
    let seen = RefCell::new(Seen::default());
    let (ledger, book) = (fresh(), LeaseBook::default());
    call(
        &w,
        &ledger,
        &book,
        (&mine, &other),
        &clients,
        Sched::default(),
        &seen,
        true,
    );

    let s = seen.borrow();
    assert_eq!(s.prepare_is_bundle, Some(true), "준비 = 묶음의 MCP 손님");
    let (m, o) = s.after_calls.expect("after 닫개를 불렀다");
    assert!(m >= 1, "after = 내 링크로 갔다");
    assert_eq!(o, 0, "after 가 다른 링크로 가지 않았다");

    assert_eq!(
        got(&mine.http),
        [
            "POST /agent/turn-leases",
            "POST /agent/turn-mcp",
            "POST /agent/model-rejects"
        ],
        "턴 임대·MCP 토큰 물음·모델 거절 수 = 내 링크"
    );
    assert!(
        got(&mine.tools).iter().any(|t| t == "message.read"),
        "준비 읽기 = 내 링크"
    );
    assert_eq!(got(&mine.leased), ["m7"], "임대 넘기기 = 내 링크");
    assert_eq!(n(&other.tools), 0);
    assert_eq!(n(&other.http), 0);
    assert_eq!(n(&other.leased), 0);
    assert_eq!(n(&other.lease_ended), 0);
}

/// ② 정상 길(준비 실패 → 재시도 갈래) — 슬롯·턴 끝은 각 한 번, 턴 임대는 **놓지 않고** 장부가 쥔다(정본 `secretLeases`:
/// 재시도 갈래는 `release` 하지 않는다).
#[test]
fn normal_path_releases_slot_once_and_keeps_lease_for_retry() {
    let w = world("normal");
    let (mine, other) = (link(Read::Error), link(Read::Error));
    let clients = AgentClients::new(&mine, "t");
    let seen = RefCell::new(Seen::default());
    let sched = Sched::default();
    let (ledger, book) = (fresh(), LeaseBook::default());
    call(
        &w,
        &ledger,
        &book,
        (&mine, &other),
        &clients,
        sched.clone(),
        &seen,
        false,
    );

    assert_eq!(
        got(&sched.0),
        ["slot c:t", "ended c:t m7"],
        "슬롯 → 턴 끝, 각 한 번"
    );
    assert_eq!(n(&mine.lease_ended), 0, "재시도 갈래는 임대를 놓지 않는다");
    assert_eq!(book.get("m7"), Some(Booked::Held), "장부가 쥔다");
}

/// 재시도 갈래 세 번 → 발급 1회·임대 끝 0회·장부가 계속 쥔다. 시도 횟수 상한이 없으니 몇 번째 실패든 임대를 놓지 않는다.
/// 되돌리면(Drop 이 정상 길에서도 놓으면) 다음 시도가 다시 발급을 청한다(서버는 끝난 멘션에 409 `lease_used`).
#[test]
fn retries_reuse_one_lease_and_never_end_it() {
    let w = world("retry");
    let (mine, other) = (link(Read::Error), link(Read::Error));
    let clients = AgentClients::new(&mine, "t");
    let seen = RefCell::new(Seen::default());
    let (ledger, book) = (fresh(), LeaseBook::default());

    for _ in 0..3 {
        call(
            &w,
            &ledger,
            &book,
            (&mine, &other),
            &clients,
            Sched::default(),
            &seen,
            false,
        );
    }
    let http = got(&mine.http);
    let count = |path: &str| http.iter().filter(|c| *c == path).count();
    assert_eq!(count("POST /agent/turn-leases"), 1, "발급은 한 번");
    assert_eq!(
        count("POST /agent/model-rejects"),
        1,
        "모델 거절 수 되돌리기도 첫 실패에 한 번"
    );
    assert_eq!(
        count("POST /agent/turn-lease-state"),
        2,
        "만료됐는지는 재시도마다 오퍼레이터에 한 번 묻는다"
    );
    assert_eq!(http.len(), 4 + count("POST /agent/turn-mcp"), "{http:?}");
    assert_eq!(got(&mine.leased), ["m7"], "오퍼레이터 맡김도 한 번");
    assert_eq!(n(&mine.lease_ended), 0, "셋째 실패에도 임대 끝 없음");
    assert_eq!(book.get("m7"), Some(Booked::Held), "장부가 계속 쥔다");
    assert_eq!(n(&other.lease_ended), 0);
}

/// ② 호출 자리 안에서 패닉 — 그 멘션의 슬롯·턴 끝·임대 끝이 각 한 번(deps 가 이 호출 안에서 지어져 풀림 중 떨어진다).
#[test]
fn panic_in_call_site_releases_each_once() {
    let w = world("panic");
    let (mine, other) = (link(Read::Panic), link(Read::Error));
    let clients = AgentClients::new(&mine, "t");
    let seen = RefCell::new(Seen::default());
    let sched = Sched::default();
    let (ledger, book) = (fresh(), LeaseBook::default());
    // 패닉은 지킴 입구가 받아 정리한다(스케줄러 스레드로 번지지 않는다).
    let panicked = call(
        &w,
        &ledger,
        &book,
        (&mine, &other),
        &clients,
        sched.clone(),
        &seen,
        false,
    );
    assert!(panicked, "패닉이 났고 지킴 입구가 받았다");

    assert_eq!(got(&mine.leased), ["m7"], "임대는 받았었다");
    assert_eq!(
        got(&sched.0),
        ["slot c:t", "ended c:t m7"],
        "패닉에도 슬롯 → 턴 끝, 각 한 번"
    );
    assert_eq!(got(&mine.lease_ended), ["m7"], "패닉에도 임대 끝 한 번");
    assert!(
        book.is_empty(),
        "패닉 길도 장부에서 지운다 — 끝난 멘션에 박동이 남지 않는다"
    );
    assert_eq!(n(&other.lease_ended), 0);
    // 멘션 장부도 놓였다 — 같은 스레드의 다음 멘션이 막히지 않는다.
    assert!(
        !ledger
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .thread_in_flight("c:t"),
        "패닉 뒤 멘션 장부의 도는 중 표지를 지운다"
    );
}

/// security C6 전 필수 1건: 시도 끝(띄우기 정리·lane 가드)은 멘션 임대를 끝내지 않는다 — 재시도·계정 전환 두 번에도
/// 오퍼레이터에 끝 알림이 가지 않는다. 끝은 멘션 결말 한 곳(`retries_reuse_one_lease_and_final_failure_ends_it_once`).
#[test]
fn attempt_scope_never_ends_the_mention_lease() {
    let l = link(Read::Error);
    let clients = AgentClients::new(&l, "t");
    let env = std::collections::BTreeMap::new();
    let p = std::path::Path::new("/x");
    let base = clients.attempt_base(
        crate::adapter::AgentHarness::ClaudeCode,
        false,
        p,
        p,
        &env,
        "",
    );
    for _ in 0..2 {
        crate::turn_attempt::LeaseNotice::lease_ended(base.notice, "m7");
    }
    assert!(
        l.lease_ended.lock().unwrap().is_empty(),
        "시도 두 번이 끝나도 오퍼레이터 임대는 그대로"
    );
}

/// security ②: 시도마다 **그 시도의 계정 폴더** 기록을 적는다 — a1·a2 폴더가 다르면 둘 다 적히고, a1 때는 a1 것만.
#[test]
#[allow(clippy::result_large_err)]
fn each_attempt_notes_its_own_account_folder_transcript() {
    use crate::mention_parts::{LoopCtx, OutcomeCtx};
    let w = world("note");
    let (d1, d2) = (w.root.join("acct1"), w.root.join("acct2"));
    for d in [&d1, &d2] {
        let p = d.join("projects").join("p");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("sess.jsonl"), "{}\n").unwrap();
    }
    let l = link(Read::Error);
    let book = LeaseBook::default();
    let mut hooks =
        crate::mention_hooks::LinkHooks::new(&l, &book, Sched::default(), "k".into(), || 1);
    crate::mention_deps::MentionHooks::lease_issued(
        &mut hooks,
        "m7",
        crate::rest::TurnLease {
            id: "l1".into(),
            token: "t".into(),
            expires_at: "x".into(),
            bg_round: false,
            workdir_mark: false,
            harness: None,
            model: None,
            effort: None,
        },
    );
    let mut fold = noting_outcome(
        &book,
        "m7".into(),
        NoteHomes {
            pi_home: None,
            harness: AgentHarness::ClaudeCode,
            home: w.root.join("home"),
            omp_home: None,
            codex_home: None,
        },
        Box::new(|_a, _s, _l, _e, _o| Ok(crate::mention_run::TurnOk::default())),
    );
    let attempt = |dir: &Path| OutcomeCtx {
        ctx: LoopCtx {
            session_id: Some("sess".into()),
            claude_config_dir: Some(dir.to_path_buf()),
            opencode_home: None,
            pi_home: None,
            ..LoopCtx::default()
        },
        ..OutcomeCtx::default()
    };
    let (secrets, live, end) = (
        TurnSecrets::build("pat-value-0123456789", &[], None),
        crate::turn_attempt_live::LiveTurn::default(),
        crate::turn_end::EndState::default(),
    );
    let failed = || crate::turn_attempt::Attempted::SetupFailed {
        step: crate::turn_launch::LaunchStep::TurnKeys,
        code: "x".into(),
    };
    let _ = fold(failed(), &secrets, &live, &end, &attempt(&d1));
    let after_a1 = book.transcripts("m7");
    assert!(
        !after_a1.is_empty() && after_a1.iter().all(|p| p.starts_with(&d1)),
        "a1 때는 a1 폴더만: {after_a1:?}"
    );
    let _ = fold(failed(), &secrets, &live, &end, &attempt(&d2));
    let all = book.transcripts("m7");
    assert!(
        all.iter().any(|p| p.starts_with(&d1)) && all.iter().any(|p| p.starts_with(&d2)),
        "둘 다 적힌다: {all:?}"
    );
    assert!(
        all.iter().all(|p| p.starts_with(&d1) || p.starts_with(&d2)),
        "다른 폴더 없음"
    );
    drop(hooks);
}

/// 회귀(Rust 러너 전수 시험 rs1, 구독 codex S2): 에이전트가 부른 턴에서 하네스가 답을 최종 텍스트로만 쓰고 끝나 **화면으로**
/// 끝을 알았는데, 턴 뒤 침묵 통지가 화면 끝·화면 답을 못 받아 ✅ 만 달고 답을 버렸다. 정본은 그 답을 대신 올린다.
#[test]
fn agent_called_screen_ended_turn_proxies_the_screen_answer() {
    use crate::silent_notice::{SilentTurnInput, SilentTurnNotice, silent_turn_notice};
    use crate::turn_notice::NudgeCaller;
    let answer = "S2 단독 답 첫 줄\n두 번째 줄 <div> && 원문";
    // 구독 codex: 기록 끝말(claude 기록 읽개) 없음 · 화면으로 끝남 · 화면 답 있음.
    let said = silent_said_of(None, true, Some(answer.to_string()), None);
    assert!(said.screen_ended);
    assert_eq!(said.screen_answer.as_deref(), Some(answer));
    let secrets: Vec<String> = vec![];
    let notice = silent_turn_notice(&SilentTurnInput {
        caller: NudgeCaller::Agent,
        last_said: said.last_said.as_deref(),
        off_anchor: None,
        pat: "",
        secrets: &secrets,
        screen_answer: said.screen_answer.as_deref(),
        proxy_head: "",
        record_answer: said.record_answer.as_deref(),
        screen_ended: said.screen_ended,
        record_proxy: false,
    });
    match notice {
        SilentTurnNotice::Post { body, proxied } => {
            assert!(proxied);
            assert!(body.contains("S2 단독 답 첫 줄"), "{body}");
        }
        other => panic!("답을 옮겨야 한다: {other:?}"),
    }
    // 기록이 말해 주면 화면 끝·화면 답은 싣지 않는다(정본 `recordSaid === null` 조건).
    let rec = silent_said_of(
        Some("기록 끝말".into()),
        true,
        Some(answer.into()),
        Some("하네스 끝말".into()),
    );
    assert!(!rec.screen_ended && rec.screen_answer.is_none());
    assert_eq!(rec.last_said.as_deref(), Some("기록 끝말"));
}

/// rs2 회귀(구독 codex S2): 화면 답 추출은 `</div>` 를 경로로 보고 코드 줄을 버렸다(첫 줄만 올라감). 하네스 자체 기록
/// (codex rollout `last_agent_message`)이 있으면 그 두 줄을 그대로 옮긴다.
#[test]
fn screen_ended_turn_prefers_harness_record_words_over_screen_lines() {
    use crate::silent_notice::{SilentTurnInput, SilentTurnNotice, silent_turn_notice};
    use crate::turn_notice::NudgeCaller;
    let record = "rs2 S2-P 화면 답\nif (a < b && c > d) return \"<div>x</div>\";";
    // 화면 답 추출이 실제로 코드 줄을 버린다(경로 꼴 `/d`).
    let facts = harkroom_screen::facts_for(harkroom_screen::Harness::Codex);
    let lines = harkroom_screen::screen_answer_lines(record, facts, None, None, 40);
    assert_eq!(lines, vec!["rs2 S2-P 화면 답".to_string()]);
    let said = silent_said_of(None, true, Some(lines.join("\n")), Some(record.into()));
    assert_eq!(said.record_answer.as_deref(), Some(record));
    let secrets: Vec<String> = vec![];
    let notice = silent_turn_notice(&SilentTurnInput {
        caller: NudgeCaller::Agent,
        last_said: said.last_said.as_deref(),
        off_anchor: None,
        pat: "",
        secrets: &secrets,
        screen_answer: said.screen_answer.as_deref(),
        proxy_head: "",
        record_answer: said.record_answer.as_deref(),
        screen_ended: said.screen_ended,
        record_proxy: false,
    });
    match notice {
        SilentTurnNotice::Post { body, proxied } => {
            assert!(proxied);
            assert!(
                body.contains("if (a < b && c > d) return \"<div>x</div>\";"),
                "{body}"
            );
        }
        other => panic!("기록 끝말을 옮겨야 한다: {other:?}"),
    }
}

/// 👀·💬 는 곁 스레드에서 달린다(턴 임대를 막지 않는다). 그래도 턴 실패·임대 거절·패닉 어느 길에서든 👀 → 💬 달기 →
/// 💬 떼기가 빠짐없이 그 순서로 나가고, 떼기는 이 호출이 돌아오기 전에 끝난다.
#[test]
fn reactions_are_added_in_order_and_removed_last_on_every_ending() {
    for (tag, read) in [
        ("react-fail", Read::Error),
        ("react-denied", Read::LeaseDenied),
        ("react-panic", Read::Panic),
    ] {
        let w = world(tag);
        let (mine, other) = (link(read), link(Read::Error));
        let clients = AgentClients::new(&mine, "t");
        let seen = RefCell::new(Seen::default());
        let (ledger, book) = (fresh(), LeaseBook::default());
        call(
            &w,
            &ledger,
            &book,
            (&mine, &other),
            &clients,
            Sched::default(),
            &seen,
            false,
        );
        let reacts: Vec<String> = got(&mine.tools)
            .into_iter()
            .filter(|t| t == "message.react" || t == "message.unreact")
            .collect();
        assert_eq!(
            reacts,
            ["message.react", "message.react", "message.unreact"],
            "{tag}: 👀·💬 달기 뒤에 💬 떼기, 각 한 번"
        );
        assert_eq!(n(&other.tools), 0, "{tag}: 다른 링크로 가지 않는다");
    }
}
