//! 턴 토큰 읽기(PX0) — 턴이 끝난 뒤 그 턴의 하네스 기록에서 usage 합계를 읽어 턴 끝 보고(`POST /agent/activity`)의
//! 선택 칸 `tokens` 로 싣는다. **측정만 한다** — 읽지 못하면 칸을 싣지 않고(「모름」, 0 이 아니다) 턴 결과에 닿지 않는다.
//!
//! - 하네스마다 토큰을 적는 자리가 다르다([`TokenRecord`]). 읽을 줄 모르는 하네스는 `None`.
//!   - claude: 세션 기록(jsonl)의 assistant 레코드 `message.usage` 와 기록 옆 `<sessionId>/subagents/`(하위 에이전트, 대화를
//!     줄이는 호출). 그 폴더가 없거나 못 읽으면 본 기록만 센다.
//!   - codex: 이 턴 rollout 들의 `token_usage_record`(응답마다 한 줄, 대화를 줄이는 호출도 적힌다). 모델은 바로 앞 `turn_context`.
//!   - opencode·kilo: DB 의 `step-finish` 조각(모델 호출마다 하나, 하위 세션·대화 줄이기 포함).
//!   - pi·omp: 세션 기록의 assistant 메시지와 `compaction`·`branch_summary`·`usage` 레코드의 `usage`. omp 의 하위 에이전트는
//!     `<기록 이름>/` 아래에 있다. omp 는 대화를 줄이는 호출의 토큰을 적지 않아 세지 못한다.
//! - claude 는 같은 응답이 내용 조각마다 여러 줄로 적힌다(같은 `message.id`, 같은 usage) — id 마다 **마지막 줄 하나만** 센다.
//!   하위 에이전트 기록이 본 기록의 응답을 옮겨 적은 일이 있어, 다른 파일에서 이미 본 id 는 세지 않는다.
//! - 턴 시작 뒤 레코드만 센다. 시각을 모르는 레코드는 세지 않는다(지난 턴 것을 이번 턴 것으로 집지 않는다).
//! - 싣는 것은 수와 이름(하네스·모델 id)과 꼬리표(임대 id·시도 id)뿐 — 글·프롬프트·경로·키·키 연결 id 는 싣지 않는다.
//!   어느 연결로 돌았는지는 서버가 임대에서 읽는다.
//! - 네 칸은 겹치지 않는다. 기록의 꼴이 다르면 꼴만 맞춘다 — codex 는 입력에 캐시 몫이 들어 있어 빼고, opencode·kilo 는 추론
//!   토큰을 출력과 따로 적어 더한다. 특정 **모델**이 입력과 캐시 읽기를 겹쳐 적는 것의 보정은 서버 한 곳에서만 한다.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};

use crate::adapter::{AgentHarness, TokenRecord, token_record_of};
use crate::harness_records::extract_filename_uuid;
use crate::late_records::{self, LateRecord};
use crate::poll_loop::parse_iso_offset_ms;
use crate::secret_scrub::open_in_place;

/// 본 기록이 이보다 크면 읽지 않는다(「모름」) — 턴 끝을 붙잡지 않는다. 하위 에이전트 기록까지 더한 크기의 상한이기도 하다.
pub const MAX_TRANSCRIPT_BYTES: u64 = 256 * 1024 * 1024;
/// 한 줄(DB 는 조각 하나)의 크기 상한. 넘는 줄은 열지 않고 건너뛴다 — 토큰이 적히는 줄은 실측으로 130KB 를 넘지 않는다.
const MAX_LINE_BYTES: u64 = 4 * 1024 * 1024;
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

fn count(usage: &Map<String, Value>, key: &str) -> u64 {
    usage.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// 하네스가 스스로 지어낸 줄(API 를 부르지 않았다)은 모델 id 로 삼지 않는다.
fn model_id(m: Option<&str>) -> Option<String> {
    m.filter(|m| !m.is_empty() && *m != "<synthetic>")
        .map(|m| m.chars().take(MODEL_ID_MAX_CHARS).collect())
}

fn at_of(rec: &Value) -> Option<i64> {
    text(rec, "timestamp").and_then(parse_iso_offset_ms)
}

fn claude_counts(u: &Map<String, Value>) -> Counts {
    Counts {
        input: count(u, "input_tokens"),
        output: count(u, "output_tokens"),
        cache_read: count(u, "cache_read_input_tokens"),
        cache_write: count(u, "cache_creation_input_tokens"),
        messages: 1,
    }
}

/// codex 의 입력에는 캐시에서 읽은 몫과 캐시에 쓴 몫이 들어 있다. 출력에는 추론 토큰이 이미 들어 있다.
fn codex_counts(u: &Map<String, Value>) -> Counts {
    let cache_read = count(u, "cached_input_tokens");
    let cache_write = count(u, "cache_write_input_tokens");
    Counts {
        input: count(u, "input_tokens")
            .saturating_sub(cache_read)
            .saturating_sub(cache_write),
        output: count(u, "output_tokens"),
        cache_read,
        cache_write,
        messages: 1,
    }
}

fn pi_counts(u: &Map<String, Value>) -> Counts {
    Counts {
        input: count(u, "input"),
        output: count(u, "output"),
        cache_read: count(u, "cacheRead"),
        cache_write: count(u, "cacheWrite"),
        messages: 1,
    }
}

/// 여러 기록 파일의 usage 를 모은다. 파일마다 `read_…` 하나를 부르고 [`Tally::finish`] 로 접는다. 본 기록을 먼저 읽는다.
/// `read_…` 가 돌려주는 것은 그 파일에서 마지막으로 센 모델 id 다. 깨진 줄·usage 없는 줄은 건너뛴다.
struct Tally {
    since_ms: i64,
    /// 지금 읽는 파일의 차례(1 부터).
    file: usize,
    /// 응답의 열쇠 → (처음 본 파일, 센 자리). 이 턴보다 앞선 응답도 적어 둔다(자리 없음) — 다른 파일이 옮겨 적어도 세지 않는다.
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

    /// 응답 하나. 다른 파일에서 이미 본 것·이 턴 앞의 것·시각을 모르는 것은 세지 않는다. 셌으면 `true`.
    fn put(
        &mut self,
        id: Option<String>,
        at: Option<i64>,
        model: Option<String>,
        c: Counts,
    ) -> bool {
        let known = id.as_ref().and_then(|i| self.ids.get(i)).copied();
        if known.is_some_and(|(file, _)| file != self.file) {
            return false;
        }
        if at.is_none_or(|at| at < self.since_ms) {
            if let (Some(i), None) = (id, known) {
                self.ids.insert(i, (self.file, None));
            }
            return false;
        }
        // 같은 id 는 뒤 줄이 덮는다. id 없는 레코드는 각자 하나로 센다.
        if let Some((_, Some(at))) = known {
            self.seen[at] = (model, c);
            return true;
        }
        if let Some(i) = id {
            self.ids.insert(i, (self.file, Some(self.seen.len())));
        }
        self.seen.push((model, c));
        true
    }

    fn read_claude<I, S>(&mut self, lines: I) -> Option<String>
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
            if text(&rec, "type") != Some("assistant") {
                continue;
            }
            let Some(msg) = rec.get("message") else {
                continue;
            };
            let Some(Value::Object(u)) = msg.get("usage") else {
                continue;
            };
            // 요청 id 도 적어 둔다 — 대화를 줄이는 호출의 기록([`Self::read_model_calls`])은 이것으로만 응답을 가리킨다.
            if let Some(r) = text(&rec, "requestId") {
                let file = self.file;
                self.ids.entry(request_key(r)).or_insert((file, None));
            }
            let model = model_id(text(msg, "model"));
            let id = text(msg, "id").map(str::to_owned);
            if self.put(id, at_of(&rec), model.clone(), claude_counts(u)) && model.is_some() {
                last = model;
            }
        }
        last
    }

    /// claude 가 대화를 줄이려고 따로 부른 호출(`subagents/model-calls/*.jsonl.record`). 보낸 줄(`sent`)에 모델이, 받은 줄(`came`)에
    /// 토큰이 있고 `parentUuid` 로 이어진다.
    fn read_model_calls<I, S>(&mut self, lines: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.file += 1;
        let mut models: HashMap<String, Option<String>> = HashMap::new();
        for line in lines {
            let Ok(rec) = serde_json::from_str::<Value>(line.as_ref()) else {
                continue;
            };
            let call = rec
                .get("attachment")
                .filter(|a| text(a, "type") == Some("model_call"));
            let model = match call.and_then(|c| c.get("sent")) {
                Some(sent) => model_id(text(sent, "model")),
                None => text(&rec, "parentUuid")
                    .and_then(|p| models.get(p))
                    .cloned()
                    .flatten(),
            };
            if let Some(uuid) = text(&rec, "uuid") {
                models.insert(uuid.to_owned(), model.clone());
            }
            let Some(came) = call.and_then(|c| c.get("came")) else {
                continue;
            };
            if let Some(Value::Object(u)) = came.get("usage") {
                let id = text(came, "requestId").map(request_key);
                self.put(id, at_of(&rec), model, claude_counts(u));
            }
        }
    }

    /// codex rollout. `thread` 는 이 파일의 세션 id — 다른 세션의 줄을 옮겨 적었으면 세지 않는다(그 세션의 파일에서 센다).
    fn read_codex<I, S>(&mut self, lines: I, thread: Option<&str>) -> Option<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.file += 1;
        let (mut now, mut last) = (None, None);
        for line in lines {
            let line = line.as_ref();
            if !line.contains("\"token_usage_record\"") && !line.contains("\"turn_context\"") {
                continue;
            }
            let Ok(rec) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(p) = rec.get("payload") else {
                continue;
            };
            match text(&rec, "type") {
                Some("turn_context") => now = model_id(text(p, "model")),
                Some("token_usage_record") => {
                    if let (Some(own), Some(t)) = (thread, text(p, "thread_id"))
                        && own != t
                    {
                        continue;
                    }
                    if let Some(Value::Object(u)) = p.get("usage")
                        && self.put(None, at_of(&rec), now.clone(), codex_counts(u))
                        && now.is_some()
                    {
                        last.clone_from(&now);
                    }
                }
                _ => {}
            }
        }
        last
    }

    /// pi·omp 세션 기록. 요약 레코드(`compaction`·`branch_summary`)는 모델을 적지 않아 그때 쓰던 모델로 센다.
    fn read_pi<I, S>(&mut self, lines: I) -> Option<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.file += 1;
        let (mut now, mut last) = (None, None);
        for line in lines {
            let line = line.as_ref();
            if !line.contains("\"usage\"") && !line.contains("\"model_change\"") {
                continue;
            }
            let Ok(rec) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let (body, id) = match text(&rec, "type") {
                Some("model_change") => {
                    if let Some(m) = model_id(text(&rec, "modelId")) {
                        now = Some(m);
                    }
                    continue;
                }
                Some("message") => {
                    let Some(m) = rec
                        .get("message")
                        .filter(|m| text(m, "role") == Some("assistant"))
                    else {
                        continue;
                    };
                    if let Some(name) = model_id(text(m, "model")) {
                        now = Some(name);
                    }
                    // 응답 id 만으로는 모자라다 — 늘 같은 id 를 주는 제공자가 있을 수 있어 응답 시각을 붙인다.
                    let id = text(m, "responseId")
                        .zip(m.get("timestamp"))
                        .map(|(r, at)| format!("{r}@{at}"));
                    (m, id)
                }
                Some("compaction" | "branch_summary" | "usage") => (&rec, None),
                _ => continue,
            };
            let Some(Value::Object(u)) = body.get("usage") else {
                continue;
            };
            let model = model_id(text(body, "model")).or_else(|| now.clone());
            if self.put(id, at_of(&rec), model.clone(), pi_counts(u)) && model.is_some() {
                last = model;
            }
        }
        last
    }

    /// opencode·kilo DB 의 이 턴 세션들. 돌려주는 모델은 맨 위 세션의 것이다.
    fn read_store(
        &mut self,
        db: &Path,
        sessions: &BTreeSet<String>,
    ) -> rusqlite::Result<Option<String>> {
        let marks = vec!["?"; sessions.len()].join(",");
        let c = late_records::open_read_only(db)?;
        let mut q = c.prepare(&format!(
            "SELECT json_extract(m.data, '$.modelID'), s.parent_id IS NULL, \
               json_extract(p.data, '$.tokens.input'), json_extract(p.data, '$.tokens.output'), \
               json_extract(p.data, '$.tokens.reasoning'), json_extract(p.data, '$.tokens.cache.read'), \
               json_extract(p.data, '$.tokens.cache.write') \
             FROM part p JOIN message m ON m.id = p.message_id JOIN session s ON s.id = p.session_id \
             WHERE p.session_id IN ({marks}) AND p.time_created >= {} \
               AND CASE WHEN length(p.data) <= {MAX_LINE_BYTES} AND json_valid(p.data) \
                     THEN json_extract(p.data, '$.type') = 'step-finish' ELSE 0 END \
               AND length(m.data) <= {MAX_LINE_BYTES} AND json_valid(m.data) \
             ORDER BY p.time_created, p.id",
            self.since_ms
        ))?;
        let mut rows = q.query(rusqlite::params_from_iter(sessions))?;
        let mut last = None;
        while let Some(r) = rows.next()? {
            let num = |i: usize| -> rusqlite::Result<u64> {
                Ok(match r.get_ref(i)? {
                    ValueRef::Integer(n) => u64::try_from(n).unwrap_or(0),
                    _ => 0,
                })
            };
            let model = match r.get_ref(0)? {
                ValueRef::Text(b) => model_id(std::str::from_utf8(b).ok()),
                _ => None,
            };
            let c = Counts {
                input: num(2)?,
                output: num(3)?.saturating_add(num(4)?),
                cache_read: num(5)?,
                cache_write: num(6)?,
                messages: 1,
            };
            if num(1)? == 1 && model.is_some() {
                last.clone_from(&model);
            }
            self.seen.push((model, c));
        }
        Ok(last)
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

fn request_key(id: &str) -> String {
    format!("request:{id}")
}

/// 본 기록 옆 폴더 아래의 딸린 기록 — claude 는 `<sessionId>/subagents/`, omp 는 `<기록 이름>/`. 이름이 `.jsonl`·`.jsonl.record` 인
/// 일반 파일만 본다. 심링크는 폴더든 파일이든 따라가지 않고, 이 턴에 고쳐지지 않은 파일은 뺀다(긴 세션에서 옛 기록을 다시 읽지
/// 않는다). 순서는 경로 순이고 `.record` 는 맨 뒤다 — 다른 기록에 이미 있는 응답인지 보고 센다.
fn side_records(transcript: &Path, sub: Option<&str>, since_ms: i64) -> Vec<PathBuf> {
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
            let name = e.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() && depth < MAX_SUBAGENT_DEPTH {
                walk(&path, depth + 1, since_ms, out);
            } else if kind.is_file() && (name.ends_with(".jsonl") || name.ends_with(RECORD_EXT)) {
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
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let mut dir = transcript.with_extension("");
    let mut ok = real_dir(&dir);
    if let Some(sub) = sub {
        dir.push(sub);
        ok = ok && real_dir(&dir);
    }
    let mut out = Vec::new();
    if ok {
        walk(&dir, 1, since_ms, &mut out);
    }
    out.sort_by_key(|p| is_model_calls(p));
    out
}

const RECORD_EXT: &str = ".jsonl.record";

fn is_model_calls(p: &Path) -> bool {
    p.to_string_lossy().ends_with(RECORD_EXT)
}

/// 기록의 줄들 — [`MAX_LINE_BYTES`] 를 넘거나 UTF-8 이 아닌 줄은 건너뛴다. 읽기가 실패하면 거기서 멈춘다.
struct Lines<R>(R);

impl<R: BufRead> Iterator for Lines<R> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        loop {
            let mut buf = Vec::new();
            let n = (&mut self.0)
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut buf)
                .ok()?;
            if n == 0 {
                return None;
            }
            if buf.last() != Some(&b'\n') && n as u64 == MAX_LINE_BYTES {
                self.0.skip_until(b'\n').ok()?;
                continue;
            }
            if let Ok(line) = String::from_utf8(buf) {
                return Some(line);
            }
        }
    }
}

/// 크기 상한을 나눠 쓰며 여는 자리. 가리기와 같은 방식([`open_in_place`])으로 일반 파일만 연다. 파일은 **열 때 확인한 크기까지만** 읽는다 — 읽는 동안 커진 몫은 보지 않는다.
struct Budget(u64);

impl Budget {
    fn open(&mut self, path: &Path) -> Option<Lines<BufReader<std::io::Take<std::fs::File>>>> {
        let file = open_in_place(path, false).ok()?;
        let len = file.metadata().ok()?.len();
        self.0 = self.0.checked_sub(len)?;
        Some(Lines(BufReader::new(file.take(len))))
    }
}

/// 이 턴의 기록에서 토큰을 읽는다. 기록을 읽을 줄 모르는 하네스·없는 파일·너무 큰 파일·읽기 실패는 `None`.
/// 딸린 기록(하위 에이전트 등)은 읽히는 것만 더한다 — 크기 상한에 걸린 파일은 빼고 로컬 로그에 수만 남긴다.
///
/// `transcript` 는 세션 id 로 찾은 기록 파일(claude·pi·omp), `records` 는 턴이 끝난 뒤에 찾은 기록(codex·opencode·kilo)이다.
pub fn read_turn_tokens(
    harness: AgentHarness,
    transcript: Option<&Path>,
    records: &[LateRecord],
    since_ms: i64,
) -> Option<TurnTokens> {
    let mut budget = Budget(MAX_TRANSCRIPT_BYTES);
    let mut tally = Tally::new(since_ms);
    let mut skipped = 0usize;
    let model = match token_record_of(harness)? {
        TokenRecord::ClaudeTranscript => {
            let transcript = transcript?;
            let model = tally.read_claude(budget.open(transcript)?);
            for path in side_records(transcript, Some("subagents"), since_ms) {
                match budget.open(&path) {
                    Some(lines) if is_model_calls(&path) => tally.read_model_calls(lines),
                    Some(lines) => {
                        tally.read_claude(lines);
                    }
                    None => skipped += 1,
                }
            }
            model
        }
        TokenRecord::PiSession => {
            let transcript = transcript?;
            let model = tally.read_pi(budget.open(transcript)?);
            for path in side_records(transcript, None, since_ms) {
                match budget.open(&path) {
                    Some(lines) => {
                        tally.read_pi(lines);
                    }
                    None => skipped += 1,
                }
            }
            model
        }
        TokenRecord::CodexRollout => {
            // 경로는 만든 시각 순이라 맨 위 세션이 하위 세션보다 앞이다. 기록 목록에는 rollout 이 아닌 파일(로그)도 있다.
            let mut rollouts = records.iter().filter_map(|r| match r {
                LateRecord::File(p) => Some((p, extract_filename_uuid(p)?)),
                LateRecord::Store { .. } => None,
            });
            let (main, id) = rollouts.next()?;
            let model = tally.read_codex(budget.open(main)?, Some(&id));
            for (path, id) in rollouts {
                match budget.open(path) {
                    Some(lines) => {
                        tally.read_codex(lines, Some(&id));
                    }
                    None => skipped += 1,
                }
            }
            model
        }
        TokenRecord::OpencodeStore => {
            let mut model = None;
            for r in records {
                let LateRecord::Store { db, sessions, .. } = r else {
                    continue;
                };
                match tally.read_store(db, sessions) {
                    Ok(m) => model = m.or(model),
                    Err(e) => {
                        eprintln!(
                            "[turnTokens] DB 를 읽지 못했다 — {}",
                            late_records::kind(&e)
                        );
                    }
                }
            }
            model
        }
    };
    if skipped > 0 {
        eprintln!("[turnTokens] 딸린 기록 {skipped}개를 세지 못했다(크기 상한·읽기 실패)");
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
