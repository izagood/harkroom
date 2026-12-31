//! 글이나 파일을 다루는 프로그램이 옵션이나 스크립트로 다른 명령을 돌리는가. 세는 데만 쓴다([`super::needs`]).
//!
//! 읽지 못한 스크립트는 「돌린다」로 센다.
use super::options::{Args, Spec};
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
const GIT_TOOL: Risky = Risky {
    program: "difftool",
    short: "x",
    values: "t",
    long: &["--extcmd"],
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

#[rustfmt::skip]
const GIT: Spec = Spec {
    short: "cC",
    long: &["--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--attr-source"],
    switches: ("pPhv", &[]),
};
/// 프로그램을 가리키지 않는 git 설정. 여기 없으면 다른 명령을 돌릴 수 있는 것으로 본다.
#[rustfmt::skip]
const GIT_PLAIN_CONFIG: &[&str] = &[
    "user.", "author.", "committer.", "color.", "advice.", "column.", "log.", "gc.", "pack.", "fetch.",
    "push.", "pull.", "safe.", "protocol.version", "init.defaultbranch", "commit.gpgsign", "tag.gpgsign",
    "core.quotepath", "core.autocrlf", "core.longpaths", "core.filemode", "core.abbrev", "core.ignorecase",
    "merge.conflictstyle", "rebase.autostash", "submodule.recurse", "diff.renames", "diff.algorithm",
    "http.version", "http.postbuffer", "http.lowspeedlimit", "http.lowspeedtime",
];

#[rustfmt::skip]
const AWK: Spec = Spec {
    short: "FvfeEil",
    long: &["--field-separator", "--assign", "--file", "--source", "--exec", "--include", "--load"],
    switches: ("", &[]),
};
const SED: Spec = Spec {
    short: "efl",
    long: &["--expression", "--file", "--line-length"],
    switches: ("", &[]),
};

pub(super) fn runs_another(base: &str, words: &[Word]) -> bool {
    match base {
        "awk" | "gawk" => awk(words),
        "sed" => sed(words),
        // `-T` 가 둘이면 시험할 명령이 따라온다.
        "zip" if words.iter().any(|w| dashed(w) && w.text.contains("TT")) => true,
        // 옛 꼴은 `-` 없이 첫 낱말에 글자를 모아 적는다.
        "tar"
            if words
                .first()
                .is_some_and(|w| !w.text.starts_with('-') && w.text.contains(['I', 'F'])) =>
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
    let first = first.map(|w| w.text.as_str());
    sub.open
        || match sub.text.as_str() {
            "bisect" => first == Some("run"),
            "submodule" => first == Some("foreach"),
            "filter-branch" => true,
            "rebase" => GIT_REBASE.used(rest),
            "difftool" => GIT_TOOL.used(rest),
            "grep" => GIT_GREP.used(rest),
            "fetch" | "pull" | "clone" | "push" | "ls-remote" | "archive" | "fetch-pack"
            | "send-pack" => {
                GIT_PACK.used(rest) || rest.iter().any(|w| w.text.starts_with("ext::"))
            }
            _ => false,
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

fn awk(words: &[Word]) -> bool {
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
                let next = c[end..].iter().find(|x| !x.is_whitespace());
                if word == "system" && next == Some(&'(') {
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
                while at < c.len() && c[..at].ends_with(&['\\']) {
                    at = to(at + 1, "\n");
                }
            }
            'r' | 'R' | 'w' | 'W' | '#' => at = to(at, "\n"),
            ':' | 'b' | 't' | 'T' | 'l' | 'L' | 'q' | 'Q' => at = to(at, "\n;}"),
            'd' | 'D' | 'g' | 'G' | 'h' | 'H' | 'n' | 'N' | 'p' | 'P' | 'x' | 'z' | '=' | 'F' => {}
            _ => return None,
        }
    }
}
