use std::cell::RefCell;
use std::path::PathBuf;

use harkroom_proto::p1::RunnerLinkResponse;

use super::*;
use crate::account_assign::shared::read_account_blocked;
use crate::account_failover::AccountFailureKind;
use crate::link::LinkRequest;
use crate::mention_settle::FailBody;

#[derive(Default)]
struct Io {
    fails: Vec<(String, String, Option<String>, FailOpts)>,
    read: Vec<Vec<i64>>,
    progress: Vec<(String, String, Option<String>)>,
    lease: Option<LeaseOutcome>,
    pool: Option<String>,
    limits: Vec<(String, i64, Option<String>)>,
    limit_fails: bool,
    built: Option<crate::adapter::AgentHarness>,
    built_model: Option<BuiltModel>,
    expired: bool,
    issued: u32,
}
impl MentionIo for &mut Io {
    fn built_harness(&self) -> Option<crate::adapter::AgentHarness> {
        self.built
    }
    fn built_model(&self) -> Option<BuiltModel> {
        self.built_model.clone()
    }
    fn fail(&mut self, c: &str, b: &str, a: Option<&str>, o: &FailOpts) -> Result<(), String> {
        self.fails
            .push((c.into(), b.into(), a.map(str::to_string), o.clone()));
        Ok(())
    }
    fn progress(&mut self, c: &str, b: &str, a: Option<&str>) -> Result<(), String> {
        self.progress
            .push((c.into(), b.into(), a.map(str::to_string)));
        Ok(())
    }
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        self.read.push(ids.to_vec());
        Ok(())
    }
    fn lease_expired(&mut self, _cause: &str) -> bool {
        self.expired
    }
    fn issue_lease(&mut self, _cause: &str) -> LeaseOutcome {
        self.issued += 1;
        self.lease.take().unwrap_or(LeaseOutcome::None)
    }
    fn server_pool(&mut self) -> Option<String> {
        self.pool.clone()
    }
    fn report_pool_limit(
        &mut self,
        cause: &str,
        until_ms: i64,
        pool: Option<&str>,
    ) -> Result<bool, String> {
        self.limits
            .push((cause.into(), until_ms, pool.map(Into::into)));
        if self.limit_fails {
            Err("http_404".into())
        } else {
            Ok(true)
        }
    }
}

#[derive(Default)]
struct Hooks {
    events: Vec<String>,
    prior: Option<(LeaseState, Option<crate::adapter::AgentHarness>)>,
}
impl MentionHooks for &mut Hooks {
    fn prior_lease(&mut self, _cause: &str) -> Option<LeaseState> {
        self.prior.map(|p| p.0)
    }
    fn prior_harness(&self, _cause: &str) -> Option<crate::adapter::AgentHarness> {
        self.prior.and_then(|p| p.1)
    }
    fn now(&self) -> u64 {
        1_000
    }
    fn lease_issued(&mut self, cause: &str, lease: TurnLease) {
        self.events.push(format!("lease {cause} {}", lease.id));
    }
    fn release_lease(&mut self) {
        self.events.push("release_lease".into());
    }
    fn notice_fenced(&mut self) {}
    fn turn_outcome(&mut self, ok: bool) {
        self.events.push(format!("outcome {ok}"));
    }
    fn stop_requested(&mut self, _at: &str) {}
    fn executable_missing(&mut self) {
        self.events.push("executable_missing".into());
    }
    fn release_slot(&mut self, k: &str) {
        self.events.push(format!("slot {k}"));
    }
    fn turn_ended(&mut self, k: &str, m: &str) {
        self.events.push(format!("ended {k} {m}"));
    }
    fn log(&mut self, l: &str) {
        self.events.push(format!("log {l}"));
    }
}

fn deps<'a>(io: &'a mut Io, h: &'a mut Hooks) -> MentionDeps<'a, &'a mut Io, &'a mut Hooks> {
    MentionDeps::new(
        io,
        h,
        "c1".into(),
        Some("root".into()),
        "m1".into(),
        Box::new(|_, _| vec![None]),
    )
}

/// 실패 통지: 정해진 문장 + 계정 축 흔적(이름 없이 순번), reason 은 흔적 한 줄, 멘션 id 를 싣는다.
#[test]
fn fail_posts_fixed_text_with_trail_without_names() {
    let (mut io, mut h) = (Io::default(), Hooks::default());
    {
        let mut d = deps(&mut io, &mut h);
        d.account_trail(&[AccountFailure {
            account: Some("alice-personal".into()),
            kind: AccountFailureKind::Quota,
            resets_at: None,
        }]);
        d.fail(&FailNotice {
            body: FailBody::SessionConflict,
            retryable: false,
            what: "w".into(),
            reason: None,
            code: None,
            lane_code: None,
        })
        .unwrap();
    }
    let (c, body, anchor, opts) = &io.fails[0];
    assert_eq!((c.as_str(), anchor.as_deref()), ("c1", Some("root")));
    assert!(body.contains("계정 1"), "{body}");
    assert!(!body.contains("alice"), "계정 이름은 싣지 않는다: {body}");
    assert!(!opts.reason.as_deref().unwrap().contains("alice"));
    assert_eq!(opts.mention_id.as_deref(), Some("m1"));
    assert_eq!(
        opts.wait_until, None,
        "한도 실패가 아니면 기다림을 싣지 않는다"
    );
}

/// 한도 실패의 풀리는 때는 `waitUntil` 로 간다 — 본문 문구는 그대로다.
#[test]
fn quota_fail_carries_wait_until() {
    let (mut io, mut h) = (Io::default(), Hooks::default());
    {
        let mut d = deps(&mut io, &mut h);
        d.fail(&FailNotice {
            body: FailBody::Quota {
                subscription: None,
                resets_at: Some("7pm (UTC)".into()),
                wait_until: Some("2026-09-28T19:00:00Z".into()),
            },
            retryable: true,
            what: "w".into(),
            reason: None,
            code: None,
            lane_code: None,
        })
        .unwrap();
    }
    let (_, body, _, opts) = &io.fails[0];
    assert_eq!(opts.wait_until.as_deref(), Some("2026-09-28T19:00:00Z"));
    assert!(body.contains("7pm (UTC)"), "{body}");
    assert!(opts.wait_only, "이유가 한도뿐이면 그렇다고 싣는다");
}

/// 한도로 끝난 턴의 글이 어느 구독의 한도인지 말한다 — 하네스에서 결말까지. API 키 연결과 여러 회사의 모델을 쓰는 하네스는
/// 구독을 모르므로 전 문구 그대로다. 서버가 원인을 세는 `what` 과 계정 이름을 감추는 규칙은 어느 쪽도 바뀌지 않는다.
#[test]
fn quota_fail_names_the_subscription_only_when_known() {
    use crate::adapter::AgentHarness::{ClaudeCode, Codex, Opencode};
    for (harness, api_key, whose) in [
        (Codex, false, "ChatGPT 구독의 "),
        (ClaudeCode, false, "Claude 구독의 "),
        (Codex, true, ""),
        (ClaudeCode, true, ""),
        (Opencode, false, ""),
    ] {
        let (mut io, mut h) = (Io::default(), Hooks::default());
        {
            let mut d = deps(&mut io, &mut h).with_subscription(harness, api_key);
            d.account_trail(&[AccountFailure {
                account: Some("alice-personal".into()),
                kind: AccountFailureKind::Quota,
                resets_at: None,
            }]);
            let mut ledger = crate::mention_ledger::Ledger::default();
            let tried = ledger.start(&[1], "c1:root");
            crate::mention_settle::settle(
                &mut ledger,
                &mut d,
                1,
                tried,
                crate::mention_settle::TurnEnd::Quota {
                    resets_at: None,
                    api_line: None,
                    marked: false,
                },
                false,
                false,
            );
        }
        let (_, body, _, opts) = &io.fails[0];
        assert_eq!(
            body.lines().next().unwrap(),
            format!("({whose}사용량 한도에 걸렸습니다 — 한도가 풀린 뒤 다시 불러 주세요)")
        );
        assert_eq!(
            opts.reason.as_deref(),
            Some(format!("{whose}한도가 풀리는 시각을 읽지 못했다").as_str())
        );
        assert_eq!(opts.what.as_deref(), Some("사용량 한도로 답하지 못했다"));
        assert!(!body.contains("alice"), "계정 이름은 싣지 않는다: {body}");
    }
}

/// 계정별 이유에 한도가 아닌 것이 섞였으면 「이유는 전부 한도」를 싣지 않는다 — 그 본문은 사람이 봐야 한다.
/// 풀리는 때를 못 읽은 한도도 싣지 않는다.
#[test]
fn quota_fail_is_wait_only_just_when_every_reason_is_quota() {
    let quota = |wait_until: Option<&str>| FailNotice {
        body: FailBody::Quota {
            subscription: None,
            resets_at: Some("7pm (UTC)".into()),
            wait_until: wait_until.map(str::to_string),
        },
        retryable: true,
        what: "w".into(),
        reason: None,
        code: None,
        lane_code: None,
    };
    let trail = |kind| AccountFailure {
        account: Some("example-account".into()),
        kind,
        resets_at: None,
    };
    let (mut io, mut h) = (Io::default(), Hooks::default());
    {
        let mut d = deps(&mut io, &mut h);
        d.account_trail(&[trail(AccountFailureKind::Quota)]);
        d.fail(&quota(Some("2026-09-28T19:00:00Z"))).unwrap();
        d.account_trail(&[
            trail(AccountFailureKind::Credential),
            trail(AccountFailureKind::Quota),
        ]);
        d.fail(&quota(Some("2026-09-28T19:00:00Z"))).unwrap();
        d.account_trail(&[]);
        d.fail(&quota(None)).unwrap();
    }
    let got: Vec<bool> = io.fails.iter().map(|f| f.3.wait_only).collect();
    assert_eq!(got, vec![true, false, false]);
}

fn acct(dir: &std::path::Path) -> ClaudeAccount {
    ClaudeAccount {
        name: "a".into(),
        config_dir: dir.to_path_buf(),
        pool: None,
    }
}

/// 표식: 세우기·지우기가 그 계정 config 폴더의 표식 파일로 간다(관문·로그인 따로) · Keep 은 아무것도 안 한다.
#[test]
fn attention_and_auth_marks_go_to_marker_files() {
    let dir: PathBuf = std::env::temp_dir().join(format!("hk-mdeps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let a = acct(&dir);
    let (mut io, mut h) = (Io::default(), Hooks::default());
    let mut d = deps(&mut io, &mut h);
    d.attention(&a, Mark::Keep);
    assert!(read_account_blocked(&dir).is_none());
    d.auth(&a, Mark::Set);
    assert_eq!(read_account_blocked(&dir).unwrap().at_ms, 1_000.0);
    d.attention(&a, Mark::Set);
    d.attention(&a, Mark::Clear);
    d.auth(&a, Mark::Clear);
    assert!(read_account_blocked(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 임대: 결과를 상태로만 접는다 · 받은 임대는 lease_issued 로만.
#[test]
fn lease_outcomes_fold_to_state() {
    for (out, want) in [
        (LeaseOutcome::LeaseUsed, LeaseState::LeaseUsed),
        (LeaseOutcome::HeldElsewhere, LeaseState::HeldElsewhere),
        (LeaseOutcome::TierWait, LeaseState::TierWait),
        (LeaseOutcome::Unreachable, LeaseState::Unreachable),
        (LeaseOutcome::None, LeaseState::Declined),
        (LeaseOutcome::TooOld, LeaseState::Declined),
    ] {
        let (mut io, mut h) = (
            Io {
                lease: Some(out),
                ..Io::default()
            },
            Hooks::default(),
        );
        assert_eq!(deps(&mut io, &mut h).acquire_lease("m1"), want);
    }
    let (mut io, mut h) = (
        Io {
            lease: Some(LeaseOutcome::Lease(TurnLease {
                id: "L1".into(),
                token: "tok".into(),
                expires_at: "x".into(),
                bg_round: false,
                workdir_mark: false,
                harness: None,
                model: None,
                effort: None,
            })),
            ..Io::default()
        },
        Hooks::default(),
    );
    assert_eq!(deps(&mut io, &mut h).acquire_lease("m1"), LeaseState::Ready);
    assert_eq!(h.events, ["lease m1 L1"]);
}

struct ErrLink;
impl RunnerLink for &ErrLink {
    fn request(&self, _req: LinkRequest) -> RunnerLinkResponse {
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status: 500,
            body: r#"{"error":{"code":"boom","message":"SECRET_BODY_TEXT sk-live-aaaaaaaaaaaaaaaaaaaaaaaa"}}"#
                .into(),
        }
    }
}

/// security: 턴 임대 REST 오류의 응답 원문은 로그·상태 어디에도 실리지 않는다(상태·접힌 코드만).
#[test]
fn lease_rest_error_body_never_leaks() {
    let link = ErrLink;
    let rest = HarkroomRestClient::new(&link);
    let mcp = HarkroomMcpClient::new(&link, "t");
    let lines: RefCell<Vec<String>> = RefCell::default();
    let log = |l: &str| lines.borrow_mut().push(l.to_string());
    let io = LinkIo {
        built_model: None,
        mcp: &mcp,
        rest: &rest,
        claim_holder: None,
        thread_key: None,
        harness: None,
        log: &log,
    };
    let mut h = Hooks::default();
    let st = {
        let mut d = MentionDeps::new(
            io,
            &mut h,
            "c1".into(),
            None,
            "m1".into(),
            Box::new(|_, _| vec![None]),
        );
        d.acquire_lease("m1")
    };
    assert_eq!(st, LeaseState::Unreachable);
    let all = lines.borrow().join("\n");
    assert!(
        !all.contains("SECRET_BODY_TEXT") && !all.contains("sk-live"),
        "{all}"
    );
    assert!(h.events.is_empty());
}

struct WorkLink(std::sync::Mutex<Vec<(String, Option<String>)>>);
impl RunnerLink for &WorkLink {
    fn request(&self, req: LinkRequest) -> RunnerLinkResponse {
        let (path, body) = match &req {
            LinkRequest::Http { path, body, .. } => (path.clone(), body.clone()),
            _ => (String::new(), None),
        };
        let answer = if path == "/agent/turn-slots" {
            r#"{"max":4,"inUse":1,"work":{"workId":"w1","attempts":3}}"#
        } else {
            r#"{"leaseId":"L1","token":"example-token","expiresAt":"2026-01-01T00:00:00.000Z"}"#
        };
        self.0.lock().unwrap().push((path, body));
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status: 200,
            body: answer.into(),
        }
    }
}

/// I2d — 턴 칸을 받을 때 넘겨받은 쥔 줄은 **그 스레드 키의** 임대 발급에만 실린다.
#[test]
fn lease_request_carries_the_work_handed_with_the_slot_of_that_thread() {
    let link = WorkLink(std::sync::Mutex::default());
    let rest = HarkroomRestClient::new(&link);
    let mcp = HarkroomMcpClient::new(&link, "t");
    let log = |_: &str| {};
    rest.acquire_turn_slot("c1/t1", None);
    let lease_body = |key: Option<&str>| {
        let mut io = LinkIo {
            built_model: None,
            mcp: &mcp,
            rest: &rest,
            claim_holder: None,
            thread_key: key,
            harness: Some(crate::adapter::AgentHarness::ClaudeCode),
            log: &log,
        };
        io.issue_lease("m1");
        let seen = link.0.lock().unwrap();
        let (path, body) = seen.last().unwrap();
        assert_eq!(path, "/agent/turn-leases");
        serde_json::from_str::<serde_json::Value>(body.as_deref().unwrap()).unwrap()
    };
    assert_eq!(
        lease_body(Some("c1/t1"))["work"],
        serde_json::json!({"workId": "w1", "attempts": 3})
    );
    assert!(lease_body(Some("c1/other")).get("work").is_none());
    assert!(lease_body(None).get("work").is_none());
    // TC0b — 멘션의 하네스가 임대 요청에 실린다(측정 `turn.harness`).
    assert_eq!(lease_body(None)["harness"], "claude-code");
}

/// 실행 파일 부재만 물러나기로 넘긴다 · 자리 놓기·감시 끝은 hooks 로.
#[test]
fn before_fail_and_release_hooks() {
    let (mut io, mut h) = (Io::default(), Hooks::default());
    {
        let mut d = deps(&mut io, &mut h);
        d.before_fail(&AttemptError::default(), "m1");
        d.before_fail(
            &AttemptError {
                executable_missing: true,
                ..AttemptError::default()
            },
            "m1",
        );
        d.release_slot("c:t");
        d.turn_ended("c:t", "m1");
        d.mark_read(&[7]).unwrap();
    }
    assert_eq!(h.events, ["executable_missing", "slot c:t", "ended c:t m1"]);
    assert_eq!(io.read, [vec![7]]);
}

/// 풀 한도 알림(R4): 서버가 고른 풀이 전부 한도였고 풀리는 때를 읽었을 때만 한 번 — 가장 이른 때로. 실패는 로그 한 줄뿐이다.
#[test]
fn pool_exhausted_reports_the_earliest_reset_once_and_only_logs_a_failure() {
    use crate::account_failover::FailureOf;
    let q = |name: &str, at: Option<&str>| AccountFailure {
        account: Some(name.into()),
        kind: AccountFailureKind::Quota,
        resets_at: at.map(str::to_string),
    };
    let last = FailureOf {
        kind: AccountFailureKind::Quota,
        resets_at: Some("7pm (UTC)".into()),
    };
    // `now` 는 1970-01-01T00:00:01Z — 그날 3pm·7pm(UTC) 중 이른 쪽은 15시다.
    let trail = [
        q("a", Some("7pm (UTC)")),
        q("b", Some("3pm (UTC)")),
        q("c", None),
    ];
    let logs = |h: &Hooks| h.events.iter().filter(|e| e.starts_with("log ")).count();

    let (mut io, mut h) = (Io::default(), Hooks::default());
    io.pool = Some("team-a".into());
    assert!(
        deps(&mut io, &mut h).pool_exhausted(&trail, Some(&last), "m1"),
        "서버가 marked=true 면 true(H12-B″)"
    );
    assert_eq!(
        io.limits,
        vec![("m1".to_string(), 15 * 3_600_000, Some("team-a".to_string()))]
    );
    assert_eq!(logs(&h), 1);

    // 옛 서버(404) — 한 번만 부르고 로그 한 줄.
    let (mut io, mut h) = (Io::default(), Hooks::default());
    io.pool = Some("team-a".into());
    io.limit_fails = true;
    assert!(
        !deps(&mut io, &mut h).pool_exhausted(&trail, Some(&last), "m1"),
        "알리지 못했으면 false — 결말 그대로"
    );
    assert_eq!(io.limits.len(), 1);
    assert_eq!(logs(&h), 1);
    assert!(
        h.events.iter().any(|e| e.contains("http_404")),
        "{:?}",
        h.events
    );

    // H12-A — 서버가 고른 풀이 아니면(기기 로그인으로 돈 턴) 로컬로 한 번 알린다.
    let (mut io, mut h) = (Io::default(), Hooks::default());
    deps(&mut io, &mut h).pool_exhausted(&trail, Some(&last), "m1");
    assert_eq!(io.limits, vec![("m1".to_string(), 15 * 3_600_000, None)]);
    assert!(
        h.events.iter().any(|e| e.contains("로컬 한도")),
        "{:?}",
        h.events
    );

    // 풀리는 때를 모른다 — 부르지 않는다.
    let (mut io, mut h) = (Io::default(), Hooks::default());
    io.pool = Some("team-a".into());
    let unknown = FailureOf {
        kind: AccountFailureKind::Quota,
        resets_at: None,
    };
    assert!(!deps(&mut io, &mut h).pool_exhausted(&[], Some(&unknown), "m1"));
    assert!(io.limits.is_empty());
    assert_eq!(logs(&h), 1, "못 읽은 사실은 로그 한 줄");
    assert!(
        h.events.iter().any(|e| e.contains("풀림 시각 못 읽음")),
        "{:?}",
        h.events
    );

    // 한도가 아닌 결말 — 알리지도, 로그를 남기지도 않는다.
    let (mut io, mut h) = (Io::default(), Hooks::default());
    let other = FailureOf {
        kind: AccountFailureKind::Credential,
        resets_at: None,
    };
    assert!(!deps(&mut io, &mut h).pool_exhausted(&[], Some(&other), "m1"));
    assert!(io.limits.is_empty());
    assert_eq!(logs(&h), 0);
}

/// codex 한도 턴의 기록 한 장에서 서버에 보내는 알림까지 — 다 쓴 창이 없고 문장에만 때가 있는 2026-12-30 실측 꼴.
#[test]
fn codex_limit_sentence_in_the_rollout_reaches_the_server_notice() {
    use crate::account_failover::AccountFailureClass;
    use crate::adapter::AgentHarness;
    let rollout = [
        r#"{"type":"event_msg","timestamp":"2026-12-30T13:41:16.000Z","payload":{"type":"task_started"}}"#,
        r#"{"type":"event_msg","timestamp":"2026-12-30T13:41:27.000Z","payload":{"type":"task_complete","last_agent_message":null,"error":{"message":"You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at 11:04 PM.","codex_error_info":"usage_limit_exceeded"}}}"#,
    ]
    .join("\n");
    let e = crate::harness_records::codex_turn_error_in_zone(&rollout, 0, &|_| 9 * 3600).unwrap();
    let err = crate::turn_policy::AttemptError {
        marks: crate::turn_failure::FailureMarks {
            harness_turn_error: Some(e.into_harness(AgentHarness::Codex)),
            ..Default::default()
        },
        ..Default::default()
    };
    let last = err.account_failure().unwrap();
    assert_eq!(last.resets_at.as_deref(), Some("2026-12-30T14:05:00Z"));

    let (mut io, mut h) = (Io::default(), Hooks::default());
    io.pool = Some("team-a".into());
    assert!(deps(&mut io, &mut h).pool_exhausted(&[], Some(&last), "m1"));
    // 문장의 「11:04 PM」(KST)이 끝나는 때 — 14:05:00Z.
    assert_eq!(
        io.limits,
        vec![(
            "m1".to_string(),
            1_798_639_500_000,
            Some("team-a".to_string())
        )]
    );
}

fn lease_with(h: Option<crate::adapter::AgentHarness>) -> LeaseOutcome {
    LeaseOutcome::Lease(TurnLease {
        id: "L1".into(),
        token: "tok".into(),
        expires_at: "x".into(),
        bg_round: false,
        workdir_mark: false,
        harness: h,
        model: None,
        effort: None,
    })
}

/// X5c: 임대 하네스가 지은 하네스와 다르면 Rebuild(임대는 장부에 넣고) · 같거나 어느 한쪽을 모르면 Ready(지금 그대로).
#[test]
fn lease_harness_mismatch_asks_rebuild_else_ready() {
    use crate::adapter::AgentHarness::{ClaudeCode, Codex};
    for (built, leased, want) in [
        (Some(ClaudeCode), Some(Codex), LeaseState::Rebuild),
        (Some(Codex), Some(Codex), LeaseState::Ready),
        (Some(ClaudeCode), None, LeaseState::Ready),
        (None, Some(Codex), LeaseState::Ready),
    ] {
        let (mut io, mut h) = (
            Io {
                lease: Some(lease_with(leased)),
                built,
                ..Io::default()
            },
            Hooks::default(),
        );
        assert_eq!(deps(&mut io, &mut h).acquire_lease("m1"), want);
        assert_eq!(
            h.events[0], "lease m1 L1",
            "임대는 어느 경우든 장부에 넣는다"
        );
    }
}

/// H6: 임대가 실은 모델·effort 가 지은 것과 다르면 Rebuild · 같거나 임대에 칸이 없거나 지은 값을 모르면 Ready.
#[test]
fn lease_model_mismatch_asks_rebuild_else_ready() {
    use crate::adapter::AgentHarness::ClaudeCode;
    let bm = |m: Option<&str>, e: Option<&str>| {
        Some(BuiltModel {
            model: m.map(str::to_string),
            effort: e.map(str::to_string),
        })
    };
    let s = |v: Option<&str>| v.map(str::to_string);
    for (built, model, effort, want) in [
        (
            bm(Some("opus"), None),
            Some("sonnet"),
            None,
            LeaseState::Rebuild,
        ),
        (bm(None, None), Some("sonnet"), None, LeaseState::Rebuild),
        (
            bm(Some("opus"), Some("low")),
            None,
            Some("high"),
            LeaseState::Rebuild,
        ),
        (
            bm(Some("opus"), Some("high")),
            Some("opus"),
            Some("high"),
            LeaseState::Ready,
        ),
        (
            bm(Some("opus"), Some("high")),
            None,
            None,
            LeaseState::Ready,
        ),
        (None, Some("sonnet"), None, LeaseState::Ready),
    ] {
        let (mut io, mut h) = (
            Io {
                lease: Some(LeaseOutcome::Lease(TurnLease {
                    id: "L1".into(),
                    token: "tok".into(),
                    expires_at: "x".into(),
                    bg_round: false,
                    workdir_mark: false,
                    harness: Some(ClaudeCode),
                    model: s(model),
                    effort: s(effort),
                })),
                built: Some(ClaudeCode),
                built_model: built.clone(),
                ..Io::default()
            },
            Hooks::default(),
        );
        assert_eq!(
            deps(&mut io, &mut h).acquire_lease("m1"),
            want,
            "{built:?} {model:?} {effort:?}"
        );
    }
}

/// X5c: 장부에 쥔 임대(prior)도 같은 문지기를 지난다 — 다시 지은 뒤에는 같은 하네스라 Ready, 여전히 다르면 Rebuild.
/// Ready 가 아닌 앞 상태(LeaseUsed 등)는 하네스를 보지 않는다.
#[test]
fn prior_lease_passes_the_same_harness_gate() {
    use crate::adapter::AgentHarness::{ClaudeCode, Codex};
    for (prior, built, want) in [
        (
            (LeaseState::Ready, Some(Codex)),
            Some(Codex),
            LeaseState::Ready,
        ),
        (
            (LeaseState::Ready, Some(Codex)),
            Some(ClaudeCode),
            LeaseState::Rebuild,
        ),
        (
            (LeaseState::LeaseUsed, Some(Codex)),
            Some(ClaudeCode),
            LeaseState::LeaseUsed,
        ),
    ] {
        let (mut io, mut h) = (
            Io {
                built,
                ..Io::default()
            },
            Hooks {
                prior: Some(prior),
                ..Hooks::default()
            },
        );
        assert_eq!(deps(&mut io, &mut h).acquire_lease("m1"), want);
        assert!(io.lease.is_none(), "장부에 있으면 새로 받지 않는다");
    }
}

struct LeaseLink(&'static str);
impl RunnerLink for &LeaseLink {
    fn request(&self, _req: LinkRequest) -> RunnerLinkResponse {
        RunnerLinkResponse::HttpResponse {
            id: "x".into(),
            status: 200,
            body: self.0.into(),
        }
    }
}

/// X5c: 임대 답의 `lease.harness` 를 읽는다 · 칸이 없으면(옛 서버·off) `None` · 모르는 이름도 `None`(로그 한 줄).
#[test]
fn lease_answer_harness_is_parsed_or_none() {
    let lease = |body: &'static str| {
        let link = LeaseLink(body);
        let rest = HarkroomRestClient::new(&link);
        let lines: RefCell<Vec<String>> = RefCell::default();
        let out = rest.issue_turn_lease(
            "m1",
            &|l| lines.borrow_mut().push(l.into()),
            None,
            None,
            None,
        );
        let LeaseOutcome::Lease(l) = out else {
            panic!("임대를 받아야 한다")
        };
        (l.harness, lines.into_inner())
    };
    let (h, _) = lease(r#"{"lease":{"id":"L","token":"t","expiresAt":"x","harness":"codex"}}"#);
    assert_eq!(h, Some(crate::adapter::AgentHarness::Codex));
    let (h, logs) = lease(r#"{"lease":{"id":"L","token":"t","expiresAt":"x"}}"#);
    assert_eq!(h, None);
    assert!(logs.is_empty());
    let (h, logs) = lease(r#"{"lease":{"id":"L","token":"t","expiresAt":"x","harness":"nope"}}"#);
    assert_eq!(h, None);
    assert!(logs.iter().any(|l| l.contains("임대 하네스를 모른다")));
}

/// 429 대기 알림은 진행 글로 나간다 — 실패 글이면 서버가 넘겨받은 일을 닫는다.
#[test]
fn waiting_posts_progress_not_a_failure() {
    let (mut io, mut h) = (Io::default(), Hooks::default());
    deps(&mut io, &mut h)
        .waiting(&FailBody::Retry {
            tried: 1,
            reason: Some("429".into()),
        })
        .unwrap();
    assert!(io.fails.is_empty());
    let (channel, body, anchor) = &io.progress[0];
    assert_eq!((channel.as_str(), anchor.as_deref()), ("c1", Some("root")));
    assert!(body.contains("다시 시도합니다"), "{body}");
}

/// 받아 둔 임대가 만료된 재시도 — 다시 쓰지 않고 처음과 같은 발급 길로 새로 청한다. 살아 있으면 청하지 않는다.
#[test]
fn an_expired_booked_lease_is_asked_again_before_the_retry() {
    #[derive(Default)]
    struct Op {
        ended: RefCell<Vec<String>>,
    }
    impl crate::mention_hooks::LeaseHandoff for Op {
        fn lease(&self, _: &str, _: &str, _: &str, _: &str, _: bool) {}
        fn lease_ended(&self, cause: &str) {
            self.ended.borrow_mut().push(cause.into());
        }
        fn heartbeat(&self, _: &str) {}
    }
    struct Quiet;
    impl crate::mention_hooks::SchedulerHooks for Quiet {
        fn notice_fenced(&mut self, _: &str) {}
        fn turn_outcome(&mut self, _: bool) {}
        fn stop_requested(&mut self, _: &str) {}
        fn executable_missing(&mut self) {}
        fn release_slot(&mut self, _: &str) {}
        fn turn_ended(&mut self, _: &str, _: &str) {}
    }
    let lease = |id: &str| TurnLease {
        id: id.into(),
        token: "t".into(),
        expires_at: "x".into(),
        bg_round: false,
        workdir_mark: false,
        harness: None,
        model: None,
        effort: None,
    };
    for (expired, answer, want, issued) in [
        (false, None, LeaseState::Ready, 0),
        (
            true,
            Some(LeaseOutcome::Lease(lease("l2"))),
            LeaseState::Ready,
            1,
        ),
        (
            true,
            Some(LeaseOutcome::LeaseUsed),
            LeaseState::LeaseUsed,
            1,
        ),
        (true, Some(LeaseOutcome::TooOld), LeaseState::Declined, 1),
        (true, Some(LeaseOutcome::None), LeaseState::Declined, 1),
        (
            true,
            Some(LeaseOutcome::Unreachable),
            LeaseState::Unreachable,
            1,
        ),
    ] {
        let label = format!("{expired} {answer:?}");
        let op = Op::default();
        let book = crate::mention_hooks::LeaseBook::default();
        let mut first = crate::mention_hooks::LinkHooks::new(&op, &book, Quiet, "k".into(), || 1);
        first.lease_issued("m1", lease("l1"));
        drop(first);
        let mut io = Io {
            lease: answer.clone(),
            expired,
            ..Io::default()
        };
        let hooks = crate::mention_hooks::LinkHooks::new(&op, &book, Quiet, "k".into(), || 1);
        let mut d = MentionDeps::new(
            &mut io,
            hooks,
            "c1".into(),
            None,
            "m1".into(),
            Box::new(|_, _| vec![None]),
        );
        assert_eq!(d.acquire_lease("m1"), want, "{label}");
        let why = d.hooks.no_lease_why("m1");
        drop(d);
        assert_eq!(io.issued, issued, "{label}");
        // 끝을 알리면 서버가 그 부름을 끝난 것으로 보고 다시 주지 않는다.
        assert!(op.ended.borrow().is_empty(), "{label}");
        let now = book.lease_id("m1");
        match (&answer, expired) {
            (_, false) => assert_eq!(now.as_deref(), Some("l1")),
            (Some(LeaseOutcome::Lease(_)), _) => assert_eq!(now.as_deref(), Some("l2")),
            (Some(LeaseOutcome::TooOld), _) => {
                assert_eq!((now, why), (None, NoLeaseWhy::CallTooOld))
            }
            _ => assert_eq!((now, why), (None, NoLeaseWhy::Expired), "{label}"),
        }
    }
}
