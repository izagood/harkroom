//! 턴 토큰 읽기(PX0) — 턴이 끝난 뒤 그 턴의 하네스 기록에서 usage 합계를 읽어 턴 끝 보고(`POST /agent/activity`)의
//! 선택 칸 `tokens` 로 싣는다. **측정만 한다** — 읽지 못하면 칸을 싣지 않고(「모름」, 0 이 아니다) 턴 결과에 닿지 않는다.
//!
//! - 읽는 것은 claude 꼴 기록(jsonl)의 assistant 레코드 `message.usage` 뿐이다. 기록을 읽을 줄 모르는 하네스는 `None`.
//! - 기록 파일 옆 `<sessionId>/subagents/` 의 하위 에이전트 기록도 함께 센다(K2). 그 폴더가 없거나 못 읽으면 본 기록만 센다.
//! - 같은 응답이 내용 조각마다 여러 줄로 적힌다(같은 `message.id`, 같은 usage) — id 마다 **마지막 줄 하나만** 센다.
//!   하위 에이전트 기록이 본 기록의 응답을 옮겨 적은 일이 있어, 다른 파일에서 이미 본 id 는 세지 않는다.
//! - 턴 시작 뒤 레코드만 센다. 시각을 모르는 레코드는 세지 않는다(지난 턴 것을 이번 턴 것으로 집지 않는다).
//! - 싣는 것은 수와 이름(하네스·모델 id)과 꼬리표(임대 id·시도 id)뿐 — 글·프롬프트·경로·키·키 연결 id 는 싣지 않는다.
//!   어느 연결로 돌았는지는 서버가 임대에서 읽는다.
//! - 수는 하네스가 적은 그대로 보낸다. 입력과 캐시 읽기를 겹쳐 적는 모델의 보정은 서버 한 곳에서만 한다.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::adapter::{AgentHarness, reads_session_transcript};
use crate::poll_loop::parse_iso_offset_ms;

/// 본 기록이 이보다 크면 읽지 않는다(「모름」) — 턴 끝을 붙잡지 않는다. 하위 에이전트 기록까지 더한 크기의 상한이기도 하다.
pub const MAX_TRANSCRIPT_BYTES: u64 = 256 * 1024 * 1024;
/// 모델 id 길이 상한(글자). 서버도 같은 상한으로 다시 자른다.
pub const MODEL_ID_MAX_CHARS: usize = 80;
/// 보고 하나에 싣는 모델 줄 수 상한. 넘으면 많이 쓴 순으로 남기고 나머지는 이름 없는 줄 하나로 합친다(합계는 그대로다).
pub const MAX_MODEL_ROWS: usize = 16;
/// 한 턴에서 읽는 하위 에이전트 기록 수와 폴더 깊이의 상한.
const MAX_SUBAGENT_FILES: usize = 512;
const MAX_SUBAGENT_DEPTH: usize = 3;

/// 토큰 네 칸과 응답 수. 캐시 칸이 기록에 없으면 0 으로 더한다(그 응답이 캐시를 쓰지 않았다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// 센 응답 수(`message.id` 단위).
    pub messages: u64,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.input = self.input.saturating_add(o.input);
        self.output = self.output.saturating_add(o.output);
        self.cache_read = self.cache_read.saturating_add(o.cache_read);
        self.cache_write = self.cache_write.saturating_add(o.cache_write);
        self.messages = self.messages.saturating_add(o.messages);
    }

    fn no_tokens(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cache_read == 0 && self.cache_write == 0
    }

    fn to_json(self) -> Value {
        json!({
            "input": self.input,
            "output": self.output,
            "cacheRead": self.cache_read,
            "cacheWrite": self.cache_write,
            "messages": self.messages,
        })
    }
}

/// 턴 하나의 토큰 — 합계와 모델별 줄.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TurnTokens {
    pub total: Counts,
    /// 본 기록에서 마지막으로 본 모델 id — 하네스가 준 글자 그대로(길이만 자른다).
    pub model: Option<String>,
    /// 모델마다 한 줄, 입력+출력이 많은 순. 이름을 모르는 응답은 `None` 줄이고, 그 줄의 토큰이 모두 0 이면 없다.
    pub models: Vec<(Option<String>, Counts)>,
}

fn count(usage: &serde_json::Map<String, Value>, key: &str) -> u64 {
    usage.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// 여러 기록 파일의 usage 를 모은다. 파일마다 [`Tally::read`] 를 부르고 [`Tally::finish`] 로 접는다. 본 기록을 먼저 읽는다.
struct Tally {
    since_ms: i64,
    /// 지금 읽는 파일의 차례(1 부터).
    file: usize,
    /// `message.id` → (처음 본 파일, 센 자리). 이 턴보다 앞선 응답도 적어 둔다(자리 없음) — 다른 파일이 옮겨 적어도 세지 않는다.
    ids: HashMap<String, (usize, Option<usize>)>,
    seen: Vec<(Option<String>, Counts)>,
}

impl Tally {
    fn new(since_ms: i64) -> Self {
        Self {
            since_ms,
            file: 0,
            ids: HashMap::new(),
            seen: Vec::new(),
        }
    }

    /// 파일 하나의 줄들. 깨진 줄·usage 없는 줄은 건너뛴다. 돌려주는 것은 이 파일에서 마지막으로 센 모델 id.
    fn read<I, S>(&mut self, lines: I) -> Option<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.file += 1;
        let mut last = None;
        for line in lines {
            let line = line.as_ref();
            // 싼 걸러내기 — usage 가 없는 줄(도구 결과 등 큰 줄)은 JSON 으로 열지 않는다.
            if !line.contains("\"usage\"") {
                continue;
            }
            let Ok(rec) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if rec.get("type").and_then(Value::as_str) != Some("assistant") {
                continue;
            }
            let Some(msg) = rec.get("message") else {
                continue;
            };
            let Some(Value::Object(u)) = msg.get("usage") else {
                continue;
            };
            let id = msg.get("id").and_then(Value::as_str);
            let known = id.and_then(|i| self.ids.get(i)).copied();
            if known.is_some_and(|(file, _)| file != self.file) {
                continue;
            }
            let in_turn = rec
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(parse_iso_offset_ms)
                .is_some_and(|at| at >= self.since_ms);
            if !in_turn {
                if let (Some(i), None) = (id, known) {
                    self.ids.insert(i.to_owned(), (self.file, None));
                }
                continue;
            }
            // 하네스가 스스로 지어낸 줄(API 를 부르지 않았다)은 모델 id 로 삼지 않는다.
            let model = msg
                .get("model")
                .and_then(Value::as_str)
                .filter(|m| !m.is_empty() && *m != "<synthetic>")
                .map(|m| m.chars().take(MODEL_ID_MAX_CHARS).collect::<String>());
            if model.is_some() {
                last.clone_from(&model);
            }
            let row = (
                model,
                Counts {
                    input: count(u, "input_tokens"),
                    output: count(u, "output_tokens"),
                    cache_read: count(u, "cache_read_input_tokens"),
                    cache_write: count(u, "cache_creation_input_tokens"),
                    messages: 1,
                },
            );
            // 같은 id 는 뒤 줄이 덮는다. id 없는 레코드는 각자 하나로 센다.
            if let Some((_, Some(at))) = known {
                self.seen[at] = row;
                continue;
            }
            if let Some(i) = id {
                self.ids
                    .insert(i.to_owned(), (self.file, Some(self.seen.len())));
            }
            self.seen.push(row);
        }
        last
    }

    /// 하나도 못 셌으면 `None`.
    fn finish(self, model: Option<String>) -> Option<TurnTokens> {
        if self.seen.is_empty() {
            return None;
        }
        let mut total = Counts::default();
        let mut by_model: HashMap<Option<String>, Counts> = HashMap::new();
        for (m, c) in self.seen {
            total.add(&c);
            by_model.entry(m).or_default().add(&c);
        }
        let mut models: Vec<_> = by_model
            .into_iter()
            .filter(|(m, c)| m.is_some() || !c.no_tokens())
            .collect();
        models.sort_by(|(am, a), (bm, b)| {
            let used = |c: &Counts| c.input.saturating_add(c.output);
            used(b).cmp(&used(a)).then_with(|| am.cmp(bm))
        });
        if models.len() > MAX_MODEL_ROWS {
            // 이름 없는 줄이 이미 남는 쪽에 있으면 거기에 합친다 — 이름 없는 줄은 많아야 하나다.
            let mut rest = Counts::default();
            for (_, c) in models.split_off(MAX_MODEL_ROWS - 1) {
                rest.add(&c);
            }
            match models.iter_mut().find(|(m, _)| m.is_none()) {
                Some((_, c)) => c.add(&rest),
                None => models.push((None, rest)),
            }
        }
        Some(TurnTokens {
            total,
            model,
            models,
        })
    }
}

/// 하위 에이전트 기록 — `<기록 폴더>/<sessionId>/subagents/` 아래의 `.jsonl` 일반 파일. 심링크는 따라가지 않고,
/// 이 턴에 고쳐지지 않은 파일은 뺀다(긴 세션에서 옛 기록을 다시 읽지 않는다). 순서는 경로 순.
fn subagent_transcripts(transcript: &Path, since_ms: i64) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, since_ms: i64, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            if out.len() >= MAX_SUBAGENT_FILES {
                return;
            }
            let (Ok(kind), path) = (e.file_type(), e.path()) else {
                continue;
            };
            if kind.is_dir() && depth < MAX_SUBAGENT_DEPTH {
                walk(&path, depth + 1, since_ms, out);
            } else if kind.is_file() && path.extension().is_some_and(|x| x == "jsonl") {
                // 고친 시각을 모르면 읽는다 — 레코드 시각이 한 번 더 거른다.
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_millis()).ok())
                    .is_some_and(|at| at < since_ms);
                if !old {
                    out.push(path);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &transcript.with_extension("").join("subagents"),
        1,
        since_ms,
        &mut out,
    );
    out
}

/// 이 턴의 기록에서 토큰을 읽는다. 기록을 읽을 줄 모르는 하네스·없는 파일·너무 큰 파일·읽기 실패는 `None`.
/// 하위 에이전트 기록은 읽히는 것만 더한다 — 크기 상한에 걸린 파일은 빼고 로컬 로그에 수만 남긴다.
pub fn read_turn_tokens(
    harness: AgentHarness,
    transcript: Option<&Path>,
    since_ms: i64,
) -> Option<TurnTokens> {
    if !reads_session_transcript(harness) {
        return None;
    }
    let transcript = transcript?;
    let open = |path: &Path| {
        let file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        Some((file, len))
    };
    // 줄 하나가 UTF-8 이 아니면 거기서 멈춘다 — 그 앞까지 센 것만 쓴다.
    let lines = |file| BufReader::new(file).lines().map_while(Result::ok);
    let (file, len) = open(transcript)?;
    let mut left = MAX_TRANSCRIPT_BYTES.checked_sub(len)?;
    let mut tally = Tally::new(since_ms);
    let model = tally.read(lines(file));
    let mut skipped = 0usize;
    for path in subagent_transcripts(transcript, since_ms) {
        let Some((file, rest)) = open(&path).and_then(|(f, len)| Some((f, left.checked_sub(len)?)))
        else {
            skipped += 1;
            continue;
        };
        left = rest;
        tally.read(lines(file));
    }
    if skipped > 0 {
        eprintln!("[turnTokens] 하위 에이전트 기록 {skipped}개를 세지 못했다(크기 상한·읽기 실패)");
    }
    tally.finish(model)
}

/// 턴 끝 보고에 싣는 본문(`{ "tokens": { … } }`). 모델·임대 id·시도 id 를 모르면 그 칸은 없다.
///
/// - 맨 위의 네 칸·`messages`·`model` 은 모델별 줄이 없던 때와 같은 모양이다. 옛 서버는 모르는 칸(`attemptId`·`models`)을
///   버리고 이것만 적으므로 기록이 끊기지 않는다.
/// - `models` 는 모델마다 한 줄(`{ model?, input, output, cacheRead, cacheWrite, messages }`)이고 [`MAX_MODEL_ROWS`] 줄까지다.
///   줄들의 토큰을 더하면 맨 위의 네 칸과 같다. 토큰을 쓰지 않았으면 빈 배열이다.
/// - `attempt_id` 는 시도마다 새로 뽑은 턴 id(v4)다. 다시 시도한 턴은 임대가 같아도 이것이 다르고, 같은 보고가 두 번 가면
///   이것이 같다 — 서버는 (에이전트, `attemptId`)로 한 번만 적는다.
/// - `lease_id` 는 이 턴의 임대 id(F1c-5) — 측정 줄을 임대(→ 원인 글·키 연결)와 잇는 꼬리표다. 토큰 값이 아니다.
pub fn activity_body(
    harness: AgentHarness,
    t: &TurnTokens,
    duration_ms: u64,
    lease_id: Option<&str>,
    attempt_id: Option<&str>,
) -> Value {
    let mut tokens = t.total.to_json();
    tokens["harness"] = json!(harness.as_str());
    tokens["durationMs"] = json!(duration_ms);
    if let Some(m) = &t.model {
        tokens["model"] = json!(m);
    }
    if let Some(l) = lease_id.filter(|l| !l.is_empty()) {
        tokens["turnLeaseId"] = json!(l);
    }
    if let Some(a) = attempt_id.filter(|a| !a.is_empty()) {
        tokens["attemptId"] = json!(a);
    }
    tokens["models"] = t
        .models
        .iter()
        .map(|(model, c)| {
            let mut row = c.to_json();
            if let Some(m) = model {
                row["model"] = json!(m);
            }
            row
        })
        .collect();
    json!({ "tokens": tokens })
}

#[cfg(test)]
#[path = "turn_tokens_tests.rs"]
mod tests;
