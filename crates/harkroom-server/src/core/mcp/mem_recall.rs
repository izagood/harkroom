//! C4b B1c — `memory.search`(TS `mcpPlugin.ts` 의 같은 이름 도구 + `services/memory.ts` `searchMemory`). 낱말 뽑기·순위는
//! [`crate::core::mem_search`](TS 골든 대조)에 있고, 여기는 인자 판정·문장·답 글자다. 약속은 [`super::mem_writes`] 와 같다 —
//! zod 모양 밖이면 `None`(TS), 쓰기 전 DB 오류도 `None`, recall 셈(`recordTop`, 쓰기)을 시작한 뒤의 오류는 고정 문장 `internal`.
use super::mem_writes::internal;
use super::respond::text_result;
use crate::auth::Account;
use crate::core::mem_hybrid::{self, Hybrid, Scope, fuse};
use crate::core::mem_search::{
    Candidate, RecallHit, excluded_names_from, is_thread_state_slug, like_pattern, rank_recall,
    recall_terms, search_terms,
};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 선택 정수(`z.number().int().min(lo).max(hi).optional()`). 없음 `Some(None)`, 모양 밖 `None`.
#[allow(clippy::option_option)]
fn opt_int(args: &Value, key: &str, lo: i64, hi: i64) -> Option<Option<i64>> {
    match args.get(key) {
        None => Some(None),
        Some(v) => {
            let n = v.as_f64()?;
            if n.fract() != 0.0 || n < lo as f64 || n > hi as f64 {
                return None;
            }
            #[allow(clippy::cast_possible_truncation)]
            Some(Some(n as i64))
        }
    }
}

#[allow(clippy::option_option)]
fn opt_bool(args: &Value, key: &str) -> Option<Option<bool>> {
    match args.get(key) {
        None => Some(None),
        Some(v) => Some(Some(v.as_bool()?)),
    }
}

/// 선택 문자열(UTF-16 길이 lo..=hi).
#[allow(clippy::option_option)]
fn opt_str<'a>(args: &'a Value, key: &str, lo: usize, hi: usize) -> Option<Option<&'a str>> {
    match args.get(key) {
        None => Some(None),
        Some(v) => {
            let s = v.as_str()?;
            (lo..=hi).contains(&utf16_len(s)).then_some(Some(s))
        }
    }
}

struct Args<'a> {
    query: &'a str,
    limit: i64,
    include_value: bool,
    recall: bool,
    exclude: Vec<&'a str>,
    record_top: i64,
    focus: Option<&'a str>,
    include_archived: bool,
}

fn parse(args: &Value) -> Option<Args<'_>> {
    let query = opt_str(args, "query", 1, 2000)??;
    let limit = opt_int(args, "limit", 1, 20)?.unwrap_or(5);
    let include_value = opt_bool(args, "includeValue")?.unwrap_or(false);
    let recall = opt_bool(args, "recall")?.unwrap_or(false);
    let exclude = match args.get("exclude") {
        None => vec![],
        Some(v) => {
            let a = v.as_array()?;
            if a.len() > 200 {
                return None;
            }
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                let s = x.as_str()?;
                if utf16_len(s) > 300 {
                    return None;
                }
                out.push(s);
            }
            out
        }
    };
    let record_top = opt_int(args, "recordTop", 0, 5)?.unwrap_or(0);
    let focus = opt_str(args, "focus", 0, 2000)?;
    let include_archived = opt_bool(args, "includeArchived")?.unwrap_or(false);
    Some(Args {
        query,
        limit,
        include_value,
        recall,
        exclude,
        record_top,
        focus,
        include_archived,
    })
}

fn str_arr(v: &[String]) -> String {
    Value::from(v.to_vec()).to_string()
}

fn opt_json(s: Option<&str>) -> String {
    s.map_or(Value::Null, Value::from).to_string()
}

pub async fn search(read: &PgPool, write: &PgPool, me: &Account, args: &Value) -> Option<String> {
    search_with(read, write, me, args, mem_hybrid::get()).await
}

/// `hybrid` 가 `None` 이면 낱말만(지금까지의 답과 같다). 있으면 벡터 결과를 RRF 로 섞는다 — 벡터가 비면(임베딩 실패·시한·DB
/// 오류·기준값 밑) 낱말 답과 글자까지 같다.
pub async fn search_with(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    args: &Value,
    hybrid: Option<&Hybrid>,
) -> Option<String> {
    let a = parse(args)?;
    if a.recall {
        return recall(read, write, me, &a, hybrid).await;
    }
    let terms = search_terms(a.query, None);
    if terms.is_empty() {
        return Some(text_result("{\"hits\":[]}"));
    }
    let patterns: Vec<String> = terms.iter().map(|t| like_pattern(t)).collect();
    let fetch = if hybrid.is_some() {
        a.limit.max(mem_hybrid::POOL as i64)
    } else {
        a.limit
    };
    let sql = format!(
        "select slug, description, kind, {} \
           (select coalesce(sum( \
              case when lower(m.slug) like p or lower(coalesce(m.description, '')) like p then 3 else 0 end \
              + case when lower(m.value) like p then 1 else 0 end), 0) \
            from unnest($2::text[]) as p)::int as score \
         from agent_memory m \
         where account_id = $1::uuid and slug <> 'core' and flagged_at is null and ($4 or archived_at is null) \
         order by score desc, updated_at desc \
         limit $3",
        if a.include_value { "value," } else { "" }
    );
    // 끼우는 것은 고정 낱말 `value,` 하나뿐이다(인자 값은 bind).
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&me.id)
        .bind(&patterns)
        .bind(fetch)
        .bind(a.include_archived)
        .fetch_all(read)
        .await
        .ok()?;
    let mut word: Vec<PlainHit> = Vec::new();
    for r in rows {
        let score: i32 = r.try_get("score").ok()?;
        if score <= 0 {
            continue;
        }
        word.push(PlainHit {
            slug: r.try_get("slug").ok()?,
            description: r.try_get("description").ok()?,
            kind: r.try_get("kind").ok()?,
            value: if a.include_value {
                Some(r.try_get("value").ok()?)
            } else {
                None
            },
            score,
        });
    }
    let vector = match hybrid {
        Some(h) => {
            h.vector_hits(
                read,
                &me.id,
                a.query,
                Scope {
                    recall: false,
                    include_archived: a.include_archived,
                },
            )
            .await
        }
        None => vec![],
    };
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    let limit = a.limit as usize;
    let hits: Vec<(PlainHit, Option<f64>)> = if vector.is_empty() {
        word.into_iter().take(limit).map(|h| (h, None)).collect()
    } else {
        let sims: HashMap<String, f64> = vector.iter().cloned().collect();
        let order = fuse(
            &word.iter().map(|h| h.slug.clone()).collect::<Vec<_>>(),
            &vector.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>(),
        );
        let order: Vec<String> = order.into_iter().take(limit).collect();
        let mut by_slug: HashMap<String, PlainHit> =
            word.into_iter().map(|h| (h.slug.clone(), h)).collect();
        let missing: Vec<String> = order
            .iter()
            .filter(|s| !by_slug.contains_key(*s))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let rows = sqlx::query(
                "select slug, description, kind, value from agent_memory \
                 where account_id = $1::uuid and slug = any($2::text[])",
            )
            .bind(&me.id)
            .bind(&missing)
            .fetch_all(read)
            .await
            .ok()?;
            for r in rows {
                let slug: String = r.try_get("slug").ok()?;
                let value: String = r.try_get("value").ok()?;
                by_slug.insert(
                    slug.clone(),
                    PlainHit {
                        slug,
                        description: r.try_get("description").ok()?,
                        kind: r.try_get("kind").ok()?,
                        value: a.include_value.then_some(value),
                        score: 0,
                    },
                );
            }
        }
        order
            .iter()
            .filter_map(|s| by_slug.remove(s).map(|h| (h, sims.get(s).copied())))
            .collect()
    };
    let out: Vec<String> = hits
        .iter()
        .map(|(h, sim)| {
            let value = h
                .value
                .as_deref()
                .map_or(String::new(), |v| format!("\"value\":{},", Value::from(v)));
            format!(
                "{{\"slug\":{},\"description\":{},\"kind\":{},{value}\"score\":{}{}}}",
                Value::from(h.slug.as_str()),
                opt_json(h.description.as_deref()),
                Value::from(h.kind.as_str()),
                h.score,
                sim_field(*sim)
            )
        })
        .collect();
    Some(text_result(&format!("{{\"hits\":[{}]}}", out.join(","))))
}

struct PlainHit {
    slug: String,
    description: Option<String>,
    kind: String,
    value: Option<String>,
    score: i32,
}

/// `,"similarity":0.xxx`(소수 셋째 자리) — 벡터로 잡힌 것에만.
fn sim_field(sim: Option<f64>) -> String {
    sim.map_or(String::new(), |s| {
        format!(",\"similarity\":{}", (s * 1000.0).round() / 1000.0)
    })
}

const RECALL_ROW_SQL: &str = "select slug, description, kind, value, \
       to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as updated_at \
     from agent_memory m \
     where account_id = $1::uuid and slug <> 'core' and kind <> 'journal' and flagged_at is null and archived_at is null";

async fn recall(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    a: &Args<'_>,
    hybrid: Option<&Hybrid>,
) -> Option<String> {
    let names = sqlx::query(
        "select handle, display_name, kind from account where deleted_at is null and kind = 'human'",
    )
    .fetch_all(read)
    .await
    .ok()?;
    let mut name_rows: Vec<(String, Option<String>, String)> = Vec::with_capacity(names.len());
    for r in names {
        name_rows.push((
            r.try_get("handle").ok()?,
            r.try_get("display_name").ok()?,
            r.try_get("kind").ok()?,
        ));
    }
    let excluded = excluded_names_from(
        name_rows
            .iter()
            .map(|(h, d, k)| (h.as_str(), d.as_deref(), k.as_str())),
    );
    let (terms, focus_terms) = recall_terms(a.query, a.focus, &excluded);
    let tail = match &focus_terms {
        Some(f) => format!(
            ",\"terms\":{},\"focusTerms\":{}}}",
            str_arr(&terms),
            str_arr(f)
        ),
        None => format!(",\"terms\":{}}}", str_arr(&terms)),
    };
    if terms.is_empty() || focus_terms.as_ref().is_some_and(Vec::is_empty) {
        return Some(text_result(&format!("{{\"hits\":[]{tail}")));
    }
    let patterns: Vec<String> = terms.iter().map(|t| like_pattern(t)).collect();
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{RECALL_ROW_SQL} and exists (select 1 from unnest($2::text[]) as p \
                       where lower(m.slug) like p or lower(coalesce(m.description, '')) like p)"
    )))
    .bind(&me.id)
    .bind(&patterns)
    .fetch_all(read)
    .await
    .ok()?;
    let skip: HashSet<&str> = a.exclude.iter().copied().collect();
    let cands = recall_candidates(rows, &skip)?;
    let focus_set: Option<HashSet<String>> = focus_terms.clone().map(|v| v.into_iter().collect());
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    let limit = a.limit as usize;
    let pool = if hybrid.is_some() {
        limit.max(mem_hybrid::POOL)
    } else {
        limit
    };
    let word = rank_recall(&terms, &cands, pool, focus_set.as_ref());
    // 후속 턴(focus 가 있음)은 새 글의 뜻으로 찾는다 — 낱말 쪽 focus 게이트와 같은 뜻이다.
    let vector = match hybrid {
        Some(h) => {
            let text = a.focus.filter(|f| !f.trim().is_empty()).unwrap_or(a.query);
            h.vector_hits(
                read,
                &me.id,
                text,
                Scope {
                    recall: true,
                    include_archived: false,
                },
            )
            .await
        }
        None => vec![],
    };
    let hits: Vec<(Hit, Option<f64>)> = if vector.is_empty() {
        word.into_iter()
            .take(limit)
            .map(|h| (Hit::Word(h), None))
            .collect()
    } else {
        let sims: HashMap<String, f64> = vector.iter().cloned().collect();
        let order = fuse(
            &word.iter().map(|h| h.slug.clone()).collect::<Vec<_>>(),
            &vector.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>(),
        );
        let mut by_slug: HashMap<String, Hit> = word
            .into_iter()
            .map(|h| (h.slug.clone(), Hit::Word(h)))
            .collect();
        let missing: Vec<String> = vector
            .iter()
            .map(|(s, _)| s.clone())
            .filter(|s| !by_slug.contains_key(s))
            .collect();
        if !missing.is_empty() {
            let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
                "{RECALL_ROW_SQL} and slug = any($2::text[])"
            )))
            .bind(&me.id)
            .bind(&missing)
            .fetch_all(read)
            .await
            .ok()?;
            for c in recall_candidates(rows, &skip)? {
                if c.slug.starts_with("mem/journal/") {
                    continue;
                }
                by_slug.insert(c.slug.clone(), Hit::Vector(c));
            }
        }
        order
            .iter()
            .filter_map(|s| by_slug.remove(s).map(|h| (h, sims.get(s).copied())))
            .take(limit)
            .collect()
    };
    if a.record_top > 0 {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        let mut slugs: Vec<String> = Vec::new();
        for (h, _) in hits.iter().take(a.record_top as usize) {
            if h.slug() != "core" && !slugs.iter().any(|s| s == h.slug()) {
                slugs.push(h.slug().to_owned());
            }
        }
        if !slugs.is_empty()
            && sqlx::query(
                "update agent_memory set recall_count = recall_count + 1, last_recalled_at = now() \
                 where account_id = $1::uuid and slug = any($2::text[])",
            )
            .bind(&me.id)
            .bind(&slugs)
            .execute(write)
            .await
            .is_err()
        {
            return Some(internal());
        }
    }
    let out: Vec<String> = hits
        .iter()
        .map(|(h, sim)| recall_json(h, *sim, a.include_value))
        .collect();
    Some(text_result(&format!(
        "{{\"hits\":[{}]{tail}",
        out.join(",")
    )))
}

/// recall 후보 — `exclude`(slug·slug@updatedAt)와 스레드 상태 꼴 이름을 뺀다.
fn recall_candidates(
    rows: Vec<sqlx::postgres::PgRow>,
    skip: &HashSet<&str>,
) -> Option<Vec<Candidate>> {
    let mut cands = Vec::with_capacity(rows.len());
    for r in rows {
        let c = Candidate {
            slug: r.try_get("slug").ok()?,
            description: r.try_get("description").ok()?,
            kind: r.try_get("kind").ok()?,
            value: r.try_get("value").ok()?,
            updated_at: r.try_get("updated_at").ok()?,
        };
        let key = format!("{}@{}", c.slug, c.updated_at);
        if skip.contains(c.slug.as_str())
            || skip.contains(key.as_str())
            || is_thread_state_slug(&c.slug)
        {
            continue;
        }
        cands.push(c);
    }
    Some(cands)
}

/// 낱말로 잡힌 것(이름 일치 셈이 있다)과 벡터로만 잡힌 것.
enum Hit {
    Word(RecallHit),
    Vector(Candidate),
}

impl Hit {
    fn slug(&self) -> &str {
        match self {
            Self::Word(h) => &h.slug,
            Self::Vector(c) => &c.slug,
        }
    }
}

/// 벡터로만 잡힌 것은 `nameHits`·`termHits` 를 싣지 않고 `score` 0 + `similarity` 를 싣는다 — 낱말 일치가 없다는 뜻이다.
fn recall_json(h: &Hit, sim: Option<f64>, include_value: bool) -> String {
    match h {
        Hit::Word(h) => {
            let value = if include_value {
                format!(",\"value\":{}", Value::from(h.value.as_str()))
            } else {
                String::new()
            };
            format!(
                "{{\"slug\":{},\"description\":{},\"kind\":{},\"score\":{},\"nameHits\":{},\"termHits\":{}{value},\"updatedAt\":{}{}}}",
                Value::from(h.slug.as_str()),
                opt_json(h.description.as_deref()),
                Value::from(h.kind.as_str()),
                h.score,
                h.name_hits,
                str_arr(&h.term_hits),
                Value::from(h.updated_at.as_str()),
                sim_field(sim)
            )
        }
        Hit::Vector(c) => {
            let value = if include_value {
                format!(",\"value\":{}", Value::from(c.value.as_str()))
            } else {
                String::new()
            };
            format!(
                "{{\"slug\":{},\"description\":{},\"kind\":{},\"score\":0{value},\"updatedAt\":{}{}}}",
                Value::from(c.slug.as_str()),
                opt_json(c.description.as_deref()),
                Value::from(c.kind.as_str()),
                Value::from(c.updated_at.as_str()),
                sim_field(sim)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn args_follow_zod_shape() {
        assert!(parse(&json!({})).is_none());
        assert!(parse(&json!({ "query": "" })).is_none());
        assert!(parse(&json!({ "query": "x", "limit": 21 })).is_none());
        assert!(parse(&json!({ "query": "x", "limit": 1.5 })).is_none());
        assert!(parse(&json!({ "query": "x", "recordTop": 6 })).is_none());
        assert!(parse(&json!({ "query": "x", "recall": "yes" })).is_none());
        assert!(parse(&json!({ "query": "x", "exclude": [1] })).is_none());
        let v = json!({ "query": "x", "focus": "", "unknown": 1 });
        let a = parse(&v).unwrap();
        assert_eq!((a.limit, a.focus, a.recall), (5, Some(""), false));
    }
}
