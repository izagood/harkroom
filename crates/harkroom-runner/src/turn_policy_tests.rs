use super::*;
use crate::mention_turn_parts::StallScreen;
use crate::thread_model::{AxisSource, TurnModel, TurnModelSource};

fn marks(api: Option<&str>) -> FailureMarks {
    FailureMarks {
        harness_api_error: api.map(str::to_string),
        ..FailureMarks::default()
    }
}

fn err(api: Option<&str>) -> AttemptError {
    AttemptError {
        message: "턴이 실패했다".into(),
        marks: marks(api),
        ..AttemptError::default()
    }
}

#[test]
fn quota_text_with_reset_stops_at_line_end_or_esc() {
    assert_eq!(
        quota_from_text("You've hit your session limit · resets 4:10pm (Asia/Seoul)\x1b[0m"),
        Some(Some("4:10pm (Asia/Seoul)".to_string()))
    );
    assert_eq!(quota_from_text("You’ve hit your usage limit"), Some(None));
    assert_eq!(quota_from_text("hit a wall"), None);
}

/// 시각 뒤에 덧붙은 말(`· out of usage credits`)은 시각이 아니다 — 잘라야 풀림 시각을 읽는다(2026-12-09 실측 문구).
#[test]
fn quota_text_drops_the_tail_after_the_reset_time() {
    let text = "You've hit your limit · resets 3pm (Asia/Seoul) · out of usage credits";
    assert_eq!(
        quota_from_text(text),
        Some(Some("3pm (Asia/Seoul)".to_string()))
    );
    assert_eq!(
        quota_from_text("You've hit your limit · resets 3pm (Asia/Seoul) • out of usage credits"),
        Some(Some("3pm (Asia/Seoul)".to_string()))
    );
    let at = quota_from_text(text).flatten().unwrap();
    // IANA 시간대(Asia/Seoul)는 OS zoneinfo 로 읽는다 — Windows 에는 그 파일이 없어 아직 못 읽는다(후속, UTC 만 읽힘).
    #[cfg(unix)]
    assert!(
        harkroom_accounts::reset_time::parse_reset(&at, 0.0).is_some(),
        "잘린 시각은 파서가 읽는다"
    );
}

/// 모델별 한도 문구도 한도 소진이다(2026-11-30 실측: Fable 을 다 쓴 계정에서 「그 밖의 실패」로 6번 되풀이).
#[test]
fn quota_text_names_a_model_limit() {
    assert_eq!(
        quota_from_text("You've hit your Fable limit · resets Dec 3 at 3pm (Asia/Seoul)"),
        Some(Some("Dec 3 at 3pm (Asia/Seoul)".to_string()))
    );
    assert_eq!(
        quota_from_text("You’ve hit your Opus 4.5 limit"),
        Some(None)
    );
    assert_eq!(quota_from_text("You've hit your weekly limit"), Some(None));
    assert_eq!(quota_from_text("You've hit your limit"), Some(None));
    // 사이에 문장이 끼면 한도 문구가 아니다.
    assert_eq!(
        quota_from_text("you hit your head on the door and there is no speed limit"),
        None
    );
    assert_eq!(quota_from_text("hit your stride"), None);
}

/// 소문자로 바꾸면 바이트 길이가 달라지는 글자(`İ` 2→3, `K` 켈빈 3→1, `ẞ` 3→2)가 앞에 있어도 시각을 제자리에서 뗀다.
#[test]
fn 소문자_길이가_다른_글자가_앞에_있어도_시각을_제자리에서_뗀다() {
    for lead in ["\u{130}", "\u{130}\u{130}", "\u{212a}", "\u{1e9e}"] {
        for at in ["3pm (Asia/Seoul)", "오후 3시"] {
            assert_eq!(
                quota_from_text(&format!("{lead} You've hit your limit · resets {at}")),
                Some(Some(at.into())),
                "{lead:?} {at}"
            );
        }
    }
}

#[test]
fn 소문자_길이가_다른_글자_뒤에서_글이_resets_로_끝나도_죽지_않는다() {
    assert_eq!(
        quota_from_text("\u{130} You've hit your limit · resets"),
        Some(None)
    );
}

#[test]
fn 소문자_길이가_다른_글자_뒤의_한글_시각에서_죽지_않는다() {
    assert_eq!(
        quota_from_text("\u{130}\u{130} You've hit your limit · resets 오후 3시"),
        Some(Some("오후 3시".into()))
    );
}

/// `resets` 의 대소문자는 가리지 않는다.
#[test]
fn 대문자_resets_도_시각을_뗀다() {
    assert_eq!(
        quota_from_text("YOU'VE HIT YOUR LIMIT · RESETS 3PM (Asia/Seoul)"),
        Some(Some("3PM (Asia/Seoul)".into()))
    );
}

/// 정본 2026-09-16: 한도·자격증명은 하네스 기록의 API 오류 줄만 본다 — 화면 꼬리(사람 글이 에코됨)는 보지 않는다.
#[test]
fn quota_and_credential_ignore_tail() {
    let mut e = err(None);
    e.tail = "You've hit your session limit · authentication_error · Not logged in".into();
    assert!(e.account_failure().is_none());
    assert_eq!(e.attempt_end(), AttemptEnd::OtherErr);
    assert!(matches!(e.into_turn_end(), TurnEnd::Other { .. }));
}

#[test]
fn credential_patterns_match_without_whitespace() {
    for s in [
        "Could not resolve authentication method",
        "invalid x-api-\nkey",
        "authentication_error",
        "Failed to authenticate: token",
        "OAuth session expired and could not be refreshed",
        "Not logged in · Please run /login",
    ] {
        assert!(harness_credential(&marks(Some(s))), "{s}");
    }
    assert!(!harness_credential(&marks(Some("overloaded_error"))));
    let e = err(Some("Not logged in"));
    assert_eq!(e.attempt_end(), AttemptEnd::Credential);
    assert_eq!(
        e.account_failure().unwrap().kind,
        AccountFailureKind::Credential
    );
}

#[test]
fn quota_folds_with_reset_and_api_line() {
    let e = err(Some("You've hit your session limit · resets 10:50pm"));
    assert_eq!(e.account_failure().unwrap().kind, AccountFailureKind::Quota);
    match e.into_turn_end() {
        TurnEnd::Quota {
            resets_at,
            api_line,
            marked,
        } => {
            assert!(!marked, "표지 답은 축 소진 뒤 run 이 싣는다");
            assert_eq!(resets_at.as_deref(), Some("10:50pm"));
            assert!(api_line.is_some());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn not_delivered_maps_to_gate_or_timeout() {
    let mut e = err(None);
    e.not_delivered = Some(NotDelivered::Waiting);
    assert_eq!(e.account_failure().unwrap().kind, AccountFailureKind::Gate);
    assert_eq!(e.attempt_end(), AttemptEnd::Waiting);
    e.not_delivered = Some(NotDelivered::Timeout);
    assert_eq!(
        e.account_failure().unwrap().kind,
        AccountFailureKind::Timeout
    );
    assert_eq!(e.attempt_end(), AttemptEnd::OtherErr);
}

#[test]
fn session_conflict_from_tail_even_when_front_cut() {
    let mut e = err(None);
    e.tail = "…42d8-0000 is already\n in use.".into();
    assert!(matches!(e.into_turn_end(), TurnEnd::SessionConflict { .. }));
}

#[test]
fn lane_code_folds_to_provider_lane() {
    let mut e = err(None);
    e.lane_code = Some("operator_unreachable".into());
    match e.into_turn_end() {
        TurnEnd::ProviderLane { code, recallable } => {
            assert_eq!(code, "operator_unreachable");
            assert_eq!(recallable, provider_lane_recallable("operator_unreachable"));
        }
        other => panic!("{other:?}"),
    }
}

fn thread_model() -> TurnModel {
    TurnModel {
        model: Some("opus".into()),
        effort: Some("max".into()),
        source: TurnModelSource {
            model: AxisSource::Thread,
            effort: AxisSource::Thread,
        },
    }
}

/// 스레드 지정으로 돌았고 API 오류가 모델·effort 를 말할 때만 거절 — 일시 장애는 아니다.
#[test]
fn thread_model_rejected_needs_both_facts() {
    let mut e = err(Some("invalid model: opus"));
    e.marks.thread_model = Some(thread_model());
    e.marks.harness_api_error_shown = Some("invalid model: opus".into());
    match e.into_turn_end() {
        TurnEnd::ThreadModelRejected { model, effort, .. } => {
            assert_eq!(
                (model.as_deref(), effort.as_deref()),
                (Some("opus"), Some("max"))
            );
        }
        other => panic!("{other:?}"),
    }
    let mut e = err(Some("overloaded_error"));
    e.marks.thread_model = Some(thread_model());
    assert!(matches!(e.into_turn_end(), TurnEnd::Other { .. }));
    let e = err(Some("invalid model: opus"));
    assert!(
        matches!(e.into_turn_end(), TurnEnd::Other { .. }),
        "지정 없이 돈 턴"
    );
    // `models` 같은 다른 낱말은 `model` 이 아니다(정본 `\bmodel\b`).
    let mut e = err(Some("rate limit on models endpoint"));
    e.marks.thread_model = Some(thread_model());
    assert!(matches!(e.into_turn_end(), TurnEnd::Other { .. }));
}

/// 스레드에서 고른 모델이어도 429 글의 `model` 낱말은 모델 거절이 아니다 — 같은 모델로 기다렸다 다시 한다. 진짜 거절은 그대로다.
#[test]
fn a_429_on_a_thread_model_waits_instead_of_blaming_the_model() {
    let end = |s: &str| {
        let mut e = err(Some(s));
        e.marks.thread_model = Some(thread_model());
        e.into_turn_end()
    };
    for s in [
        "API Error: Request rejected (429) · RPM limit reached for model example-model",
        r#"API Error: 429 {"error":{"type":"rate_limit_error","message":"model example-model is busy"}}"#,
        "429 Too Many Requests: model example-model",
        "rate limit reached for model example-model with reasoning effort max",
    ] {
        assert!(
            matches!(
                end(s),
                TurnEnd::Other {
                    rate_limited: true,
                    ..
                }
            ),
            "{s}"
        );
    }
    assert!(matches!(
        end(r#"API Error: 503 {"error":{"message":"no channel for model example-model"}}"#),
        TurnEnd::Other {
            rate_limited: false,
            ..
        }
    ));
    for s in [
        r#"API Error: 404 {"error":{"type":"not_found_error","message":"model: example-model"}}"#,
        "There's an issue with the selected model (example-model). It may not exist or you may not have access to it.",
        "API Error: 400 invalid model: example-429",
        "API Error: 400 reasoning effort max is not supported",
    ] {
        assert!(matches!(end(s), TurnEnd::ThreadModelRejected { .. }), "{s}");
    }
    // 이름에 rate-limit 이 든 모델의 거절은 거절이다.
    assert!(matches!(
        end("API Error: 400 model example-rate-limit is not available"),
        TurnEnd::ThreadModelRejected { .. }
    ));
    // 결제·요금제를 고쳐야 풀리는 429 는 기다리지 않고 실패로 알린다 — 모델 탓도 아니다.
    for s in [
        r#"API Error: 429 {"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#,
        "API Error: Request rejected (429) · Extra usage is required for long context requests",
        "429 Too Many Requests: check your plan and billing details for model example-model",
    ] {
        assert!(
            matches!(
                end(s),
                TurnEnd::Other {
                    rate_limited: false,
                    ..
                }
            ),
            "{s}"
        );
    }
    // 구독 사용량 한도는 429 기다림이 아니라 한도다.
    assert!(matches!(
        end("You've hit your session limit · resets 3pm (Asia/Seoul)"),
        TurnEnd::Quota { .. }
    ));
}

#[test]
fn stall_folds_with_screen() {
    let mut e = err(None);
    e.marks.stalled_ms = Some(600_000);
    e.marks.stalled_screen = Some(StallScreen::Gate);
    e.marks.stalled_screen_line = Some("> Allow?".into());
    match e.into_turn_end() {
        TurnEnd::Stall {
            stall_ms,
            screen,
            screen_line,
        } => {
            assert_eq!(stall_ms, 600_000);
            assert_eq!(screen.as_deref(), Some("gate"));
            assert_eq!(screen_line.as_deref(), Some("> Allow?"));
        }
        other => panic!("{other:?}"),
    }
}

/// 순서: 한도가 세션 충돌·lane·정지보다 먼저.
#[test]
fn quota_wins_over_everything() {
    let mut e = err(Some("You've hit your session limit"));
    e.tail = "is already in use".into();
    e.lane_code = Some("lane_unset".into());
    e.marks.stalled_ms = Some(1);
    assert!(matches!(e.into_turn_end(), TurnEnd::Quota { .. }));
}

#[test]
fn debug_hides_tail_and_api_line() {
    let mut e = err(Some("401 key sk-secret-1"));
    e.tail = "human wrote secret-tail-2".into();
    let d = format!("{e:?}");
    assert!(
        !d.contains("sk-secret-1") && !d.contains("secret-tail-2"),
        "{d}"
    );
}

/// #2028 security 낮음: API 오류에 PAT·토큰 꼴이 있으면 모델 거절 실패 글에 안 실린다.
#[test]
fn thread_model_rejection_notice_carries_masked_api_error_only() {
    use crate::turn_end::EndState;
    use crate::turn_failure::{ExitFacts, FailFacts, StallInputs, failure_marks};
    let pat = "hk_pat_secret_value_42";
    let token = format!("ghp_{}", "b".repeat(36));
    let raw = format!("400 invalid model opus (key {pat} {token})");
    let end = EndState {
        api_error: Some(raw.clone()),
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
    let stall = StallInputs {
        watch_now: None,
        screen_tail: "",
        harness: crate::adapter::AgentHarness::ClaudeCode,
        signal: None,
    };
    let tm = thread_model();
    let mut e = err(None);
    e.marks = failure_marks(&f, &stall, None, Some(&tm), pat, &[]);
    let TurnEnd::ThreadModelRejected {
        model,
        effort,
        api_error,
    } = e.into_turn_end()
    else {
        panic!("모델 거절이어야 한다");
    };
    let notice = crate::fail_text::thread_model_rejected_notice(
        model.as_deref(),
        effort.as_deref(),
        &api_error,
    );
    assert!(notice.contains("invalid model"), "{notice}");
    assert!(
        !notice.contains(pat) && !notice.contains(&token),
        "{notice}"
    );
}

fn turn_err(harness: crate::adapter::AgentHarness, kind: HarnessErrorKind) -> AttemptError {
    AttemptError {
        message: "턴이 실패했다".into(),
        marks: FailureMarks {
            harness_turn_error: Some(crate::harness_records::HarnessTurnError {
                harness,
                kind,
                info: "x".into(),
                // 문장이 claude 한도 문구처럼 보여도 판정은 이름으로만 한다(D2).
                message: "You've hit your usage limit. try again at Aug 5th".into(),
            }),
            ..FailureMarks::default()
        },
        ..AttemptError::default()
    }
}

/// C1a — codex 한도는 「한도」로 닫히고 풀리는 때는 rate_limits 의 epoch 를 RFC 3339 로 옮긴 것이다(D3).
#[test]
fn codex_quota_folds_to_quota_with_rfc3339_reset() {
    use crate::adapter::AgentHarness;
    let e = turn_err(
        AgentHarness::Codex,
        HarnessErrorKind::Quota {
            resets_at_ms: Some(1_785_910_168_000),
        },
    );
    assert_eq!(
        quota_exhausted(&e.marks),
        Some(Some("2026-08-05T06:09:28Z".to_string()))
    );
    assert!(e.harness_api_error(), "턴 결과는 하네스 오류로 셈한다");
    match e.into_turn_end() {
        TurnEnd::Quota { resets_at, .. } => {
            assert_eq!(resets_at.as_deref(), Some("2026-08-05T06:09:28Z"));
            // 서버 waitUntil 로 그대로 읽힌다.
            assert_eq!(
                harkroom_accounts::reset_time::reset_wait_until(resets_at.as_deref().unwrap(), 0.0)
                    .as_deref(),
                Some("2026-08-05T06:09:28Z")
            );
        }
        other => panic!("{other:?}"),
    }
    // 풀리는 때를 못 읽은 한도도 한도다.
    let e = turn_err(
        AgentHarness::Codex,
        HarnessErrorKind::Quota { resets_at_ms: None },
    );
    assert!(matches!(
        e.into_turn_end(),
        TurnEnd::Quota {
            resets_at: None,
            ..
        }
    ));
}

/// codex 의 「그 밖」·로그인 풀림은 한도가 아니다. 문장이 한도 문구를 닮아도 이름이 정한다.
#[test]
fn codex_other_and_credential_are_not_quota() {
    use crate::adapter::AgentHarness;
    for kind in [HarnessErrorKind::Other, HarnessErrorKind::Credential] {
        let e = turn_err(AgentHarness::Codex, kind);
        assert_eq!(quota_exhausted(&e.marks), None, "{kind:?}");
        assert!(
            matches!(e.into_turn_end(), TurnEnd::Other { .. }),
            "{kind:?}"
        );
    }
    assert!(harness_credential(
        &turn_err(AgentHarness::Codex, HarnessErrorKind::Credential).marks
    ));
}

/// codex 는 아직 계정 축이 없다(C1b 전) — 지금 축은 claude 계정이라, codex 오류로 축을 넘기거나 claude 계정에 로그인 풀림
/// 표식을 세우면 안 된다.
#[test]
fn codex_errors_drive_the_codex_axis_after_c1b() {
    // C1b — codex 가 제 계정 축(codex 풀 계정)을 가진다. 축은 하네스별 허브라 이 표식은 codex 계정 폴더에 선다.
    use crate::adapter::AgentHarness;
    assert!(crate::adapter::has_account_pool(AgentHarness::Codex).unwrap());
    let q = turn_err(
        AgentHarness::Codex,
        HarnessErrorKind::Quota {
            resets_at_ms: Some(1_785_910_168_000),
        },
    );
    let f = q.account_failure().unwrap();
    assert_eq!(f.kind, AccountFailureKind::Quota);
    assert_eq!(f.resets_at.as_deref(), Some("2026-08-05T06:09:28Z"));
    let c = turn_err(AgentHarness::Codex, HarnessErrorKind::Credential);
    assert_eq!(
        c.account_failure().unwrap().kind,
        AccountFailureKind::Credential
    );
}

/// 계정 축을 가진 하네스(claude)의 구조값 오류면 축이 쓴다 — C1b 에서 codex 가 풀을 가지면 같은 길을 탄다.
#[test]
fn structured_errors_drive_the_axis_for_a_pooled_harness() {
    use crate::adapter::AgentHarness;
    let q = turn_err(
        AgentHarness::ClaudeCode,
        HarnessErrorKind::Quota {
            resets_at_ms: Some(1_785_910_168_000),
        },
    );
    let f = q.account_failure().unwrap();
    assert_eq!(f.kind, AccountFailureKind::Quota);
    assert_eq!(f.resets_at.as_deref(), Some("2026-08-05T06:09:28Z"));
    let c = turn_err(AgentHarness::ClaudeCode, HarnessErrorKind::Credential);
    assert_eq!(
        c.account_failure().unwrap().kind,
        AccountFailureKind::Credential
    );
    assert_eq!(c.attempt_end(), AttemptEnd::Credential);
}

/// H11c-2 B2 — opencode·kilo 의 로그인 죽음(export `APIError` 401)은 그 시도 계정의 「로그인 풀림」이다: 시도가 `Credential` 로
/// 끝나 `mention_run` 이 그 계정 폴더에 표식을 세우고 다음 계정으로 넘어간다(`failover_moves_to_next_account_and_logs_kind_only`).
/// 계정 축이 없는 하네스(omp, D 전)의 구조값 오류는 축을 넘기지도 표식을 세우지도 않는다.
/// B3 — pi 도 같다(세션 기록 `stopReason: error` + 401·OAuth 갱신 실패 → `Credential`).
#[test]
fn opencode_and_kilo_credential_errors_drive_their_own_axis() {
    use crate::adapter::AgentHarness;
    for h in [AgentHarness::Opencode, AgentHarness::Kilo, AgentHarness::Pi] {
        assert!(crate::adapter::has_account_pool(h).unwrap(), "{h:?}");
        let c = turn_err(h, HarnessErrorKind::Credential);
        assert_eq!(c.attempt_end(), AttemptEnd::Credential, "{h:?}");
        assert_eq!(
            c.account_failure().unwrap().kind,
            AccountFailureKind::Credential,
            "{h:?}"
        );
        let o = turn_err(h, HarnessErrorKind::Other);
        assert_eq!(o.attempt_end(), AttemptEnd::OtherErr, "{h:?}");
    }
    let c = turn_err(AgentHarness::Omp, HarnessErrorKind::Credential);
    assert_eq!(c.attempt_end(), AttemptEnd::OtherErr);
    assert!(c.account_failure().is_none());
}

/// 중계가 도는 중에 하루 상한으로 거절한 턴 — 하네스가 로그인 실패처럼 적어도 계정을 넘기지 않고 `key_cap` 으로 닫는다.
#[test]
fn a_relay_cap_ends_the_turn_as_key_cap_and_not_as_a_login_failure() {
    let claude = err(Some(
        r#"Failed to authenticate. API Error: 403 {"type":"error","error":{"type":"relay_key_cap","code":"relay_key_cap","message":"relay_key_cap"}}"#,
    ));
    let mut codex = err(None);
    codex.marks.harness_turn_error = Some(crate::harness_records::HarnessTurnError {
        harness: crate::adapter::AgentHarness::Codex,
        kind: HarnessErrorKind::Other,
        info: "other".into(),
        message: "unexpected status 403 Forbidden: relay_key_cap".into(),
    });
    for e in [claude, codex] {
        assert!(e.account_failure().is_none());
        assert_eq!(e.attempt_end(), AttemptEnd::OtherErr);
        match e.into_turn_end() {
            TurnEnd::ProviderLane { code, recallable } => {
                assert_eq!((code.as_str(), recallable), ("key_cap", false));
            }
            other => panic!("{other:?}"),
        }
    }
    // 코드가 없는 403 은 전과 같다.
    let e = err(Some("Failed to authenticate. API Error: 403 forbidden"));
    assert!(e.account_failure().is_some());
}

/// 모델 거절은 하네스가 「없거나 쓸 수 없다」고 말한 꼴만이다. 기다리면 풀리는 답은 모델 이름이 섞여도 지금처럼 다시 시도한다.
#[test]
fn model_rejection_is_narrow_and_transient_errors_stay_retryable() {
    use crate::adapter::AgentHarness::Codex;
    for s in [
        "There's an issue with the selected model (example-model). It may not exist or you may not have access to it.",
        r#"API Error: 404 {"error":{"code":"model_not_found"}}"#,
        "The model `example-model` does not exist or you do not have access to it.",
    ] {
        assert!(
            matches!(err(Some(s)).into_turn_end(), TurnEnd::ModelRejected { .. }),
            "{s}"
        );
    }
    let mut e = turn_err(Codex, HarnessErrorKind::Other);
    e.marks.harness_turn_error.as_mut().unwrap().message =
        "The 'example-model' model is not supported when using Codex with a ChatGPT account."
            .into();
    assert!(matches!(e.into_turn_end(), TurnEnd::ModelRejected { .. }));
    for s in [
        "overloaded_error",
        "API Error: 500 internal error while loading model",
        r#"API Error: 503 {"error":{"code":"model_not_found","message":"no available channel"}}"#,
        "API Error: 429 model_not_found",
        "Connection error.",
        "rate limit reached for model example-model",
    ] {
        assert!(
            matches!(err(Some(s)).into_turn_end(), TurnEnd::Other { .. }),
            "{s}"
        );
    }
    // 화면 꼬리의 글(사람이 쓴 글이 섞인다)로는 판정하지 않는다.
    let mut e = err(None);
    e.tail = "There's an issue with the selected model (x)".into();
    assert!(matches!(e.into_turn_end(), TurnEnd::Other { .. }));
}

/// 보이는 줄은 가린 것뿐이다 — 가린 줄이 없으면 고정 문장.
#[test]
fn model_rejection_shows_only_the_masked_line() {
    let raw = "There's an issue with the selected model (x). key sk-secret-1";
    let mut e = err(Some(raw));
    e.marks.harness_api_error_shown = Some("masked line".into());
    let TurnEnd::ModelRejected { api_error } = e.into_turn_end() else {
        panic!("모델 거절이어야 한다");
    };
    assert_eq!(api_error, "masked line");
    let TurnEnd::ModelRejected { api_error } = err(Some(raw)).into_turn_end() else {
        panic!("모델 거절이어야 한다");
    };
    assert_eq!(api_error, crate::turn_end::MASKED_API_ERROR);
}

/// 조직이 구독을 막은 계정·로그인 시한이 끝난 계정은 다음 계정으로 넘기고 표식을 세운다. 글에는 로그인 실패 문구가 없어도 된다.
#[test]
fn an_account_refusal_code_switches_the_account_whatever_the_text_says() {
    for code in crate::harness_errors::CREDENTIAL_CODES {
        let mut e = err(Some("some wording that may change"));
        assert!(e.account_failure().is_none());
        e.marks.harness_credential_code = Some(code);
        assert_eq!(
            e.account_failure().map(|f| f.kind),
            Some(AccountFailureKind::Credential),
            "{code}"
        );
        assert_eq!(e.attempt_end(), AttemptEnd::Credential, "{code}");
    }
    // 코드를 적지 않는 판의 로그인 시한 문구.
    let e = err(Some("Login reached its time limit · Please run /login"));
    assert_eq!(e.attempt_end(), AttemptEnd::Credential);
}

/// 하루 상한은 하네스가 계정 거절 코드를 적어도 계정 문제가 아니다 — 넘기지도 표식을 세우지도 않는다.
#[test]
fn a_relay_cap_wins_over_the_account_refusal_code() {
    let mut e = err(Some("API Error: 403 relay_key_cap"));
    e.marks.harness_credential_code = Some("authentication_failed");
    assert!(e.account_failure().is_none());
    assert_eq!(e.attempt_end(), AttemptEnd::OtherErr);
    assert!(matches!(e.into_turn_end(), TurnEnd::ProviderLane { .. }));
    // 상태 숫자만으로는 계정 문제로 보지 않는다.
    assert!(
        err(Some("API Error: 403 forbidden"))
            .account_failure()
            .is_none()
    );
}
