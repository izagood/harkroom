use super::*;
use crate::adapter::AgentHarness;
use crate::mention_run::TurnError;
use crate::pty::PromptNotDelivered;
#[cfg(unix)]
use crate::pty_proc::ExecutableNotFound;
use crate::thread_model::{AxisSource, TurnModelSource};
use crate::turn_probe_records::SpawnBlocked;

const PAT: &str = "hk_pat_secret_value_55";

fn facts<'a>(end: &'a EndState, live: &'a LiveTurn, tm: Option<&'a TurnModel>) -> OutcomeFacts<'a> {
    OutcomeFacts {
        end,
        live,
        thread_unreadable: false,
        turn_timeout_ms: 600_000,
        harness_stall_ms: 600_000,
        stall: StallInputs {
            watch_now: None,
            screen_tail: "",
            harness: AgentHarness::ClaudeCode,
            signal: None,
        },
        recorded_after: None,
        turn_model: tm,
        pat: PAT,
        secrets: &[],
        stop_requested_at: Some("2026-11-13T06:50:00Z".into()),
    }
}

fn ran(code: i32, tail: &str) -> Attempted<Result<TurnResult, PtyTurnError>> {
    Attempted::Ran(Ok(TurnResult {
        exit_code: code,
        timed_out: false,
        tail: tail.into(),
        injected: true,
    }))
}

#[test]
fn clean_exit_is_ok_with_stop_time() {
    let (end, live) = (EndState::default(), LiveTurn::default());
    let ok = attempt_outcome(ran(0, ""), &facts(&end, &live, None)).unwrap();
    assert_eq!(
        ok.stop_requested_at.as_deref(),
        Some("2026-11-13T06:50:00Z")
    );
}

/// 실패 문장엔 꼬리가 없고, 꼬리는 판정 재료로만 남는다.
#[test]
fn nonzero_exit_fails_without_tail_in_message() {
    let (end, live) = (EndState::default(), LiveTurn::default());
    let e = attempt_outcome(
        ran(1, &format!("human typed {PAT}")),
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert_eq!(e.message, "harness 종료 1");
    assert!(e.tail.contains("human typed"));
    assert!(!format!("{e:?}").contains(PAT));
}

/// 관문이 막은 시도 — 사람의 [중단] 은 그 사람으로, `operator` 중단은 사람 중단이 아니다(종료 143).
#[test]
fn blocked_reads_live_cancel_and_drops_operator() {
    let end = EndState::default();
    let live = LiveTurn::default();
    live.cancel("human-1");
    let e = attempt_outcome(
        Attempted::Blocked(SpawnBlocked::Canceled),
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert!(
        e.message.contains("human-1") && e.message.contains("중단"),
        "{}",
        e.message
    );
    let live = LiveTurn::default();
    live.cancel("operator");
    let e = attempt_outcome(
        Attempted::Blocked(SpawnBlocked::Canceled),
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert_eq!(e.message, "harness 종료 143");
}

/// 펜스를 지금 값으로 — 임대를 잃은 뒤 막힌 시도는 FencedOut 문장과 표지.
#[test]
fn blocked_after_fence_loss_marks_fenced_out() {
    let end = EndState::default();
    let live = LiveTurn::default();
    live.fence_lost();
    let e = attempt_outcome(
        Attempted::Blocked(SpawnBlocked::FencedOut),
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert!(e.message.contains("임대"), "{}", e.message);
    assert!(e.marks.fenced_out);
}

#[test]
fn not_delivered_feeds_account_axis() {
    let (end, live) = (EndState::default(), LiveTurn::default());
    let p = PromptNotDelivered {
        waited_ms: 90_000,
        tail: "Allow?".into(),
        kind: NotDeliveredKind::Waiting,
    };
    let e = attempt_outcome(
        Attempted::Ran(Err(PtyTurnError::NotDelivered(p))),
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert_eq!(e.not_delivered, Some(NotDelivered::Waiting));
    assert_eq!(
        e.attempt_end(),
        crate::account_failover::AttemptEnd::Waiting
    );
    assert!(
        !e.message.contains("Allow?"),
        "꼬리는 문장에 없다: {}",
        e.message
    );
}

#[cfg(unix)]
#[test]
fn missing_executable_is_marked_without_path() {
    let (end, live) = (EndState::default(), LiveTurn::default());
    let nf = ExecutableNotFound {
        command: "claude".into(),
        path: Some("/home/x/bin".into()),
    };
    let e = attempt_outcome(
        Attempted::Ran(Err(PtyTurnError::NotFound(nf))),
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert!(e.executable_missing);
    assert_eq!(e.message, EXECUTABLE_MISSING);
}

#[test]
fn setup_failures_fold_by_step() {
    let (end, live) = (EndState::default(), LiveTurn::default());
    let e = attempt_outcome(
        Attempted::SetupFailed {
            step: LaunchStep::LaneKeys,
            code: "operator_unreachable".into(),
        },
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert!(matches!(e.into_turn_end(), TurnEnd::ProviderLane { .. }));
    let e = attempt_outcome(
        Attempted::SetupFailed {
            step: LaunchStep::TurnKeys,
            code: "turn_keys".into(),
        },
        &facts(&end, &live, None),
    )
    .unwrap_err();
    assert!(e.lane_code.is_none());
    assert!(e.message.contains("턴 자격"), "{}", e.message);
}

/// 끝까지: 스레드 지정 모델 + 모델을 말하는 API 오류(PAT 섞임) → 모델 거절, 실패 글엔 가린 줄만.
#[test]
fn api_error_on_thread_model_folds_to_masked_rejection() {
    let end = EndState {
        api_error: Some(format!("400 invalid model opus key {PAT}")),
        ..EndState::default()
    };
    let live = LiveTurn::default();
    let tm = TurnModel {
        model: Some("opus".into()),
        effort: None,
        source: TurnModelSource {
            model: AxisSource::Thread,
            effort: AxisSource::Agent,
        },
    };
    let e = attempt_outcome(ran(1, ""), &facts(&end, &live, Some(&tm))).unwrap_err();
    assert!(!e.message.contains(PAT), "{}", e.message);
    match e.into_turn_end() {
        TurnEnd::ThreadModelRejected { api_error, .. } => {
            assert!(!api_error.contains(PAT), "{api_error}")
        }
        other => panic!("{other:?}"),
    }
}

/// 기록에 구조값으로 남는 오류(codex · opencode · pi)를 그 하네스의 읽개로 읽어 턴 끝까지 접는다. `line` 은 하네스가 적은 문장.
fn structured_error_end(harness: AgentHarness, line: &str, tm: Option<&TurnModel>) -> TurnEnd {
    use crate::harness_records as rec;
    use serde_json::json;
    const T0: i64 = 1_798_000_000_000;
    let at = harkroom_accounts::reset_time::rfc3339_utc((T0 + 1000) as f64).unwrap();
    let err = match harness {
        AgentHarness::Codex => {
            let text = json!({"timestamp": at, "type": "event_msg", "payload": {
                "type": "task_complete", "error": {"message": line, "codex_error_info": "other"}}})
            .to_string();
            rec::codex_turn_error_from_rollout(&text, T0).map(|e| e.into_harness(harness))
        }
        AgentHarness::Opencode => {
            let text = json!({"messages": [{"info": {
                "role": "assistant", "time": {"created": T0 + 1000},
                "error": {"name": "APIError", "data": {"message": line, "statusCode": 404}}}, "parts": []}]})
            .to_string();
            rec::opencode_turn_error_from_export(harness, &text, T0)
        }
        AgentHarness::Pi => {
            let text = json!({"timestamp": at, "type": "message", "message": {
                "role": "assistant", "stopReason": "error", "errorMessage": line}})
            .to_string();
            rec::pi_turn_error_from_session(harness, &text, T0)
        }
        other => panic!("{other:?}"),
    }
    .expect("기록에서 오류를 읽는다");
    let mut end = EndState::default();
    end.on_harness_turn_error(err, PAT, &[]);
    let live = LiveTurn::default();
    attempt_outcome(ran(1, ""), &facts(&end, &live, tm))
        .unwrap_err()
        .into_turn_end()
}

fn model_from(model: AxisSource, effort: AxisSource) -> TurnModel {
    TurnModel {
        model: Some("example-model".into()),
        effort: Some("high".into()),
        source: TurnModelSource { model, effort },
    }
}

/// 끝까지: 구조값 오류로 온 모델 거절도 모델을 **스레드에서** 지정했으면 스레드 모델 거절이다 — 에이전트 설정을 고치라고 하지 않는다.
#[test]
fn structured_model_rejection_on_a_thread_model_points_at_the_thread() {
    use AxisSource::{Agent, Thread};
    let missing = "The model `example-model` does not exist or you do not have access to it.";
    for (h, line) in [
        (
            AgentHarness::Codex,
            "The 'example-model' model is not supported when using Codex with a ChatGPT account.",
        ),
        (AgentHarness::Codex, missing),
        (AgentHarness::Opencode, missing),
        (AgentHarness::Pi, missing),
    ] {
        let thread = model_from(Thread, Agent);
        match structured_error_end(h, line, Some(&thread)) {
            TurnEnd::ThreadModelRejected {
                model, api_error, ..
            } => {
                assert_eq!(model.as_deref(), Some("example-model"), "{h:?}");
                assert!(!api_error.contains("example-model"), "{h:?}: {api_error}");
            }
            other => panic!("{h:?}: {other:?}"),
        }
        // 스레드가 effort 만 정했거나 아무것도 정하지 않았으면 거절된 모델은 에이전트 설정의 것이다.
        let effort_only = model_from(Agent, Thread);
        for tm in [Some(&effort_only), None] {
            assert!(
                matches!(
                    structured_error_end(h, line, tm),
                    TurnEnd::ModelRejected { .. }
                ),
                "{h:?}"
            );
        }
        // 기다리면 풀리는 답은 스레드 모델이어도 다시 시도한다.
        for wait in [
            "stream error: overloaded while loading model",
            "http 503: model_not_found",
        ] {
            assert!(
                matches!(
                    structured_error_end(h, wait, Some(&thread)),
                    TurnEnd::Other { .. }
                ),
                "{h:?}: {wait}"
            );
        }
    }
}

/// security(#2040 다음) ②: a2 가 [중단] 으로 막히면 계정 축은 a3 로 더 돌지 않는다 — 앞 시도 기록의 한도 줄이
/// `recorded_after` 로 들어와도 막힌 시도는 계정 전환 방아쇠가 아니다.
#[test]
#[allow(clippy::result_large_err)]
fn blocked_attempt_ends_account_axis() {
    use crate::account_assign::ClaudeAccount;
    use crate::account_failover::{AccountFailureClass, with_account_failover};
    let accounts: Vec<Option<ClaudeAccount>> = ["a1", "a2", "a3"]
        .iter()
        .map(|n| {
            Some(ClaudeAccount {
                name: (*n).into(),
                config_dir: std::path::PathBuf::from("/acct").join(n),
                pool: None,
            })
        })
        .collect();
    let quota = "You've hit your usage limit · resets 5pm";
    // 막힌 시도에는 글도 계정 거절 코드도 남지 않아야 한다.
    let quota_err = crate::harness_errors::HarnessApiError {
        text: quota.into(),
        credential_code: Some("authentication_failed"),
    };
    let end = EndState::default();
    let mut called = Vec::new();
    let out = with_account_failover(
        &accounts,
        |a, _last| {
            let name = a.unwrap().name.clone();
            called.push(name.clone());
            let live = LiveTurn::default();
            let mut f = facts(&end, &live, None);
            f.recorded_after = Some(&quota_err);
            if name == "a1" {
                // a1: 하네스가 돌다 한도에 걸렸다 — 계정 전환 방아쇠.
                let e = EndState {
                    api_error: Some(quota.into()),
                    ..EndState::default()
                };
                let f = OutcomeFacts { end: &e, ..f };
                let r = attempt_outcome(ran(1, ""), &f);
                assert!(r.as_ref().unwrap_err().account_failure().is_some());
                return r;
            }
            // a2: 시도 사이 [중단] — 관문이 막았다.
            live.cancel("human-1");
            let r = attempt_outcome(Attempted::Blocked(SpawnBlocked::Canceled), &f);
            assert!(r.as_ref().unwrap_err().account_failure().is_none());
            r
        },
        |_, _, _| {},
    )
    .unwrap();
    assert_eq!(called, ["a1", "a2"], "a3 는 띄우지 않는다");
    let err = out.unwrap_err();
    assert!(
        err.error.message.contains("human-1"),
        "{}",
        err.error.message
    );
    assert!(err.error.marks.harness_api_error.is_none());
    assert_eq!(err.trail.len(), 1, "a1 의 한도만 흔적에 남는다");
}
