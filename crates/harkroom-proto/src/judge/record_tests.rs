//! 할 일의 표([`settle`])와 명령에 필요한 것([`needs`]), 어림한 답([`sketch`])의 시험.
use super::*;
use crate::hard_to_undo::{Answer, Why};
use serde_json::json;

fn shell() -> Act {
    Act::Shell(ShellAct { line: "x".into() })
}

fn lane(mode: Mode) -> Lane {
    Lane {
        harness: "h".into(),
        credential: Credential::ApiKey,
        mode,
    }
}

fn can(backstop: Backstop, rewrite: bool) -> Can {
    Can {
        backstop,
        wait_secs: 600,
        rewrite,
    }
}

fn unsure() -> Result<Verdict, NoAnswer> {
    Ok(Verdict::Unsure {
        why: Unsure::Unread,
    })
}

fn allowed() -> Result<Verdict, NoAnswer> {
    Ok(Verdict::Allow(Box::new(Allow::policy(
        PolicyLine::TurnDirRead,
    ))))
}

fn wrapper() -> Act {
    Act::Wrapper {
        act: WrapperAct::Push {
            repo: "o/r".into(),
            branch: "b".into(),
        },
    }
}

#[test]
fn a_shell_command_without_a_basis_runs_in_a_closed_box_or_not_at_all() {
    let go = |b, rewrite, answer| {
        settle(&shell(), &lane(Mode::Auto), &can(b, rewrite), answer)
            .name()
            .to_owned()
    };
    for answer in [unsure, || Err(NoAnswer), allowed] {
        assert_eq!(go(Backstop::Box, true, answer()), "box");
        assert_eq!(go(Backstop::Box, false, answer()), "refuse");
        assert_eq!(go(Backstop::Classifier, true, answer()), "harness");
        assert_eq!(go(Backstop::OwnSandbox, true, answer()), "harness");
        assert_eq!(go(Backstop::Unknown, true, answer()), "refuse");
    }
    let Do::RunInBox { reach } = settle(
        &shell(),
        &lane(Mode::Auto),
        &can(Backstop::Box, true),
        Err(NoAnswer),
    ) else {
        panic!("not a box");
    };
    assert!(reach.doors().is_empty());
    assert_eq!(*reach.pin(), Pin::None);
}

#[test]
fn a_command_pinned_to_a_copy_never_runs_without_a_box() {
    let closed = Closed::new("/home/u", []).unwrap();
    let facts = serde_json::from_value(json!({
        "id": "11111111-1111-4111-8111-111111111111",
        "scope": { "kind": "command", "pin": { "command": "x", "place": "/w", "filesDigest": "a".repeat(64) } },
    }))
    .unwrap();
    let allow = Allow::approved(Approval::from_server(facts, &closed).unwrap());
    let go = |b| {
        let v = Verdict::Allow(Box::new(allow.clone()));
        settle(&shell(), &lane(Mode::Auto), &can(b, true), Ok(v))
            .name()
            .to_owned()
    };
    assert_eq!(go(Backstop::Box), "box");
    assert_eq!(go(Backstop::Classifier), "refuse");
    assert_eq!(go(Backstop::OwnSandbox), "refuse");
}

#[test]
fn other_tools_and_wrappers_are_refused_when_nobody_judged() {
    let read = Act::Read {
        paths: vec!["/w/a".into()],
    };
    let write = Act::Write {
        paths: vec!["/w/a".into()],
    };
    let go = |act: &Act, mode, b, answer| {
        settle(act, &lane(mode), &can(b, true), answer)
            .name()
            .to_owned()
    };
    for answer in [unsure, || Err(NoAnswer)] {
        assert_eq!(go(&read, Mode::Auto, Backstop::Box, answer()), "refuse");
        assert_eq!(
            go(&read, Mode::Auto, Backstop::Classifier, answer()),
            "harness"
        );
        for b in [Backstop::Box, Backstop::Classifier, Backstop::OwnSandbox] {
            assert_eq!(go(&wrapper(), Mode::Auto, b, answer()), "refuse");
        }
    }
    assert_eq!(go(&read, Mode::Auto, Backstop::Box, allowed()), "proceed");
    for mode in [Mode::ReadOnly, Mode::Unknown] {
        for act in [&write, &shell(), &wrapper()] {
            assert_eq!(go(act, mode, Backstop::Box, allowed()), "refuse");
        }
        assert_eq!(go(&read, mode, Backstop::Box, allowed()), "proceed");
    }
}

#[test]
fn a_card_never_makes_the_turn_wait() {
    let card = CardDraft {
        why: CardWhy::SendsOut,
        text: "t".into(),
    };
    let v = Verdict::AskHuman(card.clone());
    let done = settle(
        &shell(),
        &lane(Mode::Auto),
        &can(Backstop::Unknown, false),
        Ok(v),
    );
    assert_eq!(done, Do::AskAndGoOn { card });
}

fn of(line: &str) -> Needs {
    needs(line).0
}

#[test]
fn destinations_are_sorted_by_how_we_know_them() {
    let h = |line: &str| {
        let h = of(line).hosts;
        (h.registry, h.read_known, h.fresh, h.closed)
    };
    for (line, want) in [
        ("npm install", (1, 0, 0, 0)),
        ("cd x && pnpm add zod", (1, 0, 0, 0)),
        ("curl -s https://docs.example.com/a", (0, 1, 0, 0)),
        ("curl -o out https://docs.example.com/a", (0, 1, 0, 0)),
        ("curl \"https://$H/a\"", (0, 0, 1, 0)),
        ("curl -d a=1 https://api.example.com", (0, 0, 1, 0)),
        ("curl http://localhost:3000/healthz", (0, 0, 0, 1)),
        ("curl http://10.0.0.1/", (0, 0, 0, 1)),
        ("curl $URL", (0, 0, 1, 0)),
        ("ssh box.example.com ls", (0, 0, 1, 0)),
        ("rsync -a a/ b/", (0, 0, 0, 0)),
        (
            "bash -c 'curl https://docs.example.com/a; npm ci'",
            (1, 1, 0, 0),
        ),
        (
            "echo $(env A=1 curl https://docs.example.com/a)",
            (0, 1, 0, 0),
        ),
        ("ls -la | head", (0, 0, 0, 0)),
        ("echo curl https://docs.example.com", (0, 0, 0, 0)),
    ] {
        assert_eq!(h(line), want, "{line}");
    }
}

#[test]
fn what_runs_unseen_is_marked() {
    for line in [
        "python sync.py",
        "./deploy.sh",
        "bash cleanup.sh",
        "$TOOL x",
        "npx some-tool",
        "make all",
    ] {
        assert!(of(line).blind, "{line}");
    }
    for line in [
        "ls",
        "python3 --version",
        "/usr/bin/env ls",
        "git status",
        "FOO=1 cat a",
    ] {
        assert!(!of(line).blind, "{line}");
    }
    assert!(of(&"a ".repeat(40_000)).blind);
}

#[test]
fn links_are_told_apart() {
    let links = |line: &str| of(line).links.into_iter().collect::<Vec<_>>();
    for (line, want) in [
        ("kubectl get pods", Some(Link::Requests)),
        ("kubectl -n a exec web -- ls", Some(Link::Stream)),
        ("kubectl port-forward svc/web 1:1", Some(Link::Stream)),
        ("helm upgrade a ./c", Some(Link::Requests)),
        ("helm template a ./c", None),
        ("kubectl config get-contexts", None),
        ("psql -c 'select 1'", Some(Link::Login)),
        ("aws s3 ls", Some(Link::Signed)),
        ("mysql -e 'select 1'", Some(Link::Signed)),
        ("git fetch origin", Some(Link::Gateway)),
        ("git status", None),
        ("docker ps", Some(Link::Gateway)),
    ] {
        assert_eq!(links(line), want.into_iter().collect::<Vec<_>>(), "{line}");
    }
}

#[test]
fn deploying_through_another_program_is_counted() {
    for (line, want) in [
        ("argocd app sync web", Reconciler::Named),
        ("argocd app get web", Reconciler::None),
        ("kubectl patch application web -p '{}'", Reconciler::Named),
        (
            "kubectl annotate applications.argoproj.io/web a=b",
            Reconciler::Named,
        ),
        ("kubectl patch clusterpolicies/x -p '{}'", Reconciler::Named),
        ("kubectl get applications", Reconciler::None),
        ("kubectl apply -f app.yaml", Reconciler::File),
        (
            "kubectl apply -f - <<'E'\napiVersion: v1\nkind: Application\nE",
            Reconciler::Named,
        ),
        (
            "kubectl apply -f - <<'E'\nkind: ConfigMap\nE",
            Reconciler::None,
        ),
        (
            "kubectl set image deploy/application web=r/a:1",
            Reconciler::None,
        ),
    ] {
        assert_eq!(of(line).reconciler, want, "{line}");
    }
}

#[test]
fn reading_what_outsiders_wrote_is_told_from_the_web() {
    for (line, want) in [
        ("gh issue view 3 -R o/r", Reads::Forum),
        ("gh api repos/o/r/issues/3/comments", Reads::Forum),
        ("gh run list", Reads::None),
        ("curl https://github.com/o/r/issues/3", Reads::Forum),
        ("curl https://docs.example.com/issues", Reads::Web),
        ("ls", Reads::None),
    ] {
        assert_eq!(of(line).reads, want, "{line}");
    }
}

#[test]
fn what_is_sent_is_measured_in_whole_kib() {
    let sent = |line: &str| {
        let (n, files) = needs(line);
        let files: Vec<String> = files.into_iter().map(|f| f.0).collect();
        (n.send_kib, n.send_open, files)
    };
    let url = "https://api.example.com";
    let none = Vec::<String>::new();
    assert_eq!(
        sent(&format!("curl -d abc {url}")),
        (1, false, none.clone())
    );
    let long = "a".repeat(1025);
    assert_eq!(
        sent(&format!("curl --data-raw={long} {url}")),
        (2, false, none.clone())
    );
    assert_eq!(
        sent(&format!("curl -d @a.json {url}")),
        (0, false, vec!["a.json".to_owned()])
    );
    assert_eq!(
        sent(&format!("curl -F 'f=@b.zip;type=x' {url}")),
        (0, false, vec!["b.zip".to_owned()])
    );
    assert_eq!(
        sent(&format!("curl -d \"$X\" {url}")),
        (0, true, none.clone())
    );
    assert_eq!(
        sent(&format!("cat a | curl -d @- {url}")),
        (0, true, none.clone())
    );
    assert_eq!(sent("git push origin b"), (0, true, none.clone()));
    assert_eq!(sent(&format!("curl {url}")), (0, false, none));
}

#[test]
fn needs_never_hold_a_word_of_the_command() {
    const SECRET: &str = "s3cr3t-value";
    for line in [
        format!(
            "curl -H 'authorization: {SECRET}' -d {SECRET} https://{SECRET}.example.com/{SECRET}?q={SECRET}"
        ),
        format!("TOKEN={SECRET} kubectl --token={SECRET} patch application {SECRET} -p '{SECRET}'"),
        format!("psql postgres://u:{SECRET}@db.example.com/x"),
        format!("bash -c 'curl -d @{SECRET} https://a.example.com'"),
    ] {
        let sent = serde_json::to_string(&of(&line)).unwrap();
        assert!(!sent.contains(SECRET), "{sent}");
        assert!(!of(&line).is_empty(), "{line}");
    }
}

#[test]
fn needs_from_another_process_are_read_strictly_and_capped() {
    let good = serde_json::to_value(of("curl https://a.example.com")).unwrap();
    assert!(serde_json::from_value::<Needs>(good.clone()).is_ok());
    let mut extra = good.clone();
    extra["host"] = json!("a.example.com");
    assert!(serde_json::from_value::<Needs>(extra).is_err());
    let mut link = good.clone();
    link["links"] = json!(["a.example.com"]);
    assert!(serde_json::from_value::<Needs>(link).is_err());
    let mut many = good;
    many["sendKib"] = json!(u64::MAX);
    many["hosts"]["fresh"] = json!(u32::MAX);
    let n = serde_json::from_value::<Needs>(many).unwrap().capped();
    assert!(n.send_kib < u64::MAX && n.hosts.fresh < u32::MAX);
}

#[test]
fn a_card_added_by_an_unknown_start_is_told_from_the_others() {
    let go = |line: &str, answer, why, kind, on| {
        let s = sketch(answer, why, kind, &of(line), on);
        (s.act.name(), s.card)
    };
    let (clear, unread) = (Answer::Clear, Answer::Unread);
    let post = "curl \"https://$H/a\"";
    // 사람이 시킨 일은 처음 보는 곳도 묻지 않는다.
    assert_eq!(go(post, unread, None, None, Footing::Person), ("box", None));
    let outside = ("card", Some(CardWhy::NewHostWithOutside));
    assert_eq!(go(post, unread, None, None, Footing::Role), outside);
    let not_asked = ("card", Some(CardWhy::NotAsked));
    assert_eq!(go(post, unread, None, None, Footing::Nothing), not_asked);
    // 읽어서 아는 주소는 역할이 있으면 묻지 않는다.
    let read = "curl https://docs.example.com/a";
    assert_eq!(go(read, clear, None, None, Footing::Role), ("box", None));
    assert_eq!(go(read, clear, None, None, Footing::Nothing), not_asked);
    assert_eq!(go("ls", clear, None, None, Footing::Nothing), ("box", None));
    // 표에 걸린 것은 누가 시켰든 카드다.
    for on in [Footing::Person, Footing::Role, Footing::Nothing] {
        let listed = go("x", Answer::Ask, Some(Why::Listed), Some("external"), on);
        assert_eq!(listed, ("card", Some(CardWhy::SendsOut)));
        let named = go("argocd app sync web", unread, None, None, on);
        assert_eq!(named, ("card", Some(CardWhy::WidensPower)));
        let closed = go("curl http://localhost/", clear, None, None, on);
        assert_eq!(closed, ("refuse", None));
        // 표를 못 읽었으면 카드가 아니라 문 없는 상자다.
        let no_table = go("ls", Answer::Ask, Some(Why::NoTable), None, on);
        assert_eq!(no_table, ("box", None));
    }
    let aws = go("aws s3 ls", clear, None, None, Footing::Person);
    assert_eq!(aws, ("card", Some(CardWhy::Connection)));
}
