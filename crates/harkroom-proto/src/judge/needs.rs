//! 명령 글자에서 읽은 「무엇이 필요한가」와, 그것으로 어림한 새 판정의 답. **세는 데만 쓴다 — 여는 근거로 쓰지 않는다.**
//!
//! - 글자만 본다. 스크립트 안에서 하는 일은 모르고([`Needs::blind`]), 이름이 다른 프로그램으로 같은 일을 하면 놓친다.
//! - [`Needs`] 에는 명령의 글자가 없다. 갈래와 수뿐이라 그대로 서버로 보낸다. 보낼 파일의 경로([`SentFile`])는 따로 돌려주고, 부르는 쪽이
//!   크기만 더한 뒤 버린다.
//! - 앞에 붙는 프로그램(`env`·`sudo` 등)과 `sh -c` 는 벗기고 안쪽을 본다.
//! - 모르는 프로그램과 모르는 종류는 「없음」이 아니라 모르는 것으로 센다.

use super::ask::{Act, Backstop, Can, Credential, Lane, Mode, ShellAct};
use super::basis::Outside;
use super::cluster::{cluster, deployer, fetched, worse};
use super::door::{DoorRefused, Host, Seen, SendCap};
use super::options::{
    FOUND, ITEM, Opt, Spec, fill, full_names, glued, is_here, only_options, option,
};
use super::runs;
use super::settle::{Do, settle};
use super::state;
use super::verdict::{CardDraft, CardWhy, Unsure, Verdict};
use crate::hard_to_undo::{Answer, Why};
use crate::shell_scan::{Join, Piece, Word, scan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::num::NonZeroU64;

/// 이보다 긴 줄은 읽지 않고 모르는 것으로 센다.
const MAX_LINE: usize = 64 * 1024;
/// 명령 안의 명령을 읽는 깊이.
const MAX_DEPTH: usize = 4;
/// 줄 하나에서 읽는 명령의 수. 넘으면 나머지는 읽지 않고 모르는 것으로 센다.
const MAX_COMMANDS: usize = 1_000;
/// 그 명령들의 낱말을 더한 수. 보통의 줄은 [`MAX_LINE`] 안에서 이 수에 닿지 않는다.
const MAX_WORDS: usize = 40_000;
/// 줄 하나를 읽으며 훑는 글의 바이트를 더한 값. 보통의 줄은 이 값에 닿지 않는다.
const MAX_READ: usize = 1024 * 1024;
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
    /// 안에서 무엇을 하는지 모르거나 처음 보는 프로그램이 있다 — 처음 보는 곳에 닿을 수 있다.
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

/// 앞에 붙어 다른 명령을 돌리는 프로그램과, 값을 받는 그 옵션.
#[rustfmt::skip]
const WRAPPERS: &[(&str, Spec)] = &[
    ("env", wrapper("uCaPS", &["--unset", "--chdir", "--argv0", "--split-string"])),
    ("sudo", wrapper("ughpCTRDUrt", &[
        "--user", "--group", "--host", "--prompt", "--close-from", "--command-timeout", "--chroot", "--chdir",
        "--other-user", "--role", "--type",
    ])),
    ("doas", wrapper("uC", &[])),
    ("nohup", wrapper("", &[])),
    ("setsid", wrapper("", &[])),
    ("time", wrapper("fo", &["--format", "--output"])),
    ("exec", wrapper("a", &[])),
    ("command", wrapper("", &[])),
    ("builtin", wrapper("", &[])),
    ("timeout", wrapper("sk", &["--signal", "--kill-after"])),
    ("nice", wrapper("n", &["--adjustment"])),
    ("ionice", wrapper("cn", &["--class", "--classdata"])),
    ("stdbuf", wrapper("ioe", &["--input", "--output", "--error"])),
    ("xargs", XARGS),
];

const XARGS: Spec = Spec {
    short: "InPLdEasJRS",
    long: &[
        "--arg-file",
        "--delimiter",
        "--max-args",
        "--max-procs",
        "--max-chars",
        "--process-slot-var",
    ],
    switches: ("", &["--replace", "--max-lines"]),
};

const fn wrapper(short: &'static str, long: &'static [&'static str]) -> Spec {
    Spec {
        short,
        long,
        switches: ("", &[]),
    }
}

/// 이 기기의 글·파일만 다루고 다른 명령을 돌리지 않는 프로그램과 셸의 말. 몇몇은 옵션에 따라 돌린다([`runs`]). 여기에도 아래 갈래에도 없으면 모르는 프로그램이다.
#[rustfmt::skip]
const PLAIN: &[&str] = &[
    ":", "[", "[[", "}", "alias", "bg", "break", "case", "cd", "continue", "declare", "dirs", "disown", "done",
    "echo", "esac", "exit", "export", "false", "fg", "fi", "for", "function", "getopts", "hash", "jobs", "kill",
    "let", "local", "popd", "printf", "pushd", "pwd", "read", "readonly", "return", "select", "set", "setopt",
    "shift", "shopt", "test", "true", "type", "typeset", "ulimit", "umask", "unalias", "unset", "wait", "which",
    "awk", "base64", "basename", "bat", "bzip2", "cat", "chgrp", "chmod", "chown", "cksum", "clear", "cmp",
    "column", "comm", "cp", "cut", "date", "dd", "df", "diff", "dirname", "du", "egrep", "expand", "expr",
    "fgrep", "file", "fmt", "fold", "free", "gawk", "grep", "groups", "gunzip", "gzip", "head", "hexdump",
    "hostname", "iconv", "id", "install", "jq", "killall", "less", "ln", "ls", "lsof", "md5", "md5sum", "mkdir",
    "mktemp", "more", "mv", "nl", "nproc", "od", "paste", "patch", "pgrep", "pkill", "printenv", "ps",
    "readlink", "realpath", "rev", "rg", "rm", "rmdir", "sed", "seq", "sha1sum", "sha256sum", "shasum", "shred",
    "shuf", "sleep", "sort", "split", "stat", "strings", "sum", "sw_vers", "sync", "tac", "tail", "tar", "tee",
    "touch", "tr", "tree", "truncate", "tty", "uname", "unexpand", "uniq", "unzip", "uptime", "wc", "whereis",
    "whoami", "xxd", "xz", "yes", "yq", "zcat", "zip", "zstd",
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
const REMOTES: &[&str] = &[
    "ssh", "scp", "sftp", "rsync", "nc", "ncat", "telnet", "ftp", "socat", "rclone",
];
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
const GIT_REMOTE: &[&str] = &[
    "fetch",
    "pull",
    "clone",
    "push",
    "ls-remote",
    "submodule",
    "remote",
];
/// 명령 한 줄에 필요한 것과, 크기를 더할 파일들.
pub fn needs(line: &str) -> (Needs, Vec<SentFile>) {
    let mut r = Reader {
        n: Needs::default(),
        files: Vec::new(),
        commands: 0,
        words: 0,
        read: 0,
    };
    if line.len() > MAX_LINE {
        r.n.blind = true;
    } else {
        r.line(line, 0);
        r.sockets(line);
    }
    (r.n.capped(), r.files)
}

struct Reader {
    n: Needs,
    files: Vec<SentFile>,
    /// 지금까지 읽은 명령의 수.
    commands: usize,
    /// 그 명령들의 낱말을 더한 수.
    words: usize,
    /// 지금까지 훑은 글의 바이트.
    read: usize,
}

impl Reader {
    /// 이 글을 훑어도 되나. 안 되면 모르는 것으로 적는다.
    fn may_read(&mut self, text: &str) -> bool {
        self.read = self.read.saturating_add(text.len());
        self.n.blind |= self.spent();
        !self.spent()
    }

    fn line(&mut self, line: &str, depth: usize) {
        if depth > MAX_DEPTH {
            self.n.blind = true;
            return;
        }
        if !self.may_read(line) {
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

    /// 셸이 파일처럼 여는 연결(`/dev/tcp/이름/포트`).
    fn sockets(&mut self, line: &str) {
        for dev in ["/dev/tcp/", "/dev/udp/"] {
            for (at, _) in line.match_indices(dev) {
                let mut rest = line[at + dev.len()..].split('/');
                let host = rest.next().unwrap_or_default();
                let port = rest.next().unwrap_or_default();
                let port = port.split(|c: char| !c.is_ascii_digit()).next();
                let port = port.and_then(|p| p.parse().ok()).unwrap_or(0);
                match Host::new(host, port, SendCap(NonZeroU64::MIN), Seen::New) {
                    Err(DoorRefused::ClosedHost) => self.n.hosts.closed += 1,
                    _ => self.n.hosts.fresh += 1,
                }
                self.n.send_open = true;
            }
        }
    }

    /// 표준 입력을 명령으로 읽는 셸.
    fn typed(&mut self, p: &Piece, depth: usize) {
        match &p.stdin {
            Some(text) if !p.stdin_open => self.line(text, depth + 1),
            _ => self.n.blind = true,
        }
    }

    fn shell(&mut self, words: &[Word], p: &Piece, depth: usize) {
        let mut at = 0;
        let mut typed = false;
        while let Some(w) = words.get(at) {
            let text = w.text.as_str();
            if is_dash_c(text) {
                match words.get(at + 1) {
                    Some(w) if !w.open => self.line(&w.text, depth + 1),
                    Some(w) if [ITEM, FOUND].iter().any(|i| w.text.contains(i)) => {
                        self.n.blind = true;
                        self.line(&w.text, depth + 1);
                    }
                    _ => self.n.blind = true,
                }
                return;
            }
            at += 1;
            match text {
                "-" | "--" => break,
                "--rcfile" | "--init-file" => {
                    self.n.blind = true;
                    at += 1;
                }
                _ if text.starts_with("--") => {}
                _ if text.starts_with(['-', '+']) => {
                    typed |= text.starts_with('-') && text.contains('s');
                    at += usize::from(text.ends_with(['o', 'O']));
                }
                _ => {
                    at -= 1;
                    break;
                }
            }
        }
        // 뒤에 낱말이 남으면 스크립트 파일이다.
        if words.len() > at && !typed {
            self.n.blind = true;
        } else {
            self.typed(p, depth);
        }
    }

    fn piece(&mut self, p: &Piece, depth: usize) {
        self.command(&p.words, p, depth, false);
    }

    /// 줄 하나에서 읽을 만큼 읽었다.
    fn spent(&self) -> bool {
        self.commands > MAX_COMMANDS || self.words > MAX_WORDS || self.read > MAX_READ
    }

    /// `more` 는 줄에 없는 낱말이 뒤에 더 붙는다는 뜻이다.
    fn command(&mut self, mut words: &[Word], p: &Piece, depth: usize, mut more: bool) {
        self.commands += 1;
        self.words += words.len();
        self.read += words.iter().map(|w| w.text.len()).sum::<usize>();
        if depth > MAX_DEPTH || self.spent() {
            self.n.blind = true;
            return;
        }
        // 셸의 예약어·변수 앞붙임·감싸는 프로그램을 벗긴다.
        // 앞의 프로그램이 명령 없이도 셸을 띄운다.
        let mut opens_shell = false;
        let mut last = "";
        // 맨 안쪽 `xargs` 의 바깥에서 낱말이 더 붙는다.
        let mut outer = false;
        let name = loop {
            let Some((first, rest)) = words.split_first() else {
                if opens_shell {
                    self.typed(p, depth);
                }
                // 명령이 없는 `xargs` 는 받은 낱말을 적기만 한다. 바깥에서 붙는 낱말은 그 명령이 된다.
                self.n.blind |= if last == "xargs" { outer } else { more };
                return;
            };
            words = rest;
            let base = first.text.rsplit('/').next().unwrap_or_default();
            if first.open && !is_assignment(&first.text) {
                self.n.blind = true;
                return;
            }
            self.n.blind |= is_assignment(&first.text) && runs::names_a_program(&first.text);
            if is_assignment(&first.text)
                || (!first.quoted
                    && matches!(
                        base,
                        "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "{"
                    ))
            {
                continue;
            }
            if let Some((_, spec)) = WRAPPERS.iter().find(|(n, _)| *n == base) {
                last = base;
                if base == "xargs" {
                    outer = more;
                    more = true;
                    let (place, rest) = Place::read(words);
                    words = rest;
                    if let Some(place) = place {
                        self.n.blind |= place.open;
                        let more = outer || place.misses(words);
                        self.command(&place.fill(words), p, depth + 1, more);
                        return;
                    }
                    continue;
                }
                while let Some(o) = option(words, spec) {
                    opens_shell |= matches!(base, "sudo" | "doas") && starts_shell(&words[0], spec);
                    if base == "env" && matches!(o.name, "S" | "--split-string") {
                        // 명령이 글 하나로 들었다. 뒤 낱말이 그 명령에 붙는다.
                        self.n.blind = true;
                        if let Some((text, false)) = o.value {
                            self.line(text, depth + 1);
                        }
                        return;
                    }
                    if base == "command" && o.name.contains(['v', 'V']) {
                        return;
                    }
                    let end = o.name == "--";
                    words = &words[o.used..];
                    if end {
                        break;
                    }
                }
                if base == "timeout" {
                    words = words.get(1..).unwrap_or_default();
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
            b if SHELLS.contains(&b) => self.shell(words, p, depth),
            "eval" => {
                if words.iter().any(|w| w.open) {
                    self.n.blind = true;
                } else {
                    self.line(&args.join(" "), depth + 1);
                }
            }
            "find" => {
                self.n.blind |= more && only_options(words);
                let runs = |a: &&str| matches!(*a, "-exec" | "-execdir" | "-ok" | "-okdir");
                for (at, _) in args.iter().enumerate().filter(|(_, a)| runs(a)) {
                    if self.spent() {
                        break;
                    }
                    let inner = &words[at + 1..];
                    let end = inner
                        .iter()
                        .position(|w| matches!(w.text.as_str(), ";" | "+"));
                    let inner = fill(&inner[..end.unwrap_or(inner.len())], "{}", FOUND);
                    self.command(&inner, p, depth + 1, false);
                }
            }
            "npx" | "uvx" | "bunx" => {
                self.n.hosts.registry += 1;
                self.n.blind = true;
            }
            b if INSTALLERS.contains(&b) && sub.is_some_and(|s| INSTALLS.contains(&s)) => {
                self.n.hosts.registry += 1;
            }
            b if HTTP.contains(&b) => self.http(b, words, p),
            b if REMOTES.contains(&b) => {
                // `rsync a b` 처럼 이 기기 안에서 도는 것은 뺀다.
                let away = |w: &Word| (w.open && !is_here(&w.text)) || w.text.contains(':');
                if matches!(b, "rsync" | "rclone") && !more && !words.iter().any(away) {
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
            "kubectl" | "oc" | "helm" => {
                let (link, reconciler) = cluster(base, words, p, more, &mut |t| self.may_read(t));
                self.n.links.extend(link);
                let (from, runs) = fetched(base, words, more);
                self.n.blind |= runs;
                for (url, open) in from {
                    self.address(url, open, false);
                }
                self.n.reconciler = worse(self.n.reconciler, reconciler);
            }
            "argocd" | "flux" => {
                self.n.links.insert(Link::Requests);
                self.n.reconciler = worse(self.n.reconciler, deployer(base, words, more));
            }
            "git" => {
                self.n.blind |= runs::git(words, more);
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
            "alias" => {
                // 뒤에 이 이름으로 부를 명령이다.
                for (_, run) in words.iter().filter_map(|w| w.text.split_once('=')) {
                    self.line(run, depth + 1);
                }
                self.n.blind |= words.iter().any(|w| w.open);
            }
            "export" | "declare" | "typeset" | "local" | "readonly" => {
                self.n.blind |= args.iter().any(|a| runs::names_a_program(a));
            }
            b => {
                self.n.blind |= !PLAIN.contains(&b) || runs::runs_another(b, words, more);
                if b == "tar" && runs::tar_remote(words) {
                    self.n.hosts.fresh += 1;
                    self.n.send_open = true;
                }
            }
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

    fn http(&mut self, base: &str, words: &[Word], p: &Piece) {
        let (spec, bodies) = match base {
            "curl" => (&CURL, CURL_BODIES),
            "wget" => (&WGET, WGET_BODIES),
            _ => (&HTTPIE, HTTPIE_BODIES),
        };
        let mut sends = false;
        let mut urls: Vec<(&str, bool)> = Vec::new();
        let mut names: Vec<&Word> = Vec::new();
        let mut at = 0;
        while let Some(w) = words.get(at) {
            let Some(Opt {
                name, value, used, ..
            }) = option(&words[at..], spec)
            else {
                names.push(w);
                at += 1;
                continue;
            };
            at += used;
            match (base, name) {
                (_, name) if bodies.contains(&name) => {
                    sends = true;
                    self.sent(name, value, p);
                }
                ("curl", "X" | "--request") | ("wget", "--method") => {
                    sends |= value.is_none_or(|(m, open)| open || !only_reads(m));
                }
                ("curl", "--url") => urls.extend(value),
                ("curl", "--url-query") => self.sent("--data-urlencode", value, p),
                ("curl", "H" | "--header" | "--proxy-header" | "b" | "--cookie") => {
                    if value.is_some_and(|(v, _)| v.starts_with('@')) {
                        self.sent("--data", value, p);
                    }
                }
                // 주소와 옵션이 파일에 있다.
                ("curl", "K" | "--config") | ("wget", "i" | "--input-file") => self.n.blind = true,
                _ => {}
            }
        }
        if !matches!(base, "curl" | "wget") {
            sends |= self.http_items(&mut names, p);
        }
        let named = names.iter().filter(|w| w.text.contains("://"));
        urls.extend(named.map(|w| (w.text.as_str(), w.open)));
        if urls.is_empty() {
            // 주소가 `://` 없이 적혔거나 변수에 들었다.
            self.n.hosts.fresh += 1;
        }
        for (url, open) in urls {
            self.address(url, open, sends);
        }
    }

    /// 주소 하나.
    fn address(&mut self, url: &str, open: bool, sends: bool) {
        let seen = if sends || open {
            Seen::New
        } else {
            Seen::ReadKnown
        };
        if !open {
            let query = url.split_once('?').map_or("", |(_, q)| q);
            self.n.add_sent(query.len() as u64);
        }
        let cap = SendCap(NonZeroU64::MIN);
        let (host, port) = host_of(url);
        match Host::new(host, port, cap, seen) {
            Err(DoorRefused::ClosedHost) => self.n.hosts.closed += 1,
            Ok(h) if !h.seen().is_new() => {
                self.n.hosts.read_known += 1;
                let reads = if is_forum(url) {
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

    /// HTTPie 의 `[메서드] 주소 [항목…]` 에서 주소만 남기고, 무엇을 보내는지 답한다.
    fn http_items(&mut self, names: &mut Vec<&Word>, p: &Piece) -> bool {
        let mut sends = false;
        let is_method = |w: &Word| w.open || w.text.bytes().all(|b| b.is_ascii_alphabetic());
        if names.len() > 1 && is_method(names[0]) {
            let m = names.remove(0);
            sends = m.open || !only_reads(&m.text);
        }
        for w in names.drain(names.len().min(1)..) {
            let Some(at) = w.text.find(['=', ':', '@']) else {
                // 셸이 채우는 항목은 무엇인지 모른다.
                sends |= w.open;
                self.n.send_open |= w.open;
                continue;
            };
            let (sep, value) = w.text[at..].split_at(1);
            let (sep, value) = match value.strip_prefix('=') {
                Some(v) if sep == ":" => ("=", v),
                Some(v) if sep == "=" => ("==", v),
                _ => (sep, value),
            };
            match (sep, value.strip_prefix('@')) {
                (":", _) => {}
                ("==", _) => self.sent("--data-raw", Some((value, w.open)), p),
                ("=", Some(file)) | ("@", Some(file)) => {
                    sends = true;
                    self.sent("--post-file", Some((file, w.open)), p);
                }
                ("@", None) => {
                    sends = true;
                    self.sent("--post-file", Some((value, w.open)), p);
                }
                _ => {
                    sends = true;
                    self.sent("--data-raw", Some((value, w.open)), p);
                }
            }
        }
        // 표준 입력이 이어져 있으면 그것이 본문이다.
        if p.join == Join::Pipe || p.stdin_file || p.stdin.is_some() {
            sends = true;
            self.sent("--post-file", Some(("-", false)), p);
        }
        sends
    }

    /// 보내는 값 하나.
    fn sent(&mut self, name: &str, value: Option<(&str, bool)>, p: &Piece) {
        let Some((text, false)) = value else {
            self.n.send_open = true;
            return;
        };
        let raw = matches!(
            name,
            "--data-raw" | "--form-string" | "--post-data" | "--body-data" | "--raw"
        );
        let file = match name {
            _ if raw => None,
            "T" | "--upload-file" | "--post-file" | "--body-file" => Some(text),
            "F" | "--form" => text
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

/// 본문을 보내는 옵션.
#[rustfmt::skip]
const CURL_BODIES: &[&str] = &[
    "d", "F", "T", "--data", "--data-raw", "--data-binary", "--data-ascii", "--data-urlencode", "--json",
    "--form", "--form-string", "--upload-file",
];
const WGET_BODIES: &[&str] = &["--post-data", "--post-file", "--body-data", "--body-file"];
const HTTPIE_BODIES: &[&str] = &["--raw"];

#[rustfmt::skip]
const CURL: Spec = Spec {
    short: "AbcCdDeEFHKmoPQrtTuUwxXyYz",
    long: &[
        "--data", "--data-raw", "--data-binary", "--data-ascii", "--data-urlencode", "--json", "--form",
        "--form-string", "--upload-file", "--request", "--config", "--url", "--url-query", "--header",
        "--user", "--user-agent", "--referer", "--cookie", "--cookie-jar", "--output", "--output-dir",
        "--write-out", "--max-time", "--connect-timeout", "--retry", "--retry-delay", "--retry-max-time",
        "--proxy", "--preproxy", "--proxy-user", "--proxy-header", "--noproxy", "--doh-url", "--resolve",
        "--connect-to", "--cacert", "--capath", "--cert", "--key", "--range", "--dump-header",
        "--oauth2-bearer", "--aws-sigv4", "--unix-socket", "--interface", "--limit-rate", "--max-redirs",
        "--socks4", "--socks4a", "--socks5", "--socks5-hostname", "--ipfs-gateway", "--stderr", "--trace",
        "--trace-ascii",
    ],
    switches: ("", &[]),
};
#[rustfmt::skip]
const WGET: Spec = Spec {
    short: "OoaetTwQPDRAXUlIBi",
    long: &[
        "--post-data", "--post-file", "--body-data", "--body-file", "--method", "--input-file", "--header",
        "--user", "--password", "--user-agent", "--referer", "--output-document", "--output-file",
        "--directory-prefix", "--timeout", "--tries", "--wait", "--base", "--execute",
    ],
    switches: ("", &[]),
};
#[rustfmt::skip]
const HTTPIE: Spec = Spec {
    short: "aAops",
    long: &[
        "--raw", "--auth", "--auth-type", "--bearer", "--output", "--print", "--pretty", "--style", "--session",
        "--session-read-only", "--proxy", "--timeout", "--verify", "--cert", "--cert-key", "--max-redirects",
    ],
    switches: ("", &[]),
};

/// 받기만 하는 메서드.
fn only_reads(method: &str) -> bool {
    ["GET", "HEAD", "OPTIONS", "TRACE"]
        .iter()
        .any(|m| m.eq_ignore_ascii_case(method))
}

/// `xargs` 가 낱말을 뒤에 붙이지 않고 넣는 자리.
struct Place {
    text: String,
    /// 자리를 모르거나, 낱말이 뒤에도 붙을 수 있다.
    open: bool,
    /// 이 글자와 똑같은 낱말만 자리다.
    whole: bool,
}

impl Place {
    /// `xargs` 의 옵션을 읽고 남은 낱말과 함께 낸다.
    fn read(mut words: &[Word]) -> (Option<Self>, &[Word]) {
        let mut found: Option<Self> = None;
        let at = |text: &str, open, whole| {
            let text = text.to_owned();
            Some(Self { text, open, whole })
        };
        while let Some(first) = words.first() {
            // 수를 자리 뒤에 적으면 낱말이 뒤에 붙는다.
            let mut counts = false;
            let used = if let Some((c, _, value)) = glued(first, &XARGS, "eil") {
                match c {
                    'i' if value.is_empty() => found = at("{}", false, false),
                    'i' => found = at(value, first.open, false),
                    c => counts = c == 'l',
                }
                1
            } else {
                let mut head = full_names(&words[..1], &[XARGS.long, XARGS.switches.1].concat());
                head.extend(words.get(1).cloned());
                let Some(o) = option(&head, &XARGS) else {
                    break;
                };
                match (o.name, o.value) {
                    ("I" | "J", Some((text, open))) => found = at(text, open, o.name == "J"),
                    ("--replace", value) => {
                        let (text, open) = value.unwrap_or(("{}", false));
                        found = at(text, open, false);
                    }
                    ("n" | "--max-args", value) => counts = value != Some(("1", false)),
                    ("L" | "--max-lines", _) => counts = true,
                    ("--", _) => return (found, &words[1..]),
                    _ => {}
                }
                o.used
            };
            if let Some(place) = &mut found {
                place.open |= counts;
            }
            words = &words[used..];
        }
        (found, words)
    }

    /// 자리가 없어 낱말이 뒤에 붙는가.
    fn misses(&self, words: &[Word]) -> bool {
        self.whole && !words.is_empty() && !words.iter().any(|w| w.text == self.text)
    }

    fn fill(&self, words: &[Word]) -> Vec<Word> {
        if self.misses(words) {
            return words.to_vec();
        }
        fill(words, &self.text, ITEM)
    }
}

/// 명령 없이 셸을 띄우는 옵션(`-s`·`-i`)인가.
fn starts_shell(w: &Word, spec: &Spec) -> bool {
    match w.text.strip_prefix('-') {
        Some("-shell" | "-login") => true,
        Some(long) if long.starts_with('-') => false,
        Some(short) => short
            .chars()
            .take_while(|c| !spec.short.contains(*c))
            .any(|c| matches!(c, 's' | 'i')),
        None => false,
    }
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
    let asked = super::ask::Ask {
        act: Act::Shell(ShellAct {
            line: String::new(),
        }),
        place: String::new(),
        turn_dir: String::new(),
        lane: Lane {
            harness: String::new(),
            credential: Credential::Unknown,
            mode: Mode::Auto,
        },
        can: Can {
            backstop: Backstop::Box,
            wait_secs: 0,
            rewrite: true,
        },
    };
    let act = settle(&asked, Ok(verdict));
    Sketch { act, card }
}
