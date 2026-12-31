//! 멈춤 판정(순수) — 상황마다 기다림과 멈춤을 짝으로 본다.
use super::*;

const NOW: i64 = 1_000_000;

fn seat(who: &str) -> Seat {
    Seat {
        thread: "t".into(),
        who: who.into(),
        turn_end: Some(NOW - 3600),
        ..Seat::default()
    }
}

fn root(id: &str, who: &str) -> Work {
    Work {
        id: id.into(),
        thread: "t".into(),
        who: Some(who.into()),
        created: NOW - 7200,
        ..Work::default()
    }
}

/// `lead` 가 `who` 에게 넘긴 일.
fn handed(id: &str, lead: &str, who: &str) -> Work {
    Work {
        delegation: Some(format!("d-{id}")),
        lead: Some(lead.into()),
        ..root(id, who)
    }
}

fn step(d: Disposition, who: Option<&str>) -> Step {
    Step {
        thread: "t".into(),
        id: "s1".into(),
        who: who.map(str::to_owned),
        manager: Some("m".into()),
        disposition: d,
        card_dead: false,
        review_at: None,
        woken: false,
    }
}

fn world(works: Vec<Work>, seats: Vec<Seat>, steps: Vec<Step>) -> World {
    World {
        now: NOW,
        works,
        steps,
        seats: seats
            .into_iter()
            .map(|s| ((s.thread.clone(), s.who.clone()), s))
            .collect(),
        ..World::default()
    }
}

fn names(w: &World) -> Vec<String> {
    judge(w).iter().map(|l| l.verdict.name()).collect()
}

/// 사람이 바로 시킨 일 하나를 자리 하나로 판정한다.
fn asked(f: impl Fn(&mut Seat)) -> String {
    let mut s = seat("a");
    f(&mut s);
    names(&world(vec![root("w", "a")], vec![s], vec![])).remove(0)
}

#[test]
fn work_a_person_asked_for_is_judged_in_every_situation() {
    assert_eq!(asked(|s| s.live = true), "moving");
    assert_eq!(asked(|s| s.fresh = true), "moving");
    assert_eq!(asked(|s| s.card = true), "waiting.card");
    assert_eq!(asked(|s| s.card_dead = true), "stalled.card_dead");
    assert_eq!(asked(|s| s.card_elsewhere = true), "waiting.card_elsewhere");
    assert_eq!(asked(|s| s.booked = true), "waiting.booked");
    assert_eq!(asked(|s| s.overdue = true), "stalled.overdue");
    assert_eq!(asked(|s| s.watch = true), "waiting.pr");
    assert_eq!(asked(|s| s.unstarted = true), "stalled.not_started");
    assert_eq!(asked(|_| {}), "stalled.silent");
    assert_eq!(asked(|s| s.spoke = true), "quiet.answered");
    assert_eq!(asked(|s| s.turn_end = None), "unknown.no_turn");
    assert_eq!(
        asked(|s| s.turn_end = Some(NOW - 9000)),
        "unknown.no_turn",
        "이 일이 생기기 전의 턴이다"
    );
    assert_eq!(asked(|s| s.handed = 1), "unknown.child");
    let nobody = Work {
        who: None,
        ..root("w", "a")
    };
    assert_eq!(
        names(&world(vec![nobody], vec![], vec![])),
        ["unknown.no_assignee"]
    );
}

#[test]
fn a_usage_limit_is_a_wait_for_half_an_hour_and_keeps_its_end() {
    let hit = |ago: i64| {
        let s = Seat {
            quota_since: Some(NOW - ago),
            quota_until: Some(NOW + 600),
            ..seat("a")
        };
        judge(&world(vec![root("w", "a")], vec![s], vec![])).remove(0)
    };
    assert_eq!(hit(QUOTA_SEC - 1).verdict, Verdict::Waiting("quota"));
    let over = hit(QUOTA_SEC);
    assert_eq!(over.verdict, Verdict::Stalled("quota"));
    assert_eq!((over.since, over.until), (NOW - QUOTA_SEC, Some(NOW + 600)));
}

#[test]
fn a_failure_is_a_stall_only_while_something_is_left() {
    let failed = |s: &mut Seat| (s.spoke, s.failed) = (true, true);
    assert_eq!(asked(failed), "quiet.failed");
    let mut s = seat("a");
    failed(&mut s);
    let one =
        |s: &Seat, steps| names(&world(vec![root("w", "a")], vec![s.clone()], steps)).remove(0);
    let own = step(Disposition::Waiting, Some("a"));
    assert_eq!(one(&s, vec![own.clone()]), "stalled.failed");
    let given = world(vec![handed("w", "l", "a")], vec![s.clone()], vec![]);
    assert_eq!(names(&given), ["stalled.failed"]);
    s.human_after = true;
    assert_eq!(one(&s, vec![own]), "waiting.human");
    // 턴을 띄우지도 못한 실패도 실패다.
    s.human_after = false;
    s.turn_end = None;
    let given = world(vec![handed("w", "l", "a")], vec![s], vec![]);
    assert_eq!(names(&given), ["stalled.failed"]);
}

#[test]
fn handed_work_that_only_got_an_answer_is_still_open() {
    let s = Seat {
        spoke: true,
        ..seat("a")
    };
    assert_eq!(
        names(&world(vec![handed("w", "l", "a")], vec![s], vec![])),
        ["stalled.silent"]
    );
}

#[test]
fn lower_work_is_followed_to_the_bottom_and_each_assignee_counts() {
    let works = || {
        vec![
            root("r", "l"),
            handed("b", "l", "a"),
            handed("c", "l", "b"),
            handed("d", "a", "z"),
        ]
    };
    let judged = |f: fn(&mut Seat)| {
        let mut z = seat("z");
        f(&mut z);
        names(&world(
            works(),
            vec![seat("l"), seat("a"), seat("b"), z],
            vec![],
        ))
    };
    // 맨 아래가 멈췄으면 위도 모두 멈췄다.
    assert_eq!(
        judged(|_| {}),
        [
            "stalled.child",
            "stalled.child",
            "stalled.silent",
            "stalled.silent"
        ]
    );
    // 맨 아래가 움직이면 그 길의 위는 기다림이고, 다른 담당은 그대로 멈춤이다.
    assert_eq!(
        judged(|z| z.live = true),
        ["waiting.child", "waiting.child", "stalled.silent", "moving"]
    );
    assert_eq!(
        judged(|z| z.turn_end = None),
        [
            "unknown.child",
            "unknown.child",
            "stalled.silent",
            "unknown.no_turn"
        ]
    );
    // 서로에게 넘긴 일은 끝없이 따라가지 않는다.
    let ring = vec![handed("x", "b", "a"), handed("y", "a", "b")];
    let v = names(&world(ring, vec![seat("a"), seat("b")], vec![]));
    assert!(v.iter().all(|v| v.starts_with("unknown.")), "{v:?}");
}

#[test]
fn a_step_ready_to_start_is_open_work() {
    let ready = |m: Seat| {
        let s = step(Disposition::Undisposed(Shape::Startable), Some("a"));
        names(&world(vec![], vec![m, seat("a")], vec![s])).remove(0)
    };
    assert_eq!(ready(seat("m")), "stalled.startable");
    // 앞 단계의 보고로 부른 관리자의 턴이 뜨지 못했다.
    let failed = Seat {
        spoke: true,
        failed: true,
        turn_end: None,
        ..seat("m")
    };
    assert_eq!(ready(failed), "stalled.startable");
    let mut m = seat("m");
    m.watch = true;
    assert_eq!(
        ready(m.clone()),
        "stalled.startable",
        "관리자가 기다리는 다른 일이다"
    );
    m.booked = true;
    m.watch = false;
    assert_eq!(ready(m.clone()), "waiting.booked");
    m.live = true;
    assert_eq!(ready(m), "moving");
}

#[test]
fn steps_are_judged_by_what_holds_them() {
    let one = |s: Step, a: Seat| names(&world(vec![], vec![seat("m"), a], vec![s])).remove(0);
    let idle = || step(Disposition::Undisposed(Shape::Idle), Some("a"));
    assert_eq!(one(idle(), seat("a")), "stalled.idle");
    let elsewhere = Seat {
        card_elsewhere: true,
        ..seat("a")
    };
    assert_eq!(one(idle(), elsewhere), "waiting.card_elsewhere");
    let late = Seat {
        overdue: true,
        ..seat("a")
    };
    assert_eq!(one(idle(), late), "stalled.overdue");
    assert_eq!(
        one(step(Disposition::Waiting, None), seat("a")),
        "waiting.step"
    );
    let dead = Step {
        card_dead: true,
        ..step(Disposition::Waiting, None)
    };
    assert_eq!(one(dead, seat("a")), "stalled.card_dead");
    assert_eq!(
        one(step(Disposition::Held { untimed: false }, None), seat("a")),
        "waiting.held"
    );
    assert_eq!(
        one(step(Disposition::Held { untimed: true }, None), seat("a")),
        "unknown.held_untimed"
    );
    let due = |ago: i64, woken: bool| Step {
        review_at: Some(NOW - ago),
        woken,
        ..step(Disposition::Undisposed(Shape::ReviewDue), None)
    };
    assert_eq!(one(due(60, false), seat("a")), "waiting.review_call");
    assert_eq!(one(due(60, true), seat("a")), "stalled.review_due");
    assert_eq!(
        one(due(REVIEW_SEC, false), seat("a")),
        "unknown.review_not_called"
    );
    assert!(
        judge(&world(
            vec![],
            vec![],
            vec![step(Disposition::Closed, None)]
        ))
        .is_empty()
    );
}

#[test]
fn a_step_handed_out_follows_the_handed_work() {
    let given = |f: fn(&mut Seat)| {
        let mut a = seat("a");
        f(&mut a);
        let w = Work {
            step: Some("s1".into()),
            ..handed("w", "m", "a")
        };
        names(&world(
            vec![w],
            vec![seat("m"), a],
            vec![step(Disposition::Moving, Some("a"))],
        ))
        .remove(1)
    };
    assert_eq!(given(|_| {}), "stalled.child");
    assert_eq!(given(|a| a.booked = true), "waiting.child");
    assert_eq!(given(|a| a.turn_end = None), "unknown.child");
}
