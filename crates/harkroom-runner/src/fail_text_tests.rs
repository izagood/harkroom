use super::*;

fn fail(
    account: Option<&str>,
    kind: AccountFailureKind,
    resets_at: Option<&str>,
) -> AccountFailure {
    AccountFailure {
        account: account.map(str::to_string),
        kind,
        resets_at: resets_at.map(str::to_string),
    }
}

#[test]
fn fixed_notices_match_canon() {
    assert_eq!(fail_body_text(&FailBody::LeaseLost), LEASE_LOST_NOTICE);
    let expired = fail_body_text(&FailBody::LeaseExpired);
    assert!(expired.contains("실행 허가 만료"), "{expired}");
    assert!(!expired.contains("확인한 뒤"), "{expired}");
    // 중단 통지에는 누른 사람의 이름을 싣지 않는다(본문의 `@이름` 은 그 사람을 다시 부른다).
    let canceled = fail_body_text(&FailBody::Canceled);
    assert!(canceled.contains("중단") && canceled.contains("다시 시도하지 않습니다"));
    assert!(!canceled.contains('@'));
    assert_eq!(
        fail_body_text(&FailBody::SessionConflict),
        "(하네스 세션 상태가 어긋나 답할 수 없었습니다 — 운영자가 러너 로그를 확인해야 합니다)"
    );
}

#[test]
fn quota_with_and_without_reset() {
    assert_eq!(
        fail_body_text(&FailBody::Quota {
            subscription: None,
            resets_at: None,
            wait_until: None,
        }),
        "(사용량 한도에 걸렸습니다 — 한도가 풀린 뒤 다시 불러 주세요)"
    );
    assert_eq!(
        fail_body_text(&FailBody::Quota {
            subscription: None,
            resets_at: Some("11pm".into()),
            wait_until: None,
        }),
        "(사용량 한도에 걸렸습니다 — 11pm 에 풀립니다. 그 뒤에 다시 불러 주세요)"
    );
}

/// 구독을 알면 본문과 까닭이 그 이름을 말한다. 모르는 쪽은 `quota_with_and_without_reset` 이 전 문구 그대로인지 본다.
#[test]
fn quota_says_whose_subscription_hit_the_limit() {
    let body = |subscription, at: Option<&str>| {
        fail_body_text(&FailBody::Quota {
            subscription: Some(subscription),
            resets_at: at.map(str::to_string),
            wait_until: None,
        })
    };
    assert_eq!(
        body("GPT(Codex)", None),
        "(GPT(Codex) 구독의 사용량 한도에 걸렸습니다 — 한도가 풀린 뒤 다시 불러 주세요)"
    );
    assert_eq!(
        body("Claude", Some("11pm")),
        "(Claude 구독의 사용량 한도에 걸렸습니다 — 11pm 에 풀립니다. 그 뒤에 다시 불러 주세요)"
    );
    assert_eq!(
        quota_reason(Some("GPT(Codex)"), None),
        "GPT(Codex) 구독의 한도가 풀리는 시각을 읽지 못했다"
    );
    assert_eq!(
        quota_reason(Some("Claude"), Some("11pm")),
        "Claude 구독의 한도가 11pm 에 풀린다"
    );
    assert_eq!(quota_reason(None, None), "한도가 풀리는 시각을 읽지 못했다");
    assert_eq!(quota_reason(None, Some("11pm")), "11pm 에 풀린다");
}

#[test]
fn key_cap_notice_does_not_send_people_to_settings() {
    let n = provider_lane_notice("key_cap");
    assert!(n.contains("하루 사용 상한") && n.contains("자정"));
    assert!(!n.contains("API 주소"));
    // 풀린 뒤에는 서버의 한도 대기 줄이 이어 준다 — 사람에게 다시 부르라고 하지 않는다.
    assert!(!n.contains("다시 불러"));
    assert!(!provider_lane_recallable("key_cap"));
}

#[test]
fn provider_lane_splits_on_recallable_codes() {
    let r = provider_lane_notice("lease_invalid");
    assert!(r.starts_with("(이 멘션의 실행 허가를 쓸 수 없어"));
    assert!(r.contains("않았습니다. 설정은 고칠 것이 없습니다."));
    assert!(r.ends_with("까닭: lease_invalid)"));
    for code in ["no_lease", "lease_invalid", "call_too_old"] {
        assert!(provider_lane_recallable(code), "{code}");
    }
    let n = provider_lane_notice("secret_missing");
    assert!(n.starts_with("(API 키 연결을 준비하지 못해"));
    assert!(n.contains("않습니다. 데스크톱의"));
    assert!(n.ends_with("까닭: secret_missing)"));
    assert!(!provider_lane_recallable(""));
}

#[test]
fn thread_model_rejected_joins_value_and_folds_reason() {
    let t = thread_model_rejected_notice(Some("opus"), Some("high"), "bad\n  model\tname");
    assert!(t.contains("모델 opus · high 을"));
    assert!(t.ends_with("하네스: bad model name)"));
    let d = thread_model_rejected_notice(None, Some(""), &"x".repeat(300));
    assert!(d.contains("모델 설정 모델 을"));
    assert!(d.ends_with(&format!("하네스: {})", "x".repeat(160))));
}

/// 보여 줄 오류 줄이 없으면 「하네스: …」를 붙이지 않는다. 가린 줄이 있으면 붙인다.
#[test]
fn model_notices_drop_the_harness_tail_without_a_line_to_show() {
    for none in ["", " \n", crate::turn_end::MASKED_API_ERROR] {
        assert_eq!(
            model_rejected_notice(none),
            "(설정된 모델을 찾을 수 없거나 쓸 권한이 없어 답하지 못했습니다 — 같은 오류가 3번 이어져 다시 시도를 멈췄습니다. \
             에이전트 설정에서 모델과 연결(로그인·API 키)을 확인한 뒤 새로 불러 주세요.)"
        );
        assert!(
            thread_model_rejected_notice(Some("opus"), None, none)
                .ends_with("다른 모델을 골라 다시 불러 주세요.)")
        );
    }
    assert!(model_rejected_notice("bad\n model").ends_with("불러 주세요. 하네스: bad model)"));
}

/// 사람이 읽는 실패 글은 화면과 같은 말(「실행 허가」)을 쓴다.
#[test]
fn lease_failures_say_run_permit() {
    use crate::mention_settle::NoLeaseWhy;
    for t in [
        LEASE_LOST_NOTICE.to_string(),
        provider_lane_notice("lease_invalid"),
        no_lease_notice(NoLeaseWhy::CallTooOld),
        no_lease_notice(NoLeaseWhy::Lost),
        no_lease_notice(NoLeaseWhy::Expired),
        no_lease_notice(NoLeaseWhy::Unknown),
    ] {
        assert!(t.contains("실행 허가") && !t.contains("임대"), "{t}");
    }
}

#[test]
fn retry_notice_counts_without_cap() {
    assert_eq!(
        fail_body_text(&FailBody::Retry {
            tried: 1,
            reason: Some("harness 정지".into())
        }),
        "(답하지 못하고 끝나 다시 시도합니다 — 1회째, 원인: harness 정지)"
    );
    assert_eq!(
        retry_notice(2, None),
        "(답하지 못하고 끝나 다시 시도합니다 — 2회째)"
    );
}

#[test]
fn stall_rounds_minutes_and_branches_on_screen() {
    // 89_999ms → 1.49분 → 1, 90_000 → 1.5 → 2(정본 Math.round).
    assert!(stall_notice(89_999, None, Some("idle")).contains("1분 뒤에"));
    assert!(stall_notice(90_000, None, Some("idle")).contains("2분 뒤에"));
    assert!(
        stall_notice(600_000, Some("✘ 404"), Some("gate"))
            .ends_with("다시 불러 주세요. 화면의 마지막 오류 줄: \"✘ 404\")")
    );
    assert!(
        stall_notice(600_000, None, Some("stuck"))
            .contains("시도하지 않습니다. 이 스레드의 터미널을 열어 화면을 확인해 주세요.)")
    );
    let old = stall_notice(600_000, Some(""), None);
    assert_eq!(
        old,
        "(하네스가 10분 동안 아무것도 하지 않아 접었습니다 — 다시 시도하지 않습니다: 같은 자리에 다시 서기 때문입니다. 이 스레드의 터미널을 열어 화면을 확인해 주세요 — 확인을 기다리는 물음이 서 있을 수 있습니다.)"
    );
}

#[test]
fn account_trail_appends_kinds_and_gate_hint() {
    assert_eq!(with_account_trail("본문", &[]), "본문");
    assert_eq!(account_trail_reason(&[]), None);
    let trail = [
        fail(Some("pool-alice"), AccountFailureKind::Gate, None),
        fail(Some("pool-bob"), AccountFailureKind::Quota, Some("11pm")),
        fail(None, AccountFailureKind::Credential, None),
        fail(Some("pool-dana"), AccountFailureKind::Timeout, None),
    ];
    let t = with_account_trail("본문", &trail);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines[0], "본문");
    assert_eq!(lines[1], "계정별 이유:");
    assert_eq!(
        lines[2],
        "- 계정 1: 설정 확인 화면에서 사람의 선택을 기다림"
    );
    assert_eq!(lines[3], "- 계정 2: 사용량 한도(11pm 에 풀림)");
    assert_eq!(lines[4], "- (기본 계정): 로그인이 풀림");
    assert_eq!(lines[5], "- 계정 4: 입력창이 뜨지 않음(시간 초과)");
    assert!(lines[6].starts_with("설정 확인 화면에 선 계정은"));
    assert_eq!(
        account_trail_reason(&trail[1..2]).as_deref(),
        Some("계정 1: 사용량 한도(11pm 에 풀림)")
    );
    // 계정 이름(계정 풀 폴더 이름)은 서버로 가는 본문·reason 에 싣지 않는다(#1039).
    let reason = account_trail_reason(&trail).unwrap();
    for name in ["pool-alice", "pool-bob", "pool-dana"] {
        assert!(!t.contains(name), "{t}");
        assert!(!reason.contains(name), "{reason}");
    }
    assert!(reason.starts_with("계정 1: 설정 확인 화면"), "{reason}");
    let no_gate = with_account_trail("x", &trail[1..]);
    assert!(!no_gate.contains("설정 확인 화면에 선 계정은"));
}

/// B1 — 격리 도구가 없는 실패는 키·주소가 아니라 기기 설치를 말한다. 코드는 허용 목록 안이라 `unknown` 으로 접히지 않는다.
#[test]
fn sandbox_missing_notice_points_to_install_not_settings() {
    let n = provider_lane_notice("sandbox_missing");
    assert!(n.contains("bubblewrap") && n.contains("sudo apt-get install -y bubblewrap"));
    assert!(!n.contains("API 주소"));
    assert!(!provider_lane_recallable("sandbox_missing"));
    assert_eq!(
        crate::provider_lane::ProviderLaneError::new("sandbox_missing").code(),
        "sandbox_missing"
    );
}

/// 중계를 쓸 수 없는 실패는 자기 문장이 있고, 코드가 `unknown` 으로 접히지 않는다.
#[test]
fn relay_unavailable_notice_has_its_own_text() {
    let n = provider_lane_notice("relay_unavailable");
    assert!(n.contains("모델 중계") && n.contains("오퍼레이터"));
    assert_eq!(
        crate::provider_lane::ProviderLaneError::new("relay_unavailable").code(),
        "relay_unavailable"
    );
}

/// 기기 로컬 키를 쓰지 않은 실패는 누가 불러야 하는지 말하고, 코드가 `unknown` 으로 접히지 않는다.
#[test]
fn device_key_owner_only_notice_says_who_can_call() {
    let n = provider_lane_notice("device_key_owner_only");
    assert!(n.contains("이 기기에만 설정된 API 키") && n.contains("소유자"));
    assert!(!provider_lane_recallable("device_key_owner_only"));
    assert_eq!(
        crate::provider_lane::ProviderLaneError::new("device_key_owner_only").code(),
        "device_key_owner_only"
    );
}

/// 키를 내주지 않은 실패는 누가 불러야 하는지 말하고, 코드가 `unknown` 으로 접히지 않는다.
#[test]
fn key_owner_only_notice_says_who_can_call() {
    let n = provider_lane_notice("key_owner_only");
    assert!(n.contains("이 에이전트의 API 키") && n.contains("소유자"));
    assert!(!provider_lane_recallable("key_owner_only"));
    assert_eq!(
        crate::provider_lane::ProviderLaneError::new("key_owner_only").code(),
        "key_owner_only"
    );
}

/// 작업 폴더 보호 실패는 키·주소가 아니라 폴더의 이름을 치우라고 말한다. 경로·폴더 이름은 싣지 않는다(코드만).
#[test]
fn workspace_protected_notice_points_to_folder_not_settings() {
    let n = provider_lane_notice("workspace_protected");
    assert!(
        n.contains("작업 폴더") && n.contains("키 설정은 고칠 것이 없습니다"),
        "{n}"
    );
    assert!(n.contains("까닭: workspace_protected"), "{n}");
    assert!(!n.contains("API 주소"), "{n}");
    assert!(!provider_lane_recallable("workspace_protected"));
    let e = crate::provider_lane::ProviderLaneError::new("workspace_protected");
    assert_eq!(e.code(), "workspace_protected");
    let shown = e.to_string();
    assert!(
        shown.contains("키 설정은 고칠 것이 없다") && !shown.contains("API 주소"),
        "{shown}"
    );
    // 다른 코드는 지금처럼 키·주소 확인을 말한다.
    assert!(provider_lane_notice("bad_value").contains("API 주소"));
    assert!(
        crate::provider_lane::ProviderLaneError::new("bad_value")
            .to_string()
            .contains("API 주소")
    );
}

#[test]
fn login_refused_says_it_stopped_and_names_each_account_by_order() {
    let trail: Vec<AccountFailure> = ["x", "y"]
        .iter()
        .map(|n| AccountFailure {
            account: Some((*n).into()),
            kind: AccountFailureKind::Credential,
            resets_at: None,
        })
        .collect();
    let body = fail_body_text(&FailBody::LoginRefused {
        reason: Some("까닭".into()),
    });
    assert_eq!(
        with_account_trail(&body, &trail),
        "(답하지 못하고 끝났습니다 — 다시 시도하지 않습니다. 원인: 까닭)\n계정별 이유:\n- 계정 1: 로그인이 풀림\n- 계정 2: 로그인이 풀림"
    );
}

#[test]
fn box_helper_failures_say_what_to_do() {
    for (code, want) in [
        ("workspace_overlaps", "안쪽이나 바깥쪽 폴더"),
        ("no_bwrap", "bubblewrap"),
        ("books_version", "새 판으로"),
        ("books_not_private", "권한(700)"),
        ("box_not_started", "보안 설정"),
        ("no_limits", "systemctl --user"),
        ("bad_plan", "홈 안에 따로 만든 폴더"),
        ("unsupported_cpu", "다른 기기"),
        ("died", "오퍼레이터를 다시"),
    ] {
        let t = box_helper_notice(code);
        assert!(
            t.contains(want) && t.ends_with(&format!("까닭: {code})")),
            "{t}"
        );
    }
}
