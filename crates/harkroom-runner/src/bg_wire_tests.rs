use super::*;
use crate::bg_executor::bg_executor_args;
use crate::bg_tick::BgStatus;
use crate::poll_loop::{
    AdmitOutcome, BatchContext, LoopHooks, Me, PollLoop, PollSource, Scheduler,
};
use crate::rest::HarkroomError;
use crate::review_fork::ForkChild;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("bg-wire-{}", random_uuid()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cfg(dir: &Path) -> MakerConfig {
    let mcp = dir.join("mcp.json");
    std::fs::write(
        &mcp,
        r#"{"mcpServers":{"harkroom":{"command":"op","args":["mcp"]},"other":{"command":"x"}}}"#,
    )
    .unwrap();
    MakerConfig {
        operator_bin: "/opt/op".into(),
        command_hook: true,
        post_tool_hook: true,
        chrome_host: true,
        state_dir: dir.to_path_buf(),
        mcp_config_path: mcp,
        runner_env: BTreeMap::new(),
        parent_env: BTreeMap::from([("PATH".to_string(), "/usr/bin".to_string())]),
        pat: String::new(),
        home: dir.to_path_buf(),
        turn_timeout_ms: 1000,
        harness_stall_ms: 1000,
        workspace_base_dir: dir.to_path_buf(),
        me_id: "me".into(),
        claim_holder: "h".into(),
        can_register_turn_keys: true,
        pty_record_dir: None,
        codex: None,
        opencode: None,
        pi: None,
        grok: None,
        omp: None,
        writable_guard: Default::default(),
    }
}

/// 실물 조립이 실행기의 argv 검사를 지나고, 회차에는 harkroom MCP 와 허용 도구만 남는다.
#[test]
fn real_plan_passes_the_executor_checks() {
    let dir = tmp();
    let c = cfg(&dir);
    let cwd = dir.join("bg").join("j");
    std::fs::create_dir_all(&cwd).unwrap();
    let mcp = mcp_plan(&c, "t-1", &cwd).unwrap();
    let job = BgJob {
        id: "11111111-1111-1111-1111-111111111111".into(),
        kind: "cleanup".into(),
        day: "2026-11-25".into(),
        input: serde_json::Map::new(),
    };
    let def = serde_json::json!({"model": "opus", "effort": "low"});
    let acct = dir.join("acct");
    let p = command(&c, &def, &job, "sid", "t-1", &cwd, Some(&acct), &mcp).unwrap();
    let args = bg_executor_args(&p.args, "sid").unwrap();
    let at = |f: &str| {
        args.iter()
            .position(|a| a == f)
            .map(|i| args[i + 1].clone())
    };
    assert_eq!(at("--tools").as_deref(), Some("ToolSearch"));
    assert_eq!(at("--permission-mode").as_deref(), Some("dontAsk"));
    assert_eq!(at("--model").as_deref(), Some("opus"));
    // 원 턴의 설정은 따라오지 않는다 — 내장 계획 플러그인을 끄는 한 벌뿐이다.
    assert_eq!(
        at("--settings").as_deref(),
        Some(r#"{"enabledPlugins":{"cc-plugin-plan@builtin":false}}"#)
    );
    assert_eq!(args.iter().filter(|a| *a == "--settings").count(), 1);
    assert!(!args.iter().any(|a| a == "--chrome"));
    let written = std::fs::read_to_string(at("--mcp-config").unwrap()).unwrap();
    let v: Value = serde_json::from_str(&written).unwrap();
    let names: Vec<&String> = v["mcpServers"].as_object().unwrap().keys().collect();
    assert_eq!(names, ["harkroom"]);
    assert!(written.contains(&mcp.turn_keys.as_ref().unwrap().bridge));
    assert_eq!(
        p.env.get("CLAUDE_CONFIG_DIR").map(String::as_str),
        acct.to_str()
    );
    assert!(p.env.values().any(|v| v == &format!("bg:{}", job.id)));
    // 정리 회차도 기기 안 자동 메모리를 끄고 뜬다.
    assert_eq!(
        p.env
            .get("CLAUDE_CODE_DISABLE_AUTO_MEMORY")
            .map(String::as_str),
        Some("1")
    );
    // 열쇠가 든 설정은 턴 끝에 지운다.
    let path = mcp.mcp_config_path.clone();
    assert_eq!(TurnFiles::of(&mcp, &c.state_dir, "t-1").remove_now(), 1);
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_leaves_recent_dirs() {
    let dir = tmp();
    std::fs::create_dir_all(dir.join(BG_DIR).join("a")).unwrap();
    let now = SystemTime::now();
    assert_eq!(sweep_bg_dirs(&dir, now), 0);
    assert_eq!(sweep_bg_dirs(&dir, now + BG_TIMEOUT * 3), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ── 물러나기 전의 회차([`may_leave`]) ──

/// 회차 하나를 흉내 낸다 — 일감은 한 번만 내주고, 자식은 `finish` 가 서면 끝난다.
#[derive(Default)]
struct Round {
    job: Mutex<Option<BgJob>>,
    claims: AtomicUsize,
    spawned: AtomicBool,
    finish: AtomicBool,
    done: Mutex<Vec<BgOutcome>>,
}

struct Fake(Arc<Round>, bool);

impl BgHarkroom for Fake {
    fn claim_bg(&self) -> Result<Option<BgJob>, String> {
        self.0.claims.fetch_add(1, SeqCst);
        Ok(self.0.job.lock().unwrap().take())
    }
    fn complete_bg(&self, _: &str, o: &BgOutcome) -> Result<(), String> {
        self.0.done.lock().unwrap().push(o.clone());
        Ok(())
    }
}

impl BgSlots for Fake {
    fn acquire(&self, _: &str, _: u32) -> SlotGrant {
        SlotGrant::Granted
    }
    fn release(&self, _: &str) {}
}

impl ForkChild for Fake {
    fn take_stdout(&mut self) -> Option<Box<dyn std::io::Read + Send>> {
        let out = r#"{"result":"정리함","is_error":false}"#;
        Some(Box::new(std::io::Cursor::new(out.as_bytes().to_vec())))
    }
    fn feed_stdin(&mut self, _: &str) -> std::io::Result<()> {
        Ok(())
    }
    fn try_wait(&mut self) -> std::io::Result<Option<Option<i32>>> {
        Ok((self.1 || self.0.finish.load(SeqCst)).then_some(Some(0)))
    }
    fn kill(&mut self) {
        self.1 = true;
    }
}

fn round(with_job: bool, every: Duration) -> (Arc<Round>, Arc<BgLoop>) {
    let r = Arc::new(Round::default());
    if with_job {
        *r.job.lock().unwrap() = Some(BgJob {
            id: "11111111-1111-1111-1111-111111111111".into(),
            kind: "cleanup".into(),
            day: "2026-11-25".into(),
            input: serde_json::Map::new(),
        });
    }
    let child = Arc::clone(&r);
    let ex = BgExecutor::new(BgExecutorDeps {
        harness: Box::new(|| Ok(AgentHarness::ClaudeCode)),
        harkroom: Box::new(Fake(Arc::clone(&r), false)),
        build_plan: Box::new(|_, _, _| {
            Ok(BgPlan {
                command: "claude".into(),
                args: vec!["--mcp-config".into(), "/x/bg-mcp.json".into()],
                env: vec![],
                release: None,
            })
        }),
        provider_lane_on: false,
        slots: Box::new(Fake(Arc::clone(&r), false)),
        state_dir: tmp(),
        spawn: Some(Box::new(move |_, _, _, _| {
            child.spawned.store(true, SeqCst);
            Ok(Box::new(Fake(Arc::clone(&child), false)) as Box<dyn ForkChild>)
        })),
        timeout: None,
        log: Some(Box::new(|_| {})),
    });
    (r, Arc::new(spawn_loop(Arc::new(ex), every).unwrap()))
}

fn wait_for(f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(20), "기다리다 지쳤다");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 멘션이 하나도 없는 서버. 폴마다 `on_poll(몇 번째)` 를 부른다.
struct Quiet<F: Fn(usize)>(AtomicUsize, F);

impl<F: Fn(usize)> PollSource for Quiet<F> {
    fn poll(&self, _: &[i64]) -> Result<Value, HarkroomError> {
        std::thread::sleep(Duration::from_millis(10));
        (self.1)(self.0.fetch_add(1, SeqCst) + 1);
        Ok(serde_json::json!({"entries": [], "messages": [], "stopRequestedAt": null}))
    }
    fn definition(&self) -> Result<Value, HarkroomError> {
        unreachable!()
    }
    fn channels(&self) -> Result<Vec<(String, String)>, HarkroomError> {
        unreachable!()
    }
    fn accounts(&self) -> Result<Vec<Value>, HarkroomError> {
        unreachable!()
    }
    fn reset(&self) {}
}

/// 도는 턴도 기다리는 멘션도 없는 스케줄러.
struct Idle;

impl Scheduler for Idle {
    fn admit(&self, _: &Value, _: &BatchContext) -> Result<AdmitOutcome, HarkroomError> {
        unreachable!()
    }
    fn holding_entries(&self) -> Vec<i64> {
        vec![]
    }
    fn done_entries(&self) -> Vec<i64> {
        vec![]
    }
    fn drain(&self) {}
    fn idle(&self) -> bool {
        true
    }
}

/// 「작업 하나」 러너의 한살이 — `main.rs` 와 같은 차례(폴 → 멈춤 때 닫기 → 회차 회수). 폴 횟수를 돌려준다.
fn live(bg: &Arc<BgLoop>, on_poll: impl Fn(&PollLoop, usize)) -> usize {
    let me = Me {
        id: "me".into(),
        handle: "me".into(),
    };
    let b = Arc::clone(bg);
    let lp = PollLoop::new(me, 0).with_one_job(Box::new(move || !may_leave(Some(&b), || true)));
    let src = Quiet(AtomicUsize::new(0), |n| on_poll(&lp, n));
    lp.run(
        &src,
        &Idle,
        &LoopHooks {
            note_memory_rev: &|_| {},
            exit_if_unrecoverable: &|_| {},
            notify_poll_stopped: &|_, _| bg.close(),
        },
    );
    assert!(bg.shutdown(Duration::from_secs(10)));
    src.0.load(SeqCst)
}

const NEVER: Duration = Duration::from_secs(3600);

#[test]
fn a_runner_with_nothing_to_do_asks_once_and_finishes_the_round_before_leaving() {
    let (r, bg) = round(true, NEVER);
    let seen = AtomicUsize::new(0);
    let polls = live(&bg, |_, n| {
        // 회차가 도는 동안에도 폴은 이어진다 — 새 멘션을 평소대로 받는다.
        if r.spawned.load(SeqCst) && seen.fetch_add(1, SeqCst) == 5 {
            r.finish.store(true, SeqCst);
        }
        assert!(n < 5_000, "물러나지 않는다");
    });
    assert!(polls > 5);
    let done = r.done.lock().unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status, BgStatus::Done);
    assert_eq!(r.claims.load(SeqCst), 1);
}

#[test]
fn a_round_started_during_a_turn_finishes_after_the_turn_ends() {
    // 주기가 먼저 와서 턴 도중에 회차가 시작됐다 — 그 뒤 턴이 끝나 러너가 물러나려 한다.
    let (r, bg) = round(true, Duration::from_millis(20));
    wait_for(|| r.spawned.load(SeqCst));
    live(&bg, |_, n| {
        if n == 5 {
            assert!(r.done.lock().unwrap().is_empty());
            r.finish.store(true, SeqCst);
        }
    });
    let done = r.done.lock().unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status, BgStatus::Done, "{:?}", done[0].error);
}

#[test]
fn a_runner_without_a_job_leaves_after_one_question() {
    let (r, bg) = round(false, NEVER);
    live(&bg, |_, n| assert!(n < 5_000, "물러나지 않는다"));
    assert_eq!(r.claims.load(SeqCst), 1);
    assert!(r.done.lock().unwrap().is_empty());
}

#[test]
fn a_stop_request_still_kills_the_running_round() {
    let (r, bg) = round(true, NEVER);
    live(&bg, |lp, _| {
        if r.spawned.load(SeqCst) {
            lp.stop();
        }
    });
    let done = r.done.lock().unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].error.as_deref(), Some("stopped"));
}

#[test]
fn a_stuck_round_does_not_keep_the_runner_forever() {
    let (r, bg) = round(true, NEVER);
    let mut bg = Arc::into_inner(bg).unwrap();
    assert!(!may_leave(Some(&bg), || true));
    wait_for(|| r.spawned.load(SeqCst));
    assert!(!may_leave(Some(&bg), || true));
    bg.leave_wait = Duration::ZERO;
    assert!(may_leave(Some(&bg), || true));
    assert!(bg.shutdown(Duration::from_secs(10)));
    // 회차 시한이 먼저 닿는다 — 이 상한은 그 밖의 자리에서 멈췄을 때만 쓰인다.
    assert!(LEAVE_WAIT > BG_TIMEOUT);
}

#[test]
fn staying_for_another_reason_reopens_the_periodic_question() {
    let (r, bg) = round(false, Duration::from_millis(20));
    wait_for(|| r.claims.load(SeqCst) > 0);
    // 회차는 비었지만 터미널이 열려 있어 물러나지 못했다 — 주기 물음은 이어진다.
    wait_for(|| {
        let mut asked = false;
        let left = may_leave(Some(&bg), || {
            asked = true;
            false
        });
        assert!(!left);
        asked
    });
    let before = r.claims.load(SeqCst);
    wait_for(|| r.claims.load(SeqCst) > before);
    // 물러나기로 정했으면 더 묻지 않는다.
    wait_for(|| may_leave(Some(&bg), || true));
    let last = r.claims.load(SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.claims.load(SeqCst), last);
    // 회차가 없는 러너(API 키 lane)는 나머지만 본다.
    assert!(may_leave(None, || true) && !may_leave(None, || false));
}
