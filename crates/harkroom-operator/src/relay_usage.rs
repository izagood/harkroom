//! 중계가 세는 사용량 — 지나가는 응답에서 읽는 셈([`UsageScan`])과, (임대, 비밀)마다 하나인 장부([`Ledger`]).
//!
//! - 네 칸(입력·출력·캐시 읽기·캐시 쓰기)은 서로 겹치지 않는다. OpenAI 꼴의 입력에는 캐시분이 들어 있어 빼서 맞춘다.
//! - 끝까지 못 받았거나 사용량이 없는 답은 주고받은 글자 수와 걸린 시간으로 어림한다 — 적게보다 많게.
//! - 장부의 줄은 열쇠보다 오래 산다. 받는 쪽이 [`Ledger::settled`] 로 받았다고 할 때까지 남는다(이 프로세스의 메모리에만).
use crate::model_relay::lock;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 한 줄(또는 한 덩이 답)에서 들고 보는 글자 상한. 넘으면 길이만 센다.
const LINE_MAX: usize = 1024 * 1024;
/// 어림할 때 토큰 하나로 보는 글자(바이트) 수 — 보통 글은 3~4 라서 많게 잡힌다.
const BYTES_PER_TOKEN: u64 = 2;
/// 어림할 때 본문에 담긴 그림 하나의 토큰 상한(그림 값은 글자 수를 따라가지 않는다).
const IMAGE_TOKENS_MAX: u64 = 10_000;
/// 어림할 때 걸린 시간 1초에 적어도 이만큼 냈다고 보는 출력 토큰. 모든 모델에 하나 — 더 빠른 모델을 쓰게 되면 다시 정한다.
const OUTPUT_PER_SEC: u64 = 300;
/// 장부의 줄 수 상한. 넘으면 끝난 임대의 가장 오래된 줄부터 버린다.
const ROWS_MAX: usize = 10_000;

/// 중계가 센 사용량. 토큰 네 칸은 서로 겹치지 않는다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub requests: u64,
    /// 그 가운데 어림한 요청 수.
    pub estimated: u64,
    /// 캐시를 뺀 입력.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl Usage {
    fn zip(self, o: Self, f: fn(u64, u64) -> u64) -> Self {
        Self {
            requests: f(self.requests, o.requests),
            estimated: f(self.estimated, o.estimated),
            input_tokens: f(self.input_tokens, o.input_tokens),
            output_tokens: f(self.output_tokens, o.output_tokens),
            cache_read_tokens: f(self.cache_read_tokens, o.cache_read_tokens),
            cache_write_tokens: f(self.cache_write_tokens, o.cache_write_tokens),
        }
    }

    pub fn plus(self, o: Self) -> Self {
        self.zip(o, u64::saturating_add)
    }

    /// 답의 `usage` 칸 하나를 읽는다. 객체가 아니면 `None`.
    fn read(u: &Value) -> Option<Self> {
        u.as_object()?;
        let n = |names: &[&str]| {
            names
                .iter()
                .find_map(|k| u.pointer(k).and_then(Value::as_u64))
        };
        let total = n(&["/input_tokens", "/prompt_tokens"]).unwrap_or(0);
        let cache_read_tokens = n(&[
            "/input_tokens_details/cached_tokens",
            "/prompt_tokens_details/cached_tokens",
            "/cache_read_input_tokens",
        ])
        .unwrap_or(0);
        let cache_write_tokens = n(&[
            "/input_tokens_details/cache_write_tokens",
            "/prompt_tokens_details/cache_write_tokens",
            "/cache_creation_input_tokens",
        ])
        .unwrap_or(0);
        // OpenAI 꼴의 입력은 캐시분을 품고, Anthropic 꼴은 품지 않는다.
        let holds_cache = ["prompt_tokens", "input_tokens_details"]
            .iter()
            .any(|k| u.get(k).is_some_and(|v| !v.is_null()));
        let top = Self {
            input_tokens: if holds_cache {
                total.saturating_sub(cache_read_tokens.saturating_add(cache_write_tokens))
            } else {
                total
            },
            output_tokens: n(&["/output_tokens", "/completion_tokens"]).unwrap_or(0),
            cache_read_tokens,
            cache_write_tokens,
            ..Self::default()
        };
        // 한 답이 여러 번의 호출로 이뤄지면 그 합이 맨 위 값보다 클 수 있다.
        let steps = u.get("iterations").and_then(Value::as_array);
        let sum = steps
            .into_iter()
            .flatten()
            .filter_map(Self::read)
            .fold(Self::default(), Self::plus);
        Some(top.zip(sum, u64::max))
    }
}

/// 글자 수로 어림한 토큰 수(올림).
fn tokens_in(bytes: usize) -> u64 {
    (bytes as u64).div_ceil(BYTES_PER_TOKEN)
}

/// 요청 본문의 입력을 어림한다 — 글자 수로 세되, 본문에 담긴 그림은 [`IMAGE_TOKENS_MAX`] 까지만 센다.
pub fn guess_input(body: &[u8]) -> u64 {
    const MARK: &[u8] = b"data:image/";
    let (mut total, mut from, mut at) = (0u64, 0usize, 0usize);
    while let Some(i) = body[at..].iter().position(|b| *b == b'd').map(|i| at + i) {
        if !body[i..].starts_with(MARK) {
            at = i + 1;
            continue;
        }
        let end = body[i..]
            .iter()
            .position(|b| *b == b'"')
            .map_or(body.len(), |n| i + n);
        total += tokens_in(i - from) + tokens_in(end - i).min(IMAGE_TOKENS_MAX);
        (from, at) = (end, end);
    }
    total + tokens_in(body.len() - from)
}

/// 지나가는 응답에서 사용량을 읽는다 — SSE 의 `data:` 줄이나 한 덩이 JSON 의 `usage`(Anthropic·OpenAI 꼴).
#[derive(Default)]
pub struct UsageScan {
    line: Vec<u8>,
    /// 들고 있지 않고 길이만 센 글자.
    skipped: usize,
    /// 한 덩이 JSON 인가(첫 글자가 `{`) — 그러면 줄로 자르지 않는다. 첫 글자를 보기 전에는 `None`.
    whole: Option<bool>,
    seen: Usage,
    /// 마지막 값을 담은 `usage` 를 봤다.
    last: bool,
    /// 답이 끝났다는 줄을 봤다.
    ended: bool,
    /// 받은 글로 어림한 출력.
    guess: u64,
}

impl UsageScan {
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.whole.is_none() && !b.is_ascii_whitespace() {
                self.whole = Some(b == b'{');
            }
            if b == b'\n' && self.whole != Some(true) {
                self.take_line();
            } else if self.line.len() < LINE_MAX {
                self.line.push(b);
            } else {
                self.skipped += 1;
            }
        }
    }

    fn take_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        let skipped = std::mem::take(&mut self.skipped);
        let whole = self.whole == Some(true);
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        let json = match text.strip_prefix("data:") {
            Some(d) => d.trim(),
            None if whole => text,
            // SSE 의 다른 줄(event·id·빈 줄).
            None => return,
        };
        if json == "[DONE]" {
            self.ended = true;
            return;
        }
        let parsed = (skipped == 0)
            .then(|| serde_json::from_str::<Value>(json).ok())
            .flatten();
        let Some(v) = parsed else {
            self.guess += tokens_in(json.len() + skipped);
            return;
        };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        self.ended |= matches!(
            kind,
            "message_stop" | "response.completed" | "response.incomplete" | "response.failed"
        );
        // 첫머리의 값(`message.usage`)은 출력이 아직 없다.
        for (at, last) in [
            ("/message/usage", false),
            ("/usage", true),
            ("/response/usage", true),
        ] {
            if let Some(u) = v.pointer(at).and_then(Usage::read) {
                self.seen = self.seen.zip(u, u64::max);
                self.last |= last;
            }
        }
        self.guess += if whole {
            tokens_in(json.len())
        } else {
            guess_event(kind, &v)
        };
    }

    /// 여러 조각으로 흘러오는 답인가 — 한 덩이 JSON 이면 거짓, 아직 모르면 `None`.
    pub fn streams(&self) -> Option<bool> {
        self.whole.map(|w| !w)
    }

    /// 요청 하나의 셈. `clean` 은 위쪽이 답을 제대로 끝냈나, `input` 은 [`guess_input`] 의 값, `took` 은 위쪽에 보내기
    /// 직전부터 읽기를 그만둔 때까지다.
    pub fn finish(mut self, clean: bool, input: u64, took: Duration) -> Usage {
        self.take_line();
        let mut u = self.seen;
        if self.last && (clean || self.ended) {
            return u;
        }
        u.estimated = 1;
        let by_time = u64::try_from(took.as_millis())
            .unwrap_or(u64::MAX)
            .saturating_mul(OUTPUT_PER_SEC)
            / 1000;
        u.output_tokens = u.output_tokens.max(self.guess).max(by_time);
        if u.input_tokens == 0 && u.cache_read_tokens == 0 && u.cache_write_tokens == 0 {
            u.input_tokens = input;
        }
        u
    }
}

/// 흘러온 조각 하나의 출력을 어림한다 — `delta` 에 든 글과, 끝난 항목에 실린 가려진 생각.
fn guess_event(kind: &str, v: &Value) -> u64 {
    fn text_len(v: &Value) -> usize {
        match v {
            Value::String(s) => s.len(),
            Value::Array(a) => a.iter().map(text_len).sum(),
            Value::Object(o) => o
                .iter()
                .filter(|(k, _)| k.as_str() != "type")
                .map(|(_, v)| text_len(v))
                .sum(),
            _ => 0,
        }
    }
    let choices = v.get("choices").and_then(Value::as_array);
    let deltas = choices
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("delta"))
        .chain(v.get("delta"));
    let hidden = if kind == "response.output_item.done" {
        v.pointer("/item/encrypted_content").map_or(0, text_len)
    } else {
        0
    };
    deltas.map(|d| tokens_in(text_len(d))).sum::<u64>() + tokens_in(hidden)
}

/// 장부의 줄 하나 — 임대와 비밀(모르면 `None`)마다 하나. 열쇠가 이 줄을 나눠 쥔다.
pub struct Row {
    lease_id: String,
    secret_id: Option<String>,
    /// 임대가 끝났다.
    closed: AtomicBool,
    usage: Mutex<Usage>,
}

impl Row {
    pub fn add(&self, u: Usage) {
        let mut mine = lock(&self.usage);
        *mine = mine.plus(u);
    }
}

/// 받는 쪽에 보낼 누적값 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    pub lease_id: String,
    pub secret_id: Option<String>,
    pub usage: Usage,
}

/// (임대, 비밀)마다의 누적 사용량. 오래된 줄이 앞이다.
#[derive(Default)]
pub struct Ledger(Mutex<Vec<Arc<Row>>>);

impl Ledger {
    /// 그 줄 — 없으면 만든다. 같은 임대가 같은 비밀로 다시 받으면 앞 값에 이어 센다.
    pub fn row(&self, lease_id: &str, secret_id: Option<&str>) -> Arc<Row> {
        let mut rows = lock(&self.0);
        if let Some(r) = rows
            .iter()
            .find(|r| r.lease_id == lease_id && r.secret_id.as_deref() == secret_id)
        {
            return Arc::clone(r);
        }
        if rows.len() >= ROWS_MAX
            && let Some(i) = rows.iter().position(idle)
        {
            rows.remove(i);
            eprintln!("model-relay: 사용량 장부가 가득 차 가장 오래된 줄을 버렸다");
        }
        let row = Arc::new(Row {
            lease_id: lease_id.to_string(),
            secret_id: secret_id.map(str::to_string),
            closed: AtomicBool::new(false),
            usage: Mutex::new(Usage::default()),
        });
        rows.push(Arc::clone(&row));
        row
    }

    /// 임대가 끝났다. 쓴 것이 없고 도는 요청도 없는 줄은 바로 지운다.
    pub fn close(&self, lease_id: &str) {
        lock(&self.0).retain(|r| {
            if r.lease_id != lease_id {
                return true;
            }
            r.closed.store(true, Ordering::SeqCst);
            !idle(r) || *lock(&r.usage) != Usage::default()
        });
    }

    /// 그 임대의 합(끝난 열쇠가 쓴 것까지).
    pub fn of(&self, lease_id: &str) -> Usage {
        lock(&self.0)
            .iter()
            .filter(|r| r.lease_id == lease_id)
            .fold(Usage::default(), |a, r| a.plus(*lock(&r.usage)))
    }

    /// 지금 장부에 있는 누적값 전부.
    pub fn counted(&self) -> Vec<Counted> {
        lock(&self.0)
            .iter()
            .map(|r| Counted {
                lease_id: r.lease_id.clone(),
                secret_id: r.secret_id.clone(),
                usage: *lock(&r.usage),
            })
            .collect()
    }

    /// 받는 쪽이 이 값을 받았다 — 임대가 끝났고 그 뒤로 바뀌지 않았으며 도는 요청도 없으면 줄을 지운다.
    pub fn settled(&self, got: &Counted) {
        lock(&self.0).retain(|r| {
            r.lease_id != got.lease_id
                || r.secret_id != got.secret_id
                || !idle(r)
                || *lock(&r.usage) != got.usage
        });
    }
}

/// 더 늘 수 없는 줄 — 임대가 끝났고, 장부 말고는 아무도(열쇠·도는 요청) 쥐고 있지 않다.
fn idle(r: &Arc<Row>) -> bool {
    r.closed.load(Ordering::SeqCst) && Arc::strong_count(r) == 1
}

#[cfg(test)]
#[path = "relay_usage_tests.rs"]
mod tests;
