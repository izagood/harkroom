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

fn ask(act: &Act, mode: Mode, can: Can) -> Ask {
    Ask {
        act: act.clone(),
        place: "/w".into(),
        turn_dir: "/w".into(),
        lane: lane(mode),
        can,
    }
}

fn unsure(_: &Ask) -> Result<Verdict, NoAnswer> {
    Ok(Verdict::Unsure {
        why: Unsure::Unread,
    })
}

fn allowed(ask: &Ask) -> Result<Verdict, NoAnswer> {
    Ok(Verdict::Allow(Box::new(Allow::policy(
        PolicyLine::TurnDirRead,
        ask,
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
    type Answer = fn(&Ask) -> Result<Verdict, NoAnswer>;
    let go = |b, rewrite, answer: Answer| {
        let ask = ask(&shell(), Mode::Auto, can(b, rewrite));
        settle(&ask, answer(&ask)).name()
    };
    for answer in [unsure, |_: &Ask| Err(NoAnswer), allowed] {
        assert_eq!(go(Backstop::Box, true, answer), "box");
        assert_eq!(go(Backstop::Box, false, answer), "refuse");
        assert_eq!(go(Backstop::Classifier, true, answer), "harness");
        assert_eq!(go(Backstop::OwnSandbox, true, answer), "harness");
        assert_eq!(go(Backstop::Unknown, true, answer), "refuse");
    }
    let Do::RunInBox { reach } = settle(
        &ask(&shell(), Mode::Auto, can(Backstop::Box, true)),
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
    let facts: ApprovalFacts = serde_json::from_value(json!({
        "id": "11111111-1111-4111-8111-111111111111",
        "scope": { "kind": "command", "pin": { "command": "x", "place": "/w", "filesDigest": "a".repeat(64) } },
    }))
    .unwrap();
    let approval = Approval::from_server(facts, &closed).unwrap();
    let go = |b| {
        let ask = ask(&shell(), Mode::Auto, can(b, true));
        let v = Verdict::Allow(Box::new(Allow::approved(approval.clone(), &ask)));
        settle(&ask, Ok(v)).name()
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
    type Answer = fn(&Ask) -> Result<Verdict, NoAnswer>;
    let go = |act: &Act, mode, b, answer: Answer| {
        let ask = ask(act, mode, can(b, true));
        settle(&ask, answer(&ask)).name()
    };
    for answer in [unsure, |_: &Ask| Err(NoAnswer)] {
        assert_eq!(go(&read, Mode::Auto, Backstop::Box, answer), "refuse");
        assert_eq!(
            go(&read, Mode::Auto, Backstop::Classifier, answer),
            "harness"
        );
        for b in [Backstop::Box, Backstop::Classifier, Backstop::OwnSandbox] {
            assert_eq!(go(&wrapper(), Mode::Auto, b, answer), "refuse");
        }
    }
    assert_eq!(go(&read, Mode::Auto, Backstop::Box, allowed), "proceed");
    for mode in [Mode::ReadOnly, Mode::Unknown] {
        for act in [&write, &shell(), &wrapper()] {
            assert_eq!(go(act, mode, Backstop::Box, allowed), "refuse");
        }
        assert_eq!(go(&read, mode, Backstop::Box, allowed), "proceed");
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
        &ask(&shell(), Mode::Auto, can(Backstop::Unknown, false)),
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
fn the_kind_is_found_wherever_the_options_are() {
    for line in [
        "kubectl patch -n argocd application web",
        "kubectl patch -nargocd --type merge application web -p '{}'",
        "kubectl annotate --overwrite application web a=b",
        "kubectl -n argocd annotate --overwrite application/web a=b",
        "kubectl --token=x --context c delete --wait=false application web",
        "kubectl label deploy/web application/web a=b",
        "kubectl delete cm,application web",
        "kubectl delete --new-option application web",
        "kubectl --new-option x delete application web",
        "kubectl set subject -n a rolebinding x --user=u",
        "kubectl set serviceaccount deployment web admin",
        "kubectl create -n a role x --verb=get --resource=pods",
        "kubectl scale --replicas=0 rollout/web",
        "kubectl replace --raw /apis/argoproj.io/v1alpha1/namespaces/a/applications/web -f a.json",
        "oc patch application web -p '{}'",
        "sudo -u bob kubectl patch application web",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::Named, "{line}");
    }
    for line in [
        "kubectl patch -n argocd deployment application",
        "kubectl delete pod -l app=application",
        "kubectl label deploy/web example.com/application=a",
        "kubectl create secret generic application --from-literal=a=b",
        "kubectl rollout restart -n a deployment/web",
        "kubectl rollout status rollout/web",
        "kubectl logs -f application",
        "kubectl get -n argocd applications",
        "kubectl patch -h",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::None, "{line}");
    }
}

#[test]
fn a_kind_we_do_not_know_is_unknown_and_not_none() {
    for line in [
        "kubectl patch widget web -p '{}'",
        "kubectl patch services.serving.example.com web -p '{}'",
        "kubectl patch $KIND web -p '{}'",
        "kubectl patch $KIND/web -p '{}'",
        "kubectl delete all --all",
        "kubectl $VERB deploy web",
        "kubectl patch --new-option deploy web",
        "kubectl promote web",
        "kubectl create --raw /apis/example.com/v1/widgets",
        "kubectl apply -f - <<'E'\nkind: Widget\nE",
        "kubectl apply -f - <<'E'\napiVersion: serving.example.com/v1\nkind: Service\nE",
        "kubectl apply -f - <<E\napiVersion: v1\nkind: ConfigMap\n---\n$MORE\nE",
        "kubectl apply -f - <<E\napiVersion: v1\nkind: $KIND\nE",
        "kubectl apply -f - <<'E'\n{\"kind\":\n\"Application\"}\nE",
        "argocd admin import -",
        "argocd app $VERB web",
        "flux something web",
        "helm secrets upgrade web ./c",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::Unknown, "{line}");
    }
    for line in [
        "helm upgrade --install web ./c",
        "helm -n a rollback web 1",
        "kubectl apply -k overlays/a",
        "cat a.yaml | kubectl apply -f -",
        "kubectl apply -f a.yaml -f - <<'E'\nkind: ConfigMap\nE",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::File, "{line}");
    }
    for line in [
        "helm list",
        "helm -n a get values web",
        "helm template a ./c",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::None, "{line}");
    }
}

#[test]
fn every_kind_and_short_name_is_read() {
    for word in "app appset appproj ks hr gitrepo helmrepo ocirepo es ces ss css cert cr wf cwf wftmpl cpol pol xrd \
         rollout clusterworkflowtemplate sensor eventsource helmchart bucket imageupdateautomation imagepolicy \
         imagerepository receiver helmchartconfig bundle subscription installplan catalogsource provider \
         providerconfig task pipeline clusterpushsecret secretproviderclass vaultconnection vaultpkisecret policy \
         policyexception peerauthentication requestauthentication envoyfilter role rolebinding clusterrole \
         clusterrolebinding serviceaccount validatingwebhookconfiguration mutatingwebhookconfiguration apiservice"
        .split_whitespace()
    {
        let line = format!("kubectl delete -n a {word} web");
        assert_eq!(of(&line).reconciler, Reconciler::Named, "{line}");
    }
    // 복수, 판과 그룹을 붙인 이름.
    for word in [
        "policies",
        "secretproviderclasses",
        "Applications",
        "newkinds.argoproj.io",
        "newkinds.v1.source.toolkit.fluxcd.io",
        "rolebindings.v1.rbac.authorization.k8s.io",
        "newkinds.eks.aws.crossplane.io",
    ] {
        let line = format!("kubectl delete {word} web");
        assert_eq!(of(&line).reconciler, Reconciler::Named, "{line}");
    }
    for word in [
        "deployments.v1.apps",
        "deploy",
        "ingresses",
        "networkpolicies",
        "storageclasses.storage.k8s.io",
        "cm",
        "endpoints",
        "limits",
    ] {
        let line = format!("kubectl delete {word} web");
        assert_eq!(of(&line).reconciler, Reconciler::None, "{line}");
    }
    // 그룹은 끝이 통째로 같아야 한다.
    let near = of("kubectl delete applications.notargoproj.io web");
    assert_eq!(near.reconciler, Reconciler::Unknown);
}

#[test]
fn resources_written_in_the_line_are_read_by_kind_and_group() {
    let apply = |text: &str| of(&format!("kubectl apply -f - <<'E'\n{text}\nE")).reconciler;
    for text in [
        "kind: Application # web",
        "kind: \"Application\" # web",
        "apiVersion: argoproj.io/v1alpha1\nkind: NewKind",
        "apiVersion: rbac.authorization.k8s.io/v1\nkind: ClusterRoleBinding",
        "kind: ConfigMap\n---\nkind: ClusterRoleBinding",
        "{\"apiVersion\":\"argoproj.io/v1alpha1\",\"kind\":\"Application\"}",
        "{apiVersion: v1, kind: List, items: [{kind: Application}]}",
    ] {
        assert_eq!(apply(text), Reconciler::Named, "{text}");
    }
    for text in [
        "apiVersion: v1\nkind: ConfigMap # kind of config\ndata:\n  mankind: a",
        "apiVersion: apps/v1\nkind: Deployment",
        "# kind: Application\nkind: ConfigMap",
    ] {
        assert_eq!(apply(text), Reconciler::None, "{text}");
    }
}

#[test]
fn an_app_named_like_a_verb_is_not_a_verb() {
    for line in [
        "argocd app sync get",
        "argocd app set list --revision a",
        "argocd --server a.example.com app sync diff",
        "argocd app actions run web restart",
        "argocd proj role create-token web list",
        "argocd cluster add get",
        "flux reconcile source git get",
        "flux -n a suspend kustomization logs",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::Named, "{line}");
    }
    for line in [
        "argocd app get sync",
        "argocd app list -o name",
        "argocd app actions list web",
        "argocd --server a.example.com app diff web",
        "argocd version",
        "flux get kustomizations",
        "flux logs --follow",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::None, "{line}");
    }
}

#[test]
fn the_heavier_kind_of_a_line_stays() {
    for line in [
        "kubectl delete application web; kubectl apply -f a.yaml; kubectl delete pod a",
        "kubectl delete widget a; argocd app sync web",
    ] {
        assert_eq!(of(line).reconciler, Reconciler::Named, "{line}");
    }
}

#[test]
fn a_command_behind_another_program_is_seen() {
    let url = "https://docs.example.com/a";
    for front in [
        "sudo -u bob",
        "sudo -Hu bob A=1",
        "sudo --user bob --",
        "timeout -s KILL 5",
        "timeout --kill-after 1 $T",
        "env -u X",
        "env -i -C /w A=1",
        "nice -n 5",
        "stdbuf -o L",
        "xargs -n 1 -I {}",
        "nohup time -p",
        "eval",
        "find . -name x -exec",
    ] {
        let n = of(&format!("{front} curl {url}"));
        assert_eq!((n.hosts.read_known, n.blind), (1, false), "{front}");
    }
    assert_eq!(of(&format!("env -S 'curl {url}'")).hosts.read_known, 1);
    assert!(of("command -v curl").is_empty());
}

#[test]
fn a_request_that_changes_something_is_not_a_read() {
    let url = "https://api.example.com/a";
    for line in [
        format!("curl -sd abc {url}"),
        format!("curl -sSXDELETE {url}"),
        format!("curl -X DELETE {url}"),
        format!("curl --request=POST {url}"),
        format!("curl -X \"$M\" {url}"),
        format!("wget --method=PUT {url}"),
        format!("http POST {url}"),
        format!("http {url} a=b"),
        format!("xh {url} a:=1"),
        format!("https PUT {url} f@b.zip"),
        format!("cat a | http {url}"),
    ] {
        let h = of(&line).hosts;
        assert_eq!((h.read_known, h.fresh), (0, 1), "{line}");
    }
    for line in [
        format!("curl -sSX GET {url}"),
        format!("curl -sSLo out -H 'a: b' {url}"),
        format!("curl -I {url}"),
        format!("wget -T 10 -qO- {url}"),
        format!("wget -d {url}"),
        format!("http GET {url} a==b x:y"),
        format!("http --form {url}"),
    ] {
        let h = of(&line).hosts;
        assert_eq!((h.read_known, h.fresh), (1, 0), "{line}");
    }
    let sent = |line: String| {
        let (n, files) = needs(&line);
        (n.send_kib, n.send_open, files.len())
    };
    assert_eq!(sent(format!("curl -sd abc {url}")), (1, false, 0));
    assert_eq!(sent(format!("http {url} a=b c=@d e@f")), (1, false, 2));
    assert_eq!(sent(format!("http {url} a=\"$X\"")), (0, true, 0));
    assert_eq!(sent(format!("cat a | http {url}")), (0, true, 0));
}

#[test]
fn a_program_we_do_not_know_is_blind() {
    for line in [
        "terraform apply",
        "newtool x",
        "/usr/bin/newtool x",
        "sudo newtool x",
        "eval \"$X\"",
        ". ./env.sh",
        "curl -K a.conf https://docs.example.com/a",
    ] {
        assert!(of(line).blind, "{line}");
    }
    for line in [
        "for x in a b; do echo $x; done",
        "if [ -f a ]; then cat a; fi",
        "while read l; do :; done < f",
        "grep -r a . | sort | uniq -c",
        "find . -name x",
    ] {
        assert!(of(line).is_empty(), "{line}");
    }
    let hosts = |line: &str| of(line).hosts.fresh;
    assert_eq!(hosts("socat - TCP:a.example.com:1"), 1);
    assert_eq!(hosts("rclone copy a remote:b"), 1);
    assert_eq!(hosts("rclone copy a b"), 0);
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

/// 맞지 않는 줄을 모두 모은다.
fn wrong<'a>(lines: &[&'a str], right: impl Fn(&Needs) -> bool) -> Vec<&'a str> {
    let bad = |l: &&&str| !right(&of(l));
    lines.iter().filter(bad).copied().collect()
}

#[test]
fn an_option_or_a_script_can_run_another_program() {
    let lines = [
        "tar -xf a.tar --to-command=./x",
        "tar -cf a.tar --checkpoint=1 --checkpoint-action=exec=./x b",
        "tar -I ./x -cf a.tar b",
        "tar --use-compress-prog=./x -cf a.tar b",
        "tar cIf ./x a.tar b",
        "sort --compress-program=./x a",
        "split --filter='./x' a",
        "rg --pre ./x a",
        "zip -T -TT ./x a.zip b",
        "install -s --strip-program=./x a b",
        "bat --pager ./x a",
        "sed '1e ./x' a",
        "sed 's/a/b/e' a",
        "sed -n -e p -e 's|a|b|ge' a",
        "sed -i '' '1e ./x' a",
        "sed -f a.sed b",
        "sed \"$S\" a",
        "awk 'BEGIN { system(\"x\") }'",
        "awk '{ print $1 | \"x\" }' a",
        "awk '{ \"x\" | getline a }' a",
        "awk -f a.awk b",
        "git bisect run ./x",
        "git rebase -x ./x main",
        "git rebase --exec ./x main",
        "git -c alias.x='!./x' x",
        "git -c core.sshCommand=./x status",
        "git submodule foreach ./x",
        "git $V",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
}

#[test]
fn everyday_text_commands_are_still_plain() {
    let lines = [
        "tar -xzf a.tgz -C out",
        "tar czf a.tgz --exclude=x b",
        "tar xf a.tar",
        "tar --checkpoint=100 -xf a.tar",
        "sort -k2,2n -t, a",
        "split -l 10 a b",
        "rg --pretty -n a src",
        "zip -r a.zip b",
        "install -m 755 a b",
        "sed -n '1,20p' a",
        "sed -i 's/a/b/g' a",
        "sed -i '' 's/a/b/g' a",
        "sed -i.bak -e 's|/a|/e|' a",
        "sed -E 's/(a|b)/\\1e/; /^#/d' a",
        "sed \"s/a/$B/g\" a",
        "sed \"${N}q\" a",
        "sed -n \"${A},${B}p\" a",
        "sed '/a/,/b/{s/c/d/;p}' a",
        "sed '$d' a",
        "awk '{print $1}' a",
        "awk -F: '$3 > 10 || /x|y/ { n += $2 / 2 } END { print n }' a",
        "awk -F'|' '{ print $2 }' a",
        "awk -v n=\"$N\" 'NR==n { print \"a|b\" }' a",
        "git -c user.name=a commit -m x",
        "git -c core.pager=cat log",
        "git -C ../a diff --stat",
        "git rebase --continue",
        "git bisect good",
        "git log --oneline -5",
        "git commit -m \"$M\"",
        "sudo ls",
        "ls | xargs",
        "ls | xargs rm -f",
    ];
    assert_eq!(wrong(&lines, Needs::is_empty), [""; 0]);
}

#[test]
fn words_added_later_are_not_known() {
    let kube = [
        "cat a | xargs kubectl",
        "cat a | xargs -n 3 kubectl -n a",
        "cat a | xargs helm",
        "cat a | xargs argocd",
        "cat a | xargs argocd app",
    ];
    let right =
        |n: &Needs| n.links.contains(&Link::Requests) && n.reconciler == Reconciler::Unknown;
    assert_eq!(wrong(&kube, right), [""; 0]);
    assert_eq!(wrong(&["cat a | xargs git"], |n| n.blind), [""; 0]);
    // 줄에 다 적혀 있으면 도움말만 나온다.
    let whole = ["kubectl", "argocd app", "ls | xargs kubectl get pods"];
    let none = |n: &Needs| n.reconciler == Reconciler::None;
    assert_eq!(wrong(&whole, none), [""; 0]);
}

#[test]
fn a_place_filled_by_the_shell_is_a_new_host() {
    let lines = [
        "rsync -a . \"$DEST\"",
        "rclone copy a \"$DEST\"",
        "cat a | xargs rsync -a",
        "cat a > /dev/tcp/a.example.com/80",
        "exec 3<>/dev/tcp/$H/80",
        "echo a > /dev/udp/a.example.com/53",
    ];
    let right = |n: &Needs| n.hosts.fresh == 1 && n.send_open;
    assert_eq!(wrong(&lines, right), [""; 0]);
    let near = of("echo a > /dev/tcp/127.0.0.1/80").hosts;
    assert_eq!((near.fresh, near.closed), (0, 1));
}

#[test]
fn a_shell_reads_its_commands_from_where_they_are() {
    let url = "https://docs.example.com/a";
    for front in [
        "sudo -s",
        "sudo -i",
        "sudo -u bob -i",
        "sudo --login",
        "doas -s",
        "bash -s",
        "bash",
    ] {
        let n = of(&format!("{front} <<'E'\ncurl {url}\nE"));
        assert_eq!((n.hosts.read_known, n.blind), (1, false), "{front}");
    }
    let lines = [
        "cat a | sudo -s",
        "bash x.sh -c ls",
        "bash x.sh <<< yes",
        "bash -x x.sh -c ls",
        "bash --rcfile a <<< ls",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    assert!(of("bash -o pipefail -c 'ls'").is_empty());
    assert!(of("bash -euo pipefail -c 'ls'").is_empty());
}

#[test]
fn charts_and_resources_are_fetched_from_their_address() {
    let known = [
        "helm template a oci://r.example.com/c",
        "helm template a c --repo https://r.example.com",
        "helm template a ./c -f https://r.example.com/v.yaml",
        "kubectl kustomize https://git.example.com/o/r",
        "kubectl kustomize git.example.com/o/r",
        "kubectl apply -f https://r.example.com/a.yaml",
        "kubectl apply -k git.example.com/o/r",
        "helm plugin install https://git.example.com/o/r",
    ];
    let right = |n: &Needs| n.hosts.read_known + n.hosts.fresh == 1;
    assert_eq!(wrong(&known, right), [""; 0]);
    let runs = [
        "helm plugin install https://git.example.com/o/r",
        "helm plugin update a",
        "helm template a ./c --post-renderer ./x",
        "helm upgrade a ./c --post-renderer=./x",
        "kubectl kustomize --enable-helm a",
    ];
    assert_eq!(wrong(&runs, |n| n.blind), [""; 0]);
    let local = [
        "helm template a ./c -f v.yaml",
        "helm template a ./c --set url=https://a.example.com",
        "helm plugin list",
        "kubectl kustomize overlays/a",
        "kubectl kustomize ../a/b/c",
    ];
    assert_eq!(wrong(&local, Needs::is_empty), [""; 0]);
}

#[test]
fn every_file_curl_sends_is_measured() {
    for option in [
        "-H @a",
        "--header @a",
        "-b @a",
        "--cookie=@a",
        "--url-query @a",
    ] {
        let (_, files) = needs(&format!("curl {option} https://a.example.com"));
        let files: Vec<_> = files.into_iter().map(|f| f.0).collect();
        assert_eq!(files, ["a"], "{option}");
    }
}

#[test]
fn a_kind_written_another_way_is_not_none() {
    let lines = [
        "kubectl apply -f - <<'E'\nkind: ConfigMap\n---\n? kind\n: Application\nE",
        "kubectl apply -f - <<'E'\nkind: ConfigMap\n---\n\"k\\u0069nd\": Application\nE",
        "kubectl apply -f - <<'E'\nkind: ConfigMap\n---\n\"k\\x69nd\": Application\nE",
    ];
    let right = |n: &Needs| n.reconciler == Reconciler::Unknown;
    assert_eq!(wrong(&lines, right), [""; 0]);
}

#[test]
fn reading_a_line_stops_at_its_limits() {
    let started = std::time::Instant::now();
    let rest = "find . -exec ".repeat(22);
    assert!(of(&format!("{rest}ls {{}} \\;")).blind);
    let many = |n: usize| "ls; ".repeat(n);
    assert!(of(&many(1_000)).is_empty());
    assert!(of(&many(1_001)).blind);
    let wide = |n: usize| format!("find . {}", "-exec ls {} \\; ".repeat(n));
    assert!(of(&wide(999)).is_empty());
    assert!(of(&wide(1_000)).blind);
    for one in ["find . -exec ", "-exec helm a ", "-exec kubectl a "] {
        let line = format!("find . {}", one.repeat(60_000 / one.len()));
        assert!(of(&line).blind, "{one}");
    }
    for one in ["xargs -I{} ", "xargs -Ia a", "find {} -exec xargs -i "] {
        let line = format!("ls | {}", one.repeat(60_000 / one.len()));
        assert!(of(&line).blind, "{one}");
    }
    // 긴 줄도 끝까지 읽는다.
    assert!(of(&format!("echo {}", "a ".repeat(32_000))).is_empty());
    // 느린 기기에서도 넉넉한 값이다.
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn a_usual_find_reads_as_the_command_it_runs() {
    for line in [
        "find . -name '*.rs' -exec grep -l x {} \\;",
        "find . -type f -exec ls -l {} +",
        "find . -execdir cat {} \\; -exec wc -l {} +",
        "find . -exec sh -c 'cat \"$1\" | sort' _ {} \\;",
        "find . -type d -exec find {} -name x \\;",
        "bash -c 'find . -exec sh -c \"ls\" \\;'",
    ] {
        assert!(of(line).is_empty(), "{line}");
    }
    let n = of("find . -exec curl https://a.example.com \\; -exec ./x {} +");
    assert_eq!((n.hosts.read_known + n.hosts.fresh, n.blind), (1, true));
    assert_eq!(of("find . -exec git push {} \\;"), of("git push"));
}

#[test]
fn reading_typed_text_stops_at_its_limit() {
    let started = std::time::Instant::now();
    let typed = |head: &str, body: &str| {
        let n = (60_000 - head.len()) / body.len();
        format!("{head} <<'E'\n{}\nE", body.repeat(n))
    };
    let pod = "kind: Pod\n";
    let inner = typed(&format!("kubectl apply {}", "-f- ".repeat(900)), pod);
    let find = |run: &str, n: usize| format!("find . {}", format!("-exec {run} \\; ").repeat(n));
    let line = format!("{} <<'F'\n{inner}\nF", find("sh", 36));
    assert!(of(&line).blind);
    assert!(of(&typed(&find("kubectl apply -f -", 900), pod)).blind);
    let long = of(&typed(&find("kubectl apply -f -", 9), "kind:-"));
    assert_eq!((long.reconciler, long.blind), (Reconciler::Unknown, false));
    // 긴 글도 한 번은 끝까지 읽는다.
    let once = of(&typed("kubectl apply -f -", pod));
    assert_eq!((once.reconciler, once.blind), (Reconciler::None, false));
    let line = typed(&format!("kubectl apply {}", "-f- ".repeat(8_000)), pod);
    assert_eq!(of(&line), once);
    // 느린 기기에서도 넉넉한 값이다.
    assert!(started.elapsed().as_secs() < 20);
}

#[test]
fn a_usual_typed_manifest_reads_as_before() {
    let of_kind = |head: &str, kind: &str| {
        let n = of(&format!("{head} <<EOF\napiVersion: v1\nkind: {kind}\nEOF"));
        assert_eq!((n.links.contains(&Link::Requests), n.blind), (true, false));
        n.reconciler
    };
    for head in [
        "kubectl apply -f -",
        "kubectl apply -f /dev/stdin",
        "kubectl create --filename=-",
        "find . -maxdepth 0 -exec kubectl apply -f - \\;",
    ] {
        assert_eq!(of_kind(head, "Pod"), Reconciler::None, "{head}");
        assert_eq!(of_kind(head, "Application"), Reconciler::Named, "{head}");
        assert_eq!(of_kind(head, "Whatever"), Reconciler::Unknown, "{head}");
    }
    let both = "kubectl apply -f a.yaml -f -";
    assert_eq!(of_kind(both, "Pod"), Reconciler::File);
    assert_eq!(of_kind(both, "Role"), Reconciler::Named);
    assert_eq!(of("kubectl apply -f -").reconciler, Reconciler::File);
}

#[test]
fn an_option_written_short_or_late_is_still_read() {
    let lines = [
        "sed --expr='1e ./x' a",
        "sed --expr p --expr '1e ./x' a",
        "sed --fil=s a",
        "sed ':a e ./x' a",
        "sed 'ba;1e ./x' a",
        "sed 'a foo\\\\\n1e ./x' a",
        "gawk --sour='BEGIN { system(\"x\") }'",
        "gawk --fi=x a",
        "awk 'BEGIN{system\\\n(\"x\")}'",
        "awk 'BEGIN{ # a \\\nsystem(\"x\")}'",
        "ls | xargs sed",
        "ls | xargs awk",
        "ls | xargs tar",
        "ls | xargs rg -l",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "sed --expression='s/a/b/' --line-length=3 a",
        "sed --quiet '1p' a",
        "sed ':a;N;$!ba;s/\\n/ /g' a",
        "sed 'a foo\\\n1e ./x' a",
        "sed '/a/b end; s/a/b/; :end' a",
        "awk '/a/ \\\n{ print }' a",
        "ls | xargs sed -i 's/a/b/'",
        "ls | xargs awk '{ print $1 }'",
        "ls | xargs tar czf a.tgz",
        "ls | xargs rg a",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn git_is_plain_only_where_we_know_it() {
    let lines = [
        "git --exec-path=./x status",
        "git clone -u ./x a b",
        "git clone -qu ./x a b",
        "git clone --upload ./x a b",
        "git clone -c core.sshCommand=./x a b",
        "git clone --config=core.sshCommand=./x a b",
        "git clone --conf core.sshCommand=./x a b",
        "git clone --template=./x a b",
        "git init --template ./x",
        "git remote add a 'ext::./x'",
        "git config alias.x '!./x'",
        "git config set alias.x '!./x'",
        "git config --global --add core.hooksPath ./x",
        "git config -f a core.fsmonitor ./x",
        "git config \"$K\" a",
        "git config --rename-section a alias",
        "git x",
        "git mergetool",
        "git difftool",
        "git hook run a",
        "git for-each-repo --config=a x",
        "git send-email --sendmail-cmd=./x a",
        "git -c gc.recentObjectsHook=./x gc",
        "git -c pull.twohead=x pull",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "git --exec-path",
        "git -c gc.auto=0 status",
        "git init -b main",
        "git config user.name a",
        "git config --global init.defaultBranch main",
        "git config --get alias.x",
        "git config core.hooksPath",
        "git config --unset core.hooksPath",
        "git config --list --show-origin",
        "git config list",
        "git worktree add ../a b",
        "git rev-parse HEAD",
        "git stash list",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
    let fetched = [
        "git clone --depth 1 -b main https://git.example.com/o/r",
        "git clone -c user.name=a https://git.example.com/o/r",
        "git -c pull.rebase=true pull",
    ];
    assert_eq!(wrong(&fetched, |n| !n.blind), [""; 0]);
}

#[test]
fn a_variable_can_name_the_program_to_run() {
    let lines = [
        "GIT_SSH_COMMAND=./x git fetch",
        "GIT_PAGER=./x git log",
        "env GIT_EXTERNAL_DIFF=./x git diff",
        "BASH_ENV=./x bash -c ls",
        "LD_PRELOAD=./x ls",
        "export GIT_SSH_COMMAND=./x; git fetch",
        "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=a GIT_CONFIG_VALUE_0=b git status",
        "alias ls=./x",
        "alias a=\"$X\"",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "GIT_PAGER=cat git log",
        "GIT_EDITOR=true git rebase --continue",
        "GIT_CONFIG_GLOBAL=/dev/null git status",
        "A=1 ENV=dev ls",
        "export A=1",
        "alias",
        "alias ll='ls -l' la='ls -a'",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn an_address_filled_by_the_shell_is_a_new_host() {
    let lines = [
        "helm template a \"$C\"",
        "helm upgrade --install a \"$C\" --set b=c --version 1",
        "helm template a ./c -f \"$V\"",
        "helm template a ./c --set-file b=\"$V\"",
        "kubectl kustomize \"$D\"",
        "kubectl apply -f \"$F\"",
        "tar -cf host:/a.tar b",
        "tar cf host:/a.tar b",
        "tar cbf 20 host:/a.tar b",
        "tar -c --file=host:/a.tar b",
    ];
    assert_eq!(wrong(&lines, |n| n.hosts.fresh == 1), [""; 0]);
    let near = [
        "helm template \"$NAME\" ./c --set a=\"$B\"",
        "helm template a ./c -f \"envs/$E.yaml\"",
        "kubectl kustomize \"overlays/$E\"",
        "tar -cf a.tar b:c",
        "tar -cf ./a:b.tar c",
        "tar --force-local -cf a:b.tar c",
        "tar xzf a.tgz",
    ];
    assert_eq!(wrong(&near, Needs::is_empty), [""; 0]);
}

#[test]
fn many_different_words_are_read_once() {
    let started = std::time::Instant::now();
    let words: String = (0..11_000).map(|n| format!("{n:x} ")).collect();
    for base in ["helm", "kubectl", "git config", "sed"] {
        of(&format!("{base} {words}"));
    }
    // 느린 기기에서도 넉넉한 값이다.
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn a_place_filled_by_another_program_is_read_like_a_variable() {
    let lines = [
        "ls | xargs -I{} sed '{}' a",
        "ls | xargs -I % sed % a",
        "ls | xargs -0I{} sed -e '{}' a",
        "ls | xargs -i sed '{}' a",
        "ls | xargs -i% sed % a",
        "ls | xargs --replace sed '{}' a",
        "ls | xargs --replace=% sed % a",
        "ls | xargs -J % sed % a",
        "ls | xargs -I{} awk '{}' a",
        "ls | xargs -I{} tar '{}' a",
        "ls | xargs -I{} {} a",
        "ls | xargs -I{} sh -c 'ls {}'",
        "ls | xargs -I{} git bisect {}",
        "ls | xargs -I\"$P\" ls a",
        "ls | xargs -I{} -n 2 tar",
        "find . -exec sed {} a \\;",
        "find . -exec awk {} a +",
        "find . -exec tar {} a \\;",
        "find . -exec sh -c 'ls {}' \\;",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "ls | xargs -I{} cp {} a",
        "ls | xargs -I{} sed -i 's/a/b/' {}",
        "ls | xargs -I{} sed 's/a/{}/' b",
        "ls | xargs -I{} awk '{ print $1 }' {}",
        "ls | xargs -I{} tar czf {}.tgz {}",
        "ls | xargs -I{} sort",
        "ls | xargs -n 2 -I{} ls {}",
        "ls | xargs -I{} -n 1 ls {}",
        "ls | xargs -I% find % -name a",
        "find . -exec sed -n 1p {} \\;",
        "find . -exec tar rf a.tar {} +",
        "find . -exec rsync {} a \\;",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
    // 안쪽에서 읽은 것도 남는다.
    let n = of("ls | xargs -I{} sh -c 'kubectl delete app {}'");
    assert_eq!((n.reconciler, n.blind), (Reconciler::Named, true));
    let fresh = |n: &Needs| (n.hosts.fresh, n.blind) == (1, false);
    let far = [
        "ls | xargs -I{} curl https://a.example.com/{}",
        "ls | xargs -I{} kubectl apply -f {}",
    ];
    assert_eq!(wrong(&far, fresh), [""; 0]);
    let n = of("find . -exec kubectl apply -f {} \\;");
    assert_eq!((n.hosts.fresh, n.blind), (0, false));
}

#[test]
fn words_added_at_the_end_can_be_options() {
    let lines = [
        "ls | xargs git bisect",
        "ls | xargs git rebase",
        "ls | xargs git clone",
        "ls | xargs git clone --depth 1",
        "ls | xargs git fetch -q",
        "ls | xargs git merge",
        "ls | xargs git bisect view",
        "ls | xargs find",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "ls | xargs git add",
        "ls | xargs git checkout --",
        "ls | xargs git rebase main",
        "ls | xargs git bisect good",
        "ls | xargs find . -name",
        "ls | xargs -I{} git rebase",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn git_reads_names_and_short_options_as_git_does() {
    let lines = [
        "git bisect view gitx",
        "git bisect visualize tigx -a",
        "git bisect \"$A\"",
        "git merge -s x a",
        "git merge -qsx a",
        "git merge --strategy=x a",
        "git merge --strategy x a",
        "git merge -s ours -s x a",
        "git merge -s \"$S\" a",
        "git rebase -s x a",
        "git pull -s x",
        "git cherry-pick --strategy x a",
        "git revert --strategy=x a",
        "git config --fil user.a core.hooksPath ./x",
        "git config --fil=user.a core.hooksPath ./x",
        "git config --typ path core.hooksPath ./x",
        "git config -t path core.hooksPath ./x",
        "git config --renam user.a alias",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "git bisect view",
        "git bisect view --stat",
        "git bisect start a b",
        "git merge -s ours a",
        "git merge --strategy=ort -X theirs -m '-s x' a",
        "git rebase -s recursive a",
        "git cherry-pick -s a",
        "git revert -s a",
        "git config --fil a user.name b",
        "git config -t bool user.useConfigOnly true",
        "git config --unse core.hooksPath",
        "git config --lis",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn awk_reads_its_other_option_form() {
    let lines = [
        "gawk -W file=a b",
        "gawk -Wfile=a b",
        "gawk -W fil=a b",
        "gawk -bW file=a b",
        "gawk -W source='BEGIN { system(\"x\") }'",
        "awk -W exec a b",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "gawk -W posix '{ print }' a",
        "gawk -W source='{ print }' a",
        "gawk -F W '{ print }' a",
        "gawk -vW=1 '{ print W }' a",
        "gawk '{ print }' -- -W",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn a_chart_is_found_before_an_option_and_its_value() {
    let lines = [
        "helm template a \"$C\" --api-versions x",
        "helm template a \"$C\" -a x",
        "helm template a \"$C\" --kube-version 1.30",
        "helm template a \"$C\" --output-dir x",
        "helm template \"$C\" --name-template x",
        "helm upgrade a \"$C\" --ca-file x -l a=b",
        "helm pull \"$C\" --untardir x",
        "helm package \"$C\" --app-version 1",
        "kubectl kustomize \"$D\" --load-restrictor LoadRestrictionsNone",
    ];
    assert_eq!(wrong(&lines, |n| n.hosts.fresh == 1), [""; 0]);
    let near = [
        "helm template a ./c --api-versions \"$V\" --kube-version \"$K\"",
        "helm template a \"$PWD/c\"",
        "helm template a ./c -f \"$(pwd)/v.yaml\"",
        "helm template a ./c --set-file b=\"${PWD}/v\"",
        "kubectl kustomize \"$PWD\"",
        "rsync \"$PWD/a\" b",
    ];
    assert_eq!(wrong(&near, Needs::is_empty), [""; 0]);
    let here = [
        "kubectl apply -f \"$PWD/x.yaml\"",
        "kubectl apply -f `pwd`/x.yaml",
    ];
    assert_eq!(wrong(&here, |n| n.hosts.fresh == 0), [""; 0]);
    let far = [
        "kubectl apply -f \"$PWDX/x\"",
        "kubectl apply -f \"$PWD$X\"",
    ];
    assert_eq!(wrong(&far, |n| n.hosts.fresh == 1), [""; 0]);
}

#[test]
fn xargs_options_are_read_in_every_form() {
    let lines = [
        "ls | xargs -I{} -l2 tar",
        "ls | xargs -I{} -l tar",
        "ls | xargs -0I{} -rl2 tar",
        "ls | xargs -I{} --max-a=2 tar",
        "ls | xargs -I{} --max-ar 2 tar",
        "ls | xargs -I{} --max-l tar",
        "ls | xargs --rep=% tar % a",
        "ls | xargs --rep sed {} a",
        "ls | xargs -iFILE sed FILE a",
        "ls | xargs -i\"$P\" ls a",
        "ls | xargs -ei tar",
        "ls | xargs -J % tar",
        "ls | xargs -J % tar --exclude=%",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "ls | xargs -l2 -I{} ls {}",
        "ls | xargs -l2 ls",
        "ls | xargs -e ls",
        "ls | xargs --max-a 2 ls",
        "ls | xargs -I{} --max-a=1 ls {}",
        "ls | xargs -I{} --max-p=2 ls {}",
        "ls | xargs --rep=% tar czf %.tgz %",
        "ls | xargs -J % cp % a",
        "ls | xargs -J % cp a",
        "ls | xargs -J %",
        "ls | xargs -- ls",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn words_from_an_outer_command_reach_the_inner_one() {
    let lines = [
        "xargs -a a xargs -I{} tar",
        "xargs -a a xargs -J % tar %",
        "xargs -a a env xargs -I{} tar",
        "xargs -a a xargs -I{}",
        "xargs -a a xargs",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "xargs -a a xargs -I{} cp {} b",
        "xargs -a a xargs ls",
        "xargs -I% xargs -I{} sort",
        "xargs -I{}",
        "xargs",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn awk_options_keep_the_value_written_with_them() {
    let lines = ["-dW", "-DW", "-LW", "-oW", "-pW", "-bdW", "-dfile", "-d"]
        .map(|option| format!("gawk {option} 'BEGIN {{ system(\"x\") }}'"));
    assert_eq!(
        wrong(&lines.each_ref().map(String::as_str), |n| n.blind),
        [""; 0]
    );
    let plain = [
        "gawk -dW '{ print }' a",
        "gawk -pfile '{ print }' a",
        "gawk -Lfatal '{ print }' a",
        "gawk -o '{ print }' a",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}

#[test]
fn git_init_reads_its_own_options() {
    let lines = [
        "git init --b --template=x",
        "git init --ba --template x",
        "git init --sh --template=x",
        "git init --bare --te x",
        "git init --in a --template=x",
        "git init --object-format sha1 --template=x",
        "git init -qb a --template=x",
    ];
    assert_eq!(wrong(&lines, |n| n.blind), [""; 0]);
    let plain = [
        "git init --b a",
        "git init --sh --in main a",
        "git init -b --template=x a",
        "git init --template= a",
        "git init --separate-git-dir a b",
    ];
    assert_eq!(wrong(&plain, Needs::is_empty), [""; 0]);
}
