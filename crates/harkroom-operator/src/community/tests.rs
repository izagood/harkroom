use super::*;
use crate::assignments::AssignmentOptions;
use crate::forward::HttpReply;
use harkroom_proto::p2::CredentialScope;
use serde_json::json;

#[derive(Default)]
struct Fake {
    spawns: Mutex<Vec<(String, String)>>,
    expects: Mutex<Vec<(String, String)>>,
    restarts_seen: Mutex<u32>,
    signals: Mutex<Vec<Sig>>,
    owner: Mutex<Option<String>>,
    alive: Mutex<bool>,
    /// 자동으로 받을까의 답.
    auto: Mutex<Option<LocalAgent>>,
    released: Mutex<Vec<String>>,
    alive_at_release: Mutex<Vec<bool>>,
    auto_ids: Mutex<Vec<String>>,
    /// 지금 이 기기의 로컬 칸(모든 에이전트에 같은 답).
    entry: Mutex<Option<LocalAgent>>,
    /// 작업 스레드를 세워 둘 자리 — 시험이 프레임 순서를 정한다.
    mcp_gate: Mutex<Option<Gate>>,
    consent_gate: Mutex<Option<Gate>>,
    combo_gate: Mutex<Option<Gate>>,
    owner_gate: Mutex<Option<Gate>>,
    /// 자동으로 받을지 물은 에이전트.
    consents: Mutex<Vec<String>>,
    tasks: Mutex<Vec<Task>>,
}

/// 닿았음을 알리고, 열어 줄 때까지 기다린다.
struct Gate {
    reached: Sender<()>,
    open: std::sync::mpsc::Receiver<()>,
}

fn gate() -> (Gate, std::sync::mpsc::Receiver<()>, Sender<()>) {
    let (reached, at) = channel();
    let (go, open) = channel();
    (Gate { reached, open }, at, go)
}

fn stop_at(slot: &Mutex<Option<Gate>>) {
    let g = lock(slot).take();
    if let Some(g) = g {
        let _ = g.reached.send(());
        let _ = g.open.recv_timeout(WAIT);
    }
}

impl AssignmentDeps for Fake {
    fn spawn(
        &self,
        agent_id: &str,
        _env: &BTreeMap<String, String>,
        runner_id: &str,
        _pick: crate::runner_pick::RunnerPick,
    ) -> Result<SpawnResult, SpawnError> {
        lock(&self.spawns).push((agent_id.into(), runner_id.into()));
        *lock(&self.alive) = true;
        Ok(SpawnResult {
            spawned: true,
            pid: 42,
            runner_id: runner_id.into(),
        })
    }
    fn signal(&self, _agent_id: &str, sig: Sig) -> bool {
        lock(&self.signals).push(sig);
        *lock(&self.restarts_seen) += 1;
        *lock(&self.alive) = false;
        true
    }
    fn is_alive(&self, _agent_id: &str) -> bool {
        *lock(&self.alive)
    }
    fn list_runners(&self) -> Vec<Value> {
        vec![]
    }
    fn link_expect(&self, r: &str, a: &str, _s: &str) {
        lock(&self.expects).push((r.into(), a.into()));
    }
    fn link_forget(&self, _r: &str) {}
    fn operator_owner_id(&self) -> Option<String> {
        stop_at(&self.owner_gate);
        lock(&self.owner).clone()
    }
    fn auto_consent(&self, d: &AgentDefinition, _had: Option<LocalAgent>) -> Option<LocalAgent> {
        lock(&self.consents).push(d.agent_id.clone());
        stop_at(&self.consent_gate);
        let got = lock(&self.auto).clone();
        // 실물처럼 받으면 칸을 적는다.
        if got.is_some() {
            lock(&self.auto_ids).push(d.agent_id.clone());
        }
        got
    }
    fn auto_release(&self, agent_id: &str) {
        // 칸을 지울 때 러너가 이미 신호를 받았는지도 적는다 — 순서가 뒤집히면 이어받은 러너가 남는다.
        lock(&self.released).push(agent_id.into());
        lock(&self.alive_at_release).push(*lock(&self.alive));
        lock(&self.auto_ids).retain(|a| a != agent_id);
    }
    fn local_entry(&self, _agent_id: &str) -> Option<LocalAgent> {
        lock(&self.entry).clone()
    }
    fn auto_agents(&self) -> Vec<String> {
        lock(&self.auto_ids).clone()
    }
    fn mcp_config(&self, _d: &AgentDefinition) -> Result<String, String> {
        stop_at(&self.mcp_gate);
        Ok("/cfg/mcp.json".into())
    }
    fn schedule(&self, task: Task, _ms: u64) -> Cancel {
        lock(&self.tasks).push(task);
        Box::new(|| {})
    }
    fn log(&self, _line: &str) {}
    fn now_ms(&self) -> u64 {
        0
    }
    fn combo_boot(&self, _agent_id: &str) -> Result<crate::assignments::ComboWant, String> {
        stop_at(&self.combo_gate);
        Err("묻지 못함".into())
    }
}

fn def(id: &str, scope: CredentialScope, owner: Option<&str>) -> AgentDefinition {
    AgentDefinition {
        agent_id: id.into(),
        handle: "bot".into(),
        harness: "claude".into(),
        instructions: String::new(),
        model: None,
        effort: None,
        mention_permission: "anyone".into(),
        working_dir_default: None,
        credential_scope: scope,
        owner_account_id: owner.map(str::to_string),
        mcp_servers: vec![],
        runner_pool: false,
        line_pools: vec![],
    }
}

type Sent = Arc<Mutex<Vec<OperatorToServerFrame>>>;

fn setup() -> (Arc<Fake>, Arc<AssignmentFrames>, Sent) {
    let f = Arc::new(Fake::default());
    let r = AssignmentReconciler::new(f.clone(), AssignmentOptions::new("/run/op.sock", "/bin/op"));
    let sent: Sent = Arc::default();
    let s2 = Arc::clone(&sent);
    let frames = AssignmentFrames::start(
        r,
        "https://h.example".into(),
        Arc::new(move |fr| {
            lock(&s2).push(fr);
            true
        }),
        Box::new(|| "notice-id".into()),
    );
    (f, frames, sent)
}

fn assign(d: AgentDefinition) -> ServerToOperatorFrame {
    ServerToOperatorFrame::Assign {
        agent_id: d.agent_id.clone(),
        definition: d,
    }
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn assign_needs_local_consent_then_spawns_with_expected_id() {
    let (f, frames, sent) = setup();
    let none = |_: &str| None;
    assert!(frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &none));
    assert!(frames.flush(WAIT));
    assert!(
        lock(&f.spawns).is_empty(),
        "로컬 설정에 없으면 띄우지 않는다"
    );
    assert!(!frames.is_assigned("a1"));
    // 거절은 서버에 사유로 남는다 — 화면이 「돈다」로 세지 않게.
    let told = std::mem::take(&mut *lock(&sent));
    assert!(matches!(
        &told[..],
        [OperatorToServerFrame::RunnerExited { reason: Some(r), agent_id: Some(a), .. }]
            if r == LOCAL_CONSENT_MISSING && a == "a1"
    ));

    let some = |_: &str| Some(LocalAgent::default());
    frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &some);
    assert!(frames.flush(WAIT));
    let spawns = lock(&f.spawns).clone();
    assert_eq!(spawns.len(), 1);
    // 링크에 적은 id 와 띄운 id 가 같다(#1890).
    assert_eq!(lock(&f.expects)[0], (spawns[0].1.clone(), "a1".into()));
    assert!(frames.is_assigned("a1"));
    assert!(lock(&sent).is_empty());
}

#[test]
fn frame_agent_must_match_definition_agent() {
    let (f, frames, sent) = setup();
    // a1 은 로컬 설정에 있다 — 그러나 정의는 b2 다. a1 의 동의로 b2 를 띄우면 안 된다(security #1892).
    let local = |id: &str| (id == "a1").then(LocalAgent::default);
    let frame = ServerToOperatorFrame::Assign {
        agent_id: "a1".into(),
        definition: def("b2", CredentialScope::Community, None),
    };
    assert!(frames.on_frame(&frame, &local));
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty());
    assert!(!frames.is_assigned("a1"));
    assert!(!frames.is_assigned("b2"));
    assert!(lock(&sent).is_empty());
}

#[test]
fn refused_assign_tells_server_with_reason() {
    let (f, frames, sent) = setup();
    *lock(&f.owner) = Some("me".into());
    let some = |_: &str| Some(LocalAgent::default());
    frames.on_frame(
        &assign(def("a2", CredentialScope::Personal, Some("someone-else"))),
        &some,
    );
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty());
    assert!(!frames.is_assigned("a2"));
    let sent = lock(&sent).clone();
    assert_eq!(sent.len(), 1);
    match &sent[0] {
        OperatorToServerFrame::RunnerExited {
            runner_id,
            code,
            reason,
            agent_id,
        } => {
            assert_eq!(runner_id, "notice-id");
            assert_eq!(*code, None);
            assert!(reason.as_deref().is_some_and(|r| !r.is_empty()));
            assert_eq!(agent_id.as_deref(), Some("a2"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn refused_assign_does_not_count_as_an_attached_owner_agent() {
    // security L1: 거절된 배정의 주인을 「이 커뮤니티에 붙은 주인 에이전트」로 치면 gh 보고가 머신 값(logins)을 싣는다.
    let (f, frames, _sent) = setup();
    *lock(&f.owner) = Some("me".into());
    let some = |_: &str| Some(LocalAgent::default());
    frames.on_frame(
        &assign(def("a2", CredentialScope::Personal, Some("someone-else"))),
        &some,
    );
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty(), "거절됐다");
    assert!(!frames.own_agent_attached(Some("someone-else")));

    // 받아들인 배정은 그대로 센다.
    frames.on_frame(
        &assign(def("a3", CredentialScope::Community, Some("me"))),
        &some,
    );
    assert!(frames.flush(WAIT));
    assert!(frames.own_agent_attached(Some("me")));
}

#[test]
fn mcp_names_come_only_from_accepted_assignments() {
    let (_f, frames, _sent) = setup();
    let local = |id: &str| (id != "ghost").then(LocalAgent::default);
    let with = |id: &str, names: &[&str]| {
        let mut d = def(id, CredentialScope::Community, None);
        d.mcp_servers = names.iter().map(|n| n.to_string()).collect();
        assign(d)
    };
    let names = || frames.mcp_names().into_iter().collect::<Vec<_>>();
    frames.on_frame(&with("a1", &["remote", "jira"]), &local);
    frames.on_frame(&with("a2", &["remote"]), &local);
    // 이 기기의 로컬 설정에 없어 거절되는 배정.
    frames.on_frame(&with("ghost", &["ghost-mcp"]), &local);
    assert!(frames.flush(WAIT));
    assert_eq!(names(), ["jira", "remote"]);
    assert!(frames.mcp_names_of("a1").contains("jira"));
    assert!(!frames.mcp_names_of("a2").contains("jira"));
    assert!(frames.mcp_names_of("ghost").is_empty());
    // 에이전트에서 끄면 새 정의가 온다 — 옛 이름이 남지 않는다.
    frames.on_frame(&with("a1", &[]), &local);
    assert!(frames.flush(WAIT));
    assert_eq!(names(), ["remote"]);
    frames.on_frame(
        &ServerToOperatorFrame::Unassign {
            agent_id: "a2".into(),
            drain: false,
        },
        &local,
    );
    assert!(names().is_empty());
}

#[test]
fn restart_runs_after_preceding_assign_and_unassign_stops_exit_routing() {
    let (f, frames, _sent) = setup();
    let some = |_: &str| Some(LocalAgent::default());
    frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &some);
    // 같은 큐 — assign 이 끝난 뒤에 restart 가 돈다(TS assignsInFlight).
    frames.on_frame(
        &ServerToOperatorFrame::AgentRestart {
            agent_id: "a1".into(),
        },
        &some,
    );
    assert!(frames.flush(WAIT));
    assert!(
        *lock(&f.restarts_seen) >= 1,
        "restart 가 러너에 SIGTERM 을 보냈다"
    );

    frames.on_frame(
        &ServerToOperatorFrame::Unassign {
            agent_id: "a1".into(),
            drain: false,
        },
        &some,
    );
    assert!(!frames.is_assigned("a1"));
    assert!(frames.flush(WAIT));
    // 배정이 아니면 종료를 조정기로 넘기지 않는다(넘겨도 조정기가 거르지만 여기서 먼저 거른다).
    frames.on_runner_exit("a1", Some(1), None);
}

#[test]
fn other_frames_are_not_taken() {
    let (_f, frames, _sent) = setup();
    let none = |_: &str| None;
    assert!(!frames.on_frame(
        &ServerToOperatorFrame::RunnerKill {
            runner_id: "r".into()
        },
        &none
    ));
}

#[test]
fn owner_cell_waits_and_times_out() {
    let c = Arc::new(OwnerCell::default());
    assert_eq!(
        c.wait(Duration::from_millis(20)),
        None,
        "읽는 중이면 시한 뒤 모른다"
    );
    let c2 = Arc::clone(&c);
    let h = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        c2.set(0, Some("o1".into()));
    });
    assert_eq!(c.wait(WAIT), Some("o1".into()));
    h.join().unwrap();
    c.set(0, None);
    assert_eq!(c.wait(WAIT), None, "답이 「없음」이면 바로 None");
    let turn = c.begin();
    assert_eq!(c.wait(Duration::from_millis(10)), None);
    // 앞 연결의 늦은 답은 지금 읽기를 덮지 않는다.
    assert!(!c.set(0, Some("old".into())));
    assert!(c.set(turn, Some("o2".into())));
    // 끊겨도 읽은 값은 남는다.
    c.stop();
    assert_eq!(c.wait(WAIT), Some("o2".into()));
}

/// 500 한 번이 다음 접속까지 굳지 않는다 — 간격을 늘리며 다시 묻고, 읽으면 알린 뒤 끝난다.
#[test]
fn owner_is_asked_again_until_known() {
    let cell = OwnerCell::default();
    let turn = cell.begin();
    let (reads, known) = (Mutex::new(0), Mutex::new(0));
    let slept = Mutex::new(vec![]);
    read_owner_until_known(
        &cell,
        turn,
        &|| {
            *lock(&reads) += 1;
            (*lock(&reads) == 10).then(|| "me".to_string())
        },
        &|d| {
            assert_eq!(cell.wait(WAIT), None, "모르는 동안은 바로 「모른다」");
            lock(&slept).push(d.as_secs());
        },
        &|| *lock(&known) += 1,
    );
    assert_eq!(*lock(&slept), [1, 2, 4, 8, 16, 32, 60, 60, 60]);
    assert_eq!(*lock(&known), 1);
    assert_eq!(cell.wait(WAIT), Some("me".into()));
}

#[test]
fn owner_retry_stops_when_the_link_closes() {
    let cell = OwnerCell::default();
    let turn = cell.begin();
    let reads = Mutex::new(0);
    read_owner_until_known(
        &cell,
        turn,
        &|| {
            *lock(&reads) += 1;
            None
        },
        &|_| cell.stop(),
        &|| panic!("읽은 적이 없다"),
    );
    assert_eq!(*lock(&reads), 1);
}

/// 소유자를 못 읽어 거절한 배정은, 읽히면 서버가 다시 보내지 않아도 뜬다.
#[test]
fn assigns_refused_for_unknown_owner_run_once_it_is_known() {
    let (f, frames, sent) = setup();
    let some = |_: &str| Some(LocalAgent::default());
    *lock(&f.entry) = Some(LocalAgent::default());
    for (id, owner) in [("mine", "me"), ("theirs", "you"), ("gone", "me")] {
        frames.on_frame(
            &assign(def(id, CredentialScope::Personal, Some(owner))),
            &some,
        );
    }
    frames.on_frame(&synced(&["mine", "theirs", "gone"]), &some);
    assert!(frames.flush(WAIT));
    let reasons = || -> Vec<String> {
        std::mem::take(&mut *lock(&sent))
            .into_iter()
            .filter_map(|f| match f {
                OperatorToServerFrame::RunnerExited { reason, .. } => reason,
                _ => None,
            })
            .collect()
    };
    assert_eq!(reasons(), [OWNER_UNKNOWN; 3]);
    // 아직 모르면 되풀이해 알리지 않는다.
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert!(reasons().is_empty());
    assert!(lock(&f.spawns).is_empty());

    frames.on_frame(
        &ServerToOperatorFrame::Unassign {
            agent_id: "gone".into(),
            drain: false,
        },
        &some,
    );
    *lock(&f.owner) = Some("me".into());
    frames.recheck();
    frames.recheck();
    assert!(frames.flush(WAIT));
    let spawned: Vec<String> = lock(&f.spawns).iter().map(|(a, _)| a.clone()).collect();
    assert_eq!(spawned, ["mine"]);
    assert!(frames.is_assigned("mine"));
    // 남의 에이전트는 여전히 거절한다.
    assert_eq!(reasons(), ["personal_on_foreign_operator"]);
}

/// 주인을 모르는 채 온 배정을 거절시킨 뒤의 상태 — 묶음 끝(`assign.synced`)은 오지 않았다.
fn refused_without_synced(ids: &[&str]) -> (Arc<Fake>, Arc<AssignmentFrames>, Sent) {
    let (f, frames, sent) = setup();
    *lock(&f.entry) = Some(LocalAgent::default());
    for id in ids {
        frames.on_frame(
            &assign(def(id, CredentialScope::Personal, Some("me"))),
            &|_| Some(LocalAgent::default()),
        );
    }
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty());
    assert_eq!(lock(&sent).len(), ids.len(), "거절을 알린다");
    (f, frames, sent)
}

fn owner_becomes_known(f: &Fake, frames: &AssignmentFrames) {
    *lock(&f.owner) = Some("me".into());
    frames.recheck();
    assert!(frames.flush(WAIT));
}

/// 서버가 묶음 끝을 못 보내도, 이번 연결에서 정의를 받은 배정은 주인이 확인되면 뜬다. 끝이 늦게 와도 두 번 뜨지 않는다.
#[test]
fn an_unknown_owner_refusal_runs_without_the_bundle_end_and_only_once() {
    let (f, frames, _sent) = refused_without_synced(&["a1"]);
    owner_becomes_known(&f, &frames);
    assert_eq!(spawns_of(&f, "a1"), 1);
    assert!(frames.is_assigned("a1"));

    frames.on_frame(&synced(&["a1"]), &|_| Some(LocalAgent::default()));
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "a1"), 1, "늦게 온 묶음 끝");
}

/// 묶음 끝이 없어도 쉬게 했거나 배정에서 뺀 에이전트(둘 다 `unassign` 으로 온다)는 주인이 확인돼도 뜨지 않는다.
#[test]
fn an_agent_put_to_rest_before_the_bundle_end_does_not_run() {
    for drain in [true, false] {
        let (f, frames, _sent) = refused_without_synced(&["rests", "stays"]);
        frames.on_frame(
            &ServerToOperatorFrame::Unassign {
                agent_id: "rests".into(),
                drain,
            },
            &|_| Some(LocalAgent::default()),
        );
        owner_becomes_known(&f, &frames);
        assert_eq!(spawns_of(&f, "rests"), 0, "drain={drain}");
        assert_eq!(spawns_of(&f, "stays"), 1, "drain={drain}");
        assert!(!frames.is_assigned("rests"));
    }
}

/// 앞 연결에서 받은 정의는 묶음 끝 없이 쓰지 않는다 — 끊긴 사이 쉬게 했으면 서버는 정의를 안 보낼 뿐이다.
#[test]
fn a_refusal_from_the_last_link_waits_for_the_new_bundle() {
    let some = |_: &str| Some(LocalAgent::default());
    let (f, frames, _sent) = refused_without_synced(&["rests", "stays"]);
    frames.reset_synced();
    *lock(&f.owner) = Some("me".into());
    frames.on_frame(
        &assign(def("stays", CredentialScope::Personal, Some("me"))),
        &some,
    );
    // 정의의 id 가 다른 배정은 거절된다 — 그것이 옛 정의를 되살리지 않는다.
    frames.on_frame(
        &ServerToOperatorFrame::Assign {
            agent_id: "rests".into(),
            definition: def("other", CredentialScope::Personal, Some("me")),
        },
        &some,
    );
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "rests"), 0);
    assert_eq!(spawns_of(&f, "stays"), 1);
}

/// 자동으로 받는 배정도 같다 — 주인을 몰라 못 받은 것은 묶음 끝 없이 다시 잰다.
#[test]
fn an_auto_assign_is_weighed_again_without_the_bundle_end() {
    let (f, frames, _sent) = setup();
    let none = |_: &str| None;
    frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &none);
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty());
    *lock(&f.auto) = auto_agent();
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "a1"), 1);
    frames.on_frame(&synced(&["a1"]), &none);
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "a1"), 1, "늦게 온 묶음 끝");
}

type Seen = Vec<(String, String, Vec<(String, String)>)>;

struct FakeHttp {
    status: u16,
    body: String,
    seen: Mutex<Seen>,
}

impl Transport for FakeHttp {
    fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        _b: Option<Vec<u8>>,
    ) -> Result<HttpReply, String> {
        lock(&self.seen).push((method.into(), url.into(), headers.to_vec()));
        Ok(HttpReply {
            status: self.status,
            content_type: "application/json".into(),
            body: self.body.clone(),
        })
    }
}

#[test]
fn read_self_reads_owner_only_on_success() {
    let ok = FakeHttp {
        status: 200,
        body: json!({"id": "op1", "ownerAccountId": "acc1"}).to_string(),
        seen: Mutex::default(),
    };
    let tok = "x".repeat(16);
    assert_eq!(
        read_self(&ok, "https://h.example/", &tok),
        Some("acc1".into())
    );
    let seen = lock(&ok.seen).clone();
    assert_eq!(seen[0].0, "GET");
    assert_eq!(seen[0].1, "https://h.example/operators/self");
    assert_eq!(
        seen[0].2,
        vec![("authorization".to_string(), format!("Bearer {tok}"))]
    );
    let denied = FakeHttp {
        status: 401,
        body: "{}".into(),
        seen: Mutex::default(),
    };
    assert_eq!(read_self(&denied, "https://h.example", &tok), None);
    let shape = FakeHttp {
        status: 200,
        body: json!({"ownerAccountId": 7}).to_string(),
        seen: Mutex::default(),
    };
    assert_eq!(read_self(&shape, "https://h.example", &tok), None);
}

#[test]
fn local_agent_of_maps_fields() {
    let l = local_agent_of(
        &json!({"workingDir": "/w", "claudePool": "p", "providerLane": {"x": 1}}),
        false,
    );
    assert_eq!(l.working_dir.as_deref(), Some("/w"));
    assert_eq!(l.claude_pool.as_deref(), Some("p"));
    assert_eq!(l.provider_lane, Some(json!({"x": 1})));
    assert_eq!(local_agent_of(&json!({}), false), LocalAgent::default());
    // 풀 기본값을 켜면 안 적은 에이전트가 풀이 되고, `runnerPool: false` 는 상주로 남는다.
    assert!(local_agent_of(&json!({}), true).pool);
    assert!(!local_agent_of(&json!({"runnerPool": false}), true).pool);
    assert!(local_agent_of(&json!({"runnerPool": true}), false).pool);
}

#[test]
fn scheduled_task_runs_unless_cancelled() {
    let hit = Arc::new(AtomicBool::new(false));
    let h = Arc::clone(&hit);
    let _keep = schedule_thread(Box::new(move || h.store(true, Ordering::SeqCst)), 10);
    let miss = Arc::new(AtomicBool::new(false));
    let m = Arc::clone(&miss);
    let cancel = schedule_thread(Box::new(move || m.store(true, Ordering::SeqCst)), 30);
    cancel();
    std::thread::sleep(Duration::from_millis(120));
    assert!(hit.load(Ordering::SeqCst));
    assert!(!miss.load(Ordering::SeqCst));
}

#[test]
fn agent_entry_reads_only_this_community() {
    let root = std::env::temp_dir().join(format!("hkr-comm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("operator")).unwrap();
    std::fs::write(
        root.join("operator").join("operator.json"),
        json!({
            "commandHook": true,
            "communities": {
                "https://h.example": { "agents": { "a1": { "workingDir": "/w" } } },
                "https://other.example": { "agents": { "a2": {} } },
            }
        })
        .to_string(),
    )
    .unwrap();
    let la = LocalAgents::new(root.to_str().unwrap(), "https://h.example");
    assert_eq!(la.agent_entry("a1"), Some(json!({ "workingDir": "/w" })));
    assert_eq!(
        la.agent_entry("a2"),
        None,
        "다른 커뮤니티의 칸은 동의가 아니다"
    );
    assert_eq!(la.agent_entry("zz"), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// ①b(s21c-2c-1b-2) — `assign.synced` 는 받은 목록 ∪ 이 연결의 assign, 연결이 바뀌면 지운다, 모양이 틀리면 못 받음.
#[test]
fn assign_synced_keeps_list_plus_link_assigns_and_resets() {
    let (_f, frames, _sent) = setup();
    let none = |_: &str| None;
    assert_eq!(frames.synced_keep(), None);
    // 로컬에 없어 거절된 assign 도 남길 것에는 든다 — 회수 길로 죽이지 않는다.
    frames.on_frame(
        &assign(def("stranger", CredentialScope::Community, None)),
        &none,
    );
    assert!(frames.on_frame(
        &ServerToOperatorFrame::AssignSynced {
            agent_ids: vec!["a1".into()]
        },
        &none
    ));
    let k = frames.synced_keep().unwrap();
    assert!(k.contains("a1") && k.contains("stranger"));
    frames.on_frame(
        &assign(def("late", CredentialScope::Community, None)),
        &none,
    );
    assert!(frames.synced_keep().unwrap().contains("late"));
    frames.reset_synced();
    assert_eq!(frames.synced_keep(), None);
    // 다시 붙은 뒤 앞 연결의 assign 은 남지 않는다.
    frames.on_frame(
        &ServerToOperatorFrame::AssignSynced { agent_ids: vec![] },
        &none,
    );
    assert!(frames.synced_keep().unwrap().is_empty());
    // 모양이 틀리면 버리고 못 받음 그대로.
    frames.reset_synced();
    for bad in [vec![String::new()], vec!["x".repeat(65)]] {
        frames.on_frame(
            &ServerToOperatorFrame::AssignSynced { agent_ids: bad },
            &none,
        );
        assert_eq!(frames.synced_keep(), None);
    }
}

/// 끊긴 사이 서버에서 풀린 배정은 `Unassign` 을 못 받는다 — 다시 붙어 받은 묶음에 없으면 배정 집합에서 빠진다.
#[test]
fn assign_synced_drops_assignments_missing_after_reconnect() {
    let (f, frames, sent) = setup();
    let some = |_: &str| Some(LocalAgent::default());
    frames.on_frame(
        &assign(def("kept", CredentialScope::Community, None)),
        &some,
    );
    frames.on_frame(
        &assign(def("gone", CredentialScope::Community, Some("me"))),
        &some,
    );
    // 같은 연결의 묶음 — 이 연결에서 받은 배정은 목록에 없어도 남는다.
    frames.on_frame(
        &ServerToOperatorFrame::AssignSynced { agent_ids: vec![] },
        &some,
    );
    assert!(frames.is_assigned("kept") && frames.is_assigned("gone"));
    assert!(frames.own_agent_attached(Some("me")));

    // 끊겼다 다시 붙었다. 모양이 틀린 묶음으로는 빼지 않는다.
    frames.reset_synced();
    frames.on_frame(
        &ServerToOperatorFrame::AssignSynced {
            agent_ids: vec![String::new()],
        },
        &some,
    );
    assert!(frames.is_assigned("gone"), "못 받은 묶음으로는 빼지 않는다");

    frames.on_frame(
        &assign(def("kept", CredentialScope::Community, None)),
        &some,
    );
    frames.on_frame(
        &ServerToOperatorFrame::AssignSynced {
            agent_ids: vec!["kept".into()],
        },
        &some,
    );
    assert!(frames.is_assigned("kept"));
    assert!(!frames.is_assigned("gone"), "묶음에 없으면 배정에서 빠진다");
    assert!(
        !frames.own_agent_attached(Some("me")),
        "빠진 배정의 주인도 같이 지운다"
    );
    assert!(frames.flush(WAIT));
    assert_eq!(*lock(&f.restarts_seen), 0, "러너에는 신호를 보내지 않는다");
    assert!(lock(&sent).is_empty());

    // 서버가 다시 배정하면 다시 든다.
    frames.on_frame(
        &assign(def("gone", CredentialScope::Community, Some("me"))),
        &some,
    );
    assert!(frames.is_assigned("gone"));
}

#[test]
fn server_pool_mark_turns_the_pool_on_but_never_off() {
    // MO5: 허용으로만 온 추가 기기(서버 표지 runnerPool)는 풀로 돈다. 표지가 없으면 로컬 설정을 따른다.
    let (_f, frames, _sent) = setup();
    let plain = |_: &str| Some(LocalAgent::default());
    let mut d = def("a1", CredentialScope::Community, None);
    d.runner_pool = true;
    frames.on_frame(&assign(d), &plain);
    frames.on_frame(&assign(def("a2", CredentialScope::Community, None)), &plain);
    let pooled = |_: &str| {
        Some(LocalAgent {
            pool: true,
            ..LocalAgent::default()
        })
    };
    frames.on_frame(
        &assign(def("a3", CredentialScope::Community, None)),
        &pooled,
    );
    assert!(frames.flush(WAIT));
    assert!(frames.is_pool("a1"));
    assert!(!frames.is_pool("a2"));
    assert!(frames.is_pool("a3"));
}

fn line_pool(harness: &str, name: &str) -> harkroom_proto::p2::LinePool {
    harkroom_proto::p2::LinePool {
        harness: harness.into(),
        name: name.into(),
    }
}

#[test]
fn auto_consent_needs_same_owner_and_a_pool_that_is_really_here() {
    use harkroom_accounts::AccountHarness;
    let here = |h: AccountHarness, n: &str| h == AccountHarness::Claude && n == "team";
    let mut d = def("a1", CredentialScope::Community, Some("me"));
    assert!(!auto_ok(&d, "me", &here), "풀을 안 실은 옛 서버");
    d.line_pools = vec![line_pool("claude-code", "team")];
    assert!(auto_ok(&d, "me", &here));
    assert!(!auto_ok(&d, "other", &here), "기기 주인이 다르다");
    assert!(!auto_ok(&d, "", &here));
    assert!(!auto_ok(&d, "me", &|_, _| false), "서버 말만으로는 안 된다");
    d.owner_account_id = None;
    assert!(!auto_ok(&d, "me", &here), "주인 없는 에이전트");
    d.owner_account_id = Some("me".into());
    d.line_pools = vec![line_pool("codex", "team")];
    assert!(!auto_ok(&d, "me", &here), "다른 하네스의 같은 이름");
}

#[test]
fn auto_consent_runs_until_the_condition_is_gone() {
    let (f, frames, sent) = setup();
    let none = |_: &str| None;
    *lock(&f.auto) = Some(LocalAgent {
        auto: true,
        ..Default::default()
    });
    let mut d = def("a1", CredentialScope::Community, Some("me"));
    d.runner_pool = true;
    frames.on_frame(&assign(d.clone()), &none);
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&f.spawns).len(), 1);
    assert!(frames.is_assigned("a1") && frames.is_pool("a1"));
    assert!(lock(&sent).is_empty());
    // 자동으로 받은 칸이 로컬에 있어도 조건을 다시 잰다 — 풀이 빠졌으면 거둔다.
    *lock(&f.auto) = None;
    let auto = |_: &str| {
        Some(LocalAgent {
            auto: true,
            ..Default::default()
        })
    };
    frames.on_frame(&assign(d.clone()), &auto);
    assert!(frames.flush(WAIT));
    assert!(!frames.is_assigned("a1"));
    assert_eq!(lock(&sent).len(), 1);
    // 사람이 넣은 칸은 묻지 않는다.
    frames.on_frame(&assign(d), &|_: &str| Some(LocalAgent::default()));
    assert!(frames.flush(WAIT));
    assert!(frames.is_assigned("a1"));
    // 배정이 풀리면 자동 칸도 푼다.
    frames.on_frame(
        &ServerToOperatorFrame::Unassign {
            agent_id: "a1".into(),
            drain: true,
        },
        &none,
    );
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&f.released).last().map(String::as_str), Some("a1"));
}

/// 다시 뜬 오퍼레이터는 배정 집합이 비었어도 앞 러너를 이어받아 있다 — 조건이 사라진 첫 배정에서 그 러너를 내린다.
#[test]
fn refusing_the_first_assign_after_a_restart_stops_the_inherited_runner() {
    let (f, frames, sent) = setup();
    *lock(&f.alive) = true;
    let auto = |_: &str| {
        Some(LocalAgent {
            auto: true,
            ..Default::default()
        })
    };
    let d = def("a1", CredentialScope::Community, Some("me"));
    frames.on_frame(&assign(d.clone()), &auto);
    assert!(frames.flush(WAIT));
    assert_eq!(*lock(&f.restarts_seen), 1, "종료 신호를 한 번 보낸다");
    assert!(!*lock(&f.alive));
    assert_eq!(lock(&sent).len(), 1);
    // 러너가 없으면 신호도 없다.
    frames.on_frame(&assign(d), &auto);
    assert!(frames.flush(WAIT));
    assert_eq!(*lock(&f.restarts_seen), 1);
}

/// 끊긴 사이(오퍼레이터가 다시 뜬 경우 포함) 풀린 자동 배정 — 러너를 먼저 내리고 칸을 지운다.
#[test]
fn assign_synced_stops_the_inherited_runner_before_dropping_the_auto_entry() {
    let (f, frames, _sent) = setup();
    let none = |_: &str| None;
    let synced = |ids: &[&str]| ServerToOperatorFrame::AssignSynced {
        agent_ids: ids.iter().map(|s| s.to_string()).collect(),
    };
    *lock(&f.alive) = true;
    *lock(&f.auto_ids) = vec!["a1".into()];
    // 묶음에 있으면 그대로 둔다. 모양이 틀린 묶음으로도 거두지 않는다.
    frames.on_frame(&synced(&["a1"]), &none);
    frames.reset_synced();
    frames.on_frame(&synced(&[""]), &none);
    assert!(frames.flush(WAIT));
    assert!(lock(&f.released).is_empty());
    assert_eq!(*lock(&f.restarts_seen), 0);

    frames.on_frame(&synced(&[]), &none);
    assert!(frames.flush(WAIT));
    assert_eq!(*lock(&f.restarts_seen), 1);
    assert_eq!(*lock(&f.released), ["a1"]);
    assert_eq!(
        *lock(&f.alive_at_release),
        [false],
        "신호가 칸 지우기보다 먼저"
    );
}

#[test]
fn auto_entry_is_written_once_and_a_person_removing_it_sticks() {
    let root = std::env::temp_dir().join(format!("hkr-auto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let url = "https://h.example";
    let la = LocalAgents::new(&root.to_string_lossy(), url);
    assert!(la.auto_allow("a1").unwrap());
    assert!(!la.auto_allow("a1").unwrap(), "두 번째는 쓰지 않는다");
    assert_eq!(la.agent_entry("a1"), Some(json!({ "auto": true })));
    assert_eq!(la.agent_ids(), ["a1"]);
    assert_eq!(la.auto_agent_ids(), ["a1"]);
    assert!(la.auto_release("a1").unwrap());
    assert!(la.agent_entry("a1").is_none());
    // 사람이 뺐으면 다시 자동으로 받지 않는다. 다시 넣으면 풀린다.
    la.auto_allow("a1").unwrap();
    la.remove(url, "a1").unwrap();
    assert!(!la.auto_allow("a1").unwrap());
    assert!(la.agent_entry("a1").is_none());
    la.set(url, "a1", &Default::default()).unwrap();
    // 사람이 넣은 칸은 자동으로 풀지 않는다.
    assert!(la.auto_agent_ids().is_empty());
    assert!(!la.auto_release("a1").unwrap());
    assert!(la.agent_entry("a1").is_some());
    la.remove(url, "a1").unwrap();
    la.set(url, "a1", &Default::default()).unwrap();
    assert_eq!(
        la.read_config().unwrap()["communities"][url].get("autoOff"),
        None
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn synced(ids: &[&str]) -> ServerToOperatorFrame {
    ServerToOperatorFrame::AssignSynced {
        agent_ids: ids.iter().map(|s| s.to_string()).collect(),
    }
}

/// 거절한 배정은 정의를 쥐고 있다가, 사람이 이 기기에서 허용하면 서버가 다시 보내지 않아도 띄운다.
#[test]
fn a_refused_assign_runs_once_a_person_allows_it_here() {
    let (f, frames, sent) = setup();
    let none = |_: &str| None;
    frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &none);
    frames.on_frame(&synced(&["a1"]), &none);
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&sent).len(), 1, "거절은 한 번만 알린다");
    // 상관없는 설정이 바뀌어도 거절을 되풀이해 알리지 않는다.
    frames.set_locals(&none);
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&sent).len(), 1);
    assert!(lock(&f.spawns).is_empty());

    *lock(&f.entry) = Some(LocalAgent::default());
    frames.set_locals(&|_: &str| Some(LocalAgent::default()));
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&f.spawns).len(), 1);
    assert!(frames.is_assigned("a1"));
    // 더 바뀐 것이 없으면 다시 띄우지 않는다.
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&f.spawns).len(), 1);
}

/// 이 기기에 풀이 생기면 받고 없어지면 턴을 마치고 내려간다 — 둘 다 서버 프레임 없이.
#[test]
fn a_pool_appearing_or_leaving_here_changes_the_answer() {
    let (f, frames, sent) = setup();
    let none = |_: &str| None;
    frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &none);
    frames.on_frame(&synced(&["a1"]), &none);
    assert!(frames.flush(WAIT));
    let auto = LocalAgent {
        auto: true,
        ..Default::default()
    };
    *lock(&f.auto) = Some(auto.clone());
    *lock(&f.entry) = Some(auto);
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&f.spawns).len(), 1);
    assert!(frames.is_assigned("a1"));

    lock(&sent).clear();
    *lock(&f.auto) = None;
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert!(!frames.is_assigned("a1"));
    assert!(!*lock(&f.alive), "러너에 SIGTERM");
    assert!(matches!(
        &lock(&sent)[..],
        [OperatorToServerFrame::RunnerExited { reason: Some(r), .. }] if r == LOCAL_CONSENT_MISSING
    ));
}

/// 끊긴 사이에는 옛 정의로 띄우지 않고, 다시 붙어 받은 묶음에 없으면 버린다.
#[test]
fn a_kept_definition_is_not_used_offline_or_after_it_was_unassigned() {
    let (f, frames, _sent) = setup();
    let none = |_: &str| None;
    for id in ["a1", "a2"] {
        frames.on_frame(&assign(def(id, CredentialScope::Community, None)), &none);
    }
    frames.on_frame(&synced(&["a1", "a2"]), &none);
    assert!(frames.flush(WAIT));
    frames.reset_synced();
    *lock(&f.entry) = Some(LocalAgent::default());
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty(), "끊긴 동안");
    // 다시 붙었다 — a2 만 남았고, 묶음 끝이 스스로 다시 잰다.
    frames.on_frame(&synced(&["a2"]), &none);
    assert!(frames.flush(WAIT));
    let spawned: Vec<String> = lock(&f.spawns).iter().map(|(a, _)| a.clone()).collect();
    assert_eq!(spawned, ["a2"]);
    // 서버가 거둔 것도 버린다.
    frames.on_frame(
        &ServerToOperatorFrame::Unassign {
            agent_id: "a1".into(),
            drain: false,
        },
        &none,
    );
    frames.recheck();
    assert!(frames.flush(WAIT));
    assert_eq!(lock(&f.spawns).len(), 1);
}

#[derive(Clone, Copy, Debug)]
enum Ended {
    Unassign,
    Synced,
}

/// `gone` 의 배정을 끝낸다 — 푸는 프레임, 또는 다시 붙은 연결의 묶음에 없음.
fn end_gone(frames: &AssignmentFrames, how: Ended, local: &dyn Fn(&str) -> Option<LocalAgent>) {
    match how {
        Ended::Unassign => {
            frames.on_frame(
                &ServerToOperatorFrame::Unassign {
                    agent_id: "gone".into(),
                    drain: true,
                },
                local,
            );
        }
        Ended::Synced => {
            frames.reset_synced();
            frames.on_frame(
                &ServerToOperatorFrame::AssignSynced {
                    agent_ids: vec!["first".into()],
                },
                local,
            );
        }
    }
}

fn spawns_of(f: &Fake, id: &str) -> usize {
    lock(&f.spawns).iter().filter(|(a, _)| a == id).count()
}

/// 러너가 끝났다고 알리고 그때 잡힌 예약을 돌린다.
fn exit_and_run_scheduled(f: &Fake, frames: &AssignmentFrames, id: &str) {
    *lock(&f.alive) = false;
    lock(&f.tasks).clear();
    frames.on_runner_exit(id, Some(1), None);
    let tasks = std::mem::take(&mut *lock(&f.tasks));
    for t in tasks {
        t();
    }
}

fn auto_agent() -> Option<LocalAgent> {
    Some(LocalAgent {
        auto: true,
        ..Default::default()
    })
}

fn gone_def() -> AgentDefinition {
    def("gone", CredentialScope::Community, Some("me"))
}

/// 배정이 끝난 뒤의 상태를 보고, 다시 배정하면 정상으로 뜨는지까지 본다.
fn assert_ended_then_reassign(
    f: &Fake,
    frames: &AssignmentFrames,
    local: &dyn Fn(&str) -> Option<LocalAgent>,
    case: &str,
) {
    assert!(!frames.is_assigned("gone"), "{case}: 배정 집합");
    assert!(!frames.own_agent_attached(Some("me")), "{case}: 주인 표");
    assert_eq!(spawns_of(f, "gone"), 0, "{case}: 띄우지 않는다");
    exit_and_run_scheduled(f, frames, "gone");
    assert_eq!(spawns_of(f, "gone"), 0, "{case}: 다시 띄우지도 않는다");
    assert!(
        lock(&f.auto_ids).is_empty(),
        "{case}: 자동 칸이 남지 않는다"
    );

    frames.on_frame(&assign(gone_def()), local);
    assert!(frames.flush(WAIT));
    assert!(frames.is_assigned("gone"), "{case}: 다시 배정");
    assert!(frames.own_agent_attached(Some("me")), "{case}: 다시 배정");
    assert_eq!(spawns_of(f, "gone"), 1, "{case}: 다시 배정하면 뜬다");
    exit_and_run_scheduled(f, frames, "gone");
    assert_eq!(spawns_of(f, "gone"), 2, "{case}: 유효한 배정은 되살린다");
}

/// 앞 일을 처리하는 동안 끝난 배정 — 큐에 남은 `Assign` 은 아무것도 하지 않는다.
#[test]
fn assignment_ended_while_queued_is_not_applied() {
    for how in [Ended::Unassign, Ended::Synced] {
        for auto in [false, true] {
            let case = format!("{how:?} auto={auto}");
            let (f, frames, sent) = setup();
            let local = |a: &str| (a == "first" || !auto).then(LocalAgent::default);
            *lock(&f.auto) = auto_agent();
            let (g, at, go) = gate();
            *lock(&f.mcp_gate) = Some(g);
            frames.on_frame(
                &assign(def("first", CredentialScope::Community, None)),
                &local,
            );
            at.recv_timeout(WAIT).expect("앞 일을 처리하는 중");
            frames.on_frame(&assign(gone_def()), &local);
            end_gone(&frames, how, &local);
            go.send(()).unwrap();
            assert!(frames.flush(WAIT));
            assert!(lock(&f.consents).is_empty(), "{case}: 받을지 묻지도 않는다");
            assert!(frames.is_assigned("first"), "{case}: 다른 배정은 그대로");
            assert_ended_then_reassign(&f, &frames, &local, &case);
            assert!(lock(&sent).is_empty(), "{case}");
        }
    }
}

/// 받을지 재는 동안 끝난 배정 — 집합에 넣지 않고, 그 사이 적은 자동 칸도 거둔다.
#[test]
fn assignment_ended_while_being_weighed_is_not_applied() {
    for how in [Ended::Unassign, Ended::Synced] {
        let case = format!("{how:?}");
        let (f, frames, sent) = setup();
        let none = |_: &str| None;
        *lock(&f.auto) = auto_agent();
        let (g, at, go) = gate();
        *lock(&f.consent_gate) = Some(g);
        frames.on_frame(&assign(gone_def()), &none);
        at.recv_timeout(WAIT).expect("받을지 재는 중");
        end_gone(&frames, how, &none);
        go.send(()).unwrap();
        assert!(frames.flush(WAIT));
        assert_ended_then_reassign(&f, &frames, &none, &case);
        assert!(lock(&sent).is_empty(), "{case}");
    }
}

/// 풀렸다가 곧바로 다시 온 배정 — 앞 번호는 버리고 마지막 것만 한 번 띄운다.
#[test]
fn only_the_latest_of_queued_assigns_is_applied() {
    let (f, frames, _sent) = setup();
    let some = |_: &str| Some(LocalAgent::default());
    let (g, at, go) = gate();
    *lock(&f.mcp_gate) = Some(g);
    frames.on_frame(
        &assign(def("first", CredentialScope::Community, None)),
        &some,
    );
    at.recv_timeout(WAIT).expect("앞 일을 처리하는 중");
    frames.on_frame(&assign(gone_def()), &some);
    end_gone(&frames, Ended::Unassign, &some);
    let mut latest = gone_def();
    latest.runner_pool = true;
    frames.on_frame(&assign(latest), &some);
    go.send(()).unwrap();
    assert!(frames.flush(WAIT));
    assert!(frames.is_assigned("gone") && frames.own_agent_attached(Some("me")));
    assert!(frames.is_pool("gone"), "마지막 정의로 뜬다");
    assert_eq!(spawns_of(&f, "gone"), 1);
}

/// 받을지 재는 동안 더 새 배정이 왔다 — 도는 러너는 건드리지 않고 새 배정이 잇는다.
#[test]
fn a_newer_assign_while_weighing_does_not_stop_the_runner() {
    let (f, frames, sent) = setup();
    let none = |_: &str| None;
    *lock(&f.auto) = auto_agent();
    *lock(&f.alive) = true;
    let (g, at, go) = gate();
    *lock(&f.consent_gate) = Some(g);
    frames.on_frame(&assign(gone_def()), &none);
    at.recv_timeout(WAIT).expect("받을지 재는 중");
    frames.on_frame(&assign(gone_def()), &none);
    go.send(()).unwrap();
    assert!(frames.flush(WAIT));
    assert_eq!(*lock(&f.restarts_seen), 0, "종료 신호를 보내지 않는다");
    assert!(lock(&f.released).is_empty());
    assert!(frames.is_assigned("gone"));
    assert_eq!(spawns_of(&f, "gone"), 1);
    assert!(lock(&sent).is_empty());
}

/// 설정·풀이 바뀌어 다시 재는 동안 끝난 배정 — 쥐고 있던 정의로 되살리지 않고, 그 사이 적은 자동 칸도 거둔다.
#[test]
fn assignment_ended_while_being_rechecked_is_not_applied() {
    for how in [Ended::Unassign, Ended::Synced] {
        let case = format!("{how:?}");
        let (f, frames, sent) = setup();
        let none = |_: &str| None;
        frames.on_frame(&assign(gone_def()), &none);
        frames.on_frame(&synced(&["first", "gone"]), &none);
        assert!(frames.flush(WAIT));
        assert_eq!(lock(&sent).len(), 1, "{case}: 아직 받을 수 없다");
        lock(&sent).clear();

        *lock(&f.auto) = auto_agent();
        let (g, at, go) = gate();
        *lock(&f.consent_gate) = Some(g);
        frames.recheck();
        at.recv_timeout(WAIT).expect("다시 재는 중");
        end_gone(&frames, how, &none);
        go.send(()).unwrap();
        assert!(frames.flush(WAIT));
        assert_ended_then_reassign(&f, &frames, &none, &case);
        assert!(lock(&sent).is_empty(), "{case}");
    }
}

/// 다시 재기가 큐에서 기다리는 동안 풀린 배정 — 받을지 묻지도 않는다.
#[test]
fn recheck_skips_an_assignment_ended_while_queued() {
    let (f, frames, _sent) = setup();
    let local = |a: &str| (a == "first").then(LocalAgent::default);
    frames.on_frame(&assign(gone_def()), &local);
    frames.on_frame(&synced(&["first", "gone"]), &local);
    assert!(frames.flush(WAIT));
    lock(&f.consents).clear();
    *lock(&f.auto) = auto_agent();
    let (g, at, go) = gate();
    *lock(&f.mcp_gate) = Some(g);
    frames.on_frame(
        &assign(def("first", CredentialScope::Community, None)),
        &local,
    );
    at.recv_timeout(WAIT).expect("앞 일을 처리하는 중");
    frames.recheck();
    end_gone(&frames, Ended::Unassign, &local);
    go.send(()).unwrap();
    assert!(frames.flush(WAIT));
    assert!(lock(&f.consents).is_empty(), "받을지 묻지도 않는다");
    assert_ended_then_reassign(&f, &frames, &local, "recheck");
}

/// 다시 띄우기 예약이 걸린 채 끊겼고 그 사이 배정이 끝났다 — 묶음에 없으면 예약이 돌아도 뜨지 않고, 남은 것은 뜬다.
#[test]
fn a_scheduled_respawn_of_an_assignment_missing_from_the_bundle_does_not_run() {
    for owner_unknown in [false, true] {
        let (f, frames, _sent) = setup();
        *lock(&f.owner) = Some("me".into());
        let some = |_: &str| Some(LocalAgent::default());
        let personal = |id: &str| def(id, CredentialScope::Personal, Some("me"));
        frames.on_frame(&assign(personal("kept")), &some);
        frames.on_frame(&assign(personal("gone")), &some);
        assert!(frames.flush(WAIT));
        *lock(&f.alive) = false;
        lock(&f.tasks).clear();
        frames.on_runner_exit("kept", Some(1), None);
        frames.on_runner_exit("gone", Some(1), None);
        let run = || {
            let tasks = std::mem::take(&mut *lock(&f.tasks));
            for t in tasks {
                t();
            }
        };

        if owner_unknown {
            // 소유자를 모르는 동안 예약이 돌면 다시 예약된다.
            *lock(&f.owner) = None;
            run();
            assert_eq!(lock(&f.tasks).len(), 2);
        }
        frames.reset_synced();
        // 모양이 틀린 묶음으로는 빼지 않는다. 그다음 제대로 된 묶음이 왔다.
        frames.on_frame(&synced(&[""]), &some);
        frames.on_frame(&synced(&["kept"]), &some);
        assert!(frames.flush(WAIT));
        *lock(&f.owner) = Some("me".into());
        run();
        assert_eq!(spawns_of(&f, "gone"), 1, "owner_unknown={owner_unknown}");
        assert_eq!(spawns_of(&f, "kept"), 2, "owner_unknown={owner_unknown}");
        assert_eq!(*lock(&f.restarts_seen), 0, "신호는 보내지 않는다");

        // 서버가 다시 배정하면 뜬다.
        frames.on_frame(&assign(personal("gone")), &some);
        assert!(frames.flush(WAIT));
        assert_eq!(spawns_of(&f, "gone"), 2, "owner_unknown={owner_unknown}");
    }
}

/// 묶음을 처리하기 전에 연결이 또 바뀌었거나 새 배정이 왔으면 빼지 않는다.
#[test]
fn a_stale_bundle_does_not_drop_a_scheduled_respawn() {
    for newer_assign in [false, true] {
        let (f, frames, _sent) = setup();
        let some = |_: &str| Some(LocalAgent::default());
        frames.on_frame(&assign(gone_def()), &some);
        assert!(frames.flush(WAIT));
        *lock(&f.alive) = false;
        lock(&f.tasks).clear();
        frames.on_runner_exit("gone", Some(1), None);
        let respawn = std::mem::take(&mut *lock(&f.tasks));

        frames.reset_synced();
        let (g, at, go) = gate();
        *lock(&f.mcp_gate) = Some(g);
        frames.on_frame(
            &assign(def("first", CredentialScope::Community, None)),
            &some,
        );
        at.recv_timeout(WAIT).expect("앞 일을 처리하는 중");
        frames.on_frame(&synced(&["first"]), &some);
        if newer_assign {
            frames.on_frame(&assign(gone_def()), &some);
        } else {
            frames.reset_synced();
        }
        go.send(()).unwrap();
        assert!(frames.flush(WAIT));
        let before = spawns_of(&f, "gone");
        for t in respawn {
            t();
        }
        if !newer_assign {
            // 예약은 살아 있지만 이번 연결이 확인할 때까지 미룬다.
            assert_eq!(spawns_of(&f, "gone"), before);
            frames.on_frame(&synced(&["gone"]), &some);
            assert!(frames.flush(WAIT));
            run_tasks(&f);
        }
        assert_eq!(spawns_of(&f, "gone"), before + 1, "newer={newer_assign}");
    }
}

/// 걸린 예약을 모두 지금 부른다(이 대역의 취소는 빈 동작이라 걷힌 예약도 돈다).
fn run_tasks(f: &Fake) {
    let tasks: Vec<Task> = std::mem::take(&mut *lock(&f.tasks));
    for t in tasks {
        t();
    }
}

fn pool_local(on: bool) -> impl Fn(&str) -> Option<LocalAgent> {
    move |_: &str| {
        Some(LocalAgent {
            pool: on,
            ..Default::default()
        })
    }
}

/// 배정된 풀 에이전트들이 일을 마치고 러너를 반납한 뒤 연결이 끊긴 상태. 그때까지의 띄움은 지운다.
fn parked_then_cut(ids: &[&str]) -> (Arc<Fake>, Arc<AssignmentFrames>, Sent) {
    let (f, frames, sent) = setup();
    for id in ids {
        frames.on_frame(
            &assign(def(id, CredentialScope::Community, None)),
            &pool_local(true),
        );
    }
    frames.on_frame(&synced(ids), &pool_local(true));
    assert!(frames.flush(WAIT));
    *lock(&f.alive) = false;
    for id in ids {
        frames.on_runner_exit(id, Some(0), None);
    }
    lock(&f.spawns).clear();
    frames.reset_synced();
    (f, frames, sent)
}

/// 끊긴 사이 배정이 풀렸고, 다시 붙은 서버가 깨움을 밝히지 않아 풀이 꺼졌다 — 새로 뜨는 러너가 없다.
#[test]
fn an_agent_unassigned_offline_does_not_start_when_the_pool_turns_off() {
    let (f, frames, _sent) = parked_then_cut(&["gone"]);
    // 접속 답에서 표시가 사라진 것을 hello 전에 안다.
    frames.set_locals(&pool_local(false));
    run_tasks(&f);
    assert_eq!(spawns_of(&f, "gone"), 0, "이번 연결의 배정을 받기 전");
    frames.reset_synced();
    run_tasks(&f);
    frames.on_frame(&synced(&[]), &pool_local(false));
    assert!(frames.flush(WAIT));
    run_tasks(&f);
    assert_eq!(spawns_of(&f, "gone"), 0, "묶음에 없다");
}

/// 배정이 그대로면 이번 연결의 배정이나 묶음 끝 어느 쪽으로든 한 번 뜬다.
#[test]
fn an_agent_still_assigned_starts_once_after_this_link_confirms_it() {
    for with_assign in [true, false] {
        let (f, frames, _sent) = parked_then_cut(&["kept"]);
        let off = pool_local(false);
        frames.set_locals(&off);
        frames.reset_synced();
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "kept"), 0);
        if with_assign {
            frames.on_frame(&assign(def("kept", CredentialScope::Community, None)), &off);
            assert!(frames.flush(WAIT));
            assert_eq!(spawns_of(&f, "kept"), 1, "묶음 끝을 기다리지 않는다");
        }
        frames.on_frame(&synced(&["kept"]), &off);
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "kept"), 1, "with_assign={with_assign}");
    }
}

/// 쉬는 풀 러너의 훑기와, 배정보다 먼저 온 깨움도 같은 문을 지난다 — 미뤘다가 배정이 확인된 것만 띄운다.
#[test]
fn a_sweep_or_wake_before_this_link_confirms_is_deferred_not_lost() {
    for wake in [false, true] {
        let (f, frames, _sent) = parked_then_cut(&["kept", "gone"]);
        if wake {
            frames.on_wake("kept");
            frames.on_wake("gone");
            assert!(frames.flush(WAIT));
        } else {
            run_tasks(&f);
        }
        assert!(lock(&f.spawns).is_empty(), "wake={wake}");
        frames.on_frame(&synced(&["kept"]), &pool_local(true));
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "kept"), 1, "wake={wake}");
        assert_eq!(spawns_of(&f, "gone"), 0, "wake={wake}");
    }
}

/// 정의가 이 기기가 받을 수 없는 개인 자격으로 바뀌어 거절했다 — 앞서 받은 옛 정의로도 띄우지 않는다.
#[test]
fn a_refused_personal_assign_drops_the_old_one_and_its_held_start() {
    for wake in [false, true] {
        let (f, frames, _sent) = parked_then_cut(&["a1", "other"]);
        *lock(&f.owner) = Some("me".into());
        let pool = pool_local(true);
        // 다시 붙어 확인되기 전에 깨움이나 훑기가 왔다 — 띄우기를 미뤄 둔다.
        if wake {
            frames.on_wake("a1");
            frames.on_wake("other");
            assert!(frames.flush(WAIT));
        } else {
            run_tasks(&f);
        }
        frames.on_frame(
            &assign(def("a1", CredentialScope::Personal, Some("someone-else"))),
            &pool,
        );
        frames.on_frame(&synced(&["a1", "other"]), &pool);
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "a1"), 0, "wake={wake}");
        assert_eq!(spawns_of(&f, "other"), 1, "wake={wake}");

        // 받을 수 있는 정의가 다시 오면 뜬다.
        frames.on_frame(
            &assign(def("a1", CredentialScope::Personal, Some("me"))),
            &pool,
        );
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "a1"), 1, "wake={wake}");
    }
}

/// 띄우기 전에 실행 조합을 서버에 묻는 동안 끊겼다 — 답이 와도 지난 연결의 배정으로 띄우지 않는다.
#[test]
fn a_cut_while_asking_the_boot_mode_defers_the_start() {
    let (f, frames, _sent) = setup();
    let pool = pool_local(true);
    frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &pool);
    frames.on_frame(&synced(&["a1"]), &pool);
    assert!(frames.flush(WAIT));
    *lock(&f.alive) = false;
    frames.on_runner_exit("a1", Some(0), None);
    lock(&f.spawns).clear();
    let (g, at, go) = gate();
    *lock(&f.combo_gate) = Some(g);
    frames.on_wake("a1");
    at.recv_timeout(WAIT).expect("서버에 묻는 중");
    frames.reset_synced();
    go.send(()).unwrap();
    assert!(frames.flush(WAIT));
    assert!(lock(&f.spawns).is_empty(), "이번 연결이 확인하기 전");
    frames.on_frame(&synced(&["a1"]), &pool);
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "a1"), 1);
}

/// 끊기기 전에 받았지만 아직 처리하지 못한 배정은 이번 연결의 배정이 아니다.
#[test]
fn an_assign_queued_before_the_cut_does_not_start_after_it() {
    let (f, frames, _sent) = setup();
    let (g, at, go) = gate();
    *lock(&f.mcp_gate) = Some(g);
    let some = |_: &str| Some(LocalAgent::default());
    for id in ["first", "late"] {
        frames.on_frame(&assign(def(id, CredentialScope::Community, None)), &some);
    }
    at.recv_timeout(WAIT).unwrap();
    frames.reset_synced();
    go.send(()).unwrap();
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "late"), 0);
    frames.on_frame(
        &assign(def("late", CredentialScope::Community, None)),
        &some,
    );
    assert!(frames.flush(WAIT));
    assert_eq!(spawns_of(&f, "late"), 1);
}

/// 끊겼다 다시 붙고 풀 여부가 바뀌어도 도는 러너에는 SIGTERM(턴을 마치고 물러난다) 말고는 가지 않는다.
#[test]
fn a_running_turn_survives_the_reconnect() {
    for pool_turns_off in [false, true] {
        let (f, frames, _sent) = setup();
        frames.on_frame(
            &assign(def("a1", CredentialScope::Community, None)),
            &pool_local(true),
        );
        frames.on_frame(&synced(&["a1"]), &pool_local(true));
        assert!(frames.flush(WAIT));
        frames.reset_synced();
        frames.set_locals(&pool_local(!pool_turns_off));
        frames.on_frame(&synced(&["a1"]), &pool_local(!pool_turns_off));
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        let want: &[Sig] = if pool_turns_off { &[Sig::Term] } else { &[] };
        assert_eq!(*lock(&f.signals), want);
        assert_eq!(spawns_of(&f, "a1"), 1, "두 벌 뜨지 않는다");
    }
}

/// 정의가 개인 자격으로 바뀌었는데 소유자를 모른다 — 옛 정의로는 뜨지 않고, 알게 되면 새 정의로 한 번 뜬다.
#[test]
fn a_replaced_assign_waits_for_the_owner_instead_of_starting_the_old_one() {
    for wake in [false, true] {
        let (f, frames, _sent) = parked_then_cut(&["a1"]);
        *lock(&f.entry) = pool_local(true)("a1");
        let pool = pool_local(true);
        if wake {
            frames.on_wake("a1");
            assert!(frames.flush(WAIT));
        } else {
            run_tasks(&f);
        }
        frames.on_frame(
            &assign(def("a1", CredentialScope::Personal, Some("me"))),
            &pool,
        );
        frames.on_frame(&synced(&["a1"]), &pool);
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "a1"), 0, "소유자를 모른다 wake={wake}");
        owner_becomes_known(&f, &frames);
        run_tasks(&f);
        assert_eq!(spawns_of(&f, "a1"), 1, "wake={wake}");
    }
}

/// 새 정의의 소유자 확인을 기다리는 동안 앞서 걸린 예약이 돌아도 옛 정의로 뜨지 않는다.
#[test]
fn a_scheduled_start_during_the_owner_check_does_not_use_the_old_definition() {
    for (reconnect, owner, want) in [
        (false, Some("me"), 1),
        (false, Some("someone-else"), 0),
        (false, None, 0),
        (true, Some("me"), 1),
        (true, Some("someone-else"), 0),
        (true, None, 0),
    ] {
        let case = format!("reconnect={reconnect} owner={owner:?}");
        let (f, frames, _sent) = setup();
        let some = |_: &str| Some(LocalAgent::default());
        frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &some);
        frames.on_frame(&synced(&["a1"]), &some);
        assert!(frames.flush(WAIT));
        *lock(&f.alive) = false;
        frames.on_runner_exit("a1", Some(1), None);
        lock(&f.spawns).clear();
        if reconnect {
            frames.reset_synced();
        }
        *lock(&f.owner) = owner.map(str::to_string);
        let (g, at, go) = gate();
        *lock(&f.owner_gate) = Some(g);
        frames.on_frame(
            &assign(def("a1", CredentialScope::Personal, Some("me"))),
            &some,
        );
        at.recv_timeout(WAIT).expect("소유자를 기다리는 중");
        run_tasks(&f);
        let during = spawns_of(&f, "a1");
        go.send(()).unwrap();
        assert!(frames.flush(WAIT));
        frames.on_frame(&synced(&["a1"]), &some);
        assert!(frames.flush(WAIT));
        run_tasks(&f);
        assert_eq!(during, 0, "기다리는 동안 {case}");
        assert_eq!(spawns_of(&f, "a1"), want, "{case}");
    }
}

/// 옛 정의의 예약이 소유자를 기다리는 동안 배정이 갈렸다 — 답이 와도 옛 정의로 띄우지 않는다.
#[test]
fn a_scheduled_start_waiting_for_the_owner_gives_way_to_a_newer_assign() {
    let (f, frames, _sent) = setup();
    let some = |_: &str| Some(LocalAgent::default());
    *lock(&f.owner) = Some("me".into());
    frames.on_frame(
        &assign(def("a1", CredentialScope::Personal, Some("me"))),
        &some,
    );
    assert!(frames.flush(WAIT));
    *lock(&f.alive) = false;
    lock(&f.tasks).clear();
    frames.on_runner_exit("a1", Some(1), None);
    lock(&f.spawns).clear();
    let (g, at, go) = gate();
    *lock(&f.owner_gate) = Some(g);
    std::thread::scope(|s| {
        let timer = s.spawn(|| run_tasks(&f));
        at.recv_timeout(WAIT).expect("예약이 소유자를 기다리는 중");
        frames.on_frame(
            &assign(def("a1", CredentialScope::Personal, Some("someone-else"))),
            &some,
        );
        assert!(frames.flush(WAIT));
        go.send(()).unwrap();
        timer.join().unwrap();
    });
    assert_eq!(spawns_of(&f, "a1"), 0);
}

/// 개인 자격이라 거절하면 도는 러너에 SIGTERM(턴을 마치고 물러난다)만 보내고 다시 띄우지 않는다.
/// 소유자를 모를 뿐이면 신호를 보내지 않는다.
#[test]
fn a_refused_personal_assign_drains_the_running_runner() {
    for (owner, want) in [(Some("me"), &[Sig::Term][..]), (None, &[][..])] {
        let (f, frames, _sent) = setup();
        let some = |_: &str| Some(LocalAgent::default());
        frames.on_frame(&assign(def("a1", CredentialScope::Community, None)), &some);
        assert!(frames.flush(WAIT));
        *lock(&f.owner) = owner.map(str::to_string);
        frames.on_frame(
            &assign(def("a1", CredentialScope::Personal, Some("someone-else"))),
            &some,
        );
        assert!(frames.flush(WAIT));
        assert_eq!(*lock(&f.signals), want, "owner={owner:?}");
        frames.on_runner_exit("a1", Some(0), None);
        *lock(&f.alive) = false;
        run_tasks(&f);
        assert_eq!(*lock(&f.signals), want, "owner={owner:?}");
        assert_eq!(spawns_of(&f, "a1"), 1, "owner={owner:?}");
    }
}
