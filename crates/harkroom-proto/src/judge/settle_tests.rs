//! 허락이 답한 물음에만, 근거가 미치는 곳까지만 쓰이는지 본다([`Allow::covers`]·[`settle`]).
use super::*;
use serde_json::{Value, json};

const ID: &str = "11111111-1111-4111-8111-111111111111";

fn ask(act: Act) -> Ask {
    Ask {
        act,
        place: "/w/app".into(),
        turn_dir: "/w".into(),
        lane: Lane {
            harness: "h".into(),
            credential: Credential::ApiKey,
            mode: Mode::Auto,
        },
        can: Can {
            backstop: Backstop::Box,
            wait_secs: 0,
            rewrite: true,
        },
    }
}

fn act(v: Value) -> Act {
    serde_json::from_value(v).unwrap()
}

fn read(path: &str) -> Act {
    act(json!({ "kind": "read", "paths": [path] }))
}

fn write(path: &str) -> Act {
    act(json!({ "kind": "write", "paths": [path] }))
}

fn mcp(server: &str) -> Act {
    act(json!({ "kind": "mcp", "server": server, "tool": "t" }))
}

fn send(host: &str) -> Act {
    act(json!({ "kind": "send", "method": "GET", "host": host }))
}

fn shell(line: &str) -> Act {
    act(json!({ "kind": "shell", "line": line }))
}

fn skill() -> Act {
    act(json!({ "kind": "delegate", "name": "s" }))
}

fn unknown() -> Act {
    act(json!({ "kind": "unknown", "tool": "t" }))
}

fn wrappers() -> Vec<Act> {
    [
        json!({ "kind": "merge", "repo": "o/r", "pr": 1, "head": "a" }),
        json!({ "kind": "push", "repo": "o/r", "branch": "b" }),
        json!({ "kind": "api", "connector": "c", "method": "GET", "path": "/" }),
        json!({ "kind": "secret", "name": "n" }),
    ]
    .into_iter()
    .map(|w| act(json!({ "kind": "wrapper", "act": w })))
    .collect()
}

fn closed() -> Closed {
    Closed::new("/home/u", []).unwrap()
}

fn doors() -> Value {
    json!([
        { "kind": "host", "name": "files.example.com", "port": 443, "cap": 1000, "seen": "read_known" },
        { "kind": "host", "name": "odd.example.com", "port": 8443, "cap": 1000, "seen": "read_known" },
        { "kind": "readPath", "path": "/etc/hosts", "file": "file" },
    ])
}

fn card(scope: Value) -> Approval {
    let facts = serde_json::from_value(json!({ "id": ID, "scope": scope })).unwrap();
    Approval::from_server(facts, &closed()).unwrap()
}

fn by_person() -> Asked {
    Asked::from_server(
        serde_json::from_value(json!({
            "agent": ID,
            "root": { "kind": "work", "id": ID, "work": ID },
            "by": { "id": ID, "mayAsk": "yes" },
            "judgedRole": null,
            "handed": { "via": "direct", "roles": [], "accepted": "no" },
            "outside": "no",
        }))
        .unwrap(),
    )
    .unwrap()
}

/// 상자 안까지만인 근거로 만든 허락 전부.
fn box_only(ask: &Ask) -> Vec<Allow> {
    let line = serde_json::from_value(json!({ "id": ID })).unwrap();
    let mut all: Vec<_> = [
        PolicyLine::TurnDirRead,
        PolicyLine::TurnDirWrite,
        PolicyLine::HarkroomMcp,
        PolicyLine::RunnerSkill,
    ]
    .map(|l| Allow::policy(l, ask))
    .into();
    all.push(Allow::mandated(line, ask));
    all.push(Allow::approved(card(json!({ "kind": "box" })), ask));
    all
}

fn asked(ask: &Ask) -> Allow {
    let doors = Doors::check(serde_json::from_value(doors()).unwrap(), &closed()).unwrap();
    Allow::asked(by_person(), doors, ask).unwrap()
}

fn with_doors(ask: &Ask) -> Allow {
    Allow::approved(card(json!({ "kind": "doors", "doors": doors() })), ask)
}

fn go(ask: &Ask, allow: Allow) -> &'static str {
    settle(ask, Ok(Verdict::Allow(Box::new(allow)))).name()
}

/* ───────────── 래퍼 ───────────── */

#[test]
fn wrappers_need_a_basis_that_names_them() {
    for w in wrappers() {
        for backstop in [Backstop::Box, Backstop::Classifier, Backstop::OwnSandbox] {
            let mut ask = ask(w.clone());
            ask.can.backstop = backstop;
            for allow in box_only(&ask) {
                assert_eq!(go(&ask, allow.clone()), "refuse", "{allow:?}");
            }
            assert_eq!(go(&ask, with_doors(&ask)), "refuse");
            assert_eq!(go(&ask, asked(&ask)), "proceed");
        }
    }
}

/* ───────────── 허락과 일 ───────────── */

#[test]
fn an_allow_answers_only_the_question_it_was_made_for() {
    let here = ask(write("/w/a"));
    let mut elsewhere = vec![ask(write("/w/b")), ask(read("/w/a"))];
    for change in [
        (|a| a.place = "/w".into()) as fn(&mut Ask),
        |a| a.turn_dir = "/w/a".into(),
        |a| a.lane.harness = "other".into(),
        |a| a.lane.credential = Credential::Subscription,
        |a| a.can.wait_secs = 1,
    ] {
        let mut a = here.clone();
        change(&mut a);
        elsewhere.push(a);
    }
    assert_eq!(go(&here, asked(&here)), "proceed");
    for other in elsewhere {
        assert!(!asked(&here).covers(&other), "{other:?}");
        assert_eq!(go(&other, asked(&here)), "refuse", "{other:?}");
    }
    for w in wrappers() {
        let other = ask(w);
        assert_eq!(go(&other, asked(&here)), "refuse");
        for backup in wrappers() {
            let made_for = ask(backup);
            let same = made_for == other;
            assert_eq!(asked(&made_for).covers(&other), same);
        }
    }
}

#[test]
fn a_shell_command_with_an_allow_for_another_runs_like_one_nobody_judged() {
    let (one, two) = (ask(shell("one")), ask(shell("two")));
    let reach = |ask: &Ask, allow| match settle(ask, Ok(Verdict::Allow(Box::new(allow)))) {
        Do::RunInBox { reach } => reach,
        other => panic!("{other:?}"),
    };
    assert!(!reach(&one, asked(&one)).doors().is_empty());
    assert!(reach(&two, asked(&one)).doors().is_empty());
}

#[test]
fn a_pinned_command_is_the_same_text_in_the_same_place() {
    let pin = json!({ "command": "one", "place": "/w/app", "filesDigest": "a".repeat(64) });
    let allow = |ask: &Ask| Allow::approved(card(json!({ "kind": "command", "pin": pin })), ask);
    let one = ask(shell("one"));
    assert!(allow(&one).covers(&one));
    let mut moved = one.clone();
    moved.place = "/w".into();
    for other in [ask(shell("two")), moved, ask(read("/w/a"))] {
        assert!(!allow(&other).covers(&other), "{other:?}");
    }
}

#[test]
fn each_policy_line_covers_only_its_own_kind() {
    let acts = [
        read("/w/a"),
        write("/w/a"),
        mcp("harkroom"),
        skill(),
        mcp("other"),
        send("files.example.com"),
        unknown(),
    ];
    for (line, own) in [
        (PolicyLine::TurnDirRead, 0),
        (PolicyLine::TurnDirWrite, 1),
        (PolicyLine::HarkroomMcp, 2),
        (PolicyLine::RunnerSkill, 3),
    ] {
        for (i, act) in acts.iter().enumerate() {
            let ask = ask(act.clone());
            let want = if i == own { "proceed" } else { "refuse" };
            assert_eq!(
                go(&ask, Allow::policy(line, &ask)),
                want,
                "{line:?} {act:?}"
            );
        }
    }
}

#[test]
fn files_stay_in_the_turn_folder_or_an_open_door() {
    let search = |root: &str| act(json!({ "kind": "search", "root": root }));
    let none = |kind: &str| act(json!({ "kind": kind, "paths": [] }));
    for (act, want) in [
        (read("/w/a/b"), true),
        (read("/w"), true),
        (write("/w/a"), true),
        (search("/w/a"), true),
        (read("/etc/hosts"), true),
        (write("/etc/hosts"), false),
        (read("/etc/other"), false),
        (read("/wider/a"), false),
        (write("/w/../etc/x"), false),
        (write("/w//a"), false),
        (write("a"), false),
        (search("/"), false),
        (none("read"), false),
        (none("write"), false),
        (act_two("/w/a", "/etc/x"), false),
    ] {
        let ask = ask(act);
        for allow in [asked(&ask), with_doors(&ask)] {
            assert_eq!(allow.covers(&ask), want, "{ask:?}");
        }
        if matches!(ask.act, Act::Read { .. }) && ask.act == read("/etc/hosts") {
            for allow in box_only(&ask) {
                assert!(!allow.covers(&ask), "{allow:?}");
            }
        }
    }
    for dir in ["/", "", "w", "/w/.."] {
        let mut ask = ask(read("/w/a"));
        ask.turn_dir = dir.into();
        assert!(!asked(&ask).covers(&ask), "{dir}");
    }
}

fn act_two(a: &str, b: &str) -> Act {
    act(json!({ "kind": "write", "paths": [a, b] }))
}

#[test]
fn sending_needs_a_door_for_that_host() {
    for (host, want) in [
        ("files.example.com", true),
        ("FILES.example.com", true),
        ("other.example.com", false),
        ("odd.example.com", false),
        ("", false),
    ] {
        let ask = ask(send(host));
        assert_eq!(asked(&ask).covers(&ask), want, "{host}");
        assert_eq!(with_doors(&ask).covers(&ask), want, "{host}");
        for allow in box_only(&ask) {
            assert!(!allow.covers(&ask), "{allow:?}");
        }
    }
}

/* ───────────── 고치지 않는 턴 ───────────── */

#[test]
fn a_read_only_turn_refuses_what_may_write() {
    for mode in [Mode::ReadOnly, Mode::Unknown] {
        for backstop in [Backstop::Box, Backstop::Classifier] {
            for act in [mcp("harkroom"), mcp("other"), skill(), unknown()] {
                let mut ask = ask(act);
                ask.lane.mode = mode;
                ask.can.backstop = backstop;
                for allow in [vec![asked(&ask)], box_only(&ask)].concat() {
                    assert_eq!(go(&ask, allow), "refuse", "{ask:?}");
                }
                assert_eq!(settle(&ask, Err(NoAnswer)).name(), "refuse");
            }
        }
        let mut ask = ask(read("/w/a"));
        ask.lane.mode = mode;
        assert_eq!(go(&ask, asked(&ask)), "proceed");
    }
}

/* ───────────── 기록 ───────────── */

#[test]
fn the_question_is_not_written_with_the_allow() {
    let ask = ask(shell("some-command-text"));
    let out = serde_json::to_string(&asked(&ask)).unwrap();
    assert!(!out.contains("some-command-text"), "{out}");
}
