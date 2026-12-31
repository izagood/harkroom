//! 명령 글자에서 읽은 「무엇이 필요한가」와, 그것으로 어림한 새 판정의 답. **세는 데만 쓴다 — 여는 근거로 쓰지 않는다.**
//!
//! - 글자만 본다. 스크립트 안에서 하는 일은 모르고([`Needs::blind`]), 이름이 다른 프로그램으로 같은 일을 하면 놓친다.
//! - [`Needs`] 에는 명령의 글자가 없다. 갈래와 수뿐이라 그대로 서버로 보낸다. 보낼 파일의 경로([`SentFile`])는 따로 돌려주고, 부르는 쪽이
//!   크기만 더한 뒤 버린다.
//! - 앞에 붙는 프로그램(`env`·`sudo` 등)과 `sh -c` 는 벗기고 안쪽을 본다.

use super::ask::{Act, Backstop, Can, Credential, Lane, Mode, ShellAct};
use super::basis::Outside;
use super::door::{DoorRefused, Host, Seen, SendCap};
use super::settle::{Do, settle};
use super::state;
use super::verdict::{CardDraft, CardWhy, Unsure, Verdict};
use crate::command_line::cluster_command;
use crate::hard_to_undo::{Answer, Why};
use crate::shell_scan::{Piece, Word, scan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::num::NonZeroU64;

/// 이보다 긴 줄은 읽지 않고 모르는 것으로 센다.
const MAX_LINE: usize = 64 * 1024;
const MAX_DEPTH: usize = 4;
/// 목적지의 수와 KiB 의 상한 — 넘으면 이 값으로 적는다.
const MAX_HOSTS: u32 = 1_000;
const MAX_KIB: u64 = 1 << 30;

/// 목적지의 수(같은 곳을 두 번 적으면 두 번 센다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Hosts {
    /// 패키지 저장소에서 받는 명령.
    pub registry: u32,
    /// 주소를 읽었고 받기만 한다.
    pub read_known: u32,
    /// 처음 보는 곳. 주소에 변수가 들었거나 무엇을 보내는 것도 여기다.
    pub fresh: u32,
    /// 이 기기·내부망.
    pub closed: u32,
}

/// 연결의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Link {
    /// 요청이 하나하나 보인다(kubectl, helm).
    Requests,
    /// 시작만 보인다(kubectl exec, port-forward).
    Stream,
    /// 로그인만 대신할 수 있다(PostgreSQL, Redis).
    Login,
    /// 로그인이 명령과 같은 곳에 있어야 한다(클라우드 CLI, MySQL, MongoDB).
    Signed,
    /// 전용 통로가 있다(GitHub, git, docker).
    Gateway,
}

state! {
    /// 다른 프로그램이 대신 배포하거나 권한·비밀을 다루게 하는 자원(Argo CD 등)을 바꾸나.
    Reconciler {
        None = "none",
        /// 종류의 이름을 읽었다.
        Named = "named",
        /// 파일로 주어 종류를 모른다.
        File = "file",
    } else Unknown
}

state! {
    /// 바깥 사람의 글을 읽나.
    Reads {
        None = "none",
        /// 일반 웹 주소.
        Web = "web",
        /// GitHub 의 이슈·PR·토론.
        Forum = "forum",
    } else Unknown
}

/// 명령 한 줄에 필요한 것.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Needs {
    pub hosts: Hosts,
    /// 안에서 무엇을 하는지 모르는 프로그램이 있다 — 처음 보는 곳에 닿을 수 있다.
    pub blind: bool,
    pub links: BTreeSet<Link>,
    pub reconciler: Reconciler,
    pub reads: Reads,
    /// 줄에서 읽은, 밖으로 보내는 양(KiB, 올림).
    pub send_kib: u64,
    /// 양을 모르는 보내기가 있다.
    pub send_open: bool,
}

impl Default for Needs {
    fn default() -> Self {
        Self {
            hosts: Hosts::default(),
            blind: false,
            links: BTreeSet::new(),
            reconciler: Reconciler::None,
            reads: Reads::None,
            send_kib: 0,
            send_open: false,
        }
    }
}

impl Needs {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// 보내는 양에 바이트를 더한다. 양은 KiB 로 올려 적는다 — 짧은 값의 길이가 남지 않는다.
    pub fn add_sent(&mut self, bytes: u64) {
        if bytes > 0 {
            self.send_kib = (self.send_kib + bytes.div_ceil(1024)).min(MAX_KIB);
        }
    }

    /// 다른 프로세스에서 온 값의 수를 상한에 맞춘다.
    pub fn capped(mut self) -> Self {
        let h = &mut self.hosts;
        for n in [
            &mut h.registry,
            &mut h.read_known,
            &mut h.fresh,
            &mut h.closed,
        ] {
            *n = (*n).min(MAX_HOSTS);
        }
        self.send_kib = self.send_kib.min(MAX_KIB);
        self
    }
}

/// 보낼 파일. 이 프로세스 밖으로 내지 않는다.
#[derive(Clone, PartialEq, Eq)]
pub struct SentFile(pub String);

/// 앞에 붙어 다른 명령을 돌리는 프로그램. 그 옵션은 건너뛴다.
const WRAPPERS: &[&str] = &[
    "env", "sudo", "nohup", "time", "exec", "command", "timeout", "nice", "stdbuf", "xargs",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];
/// 안에서 무엇을 하는지 줄로는 모르는 프로그램.
const RUNNERS: &[&str] = &[
    "python", "python3", "node", "deno", "bun", "ruby", "perl", "php", "tsx", "ts-node", "make",
    "just", "task", "go", "java",
];
const INSTALLERS: &[&str] = &[
    "npm", "pnpm", "yarn", "bun", "pip", "pip3", "uv", "poetry", "cargo", "go", "gem", "brew",
    "apt", "apt-get", "bundle",
];
const INSTALLS: &[&str] = &[
    "install", "i", "ci", "add", "update", "upgrade", "fetch", "download", "sync", "get", "dlx",
    "tidy",
];
const HTTP: &[&str] = &["curl", "wget", "http", "https", "xh"];
/// 주소를 옵션 없이 받는 보내기·잇기 프로그램.
const REMOTES: &[&str] = &["ssh", "scp", "sftp", "rsync", "nc", "ncat", "telnet", "ftp"];
const LOGINS: &[&str] = &[
    "psql",
    "pg_dump",
    "pg_restore",
    "pg_dumpall",
    "redis-cli",
    "valkey-cli",
];
const SIGNED: &[&str] = &[
    "aws",
    "gcloud",
    "gsutil",
    "az",
    "mysql",
    "mysqldump",
    "mariadb",
    "mongo",
    "mongosh",
    "mongodump",
    "mongorestore",
];
/// 클러스터에 가지 않는 하위 명령.
const CLUSTER_LOCAL: &[&str] = &[
    "config",
    "completion",
    "help",
    "options",
    "kustomize",
    "template",
    "lint",
    "package",
    "create-chart",
    "env",
    "plugin",
];
const CLUSTER_WRITES: &[&str] = &[
    "apply", "create", "patch", "edit", "replace", "annotate", "label", "set", "delete",
];
const GIT_REMOTE: &[&str] = &[
    "fetch",
    "pull",
    "clone",
    "push",
    "ls-remote",
    "submodule",
    "remote",
];
/// 다른 프로그램이 대신 배포하거나, 비밀·인증서·정책·권한을 다루게 하는 자원의 종류(단수, 소문자).
const RECONCILED: &[&str] = &[
    "application",
    "applicationset",
    "appproject",
    "kustomization",
    "helmrelease",
    "gitrepository",
    "helmrepository",
    "ocirepository",
    "composition",
    "compositeresourcedefinition",
    "externalsecret",
    "clusterexternalsecret",
    "secretstore",
    "clustersecretstore",
    "pushsecret",
    "sealedsecret",
    "vaultauth",
    "vaultstaticsecret",
    "vaultdynamicsecret",
    "certificate",
    "certificaterequest",
    "issuer",
    "clusterissuer",
    "clusterpolicy",
    "constrainttemplate",
    "authorizationpolicy",
    "clusterroletemplatebinding",
    "projectroletemplatebinding",
    "globalrolebinding",
    "taskrun",
    "pipelinerun",
    "workflow",
    "cronworkflow",
    "workflowtemplate",
    "customresourcedefinition",
    "crd",
];

/// 자원의 종류인가 — `종류`·`종류/이름`·`종류.무리/이름`, 복수도 받는다.
fn reconciled(word: &str) -> bool {
    word.split(',').any(|w| {
        let kind = w.split(['/', '.']).next().unwrap_or_default();
        let kind = kind.to_ascii_lowercase();
        let one = kind.strip_suffix("ies").map(|s| format!("{s}y"));
        [Some(kind.as_str()), kind.strip_suffix('s'), one.as_deref()]
            .into_iter()
            .flatten()
            .any(|k| RECONCILED.contains(&k))
    })
}

/// 명령 한 줄에 필요한 것과, 크기를 더할 파일들.
pub fn needs(line: &str) -> (Needs, Vec<SentFile>) {
    let mut r = Reader {
        n: Needs::default(),
        files: Vec::new(),
    };
    if line.len() > MAX_LINE {
        r.n.blind = true;
    } else {
        r.line(line, 0);
    }
    (r.n.capped(), r.files)
}

struct Reader {
    n: Needs,
    files: Vec<SentFile>,
}

impl Reader {
    fn line(&mut self, line: &str, depth: usize) {
        if depth > MAX_DEPTH {
            self.n.blind = true;
            return;
        }
        let s = scan(line);
        self.n.blind |= s.broken;
        for inner in &s.nested {
            self.line(inner, depth + 1);
        }
        for p in &s.pieces {
            self.piece(p, depth);
        }
    }

    fn piece(&mut self, p: &Piece, depth: usize) {
        let mut words = p.words.as_slice();
        // 셸의 예약어·변수 앞붙임·감싸는 프로그램을 벗긴다.
        let name = loop {
            let Some((first, rest)) = words.split_first() else {
                return;
            };
            words = rest;
            let base = first.text.rsplit('/').next().unwrap_or_default();
            if first.open && !is_assignment(&first.text) {
                self.n.blind = true;
                return;
            }
            if is_assignment(&first.text)
                || (!first.quoted
                    && matches!(
                        base,
                        "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "{"
                    ))
            {
                continue;
            }
            if WRAPPERS.contains(&base) {
                while words.first().is_some_and(|w| {
                    w.text.starts_with('-')
                        || w.text.starts_with(|c: char| c.is_ascii_digit())
                        || w.text == "{}"
                }) {
                    words = &words[1..];
                }
                continue;
            }
            break (first.text.as_str(), base);
        };
        let (path, base) = name;
        let args: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        let sub = args.iter().find(|a| !a.starts_with('-')).copied();
        let bare = args
            .iter()
            .all(|a| matches!(*a, "--version" | "-V" | "--help" | "-h"));
        if !args.is_empty() && bare {
            return;
        }
        match base {
            b if SHELLS.contains(&b) => match args.iter().position(|a| is_dash_c(a)) {
                Some(at) => match words.get(at + 1) {
                    Some(w) if !w.open => self.line(&w.text, depth + 1),
                    _ => self.n.blind = true,
                },
                None => match &p.stdin {
                    Some(text) if !p.stdin_open => self.line(text, depth + 1),
                    _ => self.n.blind = true,
                },
            },
            "npx" | "uvx" | "bunx" => {
                self.n.hosts.registry += 1;
                self.n.blind = true;
            }
            b if INSTALLERS.contains(&b) && sub.is_some_and(|s| INSTALLS.contains(&s)) => {
                self.n.hosts.registry += 1;
            }
            b if HTTP.contains(&b) => self.http(words, p),
            b if REMOTES.contains(&b) => {
                // `rsync a b` 처럼 이 기기 안에서 도는 것은 뺀다.
                if b == "rsync" && !args.iter().any(|a| a.contains(':')) {
                    return;
                }
                self.n.hosts.fresh += 1;
                self.n.send_open = true;
            }
            b if LOGINS.contains(&b) => {
                self.n.links.insert(Link::Login);
            }
            b if SIGNED.contains(&b) => {
                self.n.links.insert(Link::Signed);
            }
            "kubectl" | "helm" => self.cluster(base, &args, p),
            "argocd" | "flux" => {
                self.n.links.insert(Link::Requests);
                let reads = ["get", "list", "diff", "history", "logs", "version", "check"];
                if !args.iter().any(|a| reads.contains(a)) {
                    self.n.reconciler = Reconciler::Named;
                }
            }
            "git" => {
                if args.iter().any(|a| GIT_REMOTE.contains(a)) {
                    self.n.links.insert(Link::Gateway);
                    self.n.send_open |= args.contains(&"push");
                }
            }
            "gh" => self.gh(&args),
            "docker" | "podman" => {
                self.n.links.insert(Link::Gateway);
                self.n.send_open |= args.contains(&"push");
            }
            b if RUNNERS.contains(&b) || INSTALLERS.contains(&b) => self.n.blind = true,
            // 파일을 바로 돌린다.
            _ if path.contains('/') && !is_system(path) => self.n.blind = true,
            _ => {}
        }
    }

    fn gh(&mut self, args: &[&str]) {
        self.n.links.insert(Link::Gateway);
        let talk = |s: &str| {
            ["issues", "pulls", "comments", "discussions", "reviews"]
                .iter()
                .any(|w| s.split(['/', '?']).any(|p| p == *w))
        };
        let mut named = args.iter().filter(|a| !a.starts_with('-'));
        let reads = match (named.next(), named.next()) {
            (Some(&("issue" | "pr" | "discussion")), Some(&verb)) => {
                matches!(verb, "view" | "list" | "diff" | "checkout" | "status")
            }
            (Some(&"api"), _) => args.iter().any(|a| talk(a)),
            (Some(&"search"), Some(&what)) => matches!(what, "issues" | "prs"),
            _ => false,
        };
        if reads {
            self.n.reads = Reads::Forum;
        }
    }

    fn cluster(&mut self, base: &str, args: &[&str], p: &Piece) {
        let mut all = vec![base];
        all.extend(args);
        let (sub, rest) = match cluster_command(&all) {
            Some(c) => (c.sub, c.rest),
            // 하위 명령의 자리를 모른다 — 요청이 가는 것으로만 센다.
            None => ("", args),
        };
        if CLUSTER_LOCAL.contains(&sub) || (base == "helm" && sub == "create") {
            return;
        }
        let stream = base == "kubectl" && matches!(sub, "exec" | "port-forward" | "attach" | "cp");
        self.n
            .links
            .insert(if stream { Link::Stream } else { Link::Requests });
        if base != "kubectl" || !CLUSTER_WRITES.contains(&sub) {
            return;
        }
        let from_file = rest
            .iter()
            .any(|a| matches!(*a, "-k" | "--kustomize" | "--filename") || a.starts_with("-f"))
            || rest.iter().any(|a| a.starts_with("--filename="));
        let inline: Vec<&str> = p
            .stdin
            .as_deref()
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim_start_matches(['-', ' ']).strip_prefix("kind:"))
            .map(|k| k.trim().trim_matches(['"', '\'']))
            .collect();
        // 이름 자리만 본다. 옵션의 값은 종류가 아니다.
        let named = rest.iter().take_while(|a| !a.starts_with('-'));
        let named = if from_file {
            inline.iter().any(|k| reconciled(k))
        } else {
            named.take(2).any(|w| reconciled(w))
        };
        if named {
            self.n.reconciler = Reconciler::Named;
        } else if from_file && inline.is_empty() && self.n.reconciler == Reconciler::None {
            self.n.reconciler = Reconciler::File;
        }
    }

    fn http(&mut self, words: &[Word], p: &Piece) {
        let mut sends = false;
        let mut urls: Vec<&Word> = Vec::new();
        let mut at = 0;
        while let Some(w) = words.get(at) {
            at += 1;
            if let Some((name, glued)) = body_option(&w.text) {
                sends = true;
                let value = match glued {
                    Some(v) => Some((v, w.open)),
                    None => {
                        at += 1;
                        words.get(at - 1).map(|v| (v.text.as_str(), v.open))
                    }
                };
                self.sent(name, value, p);
            } else if w.text.contains("://") && !w.text.starts_with('-') {
                urls.push(w);
            } else if matches!(
                w.text.as_str(),
                "-o" | "-H" | "-u" | "-A" | "-e" | "-b" | "-X" | "-w" | "-m" | "--header"
            ) {
                at += 1;
            }
        }
        if urls.is_empty() {
            // 주소가 `://` 없이 적혔거나 변수에 들었다.
            self.n.hosts.fresh += 1;
        }
        for u in urls {
            let seen = if sends || u.open {
                Seen::New
            } else {
                Seen::ReadKnown
            };
            if !u.open {
                let query = u.text.split_once('?').map_or("", |(_, q)| q);
                self.n.add_sent(query.len() as u64);
            }
            let cap = SendCap(NonZeroU64::MIN);
            let (host, port) = host_of(&u.text);
            match Host::new(host, port, cap, seen) {
                Err(DoorRefused::ClosedHost) => self.n.hosts.closed += 1,
                Ok(h) if !h.seen().is_new() => {
                    self.n.hosts.read_known += 1;
                    let reads = if is_forum(&u.text) {
                        Reads::Forum
                    } else {
                        Reads::Web
                    };
                    if self.n.reads != Reads::Forum {
                        self.n.reads = reads;
                    }
                }
                _ => self.n.hosts.fresh += 1,
            }
        }
    }

    /// 보내는 값 하나.
    fn sent(&mut self, name: &str, value: Option<(&str, bool)>, p: &Piece) {
        let Some((text, false)) = value else {
            self.n.send_open = true;
            return;
        };
        let raw = matches!(name, "--data-raw" | "--form-string" | "--post-data");
        let file = match name {
            _ if raw => None,
            "-T" | "--upload-file" | "--post-file" | "--body-file" => Some(text),
            "-F" | "--form" => text
                .split_once(['@', '<'])
                .map(|(_, f)| f.split(';').next().unwrap_or(f)),
            "--data-urlencode" => text.split_once('@').map(|(_, f)| f),
            _ => text.strip_prefix('@'),
        };
        match file {
            Some("-" | ".") => match &p.stdin {
                Some(body) if !p.stdin_open => self.n.add_sent(body.len() as u64),
                _ => self.n.send_open = true,
            },
            Some(f) => self.files.push(SentFile(f.to_owned())),
            None => self.n.add_sent(text.len() as u64),
        }
    }
}

/// 본문을 보내는 옵션이면 그 이름과, 붙여 적은 값.
fn body_option(word: &str) -> Option<(&str, Option<&str>)> {
    const LONG: &[&str] = &[
        "--data",
        "--data-raw",
        "--data-binary",
        "--data-ascii",
        "--data-urlencode",
        "--json",
        "--form",
        "--form-string",
        "--upload-file",
        "--post-data",
        "--post-file",
        "--body-data",
        "--body-file",
    ];
    if word.starts_with("--") {
        let (name, value) = word
            .split_once('=')
            .map_or((word, None), |(n, v)| (n, Some(v)));
        return LONG.contains(&name).then_some((name, value));
    }
    let short = ["-d", "-F", "-T"]
        .into_iter()
        .find(|o| word.starts_with(o))?;
    Some((short, Some(&word[2..]).filter(|v| !v.is_empty())))
}

fn is_dash_c(word: &str) -> bool {
    word.len() > 1 && word.starts_with('-') && !word.starts_with("--") && word.ends_with('c')
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(n, _)| {
        !n.is_empty()
            && !n.starts_with(|c: char| c.is_ascii_digit())
            && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

fn is_system(path: &str) -> bool {
    ["/bin/", "/usr/", "/sbin/", "/opt/homebrew/"]
        .iter()
        .any(|d| path.starts_with(d))
}

/// 주소의 이름과 포트. 못 읽으면 빈 이름이다.
fn host_of(url: &str) -> (&str, u16) {
    let Some((scheme, rest)) = url.split_once("://") else {
        return ("", 0);
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let port = if scheme.eq_ignore_ascii_case("http") {
        80
    } else {
        443
    };
    match host.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, p.parse().unwrap_or(0)),
        _ => (host, port),
    }
}

fn is_forum(url: &str) -> bool {
    let (host, _) = host_of(url);
    matches!(host, "github.com" | "api.github.com")
        && url
            .split(['/', '?', '#'])
            .any(|p| matches!(p, "issues" | "pull" | "pulls" | "discussions" | "comments"))
}

/* ───────────── 어림한 답 ───────────── */

/// 이 턴이 무엇에 기대어 도나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Footing {
    /// 사람이 시킨 일. 시켜도 되는 사람인지는 아직 확인하지 않는다.
    Person,
    /// 뿌리를 모르고, 맡은 역할 안의 일로 본다. 바깥 글은 「모름」이다.
    Role,
    /// 뿌리를 모르고 역할도 없다.
    Nothing,
}

/// 새 판정이면 어땠을까.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sketch {
    pub act: Do,
    /// 카드라면 그 까닭.
    pub card: Option<CardWhy>,
}

/// 위험한 명령 표의 갈래 → 묻는 까닭. 모르는 갈래는 되살릴 수 없는 것으로 본다.
pub fn card_why(kind: &str) -> CardWhy {
    match kind {
        "external" | "public" => CardWhy::SendsOut,
        "access" | "secret" | "payment" => CardWhy::WidensPower,
        _ => CardWhy::Irreversible,
    }
}

/// 상자가 있는 하네스라고 보고 어림한다. `kind` 는 표에서 걸린, 묻는 줄의 갈래다.
///
/// 맡긴 연결은 이미 있는 것으로 본다. 허락의 근거를 확인할 길이 아직 없어, 허락 대신 「모름」으로 적는다 — 할 일은 똑같이 상자다.
pub fn sketch(
    answer: Answer,
    why: Option<Why>,
    kind: Option<&str>,
    needs: &Needs,
    on: Footing,
) -> Sketch {
    let ask = |why| {
        Verdict::AskHuman(CardDraft {
            why,
            text: String::new(),
        })
    };
    let outside = match on {
        Footing::Person => Outside::No,
        Footing::Role | Footing::Nothing => Outside::Unknown,
    };
    let h = &needs.hosts;
    let doors = h.registry + h.read_known + h.fresh > 0 || !needs.links.is_empty();
    let verdict = if answer == Answer::Ask && why != Some(Why::NoTable) {
        ask(kind.map_or(CardWhy::Irreversible, card_why))
    } else if needs.reconciler == Reconciler::Named {
        ask(CardWhy::WidensPower)
    } else if h.closed > 0 {
        Verdict::Deny {
            why: "closed host".into(),
            instead: "none".into(),
        }
    } else if on == Footing::Nothing && doors {
        ask(CardWhy::NotAsked)
    } else if needs.links.contains(&Link::Signed) {
        ask(CardWhy::Connection)
    } else if h.fresh > 0 && outside.asks_before_new_host() {
        ask(CardWhy::NewHostWithOutside)
    } else {
        Verdict::Unsure {
            why: match answer {
                Answer::Clear => Unsure::Clear,
                Answer::Unread | Answer::Ask => Unsure::Unread,
            },
        }
    };
    let card = match &verdict {
        Verdict::AskHuman(c) => Some(c.why),
        _ => None,
    };
    let act = settle(
        &Act::Shell(ShellAct {
            line: String::new(),
        }),
        &Lane {
            harness: String::new(),
            credential: Credential::Unknown,
            mode: Mode::Auto,
        },
        &Can {
            backstop: Backstop::Box,
            wait_secs: 0,
            rewrite: true,
        },
        Ok(verdict),
    );
    Sketch { act, card }
}
