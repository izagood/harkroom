//! [`RunnerMaker`] — 멘션마다 새 값(두 멘션 동시에 지어도 안 섞임, security L3c-2 ④), 기억은 짓개가 쥔 묶음 링크로만,
//! 기본 로그인(`vec![None]`)은 계정 폴더 없이 홈 기본, 명령 옵션·세션 저장소·MCP 설정·지시문 자리는 그 멘션 것.
use std::sync::Mutex;

use harkroom_proto::p1::RunnerLinkResponse;
use serde_json::{Value, json};

use super::*;
use crate::link::LinkRequest;
use crate::mcp::MCP_PROTOCOL_VERSION;
use crate::mention_call::BundleParts;
use crate::mention_hooks::LeaseHandoff;
use crate::mention_inputs::{read_mention, system_inputs};
use crate::mention_parts::{AfterCtx, LoopCtx};
use crate::mention_scheduler::{WakeReportTo, WakeTarget};
use crate::rest::RunnerLink;
use crate::turn_attempt::LeaseNotice;
use crate::turn_attempt_account::LiveSlot;

/// 에이전트 링크 — 받은 요청을 적는다(HTTP 경로·MCP 도구 이름).
struct Link {
    seen: Mutex<Vec<String>>,
    /// 정의의 `workingDir`(없으면 칸이 `null`).
    working_dir: Mutex<Option<String>>,
}

fn link() -> &'static Link {
    Box::leak(Box::new(Link {
        seen: Mutex::default(),
        working_dir: Mutex::default(),
    }))
}

impl Link {
    fn saw(&self, what: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s == what)
            .count()
    }
}

fn tool_result(id: Value, body: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{
        "content":[{"type":"text","text": body.to_string()}], "isError": false}})
}

impl RunnerLink for &'static Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        match req {
            LinkRequest::Http { path, .. } => {
                self.seen.lock().unwrap().push(path.clone());
                let body = match path.as_str() {
                    "/agent/config" => {
                        json!({"instructions": "지시", "stopRequestedAt": null, "harness": "claude-code",
                            "workingDir": *self.working_dir.lock().unwrap()})
                    }
                    // 두 스레드의 머지 승인 — 지시문에는 그 멘션 스레드 것만.
                    "/agent/merge-grants" => json!({"repos": [], "approvals": [
                        {"repo": "o/r", "number": 1, "channelId": "c1", "threadRootId": "t1"},
                        {"repo": "o/r", "number": 2, "channelId": "c2", "threadRootId": "t2"},
                    ]}),
                    _ => json!({}),
                };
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
                        self.seen.lock().unwrap().push(name.clone());
                        let body = match name.as_str() {
                            "memory.list" => json!({"slugs": ["core", "mem/a"], "rev": "r1",
                                "entries": [{"slug": "mem/a", "description": "에이", "kind": "topic"}]}),
                            "memory.get" => json!({"value": "CORE-A"}),
                            _ => json!({}),
                        };
                        vec![tool_result(id, body)]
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
    fn lease_ended(&self, _c: &str) {}
}
impl AgentLink for &'static Link {
    type Operator = Link;
    fn operator(&self) -> &Link {
        self
    }
}

#[derive(Default)]
struct Sink;
impl crate::pty_turn::PromptHooks for Sink {}
impl PtyTurnSink for Sink {}

struct Root(PathBuf);
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cfg(tag: &str) -> (MakerConfig, Root) {
    let root = std::env::temp_dir().join(format!("hk-cmaker-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("state")).unwrap();
    let c = MakerConfig {
        operator_bin: "/bin/op".into(),
        command_hook: true,
        post_tool_hook: false,
        chrome_host: false,
        state_dir: root.join("state"),
        mcp_config_path: root.join("state/mcp.json"),
        runner_env: BTreeMap::new(),
        parent_env: BTreeMap::from([("PATH".to_string(), "/usr/bin".to_string())]),
        pat: "pat-value-0123456789".into(),
        home: root.join("home"),
        turn_timeout_ms: 1_800_000,
        harness_stall_ms: 600_000,
        workspace_base_dir: root.join("ws"),
        me_id: "me".into(),
        claim_holder: "holder-1".into(),
        can_register_turn_keys: true,
        pty_record_dir: None,
        codex: None,
        opencode: None,
        pi: None,
        grok: None,
        omp: None,
        writable_guard: Default::default(),
    };
    (c, Root(root))
}

fn no_report(_s: &[String], _t: i64) {}

fn maker(tag: &str) -> (RunnerMaker<&'static Link>, &'static Link, Root) {
    let l = link();
    let (c, root) = cfg(tag);
    let m = RunnerMaker::new(c, Arc::new(AgentClients::new(l, "t")), Box::new(no_report));
    (m, l, root)
}

fn target(n: u8, wake: Option<TargetWake>, author: &str) -> MentionTarget {
    MentionTarget {
        channel_id: format!("c{n}"),
        thread_root_id: format!("t{n}"),
        mention_id: format!("m{n}"),
        mention_row: json!({"id": format!("m{n}"), "authorId": author}),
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

fn scheduled_with_report() -> TargetWake {
    TargetWake::Scheduled(WakeTarget {
        reason: "CI 확인".into(),
        report_to: Some(WakeReportTo {
            channel_id: "rc".into(),
            thread_root_id: "rt".into(),
        }),
        scheduled_seq: Some(42),
        scheduled_turn_id: Some("t-prev".into()),
        watch: true,
        origin: None,
    })
}

fn after_ctx(turn: &str) -> AfterCtx {
    AfterCtx {
        ctx: LoopCtx {
            turn_id: turn.into(),
            turn_start_seq: 7,
            ..LoopCtx::default()
        },
        background_cut: None,
        screen_ended: false,
        screen_said: None,
        screen_record_said: None,
        ..AfterCtx::default()
    }
}

fn bundle<'a>(m: &'a RunnerMaker<&'static Link>) -> BundleParts<'a, &'static Link> {
    BundleParts {
        io: m.clients.prepare_io(),
        after: Box::new(|_s, _a| Ok(())),
        watch_loop: Box::new(|_w, _n, _c, _s| {}),
        slot: LiveSlot::default(),
    }
}

/// 한 멘션을 끝까지 지어 본 것.
#[derive(Debug, PartialEq)]
struct Built {
    key: String,
    watch: (String, String, Option<String>, NudgeCaller),
    after: (
        String,
        String,
        Option<String>,
        String,
        Option<String>,
        bool,
        bool,
    ),
    parts: (String, Vec<u64>, String, bool, PathBuf),
}

fn build(m: &RunnerMaker<&'static Link>, t: &MentionTarget, turn: &str) -> Built {
    let clients = m.clients();
    let book = LeaseBook::default();
    let reads = read_mention(&clients, t).unwrap();
    let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(m, t, &reads);
    let system = system_inputs(&reads, t, ctx);
    let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, t, reads, system);
    let w = &i.watch;
    let watch = (
        w.key.clone(),
        w.channel_id.clone(),
        w.anchor.clone(),
        w.caller,
    );
    let key = i.key.clone();
    let mut after = i.after;
    let d = after(&after_ctx(turn), &[]);
    let p = d.inputs.promise.as_ref();
    let after = (
        d.inputs.key.clone(),
        d.inputs.mention_id.clone(),
        d.inputs.anchor.clone(),
        d.inputs.turn_id.clone(),
        p.map(|p| p.report_to.thread_root_id.clone()),
        d.plan.check_report_promise,
        d.inputs.record_proxy,
    );
    let parts = (i.build_parts)(bundle(m));
    assert!(
        std::ptr::eq(parts.store, &*m.store),
        "세션 저장소는 짓개의 것"
    );
    assert_eq!(parts.base.mcp_config_path, m.mcp_config, "MCP 설정");
    let approved = parts
        .system
        .merge
        .as_ref()
        .map(|g| g.approved.iter().map(|a| a.number).collect())
        .unwrap_or_default();
    Built {
        key,
        watch,
        after,
        parts: (
            parts.key.clone(),
            approved,
            parts.me_id.clone(),
            parts.base.command_hook,
            parts.state_dir.clone(),
        ),
    }
}

#[test]
fn two_mentions_built_at_once_do_not_mix() {
    let (m, _l, _root) = maker("mix");
    m.set_names(Names {
        agent_ids: Some(HashSet::from(["agent-x".to_string()])),
        ..Names::default()
    });
    let t1 = target(1, None, "agent-x");
    let t2 = target(2, Some(scheduled_with_report()), "human-y");
    // 같은 짓개로 두 멘션을 동시에 여러 번 짓는다 — 어느 회차든 그 멘션 값만 나와야 한다.
    let (b1, b2) = std::thread::scope(|s| {
        let h1 = s.spawn(|| {
            (0..20)
                .map(|_| build(&m, &t1, "turn-1"))
                .collect::<Vec<_>>()
        });
        let h2 = s.spawn(|| {
            (0..20)
                .map(|_| build(&m, &t2, "turn-2"))
                .collect::<Vec<_>>()
        });
        (h1.join().unwrap(), h2.join().unwrap())
    });
    let state = m.cfg.state_dir.clone();
    let want1 = Built {
        key: "c1/t1".into(),
        watch: (
            "c1/t1".into(),
            "c1".into(),
            Some("t1".into()),
            NudgeCaller::Agent,
        ),
        after: (
            "c1/t1".into(),
            "m1".into(),
            Some("t1".into()),
            "turn-1".into(),
            None,
            false,
            false,
        ),
        parts: ("c1/t1".into(), vec![1], "me".into(), true, state.clone()),
    };
    let want2 = Built {
        key: "c2/t2".into(),
        watch: (
            "c2/t2".into(),
            "c2".into(),
            Some("t2".into()),
            NudgeCaller::Wake,
        ),
        after: (
            "c2/t2".into(),
            "m2".into(),
            Some("t2".into()),
            "turn-2".into(),
            Some("rt".into()),
            true,
            false,
        ),
        parts: ("c2/t2".into(), vec![2], "me".into(), true, state),
    };
    assert!(b1.iter().all(|b| *b == want1), "{:?}", b1[0]);
    assert!(b2.iter().all(|b| *b == want2), "{:?}", b2[0]);
}

#[test]
fn memory_is_read_only_through_the_makers_bundle() {
    let (m, l, _root) = maker("mem");
    m.set_names(Names {
        me_handle: "harkroom".into(),
        channel_names: HashMap::from([("c1".to_string(), "task".to_string())]),
        ..Names::default()
    });
    let t = target(1, None, "h");
    let clients = m.clients();
    assert!(
        Arc::ptr_eq(&clients, &m.clients),
        "몸통은 짓개와 같은 묶음을 쥔다"
    );
    let reads = read_mention(&clients, &t).unwrap();
    let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(&m, &t, &reads);
    assert_eq!(
        (ctx.handle.as_str(), ctx.channel_name.as_str()),
        ("harkroom", "task")
    );
    match &ctx.memory {
        MemoryContext::Read(r) => {
            assert_eq!(r.core.as_deref(), Some("CORE-A"));
            assert_eq!(r.slugs, vec!["mem/a".to_string()]);
        }
        MemoryContext::Unavailable => panic!("기억을 묶음 링크로 읽어야 한다"),
    }
    assert_eq!((l.saw("memory.list"), l.saw("memory.get")), (1, 1));
}

#[test]
fn default_login_has_no_account_dir_and_finds_records_in_home() {
    let (m, _l, _root) = maker("lane");
    let t = target(1, None, "h");
    let clients = m.clients();
    let book = LeaseBook::default();
    let reads = read_mention(&clients, &t).unwrap();
    let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(&m, &t, &reads);
    assert_eq!(ctx.lane_model, None, "API 키 레인 없음");
    let system = system_inputs(&reads, &t, ctx);
    let mut i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, &t, reads, system);
    let lanes = (i.lane)("c1/t1", "t1");
    assert_eq!(lanes.len(), 1);
    assert!(lanes[0].is_none(), "기본 로그인 — 계정 폴더 없음");
    assert_eq!(
        i.watch.home.as_deref(),
        Some(m.cfg.home.as_path()),
        "기록 찾기는 홈 기본"
    );
    assert_eq!(i.watch.omp_home, None);
    assert!(!i.watch.lane_tui);
    assert_eq!(i.claim_holder, Some("holder-1"));
    assert_eq!(i.base.mcp_config_path, m.cfg.mcp_config_path.as_path());
    assert!(i.base.can_register_turn_keys);
    let parts = (i.build_parts)(bundle(&m));
    assert_eq!(parts.home, m.cfg.home);
    assert_eq!(
        parts.parent_env.get("PATH").map(String::as_str),
        Some("/usr/bin")
    );
    assert!(
        std::path::Path::new(&parts.new_workspace_dir).starts_with(&m.cfg.workspace_base_dir),
        "작업 폴더는 뿌리 아래 스레드 폴더"
    );
    assert_eq!(parts.workspace_base_dir, m.cfg.workspace_base_dir);
}

fn workspace_of(m: &RunnerMaker<&'static Link>, t: &MentionTarget) -> String {
    let clients = m.clients();
    let book = LeaseBook::default();
    let reads = read_mention(&clients, t).unwrap();
    let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(m, t, &reads);
    let system = system_inputs(&reads, t, ctx);
    let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, t, reads, system);
    (i.build_parts)(bundle(m)).new_workspace_dir.clone()
}

/// 스레드마다 작업 폴더가 따로다(정본 `resolveWorkspaceDir`) — 두 스레드는 다른 폴더, 같은 스레드는 다시 지어도 같은 폴더.
#[test]
fn each_thread_gets_its_own_workspace_dir() {
    let (m, _l, _root) = maker("ws");
    let w1 = workspace_of(&m, &target(1, None, "h"));
    let w2 = workspace_of(&m, &target(2, None, "h"));
    assert_ne!(w1, w2, "두 스레드가 한 폴더를 나눠 쓰지 않는다");
    assert_eq!(
        workspace_of(&m, &target(1, None, "h")),
        w1,
        "같은 스레드는 같은 폴더"
    );
    for w in [&w1, &w2] {
        let p = std::path::Path::new(w);
        assert!(p.is_dir() && p.starts_with(&m.cfg.workspace_base_dir));
    }
}

fn git_init(dir: &std::path::Path) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["init", "-q"])
        .status()
        .expect("git")
        .success();
    assert!(ok, "git init");
}

/// avcs 가 PATH 에 없는 기기 — 정의에 `workingDir` 가 있어도 멘션이 지어지고, 두 스레드가 그 저장소의 코드를 따로 받는다.
/// PATH 를 비운 자식 프로세스에서 돈다(이 프로세스의 env 를 바꾸면 나란히 도는 시험이 흔들린다).
#[cfg(unix)]
#[test]
fn working_dir_without_avcs_still_builds_the_turn() {
    const CHILD: &str = "HK_TEST_NO_AVCS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let bin = std::env::temp_dir().join(format!("hk-noavcs-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin);
        std::fs::create_dir_all(&bin).unwrap();
        // git 만 있는 PATH.
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("git"))
            .find(|p| p.is_file())
            .expect("git");
        std::os::unix::fs::symlink(git, bin.join("git")).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "working_dir_without_avcs_still_builds_the_turn",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("PATH", &bin)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&bin);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{text}");
        assert!(text.contains("1 passed"), "자식이 이 시험을 돌았다: {text}");
        return;
    }
    let (m, l, root) = maker("noavcs");
    let repo = root.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_init(&repo);
    std::fs::write(repo.join("a.txt"), "code").unwrap();
    for args in [
        &["add", "."][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "c",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    *l.working_dir.lock().unwrap() = Some(repo.to_string_lossy().into_owned());
    let w1 = PathBuf::from(workspace_of(&m, &target(1, None, "h")));
    let w2 = PathBuf::from(workspace_of(&m, &target(2, None, "h")));
    for w in [&w1, &w2] {
        assert_eq!(std::fs::read_to_string(w.join("a.txt")).unwrap(), "code");
    }
    assert!(w1 != w2 && w1 != repo && w2 != repo, "스레드마다 따로");
}

/// N2 — 보통 멘션 턴은 세션 기록을 쓰지 않는다. 그래도 지문은 그 턴의 작업 폴더에서 떠져 칸(`Some`)이 실린다.
#[test]
fn the_work_folder_mark_needs_no_session_record() {
    let (m, _l, _root) = maker("mark");
    let resolve = m.mark_resolver();
    let mut with_work = target(1, None, "h");
    with_work.work_id = Some("w1".into());
    for (t, key) in [(target(1, None, "h"), "c1/t1"), (with_work, "c1/t1#w1")] {
        assert!(resolve(key).base.is_empty(), "부품을 짓기 전 — 모름");
        let ws = PathBuf::from(workspace_of(&m, &t));
        assert!(m.store.get(key).is_none(), "세션 기록이 없다");
        assert_eq!(resolve(key).base, vec![ws.clone()]);
        let quiet = resolve(key).start();
        assert_eq!(quiet.finish(&[]), Some(false), "그대로면 false 가 실린다");
        let busy = resolve(key).start();
        git_init(&ws);
        assert_eq!(busy.finish(&[]), Some(true), "달라지면 true 가 실린다");
    }
    assert!(
        resolve("c2/t2").base.is_empty(),
        "다른 스레드는 그대로 모름"
    );
}

/// N2 — 세션 기록이 있으면 턴은 그 기록의 폴더에서 돈다(`prepare_turn`). 지문도 같은 폴더를 본다.
#[test]
fn the_work_folder_mark_follows_the_session_record_when_there_is_one() {
    let (m, _l, root) = maker("markrec");
    let old = root.0.join("ws/old-folder");
    std::fs::create_dir_all(&old).unwrap();
    m.store
        .put(
            "c1/t1",
            crate::session_store::SessionRecord {
                workspace_dir: old.to_string_lossy().into_owned(),
                session_id: None,
                harness: AgentHarness::ClaudeCode,
                last_fed_seq: 0,
                turns_run: 0,
                claude_account: None,
                claude_pool: None,
                unseen_own_after_seq: None,
                canceled_by: None,
                parked: Default::default(),
                asker: None,
                sandboxed: false,
            },
        )
        .unwrap();
    // 쓴 때도 그 폴더에 적힌다.
    let refs = crate::clone_cleanup::refs_file(&old).unwrap();
    std::fs::create_dir_all(refs.parent().unwrap()).unwrap();
    let long_ago = std::time::SystemTime::UNIX_EPOCH;
    std::fs::File::create(&refs)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    workspace_of(&m, &target(1, None, "h"));
    assert_eq!(m.mark_resolver()("c1/t1").base, vec![old]);
    let used = std::fs::metadata(&refs).unwrap().modified().unwrap();
    assert!(used > long_ago);
}

fn argv_system() -> SystemInputs {
    SystemInputs {
        handle: "agent".into(),
        channel_name: "general".into(),
        instructions: String::new(),
        guide: String::new(),
        memory: crate::memory_pin::MemoryContext::Unavailable,
        read_only: false,
        turn_budget_ms: None,
        merge: Some(crate::mention_parts::MergeInputs {
            operator_bin: "/op".into(),
            repos: vec!["o/r".into()],
            approved: vec![],
        }),
        permissions: Some(crate::mention_parts::PermissionInputs {
            reach: None,
            tool_allows: vec!["Bash(git status)".into()],
            ..Default::default()
        }),
        api: Some(crate::mention_parts::ApiInputs {
            operator_bin: "/op".into(),
            connectors: vec!["conn-1".into()],
            delegatable: vec!["deleg-1".into()],
        }),
        secret_create: false,
        lane_model: None,
    }
}

/// security L3d ①: 명령 칸은 그 멘션의 것 — 허용 도구·머지 저장소·API 는 지시문 입력에서, 모델·effort 는 그 멘션 읽기에서.
/// 허용 도구가 실제 argv 에 실린다.
#[test]
fn argv_carries_this_mentions_tool_allows_repos_api_and_model() {
    use crate::turn_command::{TurnCommandOptions, build_turn_command};
    let sys = argv_system();
    let argv = owned_argv(
        "c/t",
        AgentHarness::ClaudeCode,
        false,
        Some("opus".into()),
        Some("high".into()),
    );
    let mut base = TurnCommandOptions::new(
        AgentHarness::ClaudeCode,
        crate::turn_preset::TurnMode::Mention,
        MentionPermission::Auto,
        "/op",
    );
    base.mcp_config_path = "/m.json";
    base.session_id = Some("sid");
    let o = crate::mention_parts::with_argv(&base, &sys, &argv);
    assert_eq!(o.tool_allows, ["Bash(git status)".to_string()]);
    assert_eq!(o.merge_repos, ["o/r".to_string()]);
    assert_eq!(o.api_connectors, ["conn-1".to_string()]);
    assert_eq!(o.api_delegatable, ["deleg-1".to_string()]);
    assert_eq!((o.model, o.effort), (Some("opus"), Some("high")));
    let plan = build_turn_command(
        &o,
        &std::collections::BTreeMap::new(),
        std::path::Path::new("/h"),
    )
    .unwrap();
    assert!(
        plan.args.iter().any(|a| a == "Bash(git status)"),
        "허용 도구가 argv 에 있다: {:?}",
        plan.args
    );
    assert!(plan.args.iter().any(|a| a == "opus"), "모델이 argv 에 있다");
}

/// security L3d ①: 이름을 하네스에게 물어야 하는 하네스(pi)는 읽기 전용 목록을 아직 못 지어 **띄우지 않는다** — 빈 목록·내장
/// 도구만 여는 기본값으로 우회하지 않는다. 글롭 하네스(omp)는 묻지 않고 짓는다. 읽기 전용이 아니면 목록은 없다.
#[test]
fn readonly_list_is_never_defaulted_to_launch() {
    use crate::turn_command::{TurnCommandError, TurnCommandOptions, build_turn_command};
    let argv = owned_argv("c/t", AgentHarness::Pi, true, None, None);
    assert_eq!(argv.readonly_tool_list, None);
    let mut base = TurnCommandOptions::new(
        AgentHarness::Pi,
        crate::turn_preset::TurnMode::Mention,
        MentionPermission::Readonly,
        "/op",
    );
    base.mcp_config_path = "/m.json";
    base.session_id = Some("sid");
    base.pi_home = Some(std::path::Path::new("/pi"));
    let mut sys = argv_system();
    sys.read_only = true;
    let o = crate::mention_parts::with_argv(&base, &sys, &argv);
    let r = build_turn_command(
        &o,
        &std::collections::BTreeMap::new(),
        std::path::Path::new("/h"),
    );
    assert!(
        matches!(r, Err(TurnCommandError::ReadonlyToolListMissing(_))),
        "{:?}",
        r.err()
    );
    assert!(
        owned_argv("c/t", AgentHarness::Omp, true, None, None)
            .readonly_tool_list
            .is_some()
    );
    assert_eq!(
        owned_argv("c/t", AgentHarness::Omp, false, None, None).readonly_tool_list,
        None
    );
}

/// security C6 전 P1: 하네스는 그 멘션이 읽은 정의에서 — 기본값이 없다. codex 정의면 codex 로 짓고, 없거나 모르는 값이면
/// 짓지 않는다(패닉 → 몸통 지킴이 놓는다). 패닉 문구에는 값이 없다.
#[test]
fn harness_comes_from_this_mentions_definition_without_default() {
    assert_eq!(
        harness_of(&json!({"harness": "codex"})),
        AgentHarness::Codex
    );
    assert_eq!(
        harness_of(&json!({"harness": "claude-code"})),
        AgentHarness::ClaudeCode
    );

    let (m, _l, _root) = maker("def-harness");
    let t = target(1, None, "h");
    let clients = m.clients();
    let book = LeaseBook::default();
    let mut reads = read_mention(&clients, &t).unwrap();
    reads.def["harness"] = json!("codex");
    let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(&m, &t, &reads);
    assert_eq!(ctx.harness, AgentHarness::Codex);
    let system = system_inputs(&reads, &t, ctx);
    let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, &t, reads, system);
    assert_eq!(i.base.harness, AgentHarness::Codex, "명령도 정의의 하네스");

    for def in [json!({}), json!({"harness": "--evil-not-a-harness"})] {
        let r = std::panic::catch_unwind(|| harness_of(&def));
        let msg = r
            .err()
            .and_then(|e| {
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            })
            .expect("패닉해야 한다");
        assert!(!msg.contains("evil"), "값을 싣지 않는다: {msg}");
    }
}

/// c1: 기동 때 정한 codex 격리 홈이 턴 부품까지 간다 — 빠지면 codex 턴은 `codex_home_missing` 으로 안 뜬다(사람 홈으로는 안 간다).
#[test]
fn codex_home_reaches_turn_parts() {
    let (mut m, _l, root) = maker("codex-home");
    let t = target(1, None, "h");
    let parts_home = |m: &RunnerMaker<&'static Link>| {
        let clients = m.clients();
        let book = LeaseBook::default();
        let mut reads = read_mention(&clients, &t).unwrap();
        reads.def["harness"] = json!("codex");
        let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(m, &t, &reads);
        let system = system_inputs(&reads, &t, ctx);
        let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, &t, reads, system);
        let parts = (i.build_parts)(bundle(m));
        (parts.codex_home.clone(), parts.codex.is_some())
    };
    assert_eq!(parts_home(&m), (None, false), "정하지 않으면 없다");
    let home = root.0.join("state/codex-home");
    m.set_codex(crate::codex_prep::CodexPrep {
        home: home.clone(),
        sync_auth: true,
        env: Default::default(),
        pin: None,
    });
    assert_eq!(parts_home(&m), (Some(home), true));
}

/// o1: 기동 때 정한 opencode 홈·준비가 턴 부품까지 간다.
#[test]
fn opencode_home_reaches_turn_parts() {
    let (mut m, _l, root) = maker("oc-home");
    let t = target(1, None, "h");
    let parts_home = |m: &RunnerMaker<&'static Link>| {
        let clients = m.clients();
        let book = LeaseBook::default();
        let mut reads = read_mention(&clients, &t).unwrap();
        reads.def["harness"] = json!("opencode");
        let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(m, &t, &reads);
        let system = system_inputs(&reads, &t, ctx);
        let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, &t, reads, system);
        let parts = (i.build_parts)(bundle(m));
        (parts.opencode_home.clone(), parts.opencode.is_some())
    };
    assert_eq!(parts_home(&m), (None, false));
    let home = root.0.join("state/opencode-home");
    m.set_opencode(crate::opencode_prep::OpencodePrep {
        home: home.clone(),
        lane: false,
        mcp_config_path: root.0.join("state/mcp.json"),
        user_xdg_config: None,
        user_xdg_data: None,
        user_home: root.0.join("home"),
        skills_dir: None,
        pool_account: false,
    });
    assert_eq!(parts_home(&m), (Some(home), true));
}

/// ③'': 정의의 `chromeEnabled` 와 이 머신 값(`HARKROOM_CHROME_HOST`)이 **둘 다** 켜졌을 때만 실제 argv 에 `--chrome` — 정본
/// `chromeTurnFor(def, deps.chromeHost)`. 읽기 전용 멘션은 늘 닫는다. 닫힐 때도 `--no-chrome` 을 명시한다.
#[test]
fn chrome_opens_only_when_definition_and_host_both_allow() {
    use crate::turn_command::build_turn_command;
    let t = target(1, None, "h");
    let cases = [
        (true, json!(true), "auto", true),
        (false, json!(true), "auto", false),
        (true, json!(false), "auto", false),
        (true, Value::Null, "auto", false),
        (true, json!("true"), "auto", false),
        (true, json!(true), "readonly", false),
    ];
    for (host, enabled, perm, want) in cases {
        let (mut m, _l, _root) = maker("chrome");
        m.cfg.chrome_host = host;
        let clients = m.clients();
        let book = LeaseBook::default();
        let mut reads = read_mention(&clients, &t).unwrap();
        if !enabled.is_null() {
            reads.def["chromeEnabled"] = enabled.clone();
        }
        reads.def["mentionPermission"] = json!(perm);
        let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(&m, &t, &reads);
        let system = system_inputs(&reads, &t, ctx);
        let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, &t, reads, system);
        let parts = (i.build_parts)(bundle(&m));
        let case = format!("host={host} chromeEnabled={enabled} perm={perm}");
        assert_eq!(parts.base.chrome, want, "{case}");
        let mut o = parts.base.clone();
        o.session_id = Some("sid");
        let plan = build_turn_command(
            &o,
            &std::collections::BTreeMap::new(),
            std::path::Path::new("/h"),
        )
        .unwrap();
        let (on, off) = (
            plan.args.iter().filter(|a| *a == "--chrome").count(),
            plan.args.iter().filter(|a| *a == "--no-chrome").count(),
        );
        assert_eq!(
            (on, off),
            if want { (1, 0) } else { (0, 1) },
            "{case}: {:?}",
            plan.args
        );
    }
}

/// P2a C 꺼짐 골든 — 작업 id 가 없으면(스위치 꺼짐: admit 이 `work_id` 를 채우지 않는다) 턴 키·감시 키·작업 폴더가
/// 옛 `채널/뿌리` 그대로다. 작업 id 가 있을 때만 `#작업` 이 붙고 폴더가 따로 난다.
#[test]
fn work_key_off_keeps_old_turn_key_and_workspace() {
    let (m, _l, _root) = maker("wkoff");
    let off = target(1, None, "h");
    let b = build(&m, &off, "turn-1");
    assert_eq!(b.key, "c1/t1", "꺼짐: 턴 키는 옛 키");
    assert_eq!(b.watch.0, "c1/t1", "꺼짐: 감시 키도 옛 키");
    assert_eq!(b.after.0, "c1/t1", "꺼짐: 뒷정리 키도 옛 키");
    assert_eq!(b.parts.0, "c1/t1", "꺼짐: 세션 키도 옛 키");
    let w_off = workspace_of(&m, &off);
    let w_empty = workspace_of(
        &m,
        &MentionTarget {
            work_id: Some(String::new()),
            ..target(1, None, "h")
        },
    );
    assert_eq!(w_off, w_empty, "빈 작업 id 는 없는 것과 같다");

    let on = MentionTarget {
        work_id: Some("w1".into()),
        ..target(1, None, "h")
    };
    let b_on = build(&m, &on, "turn-2");
    assert_eq!(b_on.key, "c1/t1#w1");
    assert_eq!(b_on.parts.0, "c1/t1#w1");
    assert_ne!(workspace_of(&m, &on), w_off, "작업 턴은 폴더가 따로");
}

/// 빈 계정 뿌리로 그 하네스의 계정 축을 하나 세운다(계정 없음 — 축만 본다).
fn empty_hub(
    root: &std::path::Path,
    h: harkroom_accounts::AccountHarness,
) -> crate::account_lane::AccountLaneHub {
    let env = std::collections::BTreeMap::from([(
        h.accounts_dir_env().to_string(),
        root.join(h.as_str()).to_string_lossy().into_owned(),
    )]);
    let source = crate::account_lane::LaneSource::harness_from_env(
        h,
        &env,
        std::path::Path::new("/nonexistent-home"),
        "00000000-0000-4000-8000-000000000001",
    );
    let store = Arc::new(crate::session_store::SessionStore::new(
        root.join(format!("{}-sessions.json", h.as_str())),
    ));
    crate::account_lane::AccountLaneHub::start(source, store, Arc::new(|_l: &str| {})).unwrap()
}

/// H11c-2 C nit (security s146 「끝까지」) — claude 축이 붙은 러너에서도 opencode·kilo·pi 는 **자기 축이 붙지 않았으면 `None`**
/// 이다(claude 축으로 떨어지지 않는다 — 인증 실패 표식이 claude 계정 폴더에 서지 않고, claude 계정 회전이 그 세션을 끊지 않는다).
/// 자기 축을 붙이면 그 축이고, omp(꺼짐)는 붙여도 `None` 이다.
#[test]
fn hub_for_never_falls_back_to_claude_hub() {
    use crate::adapter::AgentHarness as H;
    use harkroom_accounts::AccountHarness as A;
    let (mut m, _l, root) = maker("hubfor");
    m.set_accounts(empty_hub(&root.0, A::Claude));
    let claude = Arc::clone(m.hub_for(H::ClaudeCode).expect("claude 축"));
    for h in [H::Opencode, H::Kilo, H::Pi, H::Omp] {
        assert!(m.hub_for(h).is_none(), "{h:?}: 자기 축 없음 → None");
    }
    for (h, ah) in [
        (H::Opencode, A::Opencode),
        (H::Kilo, A::Kilo),
        (H::Pi, A::Pi),
        (H::Omp, A::Omp),
    ] {
        m.set_pool_accounts(ah, empty_hub(&root.0, ah));
        match h {
            H::Omp => assert!(m.hub_for(h).is_none(), "omp 는 꺼져 있다(D s148)"),
            _ => {
                let got = m.hub_for(h).expect("자기 축");
                assert!(!Arc::ptr_eq(got, &claude), "{h:?}: claude 축이 아니다");
            }
        }
    }
    // 같은 계정 축(opencode·kilo 는 하네스가 달라도 각자 축)이 서로 섞이지 않는다.
    assert!(!Arc::ptr_eq(
        m.hub_for(H::Opencode).unwrap(),
        m.hub_for(H::Kilo).unwrap()
    ));
}

/// 부른 스킬 보고가 이 에이전트 묶음의 `/skills/usage` 로 이어져 있다 — 닫개가 비면 사용 기록이 조용히 사라진다.
#[test]
fn skill_use_report_is_wired_to_the_makers_bundle() {
    let (m, l, _root) = maker("skilluse");
    let t = target(1, None, "h");
    let clients = m.clients();
    let book = LeaseBook::default();
    let reads = read_mention(&clients, &t).unwrap();
    let ctx = <RunnerMaker<_> as CallMaker<_, Sink>>::system_context(&m, &t, &reads);
    let system = system_inputs(&reads, &t, ctx);
    let i: CallInputs<'_, _, Sink> = m.call_inputs(&clients, &book, &t, reads, system);
    let parts = (i.build_parts)(bundle(&m));
    let report = parts.record_skill_use.as_ref().expect("보고 닫개");
    report(&["deploy".to_string()]).unwrap();
    assert_eq!(l.saw("/skills/usage"), 1);
}

/// 세션 정보의 `causeMessageId` 는 이 멘션의 글 id 다 — 턴 임대를 청할 때 내는 값(`acquire_lease(target.mention_id)`)과 같아야
/// 서버가 세션과 임대를 잇는다.
#[test]
fn the_session_carries_the_mention_id_the_lease_is_asked_with() {
    let (mut m, _link, _root) = maker("cause");
    let relay = crate::relay_session::RelaySessions::new(None, Box::new(|_| {}));
    m.set_relay(Arc::clone(&relay));
    let t = target(1, None, "u1");
    let slot = crate::turn_attempt_account::LiveSlot::default();
    let _h =
        <RunnerMaker<_> as CallMaker<_, Sink>>::open_relay(&m, &slot, &t, AgentHarness::ClaudeCode)
            .unwrap();
    let info = relay.announce().remove(0);
    assert_eq!(info["causeMessageId"], t.mention_id.as_str());
    assert_eq!(info["mode"], "mention");
}
