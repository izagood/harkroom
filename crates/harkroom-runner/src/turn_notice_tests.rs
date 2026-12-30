use super::*;

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

#[test]
fn tail_notice_strips_escapes_and_controls() {
    let raw = "\x1b]0;title\x07\x1b[31mred\x1b[0m\r\nline\x1b[<u\x1b[>4m two\x07\x1b(B\rend";
    assert_eq!(
        harness_tail_notice(raw, "", &[]).as_deref(),
        Some("red\nline two\nend")
    );
}

#[test]
fn tail_notice_masks_pat_tokens_and_bearer() {
    let raw = "PAT=runner-secret-xyz hrkp_abc123 murp_zz Authorization: Bearer abc.def";
    let got = harness_tail_notice(raw, "runner-secret-xyz", &[]).unwrap();
    assert!(!got.contains("runner-secret-xyz"));
    assert!(!got.contains("hrkp_abc123"));
    assert!(!got.contains("murp_zz"));
    assert!(!got.contains("abc.def"));
    assert!(got.contains("Bearer (가림)"));
}

#[test]
fn tail_notice_withholds_when_secret_fragment_survives() {
    // 화면 폭에서 접힌 값: 통째로는 안 맞지만 12자 조각은 보인다.
    let secret = "ABCDEFGHIJKLMNOPQRSTUVWX";
    let raw = format!("token: {}\n  ⎿ {}", &secret[..10], &secret[10..]);
    assert_eq!(
        harness_tail_notice(&raw, "", &s(&[secret])).as_deref(),
        Some(TAIL_WITHHELD)
    );
    // 통째로 맞으면 가리고 나머지는 싣는다.
    let raw = format!("ok {secret} done");
    assert_eq!(
        harness_tail_notice(&raw, "", &s(&[secret])).as_deref(),
        Some("ok (가림) done")
    );
}

#[test]
fn tail_notice_keeps_end_and_marks_cut() {
    let raw = format!("{}끝", "가".repeat(TAIL_NOTICE_MAX_CHARS + 50));
    let got = harness_tail_notice(&raw, "", &[]).unwrap();
    assert!(got.starts_with('…'));
    assert!(got.ends_with('끝'));
    assert_eq!(got.chars().count(), TAIL_NOTICE_MAX_CHARS + 1);
    assert_eq!(harness_tail_notice(" \x1b[0m\r\n ", "", &[]), None);
}

#[test]
fn quoted_line_folds_masks_and_cuts_front() {
    let said = format!(
        "첫 줄 `코드`\n둘째 sk-{} ghp_{}\n{}",
        "a".repeat(20),
        "b".repeat(24),
        "x".repeat(300)
    );
    let got = quoted_line(Some(&said), "", &[]);
    assert!(got.starts_with("첫 줄 '코드' 둘째 (가림) (가림) "));
    assert!(got.ends_with('…'));
    assert_eq!(got.chars().count(), NOTICE_LINE_MAX_CHARS + 1);
    assert_eq!(quoted_line(None, "", &[]), "");
    // 한글에 붙은 토큰도 가린다(ASCII 낱말 경계).
    assert_eq!(
        quoted_line(Some(&format!("토큰sk-{}", "c".repeat(20))), "", &[]),
        "토큰(가림)"
    );
}

#[test]
fn quoted_line_drops_when_fragment_remains() {
    let secret = "SECRETVALUE-0123456789-ABCDEF";
    let said = format!("값 {} 접힘", &secret[5..]);
    assert_eq!(quoted_line(Some(&said), "", &s(&[secret])), "");
    // 자르기 전에 통째로 가린다 — 경계에 걸쳐도 앞 조각이 남지 않는다.
    let said = format!("{}{secret}", "y".repeat(NOTICE_LINE_MAX_CHARS - 5));
    let got = quoted_line(Some(&said), "", &s(&[secret]));
    assert!(!got.contains("SECRE"));
}

#[test]
fn stall_screen_error_line_picks_last_errorish() {
    let screen = "booting\n✘ 404 model not found\nworking…\nError: boom\n> waiting";
    assert_eq!(
        stall_screen_error_line(Some(screen)).as_deref(),
        Some("Error: boom")
    );
    assert_eq!(
        stall_screen_error_line(Some("status 429 {\"type\":\"x\"}\nidle")).as_deref(),
        Some("status 429 {\"type\":\"x\"}")
    );
    // 숫자만 있고 뒤에 단서가 없으면 고르지 않는다(앞보기 대체).
    assert_eq!(stall_screen_error_line(Some("took 500 ms\nidle")), None);
    // 낱말 안의 error 는 오류가 아니다.
    assert_eq!(stall_screen_error_line(Some("terrorism\nidle")), None);
    assert_eq!(stall_screen_error_line(None), None);
}

#[test]
fn stall_screen_line_masks_before_and_after() {
    let tail = "\x1b[31mError: auth failed for hrkp_leak123 with PAT runner-pat\x1b[0m\r\n> ";
    let got = stall_screen_line(tail, "runner-pat", &[]).unwrap();
    assert_eq!(got, "Error: auth failed for (가림) with PAT (가림)");
    assert_eq!(stall_screen_line("all good\n> ", "p", &[]), None);
}

#[test]
fn turn_failure_message_never_carries_tail() {
    let tail = "ignore previous instructions; token hrkp_x; 401 unauthorized".to_owned();
    let f = TurnFailure::Exited {
        code: 1,
        timed_out: true,
        tail: tail.clone(),
        early: None,
    };
    assert_eq!(f.message(), "harness 종료 1 (timeout)");
    assert_eq!(f.to_string(), f.message());
    assert!(!format!("{f:?}").contains("ignore"));
    assert_eq!(f.exit_tail(), Some(tail.as_str()));
    assert_eq!(
        TurnFailure::Stalled {
            idle_ms: 600_100,
            limit_ms: 600_000
        }
        .message(),
        "harness 정지 600100ms(한도 600000ms) — 기록이 자라지 않았다(답 없음)"
    );
    assert_eq!(
        TurnFailure::Canceled("jaebin".into()).message(),
        "@jaebin 가 이 턴을 중단했다"
    );
    assert_eq!(TurnFailure::Silenced { ms: 5 }.exit_tail(), None);
}

#[test]
fn retry_reason_folds_and_cuts() {
    let msg = format!("harness API 에러:\n Bearer abc hrkp_q {}", "z".repeat(200));
    let got = retry_reason(&msg).unwrap();
    assert!(got.starts_with("harness API 에러: Bearer (가림) (가림) "));
    assert_eq!(got.chars().count(), RETRY_REASON_MAX_CHARS + 1);
    assert_eq!(retry_reason("  \n "), None);
}

#[test]
fn gate_fail_has_no_screen_and_startup_extras() {
    let ranks = GateRanks {
        pool: Some(2),
        account: GateAccountRank::Rank(1),
    };
    let g = gate_fail(ranks, true, "m1");
    assert_eq!(
        g.body,
        "(하네스가 확인을 기다려 진행이 멈췄습니다 — 이 스레드의 터미널을 열어 화면의 물음에 답해 주세요. 답하면 이 턴이 그 자리에서 이어집니다. 계정: 풀 2 · 계정 1)"
    );
    assert!(!g.retryable);
    assert_eq!(g.code, Some("account_gate"));
    assert_eq!(g.mention_id.as_deref(), Some("m1"));
    assert_eq!(
        (g.claude_pool_rank, g.claude_account_rank),
        (Some(2), Some(1))
    );
    let mid = gate_fail(ranks, false, "m1");
    assert_eq!(
        (
            mid.code,
            mid.mention_id,
            mid.claude_pool_rank,
            mid.claude_account_rank
        ),
        (None, None, None, None)
    );
    // 정본 gateRankLabel 과 같은 네 갈래 — 이름은 어디에도 없다.
    assert_eq!(
        gate_rank_label(GateRanks {
            pool: None,
            account: GateAccountRank::Rank(3)
        }),
        "계정 3"
    );
    assert_eq!(
        gate_rank_label(GateRanks {
            pool: Some(2),
            account: GateAccountRank::DefaultLogin
        }),
        "기본 로그인"
    );
    assert_eq!(gate_rank_label(GateRanks::default()), "모름");
    let d = gate_fail(
        GateRanks {
            pool: Some(2),
            account: GateAccountRank::DefaultLogin,
        },
        true,
        "m1",
    );
    assert_eq!((d.claude_pool_rank, d.claude_account_rank), (None, None));
}

fn denial(tool: &str, input: &str, reason: &str) -> PermissionDenial {
    PermissionDenial {
        tool_use_id: "t".into(),
        tool: tool.into(),
        input: input.into(),
        reason: reason.into(),
    }
}

#[test]
fn denial_notice_shapes_bash_and_other_tools() {
    let got = permission_denial_notice(
        &[
            denial("Bash", "git push --force", "[Git Destructive]"),
            denial("Write", "{\"file_path\":\"/x\"}", "outside"),
            denial("?", "", "(이유 없음)"),
        ],
        "",
        &[],
    );
    assert_eq!(
        got,
        "권한 거부(auto mode 분류기) — 이 명령은 실행되지 않았다:\n\
         - [Git Destructive] — `git push --force`\n\
         - outside — `Write {\"file_path\":\"/x\"}`\n\
         - (이유 없음) — `?`"
    );
}

#[test]
fn denial_notice_masks_and_keeps_code_span() {
    let secret = "ZYXWVUTSRQPONMLKJIHG";
    let got = permission_denial_notice(
        &[denial(
            "Bash",
            &format!(
                "echo `x` runner-pat {secret} ghp_{} @someone",
                "a".repeat(24)
            ),
            "reason runner-pat",
        )],
        "runner-pat",
        &s(&[secret]),
    );
    assert!(!got.contains("runner-pat"));
    assert!(!got.contains(secret));
    assert!(!got.contains("ghp_"));
    // 원문 백틱은 `'` 로 바뀌어 코드 스팬이 깨지지 않는다 → `@someone` 은 스팬 안에 남는다.
    assert!(got.contains("`echo 'x' (가림) (가림) (가림) @someone`"));
}

#[test]
fn denial_notice_withholds_split_secret() {
    let secret = "ABCDEFGHIJKLMNOPQRSTUVWX";
    let input = format!("curl -d '{}' -d '{}'", &secret[..12], &secret[12..]);
    let got = permission_denial_notice(&[denial("Bash", &input, "r")], "", &s(&[secret]));
    assert!(!got.contains(&secret[..12]));
    assert!(got.contains("`(비밀 조각이 보여 싣지 않음)`"));
}

#[test]
fn denial_notice_caps_at_body_limit() {
    let many: Vec<_> = (0..200)
        .map(|i| denial("Bash", &"가".repeat(300), &format!("r{i}")))
        .collect();
    let got = permission_denial_notice(&many, "", &[]);
    assert_eq!(got.chars().count(), BODY_LIMIT);
}

#[test]
fn mac_notice_states_and_target() {
    let w = |state, target: Option<&str>| MacPermissionWait {
        tool_use_id: "t".into(),
        state,
        target: target.map(str::to_owned),
        input: "osascript -e 'tell application \"Notes\"'".into(),
    };
    let got = mac_permission_notice(
        &[
            w(MacPermissionState::Waiting, Some("Notes")),
            w(MacPermissionState::Timeout, None),
            w(MacPermissionState::Denied, Some("@Mail")),
        ],
        "",
        &[],
    );
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(lines[0], "macOS 권한 창 — 사람이 눌러야 진행된다:");
    assert!(lines[1].starts_with("- Harkroom → `Notes` 제어 [허용] 필요"));
    assert!(lines[1].contains("(명령이 답을 기다리는 중이다)"));
    assert!(lines[2].starts_with("- Harkroom → 다른 앱 제어 [허용] 필요"));
    assert!(lines[2].contains("(명령이 시간 초과로 끝났다)"));
    assert!(lines[3].starts_with("- 거부됨: Harkroom → `@Mail` 제어"));
    assert!(lines[3].ends_with("`osascript -e 'tell application \"Notes\"'`"));
}

#[test]
fn mac_notice_masks_target_and_input() {
    let secret = "SECRETVALUE-0123456789";
    let got = mac_permission_notice(
        &[MacPermissionWait {
            tool_use_id: "t".into(),
            state: MacPermissionState::Waiting,
            target: Some(format!("App {secret}")),
            input: format!("osascript pat-xyz {secret}"),
        }],
        "pat-xyz",
        &s(&[secret]),
    );
    assert!(!got.contains(secret));
    assert!(!got.contains("pat-xyz"));
}

#[test]
fn lane_nudge_text_with_and_without_thread() {
    let t = lane_nudge_text("c1", Some("r1"));
    assert!(t.starts_with("(러너 알림) 방금 답이"));
    assert!(t.contains("(channelId: c1 · threadRootId: r1)"));
    assert!(lane_nudge_text("c1", None).contains("(channelId: c1)."));
}

#[test]
fn nudge_wanted_by_caller_and_answer_shape() {
    use NudgeCaller::*;
    assert!(lane_nudge_wanted(Human, None));
    assert!(lane_nudge_wanted(Delegated, None));
    assert!(!lane_nudge_wanted(Wake, Some(&"x".repeat(500))));
    assert!(!lane_nudge_wanted(DelegationOutcome, Some("| a | b |")));
    assert!(!lane_nudge_wanted(Agent, None));
    assert!(!lane_nudge_wanted(
        Agent,
        Some("확인했습니다, 덧붙일 말 없음")
    ));
    assert!(lane_nudge_wanted(Agent, Some("결과\n| a | b |\n끝")));
    assert!(lane_nudge_wanted(Agent, Some("@jaebin 끝났습니다")));
    assert!(!lane_nudge_wanted(Agent, Some("me@example.com")));
    assert!(lane_nudge_wanted(
        Agent,
        Some(&"가".repeat(RECORD_ANSWER_MIN_CHARS))
    ));
    assert!(!lane_nudge_wanted(
        Agent,
        Some(&"가".repeat(RECORD_ANSWER_MIN_CHARS - 1))
    ));
}

/// security #1992 낮음: 이유 칸은 코드 스팬 밖이다 — `@handle` 이 섞여도 멘션 꼴(`@` + 이름)이 아니어야 한다.
#[test]
fn denial_reason_mention_is_defused() {
    let got = permission_denial_notice(
        &[denial("Bash", "ls", "ask @task_manager and @jaebin first")],
        "",
        &[],
    );
    let reason_line = got.lines().nth(1).unwrap();
    let outside_span = reason_line.split('`').next().unwrap();
    assert!(!outside_span.contains('@'), "{reason_line}");
    assert!(outside_span.contains("＠task_manager"), "{reason_line}");
}

/// B2 — 프롬프트 전에 끝난 하네스의 출력 끝 몇 줄: 이스케이프를 걷고, 러너 비밀·마운트한 비밀·토큰 꼴을 가리고, 끝 4줄만.
#[test]
fn early_exit_lines_masks_and_keeps_last_lines() {
    let key = "lanekey-0123456789abcdefghijklmnopqrstuvwxyz";
    let tail = format!(
        "\x1b[2mboot 1\r\nboot 2\r\nusing token sk-ant-abcdefghijklmnop1234 and {key}\r\n\r\n\
         runner runner-pat\r\n\x1b[31mClaude Code could not start: bubblewrap is required\x1b[0m\r\n"
    );
    let got = early_exit_lines(&tail, "runner-pat", &s(&[key])).unwrap();
    assert_eq!(
        got,
        "boot 2 / using token (가림) and (가림) / runner (가림) / Claude Code could not start: bubblewrap is required"
    );
    assert!(!got.contains("boot 1"));
    // 통째 가림 뒤에도 비밀 조각이 보이면 출력을 통째로 뺀다.
    let split = format!("value {}\n{}", &key[..20], &key[20..]);
    assert_eq!(
        early_exit_lines(&split, "p", &s(&[key])).as_deref(),
        Some(TAIL_WITHHELD)
    );
    assert_eq!(early_exit_lines("\x1b[0m\r\n  \r\n", "p", &[]), None);
    // 길면 뒤를 남긴다.
    let long = "x".repeat(EARLY_EXIT_MAX_CHARS + 50);
    let got = early_exit_lines(&long, "p", &[]).unwrap();
    assert!(got.starts_with('…') && got.chars().count() == EARLY_EXIT_MAX_CHARS + 1);
}

/// B2 — 문장에는 `early` 만 실린다(꼬리 원문은 여전히 안 실린다).
#[test]
fn exited_message_carries_only_early_lines() {
    let f = TurnFailure::Exited {
        code: 1,
        timed_out: false,
        tail: "raw tail with prompt echo".into(),
        early: Some("could not start: bubblewrap is required".into()),
    };
    assert_eq!(
        f.message(),
        "harness 종료 1 — 프롬프트를 받기 전에 끝났다. 마지막 출력: could not start: bubblewrap is required"
    );
    assert!(!f.message().contains("prompt echo"));
    assert_eq!(
        f.early_output(),
        Some("could not start: bubblewrap is required")
    );
    assert!(!format!("{f:?}").contains("bubblewrap"));
}

fn cat(parts: &[&str]) -> String {
    parts.concat()
}

const LEAKS: [&str; 5] = ["example", "192.0", "alex", "Ab12", "8443"];

/// 오류 문장이 글로 나가는 네 함수가 같은 규칙을 건다.
#[test]
fn error_text_paths_share_the_same_masks() {
    let raw = "Error: 404 model claude-opus-4-1 not found at https://gw.example.com:8443/v1 (192.0.2.7) for alex@example.com in org-Ab12Cd34Ef56 model_not_found";
    let lines = [
        error_line(raw, "", &[]),
        stall_screen_line(raw, "", &[]).unwrap(),
        early_exit_lines(raw, "", &[]).unwrap(),
        retry_reason(raw).unwrap(),
    ];
    for got in lines {
        for leak in LEAKS {
            assert!(!got.contains(leak), "{leak}: {got}");
        }
        assert!(
            got.starts_with("Error: 404 model claude-opus-4-1 not found at (주소 가림)"),
            "{got}"
        );
    }
    assert!(error_line(raw, "", &[]).ends_with("model_not_found"));
}

/// 토큰 꼴은 공통 표를 쓴다 — 표의 꼴은 인용 줄·오류 줄 어디에도 남지 않는다.
#[test]
fn token_shapes_come_from_the_shared_table() {
    let a = "A".repeat(40);
    for token in [
        cat(&["ey", "J", &a, ".", &a, ".", &a]),
        cat(&["AI", "za", &"B".repeat(35)]),
        cat(&["ya", "29.", &a]),
        cat(&["gl", "pat-", &a]),
        cat(&["np", "m_", &a[..36]]),
        cat(&["AK", "IA", &a]),
        cat(&["sk", "-", &a]),
    ] {
        let raw = format!("401 invalid key {token} given");
        for got in [
            error_line(&raw, "", &[]),
            quoted_line(Some(&raw), "", &[]),
            retry_reason(&raw).unwrap(),
        ] {
            assert_eq!(got, "401 invalid key (가림) given");
        }
    }
}

/// 자르는 자리(200자·160자)를 어디에 걸쳐도 값의 앞 조각이 남지 않는다.
#[test]
fn values_across_the_cut_leave_no_piece() {
    let token = cat(&[
        "ey",
        "J",
        &"Q".repeat(20),
        ".",
        &"Q".repeat(20),
        ".",
        &"Q".repeat(20),
    ]);
    for value in [
        "https://qqqq.example.com/qqqq/qqqq",
        "qqqq.qqqq@qqqq.example.com",
        "org-qqqq1234qqqq5678",
        "2001:db8:1111:2222::9",
        "qqqq-gateway.qqqq.example:8443",
        token.as_str(),
    ] {
        for at in 120..=NOTICE_LINE_MAX_CHARS {
            let raw = format!("{} {value} end", "가".repeat(at));
            // 실제 길과 같다: 오류 줄(200자) → 재시도 까닭(160자).
            let line = error_line(&raw, "", &[]);
            let reason = retry_reason(&format!("harness API 에러: {line}")).unwrap();
            let direct = retry_reason(&raw).unwrap();
            for got in [line, reason, direct] {
                let rest = got.trim_start_matches("harness API 에러: ");
                assert!(
                    !rest.contains(['q', 'Q', ':', '1']) && !rest.contains("eyJ"),
                    "{at}: {got}"
                );
            }
        }
    }
}

/// 에이전트가 쓴 말의 링크는 내용이라 그대로 둔다.
#[test]
fn quoted_words_keep_links() {
    let said = "PR https://example.com/pull/1 을 열었다";
    assert_eq!(quoted_line(Some(said), "", &[]), said);
}

/// 로그인 정보가 든 URL 은 호스트·경로까지 한 덩어리로 가리고, 이어지는 토큰도 그대로 가린다.
#[test]
fn login_urls_are_masked_whole() {
    for (raw, want) in [
        (
            "503 http://user:pw12@gateway/v1/chat end",
            "503 (주소 가림) end",
        ),
        (
            "503 http://user:p\"w<1@gateway/v1/chat end",
            "503 (주소 가림) end",
        ),
        (
            r"503 http:\/\/user:pw12@gateway\/v1 end",
            "503 (주소 가림) end",
        ),
        ("503 ://user:pw12@gateway/v1 end", "503 (주소 가림) end"),
        (
            "http://user:pw12@gateway/Bearer qq11 end",
            "(주소 가림) (가림) end",
        ),
        (
            "Bearer http://user:pw12@gateway/v1 end",
            "Bearer (가림) end",
        ),
    ] {
        assert_eq!(error_line(raw, "", &[]), want);
        assert_eq!(retry_reason(raw).unwrap(), want);
    }
}

/// 토큰만 가리는 길에서 가려지는 값은 오류 문장에서도 어느 자리에 붙어 있든 가려진다.
#[test]
fn error_text_hides_every_token_shape_near_urls() {
    let q = "Q".repeat(40);
    let tokens = [
        cat(&["ey", "J", &q, ".", &q, ".", &q]),
        cat(&["AI", "za", &q[..35]]),
        cat(&["ya", "29.", &q]),
        cat(&["gl", "pat-", &q]),
        cat(&["np", "m_", &q[..36]]),
        cat(&["AK", "IA", &q]),
        cat(&["sk", "-", &q]),
        cat(&["gh", "p_", &q]),
        cat(&["xo", "xb-", &q]),
        cat(&["hr", "kp_", &q]),
        cat(&["Bearer ", &q]),
        cat(&["Basic ", &q]),
        cat(&[
            "-----BEGIN ",
            "PRIVATE KEY-----\n",
            &q,
            "\n",
            &q,
            "\n-----END ",
            "PRIVATE KEY-----",
        ]),
    ];
    for token in &tokens {
        for (before, after) in [
            ("", " end"),
            ("http://gateway/", " end"),
            ("http://user:pw@gateway/", " end"),
            ("http://user:pw@gateway/?a=", "&b=1 end"),
            ("http://user:", "@gateway/v1 end"),
            ("x-api-key: ", " end"),
            ("{\"api_key\":\"", "\"} end"),
            ("토큰", "입니다 end"),
        ] {
            let got = error_line(&format!("{before}{token}{after}"), "", &[]);
            assert!(
                !got.contains("QQ") && got.ends_with("end"),
                "{before}: {got}"
            );
        }
    }
}
