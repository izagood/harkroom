use super::*;
use std::cell::Cell;
use std::fs;

#[derive(Default)]
struct Io {
    log: Vec<String>,
    fail_at: Option<LaunchStep>,
}

impl LaunchIo for Io {
    type Out = &'static str;
    fn prepare(&mut self, step: LaunchStep) -> Result<(), String> {
        self.log.push(format!("{step:?}"));
        if self.fail_at == Some(step) {
            return Err("boom".into());
        }
        Ok(())
    }
    fn spawn(&mut self) -> &'static str {
        self.log.push("Spawn".into());
        "ran"
    }
}

const ALL: LaunchPlan = LaunchPlan {
    turn_keys: true,
    secrets: true,
    lane_keys: true,
};

#[test]
fn gate_checked_before_every_step_and_spawn() {
    let calls = Cell::new(0);
    let mut io = Io::default();
    let r = launch(ALL, &mut io, &mut || {
        calls.set(calls.get() + 1);
        Ok(())
    });
    assert_eq!(r.launched, Launched::Ran("ran"));
    assert!(r.turn_keys_registered);
    assert_eq!(io.log, ["TurnKeys", "Secrets", "LaneKeys", "Spawn"]);
    assert_eq!(calls.get(), 4, "단계 셋 + 띄우기 앞");
}

#[test]
fn blocked_before_anything_does_nothing() {
    for why in [SpawnBlocked::FencedOut, SpawnBlocked::Canceled] {
        let mut io = Io::default();
        let r = launch(ALL, &mut io, &mut || Err(why));
        assert_eq!(r.launched, Launched::Blocked(why));
        assert!(!r.turn_keys_registered);
        assert!(io.log.is_empty(), "열쇠·비밀·lane 키·하네스 모두 안 함");
    }
}

#[test]
fn fence_lost_mid_setup_stops_later_steps() {
    // 열쇠를 맡긴 뒤 임대를 잃었다 → 비밀·lane 키·띄우기 없음, 맡긴 열쇠는 거둘 수 있게 알린다.
    let n = Cell::new(0);
    let mut io = Io::default();
    let r = launch(ALL, &mut io, &mut || {
        n.set(n.get() + 1);
        if n.get() >= 2 {
            Err(SpawnBlocked::FencedOut)
        } else {
            Ok(())
        }
    });
    assert_eq!(r.launched, Launched::Blocked(SpawnBlocked::FencedOut));
    assert!(r.turn_keys_registered);
    assert_eq!(io.log, ["TurnKeys"]);
}

#[test]
fn canceled_right_before_spawn_never_spawns() {
    let n = Cell::new(0);
    let mut io = Io::default();
    let r = launch(ALL, &mut io, &mut || {
        n.set(n.get() + 1);
        if n.get() == 4 {
            Err(SpawnBlocked::Canceled)
        } else {
            Ok(())
        }
    });
    assert_eq!(r.launched, Launched::Blocked(SpawnBlocked::Canceled));
    assert_eq!(io.log, ["TurnKeys", "Secrets", "LaneKeys"]);
}

#[test]
fn setup_failure_closes_without_spawn() {
    let mut io = Io {
        fail_at: Some(LaunchStep::TurnKeys),
        ..Io::default()
    };
    let r = launch(ALL, &mut io, &mut || Ok(()));
    assert_eq!(r.launched, Launched::SetupFailed(LaunchStep::TurnKeys));
    assert!(!r.turn_keys_registered, "못 맡긴 열쇠는 맡긴 것이 아니다");
    assert_eq!(io.log, ["TurnKeys"]);

    let mut io = Io {
        fail_at: Some(LaunchStep::Secrets),
        ..Io::default()
    };
    let r = launch(ALL, &mut io, &mut || Ok(()));
    assert_eq!(r.launched, Launched::SetupFailed(LaunchStep::Secrets));
    assert!(r.turn_keys_registered);
    assert_eq!(io.log, ["TurnKeys", "Secrets"]);
}

#[test]
fn skipped_steps_still_gate_spawn() {
    let calls = Cell::new(0);
    let mut io = Io::default();
    let r = launch(LaunchPlan::default(), &mut io, &mut || {
        calls.set(calls.get() + 1);
        Ok(())
    });
    assert_eq!(r.launched, Launched::Ran("ran"));
    assert_eq!(io.log, ["Spawn"]);
    assert_eq!(calls.get(), 1);
    let mut io = Io::default();
    let r = launch(LaunchPlan::default(), &mut io, &mut || {
        Err(SpawnBlocked::Canceled)
    });
    assert_eq!(r.launched, Launched::Blocked(SpawnBlocked::Canceled));
    assert!(io.log.is_empty());
}

#[test]
fn record_paths_include_the_side_folder() {
    let t = Path::new("/r/projects/x/abc.jsonl");
    assert_eq!(
        turn_record_paths(AgentHarness::ClaudeCode, Some(t), Some("abc")),
        vec![t.to_path_buf(), PathBuf::from("/r/projects/x/abc")]
    );
    // 세션 id 를 사후에 찾는 하네스(codex)는 rollout 파일 하나.
    assert_eq!(
        turn_record_paths(AgentHarness::Codex, Some(t), Some("abc")),
        vec![t.to_path_buf()]
    );
    // pi·omp 는 세션 id 가 아니라 기록 이름의 폴더다.
    let named = Path::new("/r/sessions/2026-11-15T00-00-00_abc.jsonl");
    for h in [AgentHarness::Pi, AgentHarness::Omp] {
        assert_eq!(
            turn_record_paths(h, Some(named), Some("abc")),
            vec![
                named.to_path_buf(),
                PathBuf::from("/r/sessions/2026-11-15T00-00-00_abc")
            ],
            "{h:?}"
        );
        // 확장자가 없으면 기록 파일 하나다.
        let bare = Path::new("/r/sessions/abc");
        assert_eq!(turn_record_paths(h, Some(bare), Some("abc")), vec![bare]);
    }
    assert!(turn_record_paths(AgentHarness::ClaudeCode, None, Some("abc")).is_empty());
    // 경로 조각처럼 생긴 세션 id 로 밖을 가리키지 않는다.
    for bad in ["..", ".", "a/b", ""] {
        assert_eq!(
            turn_record_paths(AgentHarness::ClaudeCode, Some(t), Some(bad)),
            vec![t.to_path_buf()],
            "{bad}"
        );
    }
}

#[test]
fn scrub_turn_records_hits_transcript_and_sidecar() {
    let key = format!("hkt_bridge_{}", "q".repeat(30));
    let needles = crate::secret_scrub::turn_key_needles(&[&key]);
    let dir = std::env::temp_dir().join(format!("hk-launch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sid").join("tool-results")).unwrap();
    let t = dir.join("sid.jsonl");
    fs::write(&t, &key).unwrap();
    fs::write(dir.join("sid").join("tool-results").join("o.txt"), &key).unwrap();
    let tally = scrub_turn_records(
        "k",
        AgentHarness::ClaudeCode,
        Some(&t),
        Some("sid"),
        &needles,
    );
    assert_eq!(
        tally,
        ScrubTally {
            replaced: 2,
            failed: 0
        }
    );
    assert_eq!(
        fs::read_to_string(dir.join("sid").join("tool-results").join("o.txt")).unwrap(),
        "***"
    );
    assert_eq!(
        scrub_turn_records("k", AgentHarness::ClaudeCode, Some(&t), Some("sid"), &[]),
        ScrubTally::default()
    );
    let _ = fs::remove_dir_all(&dir);
}

/// 받은 것을 파일로 남기는 가짜 — 비밀 마운트는 실제 파일, 열쇠·lane 키는 표식 파일.
struct FileIo {
    dir: PathBuf,
    fail_prepare: Option<LaunchStep>,
    fail_release: Option<LaunchStep>,
    released: Vec<LaunchStep>,
}

impl FileIo {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hk-release-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        FileIo {
            dir,
            fail_prepare: None,
            fail_release: None,
            released: Vec::new(),
        }
    }
    fn mark(&self, step: LaunchStep) -> PathBuf {
        self.dir.join(format!("{step:?}"))
    }
    fn left(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(&self.dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        v.sort();
        v
    }
}

impl LaunchIo for FileIo {
    type Out = ();
    fn prepare(&mut self, step: LaunchStep) -> Result<(), String> {
        // 실패해도 서버·디스크에는 반쯤 남았을 수 있다 — 표식을 먼저 남긴다.
        fs::write(self.mark(step), b"x").unwrap();
        if self.fail_prepare == Some(step) {
            Err("lost reply".into())
        } else {
            Ok(())
        }
    }
    fn spawn(&mut self) {}
}

impl LaunchRelease for FileIo {
    fn release(&mut self, step: LaunchStep) -> Result<(), String> {
        self.released.push(step);
        if self.fail_release == Some(step) {
            return Err("busy".into());
        }
        // 없는 것에도 무해하다.
        match fs::remove_file(self.mark(step)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// #2012 security ⑥: 비밀을 받은 뒤 막힘 → 마운트가 남지 않는다.
#[test]
fn blocked_after_secrets_leaves_no_mount() {
    let mut io = FileIo::new("blocked");
    let n = Cell::new(0);
    // 열쇠·비밀 앞은 통과, lane 키 앞에서 임대를 잃는다.
    let r = launch(ALL, &mut io, &mut || {
        n.set(n.get() + 1);
        if n.get() == 3 {
            Err(SpawnBlocked::FencedOut)
        } else {
            Ok(())
        }
    });
    assert_eq!(r.launched, Launched::Blocked(SpawnBlocked::FencedOut));
    assert_eq!(r.attempted, [LaunchStep::TurnKeys, LaunchStep::Secrets]);
    assert_eq!(io.left(), ["Secrets", "TurnKeys"]);
    assert!(release_launch(&r.attempted, &mut io).is_empty());
    assert!(io.left().is_empty(), "마운트·열쇠가 남지 않는다");
    assert_eq!(
        io.released,
        [LaunchStep::Secrets, LaunchStep::TurnKeys],
        "거꾸로 거둔다"
    );
}

/// #2012 security ⑤: 열쇠 맡기기가 Err 여도 거두기를 한 번 시도한다(응답만 놓쳤을 수 있다).
#[test]
fn turn_keys_err_still_revoked_once() {
    let mut io = FileIo::new("keys");
    io.fail_prepare = Some(LaunchStep::TurnKeys);
    let r = launch(ALL, &mut io, &mut || Ok(()));
    assert_eq!(r.launched, Launched::SetupFailed(LaunchStep::TurnKeys));
    assert!(!r.turn_keys_registered);
    assert_eq!(r.attempted, [LaunchStep::TurnKeys]);
    release_launch(&r.attempted, &mut io);
    assert_eq!(io.released, [LaunchStep::TurnKeys]);
    assert!(io.left().is_empty());
    // 다시 거둬도 무해하다(없는 열쇠).
    assert!(release_launch(&r.attempted, &mut io).is_empty());
}

/// 준비 실패 뒤에도 그 전에 받은 것과 반쯤 받은 것을 거둔다.
#[test]
fn setup_failure_releases_earlier_and_partial_steps() {
    let mut io = FileIo::new("setup");
    io.fail_prepare = Some(LaunchStep::LaneKeys);
    let r = launch(ALL, &mut io, &mut || Ok(()));
    assert_eq!(r.launched, Launched::SetupFailed(LaunchStep::LaneKeys));
    assert_eq!(
        r.attempted,
        [
            LaunchStep::TurnKeys,
            LaunchStep::Secrets,
            LaunchStep::LaneKeys
        ]
    );
    release_launch(&r.attempted, &mut io);
    assert!(io.left().is_empty());
}

/// 한 단계 거두기가 실패해도 나머지를 거두고, 실패한 단계만 돌려준다.
#[test]
fn release_continues_past_failure() {
    let mut io = FileIo::new("cont");
    io.fail_release = Some(LaunchStep::Secrets);
    let r = launch(ALL, &mut io, &mut || Ok(()));
    assert_eq!(r.launched, Launched::Ran(()));
    let failed = release_launch(&r.attempted, &mut io);
    assert_eq!(failed, [LaunchStep::Secrets]);
    assert_eq!(
        io.released,
        [
            LaunchStep::LaneKeys,
            LaunchStep::Secrets,
            LaunchStep::TurnKeys
        ]
    );
    assert_eq!(io.left(), ["Secrets"]);
}

/// 처음부터 막혔으면 거둘 것이 없다.
#[test]
fn blocked_up_front_releases_nothing() {
    let mut io = FileIo::new("none");
    let r = launch(ALL, &mut io, &mut || Err(SpawnBlocked::Canceled));
    assert!(r.attempted.is_empty());
    assert!(release_launch(&r.attempted, &mut io).is_empty());
    assert!(io.released.is_empty());
}

/// 거두기를 센다 — 정확히 한 번인지 본다.
#[derive(Clone, Default)]
struct Count(std::rc::Rc<std::cell::RefCell<Vec<LaunchStep>>>);

impl LaunchRelease for Count {
    fn release(&mut self, step: LaunchStep) -> Result<(), String> {
        self.0.borrow_mut().push(step);
        Ok(())
    }
}

/// 띄우기에서 패닉하는 가짜.
struct PanicIo;

impl LaunchIo for PanicIo {
    type Out = ();
    fn prepare(&mut self, _: LaunchStep) -> Result<(), String> {
        Ok(())
    }
    fn spawn(&mut self) {
        panic!("harness blew up");
    }
}

type GateFn = Box<dyn FnMut() -> Result<(), SpawnBlocked>>;

#[test]
fn guard_releases_once_on_every_branch() {
    // Ran · Blocked(중간) · SetupFailed 각각 정확히 한 번.
    let cases: Vec<(GateFn, Option<LaunchStep>)> = vec![
        (Box::new(|| Ok(())), None),
        (
            Box::new({
                let mut n = 0;
                move || {
                    n += 1;
                    if n == 3 {
                        Err(SpawnBlocked::FencedOut)
                    } else {
                        Ok(())
                    }
                }
            }),
            None,
        ),
        (Box::new(|| Ok(())), Some(LaunchStep::Secrets)),
    ];
    for (mut gate, fail_at) in cases {
        let c = Count::default();
        let mut guard = LaunchGuard::new(c.clone());
        let mut io = Io {
            fail_at,
            ..Io::default()
        };
        let r = launch_guarded(ALL, &mut io, &mut *gate, &mut guard);
        assert_eq!(guard.attempted(), r.attempted.as_slice());
        let want: Vec<LaunchStep> = r.attempted.iter().rev().copied().collect();
        assert!(guard.finish().is_empty());
        assert_eq!(*c.0.borrow(), want, "{:?}", r.launched);
    }
}

#[test]
fn guard_releases_on_panic_in_spawn() {
    let c = Count::default();
    let c2 = c.clone();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut guard = LaunchGuard::new(c2);
        launch_guarded(ALL, &mut PanicIo, &mut || Ok(()), &mut guard);
    }));
    assert!(res.is_err());
    assert_eq!(
        *c.0.borrow(),
        [
            LaunchStep::LaneKeys,
            LaunchStep::Secrets,
            LaunchStep::TurnKeys
        ],
        "패닉해도 받은 것은 모두 한 번 거둔다"
    );
}

#[test]
fn guard_releases_on_early_return_and_not_twice() {
    fn body(c: Count) -> Result<(), String> {
        let mut guard = LaunchGuard::new(c);
        let mut io = Io::default();
        launch_guarded(ALL, &mut io, &mut || Ok(()), &mut guard);
        Err("timeout".to_string())?; // 정리를 잊은 조기 반환
        guard.finish();
        Ok(())
    }
    let c = Count::default();
    assert!(body(c.clone()).is_err());
    assert_eq!(c.0.borrow().len(), 3, "Drop 이 한 번 거둔다");

    // finish 뒤 Drop 은 다시 거두지 않는다.
    let c = Count::default();
    let mut guard = LaunchGuard::new(c.clone());
    let mut io = Io::default();
    launch_guarded(ALL, &mut io, &mut || Ok(()), &mut guard);
    guard.finish();
    assert_eq!(c.0.borrow().len(), 3);
}

#[test]
fn turn_release_is_harmless_when_repeated_or_absent() {
    let ends = Cell::new(0);
    let secrets = Cell::new(0);
    let lane = Cell::new(0);
    let mut end_keys = || {
        ends.set(ends.get() + 1);
        Ok(())
    };
    let mut r = TurnRelease {
        end_turn_keys: &mut end_keys,
        end_secrets: Some(Box::new(|| secrets.set(secrets.get() + 1))),
        provider_env_done: Some(Box::new(|| lane.set(lane.get() + 1))),
    };
    let all = [
        LaunchStep::TurnKeys,
        LaunchStep::Secrets,
        LaunchStep::LaneKeys,
    ];
    assert!(release_launch(&all, &mut r).is_empty());
    assert!(release_launch(&all, &mut r).is_empty());
    assert_eq!((secrets.get(), lane.get()), (1, 1), "비밀·lane 은 한 번만");
    assert_eq!(
        ends.get(),
        2,
        "열쇠 끝은 모르는 턴에도 무해하니 그대로 보낸다"
    );
    // 비밀·lane 을 받지 않은 턴(닫개 없음)도 무해하다.
    let mut end_keys = || Ok(());
    let mut r = TurnRelease {
        end_turn_keys: &mut end_keys,
        end_secrets: None,
        provider_env_done: None,
    };
    assert!(release_launch(&all, &mut r).is_empty());
}

/// #2014 security nit a: 열쇠 거두기 HTTP 실패는 `failed` 에 잡힌다.
#[test]
fn turn_keys_end_failure_is_counted() {
    let mut end_keys = || Err("status 500".to_string());
    let lane = Cell::new(0);
    let mut r = TurnRelease {
        end_turn_keys: &mut end_keys,
        end_secrets: None,
        provider_env_done: Some(Box::new(|| lane.set(lane.get() + 1))),
    };
    let failed = release_launch(&[LaunchStep::TurnKeys, LaunchStep::LaneKeys], &mut r);
    assert_eq!(failed, [LaunchStep::TurnKeys]);
    assert_eq!(lane.get(), 1, "나머지는 계속 거둔다");
}

/// release 가 패닉한다.
struct PanicRelease(std::rc::Rc<std::cell::RefCell<Vec<LaunchStep>>>);

impl LaunchRelease for PanicRelease {
    fn release(&mut self, step: LaunchStep) -> Result<(), String> {
        self.0.borrow_mut().push(step);
        if step == LaunchStep::Secrets {
            panic!("unmount blew up");
        }
        Ok(())
    }
}

/// #2014 security nit b: 되감기 중 Drop 안에서 release 가 다시 패닉해도 abort 하지 않고, 나머지 단계를 거두며 그 단계를
/// 실패로 센다.
#[test]
fn release_panic_during_unwind_does_not_abort() {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let s2 = seen.clone();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut guard = LaunchGuard::new(PanicRelease(s2));
        launch_guarded(ALL, &mut PanicIo, &mut || Ok(()), &mut guard);
    }));
    // 바깥 패닉(spawn)만 올라오고, 프로세스는 살아 있다.
    assert!(res.is_err());
    assert_eq!(
        *seen.borrow(),
        [
            LaunchStep::LaneKeys,
            LaunchStep::Secrets,
            LaunchStep::TurnKeys
        ]
    );
    // 패닉하지 않는 길에서도 실패로 센다.
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let failed = release_launch(
        &[LaunchStep::TurnKeys, LaunchStep::Secrets],
        &mut PanicRelease(seen),
    );
    assert_eq!(failed, [LaunchStep::Secrets]);
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hk-launch-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// 기록 찾기(claude) → 턴 끝 가리기가 쓰는 경로와 **같은** 경로(기록 파일 + `<sessionId>/`).
#[test]
fn claude_transcript_lookup_matches_record_paths() {
    let root = tmp("find-claude");
    let cfg = root.join("cfg");
    let proj = cfg.join("projects").join("-w-x");
    fs::create_dir_all(&proj).unwrap();
    let sid = "11111111-2222-4333-8444-555555555555";
    let file = proj.join(format!("{sid}.jsonl"));
    fs::write(&file, "{}\n").unwrap();
    let homes = TranscriptHomes {
        claude_config_dir: Some(&cfg),
        ..TranscriptHomes::default()
    };
    let (t, paths) = transcript_record_paths(AgentHarness::ClaudeCode, Some(sid), homes);
    assert_eq!(t.as_deref(), Some(file.as_path()));
    assert_eq!(
        paths,
        turn_record_paths(AgentHarness::ClaudeCode, Some(&file), Some(sid))
    );
    assert_eq!(paths, vec![file.clone(), proj.join(sid)]);
    // 세션 id 가 없거나 경로 꼴이면 찾지 않는다.
    assert!(
        transcript_record_paths(AgentHarness::ClaudeCode, None, homes)
            .1
            .is_empty()
    );
    assert!(
        transcript_record_paths(AgentHarness::ClaudeCode, Some("../x"), homes)
            .1
            .is_empty()
    );
    let _ = fs::remove_dir_all(&root);
}

/// 기록 찾기(codex) → rollout 하나(옆 디렉터리 없음).
#[test]
fn codex_transcript_lookup_is_the_rollout_only() {
    let root = tmp("find-codex");
    let day = root.join("sessions").join("2026").join("11").join("13");
    fs::create_dir_all(&day).unwrap();
    let sid = "0199a2b3-c4d5-7e6f-8a9b-0c1d2e3f4a5b";
    let file = day.join(format!("rollout-2026-11-13T09-00-00-{sid}.jsonl"));
    fs::write(&file, "{}\n").unwrap();
    let homes = TranscriptHomes {
        codex_home: Some(&root),
        ..TranscriptHomes::default()
    };
    let (t, paths) = transcript_record_paths(AgentHarness::Codex, Some(sid), homes);
    assert_eq!(t.as_deref(), Some(file.as_path()));
    assert_eq!(paths, vec![file]);
    let _ = fs::remove_dir_all(&root);
}

/// security p2-2b ④ — pi 기록은 **이 턴의 pi 홈**(lane 이면 스레드 홈)의 `sessions/` 안에서만 찾는다. claude 자리·사람의
/// `~/.pi` 에 같은 이름이 있어도 보지 않는다. pi 홈을 모르면 찾지 않는다.
#[test]
fn pi_transcript_lookup_stays_in_turn_pi_home() {
    let root = tmp("find-pi");
    let sid = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    let thread = root.join("lane").join("threads").join("abc");
    fs::create_dir_all(thread.join("sessions")).unwrap();
    let file = thread
        .join("sessions")
        .join(format!("2026-11-15T00-00-00_{sid}.jsonl"));
    fs::write(&file, "{}\n").unwrap();
    // 사람 홈·claude 자리에 같은 세션 이름을 둔다 — 보면 안 된다.
    let human = root.join("home").join(".pi").join("agent").join("sessions");
    fs::create_dir_all(&human).unwrap();
    fs::write(
        human.join(format!("2099-01-01T00-00-00_{sid}.jsonl")),
        "{}\n",
    )
    .unwrap();
    let cfg = root.join("cfg").join("projects").join("-w");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join(format!("{sid}.jsonl")), "{}\n").unwrap();
    let home = root.join("home");
    let cfg_root = root.join("cfg");
    let homes = TranscriptHomes {
        claude_config_dir: Some(&cfg_root),
        home: Some(&home),
        pi_home: Some(&thread),
        ..TranscriptHomes::default()
    };
    let (t, paths) = transcript_record_paths(AgentHarness::Pi, Some(sid), homes);
    assert_eq!(t.as_deref(), Some(file.as_path()));
    assert_eq!(paths, vec![file.clone(), file.with_extension("")]);
    let no_home = TranscriptHomes {
        pi_home: None,
        ..homes
    };
    assert_eq!(find_transcript(AgentHarness::Pi, Some(sid), no_home), None);
    let _ = fs::remove_dir_all(&root);
}
