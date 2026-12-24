//! 셸 한 줄 읽기와 승인 정책 표 — 하네스의 다리가 넘긴 줄 **전체**를 읽는다(조각 따로가 아님).
//!
//! 정책 표(판정기가 따르는 줄):
//!
//! | 줄 | 정책 |
//! |---|---|
//! | 못 읽은 줄 | 1회·이번 턴까지만. 7일은 두지 않는다 |
//! | 파일의 코드를 실행하는 명령(목록) | 7일 승인은 정확 꼴만 둔다. 앞부분 꼴은 받지 않는다 |
//! | 파일의 코드를 실행하는 명령(목록 밖) | 1회·이번 턴까지만 |
//! | 다른 명령을 감싸는 프로그램(`tool_rules` 의 목록) | 1회·이번 턴까지만 |
//! | 첫 조각이 승인됐고 뒤 조각이 모두 보기 목록 | 전체를 연다 |
//! | 일찍 끝나는 보기 조각(`head`·`grep -q`·`-m`·`jq`) | 첫 조각이 「읽기만」일 때만 |
//! | 「읽기만」 라벨 | 승인을 대신하지 않는다. 카드 없이 여는 데 쓰려면 목록을 따로 만들고 보안 검토를 다시 받는다 |
//! | 머지·push 직접 실행 | 래퍼로만 한다. 승인으로 열지 않는다(하네스와 무관) |
//!
//! 하나라도 어긋나면 거절이 아니라 지금처럼 검문이나 카드로 간다. 목록을 넓히는 변경은 보안
//! 검토를 받는다.

use crate::readonly_command::{Os, is_readonly, jq_filter_ok, words};
use crate::tool_rules::{INTERPRETER_VERSIONED, INTERPRETERS, check_gh, check_git_push};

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

/// 파일의 코드를 실행하지만 7일을 두지 않는 프로그램. 다른 명령을 감싸는 프로그램은
/// `tool_rules` 의 목록을 같이 쓴다(아래 `wraps`).
const ONCE_PROGRAMS: &[&str] = &[
    "npm", "pnpm", "yarn", "cargo", "go", "pip", "pip3", "uv", "pipx", "brew", ".", "source",
    "gmake", "task", "rake", "bundle", "poetry", "pipenv", "pdm", "hatch", "tox", "nox", "pytest",
    "tsx", "ts-node", "gradlew", "mvnw", "corepack",
];

fn base(word: &str) -> String {
    word.rsplit('/').next().unwrap_or("").to_lowercase()
}

/// 다른 명령을 감싸거나 파일을 실행하는 프로그램(`tool_rules` 가 승인 규칙에서 거절하는 것과 같은 목록).
fn wraps(head: &str) -> bool {
    INTERPRETERS.contains(&head) || INTERPRETER_VERSIONED.is_match(head)
}

fn direct_merge_or_push(argv: &[String]) -> bool {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let any = |part: &str| words[1..].iter().any(|w| w.to_lowercase().contains(part));
    match base(words[0]).as_str() {
        "git" => {
            words[1..]
                .iter()
                .any(|w| matches!(*w, "push" | "send-pack"))
                || check_git_push(&words, true).is_some()
        }
        "gh" => {
            let verdict = check_gh(&words, false);
            verdict == Some("merge_bypass")
                || any("graphql")
                || (verdict.is_some() && (any("git/") || any("contents/")))
        }
        _ => false,
    }
}

/// 머지·push 를 직접 하는 조각인가. 감싸는 프로그램 뒤에 놓인 것도 본다.
fn is_merge_or_push(argv: &[String]) -> bool {
    let Some(first) = argv.first() else {
        return false;
    };
    direct_merge_or_push(argv)
        || (wraps(&base(first)) && (1..argv.len()).any(|i| direct_merge_or_push(&argv[i..])))
}

fn longest_for(argv: &[String]) -> Longest {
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
    // 설정을 줄에서 바꾸는 git 은 하위 명령의 뜻을 믿을 수 없다.
    if prog == "git"
        && rest
            .iter()
            .any(|a| a == "-c" || a.starts_with("--config-env"))
    {
        return Longest::OnceOrTurn;
    }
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
    if fetches || ONCE_PROGRAMS.contains(&prog) {
        return Longest::OnceOrTurn;
    }
    Longest::SevenDays
}

/// 줄 전체를 읽는다. 못 읽으면 `None` — 그 줄은 1회·이번 턴까지만이다.
pub fn read_line(line: &str, os: Os) -> Option<Line> {
    let segments = split(line)?;
    let first = &segments[0];
    let first_readonly = is_readonly(first, os);
    let (argv, _) = words(first)?;
    let mut longest = longest_for(&argv);
    let mut tail_is_view = true;
    for seg in &segments[1..] {
        match view_segment(seg, os) {
            // 일찍 끝나는 조각은 첫 조각이 「읽기만」일 때만.
            Some(early) if !early || first_readonly => {}
            _ => tail_is_view = false,
        }
        // 뒤 조각에 숨은 머지·push 도 래퍼로만이다.
        if words(seg).is_some_and(|(w, _)| is_merge_or_push(&w)) {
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

/// 줄에 둘 수 있는 가장 긴 승인. 못 읽은 줄은 1회·이번 턴까지만이다.
pub fn longest_approval(line: &str, os: Os) -> Longest {
    read_line(line, os).map_or(Longest::OnceOrTurn, |l| l.longest)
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
    fn 못_읽은_줄은_1회_이번_턴까지만() {
        for line in [
            "make test && git push",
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

    #[test]
    fn 읽기만_라벨은_전체를_여는_조건이_아니다() {
        // 「읽기만」은 일찍 끝나는 조각을 붙여도 되는지만 가른다 — 줄 하나짜리는 열지 않는다.
        let l = read_line("kubectl get pods", Os::Mac).unwrap();
        assert!(l.first_readonly);
        assert!(!l.opens_with_first_approval());
    }
}
