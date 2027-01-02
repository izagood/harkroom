//! `gh` 의 읽기 명령을 **정한 종류로만** 읽고, `gh` 에 줄 인자를 새로 조립한다. 받은 글자를 그대로 넘기지 않는다.
//!
//! | 받는 명령 | 비고 |
//! |---|---|
//! | `pr view`·`pr diff`·`pr checks`·`pr list` | `--json` 은 [`PR_FIELDS`] 등 정한 칸만 |
//! | `issue view`·`issue list` | 같음 |
//! | `run view`·`run list` | 로그는 `--job <id> --log` 로 작업 하나씩 |
//! | `api repos/<owner>/<name>/…` | GET 만, [`api_path`] 에 적힌 자리만 |
//!
//! 저장소는 늘 명령에 적혀 있어야 한다(`-R`·주소·`api` 의 경로). 모르는 명령과 옵션은 거절한다.
//! 실행은 `turn_gh_read.rs` 가 한다.
use crate::merge::is_repo;

/// 목록 한 번에 받는 최대 개수.
const LIMIT_MAX: u64 = 200;
const NUMBER_MAX: u64 = 9_007_199_254_740_991;

pub const PR_FIELDS: &[&str] = &[
    "additions",
    "assignees",
    "author",
    "autoMergeRequest",
    "baseRefName",
    "baseRefOid",
    "body",
    "changedFiles",
    "closed",
    "closedAt",
    "comments",
    "commits",
    "createdAt",
    "deletions",
    "files",
    "headRefName",
    "headRefOid",
    "headRepositoryOwner",
    "id",
    "isCrossRepository",
    "isDraft",
    "labels",
    "latestReviews",
    "maintainerCanModify",
    "mergeCommit",
    "mergeStateStatus",
    "mergeable",
    "mergedAt",
    "mergedBy",
    "milestone",
    "number",
    "reviewDecision",
    "reviewRequests",
    "reviews",
    "state",
    "statusCheckRollup",
    "title",
    "updatedAt",
    "url",
];
pub const ISSUE_FIELDS: &[&str] = &[
    "assignees",
    "author",
    "body",
    "closed",
    "closedAt",
    "comments",
    "createdAt",
    "id",
    "labels",
    "milestone",
    "number",
    "state",
    "stateReason",
    "title",
    "updatedAt",
    "url",
];
const CHECK_FIELDS: &[&str] = &[
    "bucket",
    "completedAt",
    "description",
    "event",
    "link",
    "name",
    "startedAt",
    "state",
    "workflow",
];
const RUN_FIELDS: &[&str] = &[
    "attempt",
    "conclusion",
    "createdAt",
    "databaseId",
    "displayTitle",
    "event",
    "headBranch",
    "headSha",
    "name",
    "number",
    "startedAt",
    "status",
    "updatedAt",
    "url",
    "workflowDatabaseId",
    "workflowName",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thing {
    Pr,
    Issue,
}

/// 답을 다루는 법.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// JSON 을 읽어 정리한 뒤 다시 적는다.
    Json,
    /// 정한 칸을 JSON 으로 받아 사람이 읽는 글로 적는다.
    View { comments: bool },
    /// 글 그대로. 길면 앞부분만.
    Text,
    /// 글 그대로. 길면 **끝부분**만(로그).
    Log,
    /// 글 그대로이고, 0 이 아닌 종료 코드도 답이다(`pr checks`).
    Checks,
}

/// 읽기 하나. `args` 는 여기서 조립한 것이고 저장소가 이미 들어 있다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    /// 소문자 `owner/name`.
    pub repo: String,
    /// 기록에 남길 이름(`pr.view` 등).
    pub kind: &'static str,
    /// PR·이슈 하나를 읽을 때 그 번호.
    pub number: Option<u64>,
    pub args: Vec<String>,
    pub shape: Shape,
}

type Res<T> = Result<T, String>;

fn words(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

fn number(s: &str) -> Res<u64> {
    let digits = !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_digit());
    s.parse()
        .ok()
        .filter(|n| digits && (1..=NUMBER_MAX).contains(n))
        .ok_or_else(|| "expected a positive number".into())
}

fn within(s: &str, max: usize, more: &str) -> bool {
    (1..=max).contains(&s.len())
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

/// 브랜치·태그·커밋의 이름.
fn is_ref(s: &str) -> bool {
    within(s, 200, "._/-") && !s.contains("..") && !s.contains("//") && !s.starts_with('/')
}

fn is_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 명령 하나가 받는 옵션. 값이 있는 것과 없는 것을 나눈다. 짧은 이름은 긴 이름으로 바꾼다.
struct Spec {
    valued: &'static [(&'static str, &'static str)],
    plain: &'static [(&'static str, &'static str)],
}

#[derive(Default)]
struct Parsed {
    flags: Vec<(&'static str, String)>,
    rest: Vec<String>,
}

impl Parsed {
    fn get(&self, k: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.as_str())
    }
    fn has(&self, k: &str) -> bool {
        self.get(k).is_some()
    }
}

fn why_not(flag: &str) -> &'static str {
    match flag {
        "--jq" | "-q" | "--template" | "-t" => " — use --json and pipe the output to jq",
        "--search" | "-S" => " — use --state, --author, --label, --base or --head",
        "--log" | "--log-failed" => {
            " — find the job with `gh run view <run> --json` or `gh api repos/<owner>/<name>/actions/runs/<run>/jobs`, then use `gh run view --job <job> --log`"
        }
        "--web" | "-w" | "--watch" => " — this channel only returns text once",
        _ => "",
    }
}

fn parse_flags(args: &[String], spec: &Spec) -> Res<Parsed> {
    let mut p = Parsed::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if !a.starts_with('-') {
            p.rest.push(a.clone());
            continue;
        }
        let (name, joined) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let find = |t: &[(&'static str, &'static str)]| {
            t.iter()
                .find(|(l, s)| *l == name || (!s.is_empty() && *s == name))
                .map(|(l, _)| *l)
        };
        let (key, value) = if let Some(k) = find(spec.valued) {
            let v = joined
                .or_else(|| it.next().cloned())
                .ok_or_else(|| format!("{k} needs a value"))?;
            (k, v)
        } else if let (Some(k), None) = (find(spec.plain), &joined) {
            (k, String::new())
        } else {
            let shown: String = name.chars().take(40).collect();
            return Err(format!("{shown} is not supported here{}", why_not(name)));
        };
        if p.has(key) {
            return Err(format!("{key} is given twice"));
        }
        p.flags.push((key, value));
    }
    Ok(p)
}

fn repo_of(s: &str) -> Res<String> {
    let s = s.strip_prefix("github.com/").unwrap_or(s);
    if is_repo(s) && !s.split('/').any(|p| p == "." || p == "..") {
        Ok(s.to_ascii_lowercase())
    } else {
        Err("the repository must be owner/name on github.com".into())
    }
}

/// `-R` 과 주소에서 저장소를 정한다. 둘이 다르면 거절한다.
fn pick_repo(p: &Parsed, from_url: Option<String>) -> Res<String> {
    let flag = p.get("--repo").map(repo_of).transpose()?;
    match (flag, from_url) {
        (Some(a), Some(b)) if a != b => {
            Err("-R and the address name different repositories".into())
        }
        (Some(r), _) | (None, Some(r)) => Ok(r),
        (None, None) => Err("name the repository with -R owner/name".into()),
    }
}

/// `123`·`#123`·`https://github.com/o/r/pull/123`.
fn target(p: &Parsed, thing: Thing) -> Res<(String, u64)> {
    let [t] = p.rest.as_slice() else {
        return Err("give exactly one number".into());
    };
    if let Some(rest) = t.strip_prefix("https://github.com/") {
        let word = match thing {
            Thing::Pr => "pull",
            Thing::Issue => "issues",
        };
        let parts: Vec<&str> = rest.split('/').collect();
        let [owner, name, w, n] = parts.as_slice() else {
            return Err("not the address of a pull request or an issue".into());
        };
        if *w != word {
            return Err("not the address of a pull request or an issue".into());
        }
        let repo = pick_repo(p, Some(repo_of(&format!("{owner}/{name}"))?))?;
        return Ok((repo, number(n)?));
    }
    Ok((
        pick_repo(p, None)?,
        number(t.strip_prefix('#').unwrap_or(t))?,
    ))
}

/// `--json a,b` → 정한 칸인지 본다.
fn fields(given: &str, known: &[&str]) -> Res<String> {
    let all: Vec<&str> = given.split(',').map(str::trim).collect();
    match all.iter().find(|f| !known.contains(f)) {
        None => Ok(all.join(",")),
        Some(_) => Err(format!("--json takes only: {}", known.join(", "))),
    }
}

fn checked(p: &Parsed, key: &str, ok: impl Fn(&str) -> bool, args: &mut Vec<String>) -> Res<()> {
    if let Some(v) = p.get(key) {
        if !ok(v) {
            return Err(format!("{key} has a value that is not accepted here"));
        }
        args.push(format!("{key}={v}"));
    }
    Ok(())
}

fn limit(p: &Parsed, args: &mut Vec<String>) -> Res<()> {
    let n = p.get("--limit").map_or(Ok(30), number)?;
    if n > LIMIT_MAX {
        return Err(format!("--limit is at most {LIMIT_MAX}"));
    }
    args.push(format!("--limit={n}"));
    Ok(())
}

const REPO: (&str, &str) = ("--repo", "-R");
const JSON: (&str, &str) = ("--json", "");

fn view(thing: Thing, args: &[String]) -> Res<Read> {
    let p = parse_flags(
        args,
        &Spec {
            valued: &[REPO, JSON],
            plain: &[("--comments", "-c")],
        },
    )?;
    let (repo, n) = target(&p, thing)?;
    let (word, kind, known) = match thing {
        Thing::Pr => ("pr", "pr.view", PR_FIELDS),
        Thing::Issue => ("issue", "issue.view", ISSUE_FIELDS),
    };
    let comments = p.has("--comments");
    let (fields, shape) = match p.get("--json") {
        Some(_) if comments => return Err("use --json comments instead of --comments".into()),
        Some(f) => (fields(f, known)?, Shape::Json),
        None => {
            let mut f = "title,state,author,labels,number,url,body".to_string();
            if thing == Thing::Pr {
                f.push_str(",isDraft,baseRefName,headRefName,additions,deletions");
            }
            if comments {
                f.push_str(",comments");
                if thing == Thing::Pr {
                    f.push_str(",reviews");
                }
            }
            (f, Shape::View { comments })
        }
    };
    let mut out = words(&[word, "view", &n.to_string(), "-R", &repo]);
    out.push(format!("--json={fields}"));
    Ok(Read {
        repo,
        kind,
        number: Some(n),
        args: out,
        shape,
    })
}

fn pr_diff(args: &[String]) -> Res<Read> {
    let p = parse_flags(
        args,
        &Spec {
            valued: &[REPO],
            plain: &[("--name-only", ""), ("--patch", "")],
        },
    )?;
    let (repo, n) = target(&p, Thing::Pr)?;
    let mut out = words(&["pr", "diff", &n.to_string(), "-R", &repo, "--color=never"]);
    out.extend(
        p.flags
            .iter()
            .filter(|(k, _)| *k != REPO.0)
            .map(|(k, _)| k.to_string()),
    );
    Ok(Read {
        repo,
        kind: "pr.diff",
        number: Some(n),
        args: out,
        shape: Shape::Text,
    })
}

fn pr_checks(args: &[String]) -> Res<Read> {
    let p = parse_flags(
        args,
        &Spec {
            valued: &[REPO, JSON],
            plain: &[("--required", "")],
        },
    )?;
    let (repo, n) = target(&p, Thing::Pr)?;
    let mut out = words(&["pr", "checks", &n.to_string(), "-R", &repo]);
    if p.has("--required") {
        out.push("--required".into());
    }
    if let Some(f) = p.get("--json") {
        out.push(format!("--json={}", fields(f, CHECK_FIELDS)?));
    }
    Ok(Read {
        repo,
        kind: "pr.checks",
        number: Some(n),
        args: out,
        shape: Shape::Checks,
    })
}

fn none_left(p: &Parsed) -> Res<()> {
    if p.rest.is_empty() {
        Ok(())
    } else {
        Err("unexpected argument".into())
    }
}

fn list(thing: Thing, args: &[String]) -> Res<Read> {
    let pr_spec = Spec {
        valued: &[
            REPO,
            JSON,
            ("--state", "-s"),
            ("--author", "-A"),
            ("--label", "-l"),
            ("--limit", "-L"),
            ("--base", "-B"),
            ("--head", "-H"),
        ],
        plain: &[],
    };
    let issue_spec = Spec {
        valued: &pr_spec.valued[..6],
        plain: &[],
    };
    let (spec, word, kind, known, states): (_, _, _, _, &[&str]) = match thing {
        Thing::Pr => (
            &pr_spec,
            "pr",
            "pr.list",
            PR_FIELDS,
            &["open", "closed", "merged", "all"],
        ),
        Thing::Issue => (
            &issue_spec,
            "issue",
            "issue.list",
            ISSUE_FIELDS,
            &["open", "closed", "all"],
        ),
    };
    let p = parse_flags(args, spec)?;
    none_left(&p)?;
    let repo = pick_repo(&p, None)?;
    let mut out = words(&[word, "list", "-R", &repo]);
    checked(&p, "--state", |v| states.contains(&v), &mut out)?;
    // 이 값들은 GitHub 의 검색 글에 들어간다. 검색 조건이 될 수 있는 글자(`:`, `"`)는 받지 않는다.
    checked(&p, "--author", |v| within(v, 39, "-"), &mut out)?;
    checked(&p, "--label", |v| within(v, 50, "-_./ "), &mut out)?;
    checked(&p, "--base", is_ref, &mut out)?;
    checked(&p, "--head", is_ref, &mut out)?;
    limit(&p, &mut out)?;
    let shape = json_or_text(&p, known, &mut out)?;
    Ok(Read {
        repo,
        kind,
        number: None,
        args: out,
        shape,
    })
}

fn json_or_text(p: &Parsed, known: &[&str], out: &mut Vec<String>) -> Res<Shape> {
    Ok(match p.get("--json") {
        Some(f) => {
            out.push(format!("--json={}", fields(f, known)?));
            Shape::Json
        }
        None => Shape::Text,
    })
}

fn run_list(args: &[String]) -> Res<Read> {
    let p = parse_flags(
        args,
        &Spec {
            valued: &[
                REPO,
                JSON,
                ("--branch", "-b"),
                ("--commit", "-c"),
                ("--event", "-e"),
                ("--status", "-s"),
                ("--workflow", "-w"),
                ("--limit", "-L"),
            ],
            plain: &[],
        },
    )?;
    none_left(&p)?;
    let repo = pick_repo(&p, None)?;
    let mut out = words(&["run", "list", "-R", &repo]);
    checked(&p, "--branch", is_ref, &mut out)?;
    checked(&p, "--commit", is_sha, &mut out)?;
    checked(&p, "--event", |v| within(v, 40, "_"), &mut out)?;
    checked(&p, "--status", |v| within(v, 40, "_"), &mut out)?;
    checked(&p, "--workflow", |v| within(v, 100, "-_. "), &mut out)?;
    limit(&p, &mut out)?;
    let shape = json_or_text(&p, RUN_FIELDS, &mut out)?;
    Ok(Read {
        repo,
        kind: "run.list",
        number: None,
        args: out,
        shape,
    })
}

fn get(repo: String, kind: &'static str, number: Option<u64>, path: &str, shape: Shape) -> Read {
    let args = words(&["api", "--method=GET", &format!("repos/{repo}/{path}")]);
    Read {
        repo,
        kind,
        number,
        args,
        shape,
    }
}

fn run_view(args: &[String]) -> Res<Read> {
    let job = args
        .iter()
        .any(|a| a == "--job" || a == "-j" || a.starts_with("--job="));
    if job {
        let p = parse_flags(
            args,
            &Spec {
                valued: &[REPO, ("--job", "-j")],
                plain: &[("--log", "")],
            },
        )?;
        none_left(&p)?;
        let repo = pick_repo(&p, None)?;
        let id = number(p.get("--job").unwrap_or_default())?;
        let (path, shape) = if p.has("--log") {
            (format!("actions/jobs/{id}/logs"), Shape::Log)
        } else {
            (format!("actions/jobs/{id}"), Shape::Json)
        };
        return Ok(get(repo, "run.job", None, &path, shape));
    }
    let p = parse_flags(
        args,
        &Spec {
            valued: &[REPO, JSON],
            plain: &[],
        },
    )?;
    let [id] = p.rest.as_slice() else {
        return Err("give exactly one run number".into());
    };
    let (repo, id) = (pick_repo(&p, None)?, number(id)?);
    let mut out = words(&["run", "view", &id.to_string(), "-R", &repo]);
    let mut known = RUN_FIELDS.to_vec();
    known.push("jobs");
    let shape = json_or_text(&p, &known, &mut out)?;
    Ok(Read {
        repo,
        kind: "run.view",
        number: None,
        args: out,
        shape,
    })
}

/// 저장소 아래의 경로가 정한 자리인가. 맞으면 PR·이슈의 번호와 답의 꼴을 돌려준다.
///
/// 저장소 자체(`repos/o/r`)는 없다.
fn api_path(segs: &[&str]) -> Option<(Option<u64>, Shape)> {
    let num = |s: &str| number(s).ok();
    let json = |n| Some((n, Shape::Json));
    match segs {
        ["pulls" | "issues" | "commits" | "branches" | "releases" | "tags"]
        | ["issues", "comments"]
        | ["pulls", "comments"]
        | ["releases", "latest"]
        | ["actions", "runs" | "workflows"] => json(None),
        ["pulls", n] | ["pulls", n, "files" | "commits" | "comments" | "reviews"] => {
            json(Some(num(n)?))
        }
        ["issues", n] | ["issues", n, "comments" | "labels"] => json(Some(num(n)?)),
        ["commits", sha]
        | [
            "commits",
            sha,
            "check-runs" | "status" | "statuses" | "pulls",
        ] => is_sha(sha).then(|| json(None))?,
        ["compare", range] => {
            let (a, b) = range.split_once("...")?;
            (is_ref(a) && is_ref(b)).then(|| json(None))?
        }
        ["releases", "tags", tag] => is_ref(tag).then(|| json(None))?,
        ["actions", "runs", id] | ["actions", "runs", id, "jobs"] | ["actions", "jobs", id] => {
            num(id).and_then(|_| json(None))
        }
        ["actions", "jobs", id, "logs"] => num(id).map(|_| (None, Shape::Log)),
        ["contents", path @ ..] => path
            .iter()
            .all(|s| within(s, 200, "._@+-") && *s != "." && *s != "..")
            .then(|| json(None))?,
        _ => None,
    }
}

fn api_query(q: &str) -> Res<String> {
    let mut seen: Vec<&str> = Vec::new();
    for pair in q.split('&') {
        let bad = || "that query is not accepted here".to_string();
        let (k, v) = pair.split_once('=').ok_or_else(bad)?;
        let ok = match k {
            "per_page" => number(v).is_ok_and(|n| n <= 100),
            "page" => number(v).is_ok_and(|n| n <= 1000),
            "state" | "status" | "event" | "sort" | "direction" | "filter" => within(v, 40, "_-"),
            "ref" | "sha" | "branch" | "base" | "path" => is_ref(v),
            "head_sha" => is_sha(v),
            "since" | "until" => within(v, 40, "-:"),
            _ => false,
        };
        if !ok || seen.contains(&k) {
            return Err(bad());
        }
        seen.push(k);
    }
    Ok(q.to_string())
}

fn api(args: &[String]) -> Res<Read> {
    let p = parse_flags(
        args,
        &Spec {
            valued: &[("--method", "-X")],
            plain: &[],
        },
    )?;
    if p.get("--method").is_some_and(|m| m != "GET") {
        return Err("only GET is supported here".into());
    }
    let [at] = p.rest.as_slice() else {
        return Err("give exactly one path".into());
    };
    let (path, query) = match at.split_once('?') {
        Some((a, q)) => (a, Some(api_query(q)?)),
        None => (at.as_str(), None),
    };
    let segs: Vec<&str> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    let ["repos", owner, name, rest @ ..] = segs.as_slice() else {
        return Err("only paths under repos/<owner>/<name>/ are supported here".into());
    };
    let repo = repo_of(&format!("{owner}/{name}"))?;
    let (number, shape) =
        api_path(rest).ok_or("that path is not one of the supported reads".to_string())?;
    let mut tail = rest.join("/");
    if let Some(q) = query {
        tail = format!("{tail}?{q}");
    }
    Ok(get(repo, "api", number, &tail, shape))
}

/// `gh` 뒤의 인자 → 읽기 하나. 안 되면 까닭(고정된 글과 옵션 이름)을 돌려준다.
pub fn parse(args: &[String]) -> Res<Read> {
    if args.len() > 40 || args.iter().any(|a| a.len() > 500 || a.contains('\0')) {
        return Err("too many or too long arguments".into());
    }
    let two: Vec<&str> = args.iter().take(2).map(String::as_str).collect();
    let rest = args.get(2..).unwrap_or_default();
    match two.as_slice() {
        ["api", ..] => api(&args[1..]),
        ["pr", "view"] => view(Thing::Pr, rest),
        ["pr", "diff"] => pr_diff(rest),
        ["pr", "checks"] => pr_checks(rest),
        ["pr", "list" | "ls"] => list(Thing::Pr, rest),
        ["issue", "view"] => view(Thing::Issue, rest),
        ["issue", "list" | "ls"] => list(Thing::Issue, rest),
        ["run", "view"] => run_view(rest),
        ["run", "list" | "ls"] => run_list(rest),
        _ => Err(
            "only these reads are supported here: pr view|diff|checks|list, issue view|list, run view|list, api repos/<owner>/<name>/… (GET)"
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Res<Read> {
        parse(&line.split(' ').map(str::to_string).collect::<Vec<_>>())
    }
    fn args(line: &str) -> String {
        p(line)
            .unwrap_or_else(|e| panic!("{line}: {e}"))
            .args
            .join(" ")
    }

    #[test]
    fn known_reads_are_put_together_anew() {
        for (line, want) in [
            (
                "pr view 12 -R Acme/Web --json title,body",
                "pr view 12 -R acme/web --json=title,body",
            ),
            (
                "pr view https://github.com/acme/web/pull/12 --json=state",
                "pr view 12 -R acme/web --json=state",
            ),
            (
                "pr diff #12 --repo acme/web --name-only",
                "pr diff 12 -R acme/web --color=never --name-only",
            ),
            ("pr checks 12 -R acme/web", "pr checks 12 -R acme/web"),
            (
                "pr list -R acme/web -s merged -L 5 -A some-one -H feat/x",
                "pr list -R acme/web --state=merged --author=some-one --head=feat/x --limit=5",
            ),
            (
                "issue list -R acme/web",
                "issue list -R acme/web --limit=30",
            ),
            (
                "run list -R acme/web -b main --json databaseId",
                "run list -R acme/web --branch=main --limit=30 --json=databaseId",
            ),
            ("run view 99 -R acme/web", "run view 99 -R acme/web"),
            (
                "run view --job 7 --log -R acme/web",
                "api --method=GET repos/acme/web/actions/jobs/7/logs",
            ),
            (
                "api /repos/Acme/Web/pulls/12/files?per_page=100&page=2",
                "api --method=GET repos/acme/web/pulls/12/files?per_page=100&page=2",
            ),
            (
                "api -X GET repos/acme/web/contents/src/main.rs?ref=feat/x",
                "api --method=GET repos/acme/web/contents/src/main.rs?ref=feat/x",
            ),
            ("api repos/acme/web/compare/main...feat/x", ""),
        ] {
            if want.is_empty() {
                // `/` 가 든 브랜치는 경로의 마디가 되어 받지 않는다.
                assert!(p(line).is_err(), "{line}");
            } else {
                assert_eq!(args(line), want);
            }
        }
    }

    #[test]
    fn the_number_is_known_when_one_thing_is_read() {
        assert_eq!(p("issue view 3 -R a/b").unwrap().number, Some(3));
        assert_eq!(
            p("api repos/a/b/issues/3/comments").unwrap().number,
            Some(3)
        );
        assert_eq!(p("pr list -R a/b").unwrap().number, None);
    }

    #[test]
    fn everything_else_is_refused() {
        for line in [
            "",
            "auth token",
            "auth status",
            "pr checkout 1 -R a/b",
            "pr create -R a/b",
            "pr merge 1 -R a/b",
            "pr comment 1 -R a/b --body-file x",
            "run download 1 -R a/b",
            "release download v1 -R a/b",
            "run rerun 1 -R a/b",
            "extension exec x",
            "alias list",
            "config list",
            "repo clone a/b",
            // 저장소가 없거나 둘이다.
            "pr view 1",
            "pr list",
            "pr view https://github.com/a/b/pull/1 -R c/d",
            "pr view 1 -R a/b -R c/d",
            "pr view 1 -R evil.example/a/b",
            "pr view 1 -R ../b",
            "pr view https://evil.example/a/b/pull/1",
            // 옵션
            "pr view 1 -R a/b --jq .title",
            "pr view 1 -R a/b --json title -q env",
            "pr view 1 -R a/b --template x",
            "pr view 1 -R a/b --web",
            "pr view 1 -R a/b --json projectItems",
            "pr view 1 -R a/b --json title,,body",
            "pr view -1 -R a/b",
            "pr view branch -R a/b",
            "pr view 1 2 -R a/b",
            "pr list -R a/b --search x",
            "pr list -R a/b --author x:y",
            "pr list -R a/b --label x:y",
            "pr list -R a/b --head --web",
            "pr list -R a/b -L 100000",
            "issue list -R a/b --head x",
            "run view 1 -R a/b --log",
            "run view 1 -R a/b --log-failed",
            // api
            "api user",
            "api graphql",
            "api repos/a/b",
            "api repos/a/b/",
            "api https://api.github.com/repos/a/b/pulls",
            "api repos/a/b/../../c/d/pulls",
            "api repos/a/b/pulls/../../../user",
            "api repos/a/b/contents/../x",
            "api repos/a/b/contents/%2e%2e/x",
            "api repos/a/b//pulls",
            "api repos/a/b/pulls/1/merge",
            "api repos/a/b/actions/secrets",
            "api repos/a/b/keys",
            "api repos/a/b/collaborators",
            "api repos/a/b/pulls#x",
            "api repos/a/b/pulls?state=open&state=all",
            "api repos/a/b/pulls?q=x",
            "api repos/a/b/pulls?per_page=1000",
            "api repos/{owner}/{repo}/pulls",
            "api -X POST repos/a/b/pulls",
            "api -X DELETE repos/a/b/pulls",
            "api repos/a/b/pulls -f title=x",
            "api repos/a/b/pulls --input file",
            "api repos/a/b/pulls -H Accept:x",
            "api repos/a/b/pulls --hostname evil.example",
            "api repos/a/b/pulls --paginate",
            "api repos/a/b/pulls --cache 1h",
        ] {
            assert!(p(line).is_err(), "받으면 안 된다: {line}");
        }
    }

    /// 조립한 인자에는 이 목록의 옵션만 있다 — 받은 글자가 새 옵션이 되지 않는다.
    #[test]
    fn a_value_never_becomes_another_option() {
        for v in ["--web", "-X", "-", "a\nb", "a b;c", "x\"y", "", "$(x)"] {
            for k in ["--head", "--base", "--author", "--state"] {
                let line = ["pr", "list", "-R", "a/b", k, v].map(str::to_string);
                assert!(parse(&line).is_err(), "{k} {v:?}");
            }
        }
    }
}
