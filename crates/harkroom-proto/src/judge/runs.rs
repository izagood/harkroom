//! 글이나 파일을 다루는 프로그램이 옵션이나 스크립트로 다른 명령을 돌리는가. 세는 데만 쓴다([`super::needs`]).
//!
//! 읽지 못한 스크립트는 「돌린다」로 센다.
use super::options::{Args, Spec, full_names, glued, only_options};
use crate::shell_scan::Word;

/// 셸이 채우는 자리를 바꿔 적는 글자.
const FILLED: char = '\u{1}';

/// 명령을 받는 옵션.
struct Risky {
    program: &'static str,
    /// 명령을 받는 짧은 옵션.
    short: &'static str,
    /// 그 밖에 값을 받는 짧은 옵션 — 뒤에 붙은 글자는 값이다.
    values: &'static str,
    long: &'static [&'static str],
    /// 위 이름의 앞부분과 같지만 다른 옵션.
    other: &'static [&'static str],
}

const fn long_only(
    program: &'static str,
    long: &'static [&'static str],
    other: &'static [&'static str],
) -> Risky {
    Risky {
        program,
        short: "",
        values: "",
        long,
        other,
    }
}

#[rustfmt::skip]
const RISKY: &[Risky] = &[
    Risky {
        program: "tar",
        short: "IF",
        values: "bCfgHKLNTVX",
        long: &[
            "--to-command", "--checkpoint-action", "--use-compress-program", "--info-script",
            "--new-volume-script", "--rsh-command",
        ],
        other: &["--checkpoint"],
    },
    long_only("sort", &["--compress-program"], &[]),
    long_only("split", &["--filter"], &[]),
    long_only("rg", &["--pre", "--hostname-bin"], &[]),
    long_only("zip", &["--unzip-command"], &[]),
    long_only("install", &["--strip-program"], &["--strip"]),
    long_only("bat", &["--pager"], &[]),
];

const GIT_REBASE: Risky = Risky {
    program: "rebase",
    short: "x",
    values: "CsSX",
    long: &["--exec"],
    other: &[],
};
const GIT_GREP: Risky = Risky {
    program: "grep",
    short: "O",
    values: "efmABC",
    long: &["--open-files-in-pager"],
    other: &[],
};
/// 저쪽이나 이쪽에서 돌릴 프로그램을 받는 옵션.
const GIT_PACK: Risky = long_only("", &["--upload-pack", "--receive-pack", "--exec"], &[]);
const GIT_CLONE: Spec = Spec {
    short: "ucbjo",
    long: &[
        "--upload-pack",
        "--config",
        "--template",
        "--depth",
        "--branch",
        "--origin",
        "--jobs",
        "--reference",
        "--reference-if-able",
        "--separate-git-dir",
        "--shallow-since",
        "--shallow-exclude",
        "--server-option",
        "--filter",
        "--bundle-uri",
    ],
    switches: ("", &[]),
};
const GIT_INIT: Spec = Spec {
    short: "b",
    long: &[
        "--template",
        "--initial-branch",
        "--separate-git-dir",
        "--object-format",
        "--ref-format",
    ],
    switches: ("", &[]),
};
const GIT_CONFIG: Spec = Spec {
    short: "ft",
    long: &[
        "--file",
        "--blob",
        "--type",
        "--default",
        "--comment",
        "--value",
        "--url",
    ],
    switches: ("", &[]),
};
/// `git config` 가 값을 적는 것 말고 하는 일.
const GIT_CONFIG_ACTS: &[&str] = &[
    "--get",
    "--get-all",
    "--get-regexp",
    "--unset",
    "--unset-all",
    "--rename-section",
    "--remove-section",
    "--list",
];
const MERGE_LONG: &[&str] = &[
    "--strategy",
    "--strategy-option",
    "--message",
    "--file",
    "--into-name",
    "--cleanup",
    "--onto",
    "--exec",
    "--mainline",
];
/// 하위 명령마다 합치는 방법을 받는 옵션. `-s` 는 `cherry-pick`·`revert` 에서 다른 뜻이다.
const MERGE: Spec = Spec {
    short: "mFsX",
    long: MERGE_LONG,
    switches: ("", &[]),
};
const PULL: Spec = Spec {
    short: "sXjo",
    long: MERGE_LONG,
    switches: ("", &[]),
};
const REBASE: Spec = Spec {
    short: "xCsX",
    long: MERGE_LONG,
    switches: ("", &[]),
};
const PICK: Spec = Spec {
    short: "mX",
    long: MERGE_LONG,
    switches: ("", &[]),
};
/// git 에 든 합치는 방법.
const STRATEGIES: &[&str] = &["ort", "recursive", "resolve", "octopus", "ours", "subtree"];
/// 이름이나 옵션에 따라 다른 명령을 돌리는 하위 명령.
#[rustfmt::skip]
const GIT_LOOSE: &[&str] = &[
    "bisect", "submodule", "rebase", "grep", "clone", "init", "remote", "fetch", "pull", "push", "ls-remote",
    "archive", "fetch-pack", "send-pack", "merge", "cherry-pick", "revert",
];
/// 옵션만 보면 되는 하위 명령. 여기 없으면 다른 명령을 돌릴 수 있는 것으로 본다 — 별칭도 그렇다.
#[rustfmt::skip]
const GIT_SUBS: &[&str] = &[
    "add", "am", "apply", "archive", "bisect", "blame", "branch", "bundle", "cat-file", "check-attr",
    "check-ignore", "check-ref-format", "checkout", "cherry", "cherry-pick", "clean", "clone", "commit",
    "commit-tree", "config", "count-objects", "describe", "diff", "diff-files", "diff-index", "diff-tree",
    "fetch", "fetch-pack", "for-each-ref", "format-patch", "fsck", "gc", "grep", "hash-object", "help",
    "index-pack", "init", "log", "ls-files", "ls-remote", "ls-tree", "merge", "merge-base", "merge-file",
    "merge-tree", "mktag", "mktree", "mv", "name-rev", "notes", "pack-objects", "pack-refs", "prune", "pull",
    "push", "range-diff", "read-tree", "rebase", "reflog", "remote", "repack", "replace", "request-pull",
    "rerere", "reset", "restore", "rev-list", "rev-parse", "revert", "rm", "send-pack", "shortlog", "show",
    "show-branch", "show-ref", "sparse-checkout", "stage", "stash", "status", "stripspace", "submodule",
    "switch", "symbolic-ref", "tag", "unpack-objects", "update-index", "update-ref", "var", "verify-commit",
    "verify-pack", "verify-tag", "version", "whatchanged", "worktree", "write-tree",
];

#[rustfmt::skip]
const GIT: Spec = Spec {
    short: "cC",
    long: &["--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--attr-source"],
    switches: ("pPhv", &[]),
};
/// 프로그램을 가리키지 않는 git 설정. 여기 없으면 다른 명령을 돌릴 수 있는 것으로 본다.
#[rustfmt::skip]
const GIT_PLAIN_CONFIG: &[&str] = &[
    "user.", "author.", "committer.", "color.", "advice.", "column.", "log.", "pack.", "fetch.", "push.",
    "safe.", "pull.rebase", "pull.ff", "gc.auto", "gc.autodetach", "gc.autopacklimit", "gc.pruneexpire",
    "gc.reflogexpire", "gc.reflogexpireunreachable", "gc.worktreepruneexpire", "gc.packrefs",
    "gc.writecommitgraph", "gc.aggressivedepth", "gc.aggressivewindow", "protocol.version", "init.defaultbranch", "commit.gpgsign", "tag.gpgsign",
    "core.quotepath", "core.autocrlf", "core.longpaths", "core.filemode", "core.abbrev", "core.ignorecase",
    "merge.conflictstyle", "rebase.autostash", "submodule.recurse", "diff.renames", "diff.algorithm",
    "http.version", "http.postbuffer", "http.lowspeedlimit", "http.lowspeedtime",
];

#[rustfmt::skip]
const AWK: Spec = Spec {
    short: "FvfeEil",
    long: &["--file", "--source", "--exec", "--include", "--load", "--field-separator", "--assign"],
    switches: ("", &[]),
};
const SED: Spec = Spec {
    short: "efl",
    long: &["--expression", "--file", "--line-length"],
    switches: ("", &[]),
};

/// `more` 는 줄에 없는 낱말이 뒤에 더 붙는다는 뜻이다.
pub(super) fn runs_another(base: &str, words: &[Word], more: bool) -> bool {
    let listed = matches!(base, "awk" | "gawk" | "sed") || RISKY.iter().any(|r| r.program == base);
    if more && listed && only_options(words) {
        // 스크립트나 옵션이 뒤에 붙을 수 있다.
        return true;
    }
    match base {
        "awk" | "gawk" => awk(words),
        "sed" => sed(words),
        // `-T` 가 둘이면 시험할 명령이 따라온다.
        "zip" if words.iter().any(|w| dashed(w) && w.text.contains("TT")) => true,
        // 옛 꼴은 `-` 없이 첫 낱말에 글자를 모아 적는다.
        "tar"
            if words.first().is_some_and(|w| {
                !w.text.starts_with('-') && (w.open || w.text.contains(['I', 'F']))
            }) =>
        {
            true
        }
        _ => RISKY
            .iter()
            .find(|r| r.program == base)
            .is_some_and(|r| r.used(words)),
    }
}

/// 짧은 옵션 묶음인가.
fn dashed(w: &Word) -> bool {
    w.text.starts_with('-') && !w.text.starts_with("--")
}

impl Risky {
    fn used(&self, words: &[Word]) -> bool {
        words
            .iter()
            .take_while(|w| w.text != "--")
            .any(|w| match w.text.strip_prefix("--") {
                Some(_) => {
                    // 긴 옵션은 앞부분만 적어도 된다.
                    let name = w.text.split('=').next().unwrap_or_default();
                    !self.other.contains(&name) && self.long.iter().any(|l| l.starts_with(name))
                }
                None if dashed(w) => w.text[1..]
                    .chars()
                    .take_while(|c| !self.values.contains(*c))
                    .any(|c| self.short.contains(c)),
                None => false,
            })
    }
}

/// `git` 이 받은 명령을 돌리는가.
pub(super) fn git(words: &[Word], more: bool) -> bool {
    let mut at = 0;
    while let Some(o) = super::options::option(&words[at..], &GIT) {
        if o.name == "--exec-path" && o.value.is_some() {
            return true;
        }
        let config = matches!(o.name, "c" | "--config-env");
        if config && !o.value.is_some_and(|(v, _)| plain_config(v)) {
            return true;
        }
        at += o.used;
    }
    let Some((sub, rest)) = words[at..].split_first() else {
        return more;
    };
    let first = rest.iter().find(|w| !w.text.starts_with('-'));
    let unread = first.is_some_and(|w| w.open);
    let first = first.map(|w| w.text.as_str());
    let outside = || rest.iter().any(|w| w.text.starts_with("ext::"));
    sub.open
        || !GIT_SUBS.contains(&sub.text.as_str())
        || (more && GIT_LOOSE.contains(&sub.text.as_str()) && nameless(&sub.text, rest))
        || match sub.text.as_str() {
            "bisect" => unread || first == Some("run") || bisect_view(rest, more),
            "submodule" => unread || first == Some("foreach") || outside(),
            "rebase" => GIT_REBASE.used(rest) || merges(rest, &REBASE),
            "merge" => merges(rest, &MERGE),
            "cherry-pick" | "revert" => merges(rest, &PICK),
            "grep" => GIT_GREP.used(rest),
            "config" => git_config(rest, more),
            "clone" => git_clone(rest, &GIT_CLONE) || outside(),
            "init" => git_clone(rest, &GIT_INIT) || outside(),
            "remote" => outside(),
            "fetch" | "pull" | "push" | "ls-remote" | "archive" | "fetch-pack" | "send-pack" => {
                GIT_PACK.used(rest) || outside() || (sub.text == "pull" && merges(rest, &PULL))
            }
            _ => false,
        }
}

/// 옵션과 그 값만 있나.
fn nameless(sub: &str, words: &[Word]) -> bool {
    let spec = match sub {
        "clone" => &GIT_CLONE,
        "init" => &GIT_INIT,
        "rebase" => &REBASE,
        "merge" => &MERGE,
        "pull" => &PULL,
        "cherry-pick" | "revert" => &PICK,
        _ => return only_options(words),
    };
    Args::read(&full_names(words, spec.long), spec)
        .names
        .is_empty()
}

/// 이름을 받아 보여 주는가.
fn bisect_view(words: &[Word], more: bool) -> bool {
    let Some((verb, rest)) = words.split_first() else {
        return false;
    };
    matches!(verb.text.as_str(), "view" | "visualize")
        && rest.first().map_or(more, |w| !w.text.starts_with('-'))
}

/// git 에 들지 않은 방법으로 합치는가.
fn merges(words: &[Word], spec: &Spec) -> bool {
    let words = full_names(words, spec.long);
    let a = Args::read(&words, spec);
    a.opts
        .iter()
        .filter(|o| matches!(o.name, "s" | "--strategy"))
        .any(|o| !o.value.is_some_and(|(v, _)| STRATEGIES.contains(&v)))
}

/// 다른 프로그램이나, 그것이 든 틀을 받는가.
fn git_clone(words: &[Word], spec: &Spec) -> bool {
    let words = full_names(words, spec.long);
    let a = Args::read(&words, spec);
    a.opts.iter().any(|o| match o.name {
        "u" | "--upload-pack" => true,
        "c" | "--config" => !o.value.is_some_and(|(v, _)| plain_config(v)),
        "--template" => o.value != Some(("", false)),
        _ => false,
    })
}

/// 프로그램을 가리킬 수 있는 설정을 적는가.
fn git_config(words: &[Word], more: bool) -> bool {
    let words = full_names(words, &[GIT_CONFIG.long, GIT_CONFIG_ACTS].concat());
    let a = Args::read(&words, &GIT_CONFIG);
    let reads = |n: &str| {
        n.starts_with("--get") || n.starts_with("--unset") || matches!(n, "-l" | "--list")
    };
    if a.opts.iter().any(|o| reads(o.name)) {
        return false;
    }
    let names = match a.names.first() {
        Some(&("get" | "list" | "unset" | "edit" | "remove-section")) => return false,
        Some(&"rename-section") => return true,
        Some(&"set") => &a.names[1..],
        _ => &a.names[..],
    };
    if a.has(&["--rename-section"]) {
        return true;
    }
    match names {
        [] => more,
        [key] => more && !plain_config(key),
        [key, value, ..] => !plain_config(&format!("{key}={value}")),
    }
}

fn plain_config(set: &str) -> bool {
    let (key, value) = set.split_once('=').unwrap_or((set, ""));
    let key = key.to_ascii_lowercase();
    (key == "core.pager" && matches!(value, "cat" | ""))
        || GIT_PLAIN_CONFIG.iter().any(|k| match k.strip_suffix('.') {
            Some(_) => key.starts_with(k),
            None => key == *k,
        })
}

/// 셸이 채우는 자리를 [`FILLED`] 하나로 바꾼 글.
fn filled(text: &str, open: bool) -> String {
    if !open {
        return text.to_owned();
    }
    let c: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(&x) = c.get(at) {
        // 닫히지 않으면 끝까지 셸이 채우는 자리로 본다.
        let closed = |open, close| Some(closes(&c, at + 1, open, close).unwrap_or(c.len()));
        let end = match (x, c.get(at + 1)) {
            ('$', Some('(')) => closed('(', ')'),
            ('$', Some('{')) => closed('{', '}'),
            ('`', _) => c[at + 1..]
                .iter()
                .position(|x| *x == '`')
                .map(|n| at + n + 2),
            ('$', Some(n)) if n.is_ascii_alphanumeric() || *n == '_' => {
                let name = c[at + 1..]
                    .iter()
                    .take_while(|x| x.is_ascii_alphanumeric() || **x == '_');
                Some(at + 1 + name.count())
            }
            _ => None,
        };
        out.push(if end.is_some() { FILLED } else { x });
        at = end.unwrap_or(at + 1);
    }
    out
}

/// `at` 에서 열린 괄호가 닫힌 다음 자리.
fn closes(c: &[char], at: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    for (n, x) in c[at..].iter().enumerate() {
        if *x == open {
            depth += 1;
        } else if *x == close {
            depth -= 1;
            if depth == 0 {
                return Some(at + n + 1);
            }
        }
    }
    None
}

fn is_filled(text: &str) -> bool {
    text.trim().chars().all(|c| c == FILLED) && text.contains(FILLED)
}

/// 값을 붙여서 받는 awk 의 짧은 옵션. `W` 만 다음 낱말도 받는다.
const AWK_GLUED: &str = "dDLopW";

/// `-W 이름` 을 `--이름` 으로 바꾸고, 그 밖의 [`AWK_GLUED`] 에 붙은 값은 뗀다.
fn awk_names(words: &[Word]) -> Vec<Word> {
    let mut out = Vec::with_capacity(words.len());
    let mut rest = words.iter();
    while let Some(w) = rest.next() {
        if w.text == "--" {
            out.push(w.clone());
            break;
        }
        let mut word = w.clone();
        match glued(w, &AWK, AWK_GLUED) {
            Some(('W', _, "")) => {
                if let Some(name) = rest.next() {
                    word = name.clone();
                    word.text.insert_str(0, "--");
                }
            }
            Some(('W', _, name)) => word.text = format!("--{name}"),
            Some((_, at, _)) => word.text.truncate(at + 1),
            None => {}
        }
        out.push(word);
    }
    out.extend(rest.cloned());
    out
}

fn awk(words: &[Word]) -> bool {
    let words = &full_names(&awk_names(words), AWK.long);
    let a = Args::read(words, &AWK);
    // 스크립트나 확장이 파일에 있다.
    if a.has(&[
        "f",
        "E",
        "i",
        "l",
        "--file",
        "--exec",
        "--include",
        "--load",
    ]) {
        return true;
    }
    let given: Vec<_> = a
        .opts
        .iter()
        .filter(|o| matches!(o.name, "e" | "--source"))
        .filter_map(|o| o.value)
        .collect();
    if !given.is_empty() {
        return given.iter().any(|(t, open)| awk_runs(&filled(t, *open)));
    }
    let Some(script) = a.names.first() else {
        return false;
    };
    let open = words.iter().any(|w| w.open && w.text == *script);
    awk_runs(&filled(script, open))
}

/// awk 글이 명령을 돌리는가. 글자열과 정규식 안은 보지 않는다.
fn awk_runs(text: &str) -> bool {
    if is_filled(text) || text.contains("/inet") {
        return true;
    }
    let c: Vec<char> = text.chars().collect();
    let mut at = 0;
    let mut before = '\n';
    while let Some(&x) = c.get(at) {
        let regex = x == '/' && "\n(,{};!~&|".contains(before);
        if x == '"' || regex {
            let Some(end) = past(&c, at + 1, x) else {
                return true;
            };
            at = end;
            before = x;
            continue;
        }
        match x {
            // 다음 줄로 이어진다.
            '\\' if c.get(at + 1) == Some(&'\n') => {
                at += 2;
                continue;
            }
            '#' => {
                at += c[at..].iter().take_while(|x| **x != '\n').count();
                continue;
            }
            '|' if c.get(at + 1) == Some(&'|') => at += 1,
            // 이름을 값으로 부르거나 확장을 싣는 것도 돌리는 것으로 본다.
            '|' | '@' => return true,
            _ if x.is_ascii_alphabetic() || x == '_' => {
                let name = c[at..]
                    .iter()
                    .take_while(|x| x.is_ascii_alphanumeric() || **x == '_');
                let end = at + name.count();
                let word: String = c[at..end].iter().collect();
                let mut next = end;
                while c.get(next).is_some_and(|x| x.is_whitespace())
                    || c[next..].starts_with(&['\\', '\n'])
                {
                    next += 1;
                }
                if word == "system" && c.get(next) == Some(&'(') {
                    return true;
                }
                at = end;
                // `return /x/` 뒤만 정규식이다.
                before = if word == "return" { '\n' } else { 'a' };
                continue;
            }
            _ => {}
        }
        if x == '\n' || !x.is_whitespace() {
            before = x;
        }
        at += 1;
    }
    false
}

/// `\\` 를 건너뛰며 찾은 `end` 의 다음 자리.
fn past(c: &[char], mut at: usize, end: char) -> Option<usize> {
    while let Some(&x) = c.get(at) {
        match x {
            '\\' => at += 2,
            _ if x == end => return Some(at + 1),
            _ => at += 1,
        }
    }
    None
}

fn sed(words: &[Word]) -> bool {
    // `-i` 에 붙은 글자는 옵션이 아니라 사본의 이름이다.
    let in_place = words.iter().any(|w| w.text == "-i");
    let words: Vec<Word> = words
        .iter()
        .filter(|w| !w.text.starts_with("-i"))
        .cloned()
        .collect();
    let words = full_names(&words, SED.long);
    let a = Args::read(&words, &SED);
    if a.has(&["f", "--file"]) {
        return true;
    }
    let given: Vec<_> = a
        .opts
        .iter()
        .filter(|o| matches!(o.name, "e" | "--expression"))
        .filter_map(|o| o.value)
        .collect();
    if !given.is_empty() {
        return given.iter().any(|(t, open)| sed_runs(&filled(t, *open)));
    }
    // 맥의 `-i ''` 는 사본의 이름을 따로 받는다.
    let own = |n: &&&str| !(in_place && (n.is_empty() || n.starts_with('.')));
    let Some(script) = a.names.iter().find(own) else {
        return false;
    };
    let open = words.iter().any(|w| w.open && w.text == *script);
    sed_runs(&filled(script, open))
}

/// sed 글이 명령을 돌리는가(`e` 명령과 `s` 의 `e`).
fn sed_runs(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    sed_reads(&c) != Some(false)
}

/// 끝까지 읽지 못하면 `None`.
fn sed_reads(c: &[char]) -> Option<bool> {
    let to = |at: usize, ends: &str| {
        at + c[at.min(c.len())..]
            .iter()
            .take_while(|x| !ends.contains(**x))
            .count()
    };
    let mut at = 0;
    loop {
        while c
            .get(at)
            .is_some_and(|x| x.is_whitespace() || ";{}".contains(*x))
        {
            at += 1;
        }
        let start = at;
        // 주소.
        loop {
            match c.get(at) {
                Some('/') => at = past(c, at + 1, '/')?,
                Some('\\') => at = past(c, at + 2, *c.get(at + 1)?)?,
                Some('I' | 'M') if at > start => at += 1,
                Some(x)
                    if x.is_ascii_digit()
                        || x.is_whitespace()
                        || "$,+~!".contains(*x)
                        || *x == FILLED =>
                {
                    at += 1;
                }
                _ => break,
            }
        }
        let Some(&x) = c.get(at) else {
            return (at == start).then_some(false);
        };
        at += 1;
        match x {
            '{' | '}' => {}
            'e' => return Some(true),
            's' | 'y' => {
                let mark = *c.get(at)?;
                at = past(c, past(c, at + 1, mark)?, mark)?;
                while let Some(f) = c
                    .get(at)
                    .filter(|f| f.is_ascii_digit() || "gpiImMew".contains(**f))
                {
                    match f {
                        'e' => return Some(true),
                        'w' => at = to(at, "\n"),
                        _ => at += 1,
                    }
                }
            }
            'a' | 'i' | 'c' => {
                at = to(at, "\n");
                // `\\` 가 홀수일 때만 다음 줄로 이어진다.
                while at < c.len()
                    && c[..at].iter().rev().take_while(|x| **x == '\\').count() % 2 == 1
                {
                    at = to(at + 1, "\n");
                }
            }
            'r' | 'R' | 'w' | 'W' | '#' => at = to(at, "\n"),
            // 이름은 빈칸에서 끝나고, 그 뒤에 다음 명령이 올 수 있다.
            ':' | 'b' | 't' | 'T' => {
                while matches!(c.get(at), Some(' ' | '\t')) {
                    at += 1;
                }
                at = to(at, " \t\r\n;}");
            }
            'l' | 'L' | 'q' | 'Q' => at = to(at, "\n;}"),
            'd' | 'D' | 'g' | 'G' | 'h' | 'H' | 'n' | 'N' | 'p' | 'P' | 'x' | 'z' | '=' | 'F' => {}
            _ => return None,
        }
    }
}

/// tar 가 다른 기기에서 읽거나 적는 묶음(`이름:경로`)을 받는가.
pub(super) fn tar_remote(words: &[Word]) -> bool {
    const TAR: Spec = Spec {
        short: "fbCgHKLNTVXIF",
        long: &["--file", "--directory"],
        switches: ("", &[]),
    };
    let words = full_names(words, TAR.long);
    if words.iter().any(|w| w.text == "--force-local") {
        return false;
    }
    let away = |v: &str| {
        v.split_once(':')
            .is_some_and(|(host, _)| !host.is_empty() && !host.contains('/'))
    };
    // 옛 꼴은 첫 낱말의 글자 차례대로 값이 뒤에 온다.
    let old = words.first().filter(|w| !w.text.starts_with('-'));
    let old = old.and_then(|w| {
        let valued = w.text.chars().filter(|c| TAR.short.contains(*c));
        words
            .get(1 + valued.take_while(|c| *c != 'f').count())
            .filter(|_| w.text.contains('f'))
    });
    let a = Args::read(&words, &TAR);
    let files = a.opts.iter().filter(|o| matches!(o.name, "f" | "--file"));
    files.filter_map(|o| o.value).any(|(v, _)| away(v)) || old.is_some_and(|w| away(&w.text))
}

/// 이 환경 변수의 값이 돌릴 프로그램이나 그 설정을 가리키는가. `set` 은 `이름=값` 이다.
pub(super) fn names_a_program(set: &str) -> bool {
    #[rustfmt::skip]
    const TOOLS: &[&str] = &[
        "GIT_SSH_COMMAND", "GIT_SSH", "GIT_PAGER", "GIT_EDITOR", "GIT_SEQUENCE_EDITOR", "GIT_EXTERNAL_DIFF",
        "GIT_ASKPASS", "SSH_ASKPASS", "GIT_PROXY_COMMAND", "PAGER", "MANPAGER", "BAT_PAGER", "EDITOR", "VISUAL",
    ];
    #[rustfmt::skip]
    const SETTINGS: &[&str] = &[
        "GIT_EXEC_PATH", "GIT_TEMPLATE_DIR", "BASH_ENV", "ZDOTDIR", "PROMPT_COMMAND", "LESSOPEN", "LESSCLOSE",
        "TAR_OPTIONS", "RIPGREP_CONFIG_PATH", "RSYNC_RSH", "KUBECTL_EXTERNAL_DIFF", "HELM_PLUGINS", "LD_PRELOAD",
        "LD_AUDIT", "LD_LIBRARY_PATH", "AWKPATH", "AWKLIBPATH",
    ];
    let Some((name, value)) = set.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    if TOOLS.contains(&name) {
        return !matches!(value, "" | "cat" | "true" | ":");
    }
    !value.is_empty()
        && (SETTINGS.contains(&name) || name.starts_with("DYLD_") || name.starts_with("GIT_CONFIG"))
        && !(name.starts_with("GIT_CONFIG") && value == "/dev/null")
        && !(name == "GIT_CONFIG_NOSYSTEM")
}
