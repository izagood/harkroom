//! S5.4 A2b — `memory.audit`(TS `mcpPlugin.ts` 의 같은 이름 도구 + `services/memory.ts::auditMemory`). 순수 읽기다.
//! 약속은 [`super::tools`] 와 같다 — zod 가 받는 인자만 받고, DB 오류·JS 와 판정이 갈릴 수 있는 꼴은 `None`(→ TS).
//!
//! JS 와 맞춘 것:
//! - 길이는 UTF-16 단위(`value.length`)다. 비교 시각은 ms 로 자른 값(JS `Date`), 글자 시각은 `toISOString` 꼴이다.
//! - `[[링크]]` 정규식은 u 플래그가 없다 — `{1,255}` 가 UTF-16 단위를 센다. 손으로 읽는다([`js_links`]).
//!   `\s` 는 JS 공백 집합(U+FEFF 포함·U+0085 제외)으로 적었다.
//! - `#123` 참조(`(?<![\w#])#(\d{3,6})\b`)는 Rust regex 에 뒤보기가 없어 손으로 읽는다(`\w`·`\d`·`\b` 는 ASCII).
//! - journal 동률(같은 ms)은 [`slug_locale_cmp`](ICU 뿌리 순서 근사, `memory.set` 경고와 같은 것)로 가른다.
//! - `similarity` 는 `Math.round(x*100)/100` 의 JS 수 표기(정수면 소수점 없이)다.
use super::mem_body::{MAX_CORE, MAX_ITEMS, slug_locale_cmp};
use super::respond::text_result;
use crate::auth::Account;
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

/// `memory.ts` 상수들.
const STALE_DAYS: i64 = 30;
const NEVER_READ_GRACE_DAYS: i64 = 7;
const OLD_DAYS: i64 = 90;
const BODY_SIMILARITY: f64 = 0.5;
pub(super) const NAME_SIMILARITY: f64 = 0.6;
/// 요약이 이만큼 겹치면 비슷한 짝. 낱말이 [`DESC_MIN_TOKENS`] 보다 적은 요약은 우연히 겹쳐 견주지 않는다.
pub(super) const DESC_SIMILARITY: f64 = 0.5;
const DESC_MIN_TOKENS: usize = 4;
const LIST_CAP: usize = 30;
const LARGEST_CAP: usize = 10;
/// shared `MAX_JOURNAL_MEMORIES_PER_ACCOUNT - JOURNAL_EXPIRING_WINDOW`.
const JOURNAL_KEEP: usize = 60 - 5;
/// 상태 꼴·journal 을 「안 쓰임」으로 보는 날 수 — 정리 본문의 묶어 보관 단계가 읽는다.
const IDLE_STATE_DAYS: i64 = 60;
/// 러너 `RECALL_MAX_CHARS` — 자동으로 실을 때 이 길이에서 자른다.
const RECALL_MAX_CHARS: usize = 1500;
const DAY_MS: i64 = 86_400_000;

const ROWS_SQL: &str = "select slug, value, description, kind, read_count::bigint, recall_count::bigint, \
       (extract(epoch from date_trunc('milliseconds', last_read_at)) * 1000)::bigint, \
       to_char(last_read_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
       (extract(epoch from date_trunc('milliseconds', last_recalled_at)) * 1000)::bigint, \
       to_char(last_recalled_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
       (extract(epoch from date_trunc('milliseconds', created_at)) * 1000)::bigint, \
       (extract(epoch from date_trunc('milliseconds', updated_at)) * 1000)::bigint, \
       to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
       flagged_at is not null, flag_reason \
     from agent_memory where account_id = $1::uuid and archived_at is null order by slug";

/// 보관된 기억의 slug — 수(`items.archived`)와, 깨진 `[[링크]]` 가 보관된 기억을 가리키는지(`brokenLinks[].archived`)를 가른다.
/// 보관은 계정당 상한이 있어(`prune_archived`) 목록이 커지지 않는다.
const ARCHIVED_SQL: &str =
    "select slug from agent_memory where account_id = $1::uuid and archived_at is not null";

/// merge 기록(판 `reason = 'merge'`, `detail.from`) — (옮겨 간 옛 slug, 합친 곳 into). 오래된 것부터 — 같은 옛 slug 가
/// 여러 번 나오면 마지막 merge 가 이긴다. 깨진 `[[링크]]` 가 보관된 기억을 가리킬 때 살아 있는 후속(`movedTo`)을 찾는 데만 쓴다.
/// 본문 임베딩이 가까운 짝(새 기억 → 가장 가까운 기존 기억) — 같은 계정, 둘 다 살아 있음, 짝마다 최고값 하나.
const NEAR_SQL: &str = "select n.slug, n.nearest_slug, max(n.similarity) as sim from memory_new_nearest n \
     join agent_memory a on a.account_id = n.account_id and a.slug = n.slug and a.archived_at is null \
     join agent_memory b on b.account_id = n.account_id and b.slug = n.nearest_slug and b.archived_at is null \
     where n.account_id = $1::uuid and n.similarity >= $2 \
     group by n.slug, n.nearest_slug order by sim desc, n.slug limit $3";

const MOVED_SQL: &str = "select f, slug from agent_memory_revision r \
       cross join lateral jsonb_array_elements_text(case when jsonb_typeof(r.detail -> 'from') = 'array' \
         then r.detail -> 'from' else '[]'::jsonb end) f \
     where r.account_id = $1::uuid and r.reason = 'merge' order by r.replaced_at, r.id";

/// 후속을 따라가는 최대 걸음 — merge 가 여러 번 이어졌어도(a → b → c) 끝까지 가되 고리에 갇히지 않는다.
const MOVED_HOPS: usize = 8;

/// `[[:space:]]`·`[[=a=]]`·`[[.x.]]` — 정규식 꼴(POSIX 괄호 식)은 기억 링크가 아니다(분석 12-04: 깨진 링크 오탐).
fn is_bracket_class(target: &str) -> bool {
    let b = target.as_bytes();
    b.len() >= 3 && matches!(b[0], b':' | b'=' | b'.') && b[b.len() - 1] == b[0]
}

/// 깨진 링크 글자 `target` 의 살아 있는 후속 — `moved`(옛 → into)를 따라가 지금 있는 기억에 닿으면 그 slug.
/// 링크는 `mem/` 을 빼고 적을 수 있어 두 꼴을 다 본다. 닿지 못하면(보관만 했거나 후속도 보관됨) 없다.
fn moved_to(target: &str, moved: &HashMap<String, String>, live: &HashSet<&str>) -> Option<String> {
    let mut cur = moved
        .get(target)
        .or_else(|| moved.get(&format!("mem/{target}")))?;
    for _ in 0..MOVED_HOPS {
        if live.contains(cur.as_str()) {
            return Some(cur.clone());
        }
        cur = moved.get(cur)?;
    }
    None
}

type RawRow = (
    String,
    String,
    Option<String>,
    String,
    i64,
    i64,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    i64,
    String,
    bool,
    Option<String>,
);

/// 판정에 쓰는 한 행.
pub(crate) struct Row {
    pub slug: String,
    pub value: String,
    pub description: Option<String>,
    pub kind: String,
    /// 직접 연 횟수(`memory.get`).
    pub reads: i64,
    /// 러너가 자동으로 실은 횟수.
    pub recalls: i64,
    /// (ms, ISO) — 읽힘·recall 중 늦은 쪽(같으면 읽힘).
    pub last_used: Option<(i64, String)>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub updated_iso: String,
    pub flagged: bool,
    pub flag_reason: Option<String>,
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JS `String.prototype.trim` 이 지우는 글자.
fn js_ws(c: char) -> bool {
    matches!(
        c,
        '\t' | '\u{b}'
            | '\u{c}'
            | ' '
            | '\u{a0}'
            | '\u{feff}'
            | '\n'
            | '\r'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// JS `value.matchAll(/\[\[([^\]\s]{1,255})\]\]/g)`(u 플래그 없음)의 잡힌 글자들 — 길이는 UTF-16 단위로 센다.
/// 칸 밖 글자(`]`·공백)에서 멈춘 최대 길이가 1..=255 이고 바로 `]]` 가 오면 잡힌다. 255 에서 끊기면 다음 글자도 칸 안이라
/// 되돌아가도 `]]` 를 못 만나니 실패다. 실패하면 한 단위 뒤에서 다시 본다(시작은 언제나 ASCII `[`).
fn js_links(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] == b'[' && b[i + 1] == b'[' {
            let start = i + 2;
            let mut units = 0usize;
            let mut end = start;
            for c in s[start..].chars() {
                if c == ']' || js_ws(c) {
                    break;
                }
                units += c.len_utf16();
                end += c.len_utf8();
                if units > 255 {
                    break;
                }
            }
            if (1..=255).contains(&units) && s[end..].starts_with("]]") {
                out.push(&s[start..end]);
                i = end + 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn body_split_re() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"[^\p{L}\p{N}]+").expect("body re"))
}

/// TS `nameTokens`.
pub(super) fn name_tokens(slug: &str) -> HashSet<String> {
    let s = slug.strip_prefix("mem/").unwrap_or(slug);
    s.split(['/', '_', '-'])
        .filter(|t| utf16_len(t) > 1 && !t.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

/// TS `bodyTokens`.
pub(super) fn body_tokens(value: &str) -> HashSet<String> {
    body_split_re()
        .split(&value.to_lowercase())
        .filter(|t| utf16_len(t) > 1)
        .map(str::to_owned)
        .collect()
}

/// TS `refTokens` — `(?<![\w#])#(\d{3,6})\b`(ASCII). 숫자 줄이 3~6자이고 바로 뒤가 단어 글자가 아닐 때만 걸린다.
fn ref_tokens(value: &str) -> Vec<String> {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = value.as_bytes();
    let mut out: Vec<String> = vec![];
    for (i, &b) in bytes.iter().enumerate() {
        if b != b'#' {
            continue;
        }
        if i > 0 && (word(bytes[i - 1]) || bytes[i - 1] == b'#') {
            continue;
        }
        let n = bytes[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if !(3..=6).contains(&n) {
            continue;
        }
        if bytes.get(i + 1 + n).is_some_and(|&c| word(c)) {
            continue;
        }
        let r = value[i..=i + n].to_owned();
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

pub(super) fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.iter().filter(|x| b.contains(*x)).count();
    #[allow(clippy::cast_precision_loss)]
    {
        inter as f64 / (a.len() + b.len() - inter) as f64
    }
}

/// 요약 낱말(너무 짧으면 빈 집합 — [`jaccard`] 가 0 을 낸다).
pub(super) fn desc_tokens(d: Option<&str>) -> HashSet<String> {
    let t = body_tokens(d.unwrap_or(""));
    if t.len() < DESC_MIN_TOKENS {
        return HashSet::new();
    }
    t
}

/// JS 수 표기(정수면 소수점 없이).
fn js_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation)]
        return format!("{}", x as i64);
    }
    Value::from(x).to_string()
}

fn s(v: &str) -> String {
    Value::from(v).to_string()
}

fn arr<T>(items: &[T], f: impl Fn(&T) -> String) -> String {
    format!("[{}]", items.iter().map(f).collect::<Vec<_>>().join(","))
}

/// `patterns: z.array(z.string().min(3).max(100)).max(20).optional()` — 모양 밖이면 `None`.
fn parse_patterns(args: &Value) -> Option<Vec<String>> {
    let o = args.as_object()?;
    match o.get("patterns") {
        None => Some(vec![]),
        Some(v) => {
            let a = v.as_array()?;
            if a.len() > 20 {
                return None;
            }
            a.iter()
                .map(|x| {
                    let p = x.as_str()?;
                    (3..=100).contains(&utf16_len(p)).then(|| p.to_owned())
                })
                .collect()
        }
    }
}

/// TS `auditMemory`(cap 30) 의 답 글자(시험용 — 늘 `Some`).
#[cfg(test)]
pub(crate) fn audit_text(
    rows: &[Row],
    archived: &[String],
    patterns: &[String],
    now_ms: i64,
) -> Option<String> {
    Some(audit_text_capped(
        rows, archived, patterns, now_ms, LIST_CAP,
    ))
}

/// merge 기록 없이 목록 상한만 준다(시험용).
#[cfg(test)]
pub(crate) fn audit_text_capped(
    rows: &[Row],
    archived: &[String],
    patterns: &[String],
    now_ms: i64,
    cap: usize,
) -> String {
    audit_text_moved(rows, archived, &HashMap::new(), patterns, now_ms, cap)
}

/// 목록 상한(사람 화면 REST 는 TS `AUDIT_HUMAN_LIST_CAP`)과 merge 기록(옛 slug → into)을 준다 — 깨진 링크에 `movedTo` 가 붙는다.
pub(crate) fn audit_text_moved(
    rows: &[Row],
    archived: &[String],
    moved: &HashMap<String, String>,
    patterns: &[String],
    now_ms: i64,
    cap: usize,
) -> String {
    let slugs: HashSet<&str> = rows.iter().map(|r| r.slug.as_str()).collect();
    let archived_slugs: HashSet<&str> = archived.iter().map(String::as_str).collect();
    let core = rows.iter().find(|r| r.slug == "core");
    let lowered: Vec<(String, String)> = patterns
        .iter()
        .map(|p| p.trim_matches(js_ws))
        .filter(|p| utf16_len(p) >= 3)
        .map(|p| (p.to_owned(), p.to_lowercase()))
        .collect();

    let mut never_read: Vec<String> = vec![];
    let mut stale: Vec<(String, String)> = vec![];
    // (기억, 링크 글자, 가리킨 기억이 보관돼 있나, merge 기록이 가리킨 살아 있는 후속) — 보관이면 merge·archive 뒤 링크를
    // 안 고친 것이라 살아 있는 후속으로 고친다.
    let mut broken: Vec<(String, String, bool, Option<String>)> = vec![];
    let mut outdated: Vec<(String, String)> = vec![];
    let mut undescribed: Vec<String> = vec![];
    let mut flagged: Vec<(String, Option<String>)> = vec![];
    let mut old: Vec<(String, String)> = vec![];
    let mut idle_state: Vec<String> = vec![];
    for r in rows {
        // 고친 것도 쓴 것이다 — 마지막으로 읽히거나 실리거나 고친 때부터 센다.
        let touched = r
            .last_used
            .as_ref()
            .map_or(r.updated_ms, |(ms, _)| (*ms).max(r.updated_ms));
        if r.slug != "core"
            && (r.kind == "journal" || crate::core::mem_search::is_thread_state_slug(&r.slug))
            && now_ms - touched > IDLE_STATE_DAYS * DAY_MS
        {
            idle_state.push(r.slug.clone());
        }
        let judged = r.slug != "core" && r.kind != "journal";
        if r.flagged {
            flagged.push((r.slug.clone(), r.flag_reason.clone()));
        }
        if judged
            && r.reads == 0
            && r.recalls == 0
            && now_ms - r.created_ms > NEVER_READ_GRACE_DAYS * DAY_MS
        {
            never_read.push(r.slug.clone());
        }
        if judged
            && r.description
                .as_deref()
                .is_none_or(|d| d.trim_matches(js_ws).is_empty())
        {
            undescribed.push(r.slug.clone());
        }
        if let Some((ms, iso)) = &r.last_used
            && judged
            && now_ms - ms > STALE_DAYS * DAY_MS
        {
            stale.push((r.slug.clone(), iso.clone()));
        }
        if judged && now_ms - r.updated_ms > OLD_DAYS * DAY_MS {
            old.push((r.slug.clone(), r.updated_iso.clone()));
        }
        let mut seen: HashSet<&str> = HashSet::new();
        for target in js_links(&r.value) {
            let exists = slugs.contains(target) || slugs.contains(format!("mem/{target}").as_str());
            if !exists && !is_bracket_class(target) && seen.insert(target) {
                let in_archive = archived_slugs.contains(target)
                    || archived_slugs.contains(format!("mem/{target}").as_str());
                let next = in_archive
                    .then(|| moved_to(target, moved, &slugs))
                    .flatten();
                broken.push((r.slug.clone(), target.to_owned(), in_archive, next));
            }
        }
        let body = r.value.to_lowercase();
        for (raw, low) in &lowered {
            if body.contains(low.as_str()) {
                outdated.push((r.slug.clone(), raw.clone()));
            }
        }
    }

    let judged: Vec<&Row> = rows
        .iter()
        .filter(|r| r.slug != "core" && r.kind != "journal")
        .collect();
    let named: Vec<HashSet<String>> = judged.iter().map(|r| name_tokens(&r.slug)).collect();
    let bodies: Vec<HashSet<String>> = judged.iter().map(|r| body_tokens(&r.value)).collect();
    let descs: Vec<HashSet<String>> = judged
        .iter()
        .map(|r| desc_tokens(r.description.as_deref().filter(|_| !r.flagged)))
        .collect();
    let mut similar: Vec<(String, String)> = vec![];
    let mut similar_body: Vec<(String, String, f64)> = vec![];
    for i in 0..judged.len() {
        for j in i + 1..judged.len() {
            if jaccard(&named[i], &named[j]) >= NAME_SIMILARITY
                || jaccard(&descs[i], &descs[j]) >= DESC_SIMILARITY
            {
                similar.push((judged[i].slug.clone(), judged[j].slug.clone()));
            }
            let sim = jaccard(&bodies[i], &bodies[j]);
            if sim >= BODY_SIMILARITY {
                similar_body.push((
                    judged[i].slug.clone(),
                    judged[j].slug.clone(),
                    (sim * 100.0).round() / 100.0,
                ));
            }
        }
    }
    // JS sort 는 안정 정렬이다 — Rust sort_by 도.
    similar_body.sort_by(|a, b| b.2.total_cmp(&a.2));

    let mut by_ref: Vec<(String, Vec<String>)> = vec![];
    let mut idx: HashMap<String, usize> = HashMap::new();
    for r in &judged {
        for t in ref_tokens(&r.value) {
            if let Some(&k) = idx.get(&t) {
                by_ref[k].1.push(r.slug.clone());
            } else {
                idx.insert(t.clone(), by_ref.len());
                by_ref.push((t, vec![r.slug.clone()]));
            }
        }
    }
    let mut shared: Vec<(String, Vec<String>)> =
        by_ref.into_iter().filter(|(_, s)| s.len() >= 3).collect();
    // `#숫자` 만 나오므로 localeCompare 는 바이트 순서와 같다.
    shared.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));

    let mut largest: Vec<(String, usize)> = judged
        .iter()
        .map(|r| (r.slug.clone(), utf16_len(&r.value)))
        .collect();
    largest.sort_by_key(|x| std::cmp::Reverse(x.1));
    largest.truncate(LARGEST_CAP);

    let mut journals: Vec<(&str, i64)> = rows
        .iter()
        .filter(|r| r.kind == "journal")
        .map(|r| (r.slug.as_str(), r.updated_ms))
        .collect();
    let expiring: Vec<&str> = if journals.len() <= JOURNAL_KEEP {
        vec![]
    } else {
        journals.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| slug_locale_cmp(a.0, b.0)));
        journals
            .into_iter()
            .skip(JOURNAL_KEEP)
            .map(|j| j.0)
            .rev()
            .collect()
    };

    // 쓰임을 두 길로 나눈다: 직접 연 것(reads)과 자동으로 실린 것(recalls). 만든 지 7일 안 된 것은 판정하지 않는다.
    // 상태 꼴 이름은 recall 이 원래 거르므로 「안 실림」에 넣지 않는다.
    let aged = |r: &Row| now_ms - r.created_ms > NEVER_READ_GRACE_DAYS * DAY_MS;
    let pick = |f: &dyn Fn(&Row) -> bool| -> Vec<String> {
        judged
            .iter()
            .filter(|r| f(r))
            .map(|r| r.slug.clone())
            .collect()
    };
    let mut never_recalled = pick(&|r| {
        r.recalls == 0 && aged(r) && !crate::core::mem_search::is_thread_state_slug(&r.slug)
    });
    let mut recalled_clipped =
        pick(&|r| r.recalls > 0 && r.reads == 0 && utf16_len(&r.value) > RECALL_MAX_CHARS);
    let mut unused = never_read.clone();
    let counts = format!(
        "{{\"judged\":{},\"neverRecalled\":{},\"recalledClipped\":{},\"unused\":{}}}",
        judged.len(),
        never_recalled.len(),
        recalled_clipped.len(),
        unused.len()
    );

    let truncated = [
        never_read.len(),
        stale.len(),
        broken.len(),
        similar.len(),
        outdated.len(),
        undescribed.len(),
        flagged.len(),
        similar_body.len(),
        shared.len(),
        old.len(),
        idle_state.len(),
        never_recalled.len(),
        recalled_clipped.len(),
    ]
    .iter()
    .any(|&n| n > cap);
    never_read.truncate(cap);
    stale.truncate(cap);
    broken.truncate(cap);
    similar.truncate(cap);
    outdated.truncate(cap);
    undescribed.truncate(cap);
    flagged.truncate(cap);
    similar_body.truncate(cap);
    shared.truncate(cap);
    old.truncate(cap);
    idle_state.truncate(cap);
    never_recalled.truncate(cap);
    recalled_clipped.truncate(cap);
    unused.truncate(cap);

    let core_text = core.map_or_else(
        || "null".to_owned(),
        |c| {
            format!(
                "{{\"length\":{},\"limit\":{MAX_CORE}}}",
                utf16_len(&c.value)
            )
        },
    );
    let mut out = String::with_capacity(4096);
    out.push_str(&format!("{{\"total\":{},\"core\":{core_text}", rows.len()));
    out.push_str(&format!(",\"neverRead\":{}", arr(&never_read, |x| s(x))));
    out.push_str(&format!(
        ",\"stale\":{}",
        arr(&stale, |(a, b)| format!(
            "{{\"slug\":{},\"lastReadAt\":{}}}",
            s(a),
            s(b)
        ))
    ));
    out.push_str(&format!(
        ",\"brokenLinks\":{}",
        arr(&broken, |(a, b, c, d)| format!(
            "{{\"slug\":{},\"target\":{},\"archived\":{c}{}}}",
            s(a),
            s(b),
            d.as_ref()
                .map_or_else(String::new, |d| format!(",\"movedTo\":{}", s(d)))
        ))
    ));
    out.push_str(&format!(
        ",\"similar\":{}",
        arr(&similar, |(a, b)| format!("[{},{}]", s(a), s(b)))
    ));
    out.push_str(&format!(
        ",\"outdated\":{}",
        arr(&outdated, |(a, b)| format!(
            "{{\"slug\":{},\"pattern\":{}}}",
            s(a),
            s(b)
        ))
    ));
    out.push_str(&format!(",\"undescribed\":{}", arr(&undescribed, |x| s(x))));
    out.push_str(&format!(
        ",\"flagged\":{}",
        arr(&flagged, |(a, b)| format!(
            "{{\"slug\":{},\"reason\":{}}}",
            s(a),
            b.as_deref().map_or_else(|| "null".to_owned(), s)
        ))
    ));
    out.push_str(&format!(",\"truncated\":{truncated}"));
    out.push_str(&format!(
        ",\"items\":{{\"active\":{},\"limit\":{MAX_ITEMS},\"archived\":{}}}",
        rows.len(),
        archived.len()
    ));
    out.push_str(&format!(
        ",\"expiringJournal\":{}",
        arr(&expiring, |x| s(x))
    ));
    out.push_str(&format!(
        ",\"similarBody\":{}",
        arr(&similar_body, |(a, b, x)| format!(
            "{{\"pair\":[{},{}],\"similarity\":{}}}",
            s(a),
            s(b),
            js_num(*x)
        ))
    ));
    out.push_str(&format!(
        ",\"sharedRefs\":{}",
        arr(&shared, |(r, sl)| format!(
            "{{\"ref\":{},\"slugs\":{}}}",
            s(r),
            arr(sl, |x| s(x))
        ))
    ));
    out.push_str(&format!(
        ",\"old\":{}",
        arr(&old, |(a, b)| format!(
            "{{\"slug\":{},\"updatedAt\":{}}}",
            s(a),
            s(b)
        ))
    ));
    out.push_str(&format!(
        ",\"largest\":{}",
        arr(&largest, |(a, n)| format!(
            "{{\"slug\":{},\"chars\":{n}}}",
            s(a)
        ))
    ));
    out.push_str(&format!(",\"idleState\":{}", arr(&idle_state, |x| s(x))));
    out.push_str(&format!(",\"usageCounts\":{counts}"));
    out.push_str(&format!(
        ",\"neverRecalled\":{}",
        arr(&never_recalled, |x| s(x))
    ));
    out.push_str(&format!(
        ",\"recalledClipped\":{}",
        arr(&recalled_clipped, |x| s(x))
    ));
    out.push_str(&format!(",\"unused\":{}", arr(&unused, |x| s(x))));
    // 항목 수 상한(200)이 있어 자르지 않는다.
    out.push_str(&format!(
        ",\"usage\":{}}}",
        arr(&judged, |r| format!(
            "{{\"slug\":{},\"reads\":{},\"recalls\":{}}}",
            s(&r.slug),
            r.reads,
            r.recalls
        ))
    ));
    out
}

fn into_row(r: RawRow) -> Row {
    let (
        slug,
        value,
        description,
        kind,
        reads,
        recalls,
        rd_ms,
        rd_iso,
        rc_ms,
        rc_iso,
        created_ms,
        updated_ms,
        updated_iso,
        flagged,
        flag_reason,
    ) = r;
    let read = rd_ms.zip(rd_iso);
    let recall = rc_ms.zip(rc_iso);
    // TS: [last_read_at, last_recalled_at] 를 줄여 늦은 쪽 — 같으면 앞(읽힘)이 남는다.
    let last_used = match (read, recall) {
        (Some(a), Some(b)) => Some(if b.0 > a.0 { b } else { a }),
        (a, b) => a.or(b),
    };
    Row {
        slug,
        value,
        description,
        kind,
        reads,
        recalls,
        last_used,
        created_ms,
        updated_ms,
        updated_iso,
        flagged,
        flag_reason,
    }
}

pub(super) async fn answer(pool: &PgPool, me: &Account, args: &Value) -> Option<String> {
    let patterns = parse_patterns(args)?;
    audit_for(pool, &me.id, &patterns, LIST_CAP)
        .await
        .ok()
        .map(|t| text_result(&t))
}

/// 한 계정의 정리 후보(TS `auditMemory(pool, id, patterns, { cap })`) 의 JSON 글자. 판정은 늘 Rust 가 한다(`[[링크]]` 도 UTF-16 단위로 센다).
pub async fn audit_for(
    pool: &PgPool,
    account_id: &str,
    patterns: &[String],
    cap: usize,
) -> Result<String, sqlx::Error> {
    let raw: Vec<RawRow> = sqlx::query_as(ROWS_SQL)
        .bind(account_id)
        .fetch_all(pool)
        .await?;
    let archived: Vec<String> = sqlx::query_scalar(ARCHIVED_SQL)
        .bind(account_id)
        .fetch_all(pool)
        .await?;
    let moved: HashMap<String, String> = sqlx::query_as::<_, (String, String)>(MOVED_SQL)
        .bind(account_id)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
    let rows: Vec<Row> = raw.into_iter().map(into_row).collect();
    #[allow(clippy::cast_possible_truncation)]
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let mut text = audit_text_moved(&rows, &archived, &moved, patterns, now_ms, cap);
    // 본문 임베딩이 가까운 짝 — 검수 표(228)에서. 표·권한이 없으면(pgvector 없는 테넌트 등) 빈 목록이다.
    let near: Vec<(String, String, f32)> = sqlx::query_as(NEAR_SQL)
        .bind(account_id)
        .bind(crate::loops::memory_daily::NEAR_SIMILARITY)
        .bind(i64::try_from(cap).unwrap_or(i64::MAX))
        .fetch_all(pool)
        .await
        .unwrap_or_default();
    text.pop(); // 닫는 `}`
    text.push_str(&format!(
        ",\"nearDuplicates\":{}}}",
        arr(&near, |(a, b, x)| format!(
            "{{\"pair\":[{},{}],\"similarity\":{}}}",
            s(a),
            s(b),
            js_num((f64::from(*x) * 100.0).round() / 100.0)
        ))
    ));
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn row(slug: &str, value: &str) -> Row {
        Row {
            slug: slug.into(),
            value: value.into(),
            description: Some("d".into()),
            kind: "topic".into(),
            reads: 1,
            recalls: 1,
            last_used: Some((NOW, "x".into())),
            created_ms: NOW,
            updated_ms: NOW,
            updated_iso: "u".into(),
            flagged: false,
            flag_reason: None,
        }
    }

    fn audit(rows: &[Row], patterns: &[&str]) -> Value {
        let p: Vec<String> = patterns.iter().map(|s| (*s).to_owned()).collect();
        serde_json::from_str(&audit_text(rows, &[], &p, NOW).unwrap()).unwrap()
    }

    #[test]
    fn refs_follow_js_regex() {
        assert_eq!(ref_tokens("PR #123 and #4567."), vec!["#123", "#4567"]);
        // 앞이 단어 글자·#, 숫자 2자·7자, 뒤가 단어 글자면 안 걸린다.
        assert!(ref_tokens("a#123 ##123 #12 #1234567 #123a #123_").is_empty());
        // 한글은 \w 가 아니다.
        assert_eq!(ref_tokens("가#123가"), vec!["#123"]);
        assert_eq!(ref_tokens("#123 #123"), vec!["#123"]);
        assert_eq!(ref_tokens("#123456"), vec!["#123456"]);
    }

    #[test]
    fn tokens_follow_js() {
        let n = name_tokens("mem/pr/2347-a2a_x");
        assert!(n.contains("pr") && n.contains("a2a") && !n.contains("2347") && !n.contains("x"));
        let b = body_tokens("Hello, 세계! a ä1 x_y");
        for t in ["hello", "세계", "ä1"] {
            assert!(b.contains(t), "{t}");
        }
        assert!(!b.contains("a") && !b.contains("x"));
        assert_eq!(js_num(1.0), "1");
        assert_eq!(js_num(0.67), "0.67");
        assert_eq!(js_num(0.5), "0.5");
    }

    #[test]
    fn key_order_and_lists() {
        let mut core = row("core", "abc");
        core.kind = "topic".into();
        let mut a = row(
            "mem/x/alpha-beta",
            "see [[mem/nope]] and [[x/alpha-beta]] [[mem/nope]] #123",
        );
        a.description = Some(" \u{feff}".into());
        a.reads = 0;
        a.recalls = 0;
        a.created_ms = NOW - 8 * DAY_MS;
        a.last_used = None;
        let mut b = row("mem/y/alpha-beta", "#123 OldName here");
        b.last_used = Some((NOW - 31 * DAY_MS, "2026-01-01T00:00:00.000Z".into()));
        b.updated_ms = NOW - 91 * DAY_MS;
        b.updated_iso = "2025-01-01T00:00:00.000Z".into();
        b.flagged = true;
        let c = row("mem/z", "#123 tail");
        let v = audit(&[core, a, b, c], &["  oldname "]);
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        // serde_json 은 키를 정렬할 수 있으니 글자로도 본다.
        let text = audit_text(&[row("core", "x")], &[], &[], NOW).unwrap();
        assert!(text.starts_with("{\"total\":1,\"core\":{\"length\":1,\"limit\":3000},\"neverRead\":[],\"stale\":[],\"brokenLinks\":[],\"similar\":[],\"outdated\":[],\"undescribed\":[],\"flagged\":[],\"truncated\":false,\"items\":{\"active\":1,\"limit\":200,\"archived\":0},\"expiringJournal\":[],\"similarBody\":[],\"sharedRefs\":[],\"old\":[],\"largest\":[],\"idleState\":[],\"usageCounts\":{\"judged\":0,\"neverRecalled\":0,\"recalledClipped\":0,\"unused\":0},\"neverRecalled\":[],\"recalledClipped\":[],\"unused\":[],\"usage\":[]}"));
        assert_eq!(keys.len(), 22);
        assert_eq!(v["neverRead"], serde_json::json!(["mem/x/alpha-beta"]));
        assert_eq!(v["undescribed"], serde_json::json!(["mem/x/alpha-beta"]));
        assert_eq!(
            v["brokenLinks"],
            serde_json::json!([{ "slug": "mem/x/alpha-beta", "target": "mem/nope", "archived": false }])
        );
        assert_eq!(v["stale"][0]["slug"], "mem/y/alpha-beta");
        assert_eq!(v["old"][0]["updatedAt"], "2025-01-01T00:00:00.000Z");
        assert_eq!(
            v["flagged"],
            serde_json::json!([{ "slug": "mem/y/alpha-beta", "reason": null }])
        );
        assert_eq!(
            v["outdated"],
            serde_json::json!([{ "slug": "mem/y/alpha-beta", "pattern": "oldname" }])
        );
        assert_eq!(
            v["similar"],
            serde_json::json!([["mem/x/alpha-beta", "mem/y/alpha-beta"]])
        );
        assert_eq!(
            v["sharedRefs"],
            serde_json::json!([{ "ref": "#123", "slugs": ["mem/x/alpha-beta", "mem/y/alpha-beta", "mem/z"] }])
        );
        assert_eq!(v["largest"][0]["slug"], "mem/x/alpha-beta");
    }

    #[test]
    fn broken_link_to_merged_target_carries_live_successor() {
        // 보관된 대상이 merge 로 옮겨 갔으면 살아 있는 후속(`movedTo`)을 준다 — 이어진 merge(a → b → c)도 따라간다.
        // 보관만 했거나 후속도 보관됐으면(살아 있는 곳에 못 닿으면) 붙이지 않는다. 고리에 갇히지 않는다.
        let archived: Vec<String> = [
            "mem/old",
            "mem/mid",
            "mem/solo",
            "mem/loop1",
            "mem/loop2",
            "mem/dead",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let moved: HashMap<String, String> = [
            ("mem/old", "mem/mid"),
            ("mem/mid", "mem/new"),
            ("mem/loop1", "mem/loop2"),
            ("mem/loop2", "mem/loop1"),
            ("mem/dead", "mem/mid-gone"),
        ]
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect();
        let rows = [
            row(
                "mem/a",
                "[[old]] [[mem/solo]] [[mem/loop1]] [[mem/dead]] [[mem/never]]",
            ),
            row("mem/new", "x"),
        ];
        let v: Value = serde_json::from_str(&audit_text_moved(
            &rows,
            &archived,
            &moved,
            &[],
            NOW,
            LIST_CAP,
        ))
        .unwrap();
        assert_eq!(
            v["brokenLinks"],
            serde_json::json!([
                { "slug": "mem/a", "target": "old", "archived": true, "movedTo": "mem/new" },
                { "slug": "mem/a", "target": "mem/solo", "archived": true },
                { "slug": "mem/a", "target": "mem/loop1", "archived": true },
                { "slug": "mem/a", "target": "mem/dead", "archived": true },
                { "slug": "mem/a", "target": "mem/never", "archived": false },
            ])
        );
    }

    #[test]
    fn regex_bracket_classes_are_not_links() {
        // `[[:space:]]` 같은 정규식 꼴은 기억 링크가 아니다 — 깨진 링크로 세지 않는다.
        let v = audit(
            &[row(
                "mem/a",
                "grep '[[:space:]]' [[=e=]] [[.hyphen.]] [[:x]] [[mem/nope]]",
            )],
            &[],
        );
        assert_eq!(
            v["brokenLinks"],
            serde_json::json!([
                { "slug": "mem/a", "target": ":x", "archived": false },
                { "slug": "mem/a", "target": "mem/nope", "archived": false },
            ])
        );
        assert!(
            is_bracket_class(":alpha:") && !is_bracket_class("::") && !is_bracket_class("mem/a")
        );
    }

    #[test]
    fn broken_link_says_whether_target_is_archived() {
        // 보관된 기억을 가리키는 링크(merge·archive 뒤 안 고친 것)와 아예 없는 기억을 가리키는 링크를 가른다.
        // `mem/` 을 뺀 링크도 보관된 `mem/…` 를 찾는다. 보관 수(`items.archived`)는 그 목록의 길이다.
        let archived = vec!["mem/old".to_owned(), "mem/gone/short".to_owned()];
        let text = audit_text(
            &[
                row(
                    "mem/a",
                    "[[mem/old]] [[gone/short]] [[mem/never]] [[mem/b]]",
                ),
                row("mem/b", "x"),
            ],
            &archived,
            &[],
            NOW,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["brokenLinks"],
            serde_json::json!([
                { "slug": "mem/a", "target": "mem/old", "archived": true },
                { "slug": "mem/a", "target": "gone/short", "archived": true },
                { "slug": "mem/a", "target": "mem/never", "archived": false },
            ])
        );
        assert_eq!(v["items"]["archived"], 2);
    }

    #[test]
    fn astral_link_counts_utf16_and_caps_truncate() {
        assert!(audit_text(&[row("mem/a", "[[😀]]")], &[], &[], NOW).is_some());
        // UTF-16 단위로 센다 — 😀 128개(256 단위)는 잡히지 않고 127개(254 단위)는 잡힌다.
        assert!(js_links(&format!("[[{}]]", "😀".repeat(128))).is_empty());
        assert_eq!(js_links(&format!("[[{}]]", "😀".repeat(127))).len(), 1);
        assert_eq!(js_links(&format!("[[{}]]", "a".repeat(255))).len(), 1);
        assert!(js_links(&format!("[[{}]]", "a".repeat(256))).is_empty());
        assert_eq!(js_links("[[[a]] [[b c]] [[]] [[d]]"), vec!["[a", "d"]);
        assert!(audit_text(&[row("mem/a", "😀 no links")], &[], &[], NOW).is_some());
        let many: Vec<Row> = (0..31)
            .map(|i| {
                let mut r = row(&format!("mem/n{i:02}"), "v");
                r.description = None;
                r
            })
            .collect();
        let v = audit(&many, &[]);
        assert_eq!(v["truncated"], true);
        assert_eq!(v["undescribed"].as_array().unwrap().len(), 30);
        assert_eq!(v["largest"].as_array().unwrap().len(), 10);
    }

    #[test]
    fn idle_state_lists_old_state_and_journal_only() {
        let aged = |slug: &str, kind: &str, days: i64| {
            let mut r = row(slug, "v");
            r.kind = kind.into();
            r.last_used = None;
            r.updated_ms = NOW - days * DAY_MS;
            r
        };
        let mut used = aged("mem/review-used", "topic", 90);
        used.last_used = Some((NOW - DAY_MS, "x".into()));
        let v = audit(
            &[
                aged("mem/delegation-x", "topic", 61),
                aged("mem/j", "journal", 61),
                aged("mem/review-new", "topic", 60),
                aged("mem/plain", "topic", 200),
                used,
            ],
            &[],
        );
        assert_eq!(
            v["idleState"],
            serde_json::json!(["mem/delegation-x", "mem/j"])
        );
    }

    #[test]
    fn usage_splits_reads_and_recalls() {
        let mk = |slug: &str, reads, recalls, len: usize, days: i64| {
            let mut r = row(slug, &"가".repeat(len));
            r.reads = reads;
            r.recalls = recalls;
            r.created_ms = NOW - days * DAY_MS;
            r
        };
        let mut journal = mk("mem/j", 0, 0, 10, 30);
        journal.kind = "journal".into();
        let v = audit(
            &[
                mk("mem/opened", 3, 0, 10, 30),
                mk("mem/clipped", 0, 2, 1501, 1),
                mk("mem/fits", 0, 2, 1500, 30),
                mk("mem/clipped-opened", 1, 2, 1501, 30),
                mk("mem/none", 0, 0, 10, 30),
                mk("mem/fresh", 0, 0, 10, 7),
                mk("mem/review-1", 0, 0, 10, 30),
                journal,
            ],
            &[],
        );
        assert_eq!(
            v["neverRecalled"],
            serde_json::json!(["mem/opened", "mem/none"])
        );
        assert_eq!(v["recalledClipped"], serde_json::json!(["mem/clipped"]));
        assert_eq!(v["unused"], serde_json::json!(["mem/none", "mem/review-1"]));
        assert_eq!(v["neverRead"], v["unused"]);
        assert_eq!(
            v["usageCounts"],
            serde_json::json!({ "judged": 7, "neverRecalled": 2, "recalledClipped": 1, "unused": 2 })
        );
        assert_eq!(v["usage"].as_array().unwrap().len(), 7);
        assert_eq!(
            v["usage"][0],
            serde_json::json!({ "slug": "mem/opened", "reads": 3, "recalls": 0 })
        );
    }

    #[test]
    fn similar_compares_summaries_too() {
        let mk = |slug: &str, d: &str| {
            let mut r = row(slug, slug);
            r.description = Some(d.into());
            r
        };
        let a = mk("mem/aa", "배포 되돌리기 절차 순서 정리");
        let b = mk("mem/bb", "배포 되돌리기 절차 순서 메모");
        let short_a = mk("mem/cc", "짧은 요약");
        let short_b = mk("mem/dd", "짧은 요약");
        let v = audit(&[a, b, short_a, short_b], &[]);
        assert_eq!(v["similar"], serde_json::json!([["mem/aa", "mem/bb"]]));
        // 걸린 판의 요약은 견주지 않는다.
        let mut f = mk("mem/ee", "배포 되돌리기 절차 순서 정리");
        f.flagged = true;
        let v = audit(&[mk("mem/aa", "배포 되돌리기 절차 순서 정리"), f], &[]);
        assert_eq!(v["similar"], serde_json::json!([]));
    }

    #[test]
    fn expiring_journals_oldest_first() {
        let rows: Vec<Row> = (0..57)
            .map(|i| {
                let mut r = row(&format!("mem/j{i:02}"), "v");
                r.kind = "journal".into();
                r.updated_ms = NOW - i64::from(i) * 1000;
                r
            })
            .collect();
        let v = audit(&rows, &[]);
        assert_eq!(
            v["expiringJournal"],
            serde_json::json!(["mem/j56", "mem/j55"])
        );
    }

    #[test]
    fn patterns_follow_zod() {
        assert_eq!(parse_patterns(&serde_json::json!({})), Some(vec![]));
        assert!(parse_patterns(&Value::Null).is_none());
        assert!(parse_patterns(&serde_json::json!({ "patterns": ["ab"] })).is_none());
        assert!(parse_patterns(&serde_json::json!({ "patterns": null })).is_none());
        assert!(parse_patterns(&serde_json::json!({ "patterns": vec!["abc"; 21] })).is_none());
        assert_eq!(
            parse_patterns(&serde_json::json!({ "patterns": ["abc"], "x": 1 })),
            Some(vec!["abc".into()])
        );
    }

    /// 상수·문장·답 모양을 TS 원본과 맞춘다 — TS 가 바꾸면 여기서 깨진다.
    #[test]
    fn follows_ts_source() {
        let shared = include_str!("../../../../../packages/shared/src/index.ts");
        assert!(shared.contains("export const MAX_JOURNAL_MEMORIES_PER_ACCOUNT = 60;"));
        assert!(shared.contains("export const JOURNAL_EXPIRING_WINDOW = 5;"));
    }

    #[test]
    fn human_cap_keeps_more_than_agent_cap() {
        let rows: Vec<Row> = (0..31)
            .map(|i| Row {
                description: None,
                ..row(&format!("mem/n{i:02}"), "x")
            })
            .collect();
        let agent: Value =
            serde_json::from_str(&audit_text_capped(&rows, &[], &[], NOW, LIST_CAP)).unwrap();
        assert_eq!(agent["undescribed"].as_array().unwrap().len(), 30);
        assert_eq!(agent["truncated"], true);
        let human: Value =
            serde_json::from_str(&audit_text_capped(&rows, &[], &[], NOW, 200)).unwrap();
        assert_eq!(human["undescribed"].as_array().unwrap().len(), 31);
        assert_eq!(human["truncated"], false);
    }
}
