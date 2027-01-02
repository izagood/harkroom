use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use harkroom_proto::p1::RunnerLinkResponse;

use super::*;
use crate::adapter::AgentHarness;
use crate::link::LinkRequest;
use crate::rest::{
    HarkroomRestClient, OpenTurn, TURN_KEYS_END_PATH, TURN_KEYS_PATH, issue_turn_keys,
};
use crate::turn_end::EndState;
use crate::turn_failure::StallInputs;
use crate::turn_launch::LaunchPlan;
use crate::turn_mcp_plan::TurnMcpPlan;
use crate::turn_notice::quoted_line;
use crate::turn_outcome::{OutcomeFacts, attempt_outcome};

struct Link {
    status: BTreeMap<&'static str, u16>,
    /// 지나간 HTTP 경로 — 활동 보고(#176)가 몇 번 나갔는지 센다.
    hits: Mutex<Vec<String>>,
    /// 활동 보고가 나가는 순간 읽을 기록 파일과 그때 본 내용 — 보고가 가리기 뒤인지 본다.
    watch: Option<PathBuf>,
    seen_at_activity: Mutex<Option<String>>,
    /// 활동 보고에 실린 본문(없으면 `None`) — 턴 토큰(PX0).
    activity_bodies: Mutex<Vec<Option<String>>>,
}

impl Link {
    fn activity_reports(&self) -> usize {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.as_str() == "/agent/activity")
            .count()
    }
}

impl RunnerLink for &Link {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let LinkRequest::Http { path, body, .. } = req else {
            panic!("mcp")
        };
        self.hits.lock().unwrap().push(path.clone());
        if path == "/agent/activity" {
            self.activity_bodies.lock().unwrap().push(body);
        }
        if path == "/agent/activity"
            && let Some(rec) = &self.watch
        {
            *self.seen_at_activity.lock().unwrap() = std::fs::read_to_string(rec).ok();
        }
        let status = self.status.get(path.as_str()).copied().unwrap_or(0);
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status,
            body: "{}".into(),
        }
    }
}

/// 일어난 일을 적고, 임대 끝에는 오퍼레이터처럼 임대 디렉터리를 지운다.
struct Ops {
    log: RefCell<Vec<String>>,
    lease: PathBuf,
}

impl Ops {
    fn push(&self, s: &str) {
        self.log.borrow_mut().push(s.into());
    }
    fn all(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
}

impl LeaseNotice for Ops {
    fn lease_ended(&self, _c: &str) {
        self.push("lease_ended");
        let _ = std::fs::remove_dir_all(&self.lease);
    }
}

const PAT: &str = "hk_pat_secret_value_88";
const SID: &str = "11111111-2222-4333-8444-555555555555";

struct World {
    root: PathBuf,
    cfg: PathBuf,
    lease: PathBuf,
    record: PathBuf,
    turn_cfg: PathBuf,
    key: String,
    secret: String,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 비밀 파일은 **아직 없다** — 마운트 닫개가 쓴다. 기록 파일도 하네스(띄우기 닫개)가 쓴다.
fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("hk-run-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cfg = root.join("cfg");
    let proj = cfg.join("projects").join("-w");
    std::fs::create_dir_all(&proj).unwrap();
    let mcp = root.join(crate::provider_lane::TURN_MCP_DIR);
    std::fs::create_dir_all(&mcp).unwrap();
    let turn_cfg = mcp.join("t1.json");
    std::fs::write(&turn_cfg, "{}").unwrap();
    World {
        lease: root.join("lease"),
        record: proj.join(format!("{SID}.jsonl")),
        root,
        cfg,
        turn_cfg,
        key: format!("hkt_bridge_{}", "z".repeat(30)),
        secret: format!("sk-live-{}", "r".repeat(30)),
    }
}

fn files(w: &World) -> TurnFiles {
    let plan = TurnMcpPlan {
        turn_keys: None,
        mcp_config_path: w.turn_cfg.clone(),
        opencode_turn_config: None,
        owned_turn_config: None,
        lane_shell_env: None,
    };
    TurnFiles::of(&plan, &w.root, "t1")
}

fn setup(w: &World) -> AttemptSetup<'_> {
    AttemptSetup {
        files: files(w),
        secrets: SecretsSource {
            pat: PAT,
            turn_key_values: vec![w.key.clone()],
            lease_dir: Some(w.lease.clone()),
            link: crate::link_secrets::LinkSecrets::default(),
            lane_values: vec![],
        },
        scrub: RecordScrub {
            key: "k",
            session_id: Some(SID),
            cwd: None,
            homes: TranscriptHomes {
                claude_config_dir: Some(&w.cfg),
                ..TranscriptHomes::default()
            },
            lease_id: Some("lease-9"),
            attempt_id: Some("attempt-9"),
        },
    }
}

/// 마운트 닫개가 임대 디렉터리에 비밀을 쓰고, 띄우기 닫개(하네스)가 그 비밀과 턴 열쇠를 기록에 남긴다.
fn input<'a>(
    client: &'a HarkroomRestClient<&'a Link>,
    w: &'a World,
    ops: &'a Ops,
    code: i32,
) -> AttemptInput<'a, &'a Link, PtyOut> {
    AttemptInput {
        plan: LaunchPlan {
            turn_keys: true,
            secrets: true,
            lane_keys: false,
        },
        client,
        lane: None,
        harness: AgentHarness::ClaudeCode,
        cause: "m1",
        turn: OpenTurn {
            turn_id: "t1".into(),
            cause: Some("m1".into()),
            keys: issue_turn_keys(),
            workspace: None,
            boxed: false,
        },
        mount_secrets: Some(Box::new(move || {
            ops.push("mount");
            std::fs::create_dir_all(&w.lease).unwrap();
            std::fs::write(w.lease.join("secret-1"), &w.secret).unwrap();
            Ok(())
        })),
        spawn: Box::new(move |_| {
            ops.push("spawn");
            std::fs::write(&w.record, format!("{} {}", w.key, w.secret)).unwrap();
            Ok(TurnResult {
                exit_code: code,
                timed_out: false,
                tail: String::new(),
                injected: true,
            })
        }),
        after_run: None,
    }
}

/// 결과 접기 닫개 — 받은 목록으로 비밀을 가려 보고(`masked`), 실제 결과를 접는다.
#[allow(clippy::result_large_err)]
fn outcome_with<'e>(
    end: &'e Mutex<EndState>,
    live: &'e LiveTurn,
    w: &'e World,
    masked: &'e Cell<bool>,
) -> impl FnOnce(Attempted<PtyOut>, &TurnSecrets) -> Result<TurnOk, AttemptError> + 'e {
    move |a, s| {
        let line = quoted_line(
            Some(&format!("{} {}", w.secret, w.key)),
            s.pat(),
            s.needles(),
        );
        masked.set(!line.contains(&w.secret) && !line.contains(&w.key));
        let end = end.lock().unwrap();
        attempt_outcome(
            a,
            &OutcomeFacts {
                end: &end,
                live,
                thread_unreadable: false,
                turn_timeout_ms: 1,
                harness_stall_ms: 1,
                stall: StallInputs {
                    watch_now: None,
                    screen_tail: "",
                    harness: AgentHarness::ClaudeCode,
                    signal: None,
                },
                recorded_after: None,
                turn_model: None,
                pat: s.pat(),
                secrets: s.needles(),
                stop_requested_at: None,
            },
        )
    }
}

fn link() -> Link {
    Link {
        status: [
            (TURN_KEYS_PATH, 200),
            (TURN_KEYS_END_PATH, 200),
            ("/agent/activity", 200),
        ]
        .into(),
        hits: Mutex::default(),
        watch: None,
        seen_at_activity: Mutex::default(),
        activity_bodies: Mutex::default(),
    }
}

/// #2032 security: 마운트한 비밀이 **실제 순서**(마운트 → 하네스 → 가리기 → 임대 끝)에서 기록·실패 문장·턴 뒤 글
/// 모두에서 가려진다 — 목록은 마운트 뒤·임대 끝 전에 지어져 임대 디렉터리가 지워진 뒤에도 그대로 쓰인다.
#[test]
fn mounted_secret_is_masked_in_records_outcome_and_after_turn() {
    let w = world("ok");
    let link = Link {
        watch: Some(w.record.clone()),
        ..link()
    };
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live) = (Mutex::new(EndState::default()), LiveTurn::default());
    let (outcome_masked, after_masked) = (Cell::new(false), Cell::new(false));
    let r = run_attempt(
        setup(&w),
        input(&client, &w, &ops, 0),
        &ops,
        &live,
        outcome_with(&end, &live, &w, &outcome_masked),
        |s| {
            let wake = crate::silent_notice::silent_wake_notice(
                Some(&format!("끝 {} {}", w.secret, w.key)),
                s.pat(),
                s.needles(),
            );
            after_masked.set(!wake.contains(&w.secret) && !wake.contains(&w.key));
            Ok(())
        },
    );
    assert!(r.is_ok());
    assert_eq!(ops.all(), ["mount", "spawn", "lease_ended"]);
    assert!(!w.lease.exists(), "임대가 끝나 비밀 파일이 지워졌다");
    let rec = std::fs::read_to_string(&w.record).unwrap();
    assert!(
        !rec.contains(&w.secret) && !rec.contains(&w.key),
        "기록: {rec}"
    );
    assert!(
        outcome_masked.get(),
        "결과 접기가 받은 목록에 마운트한 비밀이 있다"
    );
    assert!(
        after_masked.get(),
        "턴 뒤 글이 받은 목록에 마운트한 비밀이 있다"
    );
    assert!(!Path::new(&w.turn_cfg).exists());
    assert_eq!(
        link.activity_reports(),
        1,
        "턴이 끝나면 활동을 남긴다(#176)"
    );
    // security(#2354): 활동 보고(시한 없는 링크 요청)는 기록 가리기 **뒤**에 나간다.
    let seen = link.seen_at_activity.lock().unwrap().clone().unwrap();
    assert!(
        !seen.contains(&w.secret) && !seen.contains(&w.key),
        "활동 보고 때 기록이 아직 안 가려졌다: {seen}"
    );
    // PX0: 기록에 usage 가 없으면 본문 없이 — 예전과 같은 요청이다(0 을 보내지 않는다).
    assert_eq!(*link.activity_bodies.lock().unwrap(), [None]);
}

/// 러너 링크 비밀(턴 시작에 읽은 목록)이 이름표 없이 기록에 남아도 시도 끝 가리기가 지우고, 턴 열쇠·마운트한 비밀도 그대로 지운다.
#[test]
fn link_secrets_are_masked_in_the_record_after_the_run() {
    let w = world("link");
    let link = link();
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live) = (Mutex::new(EndState::default()), LiveTurn::default());
    let masked = Cell::new(false);
    let value = "v".repeat(32);
    let mut st = setup(&w);
    st.secrets.link = crate::link_secrets::LinkSecrets::read(&value, None);
    let mut i = input(&client, &w, &ops, 0);
    let (w2, v2) = (&w, value.clone());
    i.spawn = Box::new(move |_| {
        std::fs::write(&w2.record, format!("{} {} {v2} keep", w2.key, w2.secret)).unwrap();
        Ok(TurnResult {
            exit_code: 0,
            timed_out: false,
            tail: String::new(),
            injected: true,
        })
    });
    let r = run_attempt(
        st,
        i,
        &ops,
        &live,
        outcome_with(&end, &live, &w, &masked),
        |_| Ok(()),
    );
    assert!(r.is_ok());
    assert_eq!(
        std::fs::read_to_string(&w.record).unwrap(),
        "*** *** *** keep"
    );
}

/// PX0: 이 시도의 기록에 usage 가 있으면 활동 보고가 `tokens` 를 싣는다 — 수와 이름만.
#[test]
fn activity_report_carries_turn_tokens_from_the_record() {
    let w = world("tok");
    let link = link();
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live) = (Mutex::new(EndState::default()), LiveTurn::default());
    let masked = Cell::new(false);
    let mut inp = input(&client, &w, &ops, 0);
    inp.spawn = Box::new(|_| {
        // 시각은 시도 시작 뒤여야 센다 — 먼 뒷날로 적는다.
        let line = |id: &str, out: u64| {
            format!(
                r#"{{"type":"assistant","timestamp":"2999-01-01T00:00:00.000Z","message":{{"id":"{id}","model":"model-a","content":[{{"type":"text","text":"비밀 아닌 글"}}],"usage":{{"input_tokens":3,"output_tokens":{out},"cache_read_input_tokens":20}}}}}}"#
            )
        };
        std::fs::write(&w.record, format!("{}\n{}\n", line("m1", 4), line("m2", 6))).unwrap();
        Ok(TurnResult {
            exit_code: 0,
            timed_out: false,
            tail: String::new(),
            injected: true,
        })
    });
    let r = run_attempt(
        setup(&w),
        inp,
        &ops,
        &live,
        outcome_with(&end, &live, &w, &masked),
        |_| Ok(()),
    );
    assert!(r.is_ok());
    let bodies = link.activity_bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_str(bodies[0].as_deref().unwrap()).unwrap();
    let t = &body["tokens"];
    assert_eq!(
        (&t["harness"], &t["model"], &t["input"], &t["output"]),
        (
            &serde_json::json!("claude-code"),
            &serde_json::json!("model-a"),
            &serde_json::json!(6),
            &serde_json::json!(10)
        )
    );
    assert_eq!(
        (&t["cacheRead"], &t["cacheWrite"]),
        (&serde_json::json!(40), &serde_json::json!(0))
    );
    // F1c-5 — 이 턴의 임대 id 가 토큰 줄 꼬리표로 실린다.
    assert_eq!(t["turnLeaseId"], "lease-9");
    // K2 — 시도 id 와 모델별 줄도 같은 보고에 실린다.
    assert_eq!(t["attemptId"], "attempt-9");
    assert_eq!(
        t["models"],
        serde_json::json!([{ "input": 6, "output": 10, "cacheRead": 40, "cacheWrite": 0, "messages": 2, "model": "model-a" }])
    );
    assert_eq!(t["messages"], 2);
    assert!(t["durationMs"].is_u64());
    assert!(
        !bodies[0].as_deref().unwrap().contains("글"),
        "글은 싣지 않는다"
    );
}

/// 토큰 보고가 거절돼도(서버 오류) 턴은 그대로 끝난다. 다시 보내지도 않는다.
#[test]
fn a_failed_token_report_does_not_fail_the_turn() {
    let w = world("tokfail");
    let mut link = link();
    link.status.insert("/agent/activity", 500);
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live) = (Mutex::new(EndState::default()), LiveTurn::default());
    let masked = Cell::new(false);
    let mut inp = input(&client, &w, &ops, 0);
    inp.spawn = Box::new(|_| {
        std::fs::write(
            &w.record,
            r#"{"type":"assistant","timestamp":"2999-01-01T00:00:00.000Z","message":{"id":"m1","usage":{"input_tokens":3}}}"#,
        )
        .unwrap();
        Ok(TurnResult {
            exit_code: 0,
            timed_out: false,
            tail: String::new(),
            injected: true,
        })
    });
    let after_ran = Cell::new(false);
    let r = run_attempt(
        setup(&w),
        inp,
        &ops,
        &live,
        outcome_with(&end, &live, &w, &masked),
        |_| {
            after_ran.set(true);
            Ok(())
        },
    );
    assert!(r.is_ok());
    assert!(after_ran.get(), "턴 뒤 일도 이어서 돈다");
    let bodies = link.activity_bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].as_deref().unwrap().contains("\"tokens\""));
}

/// 실패해도 기록·실패 문장의 목록에 마운트한 비밀이 있다 · 턴 뒤 IO 는 돌지 않는다.
#[test]
fn failure_still_masks_mounted_secret_and_skips_after_turn() {
    let w = world("fail");
    let link = link();
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live, masked) = (
        Mutex::new(EndState::default()),
        LiveTurn::default(),
        Cell::new(false),
    );
    let after_ran = Cell::new(false);
    let r = run_attempt(
        setup(&w),
        input(&client, &w, &ops, 1),
        &ops,
        &live,
        outcome_with(&end, &live, &w, &masked),
        |_| {
            after_ran.set(true);
            Ok(())
        },
    );
    assert_eq!(r.unwrap_err().message, "harness 종료 1");
    assert!(masked.get());
    assert!(!after_ran.get());
    assert_eq!(
        link.activity_reports(),
        1,
        "실패한 턴도 움직인 턴이다(#176)"
    );
    assert!(
        !std::fs::read_to_string(&w.record)
            .unwrap()
            .contains(&w.secret)
    );
}

/// [중단] 뒤 시도: 띄우지 않았으니 목록은 PAT·턴 열쇠만으로 접힌다(비밀은 하네스에 간 적 없음) · 턴 뒤 IO 없음.
#[test]
#[allow(clippy::result_large_err)]
fn blocked_folds_with_pat_and_turn_keys_only() {
    let w = world("cancel");
    let link = link();
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live) = (Mutex::new(EndState::default()), LiveTurn::default());
    live.cancel("human-1");
    let key_masked = Cell::new(false);
    let r = run_attempt(
        setup(&w),
        input(&client, &w, &ops, 0),
        &ops,
        &live,
        |a, s| {
            let line = quoted_line(Some(&format!("x {}", w.key)), s.pat(), s.needles());
            key_masked.set(!line.contains(&w.key));
            outcome_with(&end, &live, &w, &Cell::new(false))(a, s)
        },
        |_| panic!("돌면 안 된다"),
    );
    assert!(r.unwrap_err().message.contains("human-1"));
    assert!(
        ops.all().is_empty(),
        "열쇠·비밀도 안 받았다: {:?}",
        ops.all()
    );
    assert!(key_masked.get(), "턴 열쇠는 그래도 가린다");
    assert!(!Path::new(&w.turn_cfg).exists());
    assert_eq!(
        link.activity_reports(),
        0,
        "하네스가 돌지 않았으면 활동이 아니다"
    );
}

/// 턴 뒤 IO 실패는 턴을 실패로 만들지 않는다(best-effort).
#[test]
fn after_turn_failure_keeps_ok() {
    let w = world("after");
    let link = link();
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let (end, live, masked) = (
        Mutex::new(EndState::default()),
        LiveTurn::default(),
        Cell::new(false),
    );
    let r = run_attempt(
        setup(&w),
        input(&client, &w, &ops, 0),
        &ops,
        &live,
        outcome_with(&end, &live, &w, &masked),
        |_| Err("mcp down".into()),
    );
    assert!(r.is_ok());
}

#[test]
fn turn_end_line_matches_ts_shape() {
    use crate::pty_turn::TurnResult;
    let ok: PtyOut = Ok(TurnResult {
        exit_code: 0,
        timed_out: false,
        tail: String::new(),
        injected: true,
    });
    assert_eq!(
        super::turn_end_line("c/a", 28_000, &ok, false).as_deref(),
        Some("[mentionTurn] c/a: 턴 종료 (경과=28000ms, exitCode=0)")
    );
    let slow: PtyOut = Ok(TurnResult {
        exit_code: 143,
        timed_out: true,
        tail: "x".into(),
        injected: true,
    });
    assert_eq!(
        super::turn_end_line("c/a", 5, &slow, false).as_deref(),
        Some("[mentionTurn] c/a: 턴 종료 (경과=5ms, exitCode=timeout (143))")
    );
    // 시간 초과는 러너가 거뒀어도 정상 회수가 아니다.
    assert_eq!(
        super::turn_end_line("c/a", 5, &slow, true).as_deref(),
        Some("[mentionTurn] c/a: 턴 종료 (경과=5ms, exitCode=timeout (143))")
    );
    let term = |code: i32| -> PtyOut {
        Ok(TurnResult {
            exit_code: code,
            timed_out: false,
            tail: String::new(),
            injected: true,
        })
    };
    // 끝난 차례를 러너가 거둔 143 만 정상 회수다.
    assert_eq!(
        super::turn_end_line("c/a", 7, &term(143), true).as_deref(),
        Some("[mentionTurn] c/a: 턴 종료 (경과=7ms, exitCode=143 — 정상 회수(SIGTERM))")
    );
    // 러너가 거두지 않았는데 143 이면(밖에서 죽였다·스스로 죽었다) 그대로 남는다.
    assert_eq!(
        super::turn_end_line("c/a", 7, &term(143), false).as_deref(),
        Some("[mentionTurn] c/a: 턴 종료 (경과=7ms, exitCode=143)")
    );
    // 거둔 턴이어도 다른 종료 코드는 그대로 남는다.
    assert_eq!(
        super::turn_end_line("c/a", 7, &term(1), true).as_deref(),
        Some("[mentionTurn] c/a: 턴 종료 (경과=7ms, exitCode=1)")
    );
    let failed: PtyOut = Err(crate::pty_turn::PtyTurnError::Spawn(std::io::Error::other(
        "no",
    )));
    assert_eq!(super::turn_end_line("c/a", 1, &failed, true), None);
}

#[test]
fn live_turn_reaped_excludes_cancel_and_fence_loss() {
    use crate::turn_attempt_live::LiveTurn;
    use crate::turn_life::TurnLife;
    let l = LiveTurn::new(TurnLife::default());
    assert!(!l.reaped());
    l.note_reaped();
    assert!(l.reaped());
    let c = LiveTurn::new(TurnLife::default());
    c.note_reaped();
    c.cancel("someone");
    assert!(!c.reaped());
    let f = LiveTurn::new(TurnLife::default());
    f.note_reaped();
    f.fence_lost();
    assert!(!f.reaped());
}

/// 세션 id 를 모르는 codex 첫 턴·opencode 턴 — 하네스가 도는 동안 생긴 기록도 임대가 끝나기 전에 가려진다.
/// 그 기록에서 읽은 토큰은 활동 보고에 실린다.
#[test]
#[allow(clippy::result_large_err)]
fn records_of_a_session_known_only_after_the_turn_are_masked() {
    for harness in [AgentHarness::Codex, AgentHarness::Opencode] {
        let w = world(harness.as_str());
        let link = link();
        let client = HarkroomRestClient::new(&link);
        let ops = Ops {
            log: RefCell::default(),
            lease: w.lease.clone(),
        };
        let work = w.root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let home = w.root.join("home");
        let rollout = crate::codex_home::codex_sessions_dir(&home)
            .join(format!("rollout-2026-01-02T00-00-00-{SID}.jsonl"));
        let db = home.join("data").join("opencode").join("opencode.db");
        let label = format!("\"linkSecret\":\"{}\"", "L".repeat(32));
        let mut s = setup(&w);
        s.scrub.session_id = None;
        s.scrub.cwd = Some(&work);
        s.scrub.homes = TranscriptHomes {
            codex_home: Some(&home),
            opencode_home: Some(&home),
            ..TranscriptHomes::default()
        };
        let mut i = input(&client, &w, &ops, 0);
        i.harness = harness;
        i.spawn = Box::new(|_| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            let said = format!("{} {} {label}", w.key, w.secret);
            if harness == AgentHarness::Codex {
                std::fs::create_dir_all(rollout.parent().unwrap()).unwrap();
                let at = crate::pty_record::iso_utc(now.as_millis() + 1);
                let meta = serde_json::json!({"type": "session_meta", "payload": {"id": SID, "timestamp": at, "cwd": work}});
                std::fs::write(
                    &rollout,
                    format!(
                        "{meta}\n{}\n{}\n",
                        serde_json::json!({"o": said}),
                        serde_json::json!({"type": "token_usage_record", "timestamp": at, "payload": {
                            "thread_id": SID, "usage": {"input_tokens": 9, "cached_input_tokens": 4, "output_tokens": 2}}})
                    ),
                )
                .unwrap();
            } else {
                std::fs::create_dir_all(db.parent().unwrap()).unwrap();
                let c = rusqlite::Connection::open(&db).unwrap();
                c.execute_batch("CREATE TABLE session (id text PRIMARY KEY, parent_id text, directory text, time_created integer); CREATE TABLE message (id text PRIMARY KEY, session_id text, data text); CREATE TABLE part (id text PRIMARY KEY, message_id text, session_id text, time_created integer, data text); INSERT INTO message VALUES ('m', 'ses_1', '{}');").unwrap();
                let at = i64::try_from(now.as_millis()).unwrap();
                c.execute(
                    "INSERT INTO session VALUES ('ses_1', NULL, ?1, ?2)",
                    rusqlite::params![work.to_str().unwrap(), at],
                )
                .unwrap();
                let step = r#"{"type":"step-finish","tokens":{"input":5,"output":2,"reasoning":0,"cache":{"read":4,"write":0}}}"#;
                for (id, data) in [("p1", said.as_str()), ("p2", step)] {
                    c.execute(
                        "INSERT INTO part VALUES (?1, 'm', 'ses_1', ?2, ?3)",
                        rusqlite::params![id, at, data],
                    )
                    .unwrap();
                }
            }
            Ok(TurnResult {
                exit_code: 0,
                timed_out: false,
                tail: String::new(),
                injected: true,
            })
        });
        let live = LiveTurn::default();
        let r = run_attempt(s, i, &ops, &live, |_, _| Ok(TurnOk::default()), |_| Ok(()));
        assert!(r.is_ok());
        assert!(!w.lease.exists());
        let body = link.activity_bodies.lock().unwrap()[0].clone();
        let body: serde_json::Value = serde_json::from_str(&body.unwrap()).unwrap();
        assert_eq!(body["tokens"]["harness"], harness.as_str());
        assert_eq!(
            body["tokens"]["models"],
            serde_json::json!([{ "input": 5, "output": 2, "cacheRead": 4, "cacheWrite": 0, "messages": 1 }])
        );
        let file = if harness == AgentHarness::Codex {
            &rollout
        } else {
            &db
        };
        let bytes = std::fs::read(file).unwrap();
        for v in [w.key.as_str(), w.secret.as_str(), &"L".repeat(32)] {
            assert!(
                memchr::memmem::find(&bytes, v.as_bytes()).is_none(),
                "{} 기록에 값이 남았다",
                harness.as_str()
            );
        }
    }
}

/// omp 하위 기록도 본 기록처럼 가린 뒤에 읽는다 — 파일에도 보고 본문에도 턴의 값이 없다.
#[test]
#[allow(clippy::result_large_err)]
fn omp_side_records_are_masked_before_the_report() {
    let w = world("omp-side");
    let link = link();
    let client = HarkroomRestClient::new(&link);
    let ops = Ops {
        log: RefCell::default(),
        lease: w.lease.clone(),
    };
    let omp = w.root.join("omp");
    let sessions = crate::omp_home::omp_dirs(&omp).sessions_dir;
    let main = sessions.join(format!("2026-11-15T00-00-00-000Z_{SID}.jsonl"));
    let side = main.with_extension("").join("in").join("A1.jsonl");
    let mut s = setup(&w);
    s.scrub.homes = TranscriptHomes {
        omp_home: Some(&omp),
        ..TranscriptHomes::default()
    };
    let mut i = input(&client, &w, &ops, 0);
    i.harness = AgentHarness::Omp;
    i.spawn = Box::new(|_| {
        // 리눅스는 파일 시각을 몇 ms 이르게 찍기도 한다 — 턴 시작보다 앞서면 하위 기록을 세지 않으니 띄워 둔다.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let at = crate::pty_record::iso_utc(now.as_millis() + 1);
        let reply = |model: &str, id: &str| {
            serde_json::json!({"type": "message", "timestamp": at, "message": {
                "role": "assistant", "model": model, "responseId": id, "timestamp": 1,
                "usage": {"input": 5, "output": 2, "cacheRead": 0, "cacheWrite": 0}}})
        };
        std::fs::create_dir_all(side.parent().unwrap()).unwrap();
        std::fs::write(&main, format!("{}\n", reply("model-a", "r1"))).unwrap();
        std::fs::write(
            &side,
            format!(
                "{}\n{}\n",
                reply(&format!("m-{}", w.key), "r2"),
                reply(&format!("m-{}", w.secret), "r3")
            ),
        )
        .unwrap();
        Ok(TurnResult {
            exit_code: 0,
            timed_out: false,
            tail: String::new(),
            injected: true,
        })
    });
    let live = LiveTurn::default();
    let r = run_attempt(s, i, &ops, &live, |_, _| Ok(TurnOk::default()), |_| Ok(()));
    assert!(r.is_ok());
    let body = link.activity_bodies.lock().unwrap()[0].clone().unwrap();
    let kept = std::fs::read_to_string(&side).unwrap();
    for v in [&w.key, &w.secret] {
        assert!(!kept.contains(v.as_str()), "기록에 값이 남았다");
        assert!(!body.contains(v.as_str()), "보고에 값이 실렸다");
    }
    // 가린 하위 기록도 토큰은 센다.
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["tokens"]["messages"], 3);
    assert_eq!(body["tokens"]["input"], 15);
}

/// 기록 정리가 모두 끝난 턴만 토큰을 싣는다 — 아니면 보고는 본문 없이 한 번 나가고 턴은 성공으로 끝난다(세션 기록 파일).
#[cfg(unix)]
#[test]
#[allow(clippy::result_large_err)]
fn tokens_need_a_complete_record_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    // root 는 권한 검사를 건너뛰어 실패를 만들 수 없다.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    for complete in [true, false] {
        let w = world(&format!("cleanup-{complete}"));
        let link = link();
        let client = HarkroomRestClient::new(&link);
        let ops = Ops {
            log: RefCell::default(),
            lease: w.lease.clone(),
        };
        let side = w.record.with_extension("").join("subagents");
        let mode = |m| std::fs::set_permissions(&side, std::fs::Permissions::from_mode(m)).unwrap();
        let mut i = input(&client, &w, &ops, 0);
        i.spawn = Box::new(|_| {
            // 리눅스는 파일 시각을 몇 ms 이르게 찍기도 한다 — 턴 시작보다 앞서면 하위 기록을 세지 않으니 띄워 둔다.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let reply = |id: &str| {
                serde_json::json!({"type": "assistant", "timestamp": "2999-01-01T00:00:00.000Z", "message": {
                    "id": id, "model": "model-a", "content": w.key,
                    "usage": {"input_tokens": 3, "output_tokens": 4}}})
            };
            std::fs::create_dir_all(&side).unwrap();
            std::fs::write(&w.record, format!("{}\n", reply("m1"))).unwrap();
            std::fs::write(side.join("agent-1.jsonl"), format!("{}\n", reply("m2"))).unwrap();
            if !complete {
                mode(0o555);
            }
            Ok(TurnResult {
                exit_code: 0,
                timed_out: false,
                tail: String::new(),
                injected: true,
            })
        });
        let live = LiveTurn::default();
        let r = run_attempt(
            setup(&w),
            i,
            &ops,
            &live,
            |_, _| Ok(TurnOk::default()),
            |_| Ok(()),
        );
        mode(0o755);
        assert!(r.is_ok());
        let bodies = link.activity_bodies.lock().unwrap().clone();
        assert_eq!(bodies.len(), 1, "보고는 한 번 나간다");
        if complete {
            let body: serde_json::Value =
                serde_json::from_str(bodies[0].as_deref().unwrap()).unwrap();
            assert_eq!(body["tokens"]["messages"], 2);
        } else {
            assert_eq!(bodies[0], None);
        }
    }
}

/// 같은 규칙 — 세션 id 를 턴 뒤에 아는 하네스(파일과 DB 를 함께 본다).
#[test]
#[allow(clippy::result_large_err)]
fn tokens_need_a_complete_record_cleanup_for_late_records() {
    for complete in [true, false] {
        let w = world(&format!("cleanup-late-{complete}"));
        let link = link();
        let client = HarkroomRestClient::new(&link);
        let ops = Ops {
            log: RefCell::default(),
            lease: w.lease.clone(),
        };
        let work = w.root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let home = w.root.join("home");
        let rollout = crate::codex_home::codex_sessions_dir(&home)
            .join(format!("rollout-2026-01-02T00-00-00-{SID}.jsonl"));
        let mut s = setup(&w);
        s.scrub.session_id = None;
        s.scrub.cwd = Some(&work);
        s.scrub.homes = TranscriptHomes {
            codex_home: Some(&home),
            ..TranscriptHomes::default()
        };
        let mut i = input(&client, &w, &ops, 0);
        i.harness = AgentHarness::Codex;
        i.spawn = Box::new(|_| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            let at = crate::pty_record::iso_utc(now.as_millis() + 1);
            let meta = serde_json::json!({"type": "session_meta", "payload": {"id": SID, "timestamp": at, "cwd": work}});
            let usage = serde_json::json!({"type": "token_usage_record", "timestamp": at, "payload": {
                "thread_id": SID, "usage": {"input_tokens": 9, "cached_input_tokens": 4, "output_tokens": 2}}});
            std::fs::create_dir_all(rollout.parent().unwrap()).unwrap();
            std::fs::write(&rollout, format!("{meta}\n{usage}\n")).unwrap();
            if !complete {
                std::fs::write(home.join("thread_history_1.sqlite"), "not a database").unwrap();
            }
            Ok(TurnResult {
                exit_code: 0,
                timed_out: false,
                tail: String::new(),
                injected: true,
            })
        });
        let live = LiveTurn::default();
        let r = run_attempt(s, i, &ops, &live, |_, _| Ok(TurnOk::default()), |_| Ok(()));
        assert!(r.is_ok());
        let bodies = link.activity_bodies.lock().unwrap().clone();
        assert_eq!(bodies.len(), 1, "보고는 한 번 나간다");
        if complete {
            let body: serde_json::Value =
                serde_json::from_str(bodies[0].as_deref().unwrap()).unwrap();
            assert_eq!(body["tokens"]["input"], 5);
        } else {
            assert_eq!(bodies[0], None);
        }
    }
}

/// 같은 규칙 — 임대 폴더를 다 읽은 턴만 토큰을 싣는다. 보고는 한 번 나가고 턴은 성공으로 끝난다.
#[test]
#[allow(clippy::result_large_err)]
fn tokens_need_a_readable_lease() {
    for readable in [true, false] {
        let w = world(&format!("cleanup-lease-{readable}"));
        let link = link();
        let client = HarkroomRestClient::new(&link);
        let ops = Ops {
            log: RefCell::default(),
            lease: w.lease.clone(),
        };
        let mut i = input(&client, &w, &ops, 0);
        i.spawn = Box::new(|_| {
            let reply = serde_json::json!({"type": "assistant", "timestamp": "2999-01-01T00:00:00.000Z", "message": {
                "id": "m1", "model": "model-a", "usage": {"input_tokens": 3, "output_tokens": 4}}});
            std::fs::write(&w.record, format!("{reply}\n")).unwrap();
            if !readable {
                std::fs::create_dir_all(w.lease.join("sub")).unwrap();
            }
            Ok(TurnResult {
                exit_code: 0,
                timed_out: false,
                tail: String::new(),
                injected: true,
            })
        });
        let live = LiveTurn::default();
        let unreadable = Cell::new(false);
        let r = run_attempt(
            setup(&w),
            i,
            &ops,
            &live,
            |_, s| {
                unreadable.set(s.lease_unreadable());
                Ok(TurnOk::default())
            },
            |_| Ok(()),
        );
        assert!(r.is_ok());
        assert_eq!(unreadable.get(), !readable);
        let bodies = link.activity_bodies.lock().unwrap().clone();
        assert_eq!(bodies.len(), 1, "보고는 한 번 나간다");
        if readable {
            let body: serde_json::Value =
                serde_json::from_str(bodies[0].as_deref().unwrap()).unwrap();
            assert_eq!(body["tokens"]["messages"], 1);
        } else {
            assert_eq!(bodies[0], None);
        }
    }
}
