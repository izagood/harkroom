use super::*;
use crate::mention_scheduler::{
    GATE_REQUEUE_MAX, LEASE_LONG_RETRY_MS, LEASE_LONG_WAIT_MAX_MS, LEASE_RETRY_MS,
    LEASE_WAIT_MAX_MS,
};

#[derive(Default)]
struct Fake {
    now: u64,
    fails: Vec<FailNotice>,
    fail_err: bool,
    waits: Vec<FailBody>,
    read: Vec<Vec<i64>>,
    read_err: bool,
    lease_released: u32,
    fenced: u32,
    outcomes: Vec<bool>,
    stops: Vec<String>,
    logs: Vec<String>,
    /// 서버가 세는 이어진 모델 거절 수. `None` 이면 옛 서버·안 닿음.
    server: Option<u32>,
    rejects: Vec<bool>,
    why: Option<NoLeaseWhy>,
    unreachable_reports: u32,
    marks_unreachable: bool,
}

impl SettleDeps for Fake {
    fn now(&self) -> u64 {
        self.now
    }
    fn fail(&mut self, notice: &FailNotice) -> Result<(), String> {
        self.fails.push(notice.clone());
        if self.fail_err {
            Err("down".into())
        } else {
            Ok(())
        }
    }
    fn waiting(&mut self, body: &FailBody) -> Result<(), String> {
        self.waits.push(body.clone());
        Ok(())
    }
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        self.read.push(ids.to_vec());
        if self.read_err {
            Err("timeout".into())
        } else {
            Ok(())
        }
    }
    fn note_model_reject(&mut self, rejected: bool) -> Option<u32> {
        self.rejects.push(rejected);
        let n = self.server.as_mut()?;
        *n = if rejected { *n + 1 } else { 0 };
        Some(*n)
    }
    fn report_unreachable(&mut self) -> bool {
        self.unreachable_reports += 1;
        self.marks_unreachable
    }
    fn no_lease_why(&self) -> NoLeaseWhy {
        self.why.unwrap_or(NoLeaseWhy::Unknown)
    }
    fn release_lease(&mut self) {
        self.lease_released += 1;
    }
    fn notice_fenced(&mut self) {
        self.fenced += 1;
    }
    fn turn_outcome(&mut self, ok: bool) {
        self.outcomes.push(ok);
    }
    fn stop_requested(&mut self, at: &str) {
        self.stops.push(at.to_string());
    }
    fn log(&mut self, line: &str) {
        self.logs.push(line.to_string());
    }
}

fn started(group: &[i64]) -> (Ledger, u32) {
    let mut l = Ledger::new(&[], 0);
    let tried = l.start(group, "c:t");
    (l, tried)
}

fn other(text: &str) -> TurnEnd {
    TurnEnd::Other {
        err_text: text.into(),
        rate_limited: false,
    }
}

/// 429 는 실패 글 없이 진행 글 한 번으로 알리고 계속 다시 띄운다 — 실패 글은 넘겨받은 일을 닫는다. 뒤에 다른 까닭으로 실패하면
/// 그때는 실패 글이 한 번 선다.
#[test]
fn rate_limit_waits_with_one_progress_line_and_keeps_the_real_failure_notice() {
    let (mut l, _) = started(&[9]);
    let mut d = Fake::default();
    for tried in 1..=40 {
        d.now = u64::from(tried) * 1_000;
        let end = TurnEnd::Other {
            err_text: "API Error: Request rejected (429) · RPM limit reached".into(),
            rate_limited: true,
        };
        settle(&mut l, &mut d, 9, tried, end, false, true);
        assert!(d.fails.is_empty(), "{tried}번째");
        assert_eq!(d.waits.len(), 1, "{tried}번째");
        assert!(l.attempt(9).unwrap().not_before > d.now, "{tried}번째");
    }
    assert!(matches!(d.waits[0], FailBody::Retry { tried: 1, .. }));
    assert!(d.read.is_empty());
    assert_eq!(d.lease_released, 0);
    settle(&mut l, &mut d, 9, 41, other("boom"), false, false);
    settle(&mut l, &mut d, 9, 42, other("boom"), false, false);
    assert_eq!(d.fails.len(), 1);
}

fn busy() -> TurnEnd {
    TurnEnd::Other {
        err_text: "API Error: Request rejected (429)".into(),
        rate_limited: true,
    }
}

/// 429 로 몇 분을 쥐었으면 서버의 예약에 넘기고 접는다 — 서버가 받은 뒤에만 읽음·임대 놓기. 받지 않으면 둘 다 하지 않고 계속한다.
#[test]
fn a_long_rate_limit_is_handed_to_the_server_and_only_then_let_go() {
    let (mut l, _) = started(&[8, 9]);
    let mut d = Fake::default();
    l.began(9, 1_000);
    d.now = 1_000 + RATE_LIMIT_FOLD_MS - 1;
    settle(&mut l, &mut d, 9, 1, busy(), false, true);
    assert!(d.fails.is_empty());
    assert_eq!(d.waits.len(), 1);

    d.now = 1_000 + RATE_LIMIT_FOLD_MS;
    d.fail_err = true;
    settle(&mut l, &mut d, 9, 2, busy(), false, true);
    assert_eq!(d.fails[0].code, Some("rate_limited"));
    assert!(d.read.is_empty());
    assert_eq!(d.lease_released, 0);
    assert!(l.attempt(9).unwrap().not_before > d.now);

    d.fail_err = false;
    settle(&mut l, &mut d, 9, 3, busy(), false, true);
    assert_eq!(d.fails.len(), 2);
    assert_eq!(d.read, vec![vec![8, 9]]);
    assert_eq!(d.lease_released, 1);
    assert!(l.attempt(9).is_none());
    // 다음 부름은 처음부터 다시 잰다.
    assert_eq!(l.began(9, 5), 5);
}

/// 오래 일하다 429 로 끝난 턴은 첫 429 에서 넘긴다. 다른 까닭의 실패는 넘기지 않는다.
#[test]
fn a_turn_that_ran_long_hands_over_at_its_first_rate_limit() {
    let (mut l, _) = started(&[9]);
    let mut d = Fake::default();
    l.began(9, 0);
    d.now = 60 * 60_000;
    settle(&mut l, &mut d, 9, 1, other("boom"), false, false);
    assert_eq!(d.fails[0].code, None);
    assert!(d.read.is_empty());
    settle(&mut l, &mut d, 9, 2, busy(), false, true);
    assert_eq!(d.fails[1].code, Some("rate_limited"));
    assert!(d.waits.is_empty());
    assert_eq!(d.read, vec![vec![9]]);
}

#[test]
fn done_marks_bundle_read_settles_and_forwards_stop() {
    let (mut l, tried) = started(&[1, 2]);
    let mut d = Fake::default();
    settle(
        &mut l,
        &mut d,
        2,
        tried,
        TurnEnd::Done {
            stop_requested_at: Some("2026-11-12T06:00:00Z".into()),
        },
        false,
        false,
    );
    assert_eq!(d.read, vec![vec![1, 2]]);
    assert_eq!(d.outcomes, vec![true]);
    assert_eq!(d.lease_released, 1);
    assert_eq!(d.fenced, 0);
    assert_eq!(d.stops, vec!["2026-11-12T06:00:00Z".to_string()]);
    assert!(l.attempt(2).is_none());
    assert!(d.fails.is_empty());
}

#[test]
fn done_after_fence_keeps_read_and_leaves_marker() {
    let (mut l, tried) = started(&[5]);
    let mut d = Fake::default();
    settle(
        &mut l,
        &mut d,
        5,
        tried,
        TurnEnd::Done {
            stop_requested_at: None,
        },
        true,
        false,
    );
    assert_eq!(d.read, vec![vec![5]]);
    assert_eq!(d.fenced, 1);
}

#[test]
fn read_failure_goes_to_done_unread() {
    let (mut l, tried) = started(&[7]);
    let mut d = Fake {
        read_err: true,
        ..Fake::default()
    };
    settle(
        &mut l,
        &mut d,
        7,
        tried,
        TurnEnd::Done {
            stop_requested_at: None,
        },
        false,
        false,
    );
    assert_eq!(l.done_entries(), vec![7]);
}

/// 사람의 [중단] 은 임대를 잃은 턴에서도 「중단했다」 글 한 번·읽음·임대 놓기로 끝난다 — 임대 잃음 갈래(읽음 없음)로
/// 가면 넘겨받은 러너가 멈추라고 한 턴을 이어 돌린다. 통지가 실패해도 읽음 처리는 한다.
#[test]
fn canceled_reads_and_settles_even_when_fenced_or_notice_fails() {
    for (fenced, fail_err) in [(false, false), (true, false), (false, true)] {
        let (mut l, tried) = started(&[3]);
        let mut d = Fake {
            fail_err,
            ..Fake::default()
        };
        settle(&mut l, &mut d, 3, tried, TurnEnd::Canceled, fenced, false);
        if !fail_err {
            assert_eq!(d.fails.len(), 1);
            assert_eq!(d.fails[0].body, FailBody::Canceled);
            assert_eq!(d.fails[0].code, Some("canceled"));
        }
        assert_eq!(d.read, vec![vec![3]], "fenced={fenced}");
        assert_eq!((d.fenced, d.lease_released), (0, 1));
        assert!(l.attempt(3).is_none(), "재시도 회계가 없다");
        assert!(l.done_entries().is_empty(), "읽음 처리가 됐다");
    }
}

#[test]
fn fenced_failure_is_not_counted_read_or_noticed() {
    let (mut l, tried) = started(&[3]);
    let mut d = Fake::default();
    settle(&mut l, &mut d, 3, tried, other("boom"), true, true);
    assert!(d.read.is_empty());
    assert!(d.fails.is_empty());
    assert_eq!(d.fenced, 1);
    assert_eq!(d.lease_released, 1);
    assert_eq!(d.outcomes, vec![false]);
    let a = l.attempt(3).unwrap();
    assert_eq!((a.tried, a.not_before), (0, 0));
}

#[test]
fn retry_notice_once_and_never_give_up_by_count() {
    let (mut l, _) = started(&[9]);
    let mut d = Fake {
        now: 1_000,
        ..Fake::default()
    };
    settle(&mut l, &mut d, 9, 1, other("Bearer abc 실패"), false, false);
    assert_eq!(d.fails.len(), 1);
    assert_eq!(
        d.fails[0].body,
        FailBody::Retry {
            tried: 1,
            reason: Some("Bearer (가림) 실패".into())
        }
    );
    assert!(d.fails[0].retryable);
    assert!(d.read.is_empty());
    let a = l.attempt(9).unwrap();
    assert!(a.noticed && a.not_before > 1_000);
    // 두 번째 실패 — 통지는 다시 하지 않는다.
    settle(&mut l, &mut d, 9, 2, other("x"), false, false);
    assert_eq!(d.fails.len(), 1);
    // 옛 상한(3회)을 한참 넘어도 포기 통지·읽음 없이 백오프 뒤 다시 띄운다.
    for tried in 3..=50 {
        settle(&mut l, &mut d, 9, tried, other("x"), false, false);
    }
    assert_eq!(d.fails.len(), 1);
    assert!(d.read.is_empty());
    let a = l.attempt(9).unwrap();
    assert_eq!(a.tried, 50);
    assert!(a.not_before > 1_000);
}

#[test]
fn retry_notice_failure_still_counts() {
    let (mut l, _) = started(&[4]);
    let mut d = Fake {
        fail_err: true,
        ..Fake::default()
    };
    settle(&mut l, &mut d, 4, 1, other("x"), false, false);
    assert!(l.attempt(4).unwrap().noticed);
    assert!(d.logs.iter().any(|s| s.contains("재시도는 계속된다")));
}

#[test]
fn unrecoverable_failures_notice_read_and_release() {
    let cases = vec![
        (
            TurnEnd::Quota {
                resets_at: None,
                api_line: Some("rate".into()),
                marked: false,
            },
            true,
            None,
        ),
        (
            TurnEnd::SessionConflict {
                message: "dup".into(),
            },
            false,
            None,
        ),
        (
            TurnEnd::ProviderLane {
                code: "no_lease".into(),
                recallable: true,
            },
            true,
            Some("provider_lane"),
        ),
        (
            TurnEnd::ProviderLane {
                code: "bad_key".into(),
                recallable: false,
            },
            false,
            Some("provider_lane"),
        ),
        (
            TurnEnd::ThreadModelRejected {
                model: Some("m".into()),
                effort: None,
                api_error: "nope".into(),
            },
            false,
            Some("thread_model_rejected"),
        ),
        (
            TurnEnd::Stall {
                stall_ms: 600_000,
                screen: Some("idle".into()),
                screen_line: None,
            },
            true,
            None,
        ),
        (
            TurnEnd::Stall {
                stall_ms: 600_000,
                screen: Some("gate".into()),
                screen_line: None,
            },
            false,
            None,
        ),
    ];
    for (end, retryable, code) in cases {
        let (mut l, tried) = started(&[11]);
        let mut d = Fake {
            fail_err: true,
            ..Fake::default()
        };
        settle(&mut l, &mut d, 11, tried, end.clone(), false, false);
        assert_eq!(d.fails.len(), 1, "{end:?}");
        assert_eq!(d.fails[0].retryable, retryable, "{end:?}");
        assert_eq!(d.fails[0].code, code, "{end:?}");
        // 통지가 실패해도 읽음 처리는 계속된다.
        assert_eq!(d.read, vec![vec![11]], "{end:?}");
        assert_eq!(d.lease_released, 1, "{end:?}");
        assert!(l.attempt(11).is_none(), "{end:?}");
    }
}

#[test]
fn quota_logs_api_line_only_when_reset_unknown() {
    let (mut l, tried) = started(&[1]);
    let mut d = Fake::default();
    settle(
        &mut l,
        &mut d,
        1,
        tried,
        TurnEnd::Quota {
            resets_at: Some("15:00".into()),
            api_line: Some("secret-ish".into()),
            marked: false,
        },
        false,
        false,
    );
    assert!(!d.logs.iter().any(|s| s.contains("secret-ish")));
    assert_eq!(d.fails[0].reason.as_deref(), Some("15:00 에 풀린다"));
    // 시각으로 못 읽는 글자는 기다림을 싣지 않는다 — 지금처럼 닫히는 실패다.
    assert_eq!(
        d.fails[0].body,
        FailBody::Quota {
            resets_at: Some("15:00".into()),
            wait_until: None,
        }
    );
}

/// 하네스가 적은 풀리는 때(`7pm (UTC)`)는 시각(RFC 3339)으로 실린다 — 서버의 한도 대기가 읽는 값이다.
#[test]
fn quota_reset_text_becomes_wait_until() {
    let (mut l, tried) = started(&[1]);
    let mut d = Fake {
        now: 1_790_617_500_000, // 2026-09-28T17:45:00Z
        ..Fake::default()
    };
    settle(
        &mut l,
        &mut d,
        1,
        tried,
        TurnEnd::Quota {
            resets_at: Some("7pm (UTC)".into()),
            api_line: None,
            marked: false,
        },
        false,
        false,
    );
    assert_eq!(
        d.fails[0].body,
        FailBody::Quota {
            resets_at: Some("7pm (UTC)".into()),
            wait_until: Some("2026-09-28T19:00:00Z".into()),
        }
    );
    assert!(d.fails[0].retryable);
}

/// H12-B″ — 서버가 표지를 적었으면(`marked`) 실패 글·읽음 없이 임대만 놓고 한 번 다시 띄운다(시도로 세지 않는다).
/// 같은 항목의 두 번째 한도는 표지가 적혔어도 지금처럼 실패 글로 닫는다. 표지가 없으면 처음부터 실패 글이다.
#[test]
fn marked_quota_requeues_once_then_fails() {
    let q = |marked| TurnEnd::Quota {
        resets_at: Some("15:00".into()),
        api_line: None,
        marked,
    };
    let (mut l, tried) = started(&[3]);
    let mut d = Fake::default();
    settle(&mut l, &mut d, 3, tried, q(true), false, false);
    assert!(d.fails.is_empty(), "첫 한도는 실패 글이 없다");
    assert!(d.read.is_empty(), "읽음 처리하지 않는다 — 폴이 다시 내준다");
    assert_eq!(d.lease_released, 1, "임대를 놓아야 서버가 새 임대를 준다");
    assert_eq!(l.attempt(3).unwrap().tried, tried - 1, "시도로 세지 않는다");
    assert_eq!(
        l.attempt(3).unwrap().not_before,
        0,
        "바로 다시 띄울 수 있다"
    );
    assert!(d.logs.iter().any(|s| s.contains("한 번 다시 띄운다")));

    l.release(3, "c:t");
    let tried2 = l.start(&[3], "c:t");
    settle(&mut l, &mut d, 3, tried2, q(true), false, false);
    assert_eq!(d.fails.len(), 1, "두 번째 한도는 실패 글");
    assert!(matches!(d.fails[0].body, FailBody::Quota { .. }));
    assert_eq!(d.read, vec![vec![3]]);
    assert_eq!(d.lease_released, 2);
    assert!(l.attempt(3).is_none(), "결말로 회계를 지운다");

    // 결말 뒤 같은 항목이 다시 오면(새 부름) 1회가 다시 열린다 — 결말에서 지웠다.
    l.release(3, "c:t");
    let tried3 = l.start(&[3], "c:t");
    let mut d3 = Fake::default();
    settle(&mut l, &mut d3, 3, tried3, q(true), false, false);
    assert!(d3.fails.is_empty());

    // 표지가 없으면 지금처럼 실패 글.
    let (mut l, tried) = started(&[4]);
    let mut d = Fake::default();
    settle(&mut l, &mut d, 4, tried, q(false), false, false);
    assert_eq!(d.fails.len(), 1);
    assert_eq!(d.read, vec![vec![4]]);
}

/// 묶음 — 한도 다시 띄우기를 쓴 구성원이 대표가 되지 않아도 1회 상한을 물려받는다.
#[test]
fn bundled_quota_requeue_is_inherited() {
    let q = TurnEnd::Quota {
        resets_at: None,
        api_line: None,
        marked: true,
    };
    let (mut l, tried) = started(&[5]);
    let mut d = Fake::default();
    settle(&mut l, &mut d, 5, tried, q.clone(), false, false);
    assert!(d.fails.is_empty());
    l.release(5, "c:t");
    let tried2 = l.start(&[5, 6], "c:t");
    settle(&mut l, &mut d, 6, tried2, q, false, false);
    assert_eq!(d.fails.len(), 1, "대표(6)가 5 의 1회를 물려받아 실패 글");
}

fn unreachable() -> TurnEnd {
    TurnEnd::ProviderLane {
        code: "model_unreachable".into(),
        recallable: false,
    }
}

/// 서버가 받아 적었으면 실패 글 없이 임대를 놓고 바로 다시 청한다 — 한 부름에 한 번만.
#[test]
fn unreachable_model_hands_the_call_over_once_when_the_server_marked_it() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        marks_unreachable: true,
        ..Fake::default()
    };
    settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
    assert!(d.fails.is_empty() && d.read.is_empty());
    assert_eq!((d.unreachable_reports, d.lease_released), (1, 1));
    // 다시 받은 임대로도 닿지 못하면 임대를 쥔 채 조용히 기다렸다 본다.
    settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
    assert!(d.fails.is_empty());
    assert_eq!(d.lease_released, 1);
    assert!(l.attempt(2).unwrap().not_before > 100);
}

fn lane_rate_limited() -> TurnEnd {
    TurnEnd::ProviderLane {
        code: "rate_limited".into(),
        recallable: true,
    }
}

/// 키를 꺼내는 요청이 두 번 막힌 뒤 처음 닿지 못한 것이면 실패로 닫지 않고 서버에 알려 넘긴다.
#[test]
fn unreachable_after_two_rate_limits_is_still_reported_and_handed_over() {
    let (mut l, mut tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        marks_unreachable: true,
        ..Fake::default()
    };
    for _ in 0..2 {
        settle(&mut l, &mut d, 2, tried, lane_rate_limited(), false, false);
        l.release(2, "c:t");
        tried = l.start(&[2], "c:t");
    }
    assert_eq!(tried, 3);
    settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
    assert!(d.fails.is_empty() && d.read.is_empty());
    assert_eq!((d.unreachable_reports, d.lease_released), (1, 1));
}

/// 넘기지 못하는 서버면 같은 순서에서도 닿지 못한 횟수만으로 몫을 다 쓴 뒤에 알린다.
#[test]
fn rate_limits_do_not_use_up_the_unreachable_looks() {
    let (mut l, mut tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    let mut ends = vec![lane_rate_limited(), lane_rate_limited()];
    ends.extend((1..MODEL_UNREACHABLE_TRIES).map(|_| unreachable()));
    for end in ends {
        settle(&mut l, &mut d, 2, tried, end, false, false);
        assert!(d.fails.is_empty(), "{tried}");
        l.release(2, "c:t");
        tried = l.start(&[2], "c:t");
    }
    settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
    assert_eq!(d.fails.len(), 1);
    assert_eq!(d.fails[0].lane_code.as_deref(), Some("model_unreachable"));
    assert_eq!(l.unreachable_count(2), 0, "결말로 횟수를 지운다");
}

/// 구독 한도로 키에 넘어온 부름도 그 키의 서버에 닿지 못하면 한 번 더 넘긴다 — 두 1회는 따로다.
#[test]
fn a_call_moved_by_a_quota_can_still_leave_an_unreachable_key() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        marks_unreachable: true,
        ..Fake::default()
    };
    let quota = TurnEnd::Quota {
        resets_at: None,
        api_line: None,
        marked: true,
    };
    settle(&mut l, &mut d, 2, tried, quota, false, false);
    l.release(2, "c:t");
    let tried = l.start(&[2], "c:t");
    settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
    assert!(d.fails.is_empty());
    assert_eq!((d.unreachable_reports, d.lease_released), (1, 2));
}

/// 로그인이 없어 키로 넘어온 부름도 그 키의 서버에 닿지 못하면 한 번 더 넘긴다. 또 닿지 못하면 더 넘기지 않고 기기 문제로 닫는다.
#[test]
fn a_call_moved_by_a_missing_login_can_still_leave_an_unreachable_key_once() {
    let (mut l, mut tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        marks_unreachable: true,
        ..Fake::default()
    };
    let no_login = TurnEnd::LoginRefused {
        err_text: "로그인 없음".into(),
        marked: true,
    };
    for end in [no_login, unreachable()] {
        settle(&mut l, &mut d, 2, tried, end, false, false);
        assert!(d.fails.is_empty() && d.read.is_empty());
        l.release(2, "c:t");
        tried = l.start(&[2], "c:t");
    }
    assert_eq!((d.unreachable_reports, d.lease_released), (1, 2));
    for _ in 1..MODEL_UNREACHABLE_TRIES {
        settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
        assert!(d.fails.is_empty());
        assert_eq!(d.lease_released, 2, "닿지 못해 넘기기는 한 번뿐이다");
        l.release(2, "c:t");
        tried = l.start(&[2], "c:t");
    }
    settle(&mut l, &mut d, 2, tried, unreachable(), false, false);
    assert_eq!(d.fails.len(), 1);
    assert_eq!(d.fails[0].lane_code.as_deref(), Some("model_unreachable"));
}

/// 옛 서버(적지 않음)면 조용히 몇 번 더 보고, 그래도 안 되면 기기 문제라고 알린다 — 키를 확인하라고 하지 않는다.
#[test]
fn unreachable_model_fails_as_a_device_problem_after_a_few_looks() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    for t in tried..MODEL_UNREACHABLE_TRIES {
        settle(&mut l, &mut d, 2, t, unreachable(), false, false);
        assert!(d.fails.is_empty(), "{t}");
    }
    settle(
        &mut l,
        &mut d,
        2,
        MODEL_UNREACHABLE_TRIES,
        unreachable(),
        false,
        false,
    );
    let f = &d.fails[0];
    assert_eq!(f.lane_code.as_deref(), Some("model_unreachable"));
    assert!(f.what.contains("이 기기에서 모델 서버에 닿지 못해"));
    let body = crate::fail_text::fail_body_text(&f.body);
    assert!(body.contains("이 기기에서 모델 서버에 닿지 못해"), "{body}");
    assert!(!body.contains("비밀 허락"), "{body}");
}

#[test]
fn gate_requeue_uncounts_until_cap_then_reads() {
    let (mut l, _) = started(&[6]);
    let mut d = Fake::default();
    for i in 1..=GATE_REQUEUE_MAX {
        settle(
            &mut l,
            &mut d,
            6,
            1,
            TurnEnd::GateRequeue {
                why: "queued".into(),
                queued_config_dir: Some("/acct".into()),
            },
            false,
            false,
        );
        assert!(d.read.is_empty(), "requeue {i}");
        assert_eq!(l.attempt(6).unwrap().tried, 0);
        assert_eq!(l.gate_wait(6).unwrap().config_dir, "/acct");
    }
    settle(
        &mut l,
        &mut d,
        6,
        1,
        TurnEnd::GateRequeue {
            why: "passed".into(),
            queued_config_dir: Some("/acct".into()),
        },
        false,
        false,
    );
    assert_eq!(d.read, vec![vec![6]]);
    assert!(d.fails.is_empty());
    assert_eq!(d.lease_released, GATE_REQUEUE_MAX + 1);
}

#[test]
fn gate_passed_does_not_wait_on_marker() {
    let (mut l, _) = started(&[8]);
    let mut d = Fake::default();
    settle(
        &mut l,
        &mut d,
        8,
        1,
        TurnEnd::GateRequeue {
            why: "passed".into(),
            queued_config_dir: Some("/acct".into()),
        },
        false,
        false,
    );
    assert!(l.gate_wait(8).is_none());
}

#[test]
fn lease_gate_keeps_the_call_open_past_the_cap_and_fails_once_at_the_long_cap() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::LeaseUsed),
        LeaseGate::Deferred
    );
    let a = l.attempt(2).unwrap();
    assert_eq!((a.tried, a.not_before), (0, 100 + LEASE_RETRY_MS));
    assert!(d.fails.is_empty() && d.read.is_empty());
    // 짧은 상한을 지나도 닫지 않는다 — 기다린다는 글은 한 번이고, 그 뒤로는 드문드문 묻는다.
    wait_until(&mut l, &mut d, 100 + LEASE_WAIT_MAX_MS);
    assert!(d.fails.is_empty() && d.read.is_empty());
    assert_eq!(d.waits, vec![FailBody::LeaseWaiting]);
    assert_eq!(
        l.attempt(2).unwrap().not_before,
        d.now + LEASE_LONG_RETRY_MS
    );
    // 사이에 다른 기기가 돌다 멈춰 기다림이 새로 시작돼도 글은 늘지 않는다.
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, 1, LeaseState::HeldElsewhere),
        LeaseGate::Deferred
    );
    d.now += 60_000;
    let start = d.now;
    wait_until(&mut l, &mut d, start + 2 * LEASE_WAIT_MAX_MS);
    assert_eq!(d.waits.len(), 1);
    // 긴 상한에서 실패 글 하나로 닫는다.
    assert_eq!(
        wait_until(&mut l, &mut d, start + 2 * LEASE_LONG_WAIT_MAX_MS),
        LeaseGate::GaveUp
    );
    assert!(d.now >= start + LEASE_LONG_WAIT_MAX_MS);
    assert_eq!((d.waits.len(), d.fails.len()), (1, 1));
    assert_eq!(d.fails[0].body, FailBody::LeaseLost);
    assert!(d.fails[0].retryable);
    assert_eq!(d.read, vec![vec![2]]);
    assert_eq!(d.lease_released, 1);
}

/// 항목 2 를 `until` 까지 정해진 때마다 다시 묻는다(409). 닫히면 거기서 멈춘다.
fn wait_until(l: &mut Ledger, d: &mut Fake, until: u64) -> LeaseGate {
    loop {
        let g = lease_gate(l, d, 2, 1, LeaseState::LeaseUsed);
        if g != LeaseGate::Deferred || d.now >= until {
            return g;
        }
        d.now = l.attempt(2).unwrap().not_before;
    }
}

/// 오래 기다린 부름도 임대가 풀리면 돈다.
#[test]
fn a_call_waiting_past_the_cap_still_runs_when_the_lease_comes() {
    let (mut l, _) = started(&[2]);
    let mut d = Fake::default();
    wait_until(&mut l, &mut d, 3 * LEASE_WAIT_MAX_MS);
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, 1, LeaseState::Ready),
        LeaseGate::Run
    );
    assert!(d.fails.is_empty() && d.read.is_empty());
}

/// V10c — 다른 기기가 돌리는 동안은 8분을 넘겨도 실패 글이 없고, 그 기기가 멈춘 뒤에야 상한 시계가 돈다.
#[test]
fn held_elsewhere_waits_quietly_and_does_not_run_the_clock() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake::default();
    let gate = |l: &mut Ledger, d: &mut Fake, now: u64, s| {
        d.now = now;
        lease_gate(l, d, 2, tried, s)
    };
    let far = 3 * LEASE_WAIT_MAX_MS;
    gate(&mut l, &mut d, 0, LeaseState::LeaseUsed);
    for now in [10, LEASE_WAIT_MAX_MS, far] {
        assert_eq!(
            gate(&mut l, &mut d, now, LeaseState::HeldElsewhere),
            LeaseGate::Deferred
        );
        let a = l.attempt(2).unwrap();
        assert_eq!(
            (a.tried, a.not_before),
            (0, now + crate::mention_scheduler::HELD_ELSEWHERE_RETRY_MS)
        );
    }
    assert_eq!(
        gate(&mut l, &mut d, far + 1, LeaseState::LeaseUsed),
        LeaseGate::Deferred,
        "시계는 여기서 새로 돈다"
    );
    assert!(d.fails.is_empty() && d.read.is_empty());
    assert_eq!(
        wait_until(&mut l, &mut d, far + 2 * LEASE_LONG_WAIT_MAX_MS),
        LeaseGate::GaveUp
    );
}

/// 자격 단계 기다림 — 8분을 넘겨도 실패 글이 없고 60초마다 다시 묻는다. 긴 상한을 넘으면 「임대 잃음」이 아닌 까닭 글 하나.
#[test]
fn tier_wait_outlasts_the_lease_cap_and_ends_with_its_own_notice() {
    use crate::mention_scheduler::{TIER_WAIT_MAX_MS, TIER_WAIT_RETRY_MS};
    let (mut l, tried) = started(&[2]);
    let mut d = Fake::default();
    let gate = |l: &mut Ledger, d: &mut Fake, now: u64, s| {
        d.now = now;
        lease_gate(l, d, 2, tried, s)
    };
    // 앞서 돌던 8분 시계는 기다림으로 바뀌는 순간 지워진다.
    gate(&mut l, &mut d, 0, LeaseState::LeaseUsed);
    for now in [
        10,
        LEASE_WAIT_MAX_MS,
        3 * LEASE_WAIT_MAX_MS,
        10 + TIER_WAIT_MAX_MS - 1,
    ] {
        assert_eq!(
            gate(&mut l, &mut d, now, LeaseState::TierWait),
            LeaseGate::Deferred
        );
        let a = l.attempt(2).unwrap();
        assert_eq!((a.tried, a.not_before), (0, now + TIER_WAIT_RETRY_MS));
    }
    assert!(d.fails.is_empty() && d.read.is_empty());
    assert!(!l.quiet(), "기다리는 항목이 있으면 러너는 끝나지 않는다");
    assert_eq!(
        gate(&mut l, &mut d, 10 + TIER_WAIT_MAX_MS, LeaseState::TierWait),
        LeaseGate::GaveUp
    );
    assert_eq!(d.fails.len(), 1);
    assert_eq!(d.fails[0].body, FailBody::TierWaitCap);
    assert!(d.fails[0].retryable);
    assert_eq!(d.read, vec![vec![2]]);
    assert_eq!(d.lease_released, 1);
}

/// 기다리다 임대가 오면 시계가 지워진다 — 다음 기다림은 처음부터 센다.
#[test]
fn tier_wait_clock_resets_once_a_lease_arrives() {
    use crate::mention_scheduler::TIER_WAIT_MAX_MS;
    let (mut l, tried) = started(&[2]);
    let mut d = Fake::default();
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::TierWait),
        LeaseGate::Deferred
    );
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Ready),
        LeaseGate::Run
    );
    d.now = TIER_WAIT_MAX_MS + 5;
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::TierWait),
        LeaseGate::Deferred
    );
    assert!(d.fails.is_empty());
}

#[test]
fn lease_gate_unreachable_runs_after_cap() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake::default();
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Unreachable),
        LeaseGate::Deferred
    );
    while d.now < LEASE_WAIT_MAX_MS - LEASE_RETRY_MS {
        d.now += LEASE_RETRY_MS;
        assert_eq!(
            lease_gate(&mut l, &mut d, 2, 1, LeaseState::Unreachable),
            LeaseGate::Deferred
        );
    }
    d.now = LEASE_WAIT_MAX_MS;
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, 1, LeaseState::Unreachable),
        LeaseGate::Run
    );
    assert!(d.fails.is_empty());
    for s in [LeaseState::Ready, LeaseState::Declined] {
        assert_eq!(lease_gate(&mut l, &mut d, 2, 1, s), LeaseGate::Run);
    }
}

/// 작업 폴더 보호(`workspace_protected`)는 키·주소가 아니라 폴더를 가리킨다 — 다시 불러도 같은 자리라 retryable 이 아니다. 경로는 싣지 않는다.
#[test]
fn workspace_protected_points_to_folder_not_key_settings() {
    let (mut l, tried) = started(&[11]);
    let mut d = Fake::default();
    let end = TurnEnd::ProviderLane {
        code: "workspace_protected".into(),
        recallable: false,
    };
    settle(&mut l, &mut d, 11, tried, end, false, false);
    let f = &d.fails[0];
    assert!(!f.retryable);
    assert_eq!(f.lane_code.as_deref(), Some("workspace_protected"));
    assert!(f.what.contains("작업 폴더"), "{}", f.what);
    let reason = f.reason.as_deref().unwrap();
    assert!(reason.contains("키 설정은 고칠 것이 없다"), "{reason}");
    assert!(!f.what.contains("API 주소") && !reason.contains("API 주소"));
}

/// H6: 어긋남(Rebuild)의 앞 두 번은 놓지 않고 그 자리에서 다시 짓고(시도 수·장부 그대로), 그 뒤로는 15초씩 미룬다 · 맞으면 셈을 지운다.
#[test]
fn lease_gate_rebuild_is_fast_then_slow() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    let before = l.attempt(2).unwrap();
    for _ in 0..crate::mention_ledger::REBUILD_FAST_MAX {
        assert_eq!(
            lease_gate(&mut l, &mut d, 2, tried, LeaseState::Rebuild),
            LeaseGate::Rebuild
        );
        assert_eq!(l.attempt(2), Some(before));
        assert_eq!(l.holding_entries(), vec![2]);
    }
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Rebuild),
        LeaseGate::Deferred
    );
    assert_eq!(
        l.attempt(2).unwrap().not_before,
        100 + crate::mention_scheduler::LEASE_RETRY_MS
    );
    // 맞으면(Ready) 셈을 지운다 — 다음 어긋남은 다시 바로.
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Ready),
        LeaseGate::Run
    );
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Rebuild),
        LeaseGate::Rebuild
    );
    assert!(d.fails.is_empty());
}

/// X5c: 하네스 어긋남(Rebuild)은 조용히 다시 짓다가 상한이면 돌리지 않고 실패로 알린다.
#[test]
fn lease_gate_rebuild_defers_then_gives_up_without_running() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Rebuild),
        LeaseGate::Rebuild
    );
    assert!(d.fails.is_empty() && d.read.is_empty());
    d.now = 100 + LEASE_WAIT_MAX_MS;
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, 1, LeaseState::Rebuild),
        LeaseGate::GaveUp
    );
    assert_eq!(d.fails[0].body, FailBody::LeaseLost);
    assert!(d.fails[0].retryable);
    assert_eq!(d.read, vec![vec![2]]);
}

fn model_rejected() -> TurnEnd {
    TurnEnd::ModelRejected {
        api_error: "There's an issue with the selected model (example-model).".into(),
    }
}

/// 한 번 띄워 `end` 로 끝낸다.
fn run_once(l: &mut Ledger, d: &mut Fake, id: i64, end: TurnEnd) {
    let tried = l.start(&[id], "c:t");
    settle(l, d, id, tried, end, false, true);
    l.release(id, "c:t");
}

/// 모델 거절은 앞 두 번은 알림 없이 백오프로 다시 띄우고, 세 번째에 실패 글 하나로 닫는다.
#[test]
fn model_rejection_stops_at_the_third_in_a_row_with_one_notice() {
    let mut l = Ledger::new(&[], 0);
    let mut d = Fake::default();
    for n in 1..=2 {
        run_once(&mut l, &mut d, 9, model_rejected());
        assert!(d.fails.is_empty(), "{n}번째는 알리지 않는다");
        assert!(d.read.is_empty(), "{n}번째는 닫지 않는다");
        assert!(l.attempt(9).unwrap().not_before > 0, "백오프로 쉰다");
    }
    run_once(&mut l, &mut d, 9, model_rejected());
    assert_eq!(d.fails.len(), 1);
    assert!(matches!(d.fails[0].body, FailBody::ModelRejected { .. }));
    assert!(!d.fails[0].retryable);
    assert_eq!(d.read, vec![vec![9]], "읽음으로 닫아 폴이 다시 주지 않는다");
    assert_eq!(d.lease_released, 1);
    assert!(l.attempt(9).is_none());

    // 설정을 고친 뒤의 새 부름(새 항목)은 처음부터 센다.
    run_once(&mut l, &mut d, 10, model_rejected());
    assert_eq!(d.fails.len(), 1, "새 부름은 첫 시도다");
    assert!(l.attempt(10).is_some());
}

/// 러너가 다시 뜨거나 다른 기기가 이어받으면 장부는 비지만, 서버가 센 수를 이어 세 번째에 멈춘다.
#[test]
fn model_rejection_count_survives_a_new_runner_through_the_server() {
    let mut d = Fake {
        server: Some(0),
        ..Fake::default()
    };
    for _ in 0..2 {
        run_once(&mut Ledger::new(&[], 0), &mut d, 9, model_rejected());
    }
    assert!(d.fails.is_empty());
    run_once(&mut Ledger::new(&[], 0), &mut d, 9, model_rejected());
    assert_eq!(d.fails.len(), 1);
    assert_eq!(d.read, vec![vec![9]]);
}

/// 기다리면 풀리는 실패는 상한 없이 계속 다시 띄운다 — 알림은 지금처럼 한 번이다.
#[test]
fn transient_failures_keep_retrying_without_a_cap() {
    let mut l = Ledger::new(&[], 0);
    let mut d = Fake {
        server: Some(0),
        ..Fake::default()
    };
    for n in 1..=12 {
        run_once(&mut l, &mut d, 9, other("overloaded_error"));
        assert_eq!(l.attempt(9).unwrap().tried, n);
    }
    assert!(d.read.is_empty(), "닫지 않는다");
    assert_eq!(d.fails.len(), 1);
    assert!(matches!(d.fails[0].body, FailBody::Retry { .. }));
    assert_eq!(d.rejects, [false], "되돌리기는 첫 실패에 한 번만 보낸다");
}

/// 다른 실패가 끼면 이어진 것이 아니다 — 러너 안의 수와 서버의 수가 모두 처음으로 돌아간다. 그 실패의 알림은 그대로 나간다.
#[test]
fn another_failure_breaks_the_run_of_model_rejections() {
    for server in [None, Some(0)] {
        let mut l = Ledger::new(&[], 0);
        let mut d = Fake {
            server,
            ..Fake::default()
        };
        run_once(&mut l, &mut d, 9, model_rejected());
        run_once(&mut l, &mut d, 9, model_rejected());
        run_once(&mut l, &mut d, 9, other("overloaded_error"));
        assert_eq!(d.fails.len(), 1, "조용한 재시도가 이 알림을 먹지 않는다");
        run_once(&mut l, &mut d, 9, model_rejected());
        run_once(&mut l, &mut d, 9, model_rejected());
        assert!(d.read.is_empty(), "{server:?}");
        run_once(&mut l, &mut d, 9, model_rejected());
        assert_eq!(d.read, vec![vec![9]], "{server:?}");
        assert_eq!(d.rejects, [true, true, false, true, true, true]);
    }
}

/// 임대 없음은 아는 만큼만 말한다 — 오래된 부름은 제 코드로, 잃은 임대와 모르는 까닭은 `no_lease` 로.
#[test]
fn no_lease_names_the_reason_only_when_known() {
    for (why, code, says, never) in [
        (
            Some(NoLeaseWhy::CallTooOld),
            "call_too_old",
            "요청이 오래돼 실행하지 않았습니다",
            "오퍼레이터",
        ),
        (
            Some(NoLeaseWhy::Lost),
            "no_lease",
            "앞서 받은 허가를",
            "오래돼",
        ),
        (None, "no_lease", "까닭은 확인하지 못했습니다", "오래돼"),
    ] {
        let mut l = Ledger::new(&[], 0);
        let mut d = Fake {
            why,
            ..Fake::default()
        };
        run_once(
            &mut l,
            &mut d,
            9,
            TurnEnd::ProviderLane {
                code: "no_lease".into(),
                recallable: true,
            },
        );
        let n = &d.fails[0];
        assert!(n.retryable, "{why:?}");
        assert_eq!(
            (n.code, n.lane_code.as_deref()),
            (Some("provider_lane"), Some(code))
        );
        let text = crate::fail_text::fail_body_text(&n.body);
        assert!(text.contains(says), "{text}");
        assert!(!text.contains(never), "{text}");
        assert!(!text.contains("러너가 다시 뜨면서"), "{text}");
        let card = format!("{} {}", n.what, n.reason.as_deref().unwrap_or(""));
        assert!(!card.contains("임대"), "{card}");
        assert_eq!(d.read, vec![vec![9]]);
    }
}

/// 키 꺼내기가 몰려 막히면(`rate_limited`) 부름을 끝내지 않는다 — 읽음 처리·임대 놓기 없이 백오프 뒤 다시 띄우고, 오래 이어질 때만
/// 한 번 알린다.
#[test]
fn rate_limited_key_mount_keeps_the_call_and_retries() {
    use crate::fail_text::RATE_LIMITED_NOTICE_AT;
    let mut l = Ledger::new(&[], 0);
    let mut d = Fake::default();
    for n in 1..=RATE_LIMITED_NOTICE_AT + 5 {
        d.now = u64::from(n) * 1_000_000;
        run_once(
            &mut l,
            &mut d,
            9,
            TurnEnd::ProviderLane {
                code: "rate_limited".into(),
                recallable: false,
            },
        );
        assert!(d.read.is_empty(), "{n}번째도 부름을 닫지 않는다");
        assert_eq!(d.lease_released, 0, "{n}번째도 실행 허가를 쥔다");
        let wait = if n == 1 { 30_000 } else { 60_000 };
        assert_eq!(l.attempt(9).unwrap().not_before, d.now + wait, "{n}번째");
        let told = usize::from(n >= RATE_LIMITED_NOTICE_AT);
        assert_eq!(d.fails.len(), told, "{n}번째");
    }
    assert!(d.fails[0].retryable);
    let reason = d.fails[0].reason.as_deref().unwrap();
    assert!(reason.contains("설정은 고칠 것이 없다"), "{reason}");
}

/// 모델 회사의 429 는 횟수 상한 없이 같은 부름을 다시 띄운다 — 모델 거절로 세지 않고 닫지도 않는다.
#[test]
fn model_429_retries_the_same_call_without_a_cap() {
    let mut l = Ledger::new(&[], 0);
    let mut d = Fake::default();
    for n in 1..=40_u64 {
        d.now = n * 1_000_000;
        run_once(&mut l, &mut d, 9, other("API Error: 429 rate limited"));
        let wait = if n == 1 { 30_000 } else { 60_000 };
        assert_eq!(l.attempt(9).unwrap().not_before, d.now + wait, "{n}번째");
    }
    assert!(d.read.is_empty());
    assert_eq!(d.fails.len(), 1);
}

/// 만료 뒤 새 임대를 상한까지 못 받으면 「만료」라고 알린다 — 다른 까닭의 409 문구와 섞지 않는다.
#[test]
fn lease_gate_names_the_expiry_when_no_new_lease_came() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        why: Some(NoLeaseWhy::Expired),
        ..Fake::default()
    };
    lease_gate(&mut l, &mut d, 2, tried, LeaseState::LeaseUsed);
    assert!(d.fails.is_empty(), "상한 전에는 조용히 다시 묻는다");
    assert_eq!(
        wait_until(&mut l, &mut d, 2 * LEASE_LONG_WAIT_MAX_MS),
        LeaseGate::GaveUp
    );
    assert_eq!(d.fails[0].body, FailBody::LeaseExpired);
    assert!(d.fails[0].retryable);
}
