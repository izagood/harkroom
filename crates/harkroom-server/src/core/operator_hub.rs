//! 오퍼레이터 허브(C2a, TS `ws/operatorHub.ts`) — 붙어 있는 오퍼레이터와 그들이 `hello` 로 알린 것(능력·러너·박동)을
//! **연결이 살아 있는 동안만** 든다. 저장하지 않는 이유는 TS 와 같다: 능력은 살아 있을 때의 사실이지 기록이 아니다.
//!
//! API 는 TS 의 11개 메서드를 그대로 옮긴다 — 소비자(배정·스레드 모델·계정·계정 삭제·머지 계정·릴레이·MCP)가 C2b~C5 에서
//! 이 허브를 부른다. 이벤트(`onFrame`·`onClose`)는 broadcast 로 내고, 받는 쪽은 `subscribe_*` 로 받는다.
//!
//! 프레임 파서는 TS `parseOperatorFrame` 처럼 **얕다**: `type` 이 아는 것인지·다중화 키 `runnerId` 가 있는지만 본다.
//! 박동 본문(`status`)은 `parse_operator_status` 가 허용한 칸만 골라 새로 만든다(H5 — 토큰·경로 같은 값이 실려 와도 들지 않는다).
use super::work_frame_cap::{self, Verdict, WorkFrameCap};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc};

/// 소켓으로 내보낼 것. WS 루프(`operator.rs`)가 받아 쓴다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpOut {
    Text(String),
    Close(u16, &'static str),
}

/// 파싱된 오퍼레이터 → 서버 프레임(TS `OperatorToServerFrame`). 본문의 깊은 검증은 받는 쪽 일이다.
pub type Frame = Arc<Map<String, Value>>;

const OPERATOR_TYPES: &[&str] = &[
    "hello",
    "capabilities",
    "runner.started",
    "runner.exited",
    "runner.parked",
    "runner.announce",
    "session.started",
    "session.updated",
    "session.ended",
    "pty.output",
    "pty.replay",
    "interactive.opened",
    "interactive.error",
    "session.cancel.ack",
    "attention.required",
    "status",
    "upgrade.progress",
    "local.input",
    "gh.report",
    "gh.lines.result",
    "wake.ack",
    "work.claim",
    "work.renew",
    "work.release",
    "work.pull",
    "account.pools",
    "usage.report",
];
const SERVER_TYPES: &[&str] = &[
    "assign",
    "unassign",
    "assign.synced",
    "agent.restart",
    "runner.kill",
    "pty.replay.request",
    "pty.input",
    "pty.resize",
    "viewer.count",
    "session.cancel",
    "interactive.open",
    "local.writer",
    "local.view",
    "gh.lines.set",
    "wake",
    "work.claimed",
    "work.renewed",
    "work.pulled",
    "work.nudge",
    "usage.upload",
    "usage.refresh",
];
const NO_RUNNER_ID: &[&str] = &[
    "hello",
    "runner.parked",
    "capabilities",
    "status",
    "upgrade.progress",
    "gh.report",
    "gh.lines.result",
    "gh.lines.set",
    "wake",
    "wake.ack",
    "work.claim",
    "work.renew",
    "work.release",
    "work.claimed",
    "work.renewed",
    "work.pull",
    "work.pulled",
    "work.nudge",
    "account.pools",
    "usage.report",
    "usage.upload",
    "usage.refresh",
    "assign",
    "unassign",
    "assign.synced",
    "agent.restart",
];

/// TS `isVersionString` — 빈 문자열이 아니고 64자(UTF-16 단위) 이하.
/// hello 의 기기 표지 칸(H1) — `operator` 표의 `platform`·`arch`·`install_kind`·`update_channel` 로 간다.
pub const DEVICE_LABEL_KEYS: &[&str] = &["platform", "arch", "installKind", "updateChannel"];

/// 표지 값 하나 — 소문자·숫자·`_`·`.`·`-` 1~32자(오퍼레이터 `hello::label_ok` 와 같다). 그대로 DB·목록에 실리므로 좁게 받는다.
pub fn is_device_label(v: &Value) -> bool {
    matches!(v, Value::String(s) if (1..=32).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')))
}

pub fn is_version_string(v: &Value) -> bool {
    matches!(v, Value::String(s) if !s.is_empty() && utf16_len(s) <= 64)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn parse(raw: &str, known: &[&str]) -> Option<Map<String, Value>> {
    let Ok(Value::Object(mut frame)) = serde_json::from_str::<Value>(raw) else {
        return None;
    };
    let ty = frame.get("type")?.as_str()?.to_owned();
    if !known.contains(&ty.as_str()) {
        return None;
    }
    if !NO_RUNNER_ID.contains(&ty.as_str()) && !frame.get("runnerId").is_some_and(Value::is_string)
    {
        return None;
    }
    if matches!(ty.as_str(), "agent.restart" | "runner.parked")
        && !frame.get("agentId").is_some_and(Value::is_string)
    {
        return None;
    }
    if matches!(ty.as_str(), "wake" | "wake.ack")
        && !frame.get("wakeId").is_some_and(Value::is_string)
    {
        return None;
    }
    // 잡기(I2b): 답을 짝지을 `requestId`, 놓기는 `workId`.
    if matches!(
        ty.as_str(),
        "work.claim" | "work.renew" | "work.claimed" | "work.renewed" | "work.pull" | "work.pulled"
    ) && !frame.get("requestId").is_some_and(Value::is_string)
    {
        return None;
    }
    if ty == "work.release" && !frame.get("workId").is_some_and(Value::is_string) {
        return None;
    }
    // 반납 알림(X4b)은 에이전트 id 하나뿐이다.
    if ty == "work.nudge" && !frame.get("agentId").is_some_and(Value::is_string) {
        return None;
    }
    // 버전이 틀린 모양이면 hello 를 버리지 않고 버전만 뗀다(TS 와 같음).
    if ty == "hello" && frame.get("version").is_some_and(|v| !is_version_string(v)) {
        frame.remove("version");
    }
    // 기기 표지(H1)도 같다 — 모양이 틀린 칸만 뗀다.
    if ty == "hello" {
        for k in DEVICE_LABEL_KEYS {
            if frame.get(*k).is_some_and(|v| !is_device_label(v)) {
                frame.remove(*k);
            }
        }
    }
    Some(frame)
}

/// TS `parseOperatorFrame`.
pub fn parse_operator_frame(raw: &str) -> Option<Map<String, Value>> {
    parse(raw, OPERATOR_TYPES)
}

/// TS `parseServerFrame` — 서버가 보내는 프레임의 모양 점검(시험·`send` 의 디버그 단언).
pub fn parse_server_frame(raw: &str) -> Option<Map<String, Value>> {
    parse(raw, SERVER_TYPES)
}

/// 반납 알림 프레임(X4b) — 에이전트 id 만(자격 이름·줄 id·스레드를 싣지 않는다).
pub fn nudge_frame(agent_id: &str) -> Value {
    json!({"type": "work.nudge", "agentId": agent_id})
}

/// TS `isMachineDigest` — sha256 hex 64자(소문자).
pub fn is_machine_digest(v: &Value) -> bool {
    matches!(v, Value::String(s) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

// ---- 박동(TS `parseOperatorStatus`) ----

/// 박동의 `waitReasons`(새 턴이 기다리는 이유)가 받는 낱말 — 싣는 순서도 이 순서다. 정본은 shared `OperatorWaitReason`.
const WAIT_REASONS: [&str; 5] = ["cpu", "memory", "disk", "ceiling", WAIT_OTHER];
/// 이 판이 모르는 이유.
const WAIT_OTHER: &str = "other";
/// 앞에서 이만큼만 본다 — 낱말은 다섯이라 넘치는 목록은 정상이 아니다.
const MAX_WAIT_REASONS: usize = 64;
const MAX_CREDENTIALS: usize = 64;
const MAX_STATUS_AGENTS: usize = 256;
/// 거절 까닭 글자 상한.
const MAX_REASON: usize = 512;
/// `missingMcp` 이름 수·글자 상한.
const MAX_MISSING_MCP: usize = 32;
const MAX_MCP_NAME: usize = 64;
/// 한 기기가 알린 에이전트를 한 번에 보는 상한 — 떠 있는 것부터 센다.
const MAX_ANNOUNCED: usize = 4096;
pub const MAX_STATUS_MCP: usize = 64;
const JS_MAX_SAFE: f64 = 9_007_199_254_740_991.0;

/// TS `count` — 0 이상 정수이고 상한 이하. JSON 수가 `1.0` 이어도 정수로 본다(JS 와 같음).
fn count(v: Option<&Value>, max: f64) -> Option<u64> {
    let n = v?.as_f64()?;
    (n.fract() == 0.0 && n >= 0.0 && n <= max).then_some(n as u64)
}

/// TS `shortText` — 비지 않고 `max` 자(UTF-16) 이하, 제어 문자(U+0000–U+001F) 없음.
fn short_text(v: Option<&Value>, max: usize) -> Option<&str> {
    let s = v?.as_str()?;
    (!s.is_empty() && utf16_len(s) <= max && !s.chars().any(|c| (c as u32) < 0x20)).then_some(s)
}

fn credential_name_ok(s: &str) -> bool {
    // /^[a-z0-9][a-z0-9._-]{0,47}$/
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 48
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

fn mcp_name_ok(s: &str) -> bool {
    // /^[a-z0-9-]{1,32}$/
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn fingerprint_ok(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 이 프로세스의 허브 — 소켓을 여는 쪽이 한 번 걸어 두면, 라우터 밖에서 도는 루프(`loops::stale`)가 박동을 읽는다.
/// 걸리지 않았으면(오퍼레이터 소켓이 꺼진 프로세스) `None` — 읽는 쪽은 「모름」으로 다룬다.
static PROCESS_HUB: std::sync::OnceLock<OperatorHub> = std::sync::OnceLock::new();

/// 프로세스 허브를 건다. 두 번째부터는 무시한다(허브는 프로세스에 하나다).
pub fn set_process_hub(hub: OperatorHub) {
    let _ = PROCESS_HUB.set(hub);
}

pub fn process_hub() -> Option<OperatorHub> {
    PROCESS_HUB.get().cloned()
}

/// 박동 본문을 허용한 칸만 골라 새 객체로 만든다. 필수는 `turns.running` 하나, 나머지는 틀리면 그 칸만 뗀다.
pub fn parse_operator_status(value: &Value) -> Option<Value> {
    let v = value.as_object()?;
    let turns = v.get("turns").and_then(Value::as_object);
    let running = count(turns.and_then(|t| t.get("running")), 10_000.0)?;
    // TS: `count(max) || null` — 0 도 null 이 된다.
    let max = count(turns.and_then(|t| t.get("max")), 10_000.0).filter(|n| *n != 0);
    let mut out = Map::new();
    out.insert("turns".into(), json!({ "running": running, "max": max }));
    if let Some(p) = v.get("platform").and_then(Value::as_str)
        && matches!(p, "darwin" | "linux" | "win32")
    {
        out.insert("platform".into(), json!(p));
    }
    if let Some(s) = short_text(v.get("startedAt"), 40)
        && let Some(iso) = normalize_iso(s)
    {
        out.insert("startedAt".into(), json!(iso));
    }
    let bytes = |o: Option<&Value>| -> Option<Map<String, Value>> {
        let r = o?.as_object()?;
        let total = count(r.get("totalBytes"), JS_MAX_SAFE)?;
        let free = count(r.get("freeBytes"), JS_MAX_SAFE)?;
        (free <= total).then(|| {
            let mut m = Map::new();
            m.insert("totalBytes".into(), json!(total));
            m.insert("freeBytes".into(), json!(free));
            m
        })
    };
    if let Some(mut memory) = bytes(v.get("memory")) {
        if let Some(rss) = count(
            v.get("memory").and_then(|m| m.get("turnRssBytes")),
            JS_MAX_SAFE,
        ) {
            memory.insert("turnRssBytes".into(), json!(rss));
        }
        out.insert("memory".into(), Value::Object(memory));
    }
    if let Some(disk) = bytes(v.get("disk")) {
        out.insert("disk".into(), Value::Object(disk));
    }
    if let Some(sent) = v.get("waitReasons").and_then(Value::as_array) {
        // 모르는 낱말은 버리지 않고 `other` 로 바꾼다 — 버려서 빈 목록이 되면 「기다리지 않는다」로 읽힌다.
        let sent: HashSet<&str> = sent
            .iter()
            .take(MAX_WAIT_REASONS)
            .map(|s| {
                s.as_str()
                    .filter(|s| WAIT_REASONS.contains(s))
                    .unwrap_or(WAIT_OTHER)
            })
            .collect();
        let reasons: Vec<&str> = WAIT_REASONS
            .into_iter()
            .filter(|r| sent.contains(r))
            .collect();
        out.insert("waitReasons".into(), json!(reasons));
    }
    // null 은 「기기가 모른다」, 없음은 「옛 기기」다 — 둘을 가른다.
    if let Some(mixed) = v
        .get("mixedTurns")
        .filter(|m| m.is_boolean() || m.is_null())
    {
        out.insert("mixedTurns".into(), mixed.clone());
    }
    if let Some(list) = v.get("runners").and_then(Value::as_array) {
        let runners: Vec<Value> = list
            .iter()
            .take(MAX_STATUS_AGENTS)
            .filter_map(|r| {
                let r = r.as_object()?;
                let agent = short_text(r.get("agentId"), 64)?;
                let n = count(r.get("turns"), 10_000.0)?;
                Some(json!({ "agentId": agent, "turns": n }))
            })
            .collect();
        out.insert("runners".into(), Value::Array(runners));
    }
    if let Some(list) = v.get("credentials").and_then(Value::as_array) {
        let creds: Vec<Value> = list
            .iter()
            .take(MAX_CREDENTIALS)
            .filter_map(|c| {
                let r = c.as_object()?;
                let kind = r
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|k| matches!(*k, "claude" | "codex" | "mcp" | "gh"))?;
                let state = r
                    .get("state")
                    .and_then(Value::as_str)
                    .filter(|k| matches!(*k, "present" | "expired" | "missing"))?;
                let name = r
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| credential_name_ok(n))?;
                let agent_ids: Vec<&str> = r
                    .get("agentIds")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| short_text(Some(x), 64))
                            .take(MAX_STATUS_AGENTS)
                            .collect()
                    })
                    .unwrap_or_default();
                Some(json!({ "kind": kind, "name": name, "state": state, "agentIds": agent_ids }))
            })
            .collect();
        out.insert("credentials".into(), Value::Array(creds));
    }
    if let Some(mcp) = parse_mcp_status(v.get("mcp")) {
        out.insert("mcp".into(), Value::Array(mcp));
    }
    Some(Value::Object(out))
}

fn parse_mcp_status(value: Option<&Value>) -> Option<Vec<Value>> {
    let list = value?.as_array()?;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for e in list.iter().take(MAX_STATUS_MCP) {
        let Some(r) = e.as_object() else { continue };
        let Some(name) = r
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| mcp_name_ok(n))
        else {
            continue;
        };
        let Some(defined) = r.get("defined").and_then(Value::as_bool) else {
            continue;
        };
        if !seen.insert(name.to_owned()) {
            continue;
        }
        let mut entry = Map::new();
        entry.insert("name".into(), json!(name));
        entry.insert("defined".into(), json!(defined));
        if defined {
            if let Some(s) = r
                .get("source")
                .and_then(Value::as_str)
                .filter(|s| matches!(*s, "operator" | "claude"))
            {
                entry.insert("source".into(), json!(s));
            }
            if let Some(t) = r
                .get("transport")
                .and_then(Value::as_str)
                .filter(|s| matches!(*s, "stdio" | "http" | "sse"))
            {
                entry.insert("transport".into(), json!(t));
            }
            if let Some(b) = r.get("oauth").and_then(Value::as_bool) {
                entry.insert("oauth".into(), json!(b));
            }
            if let Some(a) = r.get("auth").and_then(Value::as_str).filter(|s| {
                matches!(
                    *s,
                    "none" | "pending" | "ok" | "expired" | "rejected" | "error"
                )
            }) {
                entry.insert("auth".into(), json!(a));
            }
            if let Some(at) = short_text(r.get("authAt"), 40).and_then(normalize_iso) {
                entry.insert("authAt".into(), json!(at));
            }
            if let Some(fp) = r
                .get("clientIdFp")
                .and_then(Value::as_str)
                .filter(|s| fingerprint_ok(s))
            {
                entry.insert("clientIdFp".into(), json!(fp));
            }
        }
        out.push(Value::Object(entry));
    }
    Some(out)
}

// ---- 시각(ISO 8601) ----
// TS 는 `new Date(x).toISOString()` 으로 다듬는다. JS `Date.parse` 가 받는 꼴은 넓지만 오퍼레이터는 언제나
// `toISOString()` 을 보낸다 — 여기서는 RFC 3339 꼴(`YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`)만 받는다. 그 밖은 칸을 뗀다.

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 유닉스 밀리초 → `toISOString()` 꼴(`2026-11-14T11:16:37.000Z`).
pub fn iso_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

pub fn now_iso() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    iso_from_ms(ms)
}

fn normalize_iso(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = b.get(r)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| std::str::from_utf8(part).ok()?.parse().ok())?
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d, h, mi, se) = (
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
        num(17..19)?,
    );
    let mut i = 19;
    let mut ms = 0i64;
    if b[i] == b'.' {
        let start = i + 1;
        i = start;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let digits = &s[start..i];
        if digits.is_empty() {
            return None;
        }
        let mut three = digits.chars().take(3).collect::<String>();
        while three.len() < 3 {
            three.push('0');
        }
        ms = three.parse().ok()?;
    }
    let offset_min = match &s[i..] {
        "Z" => 0,
        rest if rest.len() == 6
            && (rest.starts_with('+') || rest.starts_with('-'))
            && &rest[3..4] == ":" =>
        {
            let oh = num(i + 1..i + 3)?;
            let om = num(i + 4..i + 6)?;
            if oh > 23 || om > 59 {
                return None;
            }
            let v = oh * 60 + om;
            if rest.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&mo)
        || d < 1
        || d > dim[(mo - 1) as usize]
        || h > 24
        || mi > 59
        || se > 59
    {
        return None;
    }
    // JS 는 24:00:00 만 24시로 받는다.
    if h == 24 && (mi != 0 || se != 0 || ms != 0) {
        return None;
    }
    let total =
        days_from_civil(y, mo, d) * 86_400_000 + ((h * 60 + mi - offset_min) * 60 + se) * 1000 + ms;
    Some(iso_from_ms(total))
}

// ---- 허브 ----

/// 이 연결에 실린 담당 수 — 러너가 떠 있거나 풀 에이전트로 알린 에이전트(겹치면 한 번). 로그에는 수만 싣는다.
fn carried_agents(e: &LiveOperator) -> usize {
    let mut seen: HashSet<&str> = e.pool_agents.iter().map(String::as_str).collect();
    seen.extend(e.runners.values().map(String::as_str));
    seen.len()
}

/// 연결의 첫 hello 로그 한 줄. `op`·`conn` 이 첫 박동 줄과 같은 키다. 에이전트 id·기기 표지·능력은 싣지 않는다.
fn first_hello_line(op: &str, e: &LiveOperator, now: Instant) -> String {
    format!(
        "core: operator hello op={op} conn={} sinceConnectMs={} agents={}",
        e.conn,
        now.saturating_duration_since(e.since).as_millis(),
        carried_agents(e),
    )
}

/// 연결의 첫 박동 로그 한 줄(두 번째 박동부터는 없다). `turns` 는 [`parse_operator_status`] 를 지난 값이다.
/// `turnsMax` 는 알린 상한이고, 안 알렸거나 `0`(상한 없음)이면 `null` 이다. hello 없이 박동이 먼저 오면 `sinceHelloMs=null`.
fn first_status_line(op: &str, e: &LiveOperator, turns: Option<&Value>, now: Instant) -> String {
    let num = |n: Option<u128>| n.map_or_else(|| "null".to_owned(), |n| n.to_string());
    let max = turns
        .and_then(|t| t.get("max"))
        .and_then(Value::as_u64)
        .map(u128::from);
    let since_hello = e
        .hello_at
        .map(|h| now.saturating_duration_since(h).as_millis());
    format!(
        "core: operator first status op={op} conn={} sinceConnectMs={} sinceHelloMs={} turnsMax={} agents={}",
        e.conn,
        now.saturating_duration_since(e.since).as_millis(),
        num(since_hello),
        num(max),
        carried_agents(e),
    )
}

struct LiveOperator {
    conn: u64,
    tx: mpsc::UnboundedSender<OpOut>,
    capabilities: Option<Value>,
    /// hello 에 `wakeFrames: true` 가 있었는가(E2a) — 없으면 `wake` 프레임을 보내지 않는다. 새 연결은 hello 전까지 false.
    wake_frames: bool,
    /// hello 에 `workNudge: true` 가 있었는가(X4b) — 없으면 `work.nudge` 를 보내지 않는다. 새 연결은 hello 전까지 false.
    work_nudge: bool,
    /// hello 에 `usageReport: true` 가 있었는가 — 구독 사용량을 올릴 줄 알고 `usage.upload` 를 받는다. 새 연결은 hello 전까지 false.
    usage_report: bool,
    /// hello 에 `usageRefresh: true` 가 있었는가 — 새로고침(`usage.refresh`)을 받을 줄 안다.
    usage_refresh: bool,
    /// 이 연결이 「깨움으로 러너를 빌려 띄운다」고 알린 풀 에이전트(hello 의 `poolAgents` · `runner.parked`). 연결이 바뀌면 비운다.
    /// 알림일 뿐이다 — 그 에이전트가 이 오퍼레이터에 배정됐는지는 읽는 쪽이 `agent_assignment` 로 따로 본다.
    pool_agents: HashSet<String>,
    /// runnerId → agentId.
    runners: HashMap<String, String>,
    /// 마지막 박동(허용한 칸만 + `receivedAt`).
    status: Option<Value>,
    /// 이 연결이 선 때 — 첫 hello·첫 박동까지 걸린 시간을 로그에 적는 데만 쓴다.
    since: Instant,
    /// 이 연결의 첫 hello 를 받은 때(로그는 연결마다 한 번).
    hello_at: Option<Instant>,
}

#[derive(Default)]
struct State {
    live: HashMap<String, LiveOperator>,
    /// (오퍼레이터, 에이전트) → 그 기기가 시작을 거절한 까닭·시각. 한 기기의 거절이 다른 기기 것을 덮거나 지우지 않는다.
    refusals: HashMap<(String, String), (String, String)>,
    /// (오퍼레이터, 에이전트) → 그 기기에 정의가 없어 **빼고 띄운** MCP 이름들(`runner.started` 의 `missingMcp`). 보이기만 한다.
    missing_mcp: HashMap<(String, String), Vec<String>>,
    /// `work.*` 프레임 상한 장부 — **오퍼레이터 id** 로 쥔다(다시 붙어도 이어진다). 쉬는 장부는 연결이 바뀔 때 치운다.
    work_caps: HashMap<String, WorkFrameCap>,
    /// 잡기 일꾼의 줄([`OperatorHub::work_frames`]) — `work.*` 만 다닌다. 일꾼이 없으면 `work.*` 는 버린다.
    work_tx: Option<mpsc::Sender<(String, Frame)>>,
    /// 다시 시작을 보냈고 앞 러너가 아직 물러나지 않은 것 — (오퍼레이터, 에이전트) → 그때 돌던 러너들.
    /// 보이기만 한다(권한·배달 판정에 쓰지 않는다). 서버가 다시 뜨면 잊는다.
    restarts: HashMap<(String, String), PendingRestart>,
}

/// `runner.started` 의 `missingMcp`(순수) — 이름만, 상한 안의 것만. 없거나 틀린 꼴이면 빈 목록(옛 오퍼레이터).
fn missing_names(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|n| short_text(Some(n), MAX_MCP_NAME))
        .take(MAX_MISSING_MCP)
        .map(str::to_owned)
        .collect()
}

/// [`runner_view`] 의 재료.
struct RunnerFacts<'a> {
    online: bool,
    running: bool,
    /// 부르면 러너를 띄우는 풀 에이전트로 알렸다.
    pool: bool,
    refusal: Option<&'a (String, String)>,
    missing_mcp: &'a [String],
}

/// 기기 하나에서 러너의 모습(순수) — `{ state, reason?, at?, missingMcp? }`.
/// `state`: `offline`(기기가 안 붙음) · `running`(러너가 떠 있음) · `refused`(시작을 거절함, `reason`·`at`) ·
/// `ready`(러너는 내려가 있고 부르면 뜸) · `unknown`(붙어 있으나 아무 말이 없다 — hello 전이거나, 거절을 알리지 않는 옛 오퍼레이터).
fn runner_view(f: &RunnerFacts) -> Value {
    let state = if !f.online {
        "offline"
    } else if f.running {
        "running"
    } else if f.refusal.is_some() {
        "refused"
    } else if f.pool {
        "ready"
    } else {
        "unknown"
    };
    let mut v = json!({ "state": state });
    if let ("refused", Some((reason, at))) = (state, f.refusal) {
        v["reason"] = json!(reason);
        v["at"] = json!(at);
    }
    if matches!(state, "running" | "ready") && !f.missing_mcp.is_empty() {
        v["missingMcp"] = json!(f.missing_mcp);
    }
    v
}

struct PendingRestart {
    at: String,
    since: Instant,
    runners: HashSet<String>,
}

/// 다시 시작을 기다리는 표시를 이만큼 지나면 버린다. 오퍼레이터는 하던 일을 10분까지 기다린다 — 그보다 넉넉히.
const RESTART_WAIT: Duration = Duration::from_secs(15 * 60);

/// 허브가 아는 「그 기기에서 그 에이전트」의 지금 모습(보이는 값).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentOnDevice {
    /// 기기가 붙어 있다.
    pub online: bool,
    /// 붙은 뒤 첫 hello 를 받았다 — 아니면 러너 목록을 아직 모른다.
    pub reported: bool,
    /// 떠 있는 러너 수.
    pub runners: usize,
    /// 다시 시작을 기다리기 시작한 시각(ISO).
    pub restart_requested_at: Option<String>,
}

/// 허브 — 프로세스에 하나. 복제는 같은 허브를 가리킨다.
#[derive(Clone)]
pub struct OperatorHub {
    state: Arc<Mutex<State>>,
    frames: broadcast::Sender<(String, Frame)>,
    closes: broadcast::Sender<String>,
    link: Arc<Mutex<Option<mpsc::UnboundedSender<LinkEvent>>>>,
    caps: Arc<Mutex<Weak<CapPending>>>,
    /// 구독 사용량 보고(`usage.report`)만 다니는 줄 — 공용 프레임 줄에 싣지 않는다.
    usage: super::provider_usage::Lane,
    born: Instant,
}

/// 능력 스냅숏 피드(`operator_capability` 표 쓰기). 허브 잠금 **안에서** 내므로 같은 오퍼레이터의 「앞 연결 끊김 → 새 연결 hello」
/// 순서가 표 쓰기에서도 뒤집히지 않는다. `None` 은 「이 오퍼레이터의 능력을 모른다」(줄을 지운다).
///
/// 줄이 아니라 **오퍼레이터별 마지막 값 하나**만 쥔다(coalesce) — 같은 오퍼레이터가 프레임을 몰아 보내도 쌓이는 것은
/// 오퍼레이터 수 × [`super::operator_capability::MAX_BODY_BYTES`] 를 넘지 않는다. 같은 오퍼레이터의 마지막 값이 곧 표의 최종
/// 상태이므로 「끊김 → 새 hello」가 접혀도 결과는 같다. 본문은 내기 **전에** 직렬화·상한 검사를 해서 큰 프레임을 복제해 쌓지
/// 않는다(`None` = 지운다).
#[derive(Debug, Clone, PartialEq)]
pub struct CapEvent(pub String, pub Option<String>);

/// 능력 스냅숏 대기 칸 — 허브는 [`Weak`] 로만 가리킨다. 일꾼이 끝나 [`CapFeed`] 가 버려지면 허브는 더 쌓지 않는다.
#[derive(Default)]
pub struct CapPending {
    map: Mutex<HashMap<String, Option<String>>>,
    notify: tokio::sync::Notify,
}

/// 능력 스냅숏 피드(일꾼 하나가 쥔다).
pub struct CapFeed(Arc<CapPending>);

impl CapFeed {
    /// 쌓인 값을 다 가져간다. 비어 있으면 새 값이 올 때까지 기다린다.
    pub async fn next_batch(&self) -> Vec<CapEvent> {
        loop {
            let notified = self.0.notify.notified();
            let batch = self.take();
            if !batch.is_empty() {
                return batch;
            }
            notified.await;
        }
    }

    /// 쌓인 값을 기다리지 않고 다 가져간다.
    pub fn take(&self) -> Vec<CapEvent> {
        std::mem::take(&mut *self.0.map.lock().unwrap_or_else(|e| e.into_inner()))
            .into_iter()
            .map(|(id, body)| CapEvent(id, body))
            .collect()
    }
}

/// 릴레이 전용 피드(C6c-3). 프레임과 close 를 **한 줄로, 빠짐없이** 낸다.
///
/// broadcast(4096칸)는 받는 쪽이 밀리면 `Lagged` 로 앞 프레임을 건너뛴다 — 박동·버전 같은 소비자는 다음 값이 앞 값을
/// 덮으니 괜찮지만, 릴레이는 그 프레임이 PTY 바이트라 조용히 빠지면 화면이 깨진다. 그래서 릴레이는 broadcast 를 쓰지 않고
/// 이 mpsc 를 받는다. 받는 쪽(`relay_link`)은 DB 를 기다리지 않고 키별 일꾼에 나눠 주기만 하므로 이 줄은 곧바로 비워진다.
/// 프레임과 close 가 같은 줄이라 「close 뒤에 같은 오퍼레이터의 새 hello」 순서도 그대로다.
#[derive(Debug, Clone)]
pub enum LinkEvent {
    Frame(String, Frame),
    Close(String),
}

impl Default for OperatorHub {
    fn default() -> Self {
        Self::new()
    }
}

/// `add_operator` 가 돌려주는 등록 표. `detach` 로 지운다(소켓 close 경로) — 이미 교체됐으면 아무 일도 없다.
pub struct Registration {
    pub operator_id: String,
    conn: u64,
}

impl OperatorHub {
    pub fn new() -> Self {
        Self {
            state: Arc::default(),
            frames: broadcast::channel(4096).0,
            closes: broadcast::channel(256).0,
            link: Arc::default(),
            caps: Arc::default(),
            usage: Default::default(),
            born: Instant::now(),
        }
    }

    /// 능력 스냅숏 피드를 연다(프로세스에 하나 — 다시 부르면 앞 피드는 닫힌다).
    pub fn capability_feed(&self) -> CapFeed {
        let pending = Arc::new(CapPending::default());
        *self.caps.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&pending);
        CapFeed(pending)
    }

    /// 허브 잠금을 쥔 채로 부른다(순서 보장 — 같은 오퍼레이터의 마지막 값이 남는다).
    fn cap_event(&self, operator_id: &str, caps: Option<&Value>) {
        let Some(pending) = self
            .caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .upgrade()
        else {
            return;
        };
        let body = super::operator_capability::body_of(caps);
        pending
            .map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(operator_id.to_owned(), body);
        pending.notify.notify_one();
    }

    /// 릴레이 피드를 연다(프로세스에 하나 — 다시 부르면 앞 피드는 닫힌다).
    pub fn link_feed(&self) -> mpsc::UnboundedReceiver<LinkEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.link.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        rx
    }

    fn feed(&self, ev: LinkEvent) {
        if let Some(tx) = &*self.link.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = tx.send(ev);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// TS `addOperator` — 같은 오퍼레이터가 두 번 붙으면 앞 소켓을 4409 로 끊고 `close` 를 낸다.
    pub fn add_operator(
        &self,
        operator_id: &str,
        tx: mpsc::UnboundedSender<OpOut>,
    ) -> Registration {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let conn = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let previous = {
            let mut st = self.lock();
            let prev = st.live.insert(
                operator_id.to_owned(),
                LiveOperator {
                    conn,
                    tx,
                    capabilities: None,
                    wake_frames: false,
                    work_nudge: false,
                    usage_report: false,
                    usage_refresh: false,
                    pool_agents: HashSet::new(),
                    runners: HashMap::new(),
                    status: None,
                    since: Instant::now(),
                    hello_at: None,
                },
            );
            // 쉬는 상한 장부(끊긴 오퍼레이터의 것)는 여기서 치운다 — 남는 것은 붙어 있거나 아직 식지 않은 것뿐이다.
            let now = Instant::now();
            let State {
                live, work_caps, ..
            } = &mut *st;
            work_caps.retain(|id, cap| live.contains_key(id) || !cap.idle(now));
            // 새 연결은 hello 전까지 능력을 모른다(TS 와 같음) — 앞 연결의 줄이 남아 있으면 지운다.
            self.cap_event(operator_id, None);
            prev
        };
        if let Some(prev) = previous {
            let _ = prev.tx.send(OpOut::Close(
                4409,
                "replaced by a newer operator connection",
            ));
            let _ = self.closes.send(operator_id.to_owned());
            self.feed(LinkEvent::Close(operator_id.to_owned()));
        }
        Registration {
            operator_id: operator_id.to_owned(),
            conn,
        }
    }

    pub fn detach(&self, reg: &Registration) {
        let removed = {
            let mut s = self.lock();
            if s.live
                .get(&reg.operator_id)
                .is_some_and(|e| e.conn == reg.conn)
            {
                s.live.remove(&reg.operator_id);
                // 끊긴 기기는 「거절」이 아니라 「꺼짐」이다. 빠진 MCP 는 러너가 살아 다시 붙을 수 있어 hello 때 가린다.
                s.refusals.retain(|(op, _), _| *op != reg.operator_id);
                self.cap_event(&reg.operator_id, None);
                true
            } else {
                false
            }
        };
        if removed {
            let _ = self.closes.send(reg.operator_id.clone());
            self.feed(LinkEvent::Close(reg.operator_id.clone()));
        }
    }

    /// TS `onOperatorMessage` — 파싱 실패·모르는 타입·등록 없는 오퍼레이터는 조용히 버린다.
    /// `reg` 로 부르는 까닭: 교체된 앞 소켓이 닫히기 전에 보낸 프레임이 새 연결의 상태를 덮지 않게(TS 는 id 로만 찾는다 —
    /// 같은 틱 안에서 앞 소켓의 메시지가 더 오지 않는 Node 와 달리, 여기는 앞 소켓의 루프가 아직 돌 수 있다).
    pub fn on_operator_message(&self, reg: &Registration, raw: &str) {
        if let Some(line) = self.take_operator_message(reg, raw) {
            eprintln!("{line}");
        }
    }

    /// [`on_operator_message`](Self::on_operator_message) 의 몸통. 돌려주는 것은 남길 로그 한 줄이다 — 연결마다 첫 hello 와
    /// 첫 박동에만 있다(서버가 다시 뜬 뒤 「다시 붙음 → 첫 박동」 사이가 얼마였는지 재는 데 쓴다). 잠금 밖에서 찍는다.
    fn take_operator_message(&self, reg: &Registration, raw: &str) -> Option<String> {
        // 크기는 JSON 을 풀기 전에 본다.
        if super::provider_usage::oversized(raw) {
            return None;
        }
        let frame = parse_operator_frame(raw)?;
        let id = &reg.operator_id;
        let mut note = None;
        {
            let mut s = self.lock();
            let State {
                live,
                refusals,
                missing_mcp,
                work_caps,
                work_tx,
                restarts,
            } = &mut *s;
            let entry = live.get_mut(id).filter(|e| e.conn == reg.conn)?;
            let kind = frame.get("type").and_then(Value::as_str).unwrap_or("");
            // `work.*` 는 오퍼레이터별 상한으로 가른 뒤 **일꾼 전용 줄**로만 보낸다([`super::work_frame_cap`]). 모든 프레임이
            // 다니는 구독 줄(`frames`)·릴레이 피드에는 싣지 않는다 — 읽는 곳이 일꾼뿐이고, 섞이면 다른 프레임이 몰릴 때 일꾼이
            // 남의 잡기·갱신을 놓친다.
            if kind.starts_with("work.") {
                let queue = work_tx.as_ref()?;
                let now = Instant::now();
                let cap = work_caps
                    .entry(id.clone())
                    .or_insert_with(|| WorkFrameCap::new(now));
                let mut verdict = cap.admit(now);
                let mut frame = Some(frame);
                if verdict == Verdict::Pass {
                    use mpsc::error::TrySendError;
                    let item = (id.clone(), Arc::new(frame.take().unwrap_or_default()));
                    match queue.try_send(item) {
                        Ok(()) => return None,
                        Err(TrySendError::Full((_, f))) => {
                            verdict = cap.overflow();
                            frame = Arc::into_inner(f);
                        }
                        // 일꾼이 끝났다 — 답할 곳이 없다.
                        Err(TrySendError::Closed(_)) => {
                            cap.done();
                            return None;
                        }
                    }
                }
                match verdict {
                    Verdict::Pass => {}
                    Verdict::Reject(code) => {
                        let reply = frame
                            .as_ref()
                            .and_then(|f| super::work_claim_frames::refused_frame(f, code));
                        if let Some(reply) = reply {
                            let _ = entry.tx.send(OpOut::Text(reply.to_string()));
                        }
                    }
                    Verdict::Close => {
                        let _ = entry.tx.send(OpOut::Close(
                            work_frame_cap::CLOSE_CODE,
                            work_frame_cap::CLOSE_REASON,
                        ));
                    }
                }
                return None;
            }
            // 사용량 보고는 전용 줄로만 — 구독 줄·릴레이 피드에 싣지 않는다. 앞의 훑기가 못 읽은 꼴(같은 칸이 둘)도 여기서 크기를 본다.
            if kind == "usage.report" {
                if raw.len() <= super::provider_usage::MAX_FRAME_BYTES {
                    self.usage.put(id, frame);
                }
                return None;
            }
            match kind {
                "hello" => {
                    entry.capabilities = frame.get("capabilities").cloned();
                    self.cap_event(id, entry.capabilities.as_ref());
                    // 정확히 `true` 일 때만 — 다른 값·없음은 「못 받는다」.
                    entry.wake_frames = frame.get("wakeFrames") == Some(&Value::Bool(true));
                    entry.work_nudge = frame.get("workNudge") == Some(&Value::Bool(true));
                    entry.usage_report = frame.get("usageReport") == Some(&Value::Bool(true));
                    entry.usage_refresh = frame.get("usageRefresh") == Some(&Value::Bool(true));
                    entry.pool_agents = frame
                        .get("poolAgents")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|a| short_text(Some(a), 64))
                        .take(MAX_STATUS_AGENTS)
                        .map(str::to_owned)
                        .collect();
                    entry.runners.clear();
                    // 새 연결은 배정을 다시 받고 거절도 다시 알린다 — 앞 연결의 거절은 잊는다.
                    refusals.retain(|(op, _), _| op != id);
                    for r in frame
                        .get("runners")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let (Some(rid), Some(aid)) = (
                            r.get("runnerId").and_then(Value::as_str),
                            r.get("agentId").and_then(Value::as_str),
                        ) {
                            entry.runners.insert(rid.to_owned(), aid.to_owned());
                        }
                    }
                    // 이어진 러너는 `runner.started` 를 다시 내지 않는다 — 그 러너의 빠진 MCP 는 남기고 나머지만 잊는다.
                    missing_mcp
                        .retain(|(op, a), _| op != id || entry.runners.values().any(|x| x == a));
                    // 다시 붙은 기기 — 앞 러너가 목록에 없으면 이미 물러난 것이다.
                    restarts.retain(|(op, _), p| {
                        op != id || p.runners.iter().any(|r| entry.runners.contains_key(r))
                    });
                    if entry.hello_at.is_none() {
                        let now = Instant::now();
                        entry.hello_at = Some(now);
                        note = Some(first_hello_line(id, entry, now));
                    }
                }
                "capabilities" => {
                    entry.capabilities = frame.get("capabilities").cloned();
                    self.cap_event(id, entry.capabilities.as_ref());
                }
                "status" => {
                    // 틀린 박동은 버리고 앞의 값을 둔다. 프레임도 내지 않는다(TS 는 여기서 return).
                    let Some(Value::Object(mut st)) =
                        frame.get("status").and_then(parse_operator_status)
                    else {
                        return None;
                    };
                    if entry.status.is_none() {
                        note = Some(first_status_line(
                            id,
                            entry,
                            st.get("turns"),
                            Instant::now(),
                        ));
                    }
                    if st.get("mixedTurns") == Some(&Value::Bool(true)) {
                        super::mixed_device_notice::heard(id);
                    }
                    st.insert("receivedAt".into(), json!(now_iso()));
                    entry.status = Some(Value::Object(st));
                }
                "runner.started" => {
                    if let (Some(rid), Some(aid)) = (
                        frame.get("runnerId").and_then(Value::as_str),
                        frame.get("agentId").and_then(Value::as_str),
                    ) {
                        entry.runners.insert(rid.to_owned(), aid.to_owned());
                        let key = (id.clone(), aid.to_owned());
                        refusals.remove(&key);
                        let names = missing_names(frame.get("missingMcp"));
                        if names.is_empty() {
                            missing_mcp.remove(&key);
                        } else {
                            missing_mcp.insert(key, names);
                        }
                    }
                }
                "runner.parked" => {
                    if let Some(aid) = short_text(frame.get("agentId"), 64)
                        && entry.pool_agents.len() < MAX_STATUS_AGENTS
                    {
                        entry.pool_agents.insert(aid.to_owned());
                        refusals.remove(&(id.clone(), aid.to_owned()));
                    }
                }
                "runner.exited" => {
                    if let Some(rid) = frame.get("runnerId").and_then(Value::as_str) {
                        entry.runners.remove(rid);
                        restarts.retain(|(op, _), p| {
                            if op == id {
                                p.runners.remove(rid);
                            }
                            !p.runners.is_empty()
                        });
                    }
                    // TS: `frame.reason && frame.agentId` — 빈 문자열은 거짓이다.
                    if let (Some(reason), Some(aid)) = (
                        frame
                            .get("reason")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty()),
                        frame
                            .get("agentId")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty()),
                    ) {
                        refusals.insert(
                            (id.clone(), aid.to_owned()),
                            (reason.chars().take(MAX_REASON).collect(), now_iso()),
                        );
                    }
                }
                _ => {}
            }
        }
        let frame = Arc::new(frame);
        self.feed(LinkEvent::Frame(id.clone(), frame.clone()));
        let _ = self.frames.send((id.clone(), frame));
        note
    }

    /// 잡기 일꾼의 줄을 연다(프로세스에 하나 — 다시 부르면 앞 줄은 닫힌다). 상한을 지난 `work.*` 프레임만 온 순서대로
    /// 실린다. 일꾼은 프레임마다 [`work_frame_done`](Self::work_frame_done) 을 부른다.
    pub fn work_frames(&self) -> mpsc::Receiver<(String, Frame)> {
        let (tx, rx) = mpsc::channel(work_frame_cap::QUEUE);
        self.lock().work_tx = Some(tx);
        rx
    }

    /// 일꾼이 그 오퍼레이터의 `work.*` 프레임 하나를 처리했다.
    pub fn work_frame_done(&self, operator_id: &str) {
        if let Some(cap) = self.lock().work_caps.get_mut(operator_id) {
            cap.done();
        }
    }

    /// TS `disconnect` — 등록은 소켓 루프의 close 경로가 지운다.
    pub fn disconnect(&self, operator_id: &str, code: u16, reason: &'static str) {
        if let Some(e) = self.lock().live.get(operator_id) {
            let _ = e.tx.send(OpOut::Close(code, reason));
        }
    }

    /// 지금 붙어 있는 오퍼레이터 id 전부 — hello 를 놓쳤을 때(구독 `Lagged`) 배정 재전송을 다시 거는 데 쓴다.
    pub fn online_ids(&self) -> Vec<String> {
        self.lock().live.keys().cloned().collect()
    }

    /// `wake` 프레임을 받겠다고 hello 에 밝힌(`wakeFrames: true`) 붙어 있는 오퍼레이터(E2a).
    pub fn wake_capable_ids(&self) -> Vec<String> {
        self.lock()
            .live
            .iter()
            .filter(|(_, e)| e.wake_frames)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// 깨움 프레임 하나를 보낸다(E2a) — hello 에 `wakeFrames: true` 를 밝힌 연결에만. 아니면 보내지 않고 false.
    pub fn send_wake(&self, operator_id: &str, frame: &Value) -> bool {
        debug_assert_eq!(frame.get("type").and_then(Value::as_str), Some("wake"));
        match self.lock().live.get(operator_id) {
            Some(e) if e.wake_frames => e.tx.send(OpOut::Text(frame.to_string())).is_ok(),
            _ => false,
        }
    }

    /// `work.nudge` 를 받겠다고 hello 에 밝힌(`workNudge: true`) 붙어 있는 오퍼레이터(X4b).
    pub fn nudge_capable_ids(&self) -> Vec<String> {
        self.lock()
            .live
            .iter()
            .filter(|(_, e)| e.work_nudge)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// 반납 알림 하나를 보낸다(X4b) — hello 에 `workNudge: true` 를 밝힌 연결에만. 프레임은 에이전트 id 뿐이다. 아니면 false.
    pub fn send_nudge(&self, operator_id: &str, agent_id: &str) -> bool {
        let frame = nudge_frame(agent_id);
        match self.lock().live.get(operator_id) {
            Some(e) if e.work_nudge => e.tx.send(OpOut::Text(frame.to_string())).is_ok(),
            _ => false,
        }
    }

    /// 구독 사용량 보고의 줄(일꾼 하나가 읽는다).
    pub fn usage_lane(&self) -> super::provider_usage::Lane {
        self.usage.clone()
    }

    /// 구독 사용량을 올릴 줄 아는 기기인가. 붙어 있지 않거나 아직 hello 가 없으면 모른다(`None`).
    pub fn reports_usage(&self, operator_id: &str) -> Option<bool> {
        self.lock()
            .live
            .get(operator_id)
            .filter(|e| e.hello_at.is_some())
            .map(|e| e.usage_report)
    }

    /// 새로고침을 받을 줄 아는 기기인가. 붙어 있지 않거나 아직 hello 가 없으면 모른다(`None`).
    pub fn refreshes_usage(&self, operator_id: &str) -> Option<bool> {
        self.lock()
            .live
            .get(operator_id)
            .filter(|e| e.hello_at.is_some())
            .map(|e| e.usage_report && e.usage_refresh)
    }

    /// 다시 재 달라고 보낸다 — hello 에 `usageRefresh: true` 를 밝힌 연결에만. 번호만 싣는다. 아니면 false.
    pub fn send_usage_refresh(&self, operator_id: &str, n: i64) -> bool {
        let frame = json!({ "type": "usage.refresh", "n": n });
        match self.lock().live.get(operator_id) {
            Some(e) if e.usage_report && e.usage_refresh => {
                e.tx.send(OpOut::Text(frame.to_string())).is_ok()
            }
            _ => false,
        }
    }

    /// 「사용량 올리기」 스위치 값을 보낸다 — hello 에 `usageReport: true` 를 밝힌 연결에만. 아니면 false.
    pub fn send_usage_upload(&self, operator_id: &str, enabled: bool) -> bool {
        let frame = json!({ "type": "usage.upload", "enabled": enabled });
        match self.lock().live.get(operator_id) {
            Some(e) if e.usage_report => e.tx.send(OpOut::Text(frame.to_string())).is_ok(),
            _ => false,
        }
    }

    /// 이 오퍼레이터가 붙어 있고, `wake` 프레임을 받으며, 그 에이전트를 풀 에이전트로 알렸는가 — 그러면 러너가 내려가 있어도
    /// 깨움이 러너를 띄운다. 배정 여부는 보지 않는다(부르는 쪽이 `agent_assignment` 에서 읽은 오퍼레이터를 넘긴다).
    pub fn wakes_pool_agent(&self, operator_id: &str, agent_id: &str) -> bool {
        self.lock()
            .live
            .get(operator_id)
            .is_some_and(|e| e.wake_frames && e.pool_agents.contains(agent_id))
    }

    /// 붙어 있는 어느 기기든 그 에이전트를 깨움으로 띄울 수 있다고 알렸는가([`Self::wakes_pool_agent`]). 훑을지 정하는 데만 쓴다 —
    /// 어느 기기에 보낼지는 훑는 문장이 정한다.
    pub fn any_wakes_pool_agent(&self, agent_id: &str) -> bool {
        self.lock()
            .live
            .values()
            .any(|e| e.wake_frames && e.pool_agents.contains(agent_id))
    }

    /// 그 기기가 마지막 박동에서 동시 턴 상한까지 찼다고 알렸는가. 박동이 없거나 상한이 없으면 아니다.
    pub fn turns_full(&self, operator_id: &str) -> bool {
        let s = self.lock();
        let Some(status) = s.live.get(operator_id).and_then(|e| e.status.as_ref()) else {
            return false;
        };
        let max = status["turns"]["max"].as_u64().filter(|n| *n != 0);
        let running = status["turns"]["running"].as_u64().unwrap_or(0);
        max.is_some_and(|m| running >= m)
    }

    pub fn is_online(&self, operator_id: &str) -> bool {
        self.lock().live.contains_key(operator_id)
    }

    /// 이 허브(= 서버 프로세스)가 선 지 얼마나 됐나. 갓 뜬 서버는 기기가 다시 붙기 전이라 「꺼짐」이라고 말하면 안 된다.
    pub fn uptime(&self) -> Duration {
        self.born.elapsed()
    }

    /// 다시 시작을 보냈다고 적는다. 떠 있는 러너가 없으면 기다릴 것이 없으니 적지 않는다. **보내기 전에** 부른다 —
    /// 뒤에 부르면 새 러너를 앞 러너로 셀 수 있다. 못 보냈으면 [`forget_restart`](Self::forget_restart).
    pub fn note_restart(&self, operator_id: &str, agent_id: &str) {
        let mut s = self.lock();
        let runners: HashSet<String> = s
            .live
            .get(operator_id)
            .into_iter()
            .flat_map(|e| e.runners.iter())
            .filter(|(_, a)| *a == agent_id)
            .map(|(r, _)| r.clone())
            .collect();
        s.restarts.retain(|_, p| p.since.elapsed() < RESTART_WAIT);
        if runners.is_empty() {
            return;
        }
        s.restarts.insert(
            (operator_id.to_owned(), agent_id.to_owned()),
            PendingRestart {
                at: now_iso(),
                since: Instant::now(),
                runners,
            },
        );
    }

    pub fn forget_restart(&self, operator_id: &str, agent_id: &str) {
        self.lock()
            .restarts
            .remove(&(operator_id.to_owned(), agent_id.to_owned()));
    }

    /// 그 기기에서 그 에이전트가 지금 어떤 모습인가.
    pub fn agent_on(&self, operator_id: &str, agent_id: &str) -> AgentOnDevice {
        let s = self.lock();
        let Some(e) = s.live.get(operator_id) else {
            return AgentOnDevice::default();
        };
        AgentOnDevice {
            online: true,
            reported: e.hello_at.is_some(),
            runners: e.runners.values().filter(|a| *a == agent_id).count(),
            restart_requested_at: s
                .restarts
                .get(&(operator_id.to_owned(), agent_id.to_owned()))
                .filter(|p| p.since.elapsed() < RESTART_WAIT)
                .map(|p| p.at.clone()),
        }
    }

    /// 그 기기가 그 에이전트의 시작을 거절한 까닭 — `{ reason, at }` 또는 None. `operator_id` 가 없으면(배정 없음) None.
    pub fn refusal_of(&self, operator_id: Option<&str>, agent_id: &str) -> Option<Value> {
        self.lock()
            .refusals
            .get(&(operator_id?.to_owned(), agent_id.to_owned()))
            .map(|(reason, at)| json!({ "reason": reason, "at": at }))
    }

    /// 그 기기에서 그 에이전트의 러너가 어떤가(화면용 — 권한·배달 판정에 쓰지 않는다). 모양은 [`runner_view`].
    pub fn runner_on(&self, operator_id: &str, agent_id: &str) -> Value {
        let s = self.lock();
        let key = (operator_id.to_owned(), agent_id.to_owned());
        let e = s.live.get(operator_id);
        runner_view(&RunnerFacts {
            online: e.is_some(),
            running: e.is_some_and(|e| e.runners.values().any(|a| a == agent_id)),
            pool: e.is_some_and(|e| e.pool_agents.contains(agent_id)),
            refusal: s.refusals.get(&key),
            missing_mcp: s.missing_mcp.get(&key).map_or(&[], Vec::as_slice),
        })
    }

    /// 그 기기가 이번 연결에서 스스로 알린 에이전트(uuid 꼴만) — 떠 있는 러너·풀 에이전트·로컬 설정. 권한 근거가 아니다.
    pub fn announced_agents(&self, operator_id: &str) -> Vec<String> {
        let s = self.lock();
        let Some(e) = s.live.get(operator_id) else {
            return vec![];
        };
        let local = e
            .capabilities
            .as_ref()
            .and_then(|c| c.get("agentIds"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        let mut seen = HashSet::new();
        e.runners
            .values()
            .chain(&e.pool_agents)
            .map(String::as_str)
            .chain(local)
            .filter(|a| super::channels::is_uuid(a))
            .map(str::to_ascii_lowercase)
            .filter(|a| seen.insert(a.clone()))
            .take(MAX_ANNOUNCED)
            .collect()
    }

    pub fn capabilities(&self, operator_id: &str) -> Option<Value> {
        self.lock().live.get(operator_id)?.capabilities.clone()
    }

    pub fn status(&self, operator_id: &str) -> Option<Value> {
        self.lock().live.get(operator_id)?.status.clone()
    }

    /// 그 에이전트를 지금 맡은 오퍼레이터가 마지막 박동으로 알린 동시 턴 상한(`turns.max`).
    /// 맡은 오퍼레이터 = 붙어 있고, 그 에이전트의 러너가 떠 있거나 풀 에이전트로 알린 연결. 화면에 보일 값에만 쓴다(권한 근거가 아니다).
    /// - `None` — 맡은 오퍼레이터가 붙어 있지 않거나 아직 박동이 없다.
    /// - `Some(None)` — 붙어 있고 상한이 없다고 알렸다(`0`·칸 없음).
    /// - `Some(Some(n))` — 상한 n. 여러 오퍼레이터가 맡았으면 가장 큰 값(상한 없음이 하나라도 있으면 상한 없음).
    pub fn turns_max_of(&self, agent_id: &str) -> Option<Option<u64>> {
        let s = self.lock();
        let mut best: Option<Option<u64>> = None;
        for e in s.live.values() {
            if !(e.pool_agents.contains(agent_id) || e.runners.values().any(|a| a == agent_id)) {
                continue;
            }
            let Some(status) = &e.status else { continue };
            let max = status["turns"]["max"].as_u64().filter(|n| *n != 0);
            best = Some(match (best, max) {
                (None, m) => m,
                (Some(None), _) | (Some(Some(_)), None) => None,
                (Some(Some(a)), Some(b)) => Some(a.max(b)),
            });
        }
        best
    }

    /// TS `send` — 보냈는가까지. 오프라인·소켓이 죽었으면 false.
    pub fn send(&self, operator_id: &str, frame: &Value) -> bool {
        debug_assert!(
            parse_server_frame(&frame.to_string()).is_some(),
            "unknown server frame"
        );
        match self.lock().live.get(operator_id) {
            Some(e) => e.tx.send(OpOut::Text(frame.to_string())).is_ok(),
            None => false,
        }
    }

    /// 지금 붙어 있는 연결의 번호 — 다시 붙으면 바뀐다.
    pub fn conn_of(&self, operator_id: &str) -> Option<u64> {
        self.lock().live.get(operator_id).map(|e| e.conn)
    }

    /// 그 연결(`conn`)이 아직 지금 연결일 때만 보낸다 — 견주기와 보내기가 한 잠금 안이라 다음 연결로 새지 않는다.
    pub fn send_on(&self, operator_id: &str, conn: u64, frame: &Value) -> bool {
        debug_assert!(
            parse_server_frame(&frame.to_string()).is_some(),
            "unknown server frame"
        );
        match self.lock().live.get(operator_id) {
            Some(e) if e.conn == conn => e.tx.send(OpOut::Text(frame.to_string())).is_ok(),
            _ => false,
        }
    }

    /// TS `runnerOf` — `(operatorId, runnerId)`.
    pub fn runner_of(&self, agent_id: &str) -> Option<(String, String)> {
        let s = self.lock();
        s.live.iter().find_map(|(op, e)| {
            e.runners
                .iter()
                .find(|(_, a)| *a == agent_id)
                .map(|(r, _)| (op.clone(), r.clone()))
        })
    }

    /// TS `onFrame` — 파싱된 모든 프레임(틀린 박동 제외).
    pub fn subscribe_frames(&self) -> broadcast::Receiver<(String, Frame)> {
        self.frames.subscribe()
    }

    /// TS `onClose` — 소켓 close·교체.
    pub fn subscribe_closes(&self) -> broadcast::Receiver<String> {
        self.closes.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn capability_feed_keeps_last_value_per_operator() {
        let hub = OperatorHub::new();
        // 피드가 없으면 쌓지 않는다.
        hub.cap_event("a", Some(&json!({"v": 0})));
        let feed = hub.capability_feed();
        assert!(feed.take().is_empty());
        for v in 1..=100 {
            hub.cap_event("a", Some(&json!({ "v": v })));
        }
        hub.cap_event("b", Some(&json!({"v": 1})));
        hub.cap_event("b", None);
        let big = "x".repeat(super::super::operator_capability::MAX_BODY_BYTES);
        hub.cap_event("c", Some(&json!({ "a": big })));
        let mut got = feed.next_batch().await;
        got.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(
            got,
            vec![
                CapEvent("a".into(), Some(r#"{"v":100}"#.into())),
                CapEvent("b".into(), None),
                CapEvent("c".into(), None),
            ]
        );
        assert!(feed.take().is_empty());
        // 일꾼이 끝나 피드를 버리면 더 쌓지 않는다.
        drop(feed);
        hub.cap_event("a", Some(&json!({"v": 1})));
        assert!(hub.caps.lock().unwrap().upgrade().is_none());
    }

    #[test]
    fn wake_frame_goes_only_to_operators_that_announced_it() {
        let wake = json!({"type": "wake", "wakeId": "w1", "agentId": "a1", "messageId": "m1",
            "channelId": "c1", "threadRootId": "m1", "reason": "mention"});
        assert!(parse_server_frame(&wake.to_string()).is_some());
        assert!(parse_operator_frame(r#"{"type":"wake.ack","wakeId":"w1"}"#).is_some());
        assert!(parse_operator_frame(r#"{"type":"wake.ack"}"#).is_none());
        let hello = |extra: &str| {
            format!(
                r#"{{"type":"hello","protocol":1,"capabilities":{{}},"runners":[],"sessions":[]{extra}}}"#
            )
        };
        // 옛 오퍼레이터(칸 없음)·틀린 값 — 보내지 않는다.
        for extra in ["", r#","wakeFrames":"true""#, r#","wakeFrames":false"#] {
            let (hub, reg, mut rx) = hub_with("op");
            assert!(!hub.send_wake("op", &wake), "hello 전");
            hub.on_operator_message(&reg, &hello(extra));
            assert!(!hub.send_wake("op", &wake));
            assert!(hub.wake_capable_ids().is_empty());
            assert!(rx.try_recv().is_err());
        }
        let (hub, reg, mut rx) = hub_with("op");
        hub.on_operator_message(&reg, &hello(r#","wakeFrames":true"#));
        assert_eq!(hub.wake_capable_ids(), ["op"]);
        assert!(hub.send_wake("op", &wake));
        assert_eq!(rx.try_recv().unwrap(), OpOut::Text(wake.to_string()));
        // 다시 붙으면(새 연결) hello 전까지 다시 꺼진다.
        let (tx, _rx2) = mpsc::unbounded_channel();
        let _reg2 = hub.add_operator("op", tx);
        assert!(!hub.send_wake("op", &wake));
    }

    /// X4b — 반납 알림은 `workNudge: true` 를 밝힌 연결에만, 에이전트 id 하나만 싣고 간다.
    #[test]
    fn nudge_goes_only_to_operators_that_announced_it_and_carries_only_the_agent_id() {
        let f = nudge_frame("a1");
        assert_eq!(f, json!({"type": "work.nudge", "agentId": "a1"}));
        assert!(parse_server_frame(&f.to_string()).is_some());
        assert!(parse_server_frame(r#"{"type":"work.nudge"}"#).is_none());
        let hello = |extra: &str| {
            format!(
                r#"{{"type":"hello","protocol":1,"capabilities":{{}},"runners":[],"sessions":[]{extra}}}"#
            )
        };
        for extra in ["", r#","workNudge":"true""#, r#","wakeFrames":true"#] {
            let (hub, reg, mut rx) = hub_with("op");
            assert!(!hub.send_nudge("op", "a1"), "hello 전");
            hub.on_operator_message(&reg, &hello(extra));
            assert!(!hub.send_nudge("op", "a1"));
            assert!(hub.nudge_capable_ids().is_empty());
            assert!(rx.try_recv().is_err());
        }
        let (hub, reg, mut rx) = hub_with("op");
        hub.on_operator_message(&reg, &hello(r#","workNudge":true"#));
        assert_eq!(hub.nudge_capable_ids(), ["op"]);
        assert!(hub.send_nudge("op", "a1"));
        assert_eq!(rx.try_recv().unwrap(), OpOut::Text(f.to_string()));
        let (tx, _rx2) = mpsc::unbounded_channel();
        let _reg2 = hub.add_operator("op", tx);
        assert!(!hub.send_nudge("op", "a1"), "다시 붙으면 hello 전까지 꺼짐");
    }

    #[test]
    fn pool_agents_are_known_only_from_this_connection_and_need_wake_frames() {
        let hello = |extra: &str| {
            format!(
                r#"{{"type":"hello","protocol":1,"capabilities":{{}},"runners":[],"sessions":[]{extra}}}"#
            )
        };
        assert!(parse_operator_frame(r#"{"type":"runner.parked","agentId":"a1"}"#).is_some());
        assert!(parse_operator_frame(r#"{"type":"runner.parked"}"#).is_none());
        assert!(parse_operator_frame(r#"{"type":"runner.parked","agentId":7}"#).is_none());
        // hello 전·알리지 않은 에이전트·다른 오퍼레이터는 아니다.
        let (hub, reg, _rx) = hub_with("op");
        assert!(!hub.wakes_pool_agent("op", "a1"));
        hub.on_operator_message(&reg, &hello(r#","wakeFrames":true"#));
        assert!(!hub.wakes_pool_agent("op", "a1"));
        hub.on_operator_message(&reg, r#"{"type":"runner.parked","agentId":"a1"}"#);
        assert!(hub.wakes_pool_agent("op", "a1"));
        assert!(!hub.wakes_pool_agent("op", "a2"));
        assert!(!hub.wakes_pool_agent("other", "a1"));
        // 러너가 다시 떠도 풀 에이전트다(뜨는 동안에도 부를 수 있다).
        hub.on_operator_message(
            &reg,
            r#"{"type":"runner.started","runnerId":"r1","agentId":"a1"}"#,
        );
        assert!(hub.wakes_pool_agent("op", "a1"));
        // hello 는 목록을 통째로 바꾼다 — 틀린 값은 버린다.
        hub.on_operator_message(
            &reg,
            &hello(r#","wakeFrames":true,"poolAgents":["a2",3,""]"#),
        );
        assert!(!hub.wakes_pool_agent("op", "a1"));
        assert!(hub.wakes_pool_agent("op", "a2"));
        // `wake` 프레임을 못 받는 연결이면 알렸어도 아니다(깨움이 닿지 않는다).
        hub.on_operator_message(&reg, &hello(r#","poolAgents":["a2"]"#));
        assert!(!hub.wakes_pool_agent("op", "a2"));
        // 다시 붙으면(새 연결) 잊는다.
        hub.on_operator_message(&reg, &hello(r#","wakeFrames":true,"poolAgents":["a2"]"#));
        assert!(hub.wakes_pool_agent("op", "a2"));
        let (tx, _rx2) = mpsc::unbounded_channel();
        let _reg2 = hub.add_operator("op", tx);
        assert!(!hub.wakes_pool_agent("op", "a2"));
    }

    fn hub_with(id: &str) -> (OperatorHub, Registration, mpsc::UnboundedReceiver<OpOut>) {
        let hub = OperatorHub::new();
        let (tx, rx) = mpsc::unbounded_channel();
        let reg = hub.add_operator(id, tx);
        (hub, reg, rx)
    }

    #[test]
    fn frame_parser_is_shallow_like_ts() {
        assert!(parse_operator_frame("not json").is_none());
        assert!(parse_operator_frame("[]").is_none());
        assert!(parse_operator_frame(r#"{"type":"nope"}"#).is_none());
        // 풀 이름 다시 올림(CR4) — 러너 밖의 말이다.
        assert!(
            parse_operator_frame(r#"{"type":"account.pools","accountPools":{"codex":[]}}"#)
                .is_some()
        );
        assert!(parse_operator_frame(r#"{"type":"pty.output"}"#).is_none());
        assert!(parse_operator_frame(r#"{"type":"pty.output","runnerId":"r"}"#).is_some());
        assert!(parse_operator_frame(r#"{"type":"status"}"#).is_some());
        let h = parse_operator_frame(r#"{"type":"hello","version":""}"#).unwrap();
        assert!(!h.contains_key("version"));
        let h = parse_operator_frame(r#"{"type":"hello","version":"0.4.1"}"#).unwrap();
        assert_eq!(h["version"], "0.4.1");
        // 기기 표지(H1) — 맞는 칸은 두고 틀린 칸만 뗀다. hello 는 버리지 않는다.
        let h = parse_operator_frame(
            r#"{"type":"hello","platform":"linux","arch":"x86_64","installKind":"Bundle","updateChannel":7}"#,
        )
        .unwrap();
        assert_eq!(h["platform"], "linux");
        assert_eq!(h["arch"], "x86_64");
        assert!(!h.contains_key("installKind") && !h.contains_key("updateChannel"));
        let long = format!(r#"{{"type":"hello","platform":"{}"}}"#, "a".repeat(33));
        assert!(
            !parse_operator_frame(&long)
                .unwrap()
                .contains_key("platform")
        );
        assert!(parse_server_frame(r#"{"type":"agent.restart"}"#).is_none());
        assert!(parse_server_frame(r#"{"type":"agent.restart","agentId":"a"}"#).is_some());
        assert!(parse_server_frame(r#"{"type":"hello"}"#).is_none());
    }

    #[test]
    fn status_keeps_only_allowed_fields() {
        let raw = json!({
            "turns": { "running": 2, "max": 0 }, "platform": "darwin", "token": "secret",
            "startedAt": "2026-11-14T20:16:37+09:00",
            "memory": { "totalBytes": 10, "freeBytes": 4, "turnRssBytes": 3, "x": 1 },
            "disk": { "totalBytes": 1, "freeBytes": 2 },
            "runners": [{ "agentId": "a", "turns": 1, "path": "/x" }, { "agentId": "", "turns": 1 }],
            "credentials": [
                { "kind": "gh", "name": "octo", "state": "present", "agentIds": ["a", 3] },
                { "kind": "gh", "name": "Upper", "state": "present" },
                { "kind": "aws", "name": "x", "state": "present" }
            ],
            "mcp": [
                { "name": "harkroom", "defined": true, "transport": "http", "url": "https://x", "clientIdFp": "0123456789abcdef", "authAt": "bad" },
                { "name": "harkroom", "defined": false },
                { "name": "off", "defined": false, "transport": "http" }
            ]
        });
        let s = parse_operator_status(&raw).unwrap();
        assert_eq!(
            s,
            json!({
                "turns": { "running": 2, "max": null }, "platform": "darwin",
                "startedAt": "2026-11-14T11:16:37.000Z",
                "memory": { "totalBytes": 10, "freeBytes": 4, "turnRssBytes": 3 },
                "runners": [{ "agentId": "a", "turns": 1 }],
                "credentials": [{ "kind": "gh", "name": "octo", "state": "present", "agentIds": ["a"] }],
                "mcp": [
                    { "name": "harkroom", "defined": true, "transport": "http", "clientIdFp": "0123456789abcdef" },
                    { "name": "off", "defined": false }
                ]
            })
        );
        assert!(parse_operator_status(&json!({ "turns": { "running": -1 } })).is_none());
        assert!(parse_operator_status(&json!({ "turns": { "running": 1.5 } })).is_none());
        assert!(parse_operator_status(&json!({})).is_none());
    }

    #[test]
    fn mixed_turns_keeps_unknown_apart_from_absent() {
        let mixed = |m: Value| {
            parse_operator_status(&json!({ "turns": { "running": 1 }, "mixedTurns": m }))
                .unwrap()
                .get("mixedTurns")
                .cloned()
        };
        for v in [json!(true), json!(false), Value::Null] {
            assert_eq!(mixed(v.clone()), Some(v));
        }
        for v in [json!("true"), json!(1), json!({ "a": true })] {
            assert_eq!(mixed(v), None);
        }
        let old = parse_operator_status(&json!({ "turns": { "running": 1 } })).unwrap();
        assert!(old.get("mixedTurns").is_none());
    }

    #[test]
    fn wait_reasons_keep_order_and_turn_unknown_words_into_other() {
        let wait = |w: Value| {
            parse_operator_status(&json!({ "turns": { "running": 1 }, "waitReasons": w }))
                .unwrap()
                .get("waitReasons")
                .cloned()
        };
        assert_eq!(
            wait(json!(["disk", "cpu", "cpu"])),
            Some(json!(["cpu", "disk"]))
        );
        assert_eq!(
            wait(json!(["other", "ceiling", "memory"])),
            Some(json!(["memory", "ceiling", "other"]))
        );
        assert_eq!(
            wait(json!(["gpu", "cpu", "/home/x", 3, null])),
            Some(json!(["cpu", "other"]))
        );
        // 앞 64개만 본다.
        let mut long = vec!["cpu"; 63];
        long.extend(["memory", "disk"]);
        assert_eq!(wait(json!(long)), Some(json!(["cpu", "memory"])));
        // 빈 목록 = 안 기다림, 칸 없음 = 모름.
        assert_eq!(wait(json!([])), Some(json!([])));
        for bad in [json!(null), json!("cpu"), json!({ "cpu": true })] {
            assert_eq!(wait(bad), None);
        }
    }

    #[test]
    fn iso_round_trip() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            normalize_iso("2026-11-14T11:16:37.1234Z").as_deref(),
            Some("2026-11-14T11:16:37.123Z")
        );
        assert_eq!(
            normalize_iso("2024-03-01T00:30:00-01:00").as_deref(),
            Some("2024-03-01T01:30:00.000Z")
        );
        assert!(normalize_iso("2026-02-30T00:00:00Z").is_none());
        assert!(normalize_iso("2026-11-14T11:16:37").is_none());
    }

    /// 로그 줄에서 시간 칸(`…Ms=숫자`)의 값을 `_` 로 바꾼다 — 나머지는 글자 그대로 견준다.
    fn without_ms(line: &str) -> String {
        line.split(' ')
            .map(|w| match w.split_once("Ms=") {
                Some((k, v)) if v != "null" => {
                    assert!(v.parse::<u64>().is_ok(), "{w}");
                    format!("{k}Ms=_")
                }
                _ => w.to_owned(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn first_hello_and_first_status_are_noted_once_per_connection() {
        let (hub, reg, _rx) = hub_with("op1");
        let hello = r#"{"type":"hello","protocol":1,"capabilities":{"harnesses":["claude"]},"platform":"linux","runners":[{"agentId":"a1","runnerId":"r1","pid":1},{"agentId":"a1","runnerId":"r2","pid":2}],"poolAgents":["a1","a2"],"sessions":[]}"#;
        let conn = reg.conn;
        let line = hub.take_operator_message(&reg, hello).unwrap();
        assert_eq!(
            without_ms(&line),
            format!("core: operator hello op=op1 conn={conn} sinceConnectMs=_ agents=2")
        );
        // 수만 싣는다 — 에이전트 id·기기 표지·능력은 줄에 없다.
        for hidden in ["a1", "a2", "r1", "linux", "claude"] {
            assert!(!line.contains(hidden), "{line}");
        }
        // 같은 연결의 두 번째 hello·박동이 아닌 프레임은 줄이 없다.
        assert!(hub.take_operator_message(&reg, hello).is_none());
        assert!(
            hub.take_operator_message(&reg, r#"{"type":"runner.parked","agentId":"a3"}"#)
                .is_none()
        );
        // 틀린 박동은 첫 박동으로 치지 않는다.
        assert!(
            hub.take_operator_message(&reg, r#"{"type":"status","status":{}}"#)
                .is_none()
        );
        let beat = r#"{"type":"status","status":{"turns":{"running":1,"max":21},"agents":[{"agentId":"a1","turns":1}]}}"#;
        let line = hub.take_operator_message(&reg, beat).unwrap();
        assert_eq!(
            without_ms(&line),
            format!(
                "core: operator first status op=op1 conn={conn} sinceConnectMs=_ sinceHelloMs=_ turnsMax=21 agents=3"
            )
        );
        assert!(!line.contains("a1"), "{line}");
        assert!(hub.take_operator_message(&reg, beat).is_none());

        // 다시 붙으면(새 연결) 다시 한 번씩. hello 없이 온 박동·상한을 안 알린 박동은 null 로 적는다.
        let (tx, _rx2) = mpsc::unbounded_channel();
        let reg2 = hub.add_operator("op1", tx);
        assert!(hub.take_operator_message(&reg, beat).is_none(), "앞 연결");
        let line = hub
            .take_operator_message(
                &reg2,
                r#"{"type":"status","status":{"turns":{"running":0}}}"#,
            )
            .unwrap();
        assert_eq!(
            without_ms(&line),
            format!(
                "core: operator first status op=op1 conn={} sinceConnectMs=_ sinceHelloMs=null turnsMax=null agents=0",
                reg2.conn
            )
        );
        let line = hub.take_operator_message(&reg2, hello).unwrap();
        assert!(line.starts_with("core: operator hello op=op1 "), "{line}");
        // 상한 없음(0)은 박동 파서가 null 로 바꾼다 — 줄에도 null.
        let (hub, reg, _rx) = hub_with("op2");
        let line = hub
            .take_operator_message(
                &reg,
                r#"{"type":"status","status":{"turns":{"running":0,"max":0}}}"#,
            )
            .unwrap();
        assert!(line.contains(" turnsMax=null "), "{line}");
    }

    #[test]
    fn hub_tracks_runners_refusals_and_status() {
        let (hub, reg, _rx) = hub_with("op1");
        let mut frames = hub.subscribe_frames();
        hub.on_operator_message(
            &reg,
            r#"{"type":"runner.exited","runnerId":"r0","code":null,"reason":"mcp_server_missing:x","agentId":"a1"}"#,
        );
        assert_eq!(
            hub.refusal_of(Some("op1"), "a1").unwrap()["reason"],
            "mcp_server_missing:x"
        );
        hub.on_operator_message(
            &reg,
            r#"{"type":"hello","protocol":1,"capabilities":{"harnesses":["claude"]},"runners":[{"agentId":"a1","runnerId":"r1","pid":1}],"sessions":[]}"#,
        );
        assert!(hub.refusal_of(Some("op1"), "a1").is_none());
        assert_eq!(hub.runner_of("a1"), Some(("op1".into(), "r1".into())));
        assert_eq!(hub.capabilities("op1").unwrap()["harnesses"][0], "claude");
        hub.on_operator_message(
            &reg,
            r#"{"type":"status","status":{"turns":{"running":1}}}"#,
        );
        assert!(hub.status("op1").unwrap()["receivedAt"].is_string());
        // 상한을 안 알린 박동 = 상한 없음. 맡지 않은 에이전트는 모른다.
        assert_eq!(hub.turns_max_of("a1"), Some(None));
        assert_eq!(hub.turns_max_of("a2"), None);
        hub.on_operator_message(
            &reg,
            r#"{"type":"status","status":{"turns":{"running":1,"max":3}}}"#,
        );
        assert_eq!(hub.turns_max_of("a1"), Some(Some(3)));
        hub.on_operator_message(
            &reg,
            r#"{"type":"status","status":{"turns":{"running":1,"max":0}}}"#,
        );
        assert_eq!(hub.turns_max_of("a1"), Some(None));
        // 틀린 박동은 앞 값을 두고 프레임도 내지 않는다.
        hub.on_operator_message(&reg, r#"{"type":"status","status":{}}"#);
        assert!(hub.status("op1").is_some());
        hub.on_operator_message(&reg, r#"{"type":"runner.exited","runnerId":"r1","code":0}"#);
        assert!(hub.runner_of("a1").is_none());
        let types: Vec<String> = std::iter::from_fn(|| frames.try_recv().ok())
            .map(|(_, f)| f["type"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            types,
            [
                "runner.exited",
                "hello",
                "status",
                "status",
                "status",
                "runner.exited"
            ]
        );
    }

    #[test]
    fn refusals_and_missing_mcp_are_kept_per_device() {
        let (hub, one, _rx1) = hub_with("op1");
        let (tx, _rx2) = mpsc::unbounded_channel();
        let two = hub.add_operator("op2", tx);
        let refuse = |why: &str| {
            format!(
                r#"{{"type":"runner.exited","runnerId":"n","code":null,"reason":"{why}","agentId":"a1"}}"#
            )
        };
        hub.on_operator_message(&one, &refuse("personal_on_foreign_operator"));
        hub.on_operator_message(&two, &refuse("local_consent_missing"));
        // 뒤 기기의 거절이 앞 기기 것을 덮지 않는다.
        assert_eq!(
            hub.runner_on("op1", "a1")["reason"],
            "personal_on_foreign_operator"
        );
        assert_eq!(
            hub.runner_on("op2", "a1")["reason"],
            "local_consent_missing"
        );
        assert!(hub.refusal_of(None, "a1").is_none());
        // 한 기기에서 떠도 다른 기기의 거절은 남는다.
        hub.on_operator_message(
            &one,
            r#"{"type":"runner.started","runnerId":"r1","agentId":"a1","missingMcp":["jira","",7,"slack"]}"#,
        );
        assert_eq!(
            hub.runner_on("op1", "a1"),
            json!({ "state": "running", "missingMcp": ["jira", "slack"] })
        );
        assert_eq!(hub.runner_on("op2", "a1")["state"], "refused");
        // 다시 붙으면 거절은 잊고, 이어진 러너의 빠진 MCP 는 남는다.
        let hello = r#"{"type":"hello","protocol":1,"capabilities":{},"runners":[{"agentId":"a1","runnerId":"r1","pid":1}],"sessions":[]}"#;
        hub.on_operator_message(&one, hello);
        assert_eq!(
            hub.runner_on("op1", "a1")["missingMcp"],
            json!(["jira", "slack"])
        );
        hub.detach(&two);
        assert_eq!(hub.runner_on("op2", "a1"), json!({ "state": "offline" }));
        assert!(hub.refusal_of(Some("op2"), "a1").is_none());
        // 다 갖추고 다시 뜨면 지워진다.
        hub.on_operator_message(
            &one,
            r#"{"type":"runner.started","runnerId":"r2","agentId":"a1"}"#,
        );
        assert_eq!(hub.runner_on("op1", "a1"), json!({ "state": "running" }));
    }

    #[test]
    fn missing_names_are_bounded() {
        let long = "x".repeat(MAX_MCP_NAME + 1);
        let mut names: Vec<String> = (0..40).map(|i| format!("m{i}")).collect();
        names.insert(0, long);
        let got = missing_names(Some(&json!(names)));
        assert_eq!(got.len(), MAX_MISSING_MCP);
        assert_eq!(got[0], "m0");
        assert!(missing_names(Some(&json!("jira"))).is_empty());
        assert!(missing_names(None).is_empty());
    }

    #[test]
    fn runner_view_names_each_state() {
        let r = ("why".to_owned(), "t".to_owned());
        let view = |online, running, pool, refused: bool| {
            runner_view(&RunnerFacts {
                online,
                running,
                pool,
                refusal: refused.then_some(&r),
                missing_mcp: &[],
            })
        };
        assert_eq!(
            view(false, false, false, true),
            json!({ "state": "offline" })
        );
        assert_eq!(view(true, true, true, true), json!({ "state": "running" }));
        assert_eq!(
            view(true, false, true, true),
            json!({ "state": "refused", "reason": "why", "at": "t" })
        );
        assert_eq!(view(true, false, true, false), json!({ "state": "ready" }));
        assert_eq!(
            view(true, false, false, false),
            json!({ "state": "unknown" })
        );
    }

    #[test]
    fn second_connection_replaces_first() {
        let (hub, first, mut rx1) = hub_with("op1");
        let mut closes = hub.subscribe_closes();
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let second = hub.add_operator("op1", tx2);
        assert_eq!(
            rx1.try_recv().unwrap(),
            OpOut::Close(4409, "replaced by a newer operator connection")
        );
        assert_eq!(closes.try_recv().unwrap(), "op1");
        // 앞 소켓의 늦은 프레임·detach 는 새 등록을 건드리지 않는다.
        hub.on_operator_message(&first, r#"{"type":"capabilities","capabilities":{"x":1}}"#);
        assert!(hub.capabilities("op1").is_none());
        hub.detach(&first);
        assert!(hub.is_online("op1"));
        assert!(closes.try_recv().is_err());
        assert!(hub.send(
            "op1",
            &json!({ "type": "unassign", "agentId": "a", "drain": true })
        ));
        assert!(matches!(rx2.try_recv().unwrap(), OpOut::Text(_)));
        hub.disconnect("op1", 4401, "revoked");
        assert_eq!(rx2.try_recv().unwrap(), OpOut::Close(4401, "revoked"));
        hub.detach(&second);
        assert!(!hub.is_online("op1"));
        assert_eq!(closes.try_recv().unwrap(), "op1");
        assert!(!hub.send(
            "op1",
            &json!({ "type": "unassign", "agentId": "a", "drain": true })
        ));
    }

    fn claim(n: usize) -> String {
        format!(r#"{{"type":"work.claim","requestId":"r{n}","slotGeneration":0}}"#)
    }

    fn drain(rx: &mut mpsc::UnboundedReceiver<OpOut>) -> Vec<OpOut> {
        let mut out = Vec::new();
        while let Ok(o) = rx.try_recv() {
            out.push(o);
        }
        out
    }

    fn passed(frames: &mut mpsc::Receiver<(String, Frame)>) -> Vec<String> {
        let mut ids = Vec::new();
        while let Ok((id, _)) = frames.try_recv() {
            ids.push(id);
        }
        ids
    }

    /// 줄에서 꺼낸 만큼 일꾼처럼 내려 준다.
    fn worked(hub: &OperatorHub, frames: &mut mpsc::Receiver<(String, Frame)>) -> Vec<String> {
        let ids = passed(frames);
        for id in &ids {
            hub.work_frame_done(id);
        }
        ids
    }

    #[test]
    fn work_frames_over_the_rate_are_refused_by_name_and_never_reach_the_worker() {
        use work_frame_cap::{BURST, RATE_LIMITED};
        let (hub, reg, mut rx) = hub_with("flood");
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let quiet = hub.add_operator("quiet", tx2);
        let mut all = hub.subscribe_frames();
        let mut frames = hub.work_frames();
        let sent = BURST as usize + 50;
        let mut through = 0;
        for n in 0..sent {
            hub.on_operator_message(&reg, &claim(n));
            through += worked(&hub, &mut frames).len();
        }
        // 버킷만큼만 줄에 들어간다(보내는 사이 다시 찬 몇 개는 봐준다).
        assert!(
            (BURST as usize..BURST as usize + 5).contains(&through),
            "{through}"
        );
        let refused = drain(&mut rx);
        assert_eq!(refused.len(), sent - through);
        for o in &refused {
            let OpOut::Text(t) = o else { panic!("{o:?}") };
            let f: Value = serde_json::from_str(t).unwrap();
            assert_eq!(f["type"], "work.claimed");
            assert_eq!(f["error"], RATE_LIMITED);
            assert!(f["requestId"].as_str().unwrap().starts_with('r'));
            assert!(parse_server_frame(t).is_some());
        }
        // 답이 없는 프레임(놓기)은 버리기만 한다.
        hub.on_operator_message(
            &reg,
            r#"{"type":"work.release","workId":"w","attempts":1,"reason":"done"}"#,
        );
        assert!(drain(&mut rx).is_empty() && passed(&mut frames).is_empty());
        // `work.*` 는 일꾼 줄로만 간다 — 모든 프레임이 다니는 구독 줄에는 하나도 없다.
        assert!(all.try_recv().is_err());
        // 다른 프레임은 상한과 무관하고 구독 줄로 간다(일꾼 줄에는 안 온다).
        hub.on_operator_message(&reg, r#"{"type":"wake.ack","wakeId":"w1"}"#);
        assert_eq!(all.try_recv().unwrap().0, "flood");
        assert!(passed(&mut frames).is_empty());
        // 다른 오퍼레이터는 영향이 없다.
        hub.on_operator_message(&quiet, &claim(0));
        assert_eq!(worked(&hub, &mut frames), ["quiet"]);
        assert!(drain(&mut rx2).is_empty());
        // 다시 붙어도 버킷은 새로 차지 않는다(장부는 오퍼레이터 id 로 쥔다).
        let (tx3, mut rx3) = mpsc::unbounded_channel();
        let again = hub.add_operator("flood", tx3);
        for n in 0..10 {
            hub.on_operator_message(&again, &claim(n));
        }
        assert!(worked(&hub, &mut frames).len() < 5);
        assert!(drain(&mut rx3).len() > 5);
    }

    #[test]
    fn work_frames_in_flight_are_capped_until_the_worker_reports_done() {
        use work_frame_cap::{BUSY, PENDING_MAX};
        let (hub, reg, mut rx) = hub_with("op");
        let mut frames = hub.work_frames();
        for n in 0..PENDING_MAX as usize + 3 {
            hub.on_operator_message(&reg, &claim(n));
        }
        assert_eq!(passed(&mut frames).len(), PENDING_MAX as usize);
        let refused = drain(&mut rx);
        assert_eq!(refused.len(), 3);
        for o in &refused {
            let OpOut::Text(t) = o else { panic!("{o:?}") };
            assert_eq!(serde_json::from_str::<Value>(t).unwrap()["error"], BUSY);
        }
        // 일꾼이 하나 처리하면 하나를 더 받는다.
        hub.work_frame_done("op");
        hub.on_operator_message(&reg, &claim(100));
        hub.on_operator_message(&reg, &claim(101));
        assert_eq!(passed(&mut frames).len(), 1);
        assert_eq!(drain(&mut rx).len(), 1);
        // 모르는 오퍼레이터의 done 은 아무 일도 없다.
        hub.work_frame_done("nobody");
    }

    /// 일꾼 줄이 차면(여러 오퍼레이터가 함께 채웠을 때) 넣지 못한 프레임은 busy 로 답하고 동시 수에 남기지 않는다.
    #[test]
    fn a_full_worker_queue_answers_busy_and_gives_the_slot_back() {
        use work_frame_cap::{BUSY, PENDING_MAX, QUEUE};
        let hub = OperatorHub::new();
        let mut frames = hub.work_frames();
        let per = PENDING_MAX as usize;
        let mut keep = Vec::new();
        for o in 0..QUEUE / per {
            let (tx, rx) = mpsc::unbounded_channel();
            let reg = hub.add_operator(&format!("op{o}"), tx);
            for n in 0..per {
                hub.on_operator_message(&reg, &claim(n));
            }
            keep.push(rx);
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let late = hub.add_operator("late", tx);
        hub.on_operator_message(&late, &claim(0));
        let refused = drain(&mut rx);
        let [OpOut::Text(t)] = &refused[..] else {
            panic!("{refused:?}")
        };
        let f: Value = serde_json::from_str(t).unwrap();
        assert_eq!(
            (f["error"].as_str(), f["requestId"].as_str()),
            (Some(BUSY), Some("r0"))
        );
        // 줄이 비면 그 오퍼레이터는 상한만큼 그대로 받는다(넣지 못한 것이 동시 수에 남지 않았다).
        assert_eq!(worked(&hub, &mut frames).len(), QUEUE / per * per);
        for n in 0..per {
            hub.on_operator_message(&late, &claim(n));
        }
        assert_eq!(passed(&mut frames).len(), per);
        assert!(drain(&mut rx).is_empty());
        // 일꾼이 없으면(줄이 닫혔으면) 버린다.
        drop(frames);
        hub.work_frame_done("late");
        hub.on_operator_message(&late, &claim(99));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn a_connection_that_keeps_flooding_work_frames_is_closed() {
        use work_frame_cap::{BURST, CLOSE_CODE, CLOSE_REASON, STRIKES_MAX};
        let (hub, reg, mut rx) = hub_with("op");
        let mut frames = hub.work_frames();
        let mut closed = None;
        for n in 0..(BURST + STRIKES_MAX) as usize + 200 {
            hub.on_operator_message(&reg, &claim(n));
            worked(&hub, &mut frames);
            for o in drain(&mut rx) {
                if let OpOut::Close(code, reason) = o {
                    closed.get_or_insert((n, code, reason));
                }
            }
        }
        let (at, code, reason) = closed.expect("closed");
        assert_eq!((code, reason), (CLOSE_CODE, CLOSE_REASON));
        assert!(at >= (BURST + STRIKES_MAX) as usize, "{at}");
        // 끊긴 오퍼레이터의 장부는 식을 때까지 남고, 쉬는 장부는 다음 연결이 붙을 때 치운다.
        hub.detach(&reg);
        let _ = hub.add_operator("other", mpsc::unbounded_channel().0);
        assert!(hub.lock().work_caps.contains_key("op"));
        let (hub2, reg2, _rx) = hub_with("calm");
        let mut frames2 = hub2.work_frames();
        hub2.on_operator_message(&reg2, &claim(0));
        assert_eq!(worked(&hub2, &mut frames2), ["calm"]);
        hub2.detach(&reg2);
        // 쓴 토큰 하나가 다시 찰 시간(초당 20개).
        std::thread::sleep(std::time::Duration::from_millis(200));
        let _ = hub2.add_operator("other", mpsc::unbounded_channel().0);
        assert!(!hub2.lock().work_caps.contains_key("calm"));
    }

    #[test]
    fn restart_wait_ends_when_the_old_runner_leaves() {
        let hub = OperatorHub::new();
        let (tx, _rx) = mpsc::unbounded_channel();
        let reg = hub.add_operator("op", tx);
        let send = |v: serde_json::Value| hub.on_operator_message(&reg, &v.to_string());
        assert!(!hub.agent_on("op", "ag").reported);
        send(serde_json::json!({ "type": "hello", "version": "0.0.0", "runners": [] }));
        // 러너가 없으면 기다릴 것이 없다.
        hub.note_restart("op", "ag");
        assert_eq!(hub.agent_on("op", "ag").restart_requested_at, None);
        send(serde_json::json!({ "type": "runner.started", "runnerId": "r1", "agentId": "ag" }));
        assert_eq!(hub.agent_on("op", "ag").runners, 1);
        hub.note_restart("op", "ag");
        assert!(hub.agent_on("op", "ag").restart_requested_at.is_some());
        // 새 러너가 먼저 떠도 앞 러너가 남아 있으면 아직 기다린다.
        send(serde_json::json!({ "type": "runner.started", "runnerId": "r2", "agentId": "ag" }));
        assert!(hub.agent_on("op", "ag").restart_requested_at.is_some());
        send(serde_json::json!({ "type": "runner.exited", "runnerId": "r1", "code": 0 }));
        assert_eq!(hub.agent_on("op", "ag").restart_requested_at, None);
        assert_eq!(hub.agent_on("op", "ag").runners, 1);
        assert!(!hub.agent_on("nope", "ag").online);
    }
}
