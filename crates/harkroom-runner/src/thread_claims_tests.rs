//! [`ThreadClaims`] — 잡기·박동·잃음·놓기(정본 `threadClaims.ts`).
use std::collections::VecDeque;
use std::sync::atomic::AtomicU32;

use super::*;

#[derive(Default)]
struct Fake {
    /// 차례로 줄 답. 비면 `Held`.
    replies: Mutex<VecDeque<Result<ClaimOutcome, String>>>,
    claims: AtomicU32,
    releases: AtomicU32,
    /// 받은 작업 칸(잡기·박동은 `c:`, 놓기는 `r:`) — 되싣기 확인용.
    works: Mutex<Vec<String>>,
    /// 잡혔을 때 서버가 정한 작업으로 돌려줄 값.
    grant: Mutex<Option<String>>,
}

impl Fake {
    fn with(r: Vec<Result<ClaimOutcome, String>>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(r.into()),
            ..Self::default()
        })
    }
}

impl ClaimClient for Fake {
    fn claim(
        &self,
        _c: &str,
        _r: &str,
        _h: &str,
        _t: u64,
        scope: ClaimScope<'_>,
    ) -> Result<(ClaimOutcome, Option<String>), String> {
        self.claims.fetch_add(1, Ordering::SeqCst);
        lock(&self.works).push(format!(
            "c:{}:{}",
            scope.work_id.unwrap_or(""),
            scope.cause_message_id.unwrap_or("")
        ));
        let o = lock(&self.replies)
            .pop_front()
            .unwrap_or(Ok(ClaimOutcome::Held))?;
        let grant = matches!(o, ClaimOutcome::Held)
            .then(|| lock(&self.grant).clone())
            .flatten();
        Ok((o, grant))
    }
    fn release(&self, _c: &str, _r: &str, _h: &str, work: Option<&str>) -> Result<(), String> {
        self.releases.fetch_add(1, Ordering::SeqCst);
        lock(&self.works).push(format!("r:{}", work.unwrap_or("")));
        Ok(())
    }
}

fn claims(f: &Arc<Fake>) -> ThreadClaims<Fake> {
    ThreadClaims::with_timing(Arc::clone(f), "me".into(), 90, Duration::from_millis(5))
}

fn held(h: ClaimHold) -> Box<dyn ThreadClaimHandle> {
    match h {
        ClaimHold::Held(c) => c,
        _ => panic!("잡혀야 한다"),
    }
}

#[test]
fn one_per_thread_until_released() {
    let f = Fake::with(vec![]);
    let tc = claims(&f);
    let c = held(tc.hold("c", "t", None));
    assert!(
        matches!(tc.hold("c", "t", None), ClaimHold::Busy),
        "같은 스레드는 놓기 전까지 Busy"
    );
    // 다른 스레드는 따로 잡힌다(쥔 채로 둔다 — 떨구면 놓는다).
    let _u = held(tc.hold("c", "u", None));
    c.release();
    assert_eq!(f.releases.load(Ordering::SeqCst), 1);
    assert!(
        matches!(tc.hold("c", "t", None), ClaimHold::Held(_)),
        "놓은 뒤 다시 잡는다"
    );
}

#[test]
fn unconfirmed_or_taken_does_not_launch() {
    let f = Fake::with(vec![Err("link down".into()), Ok(ClaimOutcome::Taken)]);
    let tc = claims(&f);
    assert!(
        matches!(tc.hold("c", "t", None), ClaimHold::Busy),
        "확인 못 하면 띄우지 않는다"
    );
    assert!(
        matches!(tc.hold("c", "t", None), ClaimHold::Busy),
        "남이 쥐었다"
    );
    assert_eq!(tc.held_count(), 0, "쥔 것으로 남지 않는다");
}

#[test]
fn old_server_gives_a_claim_that_never_fences() {
    let f = Fake::with(vec![Ok(ClaimOutcome::Unsupported)]);
    let tc = claims(&f);
    let c = held(tc.hold("c", "t", None));
    assert!(!c.fenced());
    // 옛 서버여도 이 프로세스 안에서는 스레드당 하나 — 쥔 동안 같은 스레드는 `Busy`(서버는 묻지 않는다).
    assert_eq!(tc.held_count(), 1);
    assert!(matches!(tc.hold("c", "t", None), ClaimHold::Busy));
    c.release();
    assert_eq!(tc.held_count(), 0, "놓으면 지운다");
    let f2 = Fake::with(vec![Ok(ClaimOutcome::Unsupported)]);
    let tc2 = claims(&f2);
    drop(held(tc2.hold("c", "t", None)));
    assert_eq!(tc2.held_count(), 0, "떨어지면(Drop) 지운다");
}

/// 펜스: 박동이 `Taken` 을 받으면 잃음 표지가 서고 알림이 한 번, 박동은 멈춘다.
#[test]
fn heartbeat_taken_fences_once_and_stops() {
    let f = Fake::with(vec![
        Ok(ClaimOutcome::Held),
        Ok(ClaimOutcome::Held),
        Ok(ClaimOutcome::Taken),
    ]);
    let tc = claims(&f);
    let hits = Arc::new(AtomicU32::new(0));
    let h2 = Arc::clone(&hits);
    let c = held(tc.hold(
        "c",
        "t",
        Some(Arc::new(move || {
            h2.fetch_add(1, Ordering::SeqCst);
        })),
    ));
    let t = std::time::Instant::now();
    while !c.fenced() {
        assert!(t.elapsed() < Duration::from_secs(5), "잃음이 서야 한다");
        std::thread::sleep(Duration::from_millis(2));
    }
    let after = f.claims.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(f.claims.load(Ordering::SeqCst), after, "잃은 뒤 박동 없음");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "알림 한 번");
    assert!(c.fenced(), "다시 내려가지 않는다");
}

/// 판 거절(`Outdated`): 새 잡기는 `Busy` 이고 열쇠를 남기지 않아, 판이 올라가면 다음 폴에 잡힌다.
#[test]
fn outdated_refusal_is_busy_and_recovers() {
    let f = Fake::with(vec![Ok(ClaimOutcome::Outdated), Ok(ClaimOutcome::Outdated)]);
    let tc = claims(&f);
    assert!(matches!(tc.hold("c", "t", None), ClaimHold::Busy));
    assert_eq!(tc.held_count(), 0, "거절이면 열쇠를 남기지 않는다");
    assert!(matches!(tc.hold("c", "t", None), ClaimHold::Busy));
    assert_eq!(
        f.releases.load(Ordering::SeqCst),
        0,
        "쥔 적이 없어 놓지 않는다"
    );
    drop(held(tc.hold("c", "t", None)));
}

/// 박동이 판 거절(`Outdated`)을 받으면 `Taken` 처럼 잃음이다 — 알림 한 번, 박동은 멈춘다.
#[test]
fn heartbeat_outdated_fences_once_and_stops() {
    let f = Fake::with(vec![
        Ok(ClaimOutcome::Held),
        Ok(ClaimOutcome::Held),
        Ok(ClaimOutcome::Outdated),
    ]);
    let tc = claims(&f);
    let hits = Arc::new(AtomicU32::new(0));
    let h2 = Arc::clone(&hits);
    let c = held(tc.hold(
        "c",
        "t",
        Some(Arc::new(move || {
            h2.fetch_add(1, Ordering::SeqCst);
        })),
    ));
    let t = std::time::Instant::now();
    while !c.fenced() {
        assert!(t.elapsed() < Duration::from_secs(5), "잃음이 서야 한다");
        std::thread::sleep(Duration::from_millis(2));
    }
    let after = f.claims.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(f.claims.load(Ordering::SeqCst), after, "잃은 뒤 박동 없음");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "알림 한 번");
}

/// 일시 오류로는 잃지 않는다.
#[test]
fn transient_heartbeat_error_does_not_fence() {
    let f = Fake::with(vec![
        Ok(ClaimOutcome::Held),
        Err("503".into()),
        Err("503".into()),
    ]);
    let tc = claims(&f);
    let c = held(tc.hold("c", "t", None));
    // 고정 40ms 를 자지 않고 박동이 4번 넘게 갈 때까지 기다린다 — Windows 의 잠 단위(약 15ms)에서는 40ms 에 몇 번 못 간다.
    let t = std::time::Instant::now();
    while f.claims.load(Ordering::SeqCst) <= 3 {
        assert!(t.elapsed() < Duration::from_secs(5), "박동은 계속 민다");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!c.fenced());
}

/// 손잡이가 떨어지면(패닉 풀림 포함) 놓는다 — 박동도 멈춘다.
#[test]
fn dropping_the_handle_releases_and_stops_heartbeat() {
    let f = Fake::with(vec![]);
    let tc = claims(&f);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _c = held(tc.hold("c", "t", None));
        panic!("턴 도중 패닉");
    }));
    assert!(r.is_err());
    assert_eq!(f.releases.load(Ordering::SeqCst), 1, "패닉에도 놓는다");
    assert_eq!(tc.held_count(), 0);
    let after = f.claims.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(f.claims.load(Ordering::SeqCst), after, "놓은 뒤 박동 없음");
}

fn scope<'a>(work: Option<&'a str>, cause: Option<&'a str>) -> ClaimScope<'a> {
    ClaimScope {
        work_id: work,
        cause_message_id: cause,
    }
}

#[test]
fn work_claims_do_not_mix_with_whole_thread() {
    let f = Fake::with(vec![]);
    let tc = claims(&f);
    // 작업 하나를 쥐면 같은 스레드의 스레드 전체(`''`)는 Busy, 다른 작업은 따로 잡힌다.
    let a = held(tc.hold_scoped("c", "t", scope(Some("w1"), None), None));
    assert!(
        matches!(tc.hold("c", "t", None), ClaimHold::Busy),
        "작업을 쥔 채 스레드 전체는 Busy"
    );
    assert!(
        matches!(
            tc.hold_scoped("c", "t", scope(Some("w1"), None), None),
            ClaimHold::Busy
        ),
        "같은 작업은 놓기 전까지 Busy"
    );
    let b = held(tc.hold_scoped("c", "t", scope(Some("w2"), None), None));
    // 다른 스레드는 상관없다.
    let _u = held(tc.hold("c", "u", None));
    a.release();
    assert!(
        matches!(tc.hold("c", "t", None), ClaimHold::Busy),
        "작업 하나라도 남았으면 Busy"
    );
    b.release();
    let whole = held(tc.hold("c", "t", None));
    // 스레드 전체를 쥐면 어떤 작업도 Busy.
    assert!(matches!(
        tc.hold_scoped("c", "t", scope(Some("w3"), None), None),
        ClaimHold::Busy
    ));
    whole.release();
    let _w3 = held(tc.hold_scoped("c", "t", scope(Some("w3"), None), None));
}

#[test]
fn heartbeat_and_release_resend_granted_work() {
    let f = Fake::with(vec![]);
    *lock(&f.grant) = Some("srv".into());
    let tc = claims(&f);
    let c = held(tc.hold_scoped("c", "t", scope(None, Some("m1")), None));
    // 첫 잡기는 원인 글만 싣고, 박동·놓기는 서버가 준 작업을 되싣는다.
    while f.claims.load(Ordering::SeqCst) < 2 {
        std::thread::sleep(Duration::from_millis(2));
    }
    c.release();
    let works = lock(&f.works).clone();
    assert_eq!(works.first().map(String::as_str), Some("c::m1"));
    assert!(
        works[1..works.len() - 1].iter().all(|w| w == "c:srv:"),
        "{works:?}"
    );
    assert_eq!(works.last().map(String::as_str), Some("r:srv"));
}

#[test]
fn empty_scope_keeps_old_bodies() {
    let f = Fake::with(vec![]);
    let tc = claims(&f);
    let c = held(tc.hold("c", "t", None));
    c.release();
    let works = lock(&f.works).clone();
    assert!(works.iter().all(|w| w == "c::" || w == "r:"), "{works:?}");
}

#[test]
fn cause_claim_keys_by_the_granted_work_and_does_not_wait_on_other_works() {
    let f = Fake::with(vec![]);
    let tc = claims(&f);
    *lock(&f.grant) = Some("w1".into());
    let a = held(tc.hold_scoped("c", "t", scope(None, Some("m1")), None));
    assert_eq!(a.work(), Some("w1"));
    assert_eq!(tc.held_count(), 1);
    // w1 이 도는 중에도 다음 글은 서버에 물어 다른 작업으로 잡힌다(스레드 열쇠로 미리 막지 않는다).
    *lock(&f.grant) = Some("w2".into());
    let b = held(tc.hold_scoped("c", "t", scope(None, Some("m2")), None));
    assert_eq!(b.work(), Some("w2"));
    let releases = f.releases.load(Ordering::SeqCst);
    // 같은 작업으로 정해지면 그 행은 a 의 것이다 — 놓지 않고 Busy.
    *lock(&f.grant) = Some("w1".into());
    assert!(matches!(
        tc.hold_scoped("c", "t", scope(None, Some("m3")), None),
        ClaimHold::Busy
    ));
    assert_eq!(f.releases.load(Ordering::SeqCst), releases);
    // 못 정했으면(스레드 전체) 작업과 섞이니 방금 잡은 `''` 행만 놓고 Busy.
    *lock(&f.grant) = None;
    assert!(matches!(
        tc.hold_scoped("c", "t", scope(None, Some("m4")), None),
        ClaimHold::Busy
    ));
    assert_eq!(f.releases.load(Ordering::SeqCst), releases + 1);
    assert_eq!(lock(&f.works).last().map(String::as_str), Some("r:"));
    a.release();
    b.release();
    assert_eq!(tc.held_count(), 0);
    // 다 놓은 뒤 못 정한 글은 스레드 전체로 잡히고, 그동안 작업 글은 서버에 묻지도 않고 Busy.
    let whole = held(tc.hold_scoped("c", "t", scope(None, Some("m5")), None));
    assert_eq!(whole.work(), None);
    let asked = f.claims.load(Ordering::SeqCst);
    assert!(matches!(
        tc.hold_scoped("c", "t", scope(None, Some("m6")), None),
        ClaimHold::Busy
    ));
    assert_eq!(f.claims.load(Ordering::SeqCst), asked);
}

#[test]
fn cause_claim_refused_or_unconfirmed_holds_nothing() {
    let f = Fake::with(vec![Err("down".into()), Ok(ClaimOutcome::Taken)]);
    let tc = claims(&f);
    for _ in 0..2 {
        assert!(matches!(
            tc.hold_scoped("c", "t", scope(None, Some("m1")), None),
            ClaimHold::Busy
        ));
    }
    assert_eq!(tc.held_count(), 0);
    // 끝난 잡기는 `resolving` 에서 빠진다 — 다음은 다시 묻는다.
    let _c = held(tc.hold_scoped("c", "t", scope(None, Some("m1")), None));
}

#[test]
fn switch_defaults_off() {
    let f = Fake::with(vec![]);
    assert!(!claims(&f).work_key_on());
    assert!(claims(&f).with_work_key(true).work_key_on());
}
