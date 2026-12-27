//! `hook pretool --codex` 의 판정 — TS 옛 Node 오퍼레이터(P3 에서 지움)의 `src/codexHook.ts` 와 shared `providerLane.ts` 의
//! `parseCodexRulesFile`·`decodeCodexHookSpec` 이식(s21b-3d-3b-2b).
//!
//! - 그 턴 채널의 규칙으로 판정한다(`decide_tail_hook` 그대로). 합집합은 러너가 준 값과 **지금 규칙 파일**을 함께 본다.
//! - 판정을 통과해 **밖으로 나갈** 명령(그 턴 규칙에 맞는 셸 명령)만 실행 위치를 본다: codex 대화 기록 꼬리에서 그 호출 한 줄을
//!   찾아, 실행 폴더가 턴의 작업 폴더와 같을 때만 통과한다. 기록을 못 읽거나 줄이 하나가 아니면 막는다.
//! - 규칙 밖 명령은 판단하지 않는다(codex 샌드박스 안에서 돈다).
//!
//! TS 보다 좁은 곳: 상대 `workdir` 는 글자로 접은 경로(`path.join`)와 실제로 따라간 경로가 **둘 다** 작업 폴더여야 통과한다
//! (TS 는 글자로 접은 쪽만 본다 — `sub/..` 의 `sub` 가 심링크면 두 값이 갈린다).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use regex::Regex;
use serde_json::Value;

use crate::hook_cli::{LANE_HOOK_DENY_REASON, decide_tail_hook, lane_bash_allowed, lane_deny};
use crate::local_mcp::js_trim;

/// 대화 기록에서 읽는 꼬리의 상한.
pub const CODEX_TRANSCRIPT_TAIL_BYTES: u64 = 8 * 1024 * 1024;

/// 규칙 파일 자리 — 러너(`codexRulesPath`)와 같은 값.
pub const CODEX_RULES_RELATIVE: &str = "rules/harkroom.rules";

/// shared `CODEX_HOOK_SPEC_ENV`.
pub const CODEX_HOOK_SPEC_ENV: &str = "HARKROOM_CODEX_HOOK";

pub const CODEX_HOOK_WORKDIR_REASON: &str = "harkroom: an owner-approved command runs only in this turn's working folder. Run it again without a different working directory (workdir).";

/// shared `CODEX_RULE_WORD`.
static CODEX_RULE_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_./@=:+%-]+$").expect("정규식"));
static PREFIX_RULE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^prefix_rule\(pattern = \[(.*)\], decision = "allow"\)$"#).expect("정규식")
});
/// shared `LANE_HOOK_RULE`(hook_run 과 같은 식).
static LANE_HOOK_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^[A-Za-z_][A-Za-z0-9_]*(\(.*\))?$").expect("정규식"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexHookSpec {
    pub rules: Vec<String>,
    pub reach: Vec<String>,
    pub codex_home: String,
}

/// shared `parseCodexRulesFile` — 러너가 쓴 꼴 말고 다른 줄이 하나라도 있으면 `None`(부르는 쪽이 막는다).
pub fn parse_codex_rules_file(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let line = js_trim(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let m = PREFIX_RULE_LINE.captures(line)?;
        let mut words = Vec::new();
        for part in m.get(1).map_or("", |g| g.as_str()).split(", ") {
            let w: Value = serde_json::from_str(part).ok()?;
            let w = w.as_str()?;
            if !CODEX_RULE_WORD.is_match(w) {
                return None;
            }
            words.push(w.to_string());
        }
        if words.is_empty() {
            return None;
        }
        out.push(format!("Bash({})", words.join(" ")));
    }
    Some(out)
}

/// shared `decodeCodexHookSpec` — 풀지 못하면 `None`(부르는 쪽이 막는다).
pub fn decode_codex_hook_spec(value: &str) -> Option<CodexHookSpec> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let engine = GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let bytes = engine.decode(value).ok()?;
    let p: Value = serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok()?;
    let list = |k: &str| -> Option<Vec<String>> {
        p.get(k)?
            .as_array()?
            .iter()
            .map(|r| {
                r.as_str()
                    .filter(|s| LANE_HOOK_RULE.is_match(s))
                    .map(str::to_string)
            })
            .collect()
    };
    let rules = list("rules")?;
    let reach = list("reach")?;
    let codex_home = p.get("codexHome")?.as_str()?;
    if !codex_home.starts_with('/') {
        return None;
    }
    Some(CodexHookSpec {
        rules,
        reach,
        codex_home: codex_home.to_string(),
    })
}

/// TS `hookMain` 의 codex 갈래 — 턴 env 값이 있으면 그것을 풀고(못 풀면 `None` = 막기), 없으면 `CODEX_HOME` 이 절대 경로일 때
/// 채널 규칙 없는 판정(규칙 파일의 명령에 닿으면 막고 그 밖은 넘김).
pub fn codex_spec_from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<CodexHookSpec> {
    match env(CODEX_HOOK_SPEC_ENV).filter(|v| !v.is_empty()) {
        Some(raw) => decode_codex_hook_spec(&raw),
        None => env("CODEX_HOME")
            // 절대 경로만 — 유닉스 `/…`, Windows `C:\\…`(드라이브 없는 `\\…` 는 절대가 아니다).
            .filter(|h| Path::new(h).is_absolute())
            .map(|h| CodexHookSpec {
                rules: vec![],
                reach: vec![],
                codex_home: h,
            }),
    }
}

/// 규칙 파일을 지금 읽은 승인 규칙. 파일이 없으면 빈 목록, 읽었는데 꼴이 다르거나 못 읽으면 `None`(막는다).
fn rules_file_now(codex_home: &str) -> Option<Vec<String>> {
    match std::fs::read(Path::new(codex_home).join(CODEX_RULES_RELATIVE)) {
        Ok(b) => parse_codex_rules_file(&String::from_utf8_lossy(&b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(vec![]),
        Err(_) => None,
    }
}

/// 파일 끝 `max` 바이트. 앞이 잘렸으면 첫 (잘린) 줄을 버린다(줄바꿈이 없으면 TS 처럼 그대로 둔다).
fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let start = size.saturating_sub(max);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(size - start).read_to_end(&mut buf)?;
    let body = if start == 0 {
        &buf[..]
    } else {
        match buf.iter().position(|&b| b == b'\n') {
            Some(i) => &buf[i + 1..],
            None => &buf[..],
        }
    };
    Ok(String::from_utf8_lossy(body).into_owned())
}

/// Node `path.join` 처럼 글자로 접는다(`.`·`..` 정리, 루트 위로는 못 간다).
fn lexical_join(base: &Path, rel: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in base.join(rel).components() {
        match c {
            Component::ParentDir => {
                if out.parent().is_some() {
                    out.pop();
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str()
}

/// 실행 위치 확인이 거절한 갈래 — 모델 문구와 오퍼레이터 기록에 같은 코드로 싣는다(12-10 homelab: 다섯 갈래가 한 문구로 나가 원인을 못 갈랐다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkdirDeny {
    /// hook 입력에 `transcript_path`·`tool_use_id`·절대 `cwd` 가 없다.
    NoTranscript,
    /// codex 홈·기록·workdir 의 실제 경로를 얻지 못했다.
    RealpathFailed,
    /// 기록의 실제 경로가 codex 홈(또는 그 `sessions`) 아래가 아니다.
    OutsideHome,
    /// 기록 꼬리를 읽지 못했다.
    ReadFailed,
    /// 그 id 의 아직 결과 없는 호출이 꼬리에 정확히 하나 있지 않다.
    IdNotFound,
    /// 기록의 `cmd` 가 hook 이 받은 명령과 다르다.
    CmdMismatch,
    /// 실행 위치(`workdir`)가 턴 작업 폴더가 아니다.
    WorkdirMismatch,
    /// code mode 셀이 표준 꼴에서 떨어졌다(문구는 표준 꼴을 알려 준다).
    CellForm,
}

impl WorkdirDeny {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoTranscript => "no_transcript",
            Self::RealpathFailed => "realpath_failed",
            Self::OutsideHome => "outside_home",
            Self::ReadFailed => "read_failed",
            Self::IdNotFound => "id_not_found",
            Self::CmdMismatch => "cmd_mismatch",
            Self::WorkdirMismatch => "workdir_mismatch",
            Self::CellForm => "cell_form",
        }
    }
}

/// 거절 하나와 오퍼레이터 기록에 남길 입력 요약. 경로 원문은 담지 않는다 — 기록 파일은 codex 홈 아래면 그 안의 상대 경로,
/// 아니면 파일 이름만, cwd·workdir 는 있음/같음 여부만(security 와 맞춘 범위).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkdirDenial {
    pub deny: WorkdirDeny,
    pub id: String,
    pub transcript: Option<String>,
    pub transcript_in_home: Option<bool>,
    pub cwd_present: bool,
    pub cwd_absolute: bool,
    /// 홈의 `sessions` 가 링크인가(홈을 읽었을 때만).
    pub sessions_linked: Option<bool>,
    /// 기록이 믿을 만한 `sessions` 뿌리(`trusted_sessions_root`) 아래인가(기록 실경로를 얻었을 때만).
    pub in_sessions_root: Option<bool>,
    /// `none`(없음)·`same`·`other` — 셀을 찾아 읽었을 때만.
    pub workdir: Option<&'static str>,
}

impl WorkdirDenial {
    /// 오퍼레이터 기록 한 줄의 갈래 칸(at·turn 은 부르는 쪽이 붙인다).
    pub fn log_fields(&self) -> Value {
        serde_json::json!({
            "event": "codex_pretool_deny",
            "code": self.deny.code(),
            "id": self.id,
            "transcript": self.transcript,
            "transcriptInHome": self.transcript_in_home,
            "cwdPresent": self.cwd_present,
            "cwdAbsolute": self.cwd_absolute,
            "sessionsLinked": self.sessions_linked,
            "inSessionsRoot": self.in_sessions_root,
            "workdir": self.workdir,
        })
    }
}

/// 모델에게 가는 거절 문구 — 갈래 코드만 붙이고 경로는 싣지 않는다. workdir 가 정말 달랐을 때만 workdir 를 빼라고 한다.
pub fn codex_workdir_reason(deny: WorkdirDeny) -> String {
    match deny {
        WorkdirDeny::WorkdirMismatch => {
            format!("{CODEX_HOOK_WORKDIR_REASON} (code: workdir_mismatch)")
        }
        d => format!(
            "harkroom: could not confirm that this owner-approved command runs in this turn's working folder (code: {}). Do not retry it; report with message.fail which command was blocked and this code.",
            d.code()
        ),
    }
}

/// 기록 id 는 로그에 짧게만(꼴 밖 글자는 버린다).
fn safe_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(80)
        .collect()
}

/// `root` 아래(그 자체 말고)면 `prefix/상대 경로`.
fn under(path: &Path, root: &Path, prefix: &str) -> Option<String> {
    if path == root {
        return None;
    }
    let rel = path.strip_prefix(root).ok()?;
    Some(format!("{prefix}{}", rel.to_string_lossy()))
}

/// TS `checkCodexWorkdir` — 통과면 `None`, 아니면 거절(security W1~W3). 갈래는 `codex_workdir_verdict`.
pub fn check_codex_workdir(
    input: &Value,
    command: &str,
    codex_home: &str,
    tail_bytes: u64,
) -> Option<Value> {
    codex_workdir_verdict(input, command, codex_home, tail_bytes)
        .err()
        .map(|d| lane_deny(&deny_reason(&d, command)))
}

fn deny_reason(d: &WorkdirDenial, command: &str) -> String {
    match d.deny {
        WorkdirDeny::CellForm => codex_code_mode_reason(command),
        other => codex_workdir_reason(other),
    }
}

/// 홈 바로 아래 `sessions` 의 실제 폴더를 두 번째 뿌리로 믿어도 되나(security H1~H3). 그 자리 하나만 보고, 실제 폴더가
/// 이름이 `sessions` 인 디렉터리이며 오퍼레이터와 같은 uid 소유이고 그룹·남 쓰기가 없을 때만 믿는다 — 링크가 남이 쓸 수
/// 있는 곳(`/tmp` 등)이나 넓은 곳을 가리키면 가짜 기록을 심어 실행 위치 대조를 지나갈 수 있다.
fn trusted_sessions_root(codex_home: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(codex_home.join("sessions")).ok()?;
    if real.file_name().is_none_or(|n| n != "sessions") {
        return None;
    }
    let meta = std::fs::metadata(&real).ok()?;
    if !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: 인자 없는 조회다.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return None;
        }
    }
    Some(real)
}

/// 실행 위치 확인의 갈래 판정. 기록은 codex 홈 아래, 또는 홈의 `sessions` 가 가리키는 실제 폴더 아래여야 한다 — 러너는
/// 계정 홈의 `sessions` 를 계정 없는 홈의 것으로 링크해 같이 쓴다(`codex_home.rs`, 계정을 넘겨도 스레드가 이어지게).
pub fn codex_workdir_verdict(
    input: &Value,
    command: &str,
    codex_home: &str,
    tail_bytes: u64,
) -> Result<(), WorkdirDenial> {
    let id = str_of(input, "tool_use_id").unwrap_or("");
    let cwd_raw = str_of(input, "cwd");
    let cwd = cwd_raw.filter(|c| Path::new(c).is_absolute());
    let mut d = WorkdirDenial {
        deny: WorkdirDeny::NoTranscript,
        id: safe_id(id),
        transcript: None,
        transcript_in_home: None,
        cwd_present: cwd_raw.is_some(),
        cwd_absolute: cwd.is_some(),
        sessions_linked: None,
        in_sessions_root: None,
        workdir: None,
    };
    let fail = |mut d: WorkdirDenial, deny: WorkdirDeny| {
        d.deny = deny;
        Err(d)
    };
    let Some(transcript_path) = str_of(input, "transcript_path") else {
        return Err(d);
    };
    d.transcript = Path::new(transcript_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let Some(cwd) = cwd.filter(|_| !id.is_empty()) else {
        return Err(d);
    };
    d.sessions_linked = Some(
        std::fs::symlink_metadata(Path::new(codex_home).join("sessions"))
            .is_ok_and(|m| m.file_type().is_symlink()),
    );
    let (Ok(home), Ok(transcript)) = (
        std::fs::canonicalize(codex_home),
        std::fs::canonicalize(transcript_path),
    ) else {
        return fail(d, WorkdirDeny::RealpathFailed);
    };
    let sessions = trusted_sessions_root(Path::new(codex_home));
    let in_sessions = sessions
        .as_ref()
        .and_then(|s| under(&transcript, s, "sessions/"));
    d.in_sessions_root = Some(in_sessions.is_some());
    let inside = under(&transcript, &home, "").or(in_sessions);
    d.transcript_in_home = Some(inside.is_some());
    let Some(rel) = inside else {
        return fail(d, WorkdirDeny::OutsideHome);
    };
    d.transcript = Some(rel);
    let Ok(tail) = read_tail(&transcript, tail_bytes) else {
        return fail(d, WorkdirDeny::ReadFailed);
    };
    // code mode(`exec-…` id) — 이 턴의 출력 없는 exec 셀 하나를 정확한 꼴로 읽어 대조한다(`codex_code_mode`).
    if id.starts_with("exec-") {
        return match code_mode_verdict(input, command, cwd, id, &tail) {
            CodeModeVerdict::Pass => Ok(()),
            CodeModeVerdict::Form => fail(d, WorkdirDeny::CellForm),
            CodeModeVerdict::Workdir => {
                d.workdir = Some("other");
                fail(d, WorkdirDeny::WorkdirMismatch)
            }
        };
    }
    let mut matches: Vec<serde_json::Map<String, Value>> = Vec::new();
    for line in tail.split('\n') {
        if !line.contains(id) {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = rec.get("payload");
        if rec.get("type").and_then(Value::as_str) != Some("response_item")
            || payload
                .and_then(|p| p.get("call_id"))
                .and_then(Value::as_str)
                != Some(id)
        {
            continue;
        }
        let Some(payload) = payload else {
            return fail(d, WorkdirDeny::IdNotFound);
        };
        let ty = payload.get("type").and_then(Value::as_str);
        // 이미 결과가 적힌 호출 id 는 지금 호출이 아니다.
        if ty == Some("function_call_output") {
            return fail(d, WorkdirDeny::IdNotFound);
        }
        if ty != Some("function_call") {
            continue;
        }
        let Some(args) = payload.get("arguments").and_then(Value::as_str) else {
            return fail(d, WorkdirDeny::IdNotFound);
        };
        let Ok(Value::Object(args)) = serde_json::from_str::<Value>(args) else {
            return fail(d, WorkdirDeny::IdNotFound);
        };
        matches.push(args);
    }
    if matches.len() != 1 {
        return fail(d, WorkdirDeny::IdNotFound);
    }
    let args = &matches[0];
    match args.get("cmd").and_then(Value::as_str) {
        Some(c) if js_trim(c) == js_trim(command) => {}
        _ => return fail(d, WorkdirDeny::CmdMismatch),
    }
    let wd = match args.get("workdir") {
        None | Some(Value::Null) => return Ok(()),
        Some(Value::String(s)) if !s.is_empty() => s.as_str(),
        _ => {
            d.workdir = Some("other");
            return fail(d, WorkdirDeny::WorkdirMismatch);
        }
    };
    match workdir_is_cwd(cwd, wd) {
        Some(true) => Ok(()),
        Some(false) => {
            d.workdir = Some("other");
            fail(d, WorkdirDeny::WorkdirMismatch)
        }
        None => {
            d.workdir = Some("other");
            fail(d, WorkdirDeny::RealpathFailed)
        }
    }
}

/// `workdir` 의 실제 경로(글자대로 푼 것·그대로 푼 것 둘 다)가 턴 작업 폴더의 실제 경로와 같은가. 풀다 실패하면 `None`(거절).
fn workdir_is_cwd(cwd: &str, wd: &str) -> Option<bool> {
    let cwd_real = std::fs::canonicalize(cwd).ok()?;
    let wd_path = Path::new(wd);
    let (lexical, physical) = if wd_path.is_absolute() {
        (lexical_join(Path::new("/"), wd_path), wd_path.to_path_buf())
    } else {
        (
            lexical_join(Path::new(cwd), wd_path),
            Path::new(cwd).join(wd_path),
        )
    };
    let a = std::fs::canonicalize(lexical).ok()?;
    let b = std::fs::canonicalize(physical).ok()?;
    Some(a == cwd_real && b == cwd_real)
}

/// code mode 판정 — hook 입력은 `command` 한 칸뿐이어야 하고, 꺼낸 `cmd` 는 그것과 바이트로 같아야 한다. `workdir` 가 없으면 턴 폴더.
/// code mode 판정 결과(TS `CodeModeVerdict`).
enum CodeModeVerdict {
    Pass,
    /// 꼴에서 떨어짐 — 표준 꼴을 알려 주는 문구로 거절한다.
    Form,
    /// 실행 위치가 턴 폴더가 아님 — workdir 문구로 거절한다.
    Workdir,
}

/// TS `codexCodeModeReason` — 모델이 방금 보낸 그 명령과 표준 꼴 하나만 담는다. 승인 목록·판정 세부는 담지 않는다.
pub fn codex_code_mode_reason(command: &str) -> String {
    format!(
        "harkroom: an owner-approved command must run alone in its own exec cell. Run it again exactly as: text(await tools.exec_command({{cmd:{}}}))",
        serde_json::to_string(command).unwrap_or_default()
    )
}

fn code_mode_verdict(
    input: &Value,
    command: &str,
    cwd: &str,
    id: &str,
    tail: &str,
) -> CodeModeVerdict {
    let only_command = input
        .get("tool_input")
        .and_then(Value::as_object)
        .is_some_and(|t| t.len() == 1 && t.contains_key("command"));
    if !only_command {
        return CodeModeVerdict::Form;
    }
    let lines: Vec<&str> = tail.split('\n').collect();
    let Some(code) = crate::codex_code_mode::pending_exec_code(&lines, id) else {
        return CodeModeVerdict::Form;
    };
    let Some(call) = crate::codex_code_mode::parse_exec_cell(&code) else {
        return CodeModeVerdict::Form;
    };
    if call.cmd != command {
        return CodeModeVerdict::Form;
    }
    match call.workdir.as_deref() {
        None => CodeModeVerdict::Pass,
        Some(wd) if !wd.is_empty() && workdir_is_cwd(cwd, wd) == Some(true) => {
            CodeModeVerdict::Pass
        }
        Some(_) => CodeModeVerdict::Workdir,
    }
}

/// TS `decideCodexHook` — 막으면 거절, 판단하지 않으면 `None`.
pub fn decide_codex_hook(raw: &str, spec: &CodexHookSpec) -> Option<Value> {
    decide_codex_hook_with(raw, spec, CODEX_TRANSCRIPT_TAIL_BYTES)
}

pub fn decide_codex_hook_with(raw: &str, spec: &CodexHookSpec, tail_bytes: u64) -> Option<Value> {
    decide_codex_hook_logged(raw, spec, tail_bytes).0
}

/// `decide_codex_hook_with` 에 실행 위치 거절의 갈래(오퍼레이터 기록용)를 더한다.
pub fn decide_codex_hook_logged(
    raw: &str,
    spec: &CodexHookSpec,
    tail_bytes: u64,
) -> (Option<Value>, Option<WorkdirDenial>) {
    let Ok(input) = serde_json::from_str::<Value>(raw) else {
        return (Some(lane_deny(LANE_HOOK_DENY_REASON)), None);
    };
    let is_bash = str_of(&input, "tool_name") == Some("Bash");
    let file_rules = if is_bash {
        match rules_file_now(&spec.codex_home) {
            Some(r) => r,
            None => return (Some(lane_deny(LANE_HOOK_DENY_REASON)), None),
        }
    } else {
        vec![]
    };
    let reach: Vec<String> = spec
        .reach
        .iter()
        .chain(file_rules.iter())
        .cloned()
        .collect();
    if let Some(d) = decide_tail_hook(raw, &spec.rules, &reach) {
        return (Some(d), None);
    }
    // 여기까지 온 셸 명령 가운데 그 턴 규칙에 맞는 것만 밖으로 나간다(W4) — 그것만 실행 위치를 본다.
    let command = input.get("tool_input").and_then(|t| str_of(t, "command"));
    match command {
        Some(c) if is_bash && lane_bash_allowed(&spec.rules, Some(c)) => {
            match codex_workdir_verdict(&input, c, &spec.codex_home, tail_bytes) {
                Ok(()) => (None, None),
                Err(d) => (Some(lane_deny(&deny_reason(&d, c))), Some(d)),
            }
        }
        _ => (None, None),
    }
}

#[cfg(test)]
mod tests;
