use super::*;
use serde_json::{Value, json};
use std::num::NonZeroU64;

fn uid(n: u8) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

fn role(n: u8) -> Value {
    json!({ "id": uid(n), "version": 1 })
}

fn ask() -> Ask {
    Ask {
        act: Act::Shell(ShellAct { line: "x".into() }),
        place: "/work/app".into(),
        turn_dir: "/work".into(),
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

/// 사람이 곧장 시킨 일.
fn work_facts() -> Value {
    json!({
        "agent": uid(1),
        "root": { "kind": "work", "id": uid(2), "work": uid(3) },
        "by": { "id": uid(4), "mayAsk": "yes" },
        "judgedRole": null,
        "handed": { "via": "direct", "roles": [], "accepted": "no" },
        "outside": "no",
    })
}

/// 역할 10 이 스스로 시작한 일.
fn role_facts() -> Value {
    let mut v = work_facts();
    v["root"] = json!({ "kind": "role", "id": uid(2), "role": role(10) });
    v["judgedRole"] = role(10);
    v
}

fn with(mut v: Value, key: &str, val: Value) -> Value {
    v[key] = val;
    v
}

fn asked(v: Value) -> Result<Asked, NotAsked> {
    Asked::from_server(serde_json::from_value(v).unwrap())
}

fn closed() -> Closed {
    Closed::new("/home/u", ["/srv/operator", "/srv/agents/other"]).unwrap()
}

fn door(v: Value) -> Result<Door, DoorRefused> {
    Door::check(serde_json::from_value(v).unwrap(), &closed())
}

fn doors(v: Value) -> Doors {
    Doors::check(serde_json::from_value(v).unwrap(), &closed()).unwrap()
}

fn host(seen: &str) -> Value {
    json!({ "kind": "host", "name": "files.example.com", "port": 443, "cap": 1000, "seen": seen })
}

fn conn(view: &str, access: &str, risk: &str) -> Value {
    json!({ "kind": "connection", "id": uid(20), "version": 1, "view": view, "access": access, "risk": risk })
}

fn secret() -> Value {
    json!({ "kind": "secret", "id": uid(30), "version": 2 })
}

fn digest() -> String {
    "ab".repeat(32)
}

fn pin() -> Value {
    json!({ "command": "make deploy", "place": "/work/app", "filesDigest": digest() })
}

fn approval(scope: Value) -> Result<Approval, PinRefused> {
    let facts = serde_json::from_value(json!({ "id": uid(40), "scope": scope })).unwrap();
    Approval::from_server(facts, &closed())
}

/* ───────────── 시킨 일 ───────────── */

#[test]
fn every_root_field_is_required() {
    for base in [work_facts(), role_facts()] {
        assert!(serde_json::from_value::<RootFacts>(base.clone()).is_ok());
        for key in ["agent", "root", "by", "judgedRole", "handed", "outside"] {
            let mut v = base.clone();
            v.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<RootFacts>(v).is_err(), "{key}");
        }
        for key in ["agent", "root", "by", "handed", "outside"] {
            let v = with(base.clone(), key, Value::Null);
            assert!(serde_json::from_value::<RootFacts>(v).is_err(), "{key}");
        }
        let v = with(base, "extra", json!(1));
        assert!(serde_json::from_value::<RootFacts>(v).is_err());
    }
}

#[test]
fn unknown_root_kind_is_refused() {
    let v = with(
        work_facts(),
        "root",
        json!({ "kind": "robot", "id": uid(2) }),
    );
    assert!(serde_json::from_value::<RootFacts>(v).is_err());
    let v = with(
        work_facts(),
        "root",
        json!({ "kind": "unrecorded", "id": uid(2) }),
    );
    assert!(serde_json::from_value::<RootFacts>(v).is_err());
}

#[test]
fn only_a_person_who_may_ask_counts() {
    assert!(asked(work_facts()).is_ok());
    for (may, ok) in [
        ("yes", true),
        ("no", false),
        ("unknown", false),
        ("later", false),
    ] {
        for base in [work_facts(), role_facts()] {
            let v = with(base, "by", json!({ "id": uid(4), "mayAsk": may }));
            assert_eq!(asked(v).is_ok(), ok, "{may}");
        }
    }
}

#[test]
fn root_judged_role_and_handed_roles_are_kept_apart() {
    let mut v = with(role_facts(), "judgedRole", role(12));
    v["handed"] = json!({ "via": "agent", "roles": [role(10), role(11)], "accepted": "yes" });
    let a = asked(v).unwrap();
    assert_eq!(a.root_id().unwrap().as_str(), uid(2));
    assert_eq!(a.judged_role().unwrap().id.as_str(), uid(12));
    let handed: Vec<_> = a.handed_roles().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(handed, [uid(10), uid(11)]);

    // 기록에도 셋이 따로 남는다.
    let out = serde_json::to_value(Allow::asked(a, Doors::none(), &ask()).unwrap()).unwrap();
    assert_eq!(out["basis"]["root"]["id"], uid(2));
    assert_eq!(out["basis"]["judgedRole"]["id"], uid(12));
    assert_eq!(out["basis"]["handed"]["roles"][0]["id"], uid(10));
}

#[test]
fn handed_work_needs_a_whole_path_and_acceptance() {
    let handed = |roles: Value, accepted: &str| {
        let mut v = with(role_facts(), "judgedRole", role(12));
        v["handed"] = json!({ "via": "agent", "roles": roles, "accepted": accepted });
        asked(v).err()
    };
    assert_eq!(handed(json!([role(10)]), "yes"), None);
    for no in ["no", "unknown", "maybe"] {
        assert_eq!(
            handed(json!([role(10)]), no),
            Some(NotAsked::HandedNotAccepted)
        );
    }
    // 처음 시작한 역할이 길에서 빠졌다.
    assert_eq!(handed(json!([role(11)]), "yes"), Some(NotAsked::PathBroken));
    // 넘어왔다는데 넘긴 역할이 없다.
    assert_eq!(handed(json!([]), "yes"), Some(NotAsked::PathBroken));
    // 판이 다르면 다른 역할이다.
    let old = json!([{ "id": uid(10), "version": 2 }]);
    assert_eq!(handed(old, "yes"), Some(NotAsked::PathBroken));
}

/// 거쳐 온 표시와 역할 목록의 모든 짝. 받기로 골랐어도 답은 같다.
#[test]
fn an_empty_path_is_direct_only_when_the_server_says_so() {
    let answer = |base: Value, via: &str, roles: Value| {
        let handed = json!({ "via": via, "roles": roles, "accepted": "yes" });
        asked(with(base, "handed", handed)).err()
    };
    let unrecorded = || with(role_facts(), "root", json!({ "kind": "unrecorded" }));
    let (none, one) = (json!([]), json!([role(10)]));
    use NotAsked::{PathBroken, StartUnknown};

    assert_eq!(answer(role_facts(), "direct", none.clone()), None);
    assert_eq!(
        answer(role_facts(), "direct", one.clone()),
        Some(PathBroken)
    );
    assert_eq!(
        answer(role_facts(), "agent", none.clone()),
        Some(PathBroken)
    );
    assert_eq!(answer(role_facts(), "agent", one.clone()), None);

    // 예약이나 자동화로 곧장 깬 턴.
    assert_eq!(answer(unrecorded(), "direct", none.clone()), None);
    assert_eq!(
        answer(unrecorded(), "direct", one.clone()),
        Some(PathBroken)
    );
    // 역할 없는 에이전트가 스스로 시작해 넘긴 일: 넘긴 쪽에 적을 역할이 없다.
    assert_eq!(
        answer(unrecorded(), "agent", none.clone()),
        Some(StartUnknown)
    );
    assert_eq!(
        answer(unrecorded(), "agent", one.clone()),
        Some(StartUnknown)
    );

    // 기록이 끊겨 길도 모르는 일. 모르는 글자도 같다.
    for via in ["unknown", "robot"] {
        for roles in [none.clone(), one.clone()] {
            for base in [role_facts(), unrecorded()] {
                assert_eq!(
                    answer(base, via, roles.clone()),
                    Some(StartUnknown),
                    "{via}"
                );
            }
            assert_eq!(answer(work_facts(), via, roles), None, "{via}");
        }
    }

    // 칸이 없으면 읽지 않는다.
    for key in ["via", "roles", "accepted"] {
        let mut v = work_facts();
        v["handed"].as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<RootFacts>(v).is_err(), "{key}");
    }
}

/// 넘어왔다는 기록 없이 다른 역할로 판정했다.
#[test]
fn direct_role_work_is_judged_by_the_role_that_started_it() {
    let v = with(role_facts(), "judgedRole", role(12));
    assert_eq!(asked(v).err(), Some(NotAsked::PathBroken));
}

#[test]
fn work_a_person_asked_for_does_not_need_acceptance() {
    let mut v = work_facts();
    v["handed"] = json!({ "via": "agent", "roles": [role(10)], "accepted": "no" });
    assert!(asked(v).is_ok());
}

#[test]
fn role_work_without_a_judged_role_is_not_asked() {
    let v = with(role_facts(), "judgedRole", Value::Null);
    assert_eq!(asked(v).err(), Some(NotAsked::NoRole));
}

#[test]
fn unrecorded_root_is_treated_as_having_outside_text() {
    let v = with(role_facts(), "root", json!({ "kind": "unrecorded" }));
    let a = asked(v.clone()).unwrap();
    assert_eq!(a.root_id(), None);
    // 서버가 「없음」이라고 적었어도 믿지 않는다.
    assert_eq!(a.outside(), Outside::Unknown);
    assert_eq!(
        Allow::asked(a, doors(json!([host("new")])), &ask()),
        Err(NeedsCard::NewHostWithOutside)
    );

    let no_role = with(v.clone(), "judgedRole", Value::Null);
    assert_eq!(asked(no_role).err(), Some(NotAsked::NoRole));
    let handed = with(
        v,
        "handed",
        json!({ "via": "agent", "roles": [role(10)], "accepted": "yes" }),
    );
    assert_eq!(asked(handed).err(), Some(NotAsked::StartUnknown));
}

#[test]
fn unknown_outside_answers_the_same_as_yes() {
    let answer = |outside: &str, seen: &str| {
        let a = asked(with(role_facts(), "outside", json!(outside))).unwrap();
        Allow::asked(a, doors(json!([host(seen)])), &ask()).err()
    };
    for seen in ["registry", "read_known", "new", "never heard"] {
        let yes = answer("yes", seen);
        assert_eq!(answer("unknown", seen), yes, "{seen}");
        assert_eq!(answer("perhaps", seen), yes, "{seen}");
        assert_eq!(answer("no", seen), None, "{seen}");
    }
    assert_eq!(answer("yes", "new"), Some(NeedsCard::NewHostWithOutside));
    assert_eq!(
        answer("yes", "never heard"),
        Some(NeedsCard::NewHostWithOutside)
    );
    assert_eq!(answer("yes", "registry"), None);
    assert_eq!(answer("yes", "read_known"), None);
}

#[test]
fn asker_and_outside_cannot_come_with_the_question() {
    let q = json!({
        "act": { "kind": "shell", "line": "ls" },
        "place": "/work", "turnDir": "/work",
        "lane": { "harness": "h", "credential": "api_key", "mode": "auto" },
        "can": { "backstop": "box", "waitSecs": 0, "rewrite": true },
    });
    assert!(serde_json::from_value::<Ask>(q.clone()).is_ok());
    for (k, v) in work_facts().as_object().unwrap() {
        assert!(
            serde_json::from_value::<Ask>(with(q.clone(), k, v.clone())).is_err(),
            "{k}"
        );
    }
    let mut act = q.clone();
    act["act"]["by"] = json!(uid(4));
    assert!(serde_json::from_value::<Ask>(act).is_err());
    let odd = with(q, "act", json!({ "kind": "teleport" }));
    assert!(serde_json::from_value::<Ask>(odd).is_err());
}

#[test]
fn unknown_mode_may_not_write() {
    let mode = |s: &str| {
        serde_json::from_value::<Mode>(json!(s))
            .unwrap()
            .may_write()
    };
    assert!(mode("auto"));
    assert!(!mode("read_only"));
    assert!(!mode("yolo"));
}

/* ───────────── 연결 ───────────── */

#[test]
fn connection_opens_only_when_everything_is_known() {
    let mut open = vec![];
    for view in ["requests", "blind", "?"] {
        for access in ["read_only", "read_write", "?"] {
            for risk in ["by_person", "not_chosen", "?"] {
                let d = doors(json!([conn(view, access, risk)]));
                let a = asked(work_facts()).unwrap();
                match Allow::asked(a, d, &ask()) {
                    Ok(_) => open.push(format!("{view} {access} {risk}")),
                    Err(e) => assert_eq!(e, NeedsCard::Connection),
                }
            }
        }
    }
    assert_eq!(
        open,
        [
            "requests read_only by_person",
            "requests read_only not_chosen",
            "requests read_write by_person",
            "requests read_write not_chosen",
            "blind read_only by_person",
            "blind read_only not_chosen",
            "blind read_write by_person",
        ]
    );
}

#[test]
fn connection_has_no_place_for_a_login() {
    let good = conn("requests", "read_only", "not_chosen");
    assert!(serde_json::from_value::<DoorSpec>(good.clone()).is_ok());
    for key in [
        "login",
        "token",
        "password",
        "kubeconfig",
        "path",
        "headers",
    ] {
        let v = with(good.clone(), key, json!("x"));
        assert!(serde_json::from_value::<DoorSpec>(v).is_err(), "{key}");
    }
    // 남은 글자 칸은 id 뿐이고 UUID 만 받는다.
    let v = with(good.clone(), "id", json!("ghp_notarealtoken"));
    assert!(serde_json::from_value::<DoorSpec>(v).is_err());
    let mut keys: Vec<_> = good.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["access", "id", "kind", "risk", "version", "view"]);
    for key in ["id", "version", "view", "access", "risk"] {
        let mut v = good.clone();
        v.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<DoorSpec>(v).is_err(), "{key}");
    }
}

#[test]
fn connection_does_not_share_a_box_with_a_new_host_or_a_secret() {
    let c = conn("requests", "read_only", "not_chosen");
    let both = |other: Value| {
        let specs = serde_json::from_value(json!([other, c.clone()])).unwrap();
        Doors::check(specs, &closed()).err()
    };
    assert_eq!(both(host("new")), Some(DoorRefused::ConnectionWithNewHost));
    assert_eq!(both(host("???")), Some(DoorRefused::ConnectionWithNewHost));
    assert_eq!(both(secret()), Some(DoorRefused::ConnectionWithSecret));
    assert_eq!(both(host("registry")), None);
    // 카드에 적어도 같다.
    let scope = json!({ "kind": "doors", "doors": [c.clone(), secret()] });
    assert_eq!(
        approval(scope).err(),
        Some(PinRefused::Door(DoorRefused::ConnectionWithSecret))
    );
}

/* ───────────── 목적지와 파일 ───────────── */

#[test]
fn closed_hosts_cannot_become_doors() {
    let make = |name: &str| Host::new(name, 443, SendCap(NonZeroU64::MIN), Seen::ReadKnown);
    for name in [
        "localhost",
        "LOCALHOST",
        "db.localhost",
        "printer.local",
        "metadata.google.internal",
        "nas",
        "x.home.arpa",
        "127.0.0.1",
        "10.1.2.3",
        "172.20.0.1",
        "192.168.0.1",
        "169.254.169.254",
        "100.100.1.1",
        "0.0.0.0",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "[::1]",
        "::ffff:10.0.0.1",
        "64:ff9b::a00:1",
        "2002:a00:1::",
        "168.63.129.16",
        "2001:0:1::",
        "fd00::1",
        "fe80::1",
        "ff02::1",
        "::",
    ] {
        assert_eq!(make(name).err(), Some(DoorRefused::ClosedHost), "{name}");
    }
    for name in [
        "",
        ".",
        "example.com.",
        "a..example.com",
        "127.1",
        "0x7f.1",
        "0177.0.0.1",
        "2130706433.0",
        "user@example.com",
        "example.com/path",
        "example.com:80",
        "-a.example.com",
        "ex ample.com",
        "fe80::1%en0",
    ] {
        assert_eq!(make(name).err(), Some(DoorRefused::BadHost), "{name}");
    }
    for name in [
        "example.com",
        "Files.Example.com",
        "93.184.216.34",
        "168.63.129.17",
        "2606:4700::1111",
    ] {
        assert!(make(name).is_ok(), "{name}");
    }
    assert_eq!(
        Host::new("example.com", 0, SendCap(NonZeroU64::MIN), Seen::New).err(),
        Some(DoorRefused::BadHost)
    );
}

#[test]
fn host_needs_a_cap() {
    for cap in [json!(0), Value::Null, json!(-1), json!("all")] {
        assert!(serde_json::from_value::<DoorSpec>(with(host("new"), "cap", cap)).is_err());
    }
    let mut v = host("new");
    v.as_object_mut().unwrap().remove("cap");
    assert!(serde_json::from_value::<DoorSpec>(v).is_err());
}

#[test]
fn closed_files_cannot_become_doors() {
    let read = |p: &str| door(json!({ "kind": "readPath", "path": p, "file": "file" })).err();
    for p in [
        // 홈의 숨김 파일과 그것을 품은 폴더
        "/home/u/.aws/credentials",
        "/home/u/.npmrc",
        "/home/u/.zsh_history",
        "/home/u/.kube/config",
        "/home/u/.config/app/x",
        "/home/u/notes/.env",
        "/home/u",
        "/home",
        "/",
        // 늘 닫힌 곳과 그것을 품은 폴더, 대소문자
        "/srv/operator",
        "/srv/operator/state.json",
        "/srv",
        "/srv/agents",
        "/SRV/Operator/x",
        "/srv/agents/other/file",
        "/proc/1/environ",
        "/dev/disk0",
        "/run/docker.sock",
        "/var/run/docker.sock",
        "/private/var/run/x",
        "/var",
        "/sys/x",
        // 홈 밖의 자격
        "/root/.ssh/id_ed25519",
        "/opt/x/.netrc",
        "/opt/x/.git-credentials",
        "/opt/.docker/config.json",
        "/opt/x/.aws/config",
        "/opt/.config/gh/hosts.yml",
        "/Users/a/Library/Keychains/login",
        "/etc/kubernetes/admin.conf",
        "/private/etc/kubernetes/admin.conf",
        "/etc/rancher/k3s/k3s.yaml",
        "/var/lib/rancher/k3s/server/token",
        "/var/lib/kubelet/config.json",
        "/tmp/krb5cc_1000",
        "/private/tmp/krb5cc_501",
        "/opt/x/.dockercfg",
        "/opt/x/.config/containers/auth.json",
        "/opt/x/.config/hub",
        "/opt/x/.local/share/keyrings/login.keyring",
        // 다른 사용자의 홈
        "/home/user2/.claude/.credentials.json",
        "/home/user2/notes/.env",
        "/Users/b/.zsh_history",
        "/root/.bash_history",
        "/private/var/root/.zsh_history",
        // 맥의 Library 와, 같은 홈을 가리키는 다른 경로
        "/home/u/Library/Cookies/Cookies.binarycookies",
        "/Users/b/Library/Application Support/Browser/Cookies",
        "/System/Volumes/Data/Users/u/notes.txt",
        "/System/Volumes/Data/srv/operator/x",
        "/.vol/1/2",
    ] {
        assert_eq!(read(p), Some(DoorRefused::ClosedPath), "{p}");
    }
    for p in [
        "",
        "notes.txt",
        "~/x",
        "/a/../home/u/.ssh",
        "/a/./b",
        "/a//b",
        "/a/",
        "/a\0b",
    ] {
        assert_eq!(read(p), Some(DoorRefused::BadPath), "{p:?}");
    }
    for p in [
        "/home/u/notes/a.txt",
        "/etc/hosts",
        "/var/log/app.log",
        "/srv/data/a",
        "/home/user2/a",
        "/home/u/notes/library/a.txt",
        "/usr/share/library/a",
        "/etc/rancher.txt",
        "/private/var/log/app.log",
        "/System/Library/a.plist",
    ] {
        assert_eq!(read(p), None, "{p}");
    }
}

#[test]
fn only_a_plain_file_becomes_a_read_door() {
    let read =
        |p: &str, kind: &str| door(json!({ "kind": "readPath", "path": p, "file": kind })).err();
    for p in ["/home/user2", "/opt", "/tmp", "/srv/data", "/etc/hosts"] {
        for kind in ["dir", "link", "socket", "unknown"] {
            assert_eq!(read(p, kind), Some(DoorRefused::NotFile), "{p} {kind}");
        }
    }
    assert_eq!(read("/etc/hosts", "file"), None);
    let no_kind = json!({ "kind": "readPath", "path": "/etc/hosts" });
    assert!(serde_json::from_value::<DoorSpec>(no_kind).is_err());
    // 카드에 적어도 같다.
    let folder = json!({ "kind": "readPath", "path": "/opt", "file": "dir" });
    assert_eq!(
        approval(json!({ "kind": "doors", "doors": [folder] })).err(),
        Some(PinRefused::Door(DoorRefused::NotFile))
    );
}

#[test]
fn closed_list_needs_real_absolute_paths() {
    assert!(Closed::new("", []).is_err());
    assert!(Closed::new("/", []).is_err());
    assert!(Closed::new("/home/u", ["operator"]).is_err());
}

#[test]
fn unknown_doors_are_refused() {
    for v in [
        json!({ "kind": "all" }),
        json!({ "kind": "network", "net": "internet" }),
        json!({ "kind": "socket", "path": "/x" }),
        json!({ "name": "example.com" }),
        with(host("new"), "net", json!("all")),
    ] {
        assert!(
            serde_json::from_value::<DoorSpec>(v.clone()).is_err(),
            "{v}"
        );
    }
}

/* ───────────── 허락이 미치는 곳 ───────────── */

#[test]
fn secret_opens_only_with_a_card() {
    let d = doors(json!([secret()]));
    assert_eq!(
        Allow::asked(asked(work_facts()).unwrap(), d.clone(), &ask()),
        Err(NeedsCard::Secret)
    );
    let a = approval(json!({ "kind": "doors", "doors": [secret()] })).unwrap();
    let allow = Allow::approved(a, &ask());
    assert_eq!(allow.reach().doors(), &d);
    assert_eq!(allow.reach().pin(), &Pin::None);
}

#[test]
fn bases_that_do_not_name_doors_open_none() {
    let line = serde_json::from_value(json!({ "id": uid(50) })).unwrap();
    for allow in [
        Allow::approved(approval(json!({ "kind": "box" })).unwrap(), &ask()),
        Allow::mandated(line, &ask()),
        Allow::policy(PolicyLine::TurnDirWrite, &ask()),
    ] {
        assert!(allow.reach().doors().is_empty(), "{allow:?}");
        assert_eq!(allow.reach().pin(), &Pin::None, "{allow:?}");
    }
}

#[test]
fn unknown_approval_scope_is_refused() {
    for scope in [
        json!({ "kind": "outside" }),
        json!({ "kind": "box", "doors": [host("new")] }),
        json!({ "kind": "prefix", "pin": pin() }),
        json!({}),
    ] {
        let v = json!({ "id": uid(40), "scope": scope });
        assert!(
            serde_json::from_value::<ApprovalFacts>(v.clone()).is_err(),
            "{v}"
        );
    }
}

#[test]
fn approved_command_opens_nothing_by_default() {
    let a = approval(json!({ "kind": "command", "pin": pin() })).unwrap();
    let allow = Allow::approved(a, &ask());
    assert!(allow.reach().doors().is_empty());
    let Pin::Pinned(p) = allow.reach().pin() else {
        panic!("not pinned");
    };
    assert_eq!(p.command(), "make deploy");
    assert!(p.logins().is_empty());
    assert!(p.results().is_empty());
}

#[test]
fn approved_command_is_checked() {
    let check = |key: &str, val: Value| {
        approval(json!({ "kind": "command", "pin": with(pin(), key, val) })).err()
    };
    let login =
        |path: &str, file: &str| json!([{ "path": path, "file": file, "digest": digest() }]);
    assert_eq!(check("command", json!("  ")), Some(PinRefused::BadCommand));
    assert_eq!(check("place", json!("app")), Some(PinRefused::BadPlace));
    assert_eq!(
        check("place", json!("/work/../etc")),
        Some(PinRefused::BadPlace)
    );
    for r in ["../x", "/abs", "a/../b", "", "a//b"] {
        assert_eq!(
            check("results", json!([r])),
            Some(PinRefused::BadResult),
            "{r}"
        );
    }
    assert_eq!(check("results", json!(["dist/app.js"])), None);

    assert_eq!(check("logins", login("/home/u/.kube/config", "file")), None);
    // 읽기 문으로는 닫혀 있어도, 카드에 파일 하나를 적으면 로그인으로 쓸 수 있다.
    assert_eq!(
        check("logins", login("/etc/rancher/k3s/k3s.yaml", "file")),
        None
    );
    for kind in ["dir", "link", "unknown", "folder"] {
        assert_eq!(
            check("logins", login("/home/u/.kube", kind)),
            Some(PinRefused::LoginNotFile),
            "{kind}"
        );
    }
    for path in [
        "/home/u/.ssh/id_ed25519",
        "/home/u/.config/gh/hosts.yml",
        "/home/u/.docker/config.json",
        "/home/u/.git-credentials",
        "/home/u/.config/containers/auth.json",
        "/home/u/.config/hub",
        "/home/u/.dockercfg",
        "/home/u/.local/share/keyrings/login.keyring",
        "/Users/a/Library/Application Support/glab-cli/config.yml",
        "/System/Volumes/Data/Users/a/.ssh/id_ed25519",
        "/srv/operator/key",
    ] {
        assert_eq!(
            check("logins", login(path, "file")),
            Some(PinRefused::Door(DoorRefused::ClosedPath)),
            "{path}"
        );
    }
    assert_eq!(
        check("logins", login("/home/u/.kube/", "file")),
        Some(PinRefused::Door(DoorRefused::BadPath))
    );
}

#[test]
fn approved_command_needs_its_digests() {
    for key in ["command", "place", "filesDigest"] {
        let mut v = pin();
        v.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<PinSpec>(v).is_err(), "{key}");
    }
    let bad = with(pin(), "filesDigest", json!("abc"));
    assert!(serde_json::from_value::<PinSpec>(bad).is_err());
    let no_digest = with(pin(), "logins", json!([{ "path": "/a", "file": "file" }]));
    assert!(serde_json::from_value::<PinSpec>(no_digest).is_err());
}

#[test]
fn card_reason_follows_the_refused_door() {
    assert_eq!(CardWhy::from(NeedsCard::Secret), CardWhy::Secret);
    assert_eq!(CardWhy::from(NeedsCard::Connection), CardWhy::Connection);
    assert_eq!(
        CardWhy::from(NeedsCard::NewHostWithOutside),
        CardWhy::NewHostWithOutside
    );
}
