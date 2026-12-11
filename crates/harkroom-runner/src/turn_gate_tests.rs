use super::*;
use crate::turn_notice::GateAccountRank;

#[derive(Default)]
struct FakeIo {
    marks: u32,
    fails: Vec<GateFail>,
    /// `None` = 원장 없음(마지막 계정이 아님).
    ledger: Option<AttentionLedger>,
    reclaims: u32,
    can_watch: bool,
    arms: u32,
    attention: Vec<(String, GateRanks)>,
    logs: Vec<String>,
    /// 관문 통지가 세운 글의 id(서버 응답) — `None` 이면 id 를 모르거나 통지 실패.
    notice_id: Option<String>,
    /// 러너가 물러나는 중(s141 ①).
    draining: bool,
    awaiting_notes: u32,
    handovers: u32,
}

impl GateIo for FakeIo {
    fn mark_account_gate(&mut self) {
        self.marks += 1;
    }
    fn post_gate_fail(&mut self, fail: GateFail) -> Option<String> {
        self.fails.push(fail);
        self.notice_id.clone()
    }
    fn ledger_claim(&mut self, account_label: &str, session_key: &str) -> Option<bool> {
        self.ledger
            .as_mut()
            .map(|l| l.claim(account_label, session_key))
    }
    fn reclaim(&mut self, end: &mut EndState) {
        if end.reclaim() {
            self.reclaims += 1;
        }
    }
    fn can_watch_gate(&self) -> bool {
        self.can_watch
    }
    fn arm_gate_watch(&mut self) {
        self.arms += 1;
    }
    fn needs_attention(&mut self, screen: &str, ranks: GateRanks) {
        self.attention.push((screen.to_owned(), ranks));
    }
    fn log(&mut self, line: &str) {
        self.logs.push(line.to_owned());
    }
    fn draining(&self) -> bool {
        self.draining
    }
    fn note_awaiting_human(&mut self) {
        self.awaiting_notes += 1;
    }
    fn hand_over(&mut self, end: &mut EndState) {
        self.handovers += 1;
        self.reclaim(end);
    }
}

fn ctx() -> CallHumanCtx {
    CallHumanCtx {
        account_label: "pool-a-acct1".into(),
        ranks: GateRanks {
            pool: Some(2),
            account: GateAccountRank::Rank(1),
        },
        mention_id: "m1".into(),
        session_key: "s1".into(),
    }
}

fn live() -> EndState {
    EndState {
        has_controls: true,
        ..EndState::default()
    }
}

#[test]
fn ledger_claims_once_per_account_and_releases() {
    let mut l = AttentionLedger::default();
    assert!(l.claim("a", "s1"));
    assert!(!l.claim("a", "s2"));
    assert_eq!(l.holder("a"), Some("s1"));
    assert!(l.claim("b", "s3"));
    l.release("a");
    assert!(l.claim("a", "s4"));
}

#[test]
fn gate_kind_notices_once_and_never_touches_ledger() {
    let mut io = FakeIo {
        ledger: Some(AttentionLedger::default()),
        can_watch: true,
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "확인?",
        AttentionKind::Gate,
        &mut io,
    );
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "또 확인?",
        AttentionKind::Gate,
        &mut io,
    );
    assert!(end.awaiting_human);
    assert_eq!(io.marks, 0);
    assert_eq!(io.fails.len(), 1, "통지는 턴마다 한 번");
    let f = &io.fails[0];
    assert_eq!(f.code, None);
    assert_eq!(f.mention_id, None);
    assert_eq!(f.claude_account_rank, None);
    assert_eq!(gate.held, None);
    assert_eq!(io.arms, 0);
    assert_eq!(io.attention.len(), 2, "화면은 부를 때마다 앱으로");
    assert_eq!(io.ledger.as_ref().unwrap().holder("pool-a-acct1"), None);
}

#[test]
fn startup_claims_ledger_marks_and_arms_watch() {
    let mut io = FakeIo {
        ledger: Some(AttentionLedger::default()),
        can_watch: true,
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "온보딩",
        AttentionKind::Startup,
        &mut io,
    );
    assert_eq!(io.marks, 1);
    let f = &io.fails[0];
    assert_eq!(f.code, Some("account_gate"));
    assert_eq!(f.mention_id.as_deref(), Some("m1"));
    assert_eq!(
        (f.claude_pool_rank, f.claude_account_rank),
        (Some(2), Some(1))
    );
    assert_eq!(gate.held.as_deref(), Some("pool-a-acct1"));
    assert_eq!(io.arms, 1);
    assert_eq!(gate.requeue, None);
    assert_eq!(io.reclaims, 0);
    // 앱으로는 화면과 **순번**만 간다 — 원장 열쇠(계정 이름)는 싣지 않는다(칩 ③).
    assert_eq!(io.attention, vec![("온보딩".to_owned(), ctx().ranks)]);

    // 같은 턴이 다시 불러도 원장을 다시 잡지 않고 감시도 두 번 걸지 않는다.
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "온보딩",
        AttentionKind::Startup,
        &mut io,
    );
    assert_eq!(io.arms, 1);
    assert_eq!(io.fails.len(), 1);
    assert_eq!(gate.requeue, None);
}

#[test]
fn startup_on_held_account_notices_then_folds_queued() {
    let mut ledger = AttentionLedger::default();
    assert!(ledger.claim("pool-a-acct1", "other"));
    let mut io = FakeIo {
        ledger: Some(ledger),
        can_watch: true,
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "온보딩",
        AttentionKind::Startup,
        &mut io,
    );
    // 스레드에 남기는 것은 원장보다 앞이다 — 접히는 턴도 통지는 남긴다.
    assert_eq!(io.fails.len(), 1);
    assert_eq!(gate.requeue, Some(GateRequeueKind::Queued));
    assert_eq!(io.reclaims, 1);
    assert!(end.reclaimed);
    assert_eq!(gate.held, None);
    assert_eq!(io.arms, 0);
    assert!(io.attention.is_empty(), "접는 PTY 는 앱에 열지 않는다");
}

#[test]
fn startup_without_ledger_skips_ledger_and_watch() {
    let mut io = FakeIo {
        can_watch: true,
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "x",
        AttentionKind::Startup,
        &mut io,
    );
    assert_eq!(io.marks, 1);
    assert_eq!(io.fails.len(), 1);
    assert_eq!(gate.held, None);
    assert_eq!(io.arms, 0);
    assert_eq!(io.attention.len(), 1);
}

#[test]
fn startup_without_gate_query_holds_but_no_watch() {
    let mut io = FakeIo {
        ledger: Some(AttentionLedger::default()),
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "x",
        AttentionKind::Startup,
        &mut io,
    );
    assert_eq!(gate.held.as_deref(), Some("pool-a-acct1"));
    assert!(!gate.watch_armed);
    assert_eq!(io.arms, 0);
}

#[test]
fn notice_has_ranks_not_label_or_screen() {
    let mut io = FakeIo::default();
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "SECRET-SCREEN hrkp_abc",
        AttentionKind::Startup,
        &mut io,
    );
    let body = &io.fails[0].body;
    assert!(body.contains("풀 2 · 계정 1"));
    assert!(!body.contains("pool-a-acct1"));
    assert!(!body.contains("SECRET-SCREEN"));
}

#[test]
fn watch_tick_folds_passed_only_when_cleared_and_live() {
    let mut io = FakeIo::default();
    let mut gate = GateState {
        held: Some("pool-a-acct1".into()),
        watch_armed: true,
        ..GateState::default()
    };
    let mut end = live();
    assert!(!gate_watch_tick(&mut end, &mut gate, false, &mut io));
    assert_eq!(gate.requeue, None);
    assert!(gate_watch_tick(&mut end, &mut gate, true, &mut io));
    assert_eq!(gate.requeue, Some(GateRequeueKind::Passed));
    assert_eq!(io.reclaims, 1);
    // 이미 접기로 했으면 다시 접지 않는다.
    assert!(!gate_watch_tick(&mut end, &mut gate, true, &mut io));
    assert_eq!(io.reclaims, 1);
}

#[test]
fn watch_tick_ignores_spoken_or_exited_turn() {
    let mut io = FakeIo::default();
    let mut gate = GateState::default();
    let mut end = EndState {
        spoke: true,
        ..live()
    };
    assert!(!gate_due_and_tick(&mut end, &mut gate, &mut io));
    let mut end = EndState {
        exited: true,
        ..live()
    };
    assert!(!gate_due_and_tick(&mut end, &mut gate, &mut io));
    assert_eq!(gate.requeue, None);
    assert_eq!(io.reclaims, 0);
}

fn gate_due_and_tick(end: &mut EndState, gate: &mut GateState, io: &mut FakeIo) -> bool {
    assert!(!gate_watch_due(end, gate));
    gate_watch_tick(end, gate, true, io)
}

#[test]
fn settle_releases_once_and_disarms() {
    let mut gate = GateState {
        held: Some("a".into()),
        watch_armed: true,
        ..GateState::default()
    };
    assert_eq!(settle_gate(&mut gate).as_deref(), Some("a"));
    assert!(!gate.watch_armed);
    assert_eq!(settle_gate(&mut gate), None);
}

#[test]
fn debug_hides_account_label() {
    let mut l = AttentionLedger::default();
    l.claim("pool-a-acct1", "s");
    let gate = GateState {
        held: Some("pool-a-acct1".into()),
        ..GateState::default()
    };
    for s in [
        format!("{l:?}"),
        format!("{gate:?}"),
        format!("{:?}", ctx()),
    ] {
        assert!(!s.contains("pool-a-acct1"), "{s}");
    }
}

/// 주입 미확인(화면이 입력칸 그대로)은 확인 창이 보인 관문이 아니다 — 계정 표식·원장(하네스 접기)·감시를 건드리지 않고,
/// 통지는 `account_gate` 가 아닌 코드로, 「답하면 이어진다」 없이 나간다.
#[test]
fn unconfirmed_never_marks_or_folds_and_uses_its_own_code() {
    let mut ledger = AttentionLedger::default();
    // 같은 계정에서 이미 다른 턴이 사람을 기다린다 — 턴 시작 관문이었다면 이 턴은 접힌다.
    assert!(ledger.claim("pool-a-acct1", "other"));
    let mut io = FakeIo {
        ledger: Some(ledger),
        can_watch: true,
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "> 넣은 글",
        AttentionKind::Unconfirmed,
        &mut io,
    );
    assert!(end.awaiting_human);
    assert_eq!(io.marks, 0, "계정 표식을 세우지 않는다");
    assert_eq!(io.reclaims, 0, "하네스를 접지 않는다");
    assert_eq!((gate.requeue, gate.held.clone(), io.arms), (None, None, 0));
    assert_eq!(
        io.ledger.as_ref().unwrap().holder("pool-a-acct1"),
        Some("other")
    );
    let f = &io.fails[0];
    assert_eq!(f.code, Some("inject_unconfirmed"));
    assert_eq!(
        (
            f.mention_id.clone(),
            f.claude_pool_rank,
            f.claude_account_rank
        ),
        (None, None, None)
    );
    assert!(!f.body.contains("답하면"), "{}", f.body);
    assert!(!f.reason.contains("답하면"));
    assert!(f.body.ends_with("계정: 풀 2 · 계정 1)"), "{}", f.body);
    assert_eq!(io.attention.len(), 1, "화면은 앱으로 간다");
    assert!(io.logs[0].contains("unconfirmed"));
}

// ── 관문 해소 표시(2-c) — 실제 주입기(`PromptInjector`)의 할 일을 멘션 턴과 같은 자리로 흘려 본다 ──

use crate::pty_turn::{Action, InjectPrompt, PromptHooks, PromptInjector};

const READY: &[u8] = "❯\u{a0}".as_bytes();

#[derive(Default)]
struct NoHooks;

impl PromptHooks for NoHooks {
    fn wait_for_ready(&mut self) -> bool {
        false
    }
    fn wait_for_settled(&mut self, _ready: bool, _waited_ms: u64) {}
    fn gate_signal(&mut self) -> u64 {
        0
    }
    fn confirm_probe(&mut self) -> bool {
        false
    }
}

/// 멘션 턴(`mention_parts`)의 두 닫개와 같은 자리: 사람 부르기 → `call_human`, 주입 → `mark_gate_resolved`.
struct Turn {
    end: EndState,
    gate: GateState,
    io: FakeIo,
    reacts: Vec<(String, String)>,
    react_err: Option<String>,
    react_logs: Vec<String>,
}

impl Turn {
    fn new(notice_id: Option<&str>) -> Self {
        Turn {
            end: live(),
            gate: GateState::default(),
            io: FakeIo {
                notice_id: notice_id.map(str::to_string),
                ..FakeIo::default()
            },
            reacts: Vec::new(),
            react_err: None,
            react_logs: Vec::new(),
        }
    }
    fn apply(&mut self, acts: Vec<Action>) {
        for a in acts {
            match a {
                Action::Attention(screen, kind) => call_human(
                    &mut self.end,
                    &mut self.gate,
                    &ctx(),
                    &screen,
                    kind,
                    &mut self.io,
                ),
                Action::Injected => {
                    let (reacts, err, logs) = (
                        &mut self.reacts,
                        self.react_err.clone(),
                        &mut self.react_logs,
                    );
                    mark_gate_resolved(
                        &mut self.gate,
                        |id, emoji| {
                            reacts.push((id.to_owned(), emoji.to_owned()));
                            err.map_or(Ok(()), Err)
                        },
                        |l| logs.push(l.to_owned()),
                    );
                }
                _ => {}
            }
        }
    }
}

/// 실측 꼴 — 60초 안에 입력창이 안 보여 시작 관문을 부르고, 사람이 누르자 입력창이 서서 넣는다.
fn startup_gate_injector() -> PromptInjector {
    PromptInjector::new(InjectPrompt {
        text: "x".into(),
        attention: true,
        ready_timeout_ms: 1_000,
        ..InjectPrompt::default()
    })
}

fn tick(m: &mut PromptInjector, t: &mut Turn, from: u64, to: u64) {
    let mut h = NoHooks;
    for now in from..=to {
        let acts = m.on_tick(now, &mut h);
        t.apply(acts);
    }
}

/// claude 폴더 신뢰 물음 화면(실측 꼴).
const TRUST: &[u8] = " Accessing workspace:\r\n Quick safety check: Is this a project you created or one you trust?\r\n \u{276f} 1. Yes, I trust this folder\r\n   2. No, exit\r\n Enter to confirm \u{b7} Esc to cancel".as_bytes();

#[test]
fn startup_gate_resolved_by_injection_reacts_once() {
    let (mut m, mut t) = (startup_gate_injector(), Turn::new(Some("fail-1")));
    t.apply(m.on_data(10, TRUST, &mut NoHooks));
    tick(&mut m, &mut t, 11, 3_000);
    assert_eq!(t.io.fails.len(), 1, "시작 관문 통지 한 줄");
    // 신뢰 물음은 계정 관문이 아니라 폴더 신뢰 — 「계정 N」 순번·폴더 경로를 싣지 않고 「그 자리에서 이어진다」로 말한다.
    let f = &t.io.fails[0];
    assert_eq!(f.code, Some("folder_trust"));
    assert_eq!(f.mention_id.as_deref(), Some("m1"));
    assert_eq!((f.claude_pool_rank, f.claude_account_rank), (None, None));
    assert!(
        !f.body.contains("계정") && !f.body.contains('/'),
        "{}",
        f.body
    );
    assert!(f.body.contains("그 자리에서 이어집니다"));
    assert!(t.reacts.is_empty(), "풀리기 전엔 달지 않는다");
    // 사람이 지나 입력창이 다시 그려진다 → 넣는다 → 그 통지 줄에 ✅ 하나.
    let acts = m.on_data(3_100, READY, &mut NoHooks);
    t.apply(acts);
    tick(&mut m, &mut t, 3_101, 6_000);
    assert_eq!(
        t.reacts,
        vec![("fail-1".to_string(), GATE_RESOLVED_EMOJI.to_string())]
    );
    assert_eq!(GATE_RESOLVED_EMOJI, "✅");
    // 한 번 더 들어가도(같은 턴) 다시 달지 않는다.
    t.apply(vec![Action::Injected]);
    assert_eq!(t.reacts.len(), 1);
}

#[test]
fn startup_gate_never_resolved_has_no_reaction() {
    let (mut m, mut t) = (startup_gate_injector(), Turn::new(Some("fail-1")));
    tick(&mut m, &mut t, 0, 30_000);
    assert_eq!(t.io.fails.len(), 1);
    // 입력창이 끝내 안 선 채 턴이 끝난다 — 정리(settle)는 표시를 달지 않는다.
    let _ = settle_gate(&mut t.gate);
    assert!(t.reacts.is_empty());
}

#[test]
fn injection_without_gate_has_no_reaction() {
    let mut m = startup_gate_injector();
    let mut t = Turn::new(Some("fail-1"));
    let acts = m.on_data(0, READY, &mut NoHooks);
    t.apply(acts);
    tick(&mut m, &mut t, 1, 3_000);
    assert!(t.io.fails.is_empty());
    assert!(t.reacts.is_empty(), "관문이 없었으면 달 줄이 없다");
}

#[test]
fn unknown_notice_id_or_non_startup_gate_has_no_reaction() {
    // 통지 실패(id 모름) — 달 곳이 없다.
    let (mut m, mut t) = (startup_gate_injector(), Turn::new(None));
    tick(&mut m, &mut t, 0, 3_000);
    t.apply(m.on_data(3_100, READY, &mut NoHooks));
    tick(&mut m, &mut t, 3_101, 6_000);
    assert_eq!(t.io.fails.len(), 1);
    assert!(t.reacts.is_empty());
    // 턴 도중 권한 물음·주입 미확인은 프롬프트 주입으로 풀리는 관문이 아니다.
    for kind in [AttentionKind::Gate, AttentionKind::Unconfirmed] {
        let mut t = Turn::new(Some("fail-2"));
        t.apply(vec![Action::Attention("?".into(), kind), Action::Injected]);
        assert_eq!(t.io.fails.len(), 1);
        assert!(t.reacts.is_empty(), "{kind:?}");
    }
}

#[test]
fn reaction_failure_is_logged_not_raised() {
    let mut t = Turn::new(Some("fail-1"));
    t.react_err = Some("boom".into());
    t.apply(vec![
        Action::Attention("?".into(), AttentionKind::Startup),
        Action::Injected,
    ]);
    assert_eq!(t.reacts.len(), 1, "한 번 시도");
    assert_eq!(t.react_logs.len(), 1);
    assert!(t.react_logs[0].contains("boom"));
    assert!(t.end.awaiting_human, "턴 상태는 그대로");
}

/// 물음 없이 상한에 닿으면 느린 시작 — 통지 코드 `slow_start`, 계정 표식·원장·터미널 열기는 하지 않는다. 들어가면 ✅.
#[test]
fn slow_start_notice_without_marks_and_resolves() {
    let (mut m, mut t) = (startup_gate_injector(), Turn::new(Some("slow-1")));
    t.io.ledger = Some(AttentionLedger::default());
    t.io.can_watch = true;
    tick(&mut m, &mut t, 0, 3_000);
    assert_eq!(t.io.fails.len(), 1);
    let f = &t.io.fails[0];
    assert_eq!(f.code, Some("slow_start"));
    assert_eq!(
        (
            f.mention_id.as_deref(),
            f.claude_pool_rank,
            f.claude_account_rank
        ),
        (None, None, None)
    );
    assert!(!f.body.contains("계정"), "{}", f.body);
    assert_eq!((t.io.marks, t.io.arms, t.io.attention.len()), (0, 0, 0));
    assert!(t.gate.held.is_none());
    t.apply(m.on_data(3_100, READY, &mut NoHooks));
    tick(&mut m, &mut t, 3_101, 6_000);
    assert_eq!(t.reacts, vec![("slow-1".to_string(), "✅".to_string())]);
}

/// 느린 시작 통지 뒤에 물음이 뜨면 관문 통지를 한 번 더 남긴다 — ⏳ 로 두면 사람이 모른다. ✅ 는 새 통지에 단다.
#[test]
fn slow_start_then_question_upgrades_notice() {
    let (mut m, mut t) = (startup_gate_injector(), Turn::new(Some("n-1")));
    tick(&mut m, &mut t, 0, 1_500);
    assert_eq!(t.io.fails.len(), 1);
    t.io.notice_id = Some("n-2".into());
    t.apply(m.on_data(1_600, TRUST, &mut NoHooks));
    tick(&mut m, &mut t, 1_601, 5_000);
    let codes: Vec<_> = t.io.fails.iter().map(|f| f.code).collect();
    assert_eq!(codes, vec![Some("slow_start"), Some("folder_trust")]);
    assert_eq!(
        t.io.marks, 1,
        "물음이 보인 뒤에는 시작 관문처럼 표식을 세운다"
    );
    t.apply(m.on_data(5_100, READY, &mut NoHooks));
    tick(&mut m, &mut t, 5_101, 8_000);
    assert_eq!(t.reacts, vec![("n-2".to_string(), "✅".to_string())]);
}

// s141 ① — 물러나는 러너(앱 업데이트로 새 러너가 붙은 옛 러너)의 턴이 확인 물음에 걸리면: 통지·터미널 열기·원장 없이 넘긴다.
// 실물(12-11 10:10~10:39 KST): 새 러너가 붙자 옛 러너의 터미널 중계가 지워져 아무도 물음에 닿지 못했고 30분 무발화로 끝났다.
#[test]
fn draining_runner_hands_over_instead_of_calling_human() {
    for kind in [
        AttentionKind::Startup,
        AttentionKind::Gate,
        AttentionKind::Unconfirmed,
    ] {
        let mut io = FakeIo {
            ledger: Some(AttentionLedger::default()),
            can_watch: true,
            draining: true,
            ..FakeIo::default()
        };
        let (mut end, mut gate) = (live(), GateState::default());
        call_human(
            &mut end,
            &mut gate,
            &ctx(),
            "Do you want to proceed?",
            kind,
            &mut io,
        );
        assert_eq!(gate.requeue, Some(GateRequeueKind::Handover), "{kind:?}");
        assert_eq!(io.handovers, 1, "{kind:?}");
        assert_eq!(io.reclaims, 1, "{kind:?}");
        assert!(end.reclaimed && !end.awaiting_human, "{kind:?}");
        // 사람에게는 아무것도 가지 않는다 — 닿을 수 없는 터미널을 열라고 하지 않는다.
        assert!(io.fails.is_empty() && io.attention.is_empty(), "{kind:?}");
        assert_eq!(
            (io.marks, io.arms, io.awaiting_notes),
            (0, 0, 0),
            "{kind:?}"
        );
        assert!(gate.held.is_none(), "{kind:?}");
        assert!(
            io.logs.iter().any(|l| l.contains("넘겨받는 러너")),
            "{kind:?}"
        );
    }
}

#[test]
fn draining_runner_still_waits_on_slow_start() {
    let mut io = FakeIo {
        draining: true,
        ..FakeIo::default()
    };
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "",
        AttentionKind::StartupQuiet,
        &mut io,
    );
    // 느린 시작은 사람 할 일이 없다 — 넘기지 않고 지금처럼 통지만 남긴다.
    assert_eq!(io.handovers, 0);
    assert!(gate.requeue.is_none() && !end.reclaimed);
    assert_eq!(io.fails.len(), 1);
}

#[test]
fn live_runner_notes_awaiting_human_for_later_drain() {
    let mut io = FakeIo::default();
    let (mut end, mut gate) = (live(), GateState::default());
    call_human(
        &mut end,
        &mut gate,
        &ctx(),
        "Allow?",
        AttentionKind::Gate,
        &mut io,
    );
    // 물러나기 전이면 지금처럼 사람을 부르고, 나중에 물러나기가 시작되면 감시 루프가 넘길 수 있게 적어 둔다.
    assert_eq!(io.handovers, 0);
    assert_eq!(io.awaiting_notes, 1);
    assert_eq!(io.attention.len(), 1);
    assert!(end.awaiting_human && gate.requeue.is_none());
}
