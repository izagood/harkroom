//! 「읽기만」 명령 판정 — 명령 한 조각이 목록(`readonly_commands.json`)에 든 꼴인지 본다.
//!
//! 정책: 「읽기만」 라벨은 승인을 대신하지 않는다. 카드 없이 여는 데 쓰려면 목록을 따로 만들고
//! 보안 검토를 다시 받는다. 이 라벨은 이미 승인된 명령 뒤에 줄여 보기만 하는 조각을 붙여도
//! 되는지 가리는 데에만 쓴다.
//!
//! 규칙: 목록 밖은 전부 「읽기만 아님」이다. 옵션은 글자 그대로 맞춘다(줄인 긴 옵션은 닫음).
//! 띄어 쓴 값이 `-` 로 시작하면 닫는다(`num` 만 예외). 경로로 적은 명령·앞붙은 환경 변수·
//! 못 읽은 셸 문법은 닫는다. 목록을 넓히는 변경은 보안 검토를 받는다.

use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// 명령이 도는 기기의 OS — 목록의 `os` 칸과 맞춘다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Linux,
}

struct Sub {
    opts: BTreeMap<String, Option<String>>,
    pos: String,
    min: usize,
    max: usize,
    os: String,
    need: Vec<String>,
}

struct Table {
    kinds: BTreeMap<String, Regex>,
    kres: Vec<String>,
    jq_words: Vec<String>,
    secret: Vec<Regex>,
    find_tests: Vec<String>,
    find_flags: Vec<String>,
    globals: BTreeMap<String, BTreeMap<String, Option<String>>>,
    programs: BTreeMap<String, BTreeMap<String, Sub>>,
}

const DATA: &str = include_str!("readonly_commands.json");
/// 정규식 crate 가 못 읽는 꼴(앞보기)이라 손으로 보는 종류.
const HAND_KINDS: &[&str] = &[
    "url", "ghapi", "chart", "jqf", "path", "rev", "kres", "gitfmt",
];
const EQUALS_ONLY: &[(&str, &str)] = &[("git", "--pretty"), ("kubectl", "--watch")];
const HARKROOM_HOME: &str = r"(^|/)\.harkroom[^/]*(/|$)";

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn opt_map(v: &Value) -> BTreeMap<String, Option<String>> {
    v.as_object()
        .map(|o| {
            o.iter()
                .map(|(k, x)| (k.clone(), x.as_str().map(str::to_owned)))
                .collect()
        })
        .unwrap_or_default()
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let d: Value = serde_json::from_str(DATA).expect("readonly_commands.json");
        let mut kinds = BTreeMap::new();
        for (k, v) in d["valueKinds"].as_object().expect("valueKinds") {
            if HAND_KINDS.contains(&k.as_str()) {
                continue;
            }
            let re = Regex::new(&format!("^(?:{})$", v.as_str().expect("kind")))
                .expect("valueKinds regex");
            kinds.insert(k.clone(), re);
        }
        let secret = strs(&d["secretPaths"])
            .iter()
            .map(|s| {
                // 앞보기가 든 한 줄은 손으로 본다(아래 `secret_path`).
                let s = if s.contains("(?!") {
                    HARKROOM_HOME
                } else {
                    s.as_str()
                };
                Regex::new(s).expect("secretPaths regex")
            })
            .collect();
        let mut programs = BTreeMap::new();
        for (p, subs) in d["programs"].as_object().expect("programs") {
            let mut m = BTreeMap::new();
            for (s, v) in subs.as_object().expect("subs") {
                m.insert(
                    s.clone(),
                    Sub {
                        opts: opt_map(&v["opts"]),
                        pos: v["pos"].as_str().unwrap_or("").to_owned(),
                        min: v["min"].as_u64().unwrap_or(0) as usize,
                        max: v["max"].as_u64().unwrap_or(0) as usize,
                        os: v["os"].as_str().unwrap_or("").to_owned(),
                        need: strs(&v["need"]),
                    },
                );
            }
            programs.insert(p.clone(), m);
        }
        Table {
            kinds,
            kres: strs(&d["kubectlResources"]),
            jq_words: strs(&d["jqWords"]),
            secret,
            find_tests: strs(&d["findTests"]),
            find_flags: strs(&d["findFlags"]),
            globals: d["globals"]
                .as_object()
                .expect("globals")
                .iter()
                .map(|(k, v)| (k.clone(), opt_map(v)))
                .collect(),
            programs,
        }
    })
}

/// 셸 낱말로 가른다. 읽지 못하는 문법(변수·치환·묶기·리다이렉션·이음)은 `None`.
/// 맨 끝의 `2>&1`·`2>/dev/null` 만 받는다. 둘째 값은 `\(`·`\)`·`\!` 를 썼는지다.
pub(crate) fn words(cmd: &str) -> Option<(Vec<String>, bool)> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut esc = false;
    // 지금 낱말에 따옴표나 `\\` 로 적은 글자가 있다 — `"2"` 의 `2` 는 `2>` 의 숫자가 아니다.
    let mut quoted = false;
    let mut it = cmd.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                    quoted = false;
                }
            }
            '\'' => {
                has = true;
                quoted = true;
                loop {
                    match it.next()? {
                        '\'' => break,
                        x => cur.push(x),
                    }
                }
            }
            '"' => {
                has = true;
                quoted = true;
                loop {
                    match it.next()? {
                        '"' => break,
                        '$' | '`' | '\\' | '!' => return None,
                        x => cur.push(x),
                    }
                }
            }
            '\\' => {
                let n = it.next()?;
                let lone = !has && it.peek().is_none_or(|x| *x == ' ');
                if !lone || !matches!(n, '(' | ')' | '!') {
                    return None;
                }
                esc = true;
                has = true;
                quoted = true;
                cur.push(n);
            }
            // 셸이 바꿔 읽는 꼴: 낱말 앞의 `~`·`=`, `:`·`=` 바로 뒤의 `~`.
            '~' | '=' if cur.is_empty() => return None,
            '~' if cur.ends_with([':', '=']) => return None,
            'A'..='Z' | 'a'..='z' | '0'..='9' => {
                has = true;
                cur.push(c);
            }
            '.' | '_' | ':' | '/' | '@' | ',' | '=' | '+' | '%' | '~' | '^' | '-' => {
                has = true;
                cur.push(c);
            }
            '>' | '&' => {
                // 끝의 `2>&1`·`2>/dev/null` 만: 지금 낱말이 `2` 이고 뒤가 정확히 그 꼴일 때.
                if cur != "2" || quoted || c != '>' {
                    return None;
                }
                let rest: String = it.by_ref().collect();
                // 빈칸과 탭만 뗀다 — 그 밖의 공백 글자는 셸에게 인자다.
                let rest = rest.trim_end_matches([' ', '\t']);
                if rest != "&1" && rest != "/dev/null" {
                    return None;
                }
                cur.clear();
                has = false;
            }
            _ => return None,
        }
    }
    if has {
        out.push(cur);
    }
    Some((out, esc))
}

fn secret_path(t: &Table, p: &str) -> bool {
    t.secret.iter().any(|re| {
        if re.as_str() == HARKROOM_HOME {
            re.find(p)
                .is_some_and(|m| !p[m.end()..].contains("workspaces/"))
        } else {
            re.is_match(p)
        }
    })
}

fn path_ok(t: &Table, p: &str) -> bool {
    !p.is_empty() && !p.starts_with('-') && !p.starts_with('~') && !secret_path(t, p)
}

fn charset(s: &str, extra: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn url_ok(s: &str) -> bool {
    let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    else {
        return false;
    };
    let cut = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(cut);
    let (name, port) = match host.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (host, None),
    };
    if name.starts_with('-') || !charset(name, ".-") {
        return false;
    }
    if port.is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return false;
    }
    !tail
        .chars()
        .any(|c| c.is_whitespace() || "{}[]@".contains(c))
}

fn ghapi_ok(s: &str) -> bool {
    let b = s.strip_prefix('/').unwrap_or(s);
    !b.starts_with("graphql")
        && !s.contains("://")
        && b.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && charset(b, "_./?=&%+:-")
}

fn rev_ok(t: &Table, s: &str) -> bool {
    if s.starts_with('-') || !charset(s, "._/@^~:-") {
        return false;
    }
    // `<커밋>:<경로>` 의 경로 쪽과 맨 경로 둘 다 비밀 경로 규칙을 지난다.
    s.split(':')
        .all(|part| part.is_empty() || !secret_path(t, part))
}

fn kres_ok(t: &Table, s: &str, first: bool) -> bool {
    let name = &t.kinds["name"];
    let one = |item: &str| match item.split_once('/') {
        Some((r, n)) => t.kres.iter().any(|k| k == r) && name.is_match(n),
        None => t.kres.iter().any(|k| k == item),
    };
    if first || s.contains('/') || s.contains(',') {
        s.split(',').all(one)
    } else {
        name.is_match(s)
    }
}

fn gitfmt_ok(s: &str) -> bool {
    !s.starts_with('-') && !s.contains("%G") && charset(s, "%: ._,/()[]<>|=-")
}

/// jq 걸러내기 식: 낱말은 목록의 것만, `.이름` 은 칸. 변수·주석·역슬래시·형식은 닫는다.
pub(crate) fn jq_filter_ok(s: &str) -> bool {
    jq_ok(table(), s)
}

fn jq_ok(t: &Table, s: &str) -> bool {
    if s.is_empty() || s.starts_with('-') {
        return false;
    }
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        let x = c[i];
        if x == '"' {
            i += 1;
            loop {
                match c.get(i) {
                    None | Some('\\') => return false,
                    Some('"') => break,
                    _ => i += 1,
                }
            }
            i += 1;
        } else if x.is_ascii_alphabetic() || x == '_' {
            let st = i;
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let w: String = c[st..i].iter().collect();
            let field = st > 0 && c[st - 1] == '.';
            if !field && !t.jq_words.contains(&w) {
                return false;
            }
        } else if x.is_ascii_digit() || " .[]|,():=<>!+*/%?-".contains(x) {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

fn value_ok(t: &Table, kind: &str, v: &str) -> bool {
    match kind {
        "url" => url_ok(v),
        "ghapi" => ghapi_ok(v),
        "chart" => !v.contains("://") && charset(v, "./_-"),
        "jqf" => jq_ok(t, v),
        "path" => path_ok(t, v),
        "rev" => rev_ok(t, v),
        "gitfmt" => gitfmt_ok(v),
        _ => t.kinds.get(kind).is_some_and(|re| re.is_match(v)),
    }
}

fn find_ok(t: &Table, pos: &[String]) -> bool {
    let mut i = 0;
    while i < pos.len() && !pos[i].starts_with('-') && !matches!(pos[i].as_str(), "(" | ")" | "!") {
        if !path_ok(t, &pos[i]) {
            return false;
        }
        i += 1;
    }
    if i == 0 {
        return false;
    }
    while i < pos.len() {
        let a = &pos[i];
        if t.find_flags.contains(a) {
            i += 1;
        } else if t.find_tests.contains(a) {
            match pos.get(i + 1) {
                Some(v) if !v.starts_with('-') && !secret_path(t, v) => i += 2,
                _ => return false,
            }
        } else {
            return false;
        }
    }
    true
}

/// 명령 한 조각이 「읽기만」 목록에 든 꼴이면 `true`. 못 읽으면 `false`(닫힘).
pub fn is_readonly(cmd: &str, os: Os) -> bool {
    let t = table();
    let Some((argv, esc)) = words(cmd) else {
        return false;
    };
    let Some(prog) = argv.first() else {
        return false;
    };
    let key = if prog == "top" && os == Os::Linux {
        "top "
    } else {
        prog.as_str()
    };
    let Some(subs) = t.programs.get(key) else {
        return false;
    };
    if esc && prog != "find" {
        return false;
    }
    if prog == "sed" {
        // 한 순서만: `sed -n <숫자[,숫자|$]p> <파일…>`. 첫 인자가 스크립트로 읽히는 꼴을 닫는다.
        let [n, script, files @ ..] = &argv[1..] else {
            return false;
        };
        return n == "-n"
            && t.kinds["sedp"].is_match(script)
            && (1..=5).contains(&files.len())
            && files.iter().all(|f| path_ok(t, f));
    }
    let empty = BTreeMap::new();
    let globals = t.globals.get(prog.as_str()).unwrap_or(&empty);
    let mut i = 1;
    // 하위 명령 앞의 전역 옵션.
    while i < argv.len() && argv[i].starts_with('-') && !subs.contains_key("") {
        let (name, inline) = match argv[i].split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (argv[i].as_str(), None),
        };
        match globals.get(name) {
            Some(None) if inline.is_none() => i += 1,
            Some(Some(kind)) => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        match argv.get(i) {
                            Some(v) if !v.starts_with('-') => v.as_str(),
                            _ => return false,
                        }
                    }
                };
                if !value_ok(t, kind, v) {
                    return false;
                }
                i += 1;
            }
            _ => return false,
        }
    }
    let sub = if let Some(s) = subs.get("") {
        s
    } else {
        let two = argv
            .get(i)
            .zip(argv.get(i + 1))
            .map(|(a, b)| format!("{a} {b}"));
        if let Some(s) = two.as_ref().and_then(|k| subs.get(k)) {
            i += 2;
            s
        } else if let Some(s) = argv.get(i).and_then(|k| subs.get(k)) {
            i += 1;
            s
        } else {
            return false;
        }
    };
    if !(sub.os == "both" || (sub.os == "mac") == (os == Os::Mac)) {
        return false;
    }
    let lookup = |name: &str| -> Option<&Option<String>> {
        sub.opts.get(name).or_else(|| {
            if prog == "git" {
                None
            } else {
                globals.get(name)
            }
        })
    };
    let mut pos: Vec<&String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let find = sub.pos == "FIND";
    let mut only_pos = find;
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if only_pos || !a.starts_with('-') || a == "-" {
            if a == "-" {
                return false;
            }
            pos.push(a);
            continue;
        }
        if a == "--" {
            only_pos = true;
            continue;
        }
        // 값을 받는 옵션 하나를 처리한다: 붙은 값 또는 다음 낱말.
        let take = |seen: &mut Vec<String>,
                    name: &str,
                    kind: &str,
                    attached: Option<&str>,
                    i: &mut usize|
         -> bool {
            let v = match attached {
                Some(v) => v,
                None => match argv.get(*i) {
                    Some(v) if !v.starts_with('-') || (kind == "num" && value_ok(t, kind, v)) => {
                        *i += 1;
                        v.as_str()
                    }
                    _ => return false,
                },
            };
            seen.push(name.to_owned());
            value_ok(t, kind, v)
        };
        if a.starts_with("--") {
            let (name, inline) = match a.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (a.as_str(), None),
            };
            // 띄어 쓴 값을 안 받는 옵션: 붙인 값(`=`)만 받는다.
            if inline.is_none() && EQUALS_ONLY.contains(&(prog.as_str(), name)) {
                return false;
            }
            match lookup(name) {
                Some(None) if inline.is_none() => seen.push(name.to_owned()),
                Some(Some(kind)) => {
                    if !take(&mut seen, name, kind, inline, &mut i) {
                        return false;
                    }
                }
                _ => return false,
            }
            continue;
        }
        if let Some(k) = lookup(a) {
            match k {
                None => seen.push(a.clone()),
                Some(kind) => {
                    if !take(&mut seen, a, kind, None, &mut i) {
                        return false;
                    }
                }
            }
            continue;
        }
        if a[1..].chars().all(|c| c.is_ascii_digit()) && sub.opts.contains_key("-N") {
            continue;
        }
        // 짧은 옵션 묶음: 글자마다 목록에 있어야 하고, 값을 받는 글자는 나머지를 값으로 쓴다.
        let cs: Vec<char> = a.chars().collect();
        let mut j = 1;
        while j < cs.len() {
            let name = format!("-{}", cs[j]);
            match lookup(&name) {
                Some(None) => {
                    seen.push(name);
                    j += 1;
                }
                Some(Some(kind)) => {
                    let rest: String = cs[j + 1..].iter().collect();
                    let att = if rest.is_empty() {
                        None
                    } else {
                        Some(rest.as_str())
                    };
                    if !take(&mut seen, &name, kind, att, &mut i) {
                        return false;
                    }
                    break;
                }
                None => return false,
            }
        }
    }
    if !sub.need.iter().all(|n| seen.contains(n)) {
        return false;
    }
    if find {
        let owned: Vec<String> = pos.iter().map(|s| (*s).clone()).collect();
        return find_ok(t, &owned);
    }
    if pos.len() < sub.min || pos.len() > sub.max {
        return false;
    }
    let pattern_given = seen.iter().any(|s| s == "-e" || s == "--files");
    pos.iter().enumerate().all(|(n, p)| match sub.pos.as_str() {
        "kres" => kres_ok(t, p, n == 0),
        "GREP" if n == 0 && !pattern_given => !p.is_empty(),
        "GREP" => path_ok(t, p),
        "JQPOS" if n == 0 => jq_ok(t, p),
        "JQPOS" => path_ok(t, p),
        "AWKPOS" if n == 0 => t.kinds["awkp"].is_match(p),
        "AWKPOS" => path_ok(t, p),
        kind => value_ok(t, kind, p),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(list: &str, want: bool) -> Vec<String> {
        let d: Value = serde_json::from_str(DATA).unwrap();
        let mut bad = Vec::new();
        for c in d["tests"][list].as_array().unwrap() {
            let c = c.as_str().unwrap();
            let (oses, cmd): (&[Os], &str) = if let Some(r) = c.strip_prefix("[mac] ") {
                (&[Os::Mac], r)
            } else if let Some(r) = c.strip_prefix("[linux] ") {
                (&[Os::Linux], r)
            } else {
                (&[Os::Mac, Os::Linux], c)
            };
            for os in oses {
                if is_readonly(cmd, *os) != want {
                    bad.push(format!("{os:?}: {c}"));
                }
            }
        }
        bad
    }

    #[test]
    fn 목록의_통과_예는_모두_읽기만이다() {
        assert_eq!(run("allow", true), Vec::<String>::new());
    }

    #[test]
    fn 원본_목록과_맞춘_꼴은_읽기만이_아니다() {
        for cmd in [
            "sed 'w out.txt' in.txt",
            "sed wout.txt in.txt",
            "sed 'w out.txt' -n 1p in.txt",
            "sed 1p in.txt",
            "sed in.txt -n 1p",
            "sed -n 1p",
            "=ls",
            "ls =x",
            "ls a:~/x",
            "ls --color=~/x",
            "git show --pretty HEAD:.env",
            "kubectl rollout status deploy/web --watch false",
        ] {
            for os in [Os::Mac, Os::Linux] {
                assert!(!is_readonly(cmd, os), "{cmd}");
            }
        }
        assert!(is_readonly("sed -n '1,5p' in.txt", Os::Mac));
        assert!(is_readonly("git log HEAD~1", Os::Mac));
    }

    #[test]
    fn 목록의_막힘_예는_모두_읽기만이_아니다() {
        assert_eq!(run("deny", false), Vec::<String>::new());
    }
}
