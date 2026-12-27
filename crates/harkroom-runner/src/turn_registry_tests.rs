//! 정본 `test/turnRegistry.test.ts`·`test/mentionQueue.test.ts` 의 판정 대조.

use super::*;

fn rec(kind: TurnKind, who: Option<&str>) -> TurnRecord {
    TurnRecord {
        kind,
        session_id: None,
        opened_by_handle: who.map(str::to_string),
    }
}

#[test]
fn register_twice_is_refused_and_release_is_idempotent() {
    let mut r = TurnRegistry::new();
    r.register("t1", rec(TurnKind::Mention, None)).unwrap();
    let e = r
        .register("t1", rec(TurnKind::Interactive, None))
        .unwrap_err();
    assert_eq!(e.existing, TurnKind::Mention);
    assert!(e.to_string().contains("'t1'"));
    r.release("t1");
    r.release("t1");
    assert!(r.get("t1").is_none());
    r.register("t1", rec(TurnKind::Interactive, None)).unwrap();
}

#[test]
fn only_interactive_turns_control_the_thread() {
    let mut r = TurnRegistry::new();
    r.register("m", rec(TurnKind::Mention, None)).unwrap();
    r.register("i", rec(TurnKind::Interactive, Some("jb")))
        .unwrap();
    assert_eq!(r.control_of("m"), None);
    assert_eq!(r.control_of("none"), None);
    assert_eq!(
        r.control_of("i"),
        Some(ThreadControl {
            opened_by_handle: Some("jb".into())
        })
    );
    assert_eq!(r.keys_of(TurnKind::Interactive), vec!["i".to_string()]);
    assert_eq!(r.keys_of(TurnKind::Mention), vec!["m".to_string()]);
}

#[test]
fn reservation_is_not_a_turn() {
    let mut r = TurnRegistry::new();
    r.reserve_mention("t");
    assert!(r.mention_starting("t"));
    assert!(r.get("t").is_none());
    assert_eq!(r.control_of("t"), None);
    // 예약이 있어도 등록은 된다 — 등록되면 「시작 중」이 아니다.
    r.register("t", rec(TurnKind::Mention, None)).unwrap();
    assert!(!r.mention_starting("t"));
    r.unreserve_mention("t");
    r.release("t");
    assert!(!r.mention_starting("t"));
}

#[test]
fn defer_notifies_once_per_entry_and_tracks_episode() {
    let mut q = MentionQueue::new();
    let a = q.defer("t", 1, 10, 1_000);
    assert_eq!(
        a,
        DeferResult {
            should_notify: true,
            pending: 1,
            held_ms: 0,
            warned: false
        }
    );
    let b = q.defer("t", 1, 10, 4_000);
    assert!(!b.should_notify);
    assert_eq!((b.pending, b.held_ms), (1, 3_000));
    let c = q.defer("t", 2, 7, 5_000);
    assert!(c.should_notify);
    assert_eq!(c.pending, 2);
    assert_eq!(q.min_seq("t"), Some(7));
    q.mark_warned("t");
    assert!(q.defer("t", 2, 7, 6_000).warned);
    // 시계가 뒤로 가도 음수 경과는 없다.
    assert_eq!(q.defer("t", 3, 9, 0).held_ms, 0);
    q.clear("t");
    assert_eq!(q.min_seq("t"), None);
    let d = q.defer("t", 1, 10, 9_000);
    assert!(d.should_notify && !d.warned && d.held_ms == 0);
}

#[test]
fn mark_warned_on_unknown_thread_is_harmless() {
    let mut q = MentionQueue::new();
    q.mark_warned("x");
    assert_eq!(q.min_seq("x"), None);
}

#[test]
fn reservation_is_refused_once_a_turn_is_registered_and_unreserves_on_drop() {
    let c = SharedControl::default();
    let r = MentionReservation::try_reserve(&c, "c/r").expect("빈 스레드는 예약된다");
    assert!(lock_control(&c).registry.mention_starting("c/r"));
    drop(r);
    assert!(!lock_control(&c).registry.mention_starting("c/r"));

    lock_control(&c)
        .registry
        .register(
            "c/r",
            TurnRecord {
                kind: TurnKind::Interactive,
                session_id: None,
                opened_by_handle: Some("h".into()),
            },
        )
        .unwrap();
    assert!(MentionReservation::try_reserve(&c, "c/r").is_none());
    assert!(!lock_control(&c).registry.mention_starting("c/r"));
    // 장부 없는 예약은 떨어져도 아무것도 안 한다.
    drop(MentionReservation::detached());
}

#[test]
fn shared_control_defers_and_clears_under_one_lock() {
    let c = SharedControl::default();
    let d = lock_control(&c).queue.defer("c/r", 7, 42, 1_000);
    assert!(d.should_notify);
    assert_eq!(lock_control(&c).queue.min_seq("c/r"), Some(42));
    lock_control(&c).queue.clear("c/r");
    assert_eq!(lock_control(&c).queue.min_seq("c/r"), None);
}

#[test]
fn second_reservation_on_same_thread_is_refused_so_drop_cannot_erase_it() {
    let c = SharedControl::default();
    let first = MentionReservation::try_reserve(&c, "c/r").expect("빈 스레드는 예약된다");
    // 둘째 예약이 섰다면 먼저 끝난 쪽의 Drop 이 남의 예약까지 지웠다 — 아예 세우지 않는다.
    assert!(MentionReservation::try_reserve(&c, "c/r").is_none());
    assert!(lock_control(&c).registry.mention_starting("c/r"));
    // 다른 스레드는 막지 않는다.
    let other = MentionReservation::try_reserve(&c, "c/s").expect("다른 스레드는 예약된다");
    drop(first);
    assert!(!lock_control(&c).registry.mention_starting("c/r"));
    assert!(lock_control(&c).registry.mention_starting("c/s"));
    drop(other);
}

#[test]
fn work_reservations_do_not_mix_with_whole_thread() {
    let c = SharedControl::default();
    // 작업끼리는 같은 스레드에서 함께 예약된다.
    let a = MentionReservation::try_reserve(&c, "c/r#w1").expect("작업 예약");
    let b = MentionReservation::try_reserve(&c, "c/r#w2").expect("다른 작업은 함께");
    assert!(
        MentionReservation::try_reserve(&c, "c/r#w1").is_none(),
        "같은 작업은 하나"
    );
    assert!(
        MentionReservation::try_reserve(&c, "c/r").is_none(),
        "작업이 있으면 스레드 전체는 안 된다"
    );
    drop(a);
    drop(b);
    let whole = MentionReservation::try_reserve(&c, "c/r").expect("작업이 다 끝나면 스레드 전체");
    assert!(
        MentionReservation::try_reserve(&c, "c/r#w3").is_none(),
        "스레드 전체가 있으면 작업은 안 된다"
    );
    assert!(
        MentionReservation::try_reserve(&c, "c/s#w3").is_some(),
        "다른 스레드는 상관없다"
    );
    drop(whole);
    // 스레드 전체로 등록된 턴(인터랙티브)도 작업 예약을 막는다.
    lock_control(&c)
        .registry
        .register(
            "c/r",
            TurnRecord {
                kind: TurnKind::Interactive,
                session_id: None,
                opened_by_handle: Some("h".into()),
            },
        )
        .unwrap();
    assert!(MentionReservation::try_reserve(&c, "c/r#w1").is_none());
}

#[test]
fn work_reservation_is_seen_as_starting_by_its_thread() {
    // P2a C — 인터랙티브 open 은 스레드 키로 묻는다. 그 스레드의 작업 키 예약도 「시작 중」이다.
    let mut r = TurnRegistry::new();
    r.reserve_mention("c/t#w1");
    assert!(r.mention_starting("c/t"));
    assert!(!r.mention_starting("c/u"));
    r.register("c/t#w1", rec(TurnKind::Mention, None)).unwrap();
    assert!(!r.mention_starting("c/t"));
    r.reserve_mention("c/t#w2");
    assert!(r.mention_starting("c/t"), "다른 작업 예약이 남았다");
}
