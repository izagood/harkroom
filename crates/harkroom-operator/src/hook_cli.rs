//! `harkroom-operator hook …` 의 판정 부분 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/hookCli.ts` 를 옮긴다(s21b-3d-3b-1, 기본 node 그대로).
//! 프로세스·소켓·파일 밖에서 시험할 수 있는 순수 함수만 둔다. 하위 명령 갈래(`hookMain`)·`posttool`(`peekContext`)은 다음 PR 이다.
//!
//! 지켜야 할 경계(TS 와 같다):
//! - `pretool`(구독형): 승인된 정확한 명령이면 allow, 그 밖은 결정 없음(무출력). 오퍼레이터에 묻기 전에 `validate_exact_command` 로 거른다.
//! - `lane`(API 키): allow 를 **내지 않는다** — 결정 없음 또는 deny. 입력을 못 읽으면 deny(fail-closed).
//! - `tail`(codex 꼬리 막기): 이 채널 규칙에 좁게 맞으면 결정 없음, 승인 낱말을 건드리면 deny, 그 밖 결정 없음. 못 읽으면 deny.
//! - `permission`: allow 를 내지 않는다 — 변수 경로 rm·AskUserQuestion 만 deny, 세 번째 거절부터 멈추라는 문구.
//! - `notify`: `permission_prompt` 일 때만 시각 한 줄.
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::merge::ToolReply;
use crate::tool_rules::{ExactCommandVerdict, trim_command, validate_exact_command};
use crate::turn_command::COMMAND_CHECK_TOOL;
use crate::turn_command_look::COMMAND_LOOK_TOOL;

pub const HOOK_TIMEOUT_MS: u64 = 10_000;
/// `hook look` 의 시한 — 적기만 하는 hook 이라, 오퍼레이터가 늦으면 명령을 기다리게 하지 않고 끝낸다.
pub const LOOK_TIMEOUT_MS: u64 = 1_500;
pub const HOOK_STDIN_MAX: usize = 256 * 1024;

/// TS `LANE_HOOK_TOOLS`(`@harkroom/shared/providerLane`).
pub const LANE_HOOK_TOOLS: [&str; 3] = ["Bash", "WebFetch", "WebSearch"];

pub const LANE_HOOK_DENY_REASON: &str = "harkroom: this API-key agent may only use owner-approved tools. Ask with the harkroom permission.request tool (kind \"tool\") for this exact use, e.g. Bash(<the exact full command>); once approved it opens from the next turn. Approvals hold only in the channel where they were given. To look at a saved file, use the Read tool instead of a shell command.";

pub const LANE_HOOK_SHELL_REASON: &str = "harkroom: this command has shell characters (> | & ; $ ` ( ) { } \\ or a line break), and approved rules never cover those, even inside quotes. Run the plain command without redirection (such as 2>&1), pipes, chaining or substitution. If no approved rule covers the plain command, ask with the harkroom permission.request tool (kind \"tool\") for it. To look at a saved file, use the Read tool instead of a shell command.";

/// 앞부분만 정한 규칙이 비밀 읽기까지 열지 않게 막을 때의 말.
pub const LANE_HOOK_SECRET_REASON: &str = "harkroom: an approved rule covers the start of this command, but the rule does not say it may read cluster secrets, so it was not run. Name only the resource kinds you need, without secrets, -f, -k or wildcards. If a person must allow reading a secret, ask with the harkroom permission.request tool (kind \"tool\") for the exact full command.";

/// 구독형 턴의 것 — 명령 전체를 승인받은 뒤에는 그 명령만 따로 돌려야 맞는다.
pub const SECRET_HOOK_REASON: &str = "harkroom: an approved rule covers the start of this command, but the rule does not say it may read cluster secrets, so it was not run. Name only the resource kinds you need, without secrets, -f, -k, xargs or wildcards. If a person must allow reading a secret, ask with the harkroom permission.request tool (kind \"tool\") for the exact full command, and once approved run exactly that command with no redirection.";

pub const LANE_HOOK_TAIL_REASON: &str = "harkroom: this command contains an owner-approved command but is not exactly it (extra arguments, a wrapper or quoting). Run the approved command exactly as approved, or ask with the harkroom permission.request tool (kind \"tool\") for this exact full command; once approved it opens from the next turn.";

pub const PERMISSION_STOP_AFTER: u32 = 3;
pub const PERMISSION_RM_REASON: &str = "harkroom: this rm targets a path built from shell variables, which needs interactive approval — and no human is at this terminal. Rewrite it so the path is checked or literal: use ${VAR:?} for every variable in the path (e.g. rm -rf \"${P:?}/sub\"), or write the absolute path literally. Then run it again.";
pub const PERMISSION_ASK_REASON: &str = "harkroom: no human is at this terminal, so AskUserQuestion cannot be answered. Choose yourself and continue. If the decision truly belongs to a person, ask with the harkroom message.ask tool (a card in the thread) instead.";
pub const PERMISSION_STOP_REASON: &str = "harkroom: this turn has hit repeated permission denials. Stop retrying: report what you were trying to do and what was blocked with the harkroom message.fail tool, then end the turn.";

/// JS 의 `\s`·`trim` 공백(WhiteSpace + LineTerminator). Rust `char::is_whitespace` 와 달리 U+0085 는 빼고 U+FEFF 는 넣는다.
fn is_js_ws(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_ws)
}

fn js_words(s: &str) -> Vec<&str> {
    s.split(is_js_ws).filter(|w| !w.is_empty()).collect()
}

/// TS `SHELL_META` — `[;&|\`$<>(){}\\\n\r]`.
fn is_shell_meta(c: char) -> bool {
    matches!(
        c,
        ';' | '&' | '|' | '`' | '$' | '<' | '>' | '(' | ')' | '{' | '}' | '\\' | '\n' | '\r'
    )
}

pub(crate) fn has_shell_meta(s: &str) -> bool {
    s.chars().any(is_shell_meta)
}

/// JS 의 `\s` 를 정규식 문자 집합으로(위 `is_js_ws` 와 같은 집합).
const JS_WS_CLASS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// TS `variablePathRm` 의 정규식. `\b` 는 JS 처럼 ASCII 낱말 경계다.
static VARIABLE_PATH_RM: LazyLock<Regex> = LazyLock::new(|| {
    let ws = JS_WS_CLASS;
    Regex::new(&format!(
        r"(?:^|[;&|({{\n]|(?-u:\b)(?:do|then|else|xargs|sudo)[{ws}])[{ws}]*(?:command[{ws}]+)?rm[{ws}][^;&|\n]*\$"
    ))
    .expect("variable path rm regex")
});

static PROGRAM_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^[{JS_WS_CLASS}]*([A-Za-z0-9_./-]{{1,64}})")).expect("program head regex")
});

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn command_of(input: &Value) -> Option<&str> {
    input
        .get("tool_input")
        .and_then(|t| t.get("command"))
        .and_then(Value::as_str)
}

/// `Bash(<inner>)` 의 inner(TS `/^Bash\((.+)\)$/s`).
fn bash_inner(rule: &str) -> Option<&str> {
    let inner = rule.strip_prefix("Bash(")?.strip_suffix(')')?;
    (!inner.is_empty()).then_some(inner)
}

pub(crate) fn pre_tool_decision(decision: &str, reason: &str) -> Value {
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": decision, "permissionDecisionReason": reason } })
}

pub fn lane_deny(reason: &str) -> Value {
    pre_tool_decision("deny", reason)
}

/// TS `decideHook` — 구독형 턴의 PreToolUse. `ask` 는 오퍼레이터 도구 한 번(턴 밖·연결 실패는 `None`).
pub fn decide_hook(raw: &str, ask: impl FnOnce(&str, Value) -> Option<ToolReply>) -> Option<Value> {
    let input: Value = serde_json::from_str(raw).ok()?;
    if str_field(&input, "tool_name") != Some("Bash") {
        return None;
    }
    let command = match validate_exact_command(command_of(&input)?) {
        ExactCommandVerdict::Ok { command, .. } => command,
        ExactCommandVerdict::Refused(_) => return None,
    };
    let mut args = serde_json::Map::new();
    args.insert("command".into(), Value::String(command));
    if let Some(cwd) = str_field(&input, "cwd") {
        args.insert("cwd".into(), Value::String(cwd.to_string()));
    }
    if let Some(id) = str_field(&input, "tool_use_id") {
        args.insert("toolUseId".into(), Value::String(id.to_string()));
    }
    let reply = ask(COMMAND_CHECK_TOOL, Value::Object(args))?;
    if !reply.ok {
        return None;
    }
    let out: Value = serde_json::from_str(&reply.text).ok()?;
    if out.get("allow") != Some(&Value::Bool(true)) {
        return None;
    }
    let grant = str_field(&out, "grantId")?;
    let short: String = grant.chars().take(8).collect();
    Some(pre_tool_decision(
        "allow",
        &format!("harkroom: owner-approved exact command (grant {short})"),
    ))
}

/// 되돌리기 어려운 명령의 hook 이 판정하는 도구 — 둘 다 `tool_input.command` 를 셸로 돌린다. 러너의 matcher 와 같은 목록이다.
const LOOK_TOOLS: [&str; 2] = ["Bash", "Monitor"];

fn looked_at(input: &Value) -> bool {
    str_field(input, "tool_name").is_some_and(|t| LOOK_TOOLS.contains(&t))
}

/// `hook look` — 이 명령을 되돌리기 어려운 명령의 기록에 넘긴다. 답은 읽지 않고, 결정도 내지 않는다.
pub fn note_look(raw: &str, ask: impl FnOnce(&str, Value) -> Option<ToolReply>) {
    let Ok(input) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if !looked_at(&input) {
        return;
    }
    let Some(command) = command_of(&input) else {
        return;
    };
    let args = json!({ "command": command, "cwd": str_field(&input, "cwd") });
    let _ = ask(COMMAND_LOOK_TOOL, args);
}

pub const LOOK_GUARD_FAILED_REASON: &str = "harkroom: this command could not be checked before running, so it was not run. Try it again once. If it is blocked again, report it with the harkroom message.fail tool.";
pub const LOOK_GUARD_ASK_REASON: &str = "harkroom: this command may be hard to undo and needs a person's approval, so it was not run. Do not rewrite it to get around this check.";

pub const LOOK_GUARD_SKILL_REASON: &str = "harkroom: this skill or subagent was not checked when this turn started, so it was not used. Do the work without it, or report it with the harkroom message.fail tool.";

/// `hook look --guard --skills <값>` 의 이름들 — 러너의 `turn_guard::encode_names` 가 만든다(JSON 배열, base64url 패딩 없음).
pub fn decode_guard_skills(value: &str) -> Vec<String> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// `hook look --guard` — 오퍼레이터가 판정을 마치고 「묻지 않는다」고 분명히 답했을 때만 결정 없음(`None`)이고, 그 밖은 모두 deny 다.
/// 스킬은 `skills` 에 이름이 있는 것만 지나가고, 하위 에이전트는 이 hook 이 걸렸으면 막는다(러너가 막을 턴에만 건다).
/// 판정할 줄 모르는 도구나 명령이 없는 입력도 deny 다. allow 는 내지 않는다.
pub fn guard_look(
    raw: &str,
    skills: &[String],
    ask: impl FnOnce(&str, Value) -> Option<ToolReply>,
) -> Option<Value> {
    if let Ok(input) = serde_json::from_str::<Value>(raw) {
        match str_field(&input, "tool_name") {
            Some("Skill") => {
                let name = input.pointer("/tool_input/skill").and_then(Value::as_str);
                return (!name.is_some_and(|n| skills.iter().any(|s| s == n)))
                    .then(|| lane_deny(LOOK_GUARD_SKILL_REASON));
            }
            Some("Agent" | "Task") => return Some(lane_deny(LOOK_GUARD_SKILL_REASON)),
            _ => {}
        }
    }
    let pass = || {
        let input = serde_json::from_str::<Value>(raw).ok()?;
        if !looked_at(&input) {
            return None;
        }
        let args = json!({ "command": command_of(&input)?, "cwd": str_field(&input, "cwd"), "guard": true });
        let reply = ask(COMMAND_LOOK_TOOL, args).filter(|r| r.ok)?;
        let out: Value = serde_json::from_str(&reply.text).ok()?;
        str_field(&out, "pass").map(str::to_owned)
    };
    match pass().as_deref() {
        Some("none" | "off") => None,
        Some("ask") => Some(lane_deny(LOOK_GUARD_ASK_REASON)),
        _ => Some(lane_deny(LOOK_GUARD_FAILED_REASON)),
    }
}

/// 글자에서 `kubectl`·`oc` 뒤의 낱말들. 다른 프로그램의 하위 명령으로 불러도(`k3s kubectl …`) 찾는다.
fn cluster_args<'a>(words: &'a [&'a str]) -> Option<&'a [&'a str]> {
    let at = words.iter().position(|w| {
        let program = w.rsplit(['/', '.']).next().unwrap_or("");
        matches!(program, "kubectl" | "oc")
    })?;
    Some(&words[at + 1..])
}

/// `secrets` · `pods,secrets` · `secret/<이름>` · `secrets.v1.` — 종류 자리에 쓰는 꼴 전부.
fn is_secret_kind(word: &str) -> bool {
    word.split(',').any(|part| {
        let kind = part.split(['/', '.']).next().unwrap_or("");
        matches!(kind, "secret" | "secrets")
    })
}

fn has_glob(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// 짧은 옵션 묶음(`-Rf`)에 `wanted` 가 있는가. 값을 받는 옵션 뒤는 그 값이라 보지 않는다(`-ojson`).
fn short_has(word: &str, wanted: &[char]) -> bool {
    let Some(short) = word.strip_prefix('-').filter(|s| !s.starts_with('-')) else {
        return false;
    };
    for c in short.chars() {
        if wanted.contains(&c) {
            return true;
        }
        if matches!(c, 'n' | 'o' | 'l' | 's' | 'v') {
            return false;
        }
    }
    false
}

fn long_is(word: &str, names: &[&str]) -> bool {
    word.strip_prefix("--")
        .is_some_and(|l| names.contains(&l.split('=').next().unwrap_or("")))
}

/// 쿠버네티스의 비밀(Secret)이나 접속 정보를 낼 수 있는 명령인가. 확실하지 않으면 그렇다고 본다.
///
/// 셸이 지우는 따옴표를 먼저 걷고 낱말로 나눈다(`"sec"rets` 도 `secrets` 다). 따옴표 안의 공백에서도 나뉘므로 더 넓게 걸린다.
/// 와일드카드는 셸이 파일 이름으로 펼쳐 어떤 낱말로도 바뀔 수 있어 막는다. `=` 뒤에만 있으면 앞 글자가 정해져 있어 둔다.
fn reads_cluster_secret(cmd: &str) -> bool {
    let plain = cmd.replace(['"', '\''], "").to_lowercase();
    words_read_cluster_secret(&js_words(&plain))
}

/// 소문자로 바꾼 낱말들로 하는 같은 판정.
fn words_read_cluster_secret(words: &[&str]) -> bool {
    let Some(args) = cluster_args(words) else {
        return false;
    };
    if args
        .iter()
        .any(|w| is_secret_kind(w) || has_glob(w.split('=').next().unwrap_or("")))
    {
        return true;
    }
    if args.contains(&"config")
        && args.contains(&"view")
        && args.iter().any(|w| long_is(w, &["raw"]))
    {
        return true;
    }
    // 객체를 내는 명령이 파일로 대상을 고르면 무엇을 읽는지 글자만으로 알 수 없다.
    let prints_objects = args.iter().any(|w| {
        matches!(*w, "get" | "view-last-applied" | "extract")
            || short_has(w, &['o'])
            || long_is(w, &["output", "template"])
    });
    args.iter().enumerate().any(|(i, w)| {
        if long_is(w, &["raw"]) {
            let path = w
                .split_once('=')
                .map(|(_, v)| v)
                .or(args.get(i + 1).copied())
                .unwrap_or("");
            return path.contains("secret") || path.contains('%') || has_glob(path);
        }
        prints_objects && (short_has(w, &['f', 'k']) || long_is(w, &["filename", "kustomize"]))
    })
}

/// 규칙의 앞부분이 비밀을 **종류 자리에** 적었는가. 네임스페이스 같은 옵션 값이 `secret` 인 것은 아니다.
/// 여기서는 확실할 때만 참이다 — 모르는 옵션은 값을 받는 것으로 보고 다음 낱말을 건너뛴다.
fn prefix_names_secret(prefix: &str) -> bool {
    let plain = prefix.to_lowercase();
    let words = js_words(&plain);
    let Some(args) = cluster_args(&words) else {
        return false;
    };
    let mut places = Vec::new();
    let mut rest = args.iter();
    while let Some(w) = rest.next() {
        if !w.starts_with('-') {
            places.push(*w);
        } else if !w.contains('=') && !matches!(*w, "-a" | "--all-namespaces" | "--raw") {
            rest.next();
        }
    }
    match places.as_slice() {
        ["config", "view", ..] => args.iter().any(|w| long_is(w, &["raw"])),
        ["apply", "view-last-applied", kind, ..] | [_, kind, ..] => is_secret_kind(kind),
        _ => false,
    }
}

/// TS `laneBashAllowed` — claude 판정보다 **좁다**.
pub fn lane_bash_allowed(rules: &[String], command: Option<&str>) -> bool {
    lane_bash_covered(rules, command, true)
}

/// `guard_secrets` 가 참이면 앞부분 규칙(`:*`)은 비밀을 읽는 명령을 열지 않는다. 규칙의 앞부분이 비밀을 종류로 적었거나 명령 전체를
/// 적은 규칙이면 소유자가 그것을 보고 승인한 것이라 그대로 연다.
fn lane_bash_covered(rules: &[String], command: Option<&str>, guard_secrets: bool) -> bool {
    let cmd = command.map(trim_command).unwrap_or("");
    if cmd.is_empty() || has_shell_meta(cmd) {
        return false;
    }
    let reads_secret = guard_secrets && reads_cluster_secret(cmd);
    for rule in rules {
        let Some(inner) = bash_inner(rule) else {
            continue;
        };
        let inner = trim_command(inner);
        if let Some(prefix) = inner.strip_suffix(":*") {
            let prefix = trim_command(prefix);
            if !prefix.is_empty()
                && (cmd == prefix
                    || cmd
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with(' ')))
                && (!reads_secret || prefix_names_secret(prefix))
            {
                return true;
            }
        } else if cmd == inner {
            return true;
        }
    }
    false
}

/// 셸이 나누는 명령 한 조각.
#[derive(Default)]
struct ShellPiece {
    /// 적힌 그대로.
    raw: String,
    /// 따옴표와 이스케이프를 푼 낱말. 따옴표 안의 와일드카드는 셸이 펼치지 않으므로 다른 글자로 바꿔 둔다.
    words: Vec<String>,
    /// `words` 에서 리다이렉션의 대상과 파일 번호를 뺀 것 — 프로그램이 실제로 받는 인자다.
    args: Vec<String>,
    word: Option<String>,
    /// 다음에 끝나는 낱말이 리다이렉션의 대상인가.
    target: bool,
}

impl ShellPiece {
    fn push(&mut self, c: char) {
        self.word.get_or_insert_default().push(c);
    }

    fn push_quoted(&mut self, c: char) {
        self.push(if has_glob(c.encode_utf8(&mut [0; 4])) {
            '_'
        } else {
            c
        });
    }

    fn end_word(&mut self) {
        let Some(word) = self.word.take() else {
            return;
        };
        if !std::mem::take(&mut self.target) {
            self.args.push(word.clone());
        }
        self.words.push(word);
    }

    /// `<`·`>` 앞에 붙은 숫자는 파일 번호이고, 뒤 낱말은 대상이다.
    fn redirect(&mut self) {
        if let Some(word) = self.word.take() {
            if !self.target && !word.bytes().all(|b| b.is_ascii_digit()) {
                self.args.push(word.clone());
            }
            self.words.push(word);
        }
        self.target = true;
    }
}

/// 명령을 `;`·`|`·`&`·줄바꿈·괄호에서 조각으로 나눈다. 리다이렉션은 조각을 끊지 않는다(`get >x pods` 의 `pods` 도 인자다).
/// 셸 문법 전부를 풀지는 않는다 — 치환·변수·중괄호가 든 명령은 Claude Code 가 규칙으로 열지 않는다(2.1.358 실측).
///
/// 주석과 heredoc 본문의 따옴표는 셸에게 따옴표가 아닌데 여기서는 가리지 못한다. 그래서 줄마다 그 줄부터 따옴표 밖으로 보고도 나눈다.
/// 여러 줄 따옴표 안의 글도 명령으로 보게 되어 더 넓게 걸린다.
fn shell_pieces(cmd: &str) -> Vec<ShellPiece> {
    let mut out = Vec::new();
    pieces_until_line_end(cmd, &mut out);
    for (at, _) in cmd.match_indices('\n') {
        pieces_until_line_end(&cmd[at + 1..], &mut out);
    }
    out
}

/// 따옴표 밖의 줄바꿈까지만 나눈다. 그 뒤는 다음 줄에서 시작하는 차례가 본다.
fn pieces_until_line_end(cmd: &str, out: &mut Vec<ShellPiece>) {
    let mut piece = ShellPiece::default();
    let mut quote = None;
    let mut prev = ' ';
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let ends = quote.is_none()
            && match c {
                ';' | '\n' | '(' | ')' | '`' => true,
                // `>|` 는 덮어쓰기 리다이렉션이다.
                '|' => prev != '>',
                // `2>&1`·`&>x` 의 `&` 는 끊지 않는다.
                '&' => !matches!(prev, '<' | '>') && next != Some('>'),
                _ => false,
            };
        if ends {
            piece.end_word();
            out.push(std::mem::take(&mut piece));
            if c == '\n' {
                return;
            }
            prev = c;
            continue;
        }
        piece.raw.push(c);
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None | Some('"'), '\\') => {
                if let Some(escaped) = chars.next() {
                    piece.raw.push(escaped);
                    if escaped != '\n' {
                        piece.push_quoted(escaped);
                    }
                }
            }
            (Some(_), _) => piece.push_quoted(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                piece.word.get_or_insert_default();
            }
            (None, '<' | '>') => piece.redirect(),
            (None, '&' | '|') => piece.end_word(),
            (None, _) if is_js_ws(c) => piece.end_word(),
            (None, _) => piece.push(c),
        }
        prev = c;
    }
    piece.end_word();
    out.push(piece);
}

fn cluster_at(words: &[&str]) -> Option<usize> {
    cluster_args(words).map(|args| words.len() - args.len() - 1)
}

/// 이 조각이 앞부분 규칙(`:*`)에 닿으면서 비밀을 읽을 수 있고, 그 비밀을 승인한 규칙은 없는가.
///
/// 리다이렉션의 대상은 넣고도 빼고도 본다. 빼야 `kubectl >x get …` 이 규칙에 닿고, 넣어 두면 잘못 뺀 낱말이 있어도 놓치지 않는다.
fn piece_reads_unapproved_secret(rules: &[String], piece: &ShellPiece) -> bool {
    words_read_unapproved_secret(rules, &piece.raw, &piece.words)
        || (piece.args.len() != piece.words.len()
            && words_read_unapproved_secret(rules, &piece.raw, &piece.args))
}

fn words_read_unapproved_secret(rules: &[String], raw: &str, words: &[String]) -> bool {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let lower: Vec<&str> = lower.iter().map(String::as_str).collect();
    let Some(at) = cluster_at(&lower) else {
        return false;
    };
    // `xargs` 가 붙이는 인자는 글자만으로 알 수 없다.
    let unknown_args = lower[..at]
        .iter()
        .any(|w| w.rsplit('/').next() == Some("xargs"));
    if !unknown_args && !words_read_cluster_secret(&lower) {
        return false;
    }
    let mut touched = false;
    for inner in rules.iter().filter_map(|r| bash_inner(r)).map(js_trim) {
        let Some(prefix) = inner.strip_suffix(":*") else {
            if js_trim(raw) == inner {
                return false;
            }
            continue;
        };
        let pattern: Vec<String> = shell_pieces(prefix)
            .into_iter()
            .flat_map(|p| p.words)
            .collect();
        if pattern.is_empty() || pattern.len() > words.len() {
            continue;
        }
        let hits = |i: usize| {
            words
                .get(i..i + pattern.len())
                .is_some_and(|w| w == pattern.as_slice())
        };
        if !(0..words.len()).any(hits) {
            continue;
        }
        touched = true;
        // 비밀을 적은 규칙은 이 명령의 `kubectl` 자리에 맞을 때만 승인으로 친다. 뒤쪽 인자로 흉내 낸 것은 아니다.
        let head: Vec<&str> = pattern.iter().map(String::as_str).collect();
        if !unknown_args
            && prefix_names_secret(prefix)
            && cluster_at(&head)
                .and_then(|k| at.checked_sub(k))
                .is_some_and(hits)
        {
            return false;
        }
    }
    touched
}

/// `hook pretool --secrets` — 구독형 턴의 앞부분 규칙이 비밀 읽기까지 열지 않게 막는다. 규칙에 닿지 않는 명령은 결정하지 않는다
/// (하네스의 평소 판정으로 간다). allow 는 내지 않는다.
pub fn decide_secret_hook(raw: &str, rules: &[String]) -> Option<Value> {
    let Ok(input) = serde_json::from_str::<Value>(raw) else {
        return Some(lane_deny(LOOK_GUARD_FAILED_REASON));
    };
    if !looked_at(&input) {
        return None;
    }
    let Some(command) = command_of(&input) else {
        return Some(lane_deny(LOOK_GUARD_FAILED_REASON));
    };
    shell_pieces(command)
        .iter()
        .any(|p| piece_reads_unapproved_secret(rules, p))
        .then(|| lane_deny(SECRET_HOOK_REASON))
}

/// TS `laneToolListed`.
pub fn lane_tool_listed(rules: &[String], tool: &str) -> bool {
    if tool == "Read" {
        return true;
    }
    if LANE_HOOK_TOOLS.contains(&tool) {
        return rules.iter().any(|r| r == tool);
    }
    for rule in rules {
        let name = rule.split('(').next().unwrap_or("");
        if name == tool {
            return true;
        }
        if name.starts_with("mcp__")
            && name.split("__").count() == 2
            && tool
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with("__"))
        {
            return true;
        }
    }
    false
}

fn shell_or(rules: &[String], command: Option<&str>, otherwise: &'static str) -> &'static str {
    if lane_bash_covered(rules, command, false) {
        // 규칙에는 맞는데 막혔다 — 까닭은 비밀뿐이다.
        LANE_HOOK_SECRET_REASON
    } else if command.is_some_and(|c| has_shell_meta(trim_command(c))) {
        LANE_HOOK_SHELL_REASON
    } else {
        otherwise
    }
}

/// TS `decideLaneHook` — `None` = 결정 없음, `Some` = deny. JSON 이 객체가 아니어도 deny 다(TS 는 `null` 에서 throw — 아래 시험 참조).
pub fn decide_lane_hook(raw: &str, rules: &[String]) -> Option<Value> {
    let Ok(input) = serde_json::from_str::<Value>(raw) else {
        return Some(lane_deny(LANE_HOOK_DENY_REASON));
    };
    let tool = str_field(&input, "tool_name").unwrap_or("");
    if tool.is_empty() {
        return Some(lane_deny(LANE_HOOK_DENY_REASON));
    }
    if tool == "Bash" {
        let command = command_of(&input);
        if lane_bash_allowed(rules, command) {
            return None;
        }
        return Some(lane_deny(shell_or(rules, command, LANE_HOOK_DENY_REASON)));
    }
    if lane_tool_listed(rules, tool) {
        None
    } else {
        Some(lane_deny(LANE_HOOK_DENY_REASON))
    }
}

fn rule_words(rules: &[String]) -> Vec<Vec<&str>> {
    let mut out = Vec::new();
    for rule in rules {
        let Some(inner) = bash_inner(rule) else {
            continue;
        };
        let mut inner = js_trim(inner);
        if let Some(p) = inner.strip_suffix(":*") {
            inner = js_trim(p);
        }
        let words = js_words(inner);
        if !words.is_empty() {
            out.push(words);
        }
    }
    out
}

/// TS `touchesApprovedRule` — codex 규칙 맞춤보다 **넓게** 본다.
pub fn touches_approved_rule(rules: &[String], command: Option<&str>) -> bool {
    let cmd = command.unwrap_or("");
    if js_trim(cmd).is_empty() {
        return false;
    }
    let patterns = rule_words(rules);
    if patterns.is_empty() {
        return false;
    }
    let stripped: String = cmd
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    stripped.split(is_shell_meta).map(js_words).any(|words| {
        patterns
            .iter()
            .any(|p| p.len() <= words.len() && words.windows(p.len()).any(|w| w == p.as_slice()))
    })
}

/// TS `decideTailHook`.
pub fn decide_tail_hook(raw: &str, rules: &[String], reach: &[String]) -> Option<Value> {
    let Ok(input) = serde_json::from_str::<Value>(raw) else {
        return Some(lane_deny(LANE_HOOK_DENY_REASON));
    };
    let tool = str_field(&input, "tool_name").unwrap_or("");
    if tool.is_empty() {
        return Some(lane_deny(LANE_HOOK_DENY_REASON));
    }
    if tool != "Bash" {
        return None;
    }
    let command = command_of(&input);
    if lane_bash_allowed(rules, command) {
        return None;
    }
    let all: Vec<String> = reach.iter().chain(rules.iter()).cloned().collect();
    if !touches_approved_rule(&all, command) {
        return None;
    }
    Some(lane_deny(shell_or(rules, command, LANE_HOOK_TAIL_REASON)))
}

pub fn post_tool_output(text: &str) -> Value {
    json!({ "hookSpecificOutput": { "hookEventName": "PostToolUse", "additionalContext": text } })
}

/// TS `notifyGateLine`.
pub fn notify_gate_line(raw: &str, now_ms: f64) -> Option<String> {
    let input: Value = serde_json::from_str(raw).ok()?;
    if str_field(&input, "notification_type") != Some("permission_prompt") {
        return None;
    }
    Some(format!("{}\n", now_ms.floor() as i64))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionKind {
    RmVariablePath,
    AskUserQuestion,
    Other,
}

impl PermissionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionKind::RmVariablePath => "rm_variable_path",
            PermissionKind::AskUserQuestion => "ask_user_question",
            PermissionKind::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionClass {
    pub tool: String,
    pub kind: PermissionKind,
    pub program: Option<String>,
}

/// TS `variablePathRm`.
pub fn variable_path_rm(command: &str) -> bool {
    VARIABLE_PATH_RM.is_match(command)
}

/// TS `classifyPermissionRequest` — 기록에는 명령 전문을 남기지 않는다(첫 낱말만).
pub fn classify_permission_request(raw: &str) -> Option<PermissionClass> {
    let input: Value = serde_json::from_str(raw).ok()?;
    let tool = str_field(&input, "tool_name")?.to_string();
    if tool == "AskUserQuestion" {
        return Some(PermissionClass {
            tool,
            kind: PermissionKind::AskUserQuestion,
            program: None,
        });
    }
    if tool == "Bash"
        && let Some(command) = command_of(&input)
    {
        let program = PROGRAM_HEAD
            .captures(command)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string());
        let kind = if variable_path_rm(command) {
            PermissionKind::RmVariablePath
        } else {
            PermissionKind::Other
        };
        return Some(PermissionClass {
            tool,
            kind,
            program,
        });
    }
    Some(PermissionClass {
        tool,
        kind: PermissionKind::Other,
        program: None,
    })
}

fn permission_deny(message: &str) -> Value {
    json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": { "behavior": "deny", "message": message } } })
}

/// TS `decidePermissionHook` — `prior_denials` 는 이 턴에서 이미 낸 거절 수. 결정 없음이면 `.1` 이 `None`.
pub fn decide_permission_hook(
    raw: &str,
    prior_denials: u32,
) -> Option<(PermissionClass, Option<Value>)> {
    let c = classify_permission_request(raw)?;
    let decision = match c.kind {
        PermissionKind::Other => None,
        _ if prior_denials + 1 >= PERMISSION_STOP_AFTER => {
            Some(permission_deny(PERMISSION_STOP_REASON))
        }
        PermissionKind::RmVariablePath => Some(permission_deny(PERMISSION_RM_REASON)),
        PermissionKind::AskUserQuestion => Some(permission_deny(PERMISSION_ASK_REASON)),
    };
    Some((c, decision))
}

/// TS `countTurnDenials` — 그날 기록에서 이 턴이 낸 거절 수. 깨진 줄은 세지 않는다.
pub fn count_turn_denials(jsonl: &str, turn: &str) -> u32 {
    jsonl
        .split('\n')
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| {
            str_field(r, "turn") == Some(turn)
                && str_field(r, "event") == Some("decided")
                && str_field(r, "decision") == Some("deny")
        })
        .count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    fn bash(cmd: &str) -> String {
        json!({ "tool_name": "Bash", "tool_input": { "command": cmd } }).to_string()
    }

    const K: &str = "kubectl --kubeconfig /x --context rc get pods";

    fn reason(v: &Value) -> &str {
        v["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
    }

    #[test]
    fn only_what_a_shell_drops_is_trimmed_from_a_command() {
        for r in [rules(&["Bash(make test)"]), rules(&["Bash(make test:*)"])] {
            for same in ["make test", " \tmake test \n"] {
                assert!(lane_bash_allowed(&r, Some(same)), "{same:?}");
            }
            for other in [
                "make test\u{2028}",
                "make test\u{a0}",
                "make test\r",
                "\u{feff}make test",
            ] {
                assert!(!lane_bash_allowed(&r, Some(other)), "{other:?}");
            }
        }
    }

    #[test]
    fn pretool_allows_only_granted_exact_command() {
        let raw = json!({ "tool_name": "Bash", "tool_input": { "command": K }, "cwd": "/w", "tool_use_id": "tu1" }).to_string();
        let mut seen = None;
        let out = decide_hook(&raw, |name, args| {
            seen = Some((name.to_string(), args));
            Some(ToolReply {
                ok: true,
                text: json!({ "allow": true, "grantId": "abcdef0123456789" }).to_string(),
            })
        })
        .unwrap();
        let (name, args) = seen.unwrap();
        assert_eq!(name, "command.check");
        assert_eq!(
            args,
            json!({ "command": K, "cwd": "/w", "toolUseId": "tu1" })
        );
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "allow");
        assert_eq!(
            reason(&out),
            "harkroom: owner-approved exact command (grant abcdef01)"
        );
    }

    #[test]
    fn pretool_silent_on_everything_else() {
        let yes = || {
            Some(ToolReply {
                ok: true,
                text: json!({ "allow": true, "grantId": "g" }).to_string(),
            })
        };
        // 셸 이어 붙이기는 소켓도 열지 않는다.
        assert!(
            decide_hook(
                &bash("kubectl --kubeconfig /x --context rc get pods && rm x"),
                |_, _| panic!("asked")
            )
            .is_none()
        );
        assert!(decide_hook("not json", |_, _| panic!("asked")).is_none());
        assert!(decide_hook("null", |_, _| panic!("asked")).is_none());
        assert!(
            decide_hook(&json!({ "tool_name": "Read" }).to_string(), |_, _| panic!(
                "asked"
            ))
            .is_none()
        );
        assert!(decide_hook(&bash(K), |_, _| None).is_none());
        assert!(
            decide_hook(&bash(K), |_, _| Some(ToolReply {
                ok: false,
                text: "{}".into()
            }))
            .is_none()
        );
        assert!(
            decide_hook(&bash(K), |_, _| Some(ToolReply {
                ok: true,
                text: json!({ "allow": false }).to_string()
            }))
            .is_none()
        );
        assert!(
            decide_hook(&bash(K), |_, _| Some(ToolReply {
                ok: true,
                text: json!({ "allow": true }).to_string()
            }))
            .is_none()
        );
        assert!(
            decide_hook(&bash(K), |_, _| Some(ToolReply {
                ok: true,
                text: "null".into()
            }))
            .is_none()
        );
        assert!(decide_hook(&bash(K), |_, _| yes()).is_some());
    }

    #[test]
    fn lane_bash_is_narrow() {
        let r = rules(&[
            "Bash(gh pr view:*)",
            "Bash(git status)",
            "Bash()",
            "WebFetch",
        ]);
        assert!(lane_bash_allowed(&r, Some("gh pr view")));
        assert!(lane_bash_allowed(&r, Some("  gh pr view 12  ")));
        assert!(!lane_bash_allowed(&r, Some("gh pr viewer")));
        assert!(!lane_bash_allowed(&r, Some("gh pr view 1 2>&1")));
        assert!(!lane_bash_allowed(&r, Some("gh pr view\t1")));
        assert!(lane_bash_allowed(&r, Some("git status")));
        assert!(!lane_bash_allowed(&r, Some("git status -s")));
        assert!(!lane_bash_allowed(&r, None));
        assert!(!lane_bash_allowed(&r, Some("   ")));
        assert!(!lane_bash_allowed(&rules(&["Bash(:*)"]), Some("x")));
    }

    #[test]
    fn prefix_rule_does_not_open_cluster_secrets() {
        let r = rules(&[
            "Bash(kubectl --context c get:*)",
            "Bash(kubectl get secret one)",
        ]);
        for ok in [
            "get pods -A -o wide",
            "get pods,services -n demo -ojson",
            "get deploy/web -l app=secret",
            "get externalsecrets.external-secrets.io",
            "get pods -o custom-columns=N:.spec.containers[*].name",
            "get --raw /api/v1/namespaces/demo/pods",
        ] {
            let c = format!("kubectl --context c {ok}");
            assert!(lane_bash_allowed(&r, Some(&c)), "{c}");
            assert!(decide_lane_hook(&bash(&c), &r).is_none(), "{c}");
        }
        for no in [
            "get secret",
            "get secrets -A -o yaml",
            "get Secret/one -o json",
            "get pods,secrets",
            "get secrets.v1. one",
            "get \"sec\"rets",
            "get 'pods,secret' -n demo",
            "get secret?",
            "get --raw /api/v1/secrets",
            "get --raw=/api/v1/%73ecrets",
            "get -f x.yaml -o yaml",
            "get -Rfx.yaml",
            "get --filename=x.yaml",
            "get -k .",
        ] {
            let c = format!("kubectl --context c {no}");
            assert!(!lane_bash_allowed(&r, Some(&c)), "{c}");
            assert_eq!(
                reason(&decide_lane_hook(&bash(&c), &r).unwrap()),
                LANE_HOOK_SECRET_REASON,
                "{c}"
            );
            assert!(decide_tail_hook(&bash(&c), &r, &r).is_some(), "{c}");
        }
        // 비밀을 적어 승인한 규칙은 그대로다.
        assert!(lane_bash_allowed(&r, Some("kubectl get secret one")));
        assert!(!lane_bash_allowed(&r, Some("kubectl get secret two")));
        let named = rules(&["Bash(kubectl get secret -n demo:*)"]);
        assert!(lane_bash_allowed(
            &named,
            Some("kubectl get secret -n demo one")
        ));
    }

    #[test]
    fn cluster_secrets_stay_closed_under_wider_rules() {
        let allowed = |rule: &str, cmd: &str| lane_bash_allowed(&rules(&[rule]), Some(cmd));
        for (rule, cmd) in [
            ("Bash(kubectl get:*)", "kubectl get -*"),
            ("Bash(kubectl get:*)", "kubectl get --file*"),
            ("Bash(kubectl get:*)", "kubectl get *=x.yaml"),
            (
                "Bash(kubectl -n secret get:*)",
                "kubectl -n secret get secrets",
            ),
            (
                "Bash(kubectl get -n secret:*)",
                "kubectl get -n secret secrets",
            ),
            (
                "Bash(kubectl get -f a.yaml:*)",
                "kubectl get -f a.yaml -o yaml",
            ),
            ("Bash(k3s kubectl get:*)", "k3s kubectl get secrets"),
            (
                "Bash(/opt/bin/kubectl get:*)",
                "/opt/bin/kubectl get secrets",
            ),
            ("Bash(oc extract:*)", "oc extract secret/one --to=-"),
            (
                "Bash(kubectl label:*)",
                "kubectl label secret one a=b --dry-run=client -o yaml",
            ),
            (
                "Bash(kubectl label:*)",
                "kubectl label -f x.yaml a=b --dry-run=client -oyaml",
            ),
            ("Bash(kubectl --context c:*)", "kubectl --context c *"),
            ("Bash(kubectl config view:*)", "kubectl config view --raw"),
            (
                "Bash(kubectl config view:*)",
                "kubectl config view --minify --raw=true",
            ),
        ] {
            assert!(!allowed(rule, cmd), "{rule} / {cmd}");
        }
        for (rule, cmd) in [
            ("Bash(k3s kubectl get:*)", "k3s kubectl get pods -A"),
            (
                "Bash(kubectl config view:*)",
                "kubectl config view --minify",
            ),
            (
                "Bash(kubectl config view --raw:*)",
                "kubectl config view --raw --minify",
            ),
            ("Bash(kubectl apply:*)", "kubectl apply -f x.yaml"),
            (
                "Bash(kubectl label:*)",
                "kubectl label pods one a=b -o yaml",
            ),
            (
                "Bash(kubectl -n demo get secret:*)",
                "kubectl -n demo get secret one -o yaml",
            ),
            (
                "Bash(kubectl get -A secrets:*)",
                "kubectl get -A secrets -o name",
            ),
            (
                "Bash(kubectl get -f a.yaml -o yaml)",
                "kubectl get -f a.yaml -o yaml",
            ),
            ("Bash(ls:*)", "ls secrets *"),
        ] {
            assert!(allowed(rule, cmd), "{rule} / {cmd}");
        }
    }

    #[test]
    fn subscription_prefix_rules_do_not_open_cluster_secrets() {
        let denied = |rule: &[&str], cmd: &str| decide_secret_hook(&bash(cmd), &rules(rule));
        let get = &["Bash(kubectl get:*)"][..];
        for cmd in [
            "kubectl get secrets -o yaml",
            "kubectl  get   secrets",
            "kubectl get secrets | head",
            "kubectl get secrets|head",
            "kubectl get pods; kubectl get secrets",
            "kubectl get pods\nkubectl get secrets",
            "kubectl get pods && kubectl get secrets",
            "(kubectl get secrets)",
            "if true; then kubectl get secrets; fi",
            "kubectl get sec\\rets",
            "kubectl get s\"ecret\"s",
            "kubectl get 'secrets'",
            "kubectl get \\\n secrets",
            "kubectl get sec\\\nrets",
            "kubectl get secrets > out.txt",
            "kubectl get > out.txt secrets",
            "kubectl get 2>&1 secrets",
            "kubectl get &> out.txt secrets",
            "timeout 5 kubectl get secrets",
            "command kubectl get secrets",
            "LANG=C kubectl get secrets",
            "echo secrets | xargs kubectl get",
            "kubectl get pods -o name | /usr/bin/xargs -n1 kubectl get",
            "kubectl get -f - <<< x",
            "kubectl get s?crets",
            "kubectl get -*",
            "kubectl get -o jsonpath='{.items[*].data}' secrets",
            "kubectl get -o jsonpath='{\"a;b\"}' secrets",
            "kubectl get pods\\; secrets",
            "kubectl get --raw '/api/v1/secrets'",
            "echo hi # don't\nkubectl get secrets",
            "kubectl get pods # it's\nkubectl get secrets -o yaml",
            "cat <<'EOF'\nit's\nEOF\nkubectl get secrets -o yaml",
            "echo hi # say \"\nkubectl get \\\n secrets",
            "echo hi # it's\necho \"a\nb\"; kubectl get secrets",
            "kubectl >out get secrets",
            "kubectl 2>/dev/null get secrets",
            "kubectl 2>&1 get secrets",
            "kubectl get >| out secrets",
            "kubectl >| out get secrets",
            "kubectl <<< x get secrets",
        ] {
            let d = denied(get, cmd).unwrap_or_else(|| panic!("{cmd}"));
            assert_eq!(reason(&d), SECRET_HOOK_REASON);
        }
        for cmd in [
            "kubectl get pods -A",
            "kubectl get pods | grep secret",
            "kubectl get pods; echo secrets",
            "kubectl get pods -o jsonpath='{range .items[*]}{.metadata.name}{end}'",
            "kubectl get pods -o jsonpath=\"{.items[?(@.a==1)].b}\" 2>&1 | head -5",
            "kubectl get pods 2>/dev/null || true",
            "kubectl get pods # don't\nkubectl get nodes -o wide",
            "cat <<'EOF'\nit's\nEOF\nkubectl get pods >| out.txt",
            "echo kubectl",
            "ls secrets *",
            "",
            // 규칙에 닿지 않으면 하네스의 평소 판정에 맡긴다.
            "kubectl describe secrets",
            "kubectl --context other get secrets",
        ] {
            assert!(denied(get, cmd).is_none(), "{cmd}");
        }
        let monitor =
            json!({ "tool_name": "Monitor", "tool_input": { "command": "kubectl get secrets" } });
        assert!(decide_secret_hook(&monitor.to_string(), &rules(get)).is_some());
        assert!(decide_secret_hook(r#"{"tool_name":"Read"}"#, &rules(get)).is_none());
        assert!(decide_secret_hook("{", &rules(get)).is_some());
        assert!(decide_secret_hook(r#"{"tool_name":"Bash"}"#, &rules(get)).is_some());
    }

    #[test]
    fn approved_cluster_secrets_stay_open_in_subscription_turns() {
        let denied = |rule: &[&str], cmd: &str| decide_secret_hook(&bash(cmd), &rules(rule));
        let both = &[
            "Bash(kubectl -n demo get:*)",
            "Bash(kubectl -n demo get secret one -o yaml)",
        ][..];
        assert!(denied(both, "kubectl -n demo get secret one -o yaml").is_none());
        assert!(denied(both, "kubectl -n demo get secret one -o yaml | wc -l").is_none());
        assert!(denied(both, "kubectl -n demo get secret two -o yaml").is_some());
        assert!(denied(both, "kubectl -n demo get secret 'one -o yaml'").is_some());
        assert!(
            denied(
                both,
                "kubectl -n demo get secret one -o yaml; kubectl -n demo get secret two"
            )
            .is_some()
        );
        let named = &[
            "Bash(kubectl -n demo get:*)",
            "Bash(kubectl -n dev get secret:*)",
        ][..];
        assert!(denied(named, "kubectl -n dev get secret one").is_none());
        assert!(denied(named, "timeout 5 kubectl -n dev get secret one").is_none());
        assert!(
            denied(
                named,
                "kubectl -n demo get secrets kubectl -n dev get secret"
            )
            .is_some()
        );
    }

    #[test]
    fn lane_tool_listing() {
        let r = rules(&[
            "WebFetch(domain:x.com)",
            "WebSearch",
            "mcp__harkroom",
            "mcp__a__b",
            "Glob(src/**)",
        ]);
        assert!(lane_tool_listed(&r, "Read"));
        assert!(lane_tool_listed(&r, "WebSearch"));
        assert!(
            !lane_tool_listed(&r, "WebFetch"),
            "웹 도구는 맨 이름 규칙만"
        );
        assert!(lane_tool_listed(&r, "mcp__harkroom__message_post"));
        assert!(!lane_tool_listed(&r, "mcp__harkroomx__y"));
        assert!(lane_tool_listed(&r, "mcp__a__b"));
        assert!(
            !lane_tool_listed(&r, "mcp__a__b__c"),
            "mcp__a__b 는 서버 접두가 아니다"
        );
        assert!(lane_tool_listed(&r, "Glob"));
        assert!(!lane_tool_listed(&r, "Write"));
    }

    #[test]
    fn lane_hook_decisions() {
        let r = rules(&["Bash(gh pr view:*)", "mcp__harkroom"]);
        assert!(decide_lane_hook(&bash("gh pr view 3"), &r).is_none());
        assert_eq!(
            reason(&decide_lane_hook(&bash("gh pr view 3 | cat"), &r).unwrap()),
            LANE_HOOK_SHELL_REASON
        );
        assert_eq!(
            reason(&decide_lane_hook(&bash("ls"), &r).unwrap()),
            LANE_HOOK_DENY_REASON
        );
        assert!(
            decide_lane_hook(&json!({ "tool_name": "mcp__harkroom__x" }).to_string(), &r).is_none()
        );
        assert!(decide_lane_hook(&json!({ "tool_name": "Write" }).to_string(), &r).is_some());
        for bad in [
            "{",
            "null",
            "[]",
            "5",
            "{}",
            r#"{"tool_name":""}"#,
            r#"{"tool_name":3}"#,
        ] {
            assert_eq!(
                reason(&decide_lane_hook(bad, &r).unwrap()),
                LANE_HOOK_DENY_REASON,
                "{bad}"
            );
        }
        assert_eq!(
            decide_lane_hook("{", &r).unwrap()["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }

    #[test]
    fn touches_rule_broadly() {
        let r = rules(&["Bash(gh pr merge:*)"]);
        for c in [
            "gh pr merge 1",
            "\"gh\" pr merge 1",
            "FOO=1 gh pr merge 1",
            "bash -lc 'gh pr merge 1'",
            "ls && gh pr merge 1",
            "echo $(gh pr merge 1)",
        ] {
            assert!(touches_approved_rule(&r, Some(c)), "{c}");
        }
        assert!(!touches_approved_rule(&r, Some("gh pr view 1")));
        assert!(!touches_approved_rule(&r, Some("  ")));
        assert!(!touches_approved_rule(
            &rules(&["Read"]),
            Some("gh pr merge")
        ));
    }

    #[test]
    fn tail_hook_decisions() {
        let here = rules(&["Bash(gh pr view:*)"]);
        let reach = rules(&["Bash(gh pr merge:*)"]);
        assert!(decide_tail_hook(&bash("gh pr view 1"), &here, &reach).is_none());
        assert_eq!(
            reason(&decide_tail_hook(&bash("gh pr merge 1"), &here, &reach).unwrap()),
            LANE_HOOK_TAIL_REASON
        );
        assert_eq!(
            reason(&decide_tail_hook(&bash("x; gh pr merge 1"), &here, &reach).unwrap()),
            LANE_HOOK_SHELL_REASON
        );
        // 이 채널 규칙의 꼬리도 막힌다(reach 를 빠뜨려도).
        assert!(decide_tail_hook(&bash("sudo gh pr view 1"), &here, &[]).is_some());
        assert!(decide_tail_hook(&bash("ls"), &here, &reach).is_none());
        assert!(
            decide_tail_hook(&json!({ "tool_name": "Write" }).to_string(), &here, &reach).is_none()
        );
        assert!(decide_tail_hook("{", &here, &reach).is_some());
        assert!(decide_tail_hook("{}", &here, &reach).is_some());
    }

    #[test]
    fn notify_line_only_for_permission_prompt() {
        assert_eq!(
            notify_gate_line(r#"{"notification_type":"permission_prompt"}"#, 1234.9),
            Some("1234\n".into())
        );
        assert_eq!(
            notify_gate_line(r#"{"notification_type":"idle_prompt"}"#, 1.0),
            None
        );
        assert_eq!(notify_gate_line("null", 1.0), None);
        assert_eq!(notify_gate_line("{", 1.0), None);
    }

    #[test]
    fn variable_path_rm_shapes() {
        for c in [
            "rm -rf $DIR/x",
            "cd a; rm \"$P/sub\"",
            "for f in *; do rm $f; done",
            "if x; then\nrm -r ${A}/${B}\nfi",
            "find . | xargs rm $X",
            "sudo rm $Y",
            "command rm -f $Z",
            "(rm $Q)",
        ] {
            assert!(variable_path_rm(c), "{c}");
        }
        for c in [
            "rm -rf /tmp/x",
            "echo rm $x",
            "rm x; echo $y",
            "undo rm $x",
            "dorm $x",
        ] {
            assert!(!variable_path_rm(c), "{c}");
        }
    }

    #[test]
    fn permission_hook_decisions() {
        let c = classify_permission_request(&bash("  rm -rf $T/x")).unwrap();
        assert_eq!(
            (c.kind, c.program.as_deref()),
            (PermissionKind::RmVariablePath, Some("rm"))
        );
        let c = classify_permission_request(&bash("$(x)")).unwrap();
        assert_eq!((c.kind, c.program), (PermissionKind::Other, None));
        let long = "a".repeat(70);
        assert_eq!(
            classify_permission_request(&bash(&long))
                .unwrap()
                .program
                .unwrap()
                .len(),
            64
        );
        assert!(classify_permission_request("null").is_none());
        assert!(classify_permission_request("{}").is_none());
        assert_eq!(
            classify_permission_request(r#"{"tool_name":"Bash"}"#)
                .unwrap()
                .kind,
            PermissionKind::Other
        );

        let ask = json!({ "tool_name": "AskUserQuestion" }).to_string();
        let msg = |d: &Value| {
            d["hookSpecificOutput"]["decision"]["message"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let (_, d) = decide_permission_hook(&ask, 0).unwrap();
        assert_eq!(msg(&d.unwrap()), PERMISSION_ASK_REASON);
        let (_, d) = decide_permission_hook(&bash("rm $X"), 1).unwrap();
        assert_eq!(msg(&d.unwrap()), PERMISSION_RM_REASON);
        let (_, d) = decide_permission_hook(&bash("rm $X"), 2).unwrap();
        assert_eq!(msg(&d.unwrap()), PERMISSION_STOP_REASON);
        let (c, d) = decide_permission_hook(&bash("ls"), 5).unwrap();
        assert_eq!((c.kind.as_str(), d), ("other", None));
    }

    #[test]
    fn counts_turn_denials() {
        let log = [
            json!({ "turn": "t1", "event": "decided", "decision": "deny" }).to_string(),
            json!({ "turn": "t1", "event": "decided", "decision": "none" }).to_string(),
            json!({ "turn": "t2", "event": "decided", "decision": "deny" }).to_string(),
            json!({ "turn": "t1", "event": "hook_error" }).to_string(),
            "{broken".to_string(),
            "null".to_string(),
            json!({ "turn": "t1", "event": "decided", "decision": "deny" }).to_string(),
        ]
        .join("\n");
        assert_eq!(count_turn_denials(&log, "t1"), 2);
        assert_eq!(count_turn_denials("", "t1"), 0);
    }

    /// TS `hookCli.test.ts`·`permissionHook.test.ts` 의 사례를 그대로 옮긴 대조.
    #[test]
    fn ts_parity_cases() {
        let rules_ = rules(&[
            "Bash(gh pr list -R cli/cli --limit 3)",
            "Bash(kubectl --context lab get:*)",
        ]);
        assert!(
            decide_tail_hook(&bash("gh pr list -R cli/cli --limit 3"), &rules_, &rules_).is_none()
        );
        assert!(
            decide_tail_hook(&bash("kubectl --context lab get pods -A"), &rules_, &rules_)
                .is_none()
        );
        for c in ["ls -la", "gh issue list", "cat a.txt | wc -l"] {
            assert!(
                decide_tail_hook(&bash(c), &rules_, &rules_).is_none(),
                "{c}"
            );
        }
        assert!(
            decide_tail_hook(
                &json!({ "tool_name": "apply_patch", "tool_input": {} }).to_string(),
                &rules_,
                &rules_
            )
            .is_none()
        );
        assert_eq!(
            reason(
                &decide_tail_hook(
                    &bash("gh pr list -R cli/cli --limit 3 https://example.com"),
                    &rules_,
                    &rules_
                )
                .unwrap()
            ),
            LANE_HOOK_TAIL_REASON
        );
        for c in [
            "\"gh\" pr list -R cli/cli --limit 3",
            "bash -lc 'gh pr list -R cli/cli --limit 3'",
            "FOO=1 gh pr list -R cli/cli --limit 3",
            "gh  pr  list -R cli/cli --limit 3 x",
            "true && gh pr list -R cli/cli --limit 3",
            "gh pr list -R cli/cli --limit 3 > out.txt",
            "kubectl --context lab get pods; id",
        ] {
            assert!(
                decide_tail_hook(&bash(c), &rules_, &rules_).is_some(),
                "{c}"
            );
        }
        assert_eq!(
            reason(
                &decide_tail_hook(
                    &bash("gh pr list -R cli/cli --limit 3 > out.txt"),
                    &rules_,
                    &rules_
                )
                .unwrap()
            ),
            LANE_HOOK_SHELL_REASON
        );
        assert!(decide_tail_hook("not json", &rules_, &rules_).is_some());
        assert!(
            decide_tail_hook(&json!({ "tool_input": {} }).to_string(), &rules_, &rules_).is_some()
        );
        assert!(decide_tail_hook(&bash("gh pr list -R cli/cli --limit 3 x"), &[], &[]).is_none());
        assert!(!touches_approved_rule(
            &rules(&["Read", "mcp__github"]),
            Some("gh pr list")
        ));

        let a = rules(&["Bash(gh pr list -R cli/cli --limit 3)"]);
        let b = rules(&["Bash(gh run list -R cli/cli --limit 5)"]);
        let union: Vec<String> = a.iter().chain(b.iter()).cloned().collect();
        assert!(decide_tail_hook(&bash("gh pr list -R cli/cli --limit 3"), &b, &union).is_some());
        assert!(decide_tail_hook(&bash("gh run list -R cli/cli --limit 5"), &b, &union).is_none());
        assert!(
            decide_tail_hook(
                &bash("gh run list -R cli/cli --limit 5 --json name"),
                &b,
                &union
            )
            .is_some()
        );
        assert!(decide_tail_hook(&bash("gh run list -R cli/cli --limit 5 x"), &b, &[]).is_some());

        assert!(lane_tool_listed(&rules(&["WebFetch"]), "WebFetch"));
        assert!(!lane_tool_listed(
            &rules(&["WebFetch(domain:example.com)"]),
            "WebFetch"
        ));
        assert!(!lane_bash_allowed(
            &rules(&["Bash(git status:*)"]),
            Some("git statusx")
        ));

        for c in [
            "rm -rf $P/x",
            "cd /a && rm -f \"$D\"/*",
            "for b in a; do rm -rf $P/$b; done",
            "x; rm ${A}/${B}",
        ] {
            assert!(variable_path_rm(c), "{c}");
        }
        for c in [
            "rm -rf /tmp/x",
            "echo $P; rm -rf /tmp/x",
            "git rm --cached file",
            "npm run rmdir $X",
            "rm a | grep $X",
        ] {
            assert!(!variable_path_rm(c), "{c}");
        }
        assert!(
            decide_permission_hook(&bash("rm -rf /tmp/literal/dir"), 0)
                .unwrap()
                .1
                .is_none()
        );
    }
}
