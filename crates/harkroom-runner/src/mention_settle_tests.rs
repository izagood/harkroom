use super::*;
use crate::mention_scheduler::{GATE_REQUEUE_MAX, LEASE_RETRY_MS, LEASE_WAIT_MAX_MS};

#[derive(Default)]
struct Fake {
    now: u64,
    fails: Vec<FailNotice>,
    fail_err: bool,
    read: Vec<Vec<i64>>,
    read_err: bool,
    lease_released: u32,
    fenced: u32,
    outcomes: Vec<bool>,
    stops: Vec<String>,
    logs: Vec<String>,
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
    fn mark_read(&mut self, ids: &[i64]) -> Result<(), String> {
        self.read.push(ids.to_vec());
        if self.read_err {
            Err("timeout".into())
        } else {
            Ok(())
        }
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
    }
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
fn lease_gate_defers_quietly_then_fails_on_409() {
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
    d.now = 100 + LEASE_WAIT_MAX_MS;
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, 1, LeaseState::LeaseUsed),
        LeaseGate::GaveUp
    );
    assert_eq!(d.fails[0].body, FailBody::LeaseLost);
    assert!(d.fails[0].retryable);
    assert_eq!(d.read, vec![vec![2]]);
    assert_eq!(d.lease_released, 1);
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
        gate(
            &mut l,
            &mut d,
            far + 1 + LEASE_WAIT_MAX_MS,
            LeaseState::LeaseUsed
        ),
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

/// H6: 어긋남(Rebuild)의 앞 두 번은 바로 다시 띄울 수 있게(not_before = 지금) 두고, 그 뒤로는 15초씩 미룬다 · 맞으면 셈을 지운다.
#[test]
fn lease_gate_rebuild_is_fast_then_slow() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    for _ in 0..crate::mention_ledger::REBUILD_FAST_MAX {
        assert_eq!(
            lease_gate(&mut l, &mut d, 2, tried, LeaseState::Rebuild),
            LeaseGate::Deferred
        );
        assert_eq!(l.attempt(2).unwrap().not_before, 100);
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
        LeaseGate::Deferred
    );
    assert_eq!(l.attempt(2).unwrap().not_before, 100);
    assert!(d.fails.is_empty());
}

/// X5c: 하네스 어긋남(Rebuild)은 조용히 미뤘다가(다음 준비가 그 하네스로 다시 짓는다) 상한이면 돌리지 않고 실패로 알린다.
#[test]
fn lease_gate_rebuild_defers_then_gives_up_without_running() {
    let (mut l, tried) = started(&[2]);
    let mut d = Fake {
        now: 100,
        ..Fake::default()
    };
    assert_eq!(
        lease_gate(&mut l, &mut d, 2, tried, LeaseState::Rebuild),
        LeaseGate::Deferred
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
