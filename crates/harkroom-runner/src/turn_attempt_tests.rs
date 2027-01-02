use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Mutex;

use harkroom_proto::p1::RunnerLinkResponse;

use super::*;
use crate::link::LinkRequest;
use crate::rest::{TURN_KEYS_END_PATH, TURN_KEYS_PATH, issue_turn_keys};
use crate::turn_launch_io::LaneEnv;

struct Link {
    status: BTreeMap<&'static str, u16>,
    seen: Mutex<Vec<String>>,
}

impl Link {
    fn new(pairs: &[(&'static str, u16)]) -> Self {
        Link {
            status: pairs.iter().copied().collect(),
            seen: Mutex::new(Vec::new()),
        }
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl RunnerLink for &Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let LinkRequest::Http { path, .. } = req else {
            panic!("mcp")
        };
        self.seen.lock().unwrap().push(path.clone());
        let status = self.status.get(path.as_str()).copied().unwrap_or(0);
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status,
            body: "{}".into(),
        }
    }
}

/// 일어난 일을 차례로 적는다.
#[derive(Default)]
struct Log(RefCell<Vec<String>>);

impl Log {
    fn push(&self, s: &str) {
        self.0.borrow_mut().push(s.to_string());
    }
    fn all(&self) -> Vec<String> {
        self.0.borrow().clone()
    }
}

impl LeaseNotice for Log {
    fn lease_ended(&self, cause: &str) {
        self.push(&format!("lease_ended:{cause}"));
    }
}

fn turn() -> OpenTurn {
    OpenTurn {
        turn_id: "t1".into(),
        cause: Some("m1".into()),
        keys: issue_turn_keys(),
        workspace: None,
        boxed: false,
    }
}

const KEYS_SECRETS: LaunchPlan = LaunchPlan {
    turn_keys: true,
    secrets: true,
    lane_keys: false,
};

fn input<'a>(
    client: &'a HarkroomRestClient<&'a Link>,
    log: &'a Log,
) -> AttemptInput<'a, &'a Link, &'static str> {
    AttemptInput {
        plan: KEYS_SECRETS,
        client,
        lane: None,
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        turn: turn(),
        mount_secrets: Some(Box::new(move || {
            log.push("mount");
            Ok(())
        })),
        spawn: Box::new(move |_env: LaneEnv| {
            log.push("spawn");
            "out"
        }),
        after_run: Some(Box::new(move |_o: &&str| log.push("scrub"))),
    }
}

/// 돌았다 → 기록 가리기가 임대 끝내기 **전에**, 임대 끝 알림은 `notify_secret_lease_ended(cause)` 한 번, 열쇠는 거둔다.
#[test]
fn ran_scrubs_before_lease_end_and_releases_once() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let r = attempt_once(input(&client, &log), &log, &mut || Ok(()));
    assert_eq!(r, Attempted::Ran("out"));
    assert_eq!(log.all(), ["mount", "spawn", "scrub", "lease_ended:m1"]);
    assert_eq!(link.seen(), [TURN_KEYS_PATH, TURN_KEYS_END_PATH]);
}

/// 비밀을 받은 뒤 띄우기 직전에 [중단] → 안 띄우고, 가리기도 없고, 임대는 한 번 끝낸다.
#[test]
fn blocked_after_secrets_ends_lease_without_spawn() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let mut n = 0;
    let r = attempt_once(input(&client, &log), &log, &mut || {
        n += 1;
        if n == 3 {
            Err(SpawnBlocked::Canceled)
        } else {
            Ok(())
        }
    });
    assert_eq!(r, Attempted::Blocked(SpawnBlocked::Canceled));
    assert_eq!(log.all(), ["mount", "lease_ended:m1"]);
    assert_eq!(link.seen(), [TURN_KEYS_PATH, TURN_KEYS_END_PATH]);
}

/// 처음부터 임대를 잃었다 → 아무것도 맡기지·받지 않고, 끝낼 임대도 거둘 열쇠도 없다.
#[test]
fn fenced_up_front_touches_nothing() {
    let link = Link::new(&[]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let r = attempt_once(input(&client, &log), &log, &mut || {
        Err(SpawnBlocked::FencedOut)
    });
    assert_eq!(r, Attempted::Blocked(SpawnBlocked::FencedOut));
    assert!(log.all().is_empty());
    assert!(link.seen().is_empty());
}

/// 열쇠 맡기기 실패 → 접힌 코드와 결말, 거두기는 보낸다.
#[test]
fn setup_failure_returns_code_and_turn_end() {
    let link = Link::new(&[(TURN_KEYS_PATH, 500), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let r = attempt_once(input(&client, &log), &log, &mut || Ok(()));
    assert_eq!(
        r,
        Attempted::SetupFailed {
            step: LaunchStep::TurnKeys,
            code: "turn_keys".into()
        }
    );
    assert!(log.all().is_empty(), "비밀 단계 전이라 임대도 안 건드린다");
    assert_eq!(link.seen(), [TURN_KEYS_PATH, TURN_KEYS_END_PATH]);
    assert!(matches!(
        setup_failure_end(LaunchStep::TurnKeys, "turn_keys"),
        TurnEnd::Other { .. }
    ));
}

#[test]
fn lane_setup_failure_folds_to_provider_lane_end() {
    match setup_failure_end(LaunchStep::LaneKeys, "operator_unreachable") {
        TurnEnd::ProviderLane { code, recallable } => {
            assert_eq!(code, "operator_unreachable");
            assert_eq!(recallable, provider_lane_recallable("operator_unreachable"));
        }
        other => panic!("{other:?}"),
    }
}

/// 띄우기에서 패닉 → 가드 Drop 이 임대를 한 번 끝낸다(가리기는 못 했다).
#[test]
fn panic_in_spawn_still_ends_lease_once() {
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut i = input(&client, &log);
        i.spawn = Box::new(|_| panic!("pty died"));
        attempt_once(i, &log, &mut || Ok(()))
    }));
    assert!(res.is_err());
    assert_eq!(log.all(), ["mount", "lease_ended:m1"]);
    assert_eq!(link.seen(), [TURN_KEYS_PATH, TURN_KEYS_END_PATH]);
}

#[cfg(unix)]
/// after_run: 기록 파일 + `<sessionId>/` 의 tool-results·subagents 를 턴 열쇠 + 임대 비밀 바늘로 모두 가린다.
#[test]
fn scrub_after_run_covers_all_record_paths_with_key_and_secret_needles() {
    let root = std::env::temp_dir().join(format!("hk-attempt-scrub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let lease = root.join("lease");
    std::fs::create_dir_all(&lease).unwrap();
    let secret = format!("sk-{}", "z".repeat(30));
    std::fs::write(lease.join("secret-1"), &secret).unwrap();
    // 심링크·큰 파일은 바늘을 만들지 않는다.
    std::os::unix::fs::symlink("/etc/hosts", lease.join("link")).unwrap();
    let proj = root.join("proj");
    std::fs::create_dir_all(proj.join("sid").join("tool-results")).unwrap();
    std::fs::create_dir_all(proj.join("sid").join("subagents")).unwrap();
    let key = format!("hkt_bridge_{}", "k".repeat(30));
    let t = proj.join("sid.jsonl");
    std::fs::write(&t, format!("{key} {secret}")).unwrap();
    std::fs::write(proj.join("sid").join("tool-results").join("o.txt"), &secret).unwrap();
    std::fs::write(proj.join("sid").join("subagents").join("a.jsonl"), &key).unwrap();
    let secrets = TurnSecrets::build("", &[&key], Some(&lease));
    let tally = scrub_after_run(
        "k",
        AgentHarness::ClaudeCode,
        Some(&t),
        Some("sid"),
        &secrets,
    );
    assert_eq!(tally.replaced, 4, "{tally:?}");
    for p in [
        t.clone(),
        proj.join("sid/tool-results/o.txt"),
        proj.join("sid/subagents/a.jsonl"),
    ] {
        let body = std::fs::read_to_string(&p).unwrap();
        assert!(
            !body.contains(&key) && !body.contains(&secret),
            "{}",
            p.display()
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// 하네스 env 로 가는 값은 `Debug`(로그)에 실리지 않는다.
#[test]
fn spawn_side_debug_shows_names_not_values() {
    use crate::turn_env::{ChildEnvInput, TurnKeys};
    let lane: BTreeMap<String, String> = [(
        "ANTHROPIC_AUTH_TOKEN".to_string(),
        "tok-lane-secret-1".to_string(),
    )]
    .into();
    let keys = TurnKeys {
        shell: "shell-key-value-1".into(),
        bridge: "bridge-key-value-1".into(),
    };
    let mut input = ChildEnvInput::new(AgentHarness::ClaudeCode);
    input.provider_env = Some(&lane);
    input.turn_keys = Some(&keys);
    let d = format!("{input:?} {keys:?}");
    assert!(d.contains("ANTHROPIC_AUTH_TOKEN"), "{d}");
    for v in [
        "tok-lane-secret-1",
        "shell-key-value-1",
        "bridge-key-value-1",
    ] {
        assert!(!d.contains(v), "{d}");
    }
    let plan = crate::turn_command::TurnPlan {
        command: "claude".to_string(),
        args: vec!["-p".into()],
        env: lane.clone(),
        stdin_file: None,
        cwd: None,
    };
    let d = format!("{plan:?}");
    assert!(
        d.contains("ANTHROPIC_AUTH_TOKEN") && !d.contains("tok-lane-secret-1"),
        "{d}"
    );
    // PTY 계획에는 env 로만 간다 — argv 에는 없다.
    let pty = plan.into_pty_plan();
    assert!(
        pty.env
            .iter()
            .any(|(k, v)| k == "ANTHROPIC_AUTH_TOKEN" && v == "tok-lane-secret-1")
    );
    assert!(pty.args.iter().all(|a| !a.contains("tok-lane-secret-1")));
}

/// 임대 끝 알림 때 턴 설정 파일이 아직 있었는지 적는다.
struct FileProbe<'a> {
    file: &'a std::path::Path,
    log: &'a Log,
}

impl LeaseNotice for FileProbe<'_> {
    fn lease_ended(&self, _cause: &str) {
        self.log
            .push(&format!("lease_ended:file_present={}", self.file.exists()));
    }
}

fn turn_files(root: &std::path::Path) -> (crate::turn_mcp_plan::TurnFiles, std::path::PathBuf) {
    let dir = root.join(crate::provider_lane::TURN_MCP_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("t1.json");
    std::fs::write(&f, "{}").unwrap();
    let plan = crate::turn_mcp_plan::TurnMcpPlan {
        turn_keys: None,
        mcp_config_path: f.clone(),
        opencode_turn_config: None,
        owned_turn_config: None,
        lane_shell_env: None,
    };
    (crate::turn_mcp_plan::TurnFiles::of(&plan, root, "t1"), f)
}

/// #2024 security: 턴 설정 파일은 정리 가드(열쇠 거두기·임대 끝)와 기록 가리기가 끝난 **뒤에** 지운다.
#[test]
fn turn_files_removed_after_guard_and_scrub() {
    let root = std::env::temp_dir().join(format!("hk-attempt-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (files, f) = turn_files(&root);
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let mut i = input(&client, &log);
    let fp = f.clone();
    let lg = &log;
    i.after_run = Some(Box::new(move |_| {
        lg.push(&format!("scrub:file_present={}", fp.exists()))
    }));
    let probe = FileProbe {
        file: &f,
        log: &log,
    };
    let r = attempt_with_files(files, i, &probe, &mut || Ok(()));
    assert_eq!(r, Attempted::Ran("out"));
    assert_eq!(
        log.all(),
        [
            "mount",
            "spawn",
            "scrub:file_present=true",
            "lease_ended:file_present=true"
        ]
    );
    assert!(!f.exists(), "가드 뒤에 지웠다");
    let _ = std::fs::remove_dir_all(&root);
}

/// 패닉이어도 가드가 먼저 풀리고 파일은 그 뒤에 지워진다.
#[test]
fn turn_files_removed_after_guard_on_panic() {
    let root = std::env::temp_dir().join(format!("hk-attempt-files-panic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (files, f) = turn_files(&root);
    let link = Link::new(&[(TURN_KEYS_PATH, 200), (TURN_KEYS_END_PATH, 200)]);
    let client = HarkroomRestClient::new(&link);
    let log = Log::default();
    let probe = FileProbe {
        file: &f,
        log: &log,
    };
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut i = input(&client, &log);
        i.spawn = Box::new(|_| panic!("pty died"));
        attempt_with_files(files, i, &probe, &mut || Ok(()))
    }));
    assert!(res.is_err());
    assert_eq!(log.all(), ["mount", "lease_ended:file_present=true"]);
    assert!(!f.exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// #2030 security: 한 [`TurnSecrets`] 가 결과 접기(실패 문장)·턴 뒤 글·기록 가리기에 **같은 목록**으로 들어간다 —
/// 임대 비밀과 턴 열쇠가 세 자리 모두에서 가려진다.
#[test]
fn one_turn_secrets_masks_failure_after_turn_text_and_records() {
    use crate::turn_end::EndState;
    use crate::turn_failure::{ExitFacts, FailFacts, pick_failure};
    let root = std::env::temp_dir().join(format!("hk-turn-secrets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let lease = root.join("lease");
    std::fs::create_dir_all(&lease).unwrap();
    let secret = format!("sk-live-{}", "q".repeat(30));
    std::fs::write(lease.join("secret-1"), &secret).unwrap();
    let key = format!("hkt_shell_{}", "w".repeat(30));
    let pat = "hk_pat_secret_value_66";
    let s = TurnSecrets::build(pat, &[&key], Some(&lease));

    // ① 결과 접기 — 턴 도중 API 오류 문장.
    let end = EndState {
        api_error: Some(format!("401 {secret} {key} {pat}")),
        ..EndState::default()
    };
    let f = FailFacts {
        exit: ExitFacts {
            exit_code: 1,
            timed_out: false,
            tail: "",
            injected: true,
        },
        end: &end,
        canceled_by: None,
        fenced_out: false,
        thread_unreadable: false,
        turn_timeout_ms: 1,
        harness_stall_ms: 1,
    };
    let msg = pick_failure(&f, s.pat(), s.needles()).message();
    // ② 턴 뒤 글 — 예약 턴 끝말.
    let said = format!("끝 {secret} {key} {pat}");
    let wake = crate::silent_notice::silent_wake_notice(Some(&said), s.pat(), s.needles());
    for text in [&msg, &wake] {
        assert!(
            !text.contains(&secret) && !text.contains(&key) && !text.contains(pat),
            "{text}"
        );
    }
    // ③ 기록 가리기.
    let t = root.join("t.jsonl");
    std::fs::write(&t, format!("{secret} {key}")).unwrap();
    let tally = scrub_after_run("k", AgentHarness::Codex, Some(&t), None, &s);
    assert_eq!(tally.replaced, 2);
    // Debug 는 개수만.
    let d = format!("{s:?}");
    assert!(
        !d.contains(pat) && !d.contains(&secret) && !d.contains(&key),
        "{d}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
/// T3a: 임대 폴더 읽기 — 없음은 빈 목록, 못 읽음(권한·링크 칸)은 `LeaseUnreadable`.
#[test]
fn lease_needles_checked_tells_missing_from_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join(format!("hk-t3a-chk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(lease_needles_checked(&base.join("none")), Ok(vec![]));
    let d = base.join("perm");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("K"), "SOME-SECRET-VALUE-ABCDEFG").unwrap();
    assert!(
        lease_needles_checked(&d)
            .unwrap()
            .iter()
            .any(|n| n.contains("SOME-SECRET"))
    );
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o000)).unwrap();
    let r = lease_needles_checked(&d);
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(r, Err(LeaseUnreadable));
    let l = base.join("link");
    std::fs::create_dir_all(&l).unwrap();
    std::os::unix::fs::symlink(d.join("K"), l.join("K")).unwrap();
    assert_eq!(lease_needles_checked(&l), Err(LeaseUnreadable));
    let _ = std::fs::remove_dir_all(&base);
}

/// 키의 추가 설정에서 비밀로 본 값은 임대 폴더에 없어도 기록·통지에서 가려지고, 보통 설정값은 그대로 보인다.
#[test]
fn extra_setting_values_are_masked_in_records_and_notices() {
    let root = std::env::temp_dir().join(format!("hk-attempt-extra-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let lane: BTreeMap<String, String> = [
        ("MY_TOKEN", "opaque-value-1"),
        ("DB_PASSWORD", "hunter2-hunter2"),
        ("AWS_REGION", "us-east-1"),
        ("DEBUG", "true"),
        ("LEVEL", "1"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .into();
    let secrets = TurnSecrets::build("", &[], None)
        .with_values(&crate::secret_mask::lane_secret_values(&lane));
    let plain = "region=us-east-1 debug=true level=1";
    let printed = format!("opaque-value-1 hunter2-hunter2 {plain}");
    let t = root.join("sid.jsonl");
    std::fs::write(&t, &printed).unwrap();
    scrub_after_run(
        "k",
        AgentHarness::ClaudeCode,
        Some(&t),
        Some("sid"),
        &secrets,
    );
    let masked = format!("*** *** {plain}");
    assert_eq!(std::fs::read_to_string(&t).unwrap(), masked);
    // 실패 인용·통지도 같은 목록을 쓴다.
    let notice = secrets.notice_secrets().guard_body(&printed).unwrap();
    assert!(!notice.contains("opaque-value-1") && !notice.contains("hunter2"));
    assert!(notice.contains(plain), "{notice}");
    let _ = std::fs::remove_dir_all(&root);
}
