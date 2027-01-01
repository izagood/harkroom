//! 셸 한 줄 읽기와 승인 정책 표 — 하네스의 다리가 넘긴 줄 **전체**를 읽는다(조각 따로가 아님).
//!
//! 정책 표(판정기가 따르는 줄):
//!
//! | 줄 | 정책 |
//! |---|---|
//! | 못 읽은 줄 | 1회·이번 턴까지만. 7일은 두지 않는다 |
//! | 못 읽은 줄의 조각(`;`·`&`·`|`·괄호 등으로 거칠게 나눔)이 머지·push 직접 실행 | 래퍼로만 한다 |
//! | 파일의 코드를 실행하는 명령(목록) | 7일 승인은 정확 꼴만 둔다. 앞부분 꼴은 받지 않는다 |
//! | 파일의 코드를 실행하는 명령(목록 밖) | 1회·이번 턴까지만 |
//! | 다른 명령을 감싸는 프로그램(`tool_rules` 의 목록) | 1회·이번 턴까지만 |
//! | 첫 조각이 승인됐고 뒤 조각이 모두 보기 목록 | 전체를 연다 |
//! | 일찍 끝나는 보기 조각(`head`·`grep -q`·`-m`·`jq`) | 첫 조각이 「읽기만」일 때만 |
//! | 「읽기만」 라벨 | 승인을 대신하지 않는다. 카드 없이 여는 데 쓰려면 목록을 따로 만들고 보안 검토를 다시 받는다 |
//! | 머지·push 직접 실행(하위 명령 자리로 판정) | 래퍼로만 한다. 승인으로 열지 않는다(하네스와 무관) |
//! | 첫 낱말과 무관하게 뒤에 `git … push` 꼴이 든 줄 | 1회·이번 턴까지만 |
//! | 첫 낱말과 무관하게 뒤에 `gh … merge`·`gh … api` 꼴이 든 줄 | 1회·이번 턴까지만 |
//! | 7일 목록에 없는 git 하위 명령, 다른 프로그램을 지정하는 git 옵션 | 1회·이번 턴까지만 |
//! | `gh api` 쓰기(래퍼로만인 것은 빼고) | 1회·이번 턴까지만 |
//! | 다른 저장소를 가리키는 git 옵션(`-C`·`--git-dir`·`--work-tree`)이 든 줄 | 1회·이번 턴까지만 |
//! | 7일 목록에 없는 gh·kubectl·helm·docker 하위 명령, `--` 뒤로 인자를 넘기는 gh | 1회·이번 턴까지만 |
//! | 7일 목록에도 「읽기만」 목록에도 없는 프로그램 | 1회·이번 턴까지만 |
//! | 하위 명령 자리를 확정하지 못한 `git`·`gh` | 1회·이번 턴까지만 |
//!
//! 하나라도 어긋나면 거절이 아니라 지금처럼 검문이나 카드로 간다. 목록을 넓히는 변경은 보안
//! 검토를 받는다.

use crate::readonly_command::{Os, is_readonly, jq_filter_ok, words};
use crate::tool_rules::{
    GH_READ_ACTIONS, HELM_FORBIDDEN_FLAGS, HELM_SUBCOMMANDS, INTERPRETER_VERSIONED, INTERPRETERS,
    KUBECTL_SUBCOMMANDS, check_gh, git_global_opt_known, git_subcommand_at, runs_arbitrary,
    subcommand_of,
};

/// 한 줄에 둘 수 있는 가장 긴 승인.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Longest {
    /// 1회·이번 턴까지만.
    OnceOrTurn,
    /// 7일도 되지만 카드의 명령 그대로만(정확 꼴).
    SevenDaysExact,
    /// 7일(꼴은 승인 규칙이 정한다).
    SevenDays,
    /// 승인으로 열지 않는다 — 래퍼로만.
    WrapperOnly,
}

/// 읽은 줄.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// `|` 로 가른 조각(앞뒤 공백을 뗀 원문).
    pub segments: Vec<String>,
    /// 첫 조각이 「읽기만」 목록에 든 꼴인가.
    pub first_readonly: bool,
    /// 뒤 조각이 모두 보기 목록에 드는가(뒤 조각이 없으면 `true`).
    pub tail_is_view: bool,
    /// 이 줄에 둘 수 있는 가장 긴 승인.
    pub longest: Longest,
}

impl Line {
    /// 첫 조각의 승인만으로 줄 전체를 열어도 되는가. 첫 조각의 승인은 따로 있어야 한다.
    pub fn opens_with_first_approval(&self) -> bool {
        self.segments.len() > 1 && self.tail_is_view && self.longest != Longest::WrapperOnly
    }
}

/// 따옴표 밖의 `|` 로만 가른다. `&&`·`;`·`&`·`||`·줄바꿈이 있으면 `None`.
fn split(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let c: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < c.len() {
        let x = c[i];
        match quote {
            Some(q) => {
                if x == q {
                    quote = None;
                }
                cur.push(x);
            }
            None => match x {
                '\'' | '"' => {
                    quote = Some(x);
                    cur.push(x);
                }
                '\\' => {
                    cur.push(x);
                    i += 1;
                    cur.push(*c.get(i)?);
                }
                '|' => {
                    if c.get(i + 1) == Some(&'|') || c.get(i + 1) == Some(&'&') {
                        return None;
                    }
                    out.push(std::mem::take(&mut cur));
                }
                ';' | '\n' | '\r' => return None,
                '&' => {
                    // `2>&1` 의 `&` 만 받는다.
                    if i == 0 || c[i - 1] != '>' {
                        return None;
                    }
                    cur.push(x);
                }
                _ => cur.push(x),
            },
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    out.push(cur);
    // 빈칸과 탭만 뗀다 — 그 밖의 공백 글자는 낱말 읽기에서 못 읽은 줄이 된다.
    let out: Vec<String> = out
        .iter()
        .map(|s| s.trim_matches([' ', '\t']).to_owned())
        .collect();
    if out.iter().any(String::is_empty) {
        return None;
    }
    Some(out)
}

fn is_int(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// 보기 조각 하나: (값 없는 옵션 글자, 값을 받는 옵션 글자, 인자 수 범위).
struct View {
    flags: &'static str,
    valued: &'static str,
    int_values: bool,
    numeric: bool,
    args: (usize, usize),
}

fn view_table(prog: &str) -> Option<View> {
    let v = |flags, valued, int_values, numeric, args| View {
        flags,
        valued,
        int_values,
        numeric,
        args,
    };
    Some(match prog {
        "tail" => v("r", "nc", true, true, (0, 0)),
        "head" => v("", "nc", true, true, (0, 0)),
        "grep" => v("ivncowxEFq", "ABCme", false, false, (0, 1)),
        "wc" => v("lwcm", "", false, false, (0, 0)),
        "sort" => v("nruhVfb", "kt", false, false, (0, 0)),
        "uniq" => v("cdui", "fs", true, false, (0, 0)),
        "cut" => v("s", "dfcb", false, false, (0, 0)),
        "tr" => v("dsc", "", false, false, (1, 2)),
        "cat" => v("n", "", false, false, (0, 0)),
        "jq" => v("rceSsM", "", false, false, (1, 1)),
        _ => return None,
    })
}

/// 보기 목록의 조각인가. 둘째 값은 일찍 끝나는 조각인지다.
fn view_segment(seg: &str, os: Os) -> Option<bool> {
    let (argv, esc) = words(seg)?;
    if esc {
        return None;
    }
    let prog = argv.first()?.as_str();
    let rest = &argv[1..];
    match prog {
        // 한 꼴만: `sed -n '숫자[,숫자]p'`, `awk '{print $숫자[, $숫자]}'`. 파일 인자 없음.
        "sed" => {
            let [n, p] = rest else { return None };
            let body = p.strip_suffix('p')?;
            let ok = n == "-n" && body.split(',').count() <= 2 && body.split(',').all(is_int);
            return ok.then_some(false);
        }
        "awk" => {
            let [p] = rest else { return None };
            let inner = p.strip_prefix("{print ")?.strip_suffix('}')?.trim_end();
            let ok = inner
                .split(',')
                .all(|f| f.trim_start().strip_prefix('$').is_some_and(is_int));
            return ok.then_some(false);
        }
        _ => {}
    }
    let t = view_table(prog)?;
    let mut early = matches!(prog, "head" | "jq");
    let mut args: Vec<&str> = Vec::new();
    let mut pattern_by_e = false;
    let mut seen = String::new();
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        i += 1;
        if !a.starts_with('-') || a == "-" || a.starts_with("--") {
            if a.starts_with('-') {
                return None;
            }
            args.push(a);
            continue;
        }
        if t.numeric && is_int(&a[1..]) {
            continue;
        }
        let cs: Vec<char> = a.chars().collect();
        let mut j = 1;
        while j < cs.len() {
            let ch = cs[j];
            seen.push(ch);
            if t.flags.contains(ch) {
                early |= prog == "grep" && ch == 'q';
                j += 1;
            } else if t.valued.contains(ch) {
                let attached: String = cs[j + 1..].iter().collect();
                let val = if attached.is_empty() {
                    let v = rest.get(i)?;
                    i += 1;
                    v.as_str()
                } else {
                    attached.as_str()
                };
                let must_int = t.int_values || (prog == "grep" && ch != 'e');
                if val.starts_with('-') || (must_int && !is_int(val)) {
                    return None;
                }
                early |= prog == "grep" && ch == 'm';
                pattern_by_e |= prog == "grep" && ch == 'e';
                break;
            } else {
                return None;
            }
        }
    }
    let (min, max) = match prog {
        "grep" if pattern_by_e => (0, 0),
        "grep" => (1, 1),
        _ => t.args,
    };
    if args.len() < min || args.len() > max {
        return None;
    }
    // 오류로 바로 끝나는 꼴은 보기 조각이 아니다.
    if prog == "cut" && !seen.contains(['f', 'c', 'b']) {
        return None;
    }
    if prog == "tail" && seen.contains('r') && os != Os::Mac {
        return None;
    }
    if prog == "jq" && !jq_filter_ok(args[0]) {
        return None;
    }
    Some(early)
}

/// 파일의 코드를 실행하는 명령 가운데 7일(정확 꼴)을 여는 프로그램: (프로그램, 하위 명령들 — 비면 전부).
const SEVEN_DAY_PROGRAMS: &[(&str, &[&str])] = &[
    ("make", &[]),
    ("just", &[]),
    ("npm", &["run", "test"]),
    ("pnpm", &["run", "test"]),
    ("yarn", &["run", "test"]),
    ("cargo", &["run", "test", "build"]),
    ("go", &["run", "test"]),
    ("gradle", &[]),
    ("mvn", &[]),
];

/// 하위 명령 없이 이름만으로 7일을 둘 수 있는 프로그램 — 받은 인자를 실행하지 않는 파일 다루기뿐이다.
/// 여기에도 아래 하위 명령 목록에도 없는 프로그램은 「읽기만」 목록에 드는 줄일 때만 7일이다.
const PLAIN_SEVEN_DAY_PROGRAMS: &[&str] = &["mkdir", "touch", "cp", "mv", "rm"];

/// 7일을 둘 수 있는 docker 하위 명령. 여기 없는 이름은 플러그인이거나 파일에 적힌 일을 실행한다.
const DOCKER_SEVEN_DAY_SUBS: &[&str] = &[
    "ps", "images", "inspect", "logs", "stats", "top", "port", "version", "info", "events",
    "history", "diff", "pull", "push", "tag", "start", "stop", "restart", "kill", "rm", "rmi",
    "exec", "cp", "network", "volume",
];

/// 7일을 둘 수 있는 gh 의 (묶음, 동작). 별칭은 두 낱말로도 만들 수 있어 동작까지 본다. `gh api` 는 따로 가른다.
const GH_SEVEN_DAY_SUBS: &[(&str, &[&str])] = &[
    (
        "pr",
        &[
            "checkout",
            "checks",
            "close",
            "comment",
            "create",
            "diff",
            "edit",
            "list",
            "lock",
            "ready",
            "reopen",
            "review",
            "status",
            "unlock",
            "update-branch",
            "view",
        ],
    ),
    (
        "issue",
        &[
            "close", "comment", "create", "delete", "develop", "edit", "list", "lock", "pin",
            "reopen", "status", "transfer", "unlock", "unpin", "view",
        ],
    ),
    (
        "run",
        &[
            "cancel", "delete", "download", "list", "rerun", "view", "watch",
        ],
    ),
    (
        "repo",
        &[
            "archive",
            "clone",
            "create",
            "delete",
            "edit",
            "fork",
            "list",
            "rename",
            "set-default",
            "unarchive",
            "view",
        ],
    ),
    (
        "release",
        &[
            "create",
            "delete",
            "delete-asset",
            "download",
            "edit",
            "list",
            "upload",
            "view",
        ],
    ),
    ("workflow", &["disable", "enable", "list", "run", "view"]),
    ("label", &["clone", "create", "delete", "edit", "list"]),
    ("search", &["code", "commits", "issues", "prs", "repos"]),
    ("cache", &["delete", "list"]),
];

/// 7일을 둘 수 있는 git 하위 명령. 여기 없는 이름(별칭일 수 있다)은 1회·이번 턴까지만이다.
const GIT_SEVEN_DAY_SUBS: &[&str] = &[
    "add",
    "blame",
    "branch",
    "cat-file",
    "checkout",
    "cherry-pick",
    "clean",
    "commit",
    "count-objects",
    "describe",
    "diff",
    "diff-index",
    "diff-tree",
    "fetch",
    "for-each-ref",
    "grep",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge",
    "merge-base",
    "mv",
    "name-rev",
    "pull",
    "rebase",
    "reflog",
    "remote",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "stash",
    "status",
    "switch",
    "tag",
    "worktree",
];

/// `push` 라는 낱말이 인자(경로·검색어·가지 이름·자기 하위 명령)로만 쓰이는 git 하위 명령.
/// 여기 없는 하위 명령은 줄에 `push` 낱말이 있으면 push 로 친다.
const GIT_PUSH_WORD_IS_ARG: &[&str] = &[
    "stash",
    "log",
    "shortlog",
    "show",
    "diff",
    "blame",
    "status",
    "branch",
    "tag",
    "checkout",
    "switch",
    "restore",
    "add",
    "commit",
    "rev-parse",
    "rev-list",
    "ls-files",
];

/// `merge` 라는 낱말이 인자로만 쓰이는 gh 읽기: 아래 묶음의 `GH_READ_ACTIONS`, 그리고 `gh search`.
const GH_READ_GROUPS: &[&str] = &["pr", "issue", "run", "repo", "release", "workflow", "label"];

fn base(word: &str) -> String {
    word.rsplit('/').next().unwrap_or("").to_lowercase()
}

/// 다른 명령을 감싸거나 파일을 실행하는 프로그램(`tool_rules` 가 승인 규칙에서 거절하는 것과 같은 목록).
fn wraps(head: &str) -> bool {
    INTERPRETERS.contains(&head) || INTERPRETER_VERSIONED.is_match(head)
}

fn is_push_word(w: &str) -> bool {
    ["push", "send-pack", "http-push"]
        .iter()
        .any(|p| w.eq_ignore_ascii_case(p))
}

/// git 하위 명령의 자리. 모르는 전역 옵션이 앞에 있거나 하위 명령이 없으면 `None`.
fn git_subcommand(words: &[&str]) -> Option<usize> {
    let at = git_subcommand_at(words)?;
    words[1..at]
        .iter()
        .all(|w| !w.starts_with('-') || git_global_opt_known(w))
        .then_some(at)
}

/// 다른 저장소나 작업 폴더를 가리키는 git 옵션인가. 그 저장소의 설정을 따르므로 줄만 보고는 뜻을 정할 수 없다.
fn points_elsewhere(w: &str) -> bool {
    w == "-C" || w.starts_with("--git-dir") || w.starts_with("--work-tree")
}

/// 설정을 줄에서 바꾸는 git 옵션인가.
fn sets_git_config(w: &str) -> bool {
    w == "-c" || w.starts_with("--config-env")
}

fn git_pushes(words: &[&str]) -> bool {
    if !words[1..].iter().any(|w| is_push_word(w)) {
        return false;
    }
    match git_subcommand(words) {
        Some(at) => {
            !GIT_PUSH_WORD_IS_ARG.contains(&words[at])
                || words[1..at].iter().any(|w| sets_git_config(w))
        }
        None => true,
    }
}

/// gh 의 묶음과 동작(`pr`, `list`). 앞에 `-R`·`--repo` 말고 다른 옵션이 있으면 거기서 멈춘다.
fn gh_subcommand<'a>(words: &[&'a str]) -> (Option<&'a str>, Option<&'a str>) {
    let mut found = Vec::new();
    let mut i = 1;
    while i < words.len() && found.len() < 2 {
        let w = words[i];
        i += 1;
        if matches!(w, "-R" | "--repo") {
            i += 1;
        } else if w.starts_with("-R") || w.starts_with("--repo=") {
            continue;
        } else if w.starts_with('-') {
            break;
        } else {
            found.push(w);
        }
    }
    (found.first().copied(), found.get(1).copied())
}

fn gh_only_reads(words: &[&str]) -> bool {
    match gh_subcommand(words) {
        (Some("search"), Some(_)) => true,
        (Some(group), Some(action)) => {
            GH_READ_GROUPS.contains(&group) && GH_READ_ACTIONS.contains(&action)
        }
        _ => false,
    }
}

/// `gh api` 쓰기인가.
fn gh_api_writes(words: &[&str]) -> bool {
    check_gh(words, false) == Some("gh_api_write")
}

fn direct_merge_or_push(argv: &[String]) -> bool {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let any = |part: &str| words[1..].iter().any(|w| w.to_lowercase().contains(part));
    match base(words[0]).as_str() {
        p if p.strip_prefix("git-").is_some_and(is_push_word) => true,
        "git" => git_pushes(&words),
        "gh" => {
            any("graphql")
                || (check_gh(&words, false) == Some("merge_bypass") && !gh_only_reads(&words))
                || (gh_api_writes(&words) && (any("git/") || any("contents/")))
        }
        _ => false,
    }
}

/// 낱말 하나를 따옴표를 풀고 잘라 프로그램·하위 명령으로 읽을 수 있는 조각들.
fn plain_tokens(word: &str) -> Vec<String> {
    let plain: String = word
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect();
    plain
        .split(|c: char| !(c.is_alphanumeric() || "-_./".contains(c)))
        .map(base)
        .collect()
}

/// 낱말들 안에 `git … push` 꼴이 있는가. 따옴표로 묶인 낱말은 풀어서 보고, 하위 명령 자리는 따지지 않는다.
fn mentions_git_push(argv: &[String]) -> bool {
    let mut git = false;
    for word in argv {
        for t in plain_tokens(word) {
            if (git && is_push_word(&t)) || t.strip_prefix("git-").is_some_and(is_push_word) {
                return true;
            }
            git |= t == "git";
        }
    }
    false
}

/// 낱말들 안에 `gh … merge`·`gh … api` 꼴(래퍼로만인 다른 gh 꼴 포함)이 있는가. 읽는 법은 [`mentions_git_push`] 와 같다.
fn mentions_gh_write(argv: &[String]) -> bool {
    let mut gh = false;
    for word in argv {
        for t in plain_tokens(word) {
            if gh
                && (t.contains("merge")
                    || t.contains("graphql")
                    || matches!(t.as_str(), "api" | "alias" | "extension" | "ext" | "sync"))
            {
                return true;
            }
            gh |= t == "gh";
        }
    }
    false
}

/// 긴 옵션 `full` 을 줄여 적은 것까지 맞춘다(`min` 글자부터).
fn is_long_opt(arg: &str, full: &str, min: &str) -> bool {
    let name = arg.split('=').next().unwrap_or("");
    name.starts_with(min) && full.starts_with(name)
}

/// 다른 프로그램을 지정해 실행하는 git 옵션이 있는가.
fn git_names_program(sub: &str, args: &[&str]) -> bool {
    let short = |a: &str, c: char| a.starts_with('-') && !a.starts_with("--") && a.contains(c);
    args.iter().any(|a| {
        is_long_opt(a, "--exec", "--exe")
            || is_long_opt(a, "--upload-pack", "--upl")
            || a.contains("ext::")
            || match sub {
                "rebase" => short(a, 'x') || is_long_opt(a, "--exec", "--ex"),
                "grep" => short(a, 'O') || is_long_opt(a, "--open-files-in-pager", "--op"),
                "ls-remote" => is_long_opt(a, "--upload-pack", "--u"),
                _ => false,
            }
    })
}

/// 머지·push 를 직접 하는 조각인가. 감싸는 프로그램 뒤에 놓인 것도 본다.
fn is_merge_or_push(argv: &[String]) -> bool {
    // 앞붙은 환경 변수와 셸의 예약어는 프로그램이 아니다.
    let lead = argv
        .iter()
        .take_while(|w| is_assignment(w) || SHELL_WORDS.contains(&w.as_str()))
        .count();
    let argv = &argv[lead..];
    let Some(first) = argv.first() else {
        return false;
    };
    direct_merge_or_push(argv)
        || (wraps(&base(first)) && (1..argv.len()).any(|i| direct_merge_or_push(&argv[i..])))
}

/// 뒤에 명령이 바로 오는 셸 예약어.
const SHELL_WORDS: &[&str] = &[
    "!", "{", "if", "then", "elif", "else", "while", "until", "do", "time",
];

fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// 못 읽은 줄을 셸의 구분 글자로 거칠게 나눈 조각들. 따옴표는 풀고, 보낼 곳(`> a`)은 뺀다. 여는 데는 쓰지 않고 닫는 데만 쓴다.
fn rough_segments(line: &str) -> Vec<Vec<String>> {
    let c: Vec<char> = line.chars().collect();
    let mut out: Vec<Vec<String>> = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    // `$(`·백틱을 한 번 보면 그 뒤로는 큰따옴표 안에서도 나눈다.
    let mut nested = false;
    let mut skip_target = false;
    let mut i = 0;
    let end_word = |word: &mut Option<String>, out: &mut Vec<Vec<String>>, skip: &mut bool| {
        if let Some(w) = word.take()
            && !std::mem::take(skip)
        {
            out.last_mut().expect("언제나 하나 이상").push(w);
        }
    };
    while i < c.len() {
        let x = c[i];
        i += 1;
        if quote == Some('\'') {
            if x == '\'' {
                quote = None;
            } else {
                word.get_or_insert_default().push(x);
            }
            continue;
        }
        let in_double = quote == Some('"');
        if x == '\\' {
            if let Some(n) = c.get(i) {
                i += 1;
                if *n != '\n' {
                    word.get_or_insert_default().push(*n);
                }
            }
            continue;
        }
        if x == '"' {
            quote = if in_double { None } else { Some('"') };
            word.get_or_insert_default();
            continue;
        }
        if x == '\'' && !in_double {
            quote = Some('\'');
            word.get_or_insert_default();
            continue;
        }
        let opens = x == '`' || (x == '$' && c.get(i) == Some(&'('));
        nested |= opens;
        if in_double && !nested {
            word.get_or_insert_default().push(x);
            continue;
        }
        if opens || matches!(x, ';' | '&' | '|' | '(' | ')' | '\n' | '\r') {
            end_word(&mut word, &mut out, &mut skip_target);
            skip_target = false;
            out.push(Vec::new());
        } else if matches!(x, '<' | '>') {
            // `2>` 의 숫자는 인자가 아니다.
            if word.as_deref().is_some_and(is_int) {
                word = None;
            }
            end_word(&mut word, &mut out, &mut skip_target);
            while c.get(i).is_some_and(|n| matches!(n, '<' | '>' | '&' | '|')) {
                i += 1;
            }
            skip_target = true;
        } else if x.is_whitespace() {
            end_word(&mut word, &mut out, &mut skip_target);
        } else {
            word.get_or_insert_default().push(x);
        }
    }
    end_word(&mut word, &mut out, &mut skip_target);
    out
}

/// 못 읽은 줄의 조각에 머지·push 직접 실행이 있는가.
fn rough_merge_or_push(line: &str) -> bool {
    rough_segments(line).iter().any(|s| is_merge_or_push(s))
}

fn longest_for(argv: &[String], readonly: bool) -> Longest {
    if is_merge_or_push(argv) {
        return Longest::WrapperOnly;
    }
    let Some(first) = argv.first() else {
        return Longest::OnceOrTurn;
    };
    // 이름만 적은 명령이어야 한다 — 경로·앞붙은 환경 변수는 읽지 못한 것으로 친다.
    if first.contains('/') || first.contains('=') {
        return Longest::OnceOrTurn;
    }
    let prog = first.to_lowercase();
    let prog = prog.as_str();
    if wraps(prog) {
        return Longest::OnceOrTurn;
    }
    let rest = &argv[1..];
    // 첫 낱말이 git·gh 면 그 자신의 push·머지는 위에서 하위 명령 자리로 갈랐다 — 여기서는 뒤 낱말만 본다.
    if mentions_git_push(if prog == "git" { rest } else { argv })
        || mentions_gh_write(if prog == "gh" { rest } else { argv })
    {
        return Longest::OnceOrTurn;
    }
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let run_sub = match prog {
        "git" => {
            // 설정을 줄에서 바꾸는 git 은 하위 명령의 뜻을 믿을 수 없다.
            let Some(at) = git_subcommand(&words) else {
                return Longest::OnceOrTurn;
            };
            if rest.iter().any(|a| sets_git_config(a))
                || words[1..at].iter().any(|a| points_elsewhere(a))
            {
                return Longest::OnceOrTurn;
            }
            if !GIT_SEVEN_DAY_SUBS.contains(&words[at])
                || git_names_program(words[at], &words[at + 1..])
            {
                return Longest::OnceOrTurn;
            }
            Some(words[at])
        }
        "gh" => {
            let known = match gh_subcommand(&words) {
                (Some("api"), _) => !gh_api_writes(&words),
                (Some(group), Some(action)) => GH_SEVEN_DAY_SUBS
                    .iter()
                    .any(|(g, actions)| *g == group && actions.contains(&action)),
                _ => false,
            };
            // `--` 뒤는 gh 가 아니라 다른 프로그램(git)의 인자다.
            if !known || words.contains(&"--") {
                return Longest::OnceOrTurn;
            }
            None
        }
        _ => subcommand_of(&words),
    };
    // 실행 직전에 새 코드를 받아 오는 꼴.
    let fetches = match prog {
        "go" => rest.iter().any(|a| a.contains('@')),
        "mvn" => rest.iter().any(|a| !a.starts_with('-') && a.contains(':')),
        _ => false,
    };
    let sub = rest.first().map(String::as_str).unwrap_or("");
    if !fetches
        && let Some((_, subs)) = SEVEN_DAY_PROGRAMS.iter().find(|(p, _)| *p == prog)
        && (subs.is_empty() || subs.contains(&sub))
    {
        return Longest::SevenDaysExact;
    }
    if fetches || runs_arbitrary(prog, run_sub, &words) {
        return Longest::OnceOrTurn;
    }
    let known = match prog {
        // 하위 명령은 위에서 목록으로 갈랐다.
        "git" | "gh" => true,
        "kubectl" => run_sub.is_some_and(|s| KUBECTL_SUBCOMMANDS.contains(&s)),
        "helm" => {
            run_sub.is_some_and(|s| HELM_SUBCOMMANDS.contains(&s))
                && !rest
                    .iter()
                    .any(|a| HELM_FORBIDDEN_FLAGS.contains(&a.split('=').next().unwrap_or("")))
        }
        "docker" => run_sub.is_some_and(|s| DOCKER_SEVEN_DAY_SUBS.contains(&s)),
        _ => PLAIN_SEVEN_DAY_PROGRAMS.contains(&prog),
    };
    if known || readonly {
        Longest::SevenDays
    } else {
        Longest::OnceOrTurn
    }
}

/// 줄 전체를 읽는다. 못 읽으면 `None` — 그 줄은 1회·이번 턴까지만이다.
pub fn read_line(line: &str, os: Os) -> Option<Line> {
    let segments = split(line)?;
    let first = &segments[0];
    let first_readonly = is_readonly(first, os);
    let (argv, _) = words(first)?;
    let mut longest = longest_for(&argv, first_readonly);
    let mut tail_is_view = true;
    for seg in &segments[1..] {
        match view_segment(seg, os) {
            // 일찍 끝나는 조각은 첫 조각이 「읽기만」일 때만.
            Some(early) if !early || first_readonly => {}
            _ => tail_is_view = false,
        }
        // 뒤 조각에 숨은 머지·push 도 래퍼로만이다.
        if words(seg).map_or_else(|| rough_merge_or_push(seg), |(w, _)| is_merge_or_push(&w)) {
            longest = Longest::WrapperOnly;
        }
    }
    if segments.len() > 1 && !tail_is_view && longest != Longest::WrapperOnly {
        // 보기 목록 밖 조각이 낀 줄은 조각마다 따로 승인받는다 — 줄 전체의 7일은 두지 않는다.
        longest = Longest::OnceOrTurn;
    }
    Some(Line {
        segments,
        first_readonly,
        tail_is_view,
        longest,
    })
}

/// 줄에 둘 수 있는 가장 긴 승인. 못 읽은 줄은 1회·이번 턴까지만이고, 그 조각에 머지·push 가 있으면 래퍼로만이다.
pub fn longest_approval(line: &str, os: Os) -> Longest {
    match read_line(line, os) {
        Some(l) => l.longest,
        None if rough_merge_or_push(line) => Longest::WrapperOnly,
        None => Longest::OnceOrTurn,
    }
}

/// 하위 명령 앞에 와도 뜻을 아는 kubectl·helm 옵션 — 모두 값을 하나 받는다.
const CLUSTER_GLOBAL_OPTS: &[&str] = &[
    "-n",
    "--namespace",
    "--context",
    "--kube-context",
    "--cluster",
    "--kubeconfig",
];

/// kubectl·helm 의 하위 명령과 그 앞·뒤 낱말들.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterCommand<'w, 'a> {
    pub globals: &'w [&'a str],
    pub sub: &'a str,
    pub rest: &'w [&'a str],
}

/// 하위 명령의 자리를 확실히 아는 줄만 읽는다. 다른 프로그램이거나 하위 명령 앞에 모르는 옵션이 있으면 `None`.
pub fn cluster_command<'w, 'a>(words: &'w [&'a str]) -> Option<ClusterCommand<'w, 'a>> {
    if !matches!(words.first(), Some(&("kubectl" | "helm"))) {
        return None;
    }
    let mut at = 1;
    while let Some(w) = words.get(at) {
        if !w.starts_with('-') {
            return Some(ClusterCommand {
                globals: &words[1..at],
                sub: w,
                rest: &words[at + 1..],
            });
        }
        let (name, glued) = w.split_once('=').map_or((*w, None), |(n, v)| (n, Some(v)));
        if !CLUSTER_GLOBAL_OPTS.contains(&name) {
            return None;
        }
        at += match glued {
            Some(v) if !v.is_empty() => 1,
            Some(_) => return None,
            None if words.get(at + 1).is_some_and(|v| !v.starts_with('-')) => 2,
            None => return None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opens(line: &str) -> bool {
        read_line(line, Os::Mac).is_some_and(|l| l.opens_with_first_approval())
    }

    #[test]
    fn 뒤_조각이_모두_보기_목록이면_전체를_연다() {
        for line in [
            "kubectl get pods | head",
            "kubectl get pods -A | grep -i web | wc -l",
            "make test | tail -n 20",
            "make test 2>&1 | tail -20",
            "gh pr list -R o/r | grep -q open",
            "kubectl get pods -o json | jq -r '.items[] | .name'",
            "cat a.txt | sort -u | uniq -c | cut -d , -f 2 | tr a-z A-Z",
            "git log --oneline | sed -n '1,5p' | awk '{print $1}'",
            "docker ps | grep -e web",
        ] {
            assert!(opens(line), "{line}");
        }
    }

    #[test]
    fn 보기_목록_밖이_끼면_전체를_열지_않는다() {
        for line in [
            "kubectl get pods",
            "kubectl get pods | tee a.txt",
            "kubectl get pods | xargs kubectl delete pod",
            "kubectl get pods | tail -f",
            "kubectl get pods | head a.txt",
            "kubectl get pods | grep -f a.txt",
            "kubectl get pods | grep -r web",
            "kubectl get pods | grep web a.txt",
            "kubectl get pods | sort -o a.txt",
            "kubectl get pods | sort --compress-program=x",
            "kubectl get pods | uniq a b",
            "kubectl get pods | cat a.txt",
            "kubectl get pods | ./tail",
            "kubectl get pods | FOO=1 tail",
            "kubectl get pods | env tail",
            "kubectl get pods | less",
            "kubectl get pods | sed -n '1w x'",
            "kubectl get pods | sed -i s/a/b/",
            "kubectl get pods | awk '{system(\"x\")}'",
            "kubectl get pods | jq env",
            "kubectl get pods | jq -r . a.json",
            "kubectl get pods | tail > a.txt",
            "kubectl get pods | tail $X",
            "kubectl get pods | git push",
            "make deploy | cut -d ,",
            "kubectl get pods | cut -s",
            "kubectl get pods | =tail",
        ] {
            assert!(!opens(line), "{line}");
        }
        // `tail -r` 은 맥에만 있다.
        assert!(opens("make test | tail -r"));
        assert!(
            !read_line("make test | tail -r", Os::Linux)
                .is_some_and(|l| l.opens_with_first_approval())
        );
    }

    #[test]
    fn 일찍_끝나는_조각은_첫_조각이_읽기만일_때만() {
        assert!(opens("kubectl get pods | head -5"));
        assert!(opens("make test | tail -5"));
        for line in [
            "make test | head -5",
            "make deploy | grep -q ok",
            "make test | grep -m 1 x",
            "make x | jq .",
        ] {
            assert!(!opens(line), "{line}");
        }
    }

    #[test]
    fn 셸이_다르게_읽을_줄은_읽지_않는다() {
        for line in [
            "make test 2>&1\u{2028}",
            "make test 2>&1 \u{a0}",
            "make test 2>/dev/null \u{b}",
            "make test \"2\">&1",
            "make test ''2>/dev/null",
            "make test \"\"=x",
            "kubectl get pods | tail \"2\">&1",
        ] {
            assert!(!opens(line), "{line:?}");
            assert_eq!(
                longest_approval(line, Os::Mac),
                Longest::OnceOrTurn,
                "{line:?}"
            );
        }
        for line in [
            "make test 2>&1 \t",
            "make test '2' 2>&1",
            "make test \"\" 2",
        ] {
            assert!(read_line(line, Os::Mac).is_some(), "{line:?}");
        }
    }

    #[test]
    fn 못_읽은_줄은_1회_이번_턴까지만() {
        for line in [
            "make test && echo push",
            "make test; rm -rf x",
            "make test &",
            "make test || true",
            "make $(x)",
            "make `x`",
            "make test > a.txt",
            "make 'a",
            "",
            "make |",
        ] {
            assert_eq!(read_line(line, Os::Mac), None, "{line}");
            assert_eq!(
                longest_approval(line, Os::Linux),
                Longest::OnceOrTurn,
                "{line}"
            );
        }
    }

    #[test]
    fn 못_읽은_줄의_조각에_든_머지와_push_는_래퍼로만() {
        for line in [
            "make test && git push",
            "true; git push origin x",
            "a || git push",
            "a & git push",
            "(git push)",
            "{ git push; }",
            "git push origin $B",
            "git push > a.txt",
            "git >a.txt push",
            "> a.txt git push",
            "git push 2>&1 && ls",
            "a | git push $B",
            "x=$(git push)",
            "echo \"$(git push)\"",
            "echo \"$(echo \"a\" && git push)\"",
            "echo `git push`",
            "git pu\\sh; a",
            "\"git\" 'push'; a",
            "if true; then git push; fi",
            "A=1 git push; a",
            "A=1 git push",
            "env git push; a",
            "git-push origin x",
            "/usr/libexec/git-core/git-push origin x",
            "a; git-send-pack x",
            "a && gh pr merge 1",
            "a\ngit push",
        ] {
            assert_eq!(
                longest_approval(line, Os::Mac),
                Longest::WrapperOnly,
                "{line}"
            );
        }
        for line in [
            "echo push; ls",
            "git stash push && ls",
            "git commit -m \"a; git push\" && ls",
            "echo 'git push' > a.txt",
            "bash -c \"git push\"",
            "git log > push",
            "gh pr list > merge",
        ] {
            assert_eq!(
                longest_approval(line, Os::Mac),
                Longest::OnceOrTurn,
                "{line}"
            );
        }
    }

    #[test]
    fn 가장_긴_승인은_정책_표대로() {
        let cases = [
            ("make test", Longest::SevenDaysExact),
            ("just build", Longest::SevenDaysExact),
            ("npm run build", Longest::SevenDaysExact),
            ("pnpm test", Longest::SevenDaysExact),
            ("yarn run lint", Longest::SevenDaysExact),
            ("cargo test -p x", Longest::SevenDaysExact),
            ("go test ./...", Longest::SevenDaysExact),
            ("go test ./pkg", Longest::SevenDaysExact),
            ("gradle build", Longest::SevenDaysExact),
            ("mvn test", Longest::SevenDaysExact),
            ("make test | tail -5", Longest::SevenDaysExact),
            ("npx cowsay", Longest::OnceOrTurn),
            ("pnpm dlx x", Longest::OnceOrTurn),
            ("uvx ruff", Longest::OnceOrTurn),
            ("npm install", Longest::OnceOrTurn),
            ("cargo install x", Longest::OnceOrTurn),
            ("bash x.sh", Longest::OnceOrTurn),
            ("python x.py", Longest::OnceOrTurn),
            ("./make test", Longest::OnceOrTurn),
            ("make test | tee a.txt", Longest::OnceOrTurn),
            ("kubectl get pods", Longest::SevenDays),
            ("git push origin x", Longest::WrapperOnly),
            ("git -C /w push", Longest::WrapperOnly),
            ("gh pr merge 12", Longest::WrapperOnly),
            (
                "gh api -X PUT repos/o/r/pulls/1/merge",
                Longest::WrapperOnly,
            ),
            ("kubectl get pods | git push", Longest::WrapperOnly),
            ("kubectl get pods | xargs git push", Longest::WrapperOnly),
            ("env git push origin x", Longest::WrapperOnly),
            ("command git push", Longest::WrapperOnly),
            ("sudo git push", Longest::WrapperOnly),
            ("time git push", Longest::WrapperOnly),
            ("nohup git push", Longest::WrapperOnly),
            ("timeout 5 git push", Longest::WrapperOnly),
            ("/usr/bin/git push", Longest::WrapperOnly),
            ("git --no-pager push", Longest::WrapperOnly),
            ("git send-pack origin x", Longest::WrapperOnly),
            ("git -c alias.p=push p", Longest::OnceOrTurn),
            ("gh api graphql -f query=x", Longest::WrapperOnly),
            ("gh api /graphql -f query=x", Longest::WrapperOnly),
            (
                "gh api -X PATCH repos/o/r/git/refs/heads/x -f sha=a",
                Longest::WrapperOnly,
            ),
            ("gh repo sync o/r", Longest::WrapperOnly),
            ("gh alias set x y", Longest::WrapperOnly),
            ("gh extension install o/r", Longest::WrapperOnly),
            ("env gh pr merge 12", Longest::WrapperOnly),
            ("gh api repos/o/r/git/refs/heads/x", Longest::SevenDays),
            ("env make test", Longest::OnceOrTurn),
            ("sudo kubectl get pods", Longest::OnceOrTurn),
            (". x.sh", Longest::OnceOrTurn),
            ("source x.sh", Longest::OnceOrTurn),
            ("python3.12 x.py", Longest::OnceOrTurn),
            ("Python x.py", Longest::OnceOrTurn),
            ("pytest -q", Longest::OnceOrTurn),
            ("gmake test", Longest::OnceOrTurn),
            ("pnpx x", Longest::OnceOrTurn),
            ("corepack enable", Longest::OnceOrTurn),
            ("go run example.com/x@latest", Longest::OnceOrTurn),
            ("go run ./cmd/x", Longest::SevenDaysExact),
            ("mvn org.x:plugin:1.0:goal", Longest::OnceOrTurn),
            ("mvn -Dx=a:b test", Longest::SevenDaysExact),
            ("=make test", Longest::OnceOrTurn),
            ("make test\u{3000}", Longest::OnceOrTurn),
        ];
        for (line, want) in cases {
            assert_eq!(longest_approval(line, Os::Mac), want, "{line}");
        }
    }

    fn assert_longest(cases: &[(&str, Longest)]) {
        for (line, want) in cases {
            assert_eq!(longest_approval(line, Os::Mac), *want, "{line}");
        }
    }

    #[test]
    fn gh_api_쓰기는_1회_이번_턴까지만() {
        assert_longest(&[
            (
                "gh api -X POST repos/o/r/issues/1/comments -f body=x",
                Longest::OnceOrTurn,
            ),
            (
                "gh api --method=DELETE repos/o/r/labels/x",
                Longest::OnceOrTurn,
            ),
            ("gh api repos/o/r/issues -f title=x", Longest::OnceOrTurn),
            (
                "gh api repos/o/r/issues --input a.json",
                Longest::OnceOrTurn,
            ),
            (
                "gh api -X PUT repos/o/r/contents/a.txt -f message=x",
                Longest::WrapperOnly,
            ),
            (
                "gh api -X DELETE repos/o/r/git/refs/heads/x",
                Longest::WrapperOnly,
            ),
            ("gh api repos/o/r/issues", Longest::SevenDays),
            ("gh api -i repos/o/r/contents/a.txt", Longest::SevenDays),
            ("gh api repos/o/r/issues -q .title", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 머지와_push_는_하위_명령_자리로_가른다() {
        assert_longest(&[
            ("git stash push", Longest::SevenDays),
            ("git -C /w stash push -m x", Longest::OnceOrTurn),
            ("git --no-pager log --grep push", Longest::SevenDays),
            ("git log --grep push", Longest::SevenDays),
            ("git checkout push", Longest::SevenDays),
            ("gh pr list --search merge", Longest::SevenDays),
            ("gh pr -R o/r view merge-fix", Longest::SevenDays),
            ("gh search prs merge", Longest::SevenDays),
            ("git --no-pager push", Longest::WrapperOnly),
            ("git -P push", Longest::WrapperOnly),
            ("git -C dir push", Longest::WrapperOnly),
            ("git -c k=v push", Longest::WrapperOnly),
            ("git --git-dir=/w/.git push", Longest::WrapperOnly),
            (
                "git --git-dir /w/.git --work-tree /w push",
                Longest::WrapperOnly,
            ),
            ("git send-pack", Longest::WrapperOnly),
            ("git -C stash push", Longest::WrapperOnly),
            ("git --unknown stash push", Longest::WrapperOnly),
            ("git --unknown push", Longest::WrapperOnly),
            ("git -c k=v stash push", Longest::WrapperOnly),
            ("git subtree push --prefix=x origin y", Longest::WrapperOnly),
            ("git lfs push origin x", Longest::WrapperOnly),
            ("git submodule foreach git push", Longest::WrapperOnly),
            ("git config alias.p push", Longest::WrapperOnly),
            ("git x push", Longest::WrapperOnly),
            ("git grep -Ogit push", Longest::WrapperOnly),
            ("gh pr -R o/r merge 1", Longest::WrapperOnly),
            ("gh pr --unknown list merge", Longest::WrapperOnly),
            ("gh -R o/r pr merge 1", Longest::WrapperOnly),
            ("gh pr comment 1 --body merge", Longest::WrapperOnly),
            ("gh workflow run merge.yml", Longest::WrapperOnly),
            ("env git push", Longest::WrapperOnly),
            ("sudo -u x git push", Longest::WrapperOnly),
            ("xargs -n 1 git push", Longest::WrapperOnly),
            ("noglob git push", Longest::WrapperOnly),
            ("nocorrect git push", Longest::WrapperOnly),
            ("coproc git push", Longest::WrapperOnly),
            ("- git push", Longest::WrapperOnly),
            ("env git stash push", Longest::OnceOrTurn),
            ("noglob git stash push", Longest::OnceOrTurn),
            ("noglob make test", Longest::OnceOrTurn),
            ("git -c alias.p=push p", Longest::OnceOrTurn),
            ("ssh h git push", Longest::OnceOrTurn),
            ("ssh h \"git push\"", Longest::OnceOrTurn),
            ("parallel git push ::: a", Longest::OnceOrTurn),
            ("tmux new -d \"git push\"", Longest::OnceOrTurn),
            ("docker run img git push", Longest::OnceOrTurn),
            (
                "docker run img /usr/bin/git -C /w push",
                Longest::OnceOrTurn,
            ),
            (
                "docker run img git --no-pager send-pack x",
                Longest::OnceOrTurn,
            ),
            ("docker run img git stash push", Longest::OnceOrTurn),
            ("kubectl exec p -- git push", Longest::OnceOrTurn),
            (
                "kubectl exec p -- sh -c \"cd /w; git push\"",
                Longest::OnceOrTurn,
            ),
            ("foo git push", Longest::OnceOrTurn),
            ("make git push", Longest::OnceOrTurn),
            ("git rebase -x \"git push\" main", Longest::OnceOrTurn),
            ("git-push origin x", Longest::WrapperOnly),
            ("kubectl exec p -- git status", Longest::SevenDays),
            ("docker push r/x", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 설정이나_실행_경로를_바꾸는_git_은_7일을_두지_않는다() {
        assert_longest(&[
            ("git -c push.default=upstream push", Longest::WrapperOnly),
            (
                "git -c push.default=upstream push origin x",
                Longest::WrapperOnly,
            ),
            ("git -c push.default=upstream status", Longest::OnceOrTurn),
            (
                "git --config-env=push.default=X status",
                Longest::OnceOrTurn,
            ),
            ("git --exec-path=/w status", Longest::OnceOrTurn),
            ("git --exec-path=/w push", Longest::WrapperOnly),
            ("git --exec-path=/w stash push", Longest::WrapperOnly),
            ("git --exec-path /w status", Longest::OnceOrTurn),
            ("git --unknown status", Longest::OnceOrTurn),
            ("git", Longest::OnceOrTurn),
            ("git --no-pager config k v", Longest::OnceOrTurn),
            ("git -C /w --no-pager status", Longest::OnceOrTurn),
        ]);
    }

    #[test]
    fn 코드를_실행하는_프로그램은_7일_목록만_7일이다() {
        assert_longest(&[
            ("java -jar a.jar", Longest::OnceOrTurn),
            ("dotnet run", Longest::OnceOrTurn),
            ("swift run", Longest::OnceOrTurn),
            ("sbt test", Longest::OnceOrTurn),
            ("ant build", Longest::OnceOrTurn),
            ("pypy x.py", Longest::OnceOrTurn),
            ("pypy3 x.py", Longest::OnceOrTurn),
            ("pypy3.10 x.py", Longest::OnceOrTurn),
            ("pip3 install x", Longest::OnceOrTurn),
            ("pip3.12 install x", Longest::OnceOrTurn),
            ("awk 1 a.txt", Longest::OnceOrTurn),
            ("ssh h ls", Longest::OnceOrTurn),
            ("mawk 1 a.txt", Longest::OnceOrTurn),
            ("nawk 1 a.txt", Longest::OnceOrTurn),
            ("nix run x", Longest::OnceOrTurn),
            ("mise exec x", Longest::OnceOrTurn),
            ("conda run x", Longest::OnceOrTurn),
            ("hyperfine ls", Longest::OnceOrTurn),
            ("parallel ls", Longest::OnceOrTurn),
            ("tmux ls", Longest::OnceOrTurn),
            ("rsync a b", Longest::OnceOrTurn),
            ("tar xf a.tar", Longest::OnceOrTurn),
            ("find . -name x", Longest::OnceOrTurn),
            ("git config k v", Longest::OnceOrTurn),
            ("cargo -q test", Longest::OnceOrTurn),
            ("make test", Longest::SevenDaysExact),
            ("just build", Longest::SevenDaysExact),
            ("npm run build", Longest::SevenDaysExact),
            ("go test ./...", Longest::SevenDaysExact),
            ("cargo build", Longest::SevenDaysExact),
        ]);
    }

    #[test]
    fn 뒤에_놓인_gh_머지와_api_는_7일을_두지_않는다() {
        assert_longest(&[
            ("docker exec c gh pr merge 1", Longest::OnceOrTurn),
            ("kubectl exec p -- gh pr merge 1", Longest::OnceOrTurn),
            ("docker exec c gh -R o/r pr merge 1", Longest::OnceOrTurn),
            ("docker exec c /usr/bin/gh pr merge 1", Longest::OnceOrTurn),
            (
                "docker exec c gh api -X DELETE repos/o/r/labels/x",
                Longest::OnceOrTurn,
            ),
            ("docker exec c gh api graphql", Longest::OnceOrTurn),
            ("docker exec c gh alias set x y", Longest::OnceOrTurn),
            ("docker exec c gh repo sync o/r", Longest::OnceOrTurn),
            ("ssh h \"gh pr merge 1\"", Longest::OnceOrTurn),
            (
                "kubectl exec p -- sh -c \"cd /w; gh pr merge 1\"",
                Longest::OnceOrTurn,
            ),
            ("make gh pr merge", Longest::OnceOrTurn),
            ("git commit -m \"gh pr merge\"", Longest::OnceOrTurn),
            // 이미 더 닫힌 줄은 그대로다.
            ("env gh pr merge 1", Longest::WrapperOnly),
            ("gh pr merge 1", Longest::WrapperOnly),
            // 머지·api 가 아닌 gh 와 이름만 비슷한 것은 그대로다.
            ("docker exec c gh pr list", Longest::SevenDays),
            ("gh api repos/o/r/issues", Longest::SevenDays),
            ("kubectl get pods -n api", Longest::SevenDays),
            ("docker logs merge", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 프로그램을_지정하거나_모르는_git_은_7일을_두지_않는다() {
        assert_longest(&[
            ("git bisect run make test", Longest::OnceOrTurn),
            ("git submodule foreach ls", Longest::OnceOrTurn),
            ("git rebase -x ls main", Longest::OnceOrTurn),
            ("git rebase -ix ls main", Longest::OnceOrTurn),
            ("git rebase --exec ls main", Longest::OnceOrTurn),
            ("git rebase --ex=ls main", Longest::OnceOrTurn),
            ("git grep -O x", Longest::OnceOrTurn),
            ("git grep -nOless x", Longest::OnceOrTurn),
            ("git grep --open-files-in-pager=less x", Longest::OnceOrTurn),
            ("git difftool -x ls", Longest::OnceOrTurn),
            ("git fetch --upload-pack=x origin", Longest::OnceOrTurn),
            ("git ls-remote --u=x origin", Longest::OnceOrTurn),
            ("git ls-remote --up x origin", Longest::OnceOrTurn),
            ("git ls-remote --heads origin", Longest::SevenDays),
            ("git fetch ext::x", Longest::OnceOrTurn),
            ("git p", Longest::OnceOrTurn),
            ("git filter-branch x", Longest::OnceOrTurn),
            ("git rebase main", Longest::SevenDays),
            ("git rebase -X ours main", Longest::SevenDays),
            ("git grep -n x", Longest::SevenDays),
            ("git diff --exit-code", Longest::SevenDays),
            ("git fetch origin", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 다른_저장소를_가리키는_git_은_7일을_두지_않는다() {
        assert_longest(&[
            ("git -C /w status", Longest::OnceOrTurn),
            ("git --git-dir=/w/.git status", Longest::OnceOrTurn),
            ("git --git-dir /w/.git status", Longest::OnceOrTurn),
            ("git --work-tree=/w status", Longest::OnceOrTurn),
            ("git -C /w push", Longest::WrapperOnly),
            ("git status", Longest::SevenDays),
            // 하위 명령 뒤의 `-C` 는 다른 뜻이다.
            ("git diff -C", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 하위_명령이_목록_밖이면_7일을_두지_않는다() {
        assert_longest(&[
            ("gh m 1", Longest::OnceOrTurn),
            ("gh pr mine", Longest::OnceOrTurn),
            ("gh pr", Longest::OnceOrTurn),
            ("gh auth token", Longest::OnceOrTurn),
            ("gh codespace ssh", Longest::OnceOrTurn),
            ("gh repo clone o/r", Longest::SevenDays),
            ("gh repo clone o/r -- -u x", Longest::OnceOrTurn),
            ("gh pr view 1", Longest::SevenDays),
            ("gh -R o/r run list", Longest::SevenDays),
            ("kubectl foo", Longest::OnceOrTurn),
            ("kubectl edit deploy x", Longest::OnceOrTurn),
            ("kubectl -n x delete pod y", Longest::SevenDays),
            ("helm secrets view x", Longest::OnceOrTurn),
            ("helm status x", Longest::SevenDays),
            ("helm template x --post-renderer y", Longest::OnceOrTurn),
            ("helm template x --post-renderer=y", Longest::OnceOrTurn),
            ("docker build .", Longest::OnceOrTurn),
            ("docker compose up", Longest::OnceOrTurn),
            ("docker ps", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 목록에_든_프로그램에만_7일을_둔다() {
        assert_longest(&[
            ("nix-shell -p x", Longest::OnceOrTurn),
            ("mamba run x", Longest::OnceOrTurn),
            ("direnv exec . x", Longest::OnceOrTurn),
            ("entr x", Longest::OnceOrTurn),
            ("cmake --build .", Longest::OnceOrTurn),
            ("ninja", Longest::OnceOrTurn),
            ("pre-commit run", Longest::OnceOrTurn),
            ("vitest", Longest::OnceOrTurn),
            ("hub merge x", Longest::OnceOrTurn),
            ("unknown-tool x", Longest::OnceOrTurn),
            ("rg --pre x y", Longest::OnceOrTurn),
            ("sort --compress-program=x a.txt", Longest::OnceOrTurn),
            // 「읽기만」 목록에 드는 줄과 파일 다루기는 7일을 둔다.
            ("rg foo src", Longest::SevenDays),
            ("ls -la", Longest::SevenDays),
            ("mkdir -p a/b", Longest::SevenDays),
            ("rm a.txt", Longest::SevenDays),
        ]);
    }

    #[test]
    fn 읽기만_라벨은_전체를_여는_조건이_아니다() {
        // 「읽기만」은 일찍 끝나는 조각을 붙여도 되는지만 가른다 — 줄 하나짜리는 열지 않는다.
        let l = read_line("kubectl get pods", Os::Mac).unwrap();
        assert!(l.first_readonly);
        assert!(!l.opens_with_first_approval());
    }
}
