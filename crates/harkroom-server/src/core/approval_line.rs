//! 명령 승인 카드 하나로 어떤 줄이든 청하게 하는 판정(`HARKROOM_JUDGE=on` 일 때만).
//!
//! - 받는 줄과 둘 수 있는 길이는 `harkroom_proto::command_line` 의 정책 표가 정한다. 못 읽은 줄은 1회·이번 실행까지, 래퍼로만 하는
//!   일(머지·push)은 카드 없이 닫힌다. 실행하는 기기의 OS 를 모르므로 두 OS 중 더 닫힌 쪽을 쓴다.
//! - 7일은 카드의 명령 그대로만이다([`week_rule`]) — `account_grant` 의 정확 꼴 규칙으로 적는다. 카드를 세울 때와 승인할 때 같은 함수를 쓴다.
//! - 이번 실행은 `command_grant` 줄이고, 카드의 답으로 깨어난 턴이나 카드를 세운 턴에만 맞는다([`with_turn_grants`]).
//! - 꺼져 있으면 아무것도 바뀌지 않는다: 카드의 단추도, 받는 줄도, 승인을 찾는 문장도 앞 그대로다.
use harkroom_proto::command_line::{Longest, cluster_subcommand, longest_approval, read_line};
use harkroom_proto::readonly_command::Os;
use harkroom_proto::tool_rules::{RuleKind, ToolRuleVerdict, validate_tool_rule};
use serde_json::{Value, json};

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

/// kubectl·helm 이 인자로 받은 파일을 읽는가. 그 파일이 바뀌면 다른 일이 되므로 7일을 두지 않는다.
fn reads_argument_file(line: &str) -> bool {
    let words: Vec<&str> = line.split_ascii_whitespace().collect();
    let head = words.first().copied().unwrap_or("");
    if !matches!(head, "kubectl" | "helm") {
        return false;
    }
    let sub = cluster_subcommand(&words);
    let (sub, after) = sub
        .as_ref()
        .map_or(("", &[][..]), |(s, rest)| (*s, rest.as_slice()));
    // `kubectl logs -f` 의 `-f` 는 따라 읽기다.
    let follows = head == "kubectl" && sub == "logs";
    // 묶은 짧은 옵션(`-Rf`) 속의 글자도 본다. 붙여 쓴 값(`-nkube`)도 걸리지만 7일이 빠질 뿐이다.
    let short = |w: &str, c: char| w.starts_with('-') && !w.starts_with("--") && w.contains(c);
    // 차트는 레지스트리의 고정 판만 — 폴더와 저장소 이름(`repo/chart`)은 승인 뒤에 바뀔 수 있다.
    if head == "helm" && matches!(sub, "install" | "upgrade" | "template") {
        let pinned = after.iter().any(|w| w.starts_with("oci://"))
            && after
                .iter()
                .any(|w| *w == "--version" || w.starts_with("--version="));
        if !pinned {
            return true;
        }
    }
    words[1..].iter().any(|w| {
        let name = w.split('=').next().unwrap_or("");
        matches!(
            name,
            "--filename"
                | "--kustomize"
                | "--patch-file"
                | "--values"
                | "--set-file"
                | "--from-file"
                | "--from-env-file"
                | "--env-file"
        ) || w.starts_with('@')
            || short(w, 'k')
            || (short(w, 'f') && !follows)
    })
}

/// 앞부분 꼴로 청해도 되는 하위 명령인가 — 뒤에 파일을 붙이면 다른 일을 할 수 있는 kubectl·helm 하위 명령은 안 된다.
fn prefix_takes_no_file(prefix: &str) -> bool {
    let words: Vec<&str> = prefix.split_ascii_whitespace().collect();
    if !matches!(words.first(), Some(&("kubectl" | "helm"))) {
        return true;
    }
    match cluster_subcommand(&words) {
        Some(("rollout", rest)) => {
            matches!(rest.first(), Some(&("status" | "history")))
        }
        Some((sub, _)) => matches!(
            sub,
            "get"
                | "describe"
                | "logs"
                | "events"
                | "top"
                | "explain"
                | "api-resources"
                | "api-versions"
                | "version"
                | "cluster-info"
                | "wait"
                | "exec"
                | "status"
                | "list"
                | "ls"
                | "history"
        ),
        None => false,
    }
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
}

impl NoWeek {
    pub fn code(self) -> &'static str {
        match self {
            NoWeek::Unread => "unread",
            NoWeek::Piped => "piped",
            NoWeek::NotListed => "not_listed",
            NoWeek::ReadsFiles => "reads_files",
            NoWeek::AskerUnknown => "asker_unknown",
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
                && prefix_takes_no_file(prefix)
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
}

/// `asker_known` 은 시킨 사람별로 가를 때(`by_principal`)만 뜻이 있다.
pub fn offer(command: &str, by_principal: bool, asker_known: bool) -> Offer {
    let week = match week_rule(command) {
        Ok(_) if by_principal && !asker_known => Err(NoWeek::AskerUnknown),
        r => r.map(|_| ()),
    };
    Offer {
        week,
        runs_file_code: week.is_ok() && longest(command) == Longest::SevenDaysExact,
        by_principal,
    }
}

impl Offer {
    pub fn meta(&self) -> Value {
        json!({
            "week": self.week.is_ok(),
            "noWeek": self.week.err().map(NoWeek::code),
            "runsFileCode": self.runs_file_code,
            "byPrincipal": self.by_principal,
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
        self.runs_file_code
            .then(|| format!("⚠ {RUNS_FILE_CODE_KO}"))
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

fn swap(sql: &str, from: &str, to: &str) -> String {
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
            "Bash(kubectl get pods:*)",
            "Bash(kubectl -n web rollout status:*)",
            "Bash(helm list:*)",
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
            "Bash(kubectl -n web create:*)",
            "Bash(kubectl rollout restart:*)",
            "Bash(helm upgrade:*)",
            "Bash(helm template x:*)",
        ] {
            assert!(!tool_rule_ok(r), "{r}");
        }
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
        let o = offer("npm run build", true, true);
        assert_eq!(
            ids(&o),
            ["approve_once", "approve_turn", OPTION_WEEK, "deny"]
        );
        assert!(
            o.body_warning()
                .unwrap()
                .ends_with("머지·push·배포도 포함돼.")
        );
        let o = offer("npm run build", true, false);
        assert_eq!(o.meta()["noWeek"], "asker_unknown");
        assert_eq!(ids(&o), ["approve_once", "approve_turn", "deny"]);
        assert_eq!(o.body_warning(), None);
        // 시킨 사람별로 가르지 않으면 몰라도 7일이 선다.
        assert!(offer("npm run build", false, false).week.is_ok());
        assert!(!offer("kubectl get pods", false, false).runs_file_code);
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
