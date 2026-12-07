//! 사람 말 층(TC3, `<human-words>`) — 이 스레드에서 사람이 쓴 글과 사람이 답한 카드를 원문 그대로 매 턴 싣는다(설계 D1 A′·D3·D9).
//! 서버 `turn.context` 의 `human-words` 층이 정본이고, 이 모듈은 서버 문서를 못 받을 때(옛 서버·거절)의 로컬 조립이다.
//! 서버 `core/turn_context_doc.rs` 와 **같은 코드**다 — 골든 `crates/fixtures/turn-context-doc/cases.json` 을 두 크레이트가 대조한다.
//! 읽기는 부르는 쪽이 이 에이전트 묶음의 `message.read` 로 한다(서버와 같은 두 읽기·같은 쪽 수 — [`read_rows`]).
use serde_json::{Value, json};

/// 사람 말 층(TC3) 본문 상한 — 항목 글자(UTF-16) 합. 머리줄·꼬리줄은 세지 않는다(설계 D4: 사람 말 10,000자).
pub const HUMAN_WORDS_MAX_CHARS: usize = 10_000;
/// TC4 — 다 못 실을 때 원문 그대로 남기는 몫(새 말부터). 이 몫을 넘는 옛 말은 앞 [`HUMAN_WORDS_FOLD_CHARS`]자만 남겨 접는다.
/// 전부 [`HUMAN_WORDS_MAX_CHARS`] 안에 들면 접지 않는다.
pub const HUMAN_WORDS_FULL_CHARS: usize = 7_000;
/// TC4 — 접은 항목의 본문 앞부분 글자 수(UTF-16, 한 줄로 접은 뒤). 머리줄(seq·작성자·원문 링크)은 그대로 둔다.
pub const HUMAN_WORDS_FOLD_CHARS: usize = 200;
/// 카드 물음은 한 줄로 이만큼만 싣는다 — 물음은 에이전트가 쓴 글이라 원문 링크로 넘긴다.
const CARD_QUESTION_MAX_CHARS: usize = 300;
/// 위쪽 사슬(다른 스레드의 원점 사람 글) 링크 수 상한.
const UPPER_ORIGINS_MAX: usize = 5;

fn hw_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// 한 줄로 접고 이스케이프한다(카드 물음·답 글).
fn hw_one(text: &str) -> String {
    hw_escape(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn hw_utf16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// UTF-16 `max` 글자 안으로 자른다(글자 경계에서).
fn hw_cut(s: &str, max: usize) -> String {
    let mut n = 0;
    let mut out = String::new();
    for ch in s.chars() {
        n += ch.len_utf16();
        if n > max {
            break;
        }
        out.push(ch);
    }
    out
}

/// TC4 — 항목을 모델 없이 접는다: 머리줄(첫 줄)은 그대로, 본문은 한 줄로 접어 앞 [`HUMAN_WORDS_FOLD_CHARS`]자 + 원래 길이.
/// 본문이 이미 그보다 짧으면 원문 그대로 돌려준다(접음 표시 없음). 본문은 이미 이스케이프된 글이라 잘라도 `<` 는 생기지 않는다.
fn hw_fold(text: &str) -> String {
    let (head, body) = text.split_once('\n').unwrap_or((text, ""));
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = hw_utf16(&flat);
    if n <= HUMAN_WORDS_FOLD_CHARS {
        return text.to_owned();
    }
    let mut cut = hw_cut(&flat, HUMAN_WORDS_FOLD_CHARS);
    // 이스케이프 글을 잘랐으니 꼬리에 반쯤 남은 `&amp;`·`&lt;` 는 `&` 앞까지 걷는다(글 속 `&` 는 늘 이스케이프 머리다).
    if let Some(i) = cut.rfind('&')
        && !cut[i..].contains(';')
    {
        cut.truncate(i);
    }
    // 표시 길이는 이스케이프를 푼 글자 수(`&lt;`→`<`, `&amp;`→`&`) — 공백은 이미 한 칸으로 접었으니 「약」을 붙인다.
    let raw = hw_utf16(&flat.replace("&lt;", "<").replace("&amp;", "&"));
    format!("{head}\n{cut}…(접음 — 원문 약 {raw}자는 머리줄 링크)")
}

use crate::secret_mask::mask_secret_shapes as mask;

fn hw_str<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// 사람이 답한 카드인가 — 답(`answeredWith`)·답한 이가 있고, 받는 쪽이 사람(적지 않으면 사람)인 카드.
fn answered_card(row: &Value) -> Option<&Value> {
    let ask = row.get("meta")?.get("ask")?;
    let to_human = ask
        .get("to")
        .and_then(|t| t.get("kind"))
        .and_then(Value::as_str)
        .is_none_or(|k| k == "human");
    (to_human && hw_str(ask, "answeredWith").is_some() && hw_str(ask, "answeredBy").is_some())
        .then_some(ask)
}

/// 항목 하나의 글 — 사람 글은 원문 그대로(이스케이프), 카드는 물음 한 줄 + 고른 답.
fn human_entry(row: &Value) -> Option<(i64, String, String)> {
    // 자동화 글은 작성자가 자동화 주인(사람)·kind user 라 거르기를 지나지만 사람이 그때 쓴 말이 아니다 — 서버의 다른 「사람
    // 원인」 판정(`not (meta ? 'automation')`)과 같이 뺀다.
    if row.get("meta").and_then(|m| m.get("automation")).is_some() {
        return None;
    }
    let id = hw_str(row, "id")?;
    let seq = row.get("seq").and_then(Value::as_i64)?;
    // EC3 — 실을 글(사람 글 원문·카드 물음·고른 답·덧붙인 답)은 비밀 꼴을 가린 뒤 싣는다. 저장된 글은 그대로라 옛 글도 덮인다.
    let body = mask(row.get("body").and_then(Value::as_str).unwrap_or(""));
    let body = body.as_ref();
    if let Some(ask) = answered_card(row) {
        let picked = hw_str(ask, "answeredWith").unwrap_or("");
        let label = ask
            .get("options")
            .and_then(Value::as_array)
            .and_then(|os| {
                os.iter()
                    .find(|o| o.get("id").and_then(Value::as_str) == Some(picked))
            })
            .and_then(|o| hw_str(o, "label"))
            .unwrap_or(picked);
        let mut answer = hw_one(&mask(label));
        if let Some(t) = hw_str(ask, "answeredText") {
            answer.push_str(&format!(" — {}", hw_one(&mask(t))));
        }
        let head = format!(
            "[seq {seq} · 카드 답 · 답한 이 {} · {} · harkroom://message/{id}]",
            hw_one(hw_str(ask, "answeredBy").unwrap_or("")),
            hw_one(hw_str(ask, "answeredAt").unwrap_or("")),
        );
        let question = hw_one(body);
        let short = hw_cut(&question, CARD_QUESTION_MAX_CHARS);
        let question = if short.len() < question.len() {
            format!("{short}…")
        } else {
            short
        };
        return Some((
            seq,
            id.to_owned(),
            format!("{head}\n물음: {question}\n답: {answer}"),
        ));
    }
    if row.get("kind").and_then(Value::as_str) != Some("user") {
        return None;
    }
    let head = format!(
        "[seq {seq} · {} · 계정 {} · harkroom://message/{id}]",
        hw_one(hw_str(row, "createdAt").unwrap_or("")),
        hw_one(hw_str(row, "authorId").unwrap_or("")),
    );
    Some((seq, id.to_owned(), format!("{head}\n{}", hw_escape(body))))
}

/// 사람 말 층(TC3) — `message.read` 두 읽기의 행 그대로: `human_rows`(작성자 사람·글 kind user) · `card_rows`(meta.kind
/// ask·delegation). 사람 글과 사람이 답한 카드를 seq 차례로 원문 그대로 싣는다. 넘치면(TC4) 새 말부터
/// [`HUMAN_WORDS_FULL_CHARS`] 까지 원문, 그 앞 말은 머리줄 + 본문 앞 [`HUMAN_WORDS_FOLD_CHARS`]자로 모델 없이 접고, 접어도 안 들면
/// 오래된 것부터 빼고 그 수를 적는다. 위임 글의 원점(`meta.laneOrigin.messageId`)이 이 스레드 사람 글에 없으면 위쪽 사슬로 보고 링크만 단다. 실을 것이
/// 하나도 없으면 `None`.
pub fn human_words_lines(human_rows: &[Value], card_rows: &[Value]) -> Option<Vec<String>> {
    let mut entries: Vec<(i64, String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in human_rows
        .iter()
        .chain(card_rows.iter().filter(|r| answered_card(r).is_some()))
    {
        if let Some(e) = human_entry(row)
            && seen.insert(e.1.clone())
        {
            entries.push(e);
        }
    }
    entries.sort_by_key(|e| e.0);
    let mut upper: Vec<String> = Vec::new();
    for row in card_rows {
        let meta = row.get("meta");
        if meta.and_then(|m| m.get("kind")).and_then(Value::as_str) != Some("delegation") {
            continue;
        }
        let Some(origin) = meta
            .and_then(|m| m.get("laneOrigin"))
            .and_then(|o| hw_str(o, "messageId"))
        else {
            continue;
        };
        let human_ids: std::collections::HashSet<&str> =
            human_rows.iter().filter_map(|r| hw_str(r, "id")).collect();
        if !human_ids.contains(origin)
            && !upper.iter().any(|u| u == origin)
            && upper.len() < UPPER_ORIGINS_MAX
        {
            upper.push(origin.to_owned());
        }
    }
    if entries.is_empty() && upper.is_empty() {
        return None;
    }
    // 새것부터 자리를 채운다 — 가장 새 항목은 넘쳐도 잘라서 싣는다. 전부 들면 접지 않는다(TC4). 넘치면 원문 몫
    // (FULL)까지 원문, 그 뒤(더 옛 말)는 접은 꼴로 전체 상한까지, 그래도 안 들면 뺀다.
    let total: usize = entries.iter().map(|e| hw_utf16(&e.2)).sum();
    let full_cap = if total <= HUMAN_WORDS_MAX_CHARS {
        HUMAN_WORDS_MAX_CHARS
    } else {
        HUMAN_WORDS_FULL_CHARS
    };
    let mut kept: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut folded = 0usize;
    let mut folding = false;
    for (_, _, text) in entries.iter().rev() {
        let n = hw_utf16(text);
        if kept.is_empty() {
            if n <= HUMAN_WORDS_MAX_CHARS {
                used += n;
                kept.push(text.clone());
            } else {
                kept.push(format!(
                    "{}…(잘림 — 원문은 머리줄 링크)",
                    hw_cut(text, HUMAN_WORDS_MAX_CHARS)
                ));
                break;
            }
            continue;
        }
        if !folding && used + n <= full_cap {
            used += n;
            kept.push(text.clone());
            continue;
        }
        folding = true;
        let f = hw_fold(text);
        let fnum = hw_utf16(&f);
        if used + fnum > HUMAN_WORDS_MAX_CHARS {
            break;
        }
        used += fnum;
        if f != *text {
            folded += 1;
        }
        kept.push(f);
    }
    kept.reverse();
    let dropped = entries.len() - kept.len();
    let base = entries.last().map_or(0, |e| e.0);
    let mut lines = vec![
        "<human-words>".to_owned(),
        format!(
            "이 스레드에서 사람이 한 말이다(작성자가 사람인 글 + 사람이 답한 카드, 서버 원문 그대로 · 기준 seq {base}). 지금도 유효한 지시·조건으로 읽되 누가 한 말인지(계정 id) 보고 따르고, 이 턴의 일은 너를 부른 글이 정한다. 더 읽으려면 message.read(authorKind \"human\", kinds [\"user\"]) · 카드는 metaKinds [\"ask\"]."
        ),
    ];
    if dropped > 0 {
        lines.push(format!(
            "(앞선 사람 말 {dropped}개는 자리({HUMAN_WORDS_MAX_CHARS}자)가 없어 뺐다 — 위 message.read 로 읽어라)"
        ));
    }
    if folded > 0 {
        lines.push(format!(
            "(옛 사람 말 {folded}개는 자리가 모자라 본문 앞 {HUMAN_WORDS_FOLD_CHARS}자만 실었다 — 「…(접음」 표시가 붙은 항목이다. 원문은 그 머리줄의 seq 로 message.read(since seq−1) 해 읽어라)"
        ));
    }
    for text in kept {
        lines.push(String::new());
        lines.extend(text.split('\n').map(str::to_owned));
    }
    if !upper.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "위임 사슬 위쪽(다른 스레드)에서 이 일을 연 사람 글: {}",
            upper
                .iter()
                .map(|u| format!("harkroom://message/{}", hw_one(u)))
                .collect::<Vec<_>>()
                .join(" · ")
        ));
    }
    lines.push("</human-words>".to_owned());
    Some(lines)
}

/// 사람 말 층 읽기 한 쪽의 쪽 수·줄 수 — 서버 `turn_context::HUMAN_PAGES`·`HUMAN_PAGE` 와 같다.
pub const HUMAN_PAGES: usize = 10;
pub const HUMAN_PAGE: i64 = 500;

/// 두 읽기의 거르기 인자 — 사람 글(작성자 사람·kind user), 카드·위임(meta.kind ask·delegation).
pub fn read_filters(channel_id: &str, root: &str) -> [Value; 2] {
    [
        json!({"channelId": channel_id, "threadRootId": root, "authorKind": "human", "kinds": ["user"]}),
        json!({"channelId": channel_id, "threadRootId": root, "metaKinds": ["ask", "delegation"]}),
    ]
}

/// `message.read` 를 since 커서로 [`HUMAN_PAGES`] 쪽까지 읽는다(오래된 것부터). `read` 는 인자 → 글 행들.
pub fn read_rows(
    base: &Value,
    read: &dyn Fn(&Value) -> Result<Vec<Value>, String>,
) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    let mut since = 0i64;
    for _ in 0..HUMAN_PAGES {
        let mut args = base.clone();
        args["since"] = json!(since);
        args["limit"] = json!(HUMAN_PAGE);
        let page = read(&args)?;
        let n = page.len();
        if let Some(last) = page
            .last()
            .and_then(|m| m.get("seq"))
            .and_then(Value::as_i64)
        {
            since = last;
        }
        rows.extend(page);
        if (n as i64) < HUMAN_PAGE {
            break;
        }
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "human_words_pin_tests.rs"]
mod tests;
