//! 화면으로 끝을 아는 하네스(codex·opencode·omp)의 **기록 읽개** — 정본 `codexSessions.ts`·`opencodeSessions.ts`·
//! `harnessLastSaid.ts`·`harnessTurnEnd.ts`·`opencodeTurnState.ts`.
//!
//! - 세션 찾기: codex 는 `<sessions>/<yyyy>/<mm>/<dd>/rollout-<시각>-<uuid>.jsonl` 의 첫 줄(`session_meta.cwd`)로, opencode 는
//!   `opencode session list --format json` 의 `directory` 로 이 턴의 워크스페이스와 맞춘다(둘 다 실경로로 비교).
//! - 끝말(`read_harness_last_said`): 화면 답 대신 원문을 옮기려고 읽는다. **끝 판정에는 쓰지 않는다**.
//! - 턴 끝(`read_harness_turn_end`·`read_opencode_turn_state`): 화면은 언제 물을지만 정하고 끝은 기록이 정한다.
//!
//! 모두 **던지지 않는다** — 못 읽으면 `None` 이고 부르는 쪽은 화면 판정으로 돌아간다. `since_ms` 앞의 기록은 이 턴의 것이 아니다
//! (되살린 세션은 앞 턴의 끝으로 끝나 있다).
//!
//! 정본과 다른 점: ① 디렉터리는 이름순으로 훑는다(정본은 OS 가 준 순서 — 같은 id 의 파일이 둘일 때만 갈린다) ② rollout 첫 줄은
//! 16MiB 까지만 읽는다(넘으면 그 파일은 맞지 않은 것으로 친다) ③ 시각은 ISO(`…Z`·`…±HH:MM`)만 읽는다(정본 `Date.parse` 는 더 넓다)
//! ④ opencode 명령은 자식 프로세스 그룹째 시한 안에서 걷는다(`pi_home::run_capped_with`).

use std::cmp::Ordering;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;
use serde_json::Value;

use crate::adapter::{
    AgentHarness, LastSaidRecord, TurnEndRecord, last_said_record_of, turn_end_record_of,
};
use crate::config::Env;
use crate::omp_home::omp_session_file;
use crate::pi_home::run_capped_with;
use crate::poll_loop::parse_iso_offset_ms;

/// 파일 시각의 반올림·클럭 오차 여유(정본 `MTIME_TOLERANCE_MS`·`TIME_TOLERANCE_MS`).
const TIME_TOLERANCE_MS: i64 = 2000;
/// 차례 표지는 끝쪽에 있다 — 꼬리만 읽는다(정본 `ROLLOUT_TAIL_BYTES`).
pub const ROLLOUT_TAIL_BYTES: u64 = 1024 * 1024;
/// rollout 첫 줄 상한(정본에는 없다 — 맨 위 ②).
const FIRST_LINE_MAX_BYTES: u64 = 16 * 1024 * 1024;
const OPENCODE_TIMEOUT: Duration = Duration::from_secs(20);
const OPENCODE_LIST_MAX_BYTES: usize = 8 * 1024 * 1024;
const OPENCODE_EXPORT_MAX_BYTES: usize = 32 * 1024 * 1024;

static ROLLOUT_FILE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^rollout-.*\.jsonl$").expect("정규식"));
static FILENAME_UUID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"rollout-.*-([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})\.jsonl$",
    )
    .expect("정규식")
});

/// 기록이 말하는 차례 상태(정본 `RecordedTurnEnd`·opencode `'ended' | 'working'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedTurnEnd {
    Working,
    Ended,
}

// ───────────────────────── codex 세션 찾기(정본 codexSessions.ts) ─────────────────────────

/// `dir` 아래 `rollout-*.jsonl` 을 재귀로 모은다. 링크는 따라가지 않는다(정본 `withFileTypes`). 없으면 빈 목록.
pub(crate) fn walk_rollout_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    let mut files = Vec::new();
    for entry in entries {
        let Ok(ft) = entry.file_type() else { continue };
        let full = entry.path();
        if ft.is_dir() {
            files.extend(walk_rollout_files(&full));
        } else if ft.is_file() && ROLLOUT_FILE_RE.is_match(&entry.file_name().to_string_lossy()) {
            files.push(full);
        }
    }
    files
}

fn read_first_line(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut reader = BufReader::new(file.take(FIRST_LINE_MAX_BYTES));
    let mut buf = Vec::new();
    reader.read_until(b'\n', &mut buf).ok()?;
    if buf.is_empty() {
        return None;
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// 실경로. 대상이 없으면 절대 경로로 만들고 `.`·`..` 만 정리한다(정본 `realpath` → `resolve`).
pub(crate) fn normalize_cwd(path: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(path) {
        return real;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn extract_filename_uuid(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    FILENAME_UUID_RE.captures(&name).map(|c| c[1].to_string())
}

/// `payload.id` 를 쓰고, 파일명 uuid 와 어긋나면 파일명을 믿는다(정본 `resolveSessionId`).
fn resolve_session_id(path: &Path, payload: &serde_json::Map<String, Value>) -> Option<String> {
    let filename_id = extract_filename_uuid(path);
    let payload_id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let (Some(p), Some(f)) = (&payload_id, &filename_id)
        && p != f
    {
        eprintln!("[codexSessions] payload.id 가 파일명의 uuid 와 다르다 — 파일명을 신뢰한다");
        return filename_id;
    }
    payload_id.or(filename_id)
}

fn match_rollout_file(path: &Path, target_cwd: &Path) -> Option<String> {
    let line = read_first_line(path)?;
    let parsed: Value = serde_json::from_str(&line).ok()?;
    let obj = parsed.as_object()?;
    if obj.get("type").and_then(Value::as_str) != Some("session_meta") {
        return None;
    }
    let payload = obj.get("payload")?.as_object()?;
    let cwd = payload.get("cwd")?.as_str()?;
    if normalize_cwd(Path::new(cwd)) != target_cwd {
        return None;
    }
    resolve_session_id(path, payload)
}

/// 정본 `codexRolloutFileFor` — 파일 이름 끝의 uuid 가 `session_id` 인 rollout. 경로는 id 로 짓지 않고 훑은 이름과 비교만 한다.
pub fn codex_rollout_file_for(sessions_dir: &Path, session_id: &str) -> Option<PathBuf> {
    walk_rollout_files(sessions_dir)
        .into_iter()
        .find(|f| extract_filename_uuid(f).as_deref() == Some(session_id))
}

fn mtime_ms(path: &Path) -> Option<i64> {
    let m = fs::metadata(path).ok()?.modified().ok()?;
    let d = m.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(d.as_millis()).ok()
}

/// 정본 `findCodexSessionId` — mtime 최신부터(같으면 경로 역순) 훑어 `session_meta.cwd` 가 `cwd` 이고 `since_ms` 뒤에 쓰인 첫 파일의 id.
pub fn find_codex_session_id(sessions_dir: &Path, cwd: &Path, since_ms: i64) -> Option<String> {
    let target = normalize_cwd(cwd);
    let mut candidates: Vec<(PathBuf, i64)> = walk_rollout_files(sessions_dir)
        .into_iter()
        .filter_map(|f| mtime_ms(&f).map(|m| (f, m)))
        .collect();
    candidates.sort_by(|a, b| match b.1.cmp(&a.1) {
        Ordering::Equal => b.0.cmp(&a.0),
        o => o,
    });
    candidates
        .into_iter()
        .filter(|(_, m)| *m >= since_ms - TIME_TOLERANCE_MS)
        .find_map(|(f, _)| match_rollout_file(&f, &target))
}

// ───────────────────────── opencode 세션 찾기(정본 opencodeSessions.ts) ─────────────────────────

/// opencode 를 부를 자리 — 명령·환경(통째로 바꾼다)·턴의 워크스페이스(목록이 프로젝트 단위라 거기서 묻는다).
#[derive(Clone, Copy)]
pub struct OpencodeCall<'a> {
    pub command: &'a Path,
    pub env: &'a Env,
    pub cwd: &'a Path,
}

/// 정본 `findOpencodeSessionId` — `session list` 에서 `directory` 가 워크스페이스(실경로)이고 `since_ms` 뒤에 만든 가장 새 세션.
pub fn find_opencode_session_id(call: OpencodeCall<'_>, since_ms: i64) -> Option<String> {
    let args = ["session", "list", "--format", "json", "-n", "50"].map(String::from);
    let out = match run_capped_with(
        call.command,
        &args,
        call.env,
        call.cwd,
        OPENCODE_LIST_MAX_BYTES,
        OPENCODE_TIMEOUT,
    ) {
        Ok(out) => out,
        Err(e) => {
            // 「명령을 못 불렀다」와 「세션이 없다」를 가르려고 한 줄 남긴다(정본 2026-09-23).
            let name = call
                .command
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            eprintln!("[opencodeSessions] 목록 명령 실패 ({name}): {e}");
            return None;
        }
    };
    pick_opencode_session(&out, call.cwd, since_ms)
}

/// `session list` 출력에서 고른다(명령 없이 시험하려고 나눴다).
pub fn pick_opencode_session(json: &str, cwd: &Path, since_ms: i64) -> Option<String> {
    let rows: Value = serde_json::from_str(json).ok()?;
    let want = normalize_cwd(cwd);
    let mut best: Option<(String, f64)> = None;
    for row in rows.as_array()? {
        let (Some(id), Some(dir)) = (
            row.get("id").and_then(Value::as_str),
            row.get("directory").and_then(Value::as_str),
        ) else {
            continue;
        };
        if normalize_cwd(Path::new(dir)) != want {
            continue;
        }
        let at = row
            .get("created")
            .and_then(Value::as_f64)
            .or_else(|| row.get("updated").and_then(Value::as_f64))
            .unwrap_or(0.0);
        if at + (TIME_TOLERANCE_MS as f64) < since_ms as f64 {
            continue;
        }
        if best.as_ref().is_none_or(|(_, b)| at > *b) {
            best = Some((id.to_string(), at));
        }
    }
    best.map(|(id, _)| id)
}

/// opencode 세션 id 꼴(`ses_` + 영숫자·밑줄, 128자까지). `export <id>` 의 argv 에 들어가므로 이 꼴이 아니면 묻지 않는다 —
/// `-` 로 시작하는 값은 opencode 가 플래그로 읽는다(security #1991 낮음). 정본 `OPENCODE_SESSION_ID_RE` 와 같다.
pub fn is_opencode_session_id(id: &str) -> bool {
    id.len() <= 128
        && id.strip_prefix("ses_").is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

fn opencode_export(call: OpencodeCall<'_>, id: &str) -> Option<String> {
    if !is_opencode_session_id(id) {
        return None;
    }
    let args = ["export".to_string(), id.to_string()];
    run_capped_with(
        call.command,
        &args,
        call.env,
        call.cwd,
        OPENCODE_EXPORT_MAX_BYTES,
        OPENCODE_TIMEOUT,
    )
    .ok()
}

// ───────────────────────── 기록 해석 ─────────────────────────

fn records_backward(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.split('\n')
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
}

fn record_at(rec: &Value) -> Option<i64> {
    rec.get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_iso_offset_ms)
}

fn joined_text(items: &[Value], kind: &str) -> Option<String> {
    let said = items
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some(kind))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    let said = said.trim();
    (!said.is_empty()).then(|| said.to_string())
}

/// 정본 `lastSaidFromCodexRollout` — 마지막 assistant 글. 그 뒤에 도구 호출이 있으면 끝말이 아니다.
pub fn last_said_from_codex_rollout(text: &str, since_ms: i64) -> Option<String> {
    for rec in records_backward(text) {
        if rec.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        if record_at(&rec).is_none_or(|at| at < since_ms) {
            return None;
        }
        let payload = rec.get("payload");
        let kind = payload.and_then(|p| p.get("type")).and_then(Value::as_str);
        if matches!(kind, Some("function_call" | "custom_tool_call")) {
            return None;
        }
        let role = payload.and_then(|p| p.get("role")).and_then(Value::as_str);
        let content = payload
            .and_then(|p| p.get("content"))
            .and_then(Value::as_array);
        let (Some("message"), Some("assistant"), Some(content)) = (kind, role, content) else {
            continue;
        };
        return joined_text(content, "output_text");
    }
    None
}

/// pi 세션 기록의 마지막 말 — 이 턴(`since_ms` 뒤)에 도구 호출 없이 끝난 assistant 글의 `text` 조각들. 마지막 메시지가 도구 결과·
/// 사용자 입력이거나 도구를 부르며 멈춘 assistant 면 아직 끝말이 아니다(`None`).
pub fn last_said_from_pi_session(text: &str, since_ms: i64) -> Option<String> {
    for rec in records_backward(text) {
        if rec.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if record_at(&rec).is_none_or(|at| at < since_ms) {
            return None;
        }
        let msg = rec.get("message")?;
        if msg.get("role").and_then(Value::as_str) != Some("assistant") {
            return None;
        }
        if msg.get("stopReason").and_then(Value::as_str) == Some("toolUse") {
            return None;
        }
        return joined_text(msg.get("content")?.as_array()?, "text");
    }
    None
}

/// pi 세션 기록에서 이 턴(`since_ms` 뒤)에 harkroom `objective.set` 이 `done` 으로 받아들여졌는가 — 도구 결과
/// (`role: toolResult`, 오류 아님)의 본문이 `{"objective":"done","ok":true,…}` 인 것만 센다. 부른 것만으로는 세지 않는다.
pub fn pi_session_declared_done(text: &str, since_ms: i64) -> bool {
    let objective_set = crate::pi_home::pi_tool_name("harkroom", "objective.set");
    for rec in records_backward(text) {
        if rec.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if record_at(&rec).is_none_or(|at| at < since_ms) {
            return false;
        }
        let Some(msg) = rec.get("message") else {
            continue;
        };
        if msg.get("role").and_then(Value::as_str) != Some("toolResult")
            || msg.get("isError").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let details = msg.get("details");
        let by_details = details
            .and_then(|d| d.get("server"))
            .and_then(Value::as_str)
            == Some("harkroom")
            && details.and_then(|d| d.get("tool")).and_then(Value::as_str) == Some("objective.set");
        let by_name = msg.get("toolName").and_then(Value::as_str) == Some(objective_set.as_str());
        if !(by_details || by_name) {
            continue;
        }
        let Some(body) = msg
            .get("content")
            .and_then(Value::as_array)
            .and_then(|c| joined_text(c, "text"))
        else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        if v.get("ok").and_then(Value::as_bool) == Some(true)
            && v.get("objective").and_then(Value::as_str) == Some("done")
        {
            return true;
        }
    }
    false
}

/// `export` 의 마지막 메시지가 이 턴에 끝난 assistant(도구 호출 대기 아님)인가 — 끝말·턴 끝 공통 판정.
fn opencode_last_message(json: &str) -> Option<Value> {
    let root: Value = serde_json::from_str(json).ok()?;
    root.get("messages")?.as_array()?.last().cloned()
}

fn opencode_finished(info: &Value, since_ms: i64) -> bool {
    let time = info.get("time");
    let created = time.and_then(|t| t.get("created")).and_then(Value::as_f64);
    let completed = time
        .and_then(|t| t.get("completed"))
        .and_then(Value::as_f64);
    let finish = info.get("finish").and_then(Value::as_str);
    created.is_some_and(|c| c >= since_ms as f64)
        && info.get("role").and_then(Value::as_str) == Some("assistant")
        && completed.is_some()
        && finish.is_some_and(|f| f != "tool-calls")
}

/// 정본 `lastSaidFromOpencodeExport`.
pub fn last_said_from_opencode_export(json: &str, since_ms: i64) -> Option<String> {
    let last = opencode_last_message(json)?;
    let info = last.get("info")?;
    if !info.is_object() || !opencode_finished(info, since_ms) {
        return None;
    }
    joined_text(last.get("parts")?.as_array()?, "text")
}

/// 정본 `opencodeTurnStateFromExport` — `None` 은 **모른다**(형식이 다르다·메시지가 없다). 이 턴 앞의 메시지면 `Working`.
pub fn opencode_turn_state_from_export(json: &str, since_ms: i64) -> Option<RecordedTurnEnd> {
    let last = opencode_last_message(json)?;
    let info = last.get("info").filter(|i| i.is_object())?;
    Some(if opencode_finished(info, since_ms) {
        RecordedTurnEnd::Ended
    } else {
        RecordedTurnEnd::Working
    })
}

/// 정본 `turnEndFromCodexRollout` — 마지막 차례 표지(`task_started` → 일하는 중, `task_complete`·`turn_aborted` → 끝).
pub fn turn_end_from_codex_rollout(text: &str, since_ms: i64) -> Option<RecordedTurnEnd> {
    for rec in records_backward(text) {
        if rec.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let kind = rec
            .get("payload")
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str);
        let state = match kind {
            Some("task_started") => RecordedTurnEnd::Working,
            Some("task_complete" | "turn_aborted") => RecordedTurnEnd::Ended,
            _ => continue,
        };
        if record_at(&rec).is_none_or(|at| at < since_ms) {
            return None;
        }
        return Some(state);
    }
    None
}

/// 하네스가 **자기 기록에 구조값으로** 남긴 이 턴의 오류(C1a). 문구가 아니라 하네스가 정한 이름으로 가른다(D2) —
/// 화면·글 문구는 판마다 바뀌고, 주입한 사람 글이 섞일 수 있다.
///
/// `Debug` 는 손으로 짠다 — `message` 는 하네스가 낸 문장(키 조각이 섞일 수 있다)이라 길이만 찍는다.
#[derive(Clone, PartialEq, Eq)]
pub struct HarnessTurnError {
    /// 이 오류를 낸 하네스 — 계정 축이 그 하네스 것일 때만 축이 이 오류로 계정을 넘긴다(`turn_policy`).
    pub harness: AgentHarness,
    pub kind: HarnessErrorKind,
    /// 하네스의 오류 이름 그대로(codex `codex_error_info` — `usage_limit_exceeded`·`unauthorized`·`other` …). 로그용.
    pub info: String,
    /// 하네스가 적은 오류 문장(원문). 모델 거절(`turn_policy::model_rejected`) 말고는 **무슨 오류인지 가르는 데 쓰지 않는다** — 실패 글로 나갈 때는 가림(`quoted_line`)을 거친다.
    pub message: String,
}

impl std::fmt::Debug for HarnessTurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarnessTurnError")
            .field("harness", &self.harness)
            .field("kind", &self.kind)
            .field("info", &self.info)
            .field("message_len", &self.message.len())
            .finish()
    }
}

/// 구조값 오류의 갈래.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarnessErrorKind {
    /// 사용량 한도. 풀리는 때(epoch ms)는 같은 턴의 한도 창에서, 거기 없으면 그 오류 문장에서 읽는다 — 못 읽으면 `None`.
    Quota { resets_at_ms: Option<i64> },
    /// 로그인이 풀렸다(토큰 갱신 실패 등).
    Credential,
    /// 그 밖의 오류 — 턴은 실패로 닫되 계정을 넘기지 않는다.
    Other,
}

/// codex `codex_error_info` → 갈래. 값은 문자열(`"usage_limit_exceeded"`)이거나 데이터가 붙은 객체
/// (`{"http_connection_failed":{"http_status_code":502}}`)다 — 객체면 키 하나가 이름이다.
fn codex_error_name(info: &Value) -> Option<String> {
    match info {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) if o.len() == 1 => o.keys().next().cloned(),
        _ => None,
    }
}

/// 실측(codex-cli 0.154.0): 한도 = `usage_limit_exceeded`(2026-07-31 rollout), 로그인 토큰 갱신 실패(401) = `unauthorized`
/// (2026-12-08 가짜 토큰으로 일부러 냄). API 키가 틀린 401 은 `other` 로 적힌다 — 그것은 자격증명으로 가르지 않는다(D2).
fn codex_error_kind(name: &str) -> HarnessErrorKind {
    match name {
        "usage_limit_exceeded" => HarnessErrorKind::Quota { resets_at_ms: None },
        "unauthorized" => HarnessErrorKind::Credential,
        _ => HarnessErrorKind::Other,
    }
}

/// 이 턴(`since_ms` 뒤)의 `token_count.rate_limits` 중 **다 쓴 창**(`used_percent >= 100`)의 풀리는 때(epoch 초 → ms).
/// 다 쓴 창이 여럿이면 가장 늦은 것 — 그때가 돼야 모두 풀린다. 다 쓴 창이 없으면 `None`.
///
/// 한도 턴의 마지막 `token_count` 는 창이 빈 다른 묶음(`limit_id: "premium"`, `primary: null`)일 수 있어(실측) 마지막 한 줄만
/// 보지 않고 이 턴의 것을 모두 본다.
fn codex_exhausted_resets_at_ms<'a>(recs: impl Iterator<Item = &'a Value>) -> Option<i64> {
    let mut latest: Option<i64> = None;
    for rec in recs {
        let Some(limits) = rec.get("payload").and_then(|p| p.get("rate_limits")) else {
            continue;
        };
        for w in ["primary", "secondary"] {
            let Some(win) = limits.get(w).filter(|v| v.is_object()) else {
                continue;
            };
            let used = win.get("used_percent").and_then(Value::as_f64);
            let resets = win.get("resets_at").and_then(Value::as_f64);
            let (Some(used), Some(resets)) = (used, resets) else {
                continue;
            };
            if used < 100.0 || !resets.is_finite() || resets <= 0.0 {
                continue;
            }
            #[allow(clippy::cast_possible_truncation)]
            let ms = (resets * 1000.0) as i64;
            latest = Some(latest.map_or(ms, |l| l.max(ms)));
        }
    }
    latest
}

/// codex rollout 꼬리에서 이 턴의 오류 — 마지막 차례 표지가 이 턴의 `task_complete` 이고 `error.codex_error_info` 가 있을 때만.
/// 일하는 중(`task_started` 가 마지막)·중단(`turn_aborted`)·오류 없는 끝·앞 턴의 끝은 `None`.
///
/// 한도의 풀리는 때는 구조값(다 쓴 창의 `resets_at`)이 먼저다. codex 가 다 쓴 창을 안 적은 한도 턴이 있어(2026-12-30 실측) 그때만
/// 같은 줄의 오류 문장(`… try again at 11:04 PM.`)에서 읽는다. 한도인지는 늘 `codex_error_info` 이름이 정한다.
pub fn codex_turn_error_from_rollout(text: &str, since_ms: i64) -> Option<CodexTurnError> {
    // codex 는 러너의 자식이라 같은 기계·같은 `TZ` 의 지역 시간대로 적는다.
    codex_turn_error_in_zone(text, since_ms, &|t| {
        i64::from(crate::local_clock::utc_offset_minutes(t)) * 60
    })
}

/// [`codex_turn_error_from_rollout`] 의 몸통 — 지역 UTC 오프셋(초)을 받아 시험이 시간대를 정한다.
pub fn codex_turn_error_in_zone(
    text: &str,
    since_ms: i64,
    offset_secs: &dyn Fn(i64) -> i64,
) -> Option<CodexTurnError> {
    let recs: Vec<Value> = records_backward(text).collect();
    let mut at_end = None;
    for (i, rec) in recs.iter().enumerate() {
        if rec.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        match rec
            .get("payload")
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str)
        {
            Some("task_complete") => {
                at_end = Some(i);
                break;
            }
            Some("task_started" | "turn_aborted") => return None,
            _ => continue,
        }
    }
    let i = at_end?;
    let done = &recs[i];
    let done_at = record_at(done).filter(|at| *at >= since_ms)?;
    let error = done.get("payload")?.get("error")?;
    if !error.is_object() {
        return None;
    }
    // 오류는 있는데 이름이 없거나 모르는 꼴이면 그 밖의 오류다(실패로 닫되 계정은 넘기지 않는다).
    let name = error
        .get("codex_error_info")
        .and_then(codex_error_name)
        .unwrap_or_else(|| "unknown".to_string());
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let mut kind = codex_error_kind(&name);
    if let HarnessErrorKind::Quota { resets_at_ms } = &mut kind {
        // 오류 앞(뒤로 읽으니 i 뒤)에 적힌, 이 턴의 한도 창만 본다.
        let turn = recs[i + 1..]
            .iter()
            .take_while(|r| record_at(r).is_some_and(|at| at >= since_ms))
            .filter(|r| {
                r.get("type").and_then(Value::as_str) == Some("event_msg")
                    && r.get("payload")
                        .and_then(|p| p.get("type"))
                        .and_then(Value::as_str)
                        == Some("token_count")
            });
        *resets_at_ms = codex_exhausted_resets_at_ms(turn).or_else(|| {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            harkroom_accounts::reset_time::parse_codex_retry(&message, done_at as f64, offset_secs)
                .map(|ms| ms as i64)
        });
    }
    Some(CodexTurnError {
        kind,
        info: name,
        message,
    })
}

/// [`codex_turn_error_from_rollout`] 의 결과 — 하네스 칸을 붙이기 전.
#[derive(Clone, PartialEq, Eq)]
pub struct CodexTurnError {
    pub kind: HarnessErrorKind,
    pub info: String,
    pub message: String,
}

impl CodexTurnError {
    pub fn into_harness(self, harness: AgentHarness) -> HarnessTurnError {
        HarnessTurnError {
            harness,
            kind: self.kind,
            info: self.info,
            message: self.message,
        }
    }
}

impl std::fmt::Debug for CodexTurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexTurnError")
            .field("kind", &self.kind)
            .field("info", &self.info)
            .field("message_len", &self.message.len())
            .finish()
    }
}

/// 이 턴의 codex rollout 파일. 세션 id 를 모르면(첫 턴) 작업 폴더·턴 시각으로 찾는다 — [`read_harness_turn_end`] 와 같은 길.
pub fn codex_turn_rollout(
    sessions_dir: &Path,
    session_id: Option<&str>,
    cwd: &Path,
    since_ms: i64,
) -> Option<PathBuf> {
    let id = match session_id {
        Some(id) => id.to_string(),
        None => find_codex_session_id(sessions_dir, cwd, since_ms)?,
    };
    codex_rollout_file_for(sessions_dir, &id)
}

/// rollout 파일 꼬리를 읽어 이 턴의 오류. 못 읽으면 `None`.
pub fn read_codex_turn_error(rollout: &Path, since_ms: i64) -> Option<CodexTurnError> {
    codex_turn_error_from_rollout(&read_tail(rollout)?, since_ms)
}

/// 정본 `turnEndFromOmpSession` — 도구 결과·사용자 입력이나 `toolUse` 로 끝난 assistant 면 일하는 중, 그 밖의 `stopReason` 이면 끝.
pub fn turn_end_from_omp_session(text: &str, since_ms: i64) -> Option<RecordedTurnEnd> {
    for rec in records_backward(text) {
        if rec.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if record_at(&rec).is_none_or(|at| at < since_ms) {
            return None;
        }
        let msg = rec.get("message");
        let role = msg.and_then(|m| m.get("role")).and_then(Value::as_str);
        if matches!(role, Some("toolResult" | "user")) {
            return Some(RecordedTurnEnd::Working);
        }
        let stop = msg
            .and_then(|m| m.get("stopReason"))
            .and_then(Value::as_str);
        return match (role, stop) {
            (Some("assistant"), Some("toolUse")) => Some(RecordedTurnEnd::Working),
            (Some("assistant"), Some(_)) => Some(RecordedTurnEnd::Ended),
            _ => None,
        };
    }
    None
}

/// 꼬리 [`ROLLOUT_TAIL_BYTES`]. 잘린 첫 줄은 해석에서 저절로 빠진다(정본 `readTail`). 링크는 따라간다(정본 `open`).
fn read_tail(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let len = size.min(ROLLOUT_TAIL_BYTES);
    file.seek(SeekFrom::Start(size - len)).ok()?;
    let mut buf = Vec::with_capacity(usize::try_from(len).ok()?);
    file.take(len).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn read_whole(path: &Path) -> Option<String> {
    fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

// ───────────────────────── 하네스별 묻기 ─────────────────────────

pub struct HarnessLastSaidOpts<'a> {
    pub session_id: Option<&'a str>,
    pub since_ms: i64,
    /// codex 기록 자리(러너 codex 홈의 `sessions/`). 없으면 codex 길은 `None` — 다른 홈을 뒤지지 않는다.
    pub codex_sessions_dir: Option<&'a Path>,
    /// 그 스레드 작업 폴더 — codex 세션 id 를 아직 모르는 첫 턴은 이 폴더로 이 턴의 rollout 을 찾는다(`find_codex_session_id`).
    pub cwd: Option<&'a Path>,
    pub opencode: OpencodeCall<'a>,
    /// 이 턴의 pi 홈(API 키 연결이면 스레드 홈) — pi 기록은 이 안의 `sessions/` 에서만 찾는다. 없으면 pi 길은 `None`.
    pub pi_home: Option<&'a Path>,
}

/// 정본 `readHarnessLastSaid` — 이 턴의 마지막 말. 못 읽으면 `None`(호출자는 화면 답으로 돌아간다).
pub fn read_harness_last_said(
    harness: AgentHarness,
    opts: &HarnessLastSaidOpts<'_>,
) -> Option<String> {
    match last_said_record_of(harness)? {
        LastSaidRecord::CodexRollout => {
            let dir = opts.codex_sessions_dir?;
            // 새 스레드의 첫 턴은 세션 id 를 아직 모른다 — 작업 폴더·이 턴 시각으로 rollout 을 찾는다(차례 끝 읽개와 같은 길).
            let id = match opts.session_id {
                Some(id) => id.to_string(),
                None => find_codex_session_id(dir, opts.cwd?, opts.since_ms)?,
            };
            let file = codex_rollout_file_for(dir, &id)?;
            last_said_from_codex_rollout(&read_whole(&file)?, opts.since_ms)
        }
        LastSaidRecord::OpencodeExport => {
            let id = match opts.session_id {
                Some(id) => id.to_string(),
                None => find_opencode_session_id(opts.opencode, opts.since_ms)?,
            };
            last_said_from_opencode_export(&opencode_export(opts.opencode, &id)?, opts.since_ms)
        }
        LastSaidRecord::PiSession => {
            let file = crate::pi_home::pi_session_file(opts.pi_home?, opts.session_id?)?;
            last_said_from_pi_session(&read_tail(&file)?, opts.since_ms)
        }
    }
}

/// 이 턴에 끝 선언(`objective.set` done)이 받아들여졌다고 하네스 기록이 말하는가 — 지금은 pi 세션 기록만 읽는다. 못 읽으면 `false`.
pub fn read_harness_declared_done(
    harness: AgentHarness,
    session_id: Option<&str>,
    pi_home: Option<&Path>,
    since_ms: i64,
) -> bool {
    if last_said_record_of(harness) != Some(LastSaidRecord::PiSession) {
        return false;
    }
    let (Some(home), Some(id)) = (pi_home, session_id) else {
        return false;
    };
    crate::pi_home::pi_session_file(home, id)
        .and_then(|f| read_tail(&f))
        .is_some_and(|t| pi_session_declared_done(&t, since_ms))
}

pub struct HarnessTurnEndOpts<'a> {
    /// 첫 턴은 아직 모른다 — `cwd` 로 찾는다.
    pub session_id: Option<&'a str>,
    pub cwd: &'a Path,
    pub since_ms: i64,
    /// codex 기록 자리. 없으면 codex 길은 `None`.
    pub codex_sessions_dir: Option<&'a Path>,
    /// omp 턴만 있다.
    pub omp_home: Option<&'a Path>,
}

/// 정본 `readHarnessTurnEnd` — 기록이 말하는 차례 상태. 읽을 기록이 없거나 못 읽으면 `None`.
pub fn read_harness_turn_end(
    harness: AgentHarness,
    opts: &HarnessTurnEndOpts<'_>,
) -> Option<RecordedTurnEnd> {
    match turn_end_record_of(harness)? {
        TurnEndRecord::OmpSession => {
            let file = omp_session_file(opts.omp_home?, opts.session_id?)?;
            turn_end_from_omp_session(&read_tail(&file)?, opts.since_ms)
        }
        TurnEndRecord::CodexRollout => {
            let dir = opts.codex_sessions_dir?;
            let id = match opts.session_id {
                Some(id) => id.to_string(),
                None => find_codex_session_id(dir, opts.cwd, opts.since_ms)?,
            };
            let file = codex_rollout_file_for(dir, &id)?;
            turn_end_from_codex_rollout(&read_tail(&file)?, opts.since_ms)
        }
    }
}

/// H11c-2 B3 — pi 세션 기록(`sessions/…/<id>.jsonl`)의 이 턴 마지막 assistant 메시지에 남은 오류를 갈래로(정본 없음, 12-10 실측
/// pi 1.4.0, 가짜 자격). pi 는 실패한 응답도 `stopReason: "error"` + `errorMessage` 로 남긴다:
/// - 죽은 API 키: `401 {"type":"error","error":{"type":"authentication_error",…}}` — 상태 숫자로 시작한다
/// - 만료·회수된 OAuth: `OAuth refresh failed for <제공자>: … (401): …` (갱신 거절 400·403 도 같다. 숫자 없는 망 오류는 아니다)
/// - 로그인이 아예 없음: `No API key found for <제공자>.` — 실측에서는 기록을 남기기 전에 끝났지만 남으면 같은 갈래다
///   (오퍼레이터 흔적 `auth.json` 비지 않은 객체가 그 계정을 미리 뺀다)
///
/// 이 셋은 `Credential`, 그 밖은 `Other`(계정을 넘기지 않는다). 이 턴 앞 기록·오류 없는 끝·assistant 아닌 끝은 `None`.
pub fn pi_turn_error_from_session(
    harness: AgentHarness,
    text: &str,
    since_ms: i64,
) -> Option<HarnessTurnError> {
    for rec in records_backward(text) {
        if rec.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if record_at(&rec).is_none_or(|at| at < since_ms) {
            return None;
        }
        let msg = rec.get("message")?;
        if msg.get("role").and_then(Value::as_str) != Some("assistant")
            || msg.get("stopReason").and_then(Value::as_str) != Some("error")
        {
            return None;
        }
        let message = msg
            .get("errorMessage")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let kind = if pi_credential_error(&message) {
            HarnessErrorKind::Credential
        } else {
            HarnessErrorKind::Other
        };
        return Some(HarnessTurnError {
            harness,
            kind,
            info: "error".to_string(),
            message,
        });
    }
    None
}

/// pi `errorMessage` 가 로그인 풀림인가 — 실측 문구 셋([`pi_turn_error_from_session`]). 사람 글이 섞일 수 없는 구조값 칸만 본다.
fn pi_credential_error(message: &str) -> bool {
    let m = message.trim_start();
    m.starts_with("401 ")
        || m.starts_with("No API key found for ")
        || (m.starts_with("OAuth refresh failed for ")
            && ["(400)", "(401)", "(403)"].iter().any(|c| m.contains(c)))
}

/// pi 의 이 턴 오류 — 이 시도 홈의 세션 기록에서만 읽는다(끝말 읽개와 같은 자리). 홈·세션 id 를 모르면 `None`.
pub fn read_pi_turn_error(
    harness: AgentHarness,
    pi_home: &Path,
    session_id: &str,
    since_ms: i64,
) -> Option<HarnessTurnError> {
    let file = crate::pi_home::pi_session_file(pi_home, session_id)?;
    pi_turn_error_from_session(harness, &read_tail(&file)?, since_ms)
}

/// H11c-2 B2 — opencode·kilo `export` 의 이 턴 마지막 assistant 메시지에 남은 오류를 갈래로(정본 없음, 12-10 실측
/// opencode 1.19.4·kilo 7.8.17). 로그인이 죽은 계정(만료·회수된 자격)은 `info.error` 에
/// `{"name":"APIError","data":{"message":"invalid x-api-key","statusCode":401,…}}` 를 남긴다 — 401 이면 `Credential`.
/// `ProviderAuthError`(opencode 가 제공자 인증을 못 할 때 쓰는 이름)도 `Credential`. 그 밖의 이름은 `Other`(계정을 넘기지 않는다).
/// 로그인이 아예 없는 계정은 제공자가 안 실려 메시지 자체가 없다(「Model not found」) — 오퍼레이터 흔적(`<app>/auth.json`)이
/// 그 계정을 후보에서 뺀다. 이 턴 앞 메시지면 `None`(지난 턴 오류를 이 시도 사실로 집지 않는다).
pub fn opencode_turn_error_from_export(
    harness: AgentHarness,
    json: &str,
    since_ms: i64,
) -> Option<HarnessTurnError> {
    let last = opencode_last_message(json)?;
    let info = last.get("info").filter(|i| i.is_object())?;
    if info.get("role").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    let created = info
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(Value::as_f64)?;
    if created < since_ms as f64 {
        return None;
    }
    let err = info.get("error").filter(|e| e.is_object())?;
    let name = err
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let data = err.get("data");
    let status = data
        .and_then(|d| d.get("statusCode"))
        .and_then(Value::as_i64);
    let message = data
        .and_then(|d| d.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let kind = match (name.as_str(), status) {
        ("ProviderAuthError", _) | ("APIError", Some(401)) => HarnessErrorKind::Credential,
        _ => HarnessErrorKind::Other,
    };
    Some(HarnessTurnError {
        harness,
        kind,
        info: name,
        message,
    })
}

/// opencode·kilo 의 이 턴 오류 — 세션을 모르면(첫 턴) 작업 폴더·이 턴 시각으로 찾는다(차례 끝 읽개와 같은 길).
pub fn read_opencode_turn_error(
    harness: AgentHarness,
    call: OpencodeCall<'_>,
    session_id: Option<&str>,
    since_ms: i64,
) -> Option<HarnessTurnError> {
    let id = match session_id {
        Some(id) => id.to_string(),
        None => find_opencode_session_id(call, since_ms)?,
    };
    opencode_turn_error_from_export(harness, &opencode_export(call, &id)?, since_ms)
}

/// 정본 `readOpencodeTurnState` — 세션 id 를 모르면(첫 턴) 워크스페이스로 찾는다. 명령 실패·형식 불일치는 `None`(모른다).
pub fn read_opencode_turn_state(
    call: OpencodeCall<'_>,
    session_id: Option<&str>,
    since_ms: i64,
) -> Option<RecordedTurnEnd> {
    let id = match session_id {
        Some(id) => id.to_string(),
        None => find_opencode_session_id(call, since_ms)?,
    };
    opencode_turn_state_from_export(&opencode_export(call, &id)?, since_ms)
}

#[cfg(test)]
#[path = "harness_records_tests.rs"]
mod tests;
