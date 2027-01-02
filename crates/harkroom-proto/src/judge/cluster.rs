//! 클러스터를 바꾸는 명령(kubectl·oc·helm·argocd·flux)이 어떤 종류의 자원을 건드리나. 세는 데만 쓴다([`super::needs`]).
//!
//! - 종류는 API 그룹으로 먼저, 그룹이 없으면 이름으로 가른다. **어느 표에도 없으면 「없음」이 아니라 「모름」이다.**
//! - 종류와 짧은 이름은 각 프로젝트가 배포하는 CRD 파일의 `spec.names` 와 쿠버네티스 문서의 자원 표에서 옮겼다.

use super::needs::{Link, Reconciler};
use super::options::{Args, Spec, is_here};
use crate::shell_scan::{Piece, Word};

/// 다른 프로그램이 대신 배포하거나 비밀·인증서·정책·권한을 다루게 하는 API 그룹. 그 아래 그룹까지다.
const RECONCILED_GROUPS: &[&str] = &[
    "argoproj.io",
    "fluxcd.io",
    "helm.cattle.io",
    "fleet.cattle.io",
    "management.cattle.io",
    "operators.coreos.com",
    "crossplane.io",
    "tekton.dev",
    "external-secrets.io",
    "secrets.hashicorp.com",
    "secrets-store.csi.x-k8s.io",
    "bitnami.com",
    "cert-manager.io",
    "kyverno.io",
    "gatekeeper.sh",
    "security.istio.io",
    "extensions.istio.io",
    "rbac.authorization.k8s.io",
    "admissionregistration.k8s.io",
    "apiregistration.k8s.io",
    "apiextensions.k8s.io",
];
/// 쿠버네티스에 처음부터 있고 위에 들지 않는 API 그룹.
const PLAIN_GROUPS: &[&str] = &[
    "apps",
    "batch",
    "autoscaling",
    "policy",
    "networking.k8s.io",
    "storage.k8s.io",
    "scheduling.k8s.io",
    "node.k8s.io",
    "coordination.k8s.io",
    "discovery.k8s.io",
    "events.k8s.io",
];
/// 위 그룹의 종류(단수, 소문자)와 짧은 이름.
#[rustfmt::skip]
const RECONCILED: &[&str] = &[
    // Argo
    "application", "app", "applicationset", "appset", "appproject", "appproj",
    "rollout", "ro", "analysistemplate", "clusteranalysistemplate", "experiment",
    "workflow", "wf", "cronworkflow", "cwf", "cronwf", "workflowtemplate", "wftmpl",
    "clusterworkflowtemplate", "clusterwftmpl", "cwft", "workfloweventbinding", "wfeb",
    "sensor", "sn", "eventsource", "eventbus",
    // Flux
    "kustomization", "ks", "helmrelease", "hr", "gitrepository", "gitrepo", "helmrepository", "helmrepo",
    "ocirepository", "ocirepo", "helmchart", "hc", "bucket", "externalartifact", "artifactgenerator",
    "imageupdateautomation", "iua", "imgupd", "imgauto", "imagepolicy", "imgpol", "imagepol",
    "imagerepository", "imgrepo", "imagerepo", "receiver",
    // k3s·Rancher·OLM·Crossplane·Tekton
    "helmchartconfig", "hcc", "bundle", "bundledeployment", "helmop",
    "clusterroletemplatebinding", "projectroletemplatebinding", "globalrolebinding",
    "subscription", "sub", "installplan", "ip", "catalogsource", "catsrc", "clusterserviceversion", "csv",
    "operatorgroup", "og",
    "composition", "comp", "compositeresourcedefinition", "xrd", "provider", "providerconfig",
    "configuration", "function",
    "task", "taskrun", "tr", "pipeline", "pipelinerun", "pr", "customrun", "stepaction",
    // 비밀·인증서
    "externalsecret", "es", "clusterexternalsecret", "ces", "secretstore", "ss", "clustersecretstore", "css",
    "pushsecret", "ps", "clusterpushsecret", "clustergenerator", "sealedsecret", "secretproviderclass",
    "vaultauth", "vaultauthglobal", "vaultconnection", "vaultstaticsecret", "vaultdynamicsecret",
    "vaultpkisecret",
    "certificate", "cert", "certificaterequest", "cr", "issuer", "iss", "clusterissuer", "ciss",
    // 정책
    "clusterpolicy", "cpol", "policy", "pol", "policyexception", "polex", "cleanuppolicy", "cleanpol",
    "clustercleanuppolicy", "ccleanpol", "validatingpolicy", "vpol", "mutatingpolicy", "mpol",
    "generatingpolicy", "gpol", "deletingpolicy", "dpol", "imagevalidatingpolicy", "ivpol",
    "constrainttemplate", "authorizationpolicy", "ap", "peerauthentication", "pa",
    "requestauthentication", "ra", "envoyfilter", "wasmplugin",
    // 쿠버네티스
    "role", "rolebinding", "clusterrole", "clusterrolebinding", "serviceaccount", "sa",
    "validatingwebhookconfiguration", "mutatingwebhookconfiguration",
    "validatingadmissionpolicy", "validatingadmissionpolicybinding",
    "apiservice", "customresourcedefinition", "crd",
];
/// 쿠버네티스에 처음부터 있고 위에 들지 않는 종류와 짧은 이름.
#[rustfmt::skip]
const PLAIN: &[&str] = &[
    "list", "configmap", "cm", "endpoint", "ep", "event", "ev", "limitrange", "limit", "namespace", "ns",
    "node", "no", "persistentvolumeclaim", "pvc", "persistentvolume", "pv", "pod", "po", "podtemplate",
    "replicationcontroller", "rc", "resourcequota", "quota", "secret", "service", "svc",
    "controllerrevision", "daemonset", "ds", "deployment", "deploy", "replicaset", "rs", "statefulset", "sts",
    "horizontalpodautoscaler", "hpa", "cronjob", "cj", "job", "lease", "endpointslice",
    "ingressclass", "ingress", "ing", "networkpolicy", "netpol", "runtimeclass",
    "poddisruptionbudget", "pdb", "priorityclass", "pc",
    "csidriver", "csinode", "csistoragecapacity", "storageclass", "sc", "volumeattachment",
];

#[rustfmt::skip]
const KUBECTL: Spec = Spec {
    short: "cefklnopsv",
    long: &[
        "--annotations", "--as", "--as-group", "--as-uid", "--as-user-extra", "--cache-dir",
        "--certificate-authority", "--client-certificate", "--client-key", "--cluster", "--cluster-ip",
        "--clusterrole", "--containers", "--context", "--cpu", "--current-replicas", "--env", "--external-ip",
        "--field-manager", "--field-selector", "--filename", "--from", "--from-env-file", "--from-file",
        "--from-literal", "--grace-period", "--group", "--image", "--keys", "--kubeconfig", "--kuberc",
        "--kustomize", "--labels", "--load-balancer-ip", "--max", "--memory", "--min", "--name",
        "--namespace", "--output", "--override-type", "--overrides", "--password", "--patch", "--patch-file",
        "--port", "--prefix", "--profile", "--profile-output", "--protocol", "--proxy-url",
        "--prune-allowlist", "--raw", "--replicas", "--request-timeout", "--resource", "--resource-name",
        "--resource-version", "--role", "--selector", "--server", "--serviceaccount", "--session-affinity",
        "--subresource", "--target-port", "--template", "--timeout", "--tls-server-name", "--token",
        "--type", "--user", "--username", "--verb", "--helm-api-versions", "--helm-command", "--helm-kube-version",
        "--load-restrictor", "--mount", "--network-name",
    ],
    switches: ("ARhiqtw", &[
        "--all", "--all-namespaces", "--allow-missing-template-keys", "--cascade", "--disable-compression",
        "--dry-run", "--edit", "--force", "--force-conflicts", "--help", "--ignore-not-found",
        "--insecure-skip-tls-verify", "--interactive", "--list", "--local", "--match-server-version",
        "--now", "--overwrite", "--prune", "--recursive", "--resolve", "--save-config", "--server-side",
        "--show-managed-fields", "--validate", "--wait", "--warnings-as-errors", "--windows-line-endings",
    ]),
};
#[rustfmt::skip]
const HELM: Spec = Spec {
    short: "fnosal",
    long: &[
        "--repo", "--values", "--set-file", "--set", "--set-string", "--set-json", "--set-literal", "--version",
        "--timeout", "--description", "--username", "--password", "--show-only", "--output", "--post-renderer",
        "--post-renderer-args", "--labels", "--history-max", "--keyring", "--destination", "--max",
        "--burst-limit", "--color", "--kube-apiserver", "--kube-as-group", "--kube-as-user", "--kube-ca-file",
        "--kube-context", "--kube-tls-server-name", "--kube-token", "--kubeconfig", "--namespace", "--qps",
        "--registry-config", "--repository-cache", "--repository-config", "--api-versions", "--kube-version",
        "--output-dir", "--name-template", "--ca-file", "--cert-file", "--key-file", "--key", "--passphrase-file",
        "--app-version", "--untardir", "--jsonpath", "--template", "--revision", "--cascade", "--selector",
        "--filter", "--filters", "--offset", "--time-format", "--max-col-width",
    ],
    switches: ("h", &["--debug", "--help", "--kube-insecure-skip-tls-verify"]),
};
/// argocd·flux 의 공통 옵션.
#[rustfmt::skip]
const DEPLOYER: Spec = Spec {
    short: "Hn",
    long: &[
        "--argocd-context", "--auth-token", "--client-crt", "--client-crt-key", "--config",
        "--controller-name", "--header", "--http-retry-max", "--kube-context", "--logformat", "--loglevel",
        "--port-forward-namespace", "--grpc-web-root-path", "--redis-compress", "--redis-haproxy-name",
        "--redis-name", "--repo-server-name", "--server", "--server-crt", "--server-name",
        "--as", "--as-group", "--as-uid", "--as-user-extra", "--cache-dir", "--certificate-authority",
        "--client-certificate", "--client-key", "--cluster", "--context", "--kube-api-burst",
        "--kube-api-qps", "--kubeconfig", "--namespace", "--timeout", "--tls-server-name", "--token",
        "--user",
    ],
    switches: ("h", &[
        "--core", "--grpc-web", "--help", "--insecure", "--plaintext", "--port-forward", "--prompts-enabled",
        "--disable-compression", "--insecure-skip-tls-verify", "--verbose",
    ]),
};

/// 클러스터에 가지 않는 하위 명령.
#[rustfmt::skip]
const LOCAL: &[&str] = &[
    "config", "completion", "help", "options", "kustomize", "template", "lint", "package", "create-chart",
    "env", "plugin",
];

/// 더 무겁게 볼 쪽.
pub(super) fn worse(a: Reconciler, b: Reconciler) -> Reconciler {
    let rank = |r| match r {
        Reconciler::None => 0,
        Reconciler::File => 1,
        Reconciler::Unknown => 2,
        Reconciler::Named => 3,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn worst(all: impl Iterator<Item = Reconciler>) -> Reconciler {
    all.fold(Reconciler::None, worse)
}

fn group(name: &str) -> Reconciler {
    let under = |g: &&str| {
        name.strip_suffix(*g)
            .is_some_and(|front| front.is_empty() || front.ends_with('.'))
    };
    if RECONCILED_GROUPS.iter().any(under) {
        Reconciler::Named
    } else if PLAIN_GROUPS.contains(&name) {
        Reconciler::None
    } else {
        Reconciler::Unknown
    }
}

fn is_version(s: &str) -> bool {
    s.strip_prefix('v')
        .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
}

/// 자원의 종류 하나 — `종류`·`종류.무리`·`종류.판.무리`, 복수도 받는다.
fn kind(word: &str) -> Reconciler {
    let word = word.to_ascii_lowercase();
    let (name, of) = word.split_once('.').unwrap_or((&word, ""));
    let of = match of.split_once('.') {
        Some((v, g)) if is_version(v) => g,
        _ if is_version(of) => "",
        _ => of,
    };
    let ies = name.strip_suffix("ies").map(|s| format!("{s}y"));
    let listed = |list: &[&str]| {
        [
            Some(name),
            name.strip_suffix('s'),
            name.strip_suffix("es"),
            ies.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|k| list.contains(&k))
    };
    if !of.is_empty() {
        return group(of);
    }
    if listed(RECONCILED) {
        Reconciler::Named
    } else if listed(PLAIN) {
        Reconciler::None
    } else {
        Reconciler::Unknown
    }
}

/// `종류`·`종류,종류`·`종류/이름`.
fn target(word: &str) -> Reconciler {
    worst(
        word.split(',')
            .map(|w| kind(w.split('/').next().unwrap_or_default())),
    )
}

/// `at` 번째 이름 자리부터 적힌 종류.
fn targets(a: &Args, at: usize) -> Reconciler {
    let rest = a.names.get(at..).unwrap_or_default();
    let Some(first) = a.name(at) else {
        // 자리를 모른다 — 아는 종류가 보이면 그것으로, 아니면 모름으로.
        let seen = worst(rest.iter().map(|w| target(w)));
        return worse(seen, Reconciler::Unknown);
    };
    if !first.contains('/') {
        return target(first);
    }
    // `종류/이름` 은 여럿을 적을 수 있다. `a/b=c`·`a/b-` 는 라벨이다.
    worst(
        rest.iter()
            .filter(|w| w.contains('/') && !w.contains('=') && !w.ends_with('-'))
            .map(|w| target(w)),
    )
}

/// 종류와 API 그룹의 이름은 이보다 짧다. 더 긴 값은 여기까지만 읽는다.
const MAX_VALUE: usize = 512;

/// YAML·JSON 글에서 이 이름의 값들. 값이 다음 줄에 있으면 빈 글이다.
fn values<'t>(text: &'t str, key: &str) -> Vec<&'t str> {
    let quote = ['"', '\''];
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        for (at, _) in line.match_indices(key) {
            let starts = line[..at]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || "{,-\"'".contains(c));
            let after = line[at + key.len()..]
                .trim_start_matches(quote)
                .trim_start();
            let Some(value) = after.strip_prefix(':').filter(|_| starts) else {
                continue;
            };
            let value = value.trim_start().trim_start_matches(quote);
            let end = value
                .char_indices()
                .enumerate()
                .find(|(n, (_, c))| *n == MAX_VALUE || c.is_whitespace() || ",}\"'".contains(*c))
                .map(|(_, (at, _))| at);
            out.push(&value[..end.unwrap_or(value.len())]);
        }
    }
    out
}

/// 줄에 바로 적힌 자원들.
fn manifest(text: &str) -> Reconciler {
    let kinds = values(text, "kind");
    if kinds.is_empty() {
        return Reconciler::File;
    }
    let groups = values(text, "apiVersion").into_iter().map(|v| {
        if is_version(v) {
            return Reconciler::None;
        }
        group(v.split('/').next().unwrap_or_default())
    });
    // 셸이 통째로 채우는 줄과, 이름을 따로 적거나 숫자로 적은 글자에는 무엇이 더 있는지 모른다.
    let filled = (text
        .lines()
        .any(|l| l.trim_start().starts_with(['$', '`', '?']))
        || ["\\u", "\\U", "\\x"].iter().any(|x| text.contains(x)))
    .then_some(Reconciler::Unknown);
    worst(kinds.into_iter().map(kind).chain(groups).chain(filled))
}

/// 파일로 준 자원들. 파일을 주지 않았으면 `None`. 줄에 적힌 글은 한 번만 읽는다.
fn files(a: &Args, p: &Piece, may_read: &mut dyn FnMut(&str) -> bool) -> Option<Reconciler> {
    let typed: Vec<bool> = a
        .opts
        .iter()
        .filter(|o| matches!(o.name, "f" | "--filename" | "k" | "--kustomize"))
        .map(|o| p.stdin.is_some() && matches!(o.value, Some(("-" | "/dev/stdin", false))))
        .collect();
    if typed.is_empty() {
        return None;
    }
    let file = typed.contains(&false).then_some(Reconciler::File);
    let text = p.stdin.as_deref().filter(|_| typed.contains(&true));
    let text = text.map(|t| {
        if may_read(t) {
            manifest(t)
        } else {
            Reconciler::Unknown
        }
    });
    Some(worst(file.into_iter().chain(text)))
}

/// 자원이나 차트를 받아 오는 주소들과, 다른 프로그램을 돌리는지.
pub(super) fn fetched<'a>(
    base: &str,
    words: &'a [Word],
    more: bool,
) -> (Vec<(&'a str, bool)>, bool) {
    let helm = base == "helm";
    let a = Args::read(words, if helm { &HELM } else { &KUBECTL });
    let option =
        |w: &Word, names: &[&str]| names.contains(&w.text.split('=').next().unwrap_or_default());
    let runs = if helm {
        let plugin = a.name(0) == Some("plugin");
        (plugin
            && a.name(1)
                .map_or(more, |v| matches!(v, "install" | "add" | "update" | "up")))
            || words.iter().any(|w| w.text.starts_with("--post-renderer"))
    } else {
        let names = ["--enable-exec", "--enable-helm", "--enable-alpha-plugins"];
        words.iter().any(|w| option(w, &names))
    };
    // 클러스터의 주소와 글자로 넣는 값은 받아 오는 곳이 아니다.
    #[rustfmt::skip]
    let sources = ["f", "--filename", "k", "--kustomize", "--repo", "--values", "--set-file"];
    let opts = a.opts.iter().filter(|o| sources.contains(&o.name));
    let kustomize = !helm && a.name(0) == Some("kustomize");
    let mut from: Vec<_> = opts
        .filter_map(|o| Some((o.name, o.value?)))
        .filter(|(name, (v, open))| {
            // `--set-file 이름=값`.
            let v = match *name {
                "--set-file" => v.split_once('=').map_or(*v, |(_, v)| v),
                _ => v,
            };
            v.contains("://")
                || (*open && is_filled(v))
                || matches!(*name, "k" | "--kustomize") && is_remote(v)
        })
        .map(|(_, v)| v)
        .collect();
    // 차트는 맨 뒤의 이름이다.
    #[rustfmt::skip]
    let charts = ["template", "install", "upgrade", "pull", "fetch", "show", "inspect", "lint", "package"];
    let chart = (helm && a.name(0).is_some_and(|s| charts.contains(&s))) || kustomize;
    let last = a.names.len() - usize::from(!a.names.is_empty());
    let named = a
        .names
        .iter()
        .zip(&a.open)
        .enumerate()
        .filter(|(at, (w, open))| {
            (helm && is_url(w))
                || (kustomize && is_remote(w))
                || (chart && *at > 0 && *at == last && **open && is_filled(w))
        });
    from.extend(named.map(|(_, (w, open))| (*w, *open)));
    (from, runs)
}

/// 처음부터 셸이 채우는 값 — 무엇의 주소인지 모른다.
fn is_filled(value: &str) -> bool {
    value.starts_with(['$', '`']) && !is_here(value)
}

/// 낱말 전체가 주소인가. `이름=https://…` 는 넣는 값이다.
fn is_url(word: &str) -> bool {
    word.split_once("://")
        .is_some_and(|(scheme, _)| !scheme.contains('='))
}

/// kustomize 가 원격으로 읽는 주소인가. `https://` 없이 저장소 이름만 적어도 된다.
fn is_remote(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or_default();
    path.contains("://")
        || path.contains("?ref=")
        || path.starts_with("git@")
        || path.starts_with("git::")
        || (first.contains('.') && !first.starts_with('.') && path.matches('/').count() > 1)
}

/// kubectl·oc·helm 이 쓰는 연결과, 바꾸는 자원. `more` 는 줄에 없는 낱말이 뒤에 더 붙는다는 뜻이고, `may_read` 는 줄에 적힌 글을 읽어도 되는지 답한다.
pub(super) fn cluster(
    base: &str,
    words: &[Word],
    p: &Piece,
    more: bool,
    may_read: &mut dyn FnMut(&str) -> bool,
) -> (Option<Link>, Reconciler) {
    let helm = base == "helm";
    let a = Args::read(words, if helm { &HELM } else { &KUBECTL });
    if a.has(&["-h", "--help"]) {
        return (None, Reconciler::None);
    }
    if a.names.is_empty() {
        return if more {
            (Some(Link::Requests), Reconciler::Unknown)
        } else {
            (None, Reconciler::None)
        };
    }
    let Some(sub) = a.name(0) else {
        // 하위 명령의 자리를 모른다.
        return (Some(Link::Requests), targets(&a, 0));
    };
    if LOCAL.contains(&sub) || (helm && sub == "create") {
        return (None, Reconciler::None);
    }
    if helm {
        return (Some(Link::Requests), release(sub));
    }
    let link = match sub {
        "exec" | "port-forward" | "attach" | "cp" | "rsh" | "rsync" => Link::Stream,
        _ => Link::Requests,
    };
    (Some(link), changed(sub, &a, p, may_read))
}

/// 차트 안에 무엇이 있는지는 줄에 없다.
#[rustfmt::skip]
fn release(sub: &str) -> Reconciler {
    match sub {
        "dependency" | "dep" | "get" | "history" | "hist" | "list" | "ls" | "pull" | "fetch" | "push"
        | "registry" | "repo" | "search" | "show" | "inspect" | "status" | "verify" | "version" => Reconciler::None,
        "install" | "upgrade" | "rollback" | "uninstall" | "delete" | "del" | "un" | "test" => Reconciler::File,
        _ => Reconciler::Unknown,
    }
}

#[rustfmt::skip]
fn changed(sub: &str, a: &Args, p: &Piece, may_read: &mut dyn FnMut(&str) -> bool) -> Reconciler {
    let next = a.name(1);
    let at = match sub {
        "get" | "describe" | "logs" | "top" | "version" | "api-resources" | "api-versions" | "cluster-info"
        | "explain" | "diff" | "wait" | "events" | "proxy" | "exec" | "port-forward" | "attach" | "cp" | "rsh"
        | "rsync" | "debug" | "run" | "cordon" | "uncordon" | "drain" | "taint" => return Reconciler::None,
        "auth" if matches!(next, Some("can-i" | "whoami")) => return Reconciler::None,
        "rollout" if matches!(next, Some("status" | "history")) => return Reconciler::None,
        "apply" if next == Some("view-last-applied") => return Reconciler::None,
        // 파드가 쓰는 계정을 바꾼다.
        "set" if matches!(next, Some("serviceaccount" | "sa")) => return Reconciler::Named,
        "set" | "rollout" | "auth" => 2,
        "apply" if matches!(next, Some("set-last-applied" | "edit-last-applied")) => 2,
        "apply" | "create" | "patch" | "edit" | "replace" | "annotate" | "label" | "delete" | "scale"
        | "autoscale" | "expose" => 1,
        _ => return Reconciler::Unknown,
    };
    if let Some(o) = a.opts.iter().find(|o| o.name == "--raw") {
        // API 주소를 바로 적었다.
        let path = o.value.map_or("", |(v, _)| v);
        let named = path.split(['/', '?']).any(|s| group(s) == Reconciler::Named || kind(s) == Reconciler::Named);
        return if named { Reconciler::Named } else { Reconciler::Unknown };
    }
    files(a, p, may_read).unwrap_or_else(|| targets(a, at))
}

/// argocd·flux 가 바꾸는 자원. 하위 명령의 자리만 본다 — 뒤에 오는 것은 앱의 이름이다.
#[rustfmt::skip]
pub(super) fn deployer(base: &str, words: &[Word], more: bool) -> Reconciler {
    let a = Args::read(words, &DEPLOYER);
    // 하위 명령이 모자라면 도움말만 나온다. 뒤에 더 붙으면 무엇이 될지 모른다.
    let short = if more { Reconciler::Unknown } else { Reconciler::None };
    if a.has(&["-h", "--help"]) {
        return Reconciler::None;
    }
    if a.names.is_empty() {
        return short;
    }
    let Some(sub) = a.name(0) else {
        return Reconciler::Unknown;
    };
    if base == "flux" {
        return match sub {
            "build" | "check" | "completion" | "debug" | "diff" | "envsubst" | "events" | "export" | "get"
            | "help" | "list" | "logs" | "pull" | "stats" | "trace" | "tree" | "version" => Reconciler::None,
            "bootstrap" | "create" | "delete" | "install" | "migrate" | "push" | "reconcile" | "resume"
            | "suspend" | "tag" | "trigger" | "uninstall" => Reconciler::Named,
            _ => Reconciler::Unknown,
        };
    }
    match sub {
        "version" | "completion" | "context" | "configure" | "help" | "login" | "logout" | "relogin" => {
            return Reconciler::None;
        }
        "app" | "appset" | "proj" | "account" | "cluster" | "repo" | "repocreds" | "cert" | "gpg" => {}
        _ => return Reconciler::Unknown,
    }
    let at = if matches!(a.name(1), Some("actions" | "role" | "windows")) { 2 } else { 1 };
    if a.names.len() <= at {
        return short;
    }
    match a.name(at) {
        Some(
            "get" | "list" | "diff" | "history" | "logs" | "manifests" | "resources" | "get-resource" | "wait"
            | "generate" | "get-user-info" | "can-i" | "bcrypt",
        ) => Reconciler::None,
        Some(verb) if verb.contains(['$', '`']) => Reconciler::Unknown,
        Some(_) => Reconciler::Named,
        None => Reconciler::Unknown,
    }
}
