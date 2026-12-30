//! [`LinkHooks`] — 턴 임대 토큰은 오퍼레이터 알림으로만 가고, 러너 수명 장부가 쥐며, 놓을 때 받은 cause 로 끝을 알린다.
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;

#[derive(Default)]
struct Operator {
    leased: RefCell<Vec<(String, String, String)>>,
    ended: RefCell<Vec<String>>,
}
impl LeaseHandoff for Operator {
    fn heartbeat(&self, _cause: &str) {}
    fn lease(&self, cause: &str, lease_id: &str, token: &str, _expires_at: &str, _bg: bool) {
        self.leased
            .borrow_mut()
            .push((cause.into(), lease_id.into(), token.into()));
    }
    fn lease_ended(&self, cause: &str) {
        self.ended.borrow_mut().push(cause.into());
    }
}

#[derive(Default)]
struct Sched {
    slots: Vec<String>,
    ended: Vec<(String, String)>,
    outcomes: Vec<bool>,
}
impl SchedulerHooks for Sched {
    fn notice_fenced(&mut self, _thread_key: &str) {}
    fn turn_outcome(&mut self, ok: bool) {
        self.outcomes.push(ok);
    }
    fn stop_requested(&mut self, _at: &str) {}
    fn executable_missing(&mut self) {}
    fn release_slot(&mut self, k: &str) {
        self.slots.push(k.into());
    }
    fn turn_ended(&mut self, k: &str, m: &str) {
        self.ended.push((k.into(), m.into()));
    }
}

#[test]
fn lease_goes_to_operator_and_release_ends_that_cause_once() {
    let op = Operator::default();
    let book = LeaseBook::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued(
        "men-1",
        TurnLease {
            id: "lease-1".into(),
            token: "tok-secret-value".into(),
            expires_at: "x".into(),
            bg_round: false,
            workdir_mark: false,
            harness: None,
            model: None,
            effort: None,
        },
    );
    assert_eq!(
        *op.leased.borrow(),
        vec![("men-1".into(), "lease-1".into(), "tok-secret-value".into())]
    );
    assert_eq!(h.cause.as_deref(), Some("men-1"), "쥐는 것은 cause 뿐");
    assert_eq!(book.get("men-1"), Some(Booked::Held));
    h.release_lease();
    h.release_lease();
    assert_eq!(
        *op.ended.borrow(),
        vec!["men-1".to_string()],
        "끝 알림은 한 번"
    );
    assert!(book.is_empty());
}

#[test]
fn scheduler_parts_are_delegated() {
    let op = Operator::default();
    let book = LeaseBook::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.release_slot("t");
    h.turn_ended("t", "m");
    h.turn_outcome(true);
    assert_eq!(h.scheduler.slots, vec!["t".to_string()]);
    assert_eq!(h.scheduler.ended, vec![("t".to_string(), "m".to_string())]);
    assert_eq!(h.scheduler.outcomes, vec![true]);
    assert!(op.ended.borrow().is_empty(), "임대가 없으면 끝 알림도 없다");
}

fn lease() -> TurnLease {
    TurnLease {
        id: "l".into(),
        token: "t".into(),
        expires_at: "x".into(),
        bg_round: false,
        workdir_mark: false,
        harness: None,
        model: None,
        effort: None,
    }
}

/// 정상 길에서 떨어지면 놓지 않는다(재시도 갈래 — 장부가 쥔다). 다음 호출은 장부의 답을 그대로 쓰고, 놓으면 한 번 끝을 알린다.
#[test]
fn normal_drop_keeps_lease_in_book_for_next_call() {
    let op = Operator::default();
    let book = LeaseBook::default();
    {
        let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
        assert_eq!(h.prior_lease("men-2"), None);
        h.lease_issued("men-2", lease());
    }
    assert!(op.ended.borrow().is_empty(), "정상 Drop 은 놓지 않는다");
    assert_eq!(book.get("men-2"), Some(Booked::Held));

    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    assert_eq!(
        h.prior_lease("men-2"),
        Some(LeaseState::Ready),
        "다시 청하지 않는다"
    );
    h.release_lease();
    drop(h);
    assert_eq!(*op.ended.borrow(), vec!["men-2".to_string()]);
    assert!(book.is_empty());
}

/// H6: 받은 임대의 하네스·모델·effort 를 장부가 쥐고, 다음 준비(`pick`)·문지기(`prior_pick`)가 같은 값을 본다. 없는 멘션은 빈 값.
#[test]
fn book_keeps_lease_pick_for_next_prepare() {
    let op = Operator::default();
    let book = LeaseBook::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued(
        "men-9",
        TurnLease {
            harness: Some(crate::adapter::AgentHarness::Codex),
            model: Some("gpt-5".into()),
            effort: Some("high".into()),
            ..lease()
        },
    );
    let want = crate::mention_hooks::LeasePick {
        harness: Some(crate::adapter::AgentHarness::Codex),
        model: Some("gpt-5".into()),
        effort: Some("high".into()),
    };
    assert_eq!(book.pick("men-9"), want);
    assert_eq!(h.prior_pick("men-9"), want);
    assert_eq!(book.harness("men-9"), want.harness);
    assert_eq!(book.pick("other"), Default::default());
    h.release_lease();
}

/// 패닉 풀림 중 떨어지면 한 번 놓는다(장부에서도 지운다).
#[test]
fn held_lease_is_ended_on_panic_drop_once() {
    let op = Operator::default();
    let book = LeaseBook::default();
    let r = catch_unwind(AssertUnwindSafe(|| {
        let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
        h.lease_issued("men-3", lease());
        panic!("시험 패닉");
    }));
    assert!(r.is_err());
    assert_eq!(*op.ended.borrow(), vec!["men-3".to_string()]);
    assert!(book.is_empty());
}

/// 거절은 적어 두고(재시도마다 다시 묻지 않는다) 놓을 때 끝을 알리지 않는다(받은 임대가 없다).
#[test]
fn declined_is_booked_and_release_sends_nothing() {
    let op = Operator::default();
    let book = LeaseBook::default();
    {
        let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
        h.lease_declined("men-4", false);
    }
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    assert_eq!(h.prior_lease("men-4"), Some(LeaseState::Declined));
    h.release_lease();
    assert!(op.ended.borrow().is_empty());
    assert!(book.is_empty());
}

fn lease_of(id: &str) -> TurnLease {
    TurnLease {
        id: id.into(),
        token: "tok".into(),
        expires_at: "x".into(),
        bg_round: false,
        workdir_mark: false,
        harness: None,
        model: None,
        effort: None,
    }
}

fn beating_book(
    count: Arc<std::sync::atomic::AtomicU32>,
    secrets_dir: Option<PathBuf>,
) -> LeaseBook {
    LeaseBook::with_life(LeaseLife {
        beat: Arc::new(move |_c: &str| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
        every: Duration::from_millis(5),
        secrets_dir,
    })
}

/// security C6 전 필수 ①: 박동은 받은 임대에 걸리고, 결말(놓기)에서 멈춘다.
#[test]
fn heartbeat_runs_while_held_and_stops_on_release() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let n = Arc::new(AtomicU32::new(0));
    let book = beating_book(n.clone(), None);
    let op = Operator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("m1", lease_of("l1"));
    std::thread::sleep(Duration::from_millis(60));
    assert!(n.load(Ordering::SeqCst) >= 2, "쥔 동안 박동");
    h.release_lease();
    let after = n.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(n.load(Ordering::SeqCst), after, "놓은 뒤에는 멈춘다");
    assert_eq!(*op.ended.borrow(), vec!["m1".to_string()]);
}

/// 거절된 멘션에는 박동을 걸지 않고 끝 알림도 없다.
#[test]
fn declined_has_no_heartbeat_and_no_end() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let n = Arc::new(AtomicU32::new(0));
    let book = beating_book(n.clone(), None);
    let op = Operator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_declined("m1", false);
    std::thread::sleep(Duration::from_millis(30));
    h.release_lease();
    assert_eq!(n.load(Ordering::SeqCst), 0);
    assert!(op.ended.borrow().is_empty());
}

/// 패닉 풀림에서도 박동이 멈춘다(가드).
#[test]
fn heartbeat_stops_on_panic_unwind() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let n = Arc::new(AtomicU32::new(0));
    let book = beating_book(n.clone(), None);
    let op = Operator::default();
    let r = catch_unwind(AssertUnwindSafe(|| {
        let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
        h.lease_issued("m1", lease_of("l1"));
        panic!("멘션 도중 패닉");
    }));
    assert!(r.is_err());
    let after = n.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(n.load(Ordering::SeqCst), after, "패닉 뒤 박동 없음");
    assert!(book.is_empty());
}

/// 끝 알림 때 기록을 읽는 오퍼레이터 — 그 순간 기록이 이미 가려졌는지 본다.
struct CheckingOperator {
    transcript: PathBuf,
    secret: String,
    masked_at_end: RefCell<Option<bool>>,
}
impl LeaseHandoff for CheckingOperator {
    fn heartbeat(&self, _cause: &str) {}
    fn lease(&self, _c: &str, _l: &str, _t: &str, _e: &str, _bg: bool) {}
    fn lease_ended(&self, _cause: &str) {
        let body = std::fs::read_to_string(&self.transcript).unwrap();
        *self.masked_at_end.borrow_mut() = Some(!body.contains(&self.secret));
    }
}

/// security C6 전 필수 ②(D7): 결말에서 이 멘션의 기록을 **가린 뒤** 끝을 알린다.
#[test]
fn records_are_scrubbed_before_the_end_notice() {
    let root = std::env::temp_dir().join(format!("hk-lease-d7-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let secret = "supersecretvalue-0123456789";
    let lease_dir = root.join("secrets").join("l1");
    std::fs::create_dir_all(&lease_dir).unwrap();
    std::fs::write(lease_dir.join("db-pass"), secret).unwrap();
    let transcript = root.join("t.jsonl");
    std::fs::write(&transcript, format!("{{\"echo\":\"{secret}\"}}\n")).unwrap();

    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let book = beating_book(n, Some(root.join("secrets")));
    let op = CheckingOperator {
        transcript: transcript.clone(),
        secret: secret.into(),
        masked_at_end: RefCell::new(None),
    };
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("m1", lease_of("l1"));
    book.note_transcript("m1", transcript.clone());
    h.release_lease();
    assert_eq!(
        *op.masked_at_end.borrow(),
        Some(true),
        "끝 알림 순간 이미 가려짐"
    );
    assert!(
        !std::fs::read_to_string(&transcript)
            .unwrap()
            .contains(secret)
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 시도가 쓴 바늘은 임대 폴더에 없는 값이어도 결말에서 한 번 더 가려진다(늦게 쓰인 줄).
#[test]
fn needles_noted_by_the_attempt_are_masked_at_the_end() {
    let root = std::env::temp_dir().join(format!("hk-lease-noted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("secrets").join("l1")).unwrap();
    let transcript = root.join("t.jsonl");
    std::fs::write(&transcript, "late opaque-value us-east-1").unwrap();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let book = beating_book(n, Some(root.join("secrets")));
    let op = CheckingOperator {
        transcript: transcript.clone(),
        secret: "opaque-value".into(),
        masked_at_end: RefCell::new(None),
    };
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("m1", lease_of("l1"));
    book.note_transcript("m1", transcript.clone());
    book.note_needles("m1", &["opaque-value".to_owned()]);
    h.release_lease();
    assert_eq!(*op.masked_at_end.borrow(), Some(true));
    assert_eq!(
        std::fs::read_to_string(&transcript).unwrap(),
        "late *** us-east-1"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// security: 결말 가리기는 폴더도 내려간다 — claude 곁 폴더(`<sessionId>/tool-results/…`)의 비밀이 결말에 가려진다.
#[test]
fn conclusion_scrub_walks_the_session_side_folder() {
    let root = std::env::temp_dir().join(format!("hk-lease-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let secret = "folder-secret-value-0123456789";
    let lease_dir = root.join("secrets").join("l1");
    std::fs::create_dir_all(&lease_dir).unwrap();
    std::fs::write(lease_dir.join("token"), secret).unwrap();
    let side = root.join("sess");
    std::fs::create_dir_all(side.join("tool-results")).unwrap();
    let out = side.join("tool-results").join("out.txt");
    std::fs::write(&out, format!("printed {secret}\n")).unwrap();

    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let book = beating_book(n, Some(root.join("secrets")));
    let op = Operator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("m1", lease_of("l1"));
    book.note_transcript("m1", side.clone());
    h.release_lease();
    assert!(
        !std::fs::read_to_string(&out).unwrap().contains(secret),
        "곁 폴더 안 파일도 가려졌다"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 결말 가리기는 러너 링크 비밀도 본다 — 장부의 값(값만 뽑은 출력)과 이름표가 붙은 값. 마운트한 비밀이 없어도 돈다.
#[test]
fn conclusion_scrub_masks_runner_link_secrets() {
    let root = std::env::temp_dir().join(format!("hk-lease-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (listed, unlisted) = ("q".repeat(32), "r".repeat(32));
    std::fs::create_dir_all(root.join("operator")).unwrap();
    std::fs::write(
        root.join("operator").join("runners-v1.json"),
        serde_json::json!({"version": 1, "runners": [{"linkSecret": listed}]}).to_string(),
    )
    .unwrap();
    let rec = root.join("s.jsonl");
    std::fs::write(&rec, format!("{listed} \"linkSecret\":\"{unlisted}\"")).unwrap();

    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let book = beating_book(n, Some(root.join("turn-secrets")));
    let op = Operator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("m1", lease_of("l1"));
    book.note_transcript("m1", rec.clone());
    h.release_lease();
    assert_eq!(
        std::fs::read_to_string(&rec).unwrap(),
        "*** \"linkSecret\":\"***\""
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// T3a: 그 멘션의 임대 폴더는 받은 임대(`Held`)이고 id 가 안전할 때만 — 거절·다른 멘션·이상한 id·뿌리 없음은 `None`.
#[test]
fn lease_dir_only_for_held_cause_with_safe_id() {
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let root = PathBuf::from("/secrets-root");
    let book = beating_book(n.clone(), Some(root.clone()));
    book.put("m1", Booked::Held, Some("lease-1"));
    book.put("m2", Booked::Declined, None);
    book.put("m3", Booked::Held, Some("../x"));
    book.put("m4", Booked::Held, Some(""));
    book.put("m5", Booked::Held, Some("."));
    assert_eq!(book.lease_dir("m1"), Some(root.join("lease-1")));
    assert_eq!(book.lease_dir("m2"), None, "거절된 멘션");
    assert_eq!(book.lease_dir("m3"), None, "id 에 .. 이 들면");
    assert_eq!(book.lease_dir("m4"), None, "빈 id");
    assert_eq!(book.lease_dir("m5"), None, "뿌리 자신");
    assert_eq!(book.lease_dir("other"), None, "장부에 없는 멘션");
    let bare = beating_book(n, None);
    bare.put("m1", Booked::Held, Some("lease-1"));
    assert_eq!(bare.lease_dir("m1"), None, "턴 비밀 뿌리 없음");
    // F1c-5 — 임대 id 는 받은 임대에서만, 비밀 뿌리와 무관하게(토큰 줄 꼬리표).
    assert_eq!(bare.lease_id("m1").as_deref(), Some("lease-1"));
    assert_eq!(book.lease_id("m2"), None, "거절된 멘션");
    assert_eq!(book.lease_id("other"), None, "장부에 없는 멘션");
    for c in ["m1", "m2", "m3", "m4", "m5"] {
        book.release(c);
    }
    bare.release("m1");
}

/// N2 — 끝 알림에 작업 폴더 변화를 받는 오퍼레이터.
#[derive(Default)]
struct MarkedOperator {
    ended: RefCell<Vec<(String, Option<bool>)>>,
}
impl LeaseHandoff for MarkedOperator {
    fn heartbeat(&self, _cause: &str) {}
    fn lease(&self, _c: &str, _l: &str, _t: &str, _e: &str, _bg: bool) {}
    fn lease_ended(&self, cause: &str) {
        self.ended.borrow_mut().push((cause.into(), None));
    }
    fn lease_ended_marked(&self, cause: &str, workdir_changed: Option<bool>) {
        self.ended
            .borrow_mut()
            .push((cause.into(), workdir_changed));
    }
}

fn plain_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hk-hooks-workdir-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&d).expect("tmp dir");
    d
}

#[test]
fn end_notice_carries_whether_the_work_folder_changed() {
    let op = MarkedOperator::default();
    let book = LeaseBook::default();
    let d = plain_dir("mark");
    let scope = crate::workdir_mark::Scope {
        base: vec![d.clone()],
        store: None,
        home: "/nonexistent-home".into(),
    };

    // 달라지지 않은 턴 → false.
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("men-1", lease_of("lease-1"));
    book.set_workdir("men-1", Some(scope.clone().start()));
    h.release_lease();

    // 그 턴 동안 폴더가 저장소가 됐다 → true.
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("men-2", lease_of("lease-2"));
    book.set_workdir("men-2", Some(scope.start()));
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(&d)
        .args(["init", "-q"])
        .status()
        .expect("git")
        .success();
    assert!(ok);
    h.release_lease();

    // 지문을 뜨지 않은 턴(범위가 안 걸림) → 칸 없음.
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("men-3", lease_of("lease-3"));
    h.release_lease();

    assert_eq!(
        *op.ended.borrow(),
        vec![
            ("men-1".to_string(), Some(false)),
            ("men-2".to_string(), Some(true)),
            ("men-3".to_string(), None),
        ]
    );
}

#[test]
fn work_folder_mark_is_kept_only_for_a_held_lease() {
    let book = LeaseBook::default();
    let op = MarkedOperator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_declined("men-1", false);
    let scope = crate::workdir_mark::Scope::default();
    book.set_workdir("men-1", Some(scope.start()));
    assert_eq!(book.release_marked("men-1"), (false, None));
    assert_eq!(book.release_marked("nobody"), (false, None));
}

#[test]
fn the_work_folder_is_marked_only_when_the_lease_asks_for_it() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    // 이 시험만 범위를 건다 — 다른 시험의 임대는 지문을 바라지 않아 여기 닿지 않는다.
    crate::workdir_mark::install(Box::new(|_| {
        ASKED.fetch_add(1, Ordering::SeqCst);
        crate::workdir_mark::Scope::default()
    }));
    let op = MarkedOperator::default();
    let book = LeaseBook::default();

    // 서버 스위치 꺼짐(임대 답에 칸 없음) — 범위를 묻지도, 지문을 뜨지도 않는다.
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1).with_thread("c/t");
    h.lease_issued("off-1", lease_of("lease-off"));
    assert_eq!(ASKED.load(Ordering::SeqCst), 0);
    h.release_lease();

    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1).with_thread("c/t");
    h.lease_issued(
        "on-1",
        TurnLease {
            workdir_mark: true,
            ..lease_of("lease-on")
        },
    );
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
    h.release_lease();
}

/// 임대가 없는 까닭은 장부에 적힌 만큼만 안다 — 재시도로 다시 물어도 그대로이고, 장부에 없으면 모른다.
#[test]
fn no_lease_reason_comes_from_the_book() {
    use crate::mention_settle::NoLeaseWhy;
    let book = LeaseBook::default();
    let op = MarkedOperator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_declined("old", true);
    h.lease_declined("refused", false);
    book.put("held", Booked::Held, Some("lease-1"));
    assert_eq!(h.prior_lease("old"), Some(LeaseState::Declined));
    for (cause, want) in [
        ("old", NoLeaseWhy::CallTooOld),
        ("refused", NoLeaseWhy::Unknown),
        ("held", NoLeaseWhy::Lost),
        ("nobody", NoLeaseWhy::Unknown),
    ] {
        assert_eq!(h.no_lease_why(cause), want, "{cause}");
    }
}

/// 턴이 끝난 뒤에 찾은 기록(codex rollout)은 결말에서 한 번 더, 길이를 바꾸지 않고 가려진다 — 보통 기록 목록에도 있어도.
#[test]
fn conclusion_scrub_keeps_the_length_of_late_records() {
    let root = std::env::temp_dir().join(format!("hk-lease-late-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let secret = "late-secret-value-0123456789";
    let lease_dir = root.join("secrets").join("l1");
    std::fs::create_dir_all(&lease_dir).unwrap();
    std::fs::write(lease_dir.join("token"), secret).unwrap();
    let rec = root.join("rollout.jsonl");
    std::fs::write(&rec, format!("printed {secret}\n")).unwrap();

    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let book = beating_book(n, Some(root.join("secrets")));
    let op = Operator::default();
    let mut h = LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    h.lease_issued("m1", lease_of("l1"));
    book.note_transcript("m1", rec.clone());
    book.note_late_record("m1", LateRecord::File(rec.clone()));
    h.release_lease();
    assert_eq!(
        std::fs::read_to_string(&rec).unwrap(),
        format!("printed {}\n", "*".repeat(secret.len()))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[derive(Default)]
struct HandBackOperator {
    ended: RefCell<Vec<String>>,
    back: RefCell<Vec<String>>,
}
impl LeaseHandoff for HandBackOperator {
    fn heartbeat(&self, _cause: &str) {}
    fn lease(&self, _c: &str, _l: &str, _t: &str, _e: &str, _bg: bool) {}
    fn lease_ended(&self, cause: &str) {
        self.ended.borrow_mut().push(cause.into());
    }
    fn lease_handed_back(&self, cause: &str) {
        self.back.borrow_mut().push(cause.into());
    }
}

/// 물러날 때 되돌리는 것은 재시도를 기다리던 부름뿐이다 — 도는 턴·도중에 끊긴 턴·끝난 턴(사람이 멈춘 것 포함)은 보통 끝이다.
#[test]
fn only_calls_waiting_for_a_retry_are_handed_back_on_exit() {
    let op = HandBackOperator::default();
    let book = LeaseBook::default();
    let hooks = || LinkHooks::new(&op, &book, Sched::default(), "k".into(), || 1);
    // 재시도를 기다린다.
    let mut h = hooks();
    h.lease_issued("waiting", lease());
    drop(h);
    // 다음 시도가 다시 잡아 지금 돈다.
    let mut h = hooks();
    h.lease_issued("again", lease());
    drop(h);
    let mut again = hooks();
    assert_eq!(again.prior_lease("again"), Some(LeaseState::Ready));
    // 결말이 난 턴(답·중단·실패)은 임대를 놓는다.
    let mut h = hooks();
    h.lease_issued("settled", lease());
    h.release_lease();
    drop(h);
    // 지금 도는 턴.
    let mut killed = hooks();
    killed.lease_issued("killed", lease());

    let waiting = book.waiting();
    assert_eq!(waiting.iter().collect::<Vec<_>>(), ["waiting"]);
    // 물러나며 죽인 턴은 임대를 쥔 채 떨어진다 — 앞서 뜬 목록에 없으니 되돌리지 않는다.
    drop(killed);
    book.release_all(&op, &waiting);
    assert_eq!(*op.back.borrow(), ["waiting"]);
    let mut ended = op.ended.borrow().clone();
    ended.sort();
    assert_eq!(ended, ["again", "killed", "settled"]);
    assert!(book.is_empty() && book.waiting().is_empty());
}
