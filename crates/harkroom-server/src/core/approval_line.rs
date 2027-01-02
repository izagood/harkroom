//! 명령 승인 카드 하나로 어떤 줄이든 청하게 하는 판정(`HARKROOM_JUDGE=on` 일 때만).
//!
//! - 받는 줄과 둘 수 있는 길이는 `harkroom_proto::command_line` 의 정책 표가 정한다. 못 읽은 줄은 1회·이번 실행까지, 래퍼로만 하는
//!   일(머지·push)은 카드 없이 닫힌다. 실행하는 기기의 OS 를 모르므로 두 OS 중 더 닫힌 쪽을 쓴다.
//! - 7일은 카드의 명령 그대로만이다([`week_rule`]) — `account_grant` 의 정확 꼴 규칙으로 적는다. 카드를 세울 때와 승인할 때 같은 함수를 쓴다.
//! - 이번 실행은 `command_grant` 줄이고, 카드의 답으로 깨어난 턴이나 카드를 세운 턴에만 맞는다([`with_turn_grants`]).
//! - 꺼져 있으면 아무것도 바뀌지 않는다: 카드의 단추도, 받는 줄도, 승인을 찾는 문장도 앞 그대로다.
use harkroom_proto::command_line::{
    ClusterCommand, Longest, cluster_command, longest_approval, read_line,
};
use harkroom_proto::readonly_command::Os;
use harkroom_proto::tool_rules::{RuleKind, ToolRuleVerdict, validate_tool_rule};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

/// 7일 단추의 선택지 id. 명령 카드의 `approve` 는 옛 앱에서 [이번 한 번]이라 다시 쓰지 않는다.
pub const OPTION_WEEK: &str = "approve_exact_7d";
/// 7일 결정의 `grant_mode`.
pub const MODE_WEEK: &str = "week";
/// 이번 실행 결정의 `grant_mode`.
pub const MODE_TURN: &str = "turn";
/// 카드 meta `permissionRequest` 의 칸 — [`Offer::meta`].
pub const META_KEY: &str = "approval";

/// 파일의 코드를 실행하는 명령의 7일 경고(카드 본문). 앱의 문구와 같다.
pub const RUNS_FILE_CODE_KO: &str = "이 명령은 파일에 적힌 코드를 실행해. 7일 안에 에이전트가 그 파일을 바꾸면 카드 없이 다른 일이 실행될 수 있어. 머지·push·배포도 포함돼.";

/// 승인이 파일 내용에 묶이지 않는 줄의 경고(카드 본문). 앱의 문구와 같다.
pub const FILES_UNCHECKED_KO: &str = "이 명령이 읽는 파일의 내용은 확인하지 않았다. 승인한 뒤에 파일이 바뀌어도 이 승인으로 실행된다.";
/// 묶인 파일과 묶이지 않은 파일이 섞인 줄의 경고(카드 본문). 앱의 문구와 같다.
pub const SOME_FILES_UNCHECKED_KO: &str =
    "일부 파일은 내용을 확인하지 않았다. 그 파일은 승인한 뒤에 바뀌어도 이 승인으로 실행된다.";
/// 위 두 줄이 helm 차트 때문에 설 때.
pub const CHART_UNCHECKED_KO: &str = "이 명령이 읽는 파일이나 차트의 내용은 확인하지 않았다. 승인한 뒤에 파일이나 차트가 바뀌어도 이 승인으로 실행된다.";
pub const SOME_CHART_UNCHECKED_KO: &str = "일부 파일이나 차트는 내용을 확인하지 않았다. 그 파일이나 차트는 승인한 뒤에 바뀌어도 이 승인으로 실행된다.";

pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::JUDGE, Some(agent)) == "on"
}

/// 두 OS 중 더 닫힌 쪽.
pub fn longest(line: &str) -> Longest {
    let rank = |l: &Longest| match l {
        Longest::WrapperOnly => 0,
        Longest::OnceOrTurn => 1,
        Longest::SevenDaysExact => 2,
        Longest::SevenDays => 3,
    };
    let (a, b) = (
        longest_approval(line, Os::Mac),
        longest_approval(line, Os::Linux),
    );
    if rank(&a) <= rank(&b) { a } else { b }
}

/// 뒤에 오는 값(또는 `=` 뒤)이 읽을 파일인 긴 옵션.
const FILE_OPTS: &[&str] = &[
    "--filename",
    "--kustomize",
    "--patch-file",
    "--values",
    "--set-file",
    "--from-file",
    "--from-env-file",
    "--env-file",
    "--custom",
    "--kuberc",
    "--kubeconfig",
    "--cert",
    "--key",
    "--client-key",
    "--client-certificate",
    "--certificate-authority",
    "--key-file",
    "--cert-file",
    "--ca-file",
    "--kube-ca-file",
    "--repository-config",
    "--registry-config",
];

/// 줄의 낱말들. 아래 검사가 아는 프로그램 이름은 소문자로 바꿔 둔다 — 7일 목록([`longest_approval`])이 이름을 그렇게 본다.
fn words_of(line: &str) -> Vec<&str> {
    let mut words: Vec<&str> = line.split_ascii_whitespace().collect();
    if let Some(head) = words.first_mut() {
        let low = head.to_lowercase();
        if let Some(name) = ["kubectl", "helm", "docker"]
            .into_iter()
            .find(|n| *n == low)
        {
            *head = name;
        }
    }
    words
}

fn is_cluster(words: &[&str]) -> bool {
    matches!(words.first(), Some(&("kubectl" | "helm")))
}

/// 이 낱말이 파일을 받는 옵션인가. 묶은 짧은 옵션(`-Rf`) 속의 글자도 본다 — 붙여 쓴 값(`-nkube`)도 걸리지만 7일이 빠질 뿐이다.
fn takes_file(w: &str, follows: bool) -> bool {
    let short = |c: char| w.starts_with('-') && !w.starts_with("--") && w.contains(c);
    FILE_OPTS.contains(&w.split('=').next().unwrap_or("")) || short('k') || (short('f') && !follows)
}

/// `kubectl logs -f` 의 `-f` 는 따라 읽기다.
fn follows(words: &[&str]) -> bool {
    words.first() == Some(&"kubectl") && cluster_command(words).is_some_and(|c| c.sub == "logs")
}

/// 레지스트리의 고정 판인가 — 릴리스 이름(`show` 는 볼 것) 바로 뒤가 `oci://` 이고 판은 `x.y.z` 하나다. 폴더와 저장소 이름(`repo/chart`)은 승인 뒤에
/// 바뀔 수 있다.
fn chart_pinned(rest: &[&str]) -> bool {
    let [release, chart, opts @ ..] = rest else {
        return false;
    };
    let full = |v: &str| {
        let n: Vec<&str> = v.split('.').collect();
        n.len() == 3
            && n.iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let versions: Vec<Option<&str>> = opts
        .iter()
        .enumerate()
        .filter_map(|(i, w)| match w.strip_prefix("--version")? {
            "" => Some(opts.get(i + 1).copied()),
            v => v.strip_prefix('=').map(Some),
        })
        .collect();
    !release.starts_with('-')
        && !release.contains('/')
        && chart.starts_with("oci://")
        && !chart.contains("..")
        && !opts.iter().any(|w| w.starts_with("oci://"))
        && matches!(versions.as_slice(), [Some(v)] if full(v))
}

fn unpinned_chart(words: &[&str]) -> bool {
    words.first() == Some(&"helm")
        && cluster_command(words).is_some_and(|c| {
            matches!(c.sub, "install" | "upgrade" | "template" | "show") && !chart_pinned(c.rest)
        })
}

/// kubectl·helm 이 인자로 받은 파일을 읽는가. 그 파일이 바뀌면 다른 일이 되므로 7일을 두지 않는다.
fn reads_argument_file(line: &str) -> bool {
    let words = words_of(line);
    if !is_cluster(&words) {
        return false;
    }
    let follows = follows(&words);
    unpinned_chart(&words)
        || words[1..]
            .iter()
            .any(|w| w.starts_with('@') || takes_file(w, follows))
}

/// kubeconfig 를 고른 kubectl·helm 줄인가 — 글자만 본다(이은 줄·따옴표·환경 변수도). 파일을 재는 꼴이 아닌 줄을 닫을 때만 쓴다.
pub fn picks_kubeconfig(line: &str) -> bool {
    ["--kubeconfig", "KUBECONFIG="]
        .iter()
        .any(|w| line.contains(w))
        && ["kubectl", "helm"]
            .iter()
            .any(|w| line.to_lowercase().contains(w))
}

/// kubectl·helm 줄인데 하위 명령의 자리를 확실히 모른다.
fn cluster_unread(line: &str) -> bool {
    let words = words_of(line);
    is_cluster(&words) && cluster_command(&words).is_none()
}

/// 줄 속의 명령들. 이은 줄과 다 읽지 못한 줄도 거칠게 나눠 본다 — 카드의 문구에만 쓴다.
fn pieces(command: &str) -> impl Iterator<Item = Vec<&str>> {
    command
        .split([';', '&', '|', '(', ')', '<', '>', '`'])
        .map(|piece| {
            let mut rest = piece.trim_ascii_start();
            // 앞에 붙은 `이름=값` 은 건너뛴다.
            while let Some((w, tail)) = rest.split_once(|c: char| c.is_ascii_whitespace()) {
                if w.starts_with('-') || !w.contains('=') {
                    break;
                }
                rest = tail.trim_ascii_start();
            }
            words_of(rest)
        })
}

fn cluster_pieces(command: &str) -> impl Iterator<Item = Vec<&str>> {
    pieces(command).filter(|words| is_cluster(words))
}

/// 뒤의 낱말을 명령으로 실행하는 프로그램과 셸 예약어.
const RUNS_NEXT: &[&str] = &[
    "env",
    "sudo",
    "doas",
    "xargs",
    "exec",
    "command",
    "builtin",
    "nohup",
    "time",
    "timeout",
    "gtimeout",
    "nice",
    "setsid",
    "stdbuf",
    "caffeinate",
    "arch",
    "uv",
    "uvx",
    "poetry",
    "pipenv",
    "bundle",
    "npx",
    "bunx",
    "!",
    "{",
    "if",
    "then",
    "elif",
    "else",
    "while",
    "until",
    "do",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish", "csh", "tcsh"];
/// 스크립트 파일을 실행하는 프로그램과, 코드를 줄에서 바로 받는 짧은 옵션.
const SCRIPT_RUNNERS: &[(&str, &str)] = &[
    ("python", "c"),
    ("pypy", "c"),
    ("node", "ep"),
    ("bun", "ep"),
    ("deno", ""),
    ("tsx", "ep"),
    ("ts-node", "ep"),
    ("ruby", "e"),
    ("perl", "eE"),
    ("php", "r"),
    ("lua", "e"),
    ("osascript", "e"),
    ("rscript", "e"),
    ("pwsh", "c"),
];
const SCRIPT_ENDS: &[&str] = &[
    ".sh", ".bash", ".zsh", ".py", ".js", ".mjs", ".cjs", ".ts", ".rb", ".pl", ".php", ".lua",
];
/// 이 폴더의 프로그램은 작업 중에 바뀌는 파일로 보지 않는다.
const SYSTEM_DIRS: &[&str] = &["/bin/", "/sbin/", "/usr/bin/", "/usr/sbin/"];

/// 낱말 자리 하나를 명령의 시작으로 봤을 때.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// 파일에 적힌 코드를 실행한다.
    Script,
    /// 뒤의 어느 낱말이든 명령일 수 있다.
    AnyLater,
    /// 이 자리에서 몇 낱말 뒤가 명령이다.
    Later(usize),
    Other,
}

/// 줄에서 명령이 시작하는 자리들과 그 뜻. 가리키는 곳은 늘 뒤쪽이라 앞에서부터 자리마다 한 번만 본다.
fn starts<'w, 'a>(words: &'w [&'a str]) -> impl Iterator<Item = (Start, &'w [&'a str])> {
    let mut look = vec![false; words.len()];
    let mut all = false;
    (0..words.len()).filter_map(move |at| {
        if !(all || at == 0 || look[at]) {
            return None;
        }
        let start = start_of(&words[at..]);
        match start {
            Start::AnyLater => all = true,
            Start::Later(n) => {
                if let Some(l) = look.get_mut(at + n) {
                    *l = true;
                }
            }
            Start::Script | Start::Other => {}
        }
        Some((start, &words[at..]))
    })
}

/// 이 명령이 파일에 적힌 코드를 실행하는가(`bash x.sh`, `python x.py`, `./x.sh`). 글자만 본다 — 애매하면 실행한다고 본다.
fn runs_script(words: &[&str]) -> bool {
    starts(words).any(|(s, _)| s == Start::Script)
}

/// 7일이면 [`RUNS_FILE_CODE_KO`] 를 싣는 명령(`make`, `npm run` 등)이 줄 어딘가에 있는가. 그 경고가 서지 않는 카드에서 쓴다.
fn runs_project_code(command: &str) -> bool {
    pieces(command).any(|words| {
        starts(&words).any(|(_, rest)| {
            let line = rest.join(" ").replace(['"', '\''], "");
            // 시스템 폴더의 경로로 부른 것도 같은 명령이다.
            let line = SYSTEM_DIRS
                .iter()
                .find_map(|d| line.strip_prefix(d))
                .unwrap_or(&line);
            longest(line) == Longest::SevenDaysExact
        })
    })
}

fn start_of(words: &[&str]) -> Start {
    let plain = |w: &str| w.trim_matches(['"', '\'']).to_owned();
    let Some((head, rest)) = words.split_first() else {
        return Start::Other;
    };
    let head = plain(head);
    let name = head.rsplit('/').next().unwrap_or("").to_lowercase();
    if head.contains('/') && !head.contains('=') && !SYSTEM_DIRS.iter().any(|d| head.starts_with(d))
        || SCRIPT_ENDS.iter().any(|e| name.ends_with(e))
    {
        return Start::Script;
    }
    if matches!(name.as_str(), "." | "source") {
        return if rest.is_empty() {
            Start::Other
        } else {
            Start::Script
        };
    }
    if RUNS_NEXT.contains(&name.as_str()) {
        return Start::AnyLater;
    }
    // `python3.12` 도 `python` 이다.
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let shell = SHELLS.contains(&bare);
    let Some(inline) = SCRIPT_RUNNERS
        .iter()
        .find_map(|(n, i)| (*n == bare).then_some(*i))
        .or(shell.then_some("c"))
    else {
        return Start::Other;
    };
    let mut at = 0;
    while let Some(w) = rest.get(at).filter(|w| w.starts_with('-')) {
        at += 1;
        if matches!(*w, "--version" | "--help" | "-V" | "-h") {
            return Start::Other;
        }
        if matches!(w.split('=').next(), Some("--eval" | "--print")) {
            return Start::Other;
        }
        if w.starts_with("--") {
            continue;
        }
        for (i, c) in w.char_indices().skip(1) {
            if inline.contains(c) {
                // 셸이 받은 줄은 그 안의 명령을 본다.
                return if shell {
                    Start::Later(1 + at)
                } else {
                    Start::Other
                };
            }
            // 값을 받는 옵션 — 붙은 글자나 다음 낱말이 그 값이다.
            if "oOWXIMr".contains(c) {
                at += usize::from(i + 1 == w.len());
                break;
            }
        }
    }
    Start::Script
}

/// 이 줄이 읽는 파일 가운데 승인이 내용에 묶지 못한 것이 있는가 — kubectl·helm 이 읽는 파일·차트와, 줄이 실행하는 스크립트. `measured` 는
/// 해시를 맞춘 경로다. 스크립트는 재지 않으므로 있으면 늘 참이다.
pub fn files_unchecked(command: &str, measured: &[&str]) -> bool {
    pieces(command).any(|words| runs_script(&words)) || cluster_files_unchecked(command, measured)
}

fn cluster_files_unchecked(command: &str, measured: &[&str]) -> bool {
    cluster_pieces(command).any(|words| {
        let follows = follows(&words);
        // `--from-file=이름=/경로` 는 마지막 `=` 뒤가 경로다.
        let known = |v: Option<&str>| {
            v.is_some_and(|v| {
                measured.contains(&v) || measured.contains(&v.rsplit('=').next().unwrap_or(""))
            })
        };
        unpinned_chart(&words)
            || words.iter().enumerate().skip(1).any(|(i, w)| {
                if let Some(p) = w.strip_prefix('@') {
                    return !known(Some(p));
                }
                takes_file(w, follows)
                    && !known(match w.split_once('=') {
                        Some((_, v)) => Some(v),
                        None => words.get(i + 1).copied(),
                    })
            })
    })
}

/// 그중 고정 판이 아닌 helm 차트가 있는가.
fn chart_unchecked(command: &str) -> bool {
    cluster_pieces(command).any(|words| unpinned_chart(&words))
}

/// `exec` 뒤에 대상 이름까지 적혔으면 그 뒤의 낱말들. `flags` 는 값이 없는 옵션, `valued` 는 값을 하나 받는 옵션이고 그 밖의 옵션은
/// 안 된다.
fn after_target<'w, 'a>(
    mut rest: &'w [&'a str],
    flags: &[&str],
    valued: &[&str],
) -> Option<&'w [&'a str]> {
    loop {
        rest = match rest {
            [w, tail @ ..] if !w.starts_with('-') => return Some(tail),
            [w, tail @ ..] if flags.contains(w) => tail,
            [w, v, tail @ ..] if valued.contains(w) && !v.starts_with('-') => tail,
            _ => return None,
        };
    }
}

const TTY_FLAGS: &[&str] = &["-i", "-t", "-it", "-ti", "--stdin", "--tty"];

/// 앞부분 꼴로 청해도 되는 하위 명령인가 — kubectl·helm 은 어디에서 돌지와 `--` 까지 적은 `kubectl exec` 만 되고, `docker exec` 는
/// 대상까지 적은 것만 된다.
fn prefix_is_narrow(prefix: &str) -> bool {
    let words = words_of(prefix);
    if words.first() == Some(&"docker") {
        return match words.iter().position(|w| *w == "exec") {
            None => true,
            Some(1) => after_target(
                &words[2..],
                &[TTY_FLAGS, &["-d", "--detach"]].concat(),
                &["-u", "--user", "-w", "--workdir"],
            )
            .is_some(),
            Some(_) => false,
        };
    }
    if !is_cluster(&words) {
        return true;
    }
    let Some(ClusterCommand { globals, sub, rest }) = cluster_command(&words) else {
        return false;
    };
    words[0] == "kubectl"
        && sub == "exec"
        && globals
            .iter()
            .any(|w| matches!(w.split('=').next(), Some("-n" | "--namespace")))
        && after_target(rest, TTY_FLAGS, &["-c", "--container"])
            .is_some_and(|tail| tail.first() == Some(&"--"))
}

/// 7일 단추가 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoWeek {
    /// 줄을 다 읽지 못했다.
    Unread,
    /// 이은 명령이다.
    Piped,
    /// 7일 목록에 없는 프로그램이다.
    NotListed,
    /// 인자로 받은 파일을 읽는다.
    ReadsFiles,
    /// 시킨 사람별로 가르는데 시킨 사람을 모른다.
    AskerUnknown,
    /// 위치에 묶어야 하는데 위치를 모른다([`super::grant_place`]).
    PlaceUnknown,
    /// 지금 폴더가 아닌 곳을 가리킨다([`super::grant_place::moves_folder`]).
    MovesFolder,
}

impl NoWeek {
    pub fn code(self) -> &'static str {
        match self {
            NoWeek::Unread => "unread",
            NoWeek::Piped => "piped",
            NoWeek::NotListed => "not_listed",
            NoWeek::ReadsFiles => "reads_files",
            NoWeek::AskerUnknown => "asker_unknown",
            NoWeek::PlaceUnknown => "place_unknown",
            NoWeek::MovesFolder => "moves_folder",
        }
    }
}

/// 이 명령 그대로의 7일 규칙. 앞부분 꼴로 읽히거나 규칙이 원문과 다르면 두지 않는다.
pub fn week_rule(command: &str) -> Result<String, NoWeek> {
    let Some(line) = read_line(command, Os::Mac) else {
        return Err(NoWeek::Unread);
    };
    if line.segments.len() > 1 {
        return Err(NoWeek::Piped);
    }
    if !matches!(
        longest(command),
        Longest::SevenDays | Longest::SevenDaysExact
    ) {
        return Err(NoWeek::NotListed);
    }
    if cluster_unread(command) {
        return Err(NoWeek::Unread);
    }
    if reads_argument_file(command) {
        return Err(NoWeek::ReadsFiles);
    }
    let want = format!("Bash({command})");
    match validate_tool_rule(&want) {
        ToolRuleVerdict::Ok {
            rule,
            kind: RuleKind::BashExact,
            ..
        } if rule == want => Ok(rule),
        _ => Err(NoWeek::Unread),
    }
}

/// 이 명령을 승인할 수 있는가(1회·이번 실행). 제어 문자는 카드의 줄을 속일 수 있어 받지 않는다.
pub fn approvable(command: &str) -> bool {
    !command.trim().is_empty()
        && !command.chars().any(char::is_control)
        && longest(command) != Longest::WrapperOnly
}

/// 명령 카드가 원문 그대로 받지 않는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotLine {
    WrapperOnly,
    NeedsKubeconfig,
    BadChars,
}

impl NotLine {
    pub fn code(self) -> &'static str {
        match self {
            NotLine::WrapperOnly => "wrapper_only",
            NotLine::NeedsKubeconfig => "needs_kubeconfig",
            NotLine::BadChars => "bad_chars",
        }
    }
}

/// kubectl·helm 정확 꼴이 아닌 줄을 카드가 적는 꼴로 다듬는다. 카드를 세울 때와 실행 직전에 같이 쓴다.
pub fn raw_line(command: &str) -> Result<&str, NotLine> {
    let line = command.trim();
    if longest(line) == Longest::WrapperOnly {
        Err(NotLine::WrapperOnly)
    } else if picks_kubeconfig(line) {
        Err(NotLine::NeedsKubeconfig)
    } else if !approvable(line) {
        Err(NotLine::BadChars)
    } else {
        Ok(line)
    }
}

/// 도구 규칙으로 청할 수 있는가 — 앞부분 꼴은 7일을 어떤 꼴로든 둘 수 있는 명령에만, 정확 꼴은 [`week_rule`] 이 서는 명령에만.
/// `Bash(…)` 가 아닌 규칙은 여기서 보지 않는다.
pub fn tool_rule_ok(rule: &str) -> bool {
    let Some(body) = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')')) else {
        return true;
    };
    match body.strip_suffix(":*") {
        Some(prefix) => {
            longest(prefix) == Longest::SevenDays
                && !reads_argument_file(prefix)
                && prefix_is_narrow(prefix)
        }
        None => week_rule(body).is_ok(),
    }
}

/// 카드 하나에 두는 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub week: Result<(), NoWeek>,
    /// 파일의 코드를 실행한다 — 7일 단추가 있을 때 경고를 싣는다.
    pub runs_file_code: bool,
    /// 7일이 시킨 사람의 일에만 통하는가.
    pub by_principal: bool,
    /// 명령이 읽는 파일의 내용에 승인이 묶이지 않는다([`files_unchecked`]). 7일 단추가 없으면 파일의 코드를 실행하는 명령도 든다.
    pub files_unchecked: bool,
    /// 그중 고정 판이 아닌 helm 차트가 있다.
    pub chart_unchecked: bool,
    /// 승인이 내용에 묶는 파일이 하나라도 있다.
    pub files_measured: bool,
}

/// `asker_known` 은 시킨 사람별로 가를 때(`by_principal`)만 뜻이 있다. `measured` 는 승인이 내용에 묶는 파일의 경로다.
pub fn offer(command: &str, by_principal: bool, asker_known: bool, measured: &[&str]) -> Offer {
    let week = match week_rule(command) {
        Ok(_) if by_principal && !asker_known => Err(NoWeek::AskerUnknown),
        r => r.map(|_| ()),
    };
    Offer {
        week,
        runs_file_code: week.is_ok() && longest(command) == Longest::SevenDaysExact,
        by_principal,
        files_unchecked: files_unchecked(command, measured)
            || week.is_err() && runs_project_code(command),
        chart_unchecked: chart_unchecked(command),
        files_measured: !measured.is_empty(),
    }
}

impl Offer {
    /// 7일을 뺀다. 이미 없으면 앞의 까닭을 남긴다.
    pub fn without_week(mut self, why: NoWeek) -> Offer {
        self.week = self.week.and(Err(why));
        // 7일 경고가 빠지는 자리에 파일 경고를 싣는다.
        self.files_unchecked |= std::mem::take(&mut self.runs_file_code);
        self
    }

    pub fn meta(&self) -> Value {
        json!({
            "week": self.week.is_ok(),
            "noWeek": self.week.err().map(NoWeek::code),
            "runsFileCode": self.runs_file_code,
            "byPrincipal": self.by_principal,
            "filesUnchecked": self.files_unchecked,
            "chartUnchecked": self.chart_unchecked,
        })
    }

    /// 좁은 것부터.
    pub fn options(&self) -> Value {
        let mut v = vec![
            json!({ "id": "approve_once", "label": "이번 한 번" }),
            json!({ "id": "approve_turn", "label": "이번 실행만 허락" }),
        ];
        if self.week.is_ok() {
            v.push(json!({ "id": OPTION_WEEK, "label": "이 명령만 7일 허락" }));
        }
        v.push(json!({ "id": "deny", "label": "거절" }));
        Value::Array(v)
    }

    pub fn limits(&self) -> Value {
        let mut l = json!({
            "approve_once": { "untilMs": super::permission_command::COMMAND_GRANT_TTL_MS, "uses": 1 },
            "approve_turn": { "turn": true },
        });
        if self.week.is_ok() {
            l[OPTION_WEEK] = json!({ "untilMs": super::permission_card::PERMISSION_GRANT_TTL_MS });
        }
        l
    }

    /// 카드 본문의 경고 줄.
    pub fn body_warning(&self) -> Option<String> {
        let unchecked = match (self.files_measured, self.chart_unchecked) {
            (true, true) => SOME_CHART_UNCHECKED_KO,
            (true, false) => SOME_FILES_UNCHECKED_KO,
            (false, true) => CHART_UNCHECKED_KO,
            (false, false) => FILES_UNCHECKED_KO,
        };
        let lines: Vec<&str> = [
            (self.files_unchecked, unchecked),
            (self.runs_file_code, RUNS_FILE_CODE_KO),
        ]
        .into_iter()
        .filter_map(|(on, l)| on.then_some(l))
        .collect();
        (!lines.is_empty()).then(|| format!("⚠ {}", lines.join(" · ")))
    }
}

/// 요청 줄의 `noted_digests` — 표시에만 쓴다.
pub const NOTED_SQL: &str =
    "update permission_request set noted_digests = $2::jsonb where id = $1::uuid";
/// 없으면 적지 않고 카드는 그대로 세운다.
pub const NOTED_PRIVILEGES: &[(&str, &str)] = &[("permission_request.noted_digests", "UPDATE")];

/// 오퍼레이터가 잰 `notedFiles` 를 저장 꼴로. 하나라도 꼴이 틀리면 없는 것으로 친다.
pub fn noted(args: &Value) -> Option<Value> {
    let a = args.get("notedFiles")?.as_array()?;
    if a.is_empty() || a.len() > 4 {
        return None;
    }
    let one = |f: &Value| -> Option<Value> {
        let path = f.get("path")?.as_str()?;
        let sha = f.get("sha256")?.as_str()?;
        let ok = path.starts_with('/')
            && path.len() <= 1024
            && sha.len() == 64
            && sha.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
        ok.then(|| json!({ "path": path, "sha256": sha }))
    };
    a.iter()
        .map(one)
        .collect::<Option<Vec<_>>>()
        .map(Value::Array)
}

/// 승인 때 적은 파일과 지금 잰 파일. 승인을 여닫지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noted {
    Same,
    Changed,
    /// 적지 않았거나, 못 쟀거나, 다른 자리의 파일이다.
    Unknown,
}

pub fn compare_noted(then: Option<&Value>, now: Option<&Value>) -> Noted {
    let paths = |v: &Value| -> Option<Vec<String>> {
        v.as_array()?
            .iter()
            .map(|f| Some(f.get("path")?.as_str()?.to_owned()))
            .collect()
    };
    match (then, now) {
        (Some(a), Some(b)) if paths(a).is_some_and(|p| !p.is_empty()) && paths(a) == paths(b) => {
            if a == b {
                Noted::Same
            } else {
                Noted::Changed
            }
        }
        _ => Noted::Unknown,
    }
}

/// 이번 실행 승인의 `command_grant` — 임대를 모르면 어느 임대와도 같지 않은 값을 적는다. 비워 두면 스레드 전체의 1시간 승인으로 읽힌다.
pub fn insert_turn_grant(insert: &str) -> String {
    swap(
        insert,
        "r.origin_lease_id ",
        "coalesce(r.origin_lease_id, '00000000-0000-0000-0000-000000000000'::uuid) ",
    )
}

/// [`with_turn_grants`] 가 앞 문장보다 더 읽는 칸.
pub const TURN_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request.id", "SELECT"),
    ("permission_request.agent_id", "SELECT"),
    ("permission_request.card_message_id", "SELECT"),
    ("permission_request.grant_mode", "SELECT"),
    ("command_grant.request_id", "SELECT"),
    ("secret_turn_lease.id", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.cause_message_id", "SELECT"),
];

static TURN_READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 한 번(승인을 찾는 쓰기 풀) — 모자란 권한들. 비었을 때만 [`with_turn_grants`] 를 쓴다.
pub async fn check_turn(pool: &sqlx::PgPool) -> sqlx::Result<Vec<String>> {
    let missing = crate::write::missing_in(pool, TURN_PRIVILEGES, &[]).await?;
    TURN_READY.store(missing.is_empty(), Ordering::Relaxed);
    Ok(missing)
}

/// 이번 실행 승인을 카드의 답으로 깨어난 턴에도 맞추는가. 권한을 확인하지 못했으면 앞 문장을 쓴다 — 1회 승인은 그대로 된다.
pub fn turn_on(agent: &str) -> bool {
    TURN_READY.load(Ordering::Relaxed) && on(agent)
}

/// 승인을 찾는 문장에 「카드의 답으로 깨어난 턴」을 더한다. `$8` 은 지금 턴의 임대다.
pub fn with_turn_grants(find: &str) -> String {
    swap(
        find,
        "(lease_id is null or ",
        "((not single_use and exists (select 1 from permission_request tr join secret_turn_lease tl \
           on tl.id = $8::uuid and tl.agent_id = tr.agent_id and tl.cause_message_id = tr.card_message_id \
         where tr.id = command_grant.request_id and tr.grant_mode = 'turn')) or lease_id is null or ",
    )
}

pub(crate) fn swap(sql: &str, from: &str, to: &str) -> String {
    let out = sql.replacen(from, to, 1);
    assert_ne!(out, sql, "승인 문장의 꼴이 바뀌었다: {from}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 정확_꼴만_7일이다() {
        assert_eq!(week_rule("npm run build"), Ok("Bash(npm run build)".into()));
        assert_eq!(week_rule("make test"), Ok("Bash(make test)".into()));
        assert_eq!(
            week_rule("kubectl logs -f web"),
            Ok("Bash(kubectl logs -f web)".into())
        );
        assert!(week_rule("helm upgrade x oci://r.example/c --version 1.0.0").is_ok());
        assert!(week_rule("kubectl -n web logs -f app").is_ok());
        for (c, why) in [
            ("npm run build:*", NoWeek::Unread),
            ("make test; x", NoWeek::Unread),
            ("make test > a", NoWeek::Unread),
            ("make test | tail -5", NoWeek::Piped),
            ("unknown-tool x", NoWeek::NotListed),
            ("kubectl apply -f /w/a.yaml", NoWeek::ReadsFiles),
            ("kubectl apply -k /w", NoWeek::ReadsFiles),
            ("helm upgrade x y --values=/w/v.yaml", NoWeek::ReadsFiles),
            ("kubectl apply -n logs -f /w/a.yaml", NoWeek::ReadsFiles),
            ("kubectl apply -Rf /w/a", NoWeek::ReadsFiles),
            ("helm upgrade x /w/chart", NoWeek::ReadsFiles),
            (
                "helm upgrade x repo/chart --version 1.0.0",
                NoWeek::ReadsFiles,
            ),
            ("helm upgrade x oci://r.example/c", NoWeek::ReadsFiles),
        ] {
            assert_eq!(week_rule(c), Err(why), "{c}");
        }
    }

    #[test]
    fn 하위_명령의_자리와_고정_판을_확실히_알_때만_7일이다() {
        for c in [
            "helm upgrade x /w/chart --version 1.0.0 --description oci://x",
            "helm upgrade x oci://r.example/c --version 1",
            "helm upgrade x oci://r.example/c --version ^1.0.0",
            "helm upgrade x oci://r.example/c --version 1.0.0 --version 2",
            "helm upgrade x oci://r.example/../c --version 1.0.0",
            "helm upgrade x oci://r.example/c --version",
            "kubectl debug p --custom=/w/a",
            "kubectl debug p --custom /w/a",
            "kubectl get pods --kuberc /w/a",
            "kubectl --kubeconfig /k --context ops get pods",
            "kubectl get pods --kubeconfig=/k",
            "helm --kubeconfig /k list",
        ] {
            assert_eq!(week_rule(c), Err(NoWeek::ReadsFiles), "{c}");
        }
        for c in [
            "helm --debug upgrade status /w/chart",
            "kubectl --warnings-as-errors run logs",
        ] {
            assert_eq!(week_rule(c), Err(NoWeek::Unread), "{c}");
        }
        assert!(week_rule("kubectl -nweb get pods").is_err());
        for c in [
            "helm -n web upgrade x oci://r.example/c --version=1.20.3",
            "helm --kube-context=ops -n web status x",
            "kubectl --context ops -n web get pods -o wide",
            "kubectl debug p --image=busybox",
        ] {
            assert!(week_rule(c).is_ok(), "{c}: {:?}", week_rule(c));
        }
    }

    #[test]
    fn 내용에_묶지_못한_파일을_말한다() {
        for (c, measured) in [
            ("kubectl apply -f /w/a", &[][..]),
            ("kubectl apply -f /w/a | tail -5", &[]),
            ("cd /w && kubectl apply -Rf /w/a", &[]),
            ("KUBECONFIG=/k kubectl apply --filename=/w/a", &[]),
            ("kubectl debug p --custom /w/a --kubeconfig /k", &["/k"]),
            ("kubectl apply -f /w/a -f /w/b", &["/w/a"]),
            ("kubectl --kubeconfig /k get pods", &[]),
            ("helm upgrade x /w/chart", &[]),
        ] {
            assert!(files_unchecked(c, measured), "{c}");
        }
        for (c, measured) in [
            ("kubectl apply -f /w/a --kubeconfig /k", &["/w/a", "/k"][..]),
            ("kubectl create cm x --from-file=a=/w/a", &["/w/a"]),
            ("kubectl logs -f web", &[]),
            ("kubectl get pods | tail -5", &[]),
            ("make test", &[]),
        ] {
            assert!(!files_unchecked(c, measured), "{c}");
        }
        let o = offer("kubectl apply -f /w/a", false, false, &[]);
        assert_eq!(o.meta()["filesUnchecked"], true);
        assert_eq!(o.body_warning(), Some(format!("⚠ {FILES_UNCHECKED_KO}")));
        let o = offer("kubectl apply -f /w/a", false, false, &["/w/a"]);
        assert_eq!(o.body_warning(), None);
        let some = "kubectl --kubeconfig /k --context x apply -Rf /w/a";
        let o = offer(some, false, false, &["/k"]);
        assert_eq!(
            o.body_warning(),
            Some(format!("⚠ {SOME_FILES_UNCHECKED_KO}"))
        );
    }

    #[test]
    fn 스크립트를_실행하는_줄은_파일_내용을_확인하지_않았다고_말한다() {
        for c in [
            "bash x.sh",
            "bash -eu x.sh a",
            "bash -euo pipefail x.sh",
            "sh < x.sh",
            "cat x.sh | bash",
            "source x",
            ". ./x",
            "./x.sh",
            "scripts/run a",
            "/w/x",
            "x.sh a",
            "python x.py",
            "python3.12 -W ignore x.py",
            "python3 -m pytest",
            "node x.js",
            "node -r ./a x.js",
            "perl -MData::Dumper x.pl",
            "ruby x",
            "/usr/bin/python3 x.py",
            "cd /w && bash x.sh",
            "make a; ./x.sh > out",
            "A=1 B=2 ./x.sh",
            "env A=1 bash x.sh",
            "sudo -u a ./x.sh",
            "timeout 5 python x.py",
            "uv run x.py",
            "bash -c './x.sh a'",
            "bash -lc 'make a && python x.py'",
            "echo $(python x.py)",
            "if ./x.sh; then make a; fi",
        ] {
            assert!(files_unchecked(c, &[]), "{c}");
            assert_eq!(
                offer(c, false, false, &[]).body_warning(),
                Some(format!("⚠ {FILES_UNCHECKED_KO}")),
                "{c}"
            );
        }
        for c in [
            "make test",
            "cargo test -p x",
            "git log -- src/a.py",
            "cat ./x.sh",
            "ls scripts/",
            "rm /w/x.py",
            "python3 --version",
            "python -c pass",
            "python3 -Bc pass",
            "node -e 1",
            "node --eval=1",
            "perl -ne print a",
            "bash -c 'make a'",
            "bash -lc make",
            "/bin/ls /w",
            "/usr/bin/git status",
            "env",
            "env A=1 make a",
            "docker exec web ls",
        ] {
            assert!(!files_unchecked(c, &[]), "{c}");
        }
    }

    #[test]
    fn 칠일이_없는_카드도_파일의_코드를_실행하면_파일_경고를_싣는다() {
        let warning = |o: &Offer| (o.runs_file_code, o.files_unchecked, o.body_warning());
        let files = Some(format!("⚠ {FILES_UNCHECKED_KO}"));
        for c in [
            "make test | xargs echo",
            "make a && make b",
            "git status; npm run build",
            "env A=1 make a",
            "sudo make install",
            "timeout 60 cargo test",
            "bash -c 'make a'",
            "bash -lc make",
            "echo $(npm test)",
            "/usr/bin/make test",
            "sudo /usr/bin/make test",
        ] {
            let o = offer(c, false, false, &[]);
            assert!(o.week.is_err(), "{c}");
            assert_eq!(warning(&o), (false, true, files.clone()), "{c}");
        }
        // 7일이 있으면 7일 경고만, 7일을 빼면 파일 경고만 선다.
        let week = offer("make test", false, false, &[]);
        assert_eq!(
            warning(&week),
            (true, false, Some(format!("⚠ {RUNS_FILE_CODE_KO}")))
        );
        for why in [NoWeek::PlaceUnknown, NoWeek::MovesFolder] {
            let o = week.clone().without_week(why);
            assert_eq!(warning(&o), (false, true, files.clone()));
        }
        let o = offer("make test", true, false, &[]);
        assert_eq!(warning(&o), (false, true, files.clone()));
        for c in [
            "git status && git log",
            "kubectl get pods; ls",
            "bash -c 'git log'",
            "env A=1 git status",
        ] {
            assert_eq!(
                warning(&offer(c, false, false, &[])),
                (false, false, None),
                "{c}"
            );
        }
        let o = offer("git status", false, false, &[]).without_week(NoWeek::PlaceUnknown);
        assert_eq!(warning(&o), (false, false, None));
    }

    #[test]
    fn 긴_줄도_낱말_자리마다_한_번만_본다() {
        let long = |unit: &str| unit.repeat(300 / unit.len());
        for unit in [
            "env ",
            "env bash -c ",
            "bash -c ",
            "sudo env ",
            "bash -c env -x ",
            "env make ",
        ] {
            let line = long(unit);
            let words = words_of(&line);
            assert!(starts(&words).count() <= words.len(), "{unit}");
            offer(&line, false, false, &[]);
        }
        for unit in ["env ", "env bash -c "] {
            let line = long(unit);
            assert!(!files_unchecked(&line, &[]), "{unit}");
            assert!(files_unchecked(&format!("{line}./x.sh"), &[]), "{unit}");
        }
    }

    #[test]
    fn 셸_문자가_있어도_받고_래퍼로만은_닫는다() {
        for c in ["make test | tail -5", "a; b", "(a)", "a > b", "bash x.sh"] {
            assert!(approvable(c), "{c}");
        }
        for c in [
            "git push origin x",
            "true; git push",
            "gh pr merge 1",
            " ",
            "a\nb",
            "a\u{7}",
        ] {
            assert!(!approvable(c), "{c}");
        }
    }

    #[test]
    fn 도구_카드도_같은_표를_따른다() {
        for r in [
            "Bash(git status:*)",
            "Bash(npm run build)",
            "Bash(kubectl get pods)",
            "Bash(helm list)",
            "Bash(kubectl -n web exec p --:*)",
            "Bash(kubectl -n web exec p -- ls:*)",
            "Bash(kubectl --context ops --namespace=web exec -it -c app deploy/x --:*)",
            "Bash(docker exec web:*)",
            "Bash(docker exec -it -u app web:*)",
            "Bash(docker logs web:*)",
            "mcp__github__get_pr",
        ] {
            assert!(tool_rule_ok(r), "{r}");
        }
        for r in [
            "Bash(npm run:*)",
            "Bash(make test:*)",
            "Bash(cargo test:*)",
            "Bash(kubectl apply -f:*)",
            "Bash(kubectl apply -f /w/a.yaml)",
            "Bash(unknown-tool x:*)",
            "Bash(kubectl apply:*)",
            "Bash(kubectl --kubeconfig /k get:*)",
            "Bash(kubectl --kubeconfig=/k get:*)",
            "Bash(helm --kubeconfig /k list:*)",
            "Bash(kubectl --kubeconfig /k --context ops get pods)",
            "Bash(kubectl -n web create:*)",
            "Bash(kubectl rollout restart:*)",
            "Bash(helm upgrade:*)",
            "Bash(helm template x:*)",
            "Bash(helm --debug install status:*)",
            "Bash(kubectl --warnings-as-errors run logs:*)",
            "Bash(kubectl exec:*)",
            "Bash(kubectl -n web exec:*)",
            "Bash(kubectl exec p:*)",
            "Bash(kubectl -n web exec -it:*)",
            "Bash(kubectl -n web exec -c app:*)",
            "Bash(kubectl -n web exec p:*)",
            "Bash(kubectl -n web exec --:*)",
            "Bash(kubectl -n web exec p -n other --:*)",
            "Bash(kubectl -n web exec p -it --:*)",
            "Bash(kubectl exec p --:*)",
            "Bash(kubectl get:*)",
            "Bash(kubectl get pods:*)",
            "Bash(kubectl -n web logs app:*)",
            "Bash(kubectl -n web rollout status:*)",
            "Bash(helm list:*)",
            "Bash(helm -n web status x:*)",
            "Bash(docker exec:*)",
            "Bash(docker exec -it:*)",
            "Bash(docker exec -u app:*)",
            "Bash(docker --log-level exec exec:*)",
        ] {
            assert!(!tool_rule_ok(r), "{r}");
        }
    }

    #[test]
    fn 프로그램_이름의_대소문자를_7일_목록과_같게_본다() {
        for c in ["KUBECTL apply -f /w/a", "Helm upgrade x /w/chart"] {
            assert_eq!(week_rule(c), Err(NoWeek::ReadsFiles), "{c}");
            assert!(files_unchecked(c, &[]), "{c}");
        }
        assert_eq!(
            week_rule("Kubectl --warnings-as-errors run logs"),
            Err(NoWeek::Unread)
        );
        assert!(picks_kubeconfig("KUBECTL get pods --kubeconfig /k | tail"));
        for r in [
            "Bash(KUBECTL exec:*)",
            "Bash(KUBECTL get:*)",
            "Bash(HELM list:*)",
            "Bash(Docker exec:*)",
        ] {
            assert!(!tool_rule_ok(r), "{r}");
        }
        for r in [
            "Bash(Kubectl -n web exec p --:*)",
            "Bash(Docker exec web:*)",
            "Bash(KUBECTL get pods)",
        ] {
            assert!(tool_rule_ok(r), "{r}");
        }
    }

    #[test]
    fn 파일을_읽는_옵션이_있으면_7일이_없다() {
        for c in [
            "kubectl create secret tls x --cert /w/a --key /w/b",
            "kubectl create secret tls x --cert=/w/a",
            "kubectl create secret tls x --key=/w/b",
            "kubectl get pods --client-key /w/a",
            "kubectl get pods --client-certificate=/w/a",
            "kubectl get pods --certificate-authority /w/a",
            "helm list --repository-config /w/a",
            "helm list --registry-config=/w/a",
            "helm show values /w/chart",
            "helm show chart repo/chart --version 1.0.0",
        ] {
            assert_eq!(week_rule(c), Err(NoWeek::ReadsFiles), "{c}");
            assert!(files_unchecked(c, &[]), "{c}");
        }
    }

    #[test]
    fn 차트_때문에_서는_줄은_차트도_말한다() {
        let warn = |c: &str, measured: &[&str]| {
            let o = offer(c, false, false, measured);
            assert_eq!(o.meta()["filesUnchecked"], true, "{c}");
            (o.meta()["chartUnchecked"] == true, o.body_warning())
        };
        let line = |l: &str| Some(format!("⚠ {l}"));
        let chart = "helm upgrade x oci://r.example/c --version 1";
        assert_eq!(warn(chart, &[]), (true, line(CHART_UNCHECKED_KO)));
        assert_eq!(
            warn(&format!("{chart} --kubeconfig /k"), &["/k"]),
            (true, line(SOME_CHART_UNCHECKED_KO))
        );
        assert_eq!(
            warn("helm list --repository-config /w/a", &[]),
            (false, line(FILES_UNCHECKED_KO))
        );
        assert_eq!(
            offer("make test", false, false, &[]).meta()["chartUnchecked"],
            false
        );
    }

    #[test]
    fn 카드의_단추와_까닭() {
        let ids = |o: &Offer| -> Vec<String> {
            o.options()
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["id"].as_str().unwrap().to_owned())
                .collect()
        };
        let o = offer("npm run build", true, true, &[]);
        assert_eq!(
            ids(&o),
            ["approve_once", "approve_turn", OPTION_WEEK, "deny"]
        );
        assert!(
            o.body_warning()
                .unwrap()
                .ends_with("머지·push·배포도 포함돼.")
        );
        let o = offer("npm run build", true, false, &[]);
        assert_eq!(o.meta()["noWeek"], "asker_unknown");
        assert_eq!(ids(&o), ["approve_once", "approve_turn", "deny"]);
        assert_eq!(o.body_warning(), Some(format!("⚠ {FILES_UNCHECKED_KO}")));
        // 시킨 사람별로 가르지 않으면 몰라도 7일이 선다.
        assert!(offer("npm run build", false, false, &[]).week.is_ok());
        assert!(!offer("kubectl get pods", false, false, &[]).runs_file_code);
    }

    #[test]
    fn 적어_둔_파일은_같은_자리일_때만_견준다() {
        let f = |p: &str, c: &str| {
            noted(&json!({ "notedFiles": [{ "path": p, "sha256": c.repeat(64) }] }))
        };
        let a = f("/w/Makefile", "a");
        assert!(a.is_some());
        assert_eq!(compare_noted(a.as_ref(), a.as_ref()), Noted::Same);
        assert_eq!(
            compare_noted(a.as_ref(), f("/w/Makefile", "b").as_ref()),
            Noted::Changed
        );
        assert_eq!(
            compare_noted(a.as_ref(), f("/x/Makefile", "a").as_ref()),
            Noted::Unknown
        );
        assert_eq!(compare_noted(a.as_ref(), None), Noted::Unknown);
        assert_eq!(f("Makefile", "a"), None);
        assert_eq!(f("/w/Makefile", "Z"), None);
    }

    #[test]
    fn 문장_바꾸기는_정본의_꼴을_따른다() {
        let i = insert_turn_grant(super::super::decide_approve::INSERT_COMMAND_GRANT);
        assert!(i.contains("coalesce(r.origin_lease_id,"));
        let m = with_turn_grants(crate::core::channels::frag("grant_match_command"));
        assert!(m.contains("tr.grant_mode = 'turn'"));
    }
}
