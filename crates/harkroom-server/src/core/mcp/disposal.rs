//! EC7 — 사람 말 처분 유도. 답 도구(`message.post`·`message.report`·`message.ask`)에 두 칸을 더한다:
//!
//! - `decisions`: 결정 장부([`super::thread_decision`]) 줄 — `thread.decision` 의 `add` 와 같은 꼴·같은 검증(출처·구간·뒤집기).
//!   글이 선 **뒤에** 줄마다 따로 쓴다. 한 줄이 거절돼도 글은 그대로이고, 결과의 `decisions[i]` 에 `id` 또는 `error` 가 실린다.
//! - `noDecision`: 읽었지만 장부에 올릴 지시·결정이 없는 사람 글 id. 글 meta `disposal.noDecision` 으로 남는다(마이그 없음).
//!
//! 처분 = 그 사람 글을 근거로 한 장부 줄이 있거나, 이 스레드의 어느 글 meta 의 `disposal.noDecision` 에 그 id 가 있다.
//! 답 도구가 스레드 글을 올리면, 처분 안 된 사람 말이 남았을 때 결과에 `undisposed {count, ids}` 와 힌트를 싣는다(강제 거절 없음 · 설계 결정 3).
//! 셈은 [`SINCE`] 뒤 글만 — 그 전 글은 EC10 되채움 몫이다(설계 결정 12).
use super::thread_decision::{self, Add};
use crate::core::turn_principal::Side;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

/// 글 meta 키.
pub const META_KEY: &str = "disposal";
/// 한 번에 실을 장부 줄 수.
pub const DECISIONS_MAX: usize = 8;
/// 한 번에 「결정 없음」으로 처분할 글 수.
pub const NO_DECISION_MAX: usize = 16;
/// 결과·힌트에 실을 처분 안 된 글 id 수(새 것부터).
pub const IDS_MAX: usize = 5;
/// 처분을 세기 시작하는 때 — EC7 이 나간 날(12-08 00:00 KST). 그 전 사람 글은 EC10 되채움이 처분한다.
pub const SINCE: &str = "2026-12-07T15:00:00Z";

/// 답 도구의 처분 인자.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Disposal {
    pub decisions: Vec<Add>,
    pub no_decision: Vec<String>,
}

impl Disposal {
    pub fn is_empty(&self) -> bool {
        self.decisions.is_empty() && self.no_decision.is_empty()
    }
}

/// 인자 읽기 — 칸이 없으면 빈 처분. 틀린 꼴은 `Err(거절 답)`(글을 올리지 않는다).
pub fn parse(args: &Value) -> Result<Disposal, String> {
    let bad = |code: &str, m: &str| super::tools::err(code, m);
    let mut d = Disposal::default();
    match args.get("decisions") {
        None | Some(Value::Null) => {}
        Some(Value::Array(list)) => {
            if list.len() > DECISIONS_MAX {
                return Err(bad(
                    "bad_request",
                    &format!("decisions takes at most {DECISIONS_MAX} entries"),
                ));
            }
            for (i, v) in list.iter().enumerate() {
                let at = format!("decisions[{i}]");
                let Some(o) = v.as_object() else {
                    return Err(bad("bad_request", &format!("{at} must be an object")));
                };
                match thread_decision::parse_add(o, &at) {
                    Ok(a) => d.decisions.push(a),
                    Err((code, m)) => return Err(bad(code, &m)),
                }
            }
        }
        Some(_) => return Err(bad("bad_request", "decisions must be an array")),
    }
    match args.get("noDecision") {
        None | Some(Value::Null) => {}
        Some(Value::Array(list)) => {
            if list.len() > NO_DECISION_MAX {
                return Err(bad(
                    "bad_request",
                    &format!("noDecision takes at most {NO_DECISION_MAX} ids"),
                ));
            }
            for v in list {
                let Some(id) = v.as_str().filter(|s| crate::core::channels::is_uuid(s)) else {
                    return Err(bad("bad_request", "noDecision must be message uuids"));
                };
                let id = id.to_ascii_lowercase();
                if !d.no_decision.contains(&id) {
                    d.no_decision.push(id);
                }
            }
        }
        Some(_) => return Err(bad("bad_request", "noDecision must be an array")),
    }
    if (!d.is_empty()) && args.get("threadRootId").and_then(Value::as_str).is_none() {
        return Err(bad(
            "disposal_needs_thread",
            "decisions·noDecision 은 스레드 안의 글에만 붙인다 — threadRootId 를 준다",
        ));
    }
    Ok(d)
}

/// 「결정 없음」 id 를 글 meta 로 — 비면 아무것도 넣지 않는다. 다른 계정 글·없는 id 는 셈([`UNDISPOSED_SQL`])에서 걸리지 않으므로
/// 여기서 거르지 않는다(사람 글이 아닌 id 는 처분으로 세지 않는다).
pub fn put_meta(meta: &mut Map<String, Value>, d: &Disposal) {
    if d.no_decision.is_empty() {
        return;
    }
    meta.insert(META_KEY.into(), json!({ "noDecision": d.no_decision }));
}

/// 처분 안 된 사람 말 — [`thread_decision`] 의 근거 글과 같은 거름(지워지지 않은 `user` 글 · 자동화 아님 · 사람 계정) + [`SINCE`] 뒤.
/// 새 것부터. `$1` 스레드, `$2` 시작 때.
pub const UNDISPOSED_SQL: &str = "select m.id::text from message m join account a on a.id = m.author_id \
     where coalesce(m.thread_root_id, m.id) = $1::uuid and m.deleted_at is null and m.kind = 'user' \
       and not jsonb_exists(m.meta, 'automation') and a.kind = 'human' \
       and m.created_at >= $2::timestamptz \
       and not exists (select 1 from thread_decision d where d.source_message_id = m.id) \
       and not exists (select 1 from message r \
             where coalesce(r.thread_root_id, r.id) = $1::uuid and r.deleted_at is null \
               and jsonb_exists(coalesce(r.meta->'disposal'->'noDecision', '[]'::jsonb), m.id::text)) \
     order by m.created_at desc, m.id desc";

/// 처분 안 된 사람 말 (수, 새 것부터 [`IDS_MAX`] 개).
pub async fn undisposed(read: &PgPool, root: &str) -> sqlx::Result<(usize, Vec<String>)> {
    let ids: Vec<String> = sqlx::query_scalar(UNDISPOSED_SQL)
        .bind(root)
        .bind(SINCE)
        .fetch_all(read)
        .await?;
    let n = ids.len();
    Ok((n, ids.into_iter().take(IDS_MAX).collect()))
}

/// [`undisposed`] 가운데 이 턴이 처분해도 되는 말만.
async fn undisposed_own(
    read: &PgPool,
    root: &str,
    side: &Side,
) -> sqlx::Result<(usize, Vec<String>)> {
    if matches!(side, Side::Off | Side::Owner(_)) {
        return undisposed(read, root).await;
    }
    let ids: Vec<String> = sqlx::query_scalar(UNDISPOSED_SQL)
        .bind(root)
        .bind(SINCE)
        .fetch_all(read)
        .await?;
    let ids = crate::core::turn_principal::own_words(read, side, ids).await?;
    Ok((ids.len(), ids.into_iter().take(IDS_MAX).collect()))
}

/// EC6 — 처분 안 된 사람 말 id 전부(원문 창이 자리를 먼저 준다). DB 오류면 `None`.
pub async fn undisposed_ids(
    read: &PgPool,
    root: &str,
) -> Option<std::collections::HashSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar(UNDISPOSED_SQL)
        .bind(root)
        .bind(SINCE)
        .fetch_all(read)
        .await
        .ok()?;
    Some(ids.into_iter().collect())
}

/// 힌트 글. 근거 글 id 는 `undisposed.ids` 칸에 있다.
pub fn hint(n: usize) -> String {
    format!(
        "처분 안 된 사람 말 {n}개 — 다음 답 도구(post·report·ask)의 decisions(지시·결정·범위·닫기 줄) 또는 noDecision(결정 없음)에 그 글 id 를 실어라(undisposed.ids)"
    )
}

/// 목적 다시 알림 줄([`crate::core::objective_loop`])의 꼬리 — 처분 안 된 사람 말이 없으면 빈 글자. 멘션·링크는 넣지 않는다.
pub fn recall_tail(n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    format!(
        " · 처분 안 된 사람 말 {n}개 — 다음 답의 decisions 또는 noDecision 에 그 글 id 를 싣는다"
    )
}

/// 글이 선 뒤: 장부 줄 쓰기 → 처분 안 된 수 셈 → 결과에 `decisions`·`undisposed`·힌트를 싣는다.
/// 거절 답(`error`)이면 손대지 않는다. 읽기 실패면 그 칸만 빠진다.
pub async fn after(
    read: &PgPool,
    write: Option<&PgPool>,
    me: &crate::auth::Account,
    root: Option<&str>,
    d: &Disposal,
    side: &Side,
    resp: String,
) -> String {
    if me.kind != "agent" || is_refusal(&resp) {
        return resp;
    }
    let Some(root) = root else { return resp };
    let mut add = Map::new();
    if !d.decisions.is_empty() {
        let mut out = Vec::with_capacity(d.decisions.len());
        for a in &d.decisions {
            out.push(match write {
                None => json!({ "error": { "code": "unavailable" } }),
                Some(w) => match thread_decision::write(w, me, root, a, side).await {
                    Ok(Ok(w)) if w.duplicate => {
                        json!({ "id": w.id, "superseded": w.superseded, "duplicate": true })
                    }
                    Ok(Ok(w)) => json!({ "id": w.id, "superseded": w.superseded }),
                    Ok(Err(code)) => json!({ "error": { "code": code } }),
                    Err(_) => json!({ "error": { "code": "internal" } }),
                },
            });
        }
        add.insert("decisions".into(), Value::Array(out));
    }
    let mut hint_text = None;
    if let Ok((n, ids)) = undisposed_own(read, root, side).await
        && n > 0
    {
        add.insert("undisposed".into(), json!({ "count": n, "ids": ids }));
        hint_text = Some(hint(n));
    }
    let resp = merge(resp, add);
    match hint_text {
        Some(h) => super::objective::with_hint(resp, &h),
        None => resp,
    }
}

fn inner_of(resp: &str) -> Option<(Value, Map<String, Value>)> {
    let outer: Value = serde_json::from_str(resp).ok()?;
    let text = outer.pointer("/content/0/text")?.as_str()?;
    let Value::Object(inner) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    Some((outer, inner))
}

fn is_refusal(resp: &str) -> bool {
    inner_of(resp).is_none_or(|(_, i)| i.contains_key("error"))
}

/// 결과 안쪽 객체에 칸을 더한다(있던 칸은 그대로).
pub fn merge(resp: String, add: Map<String, Value>) -> String {
    if add.is_empty() {
        return resp;
    }
    let Some((mut outer, mut inner)) = inner_of(&resp) else {
        return resp;
    };
    for (k, v) in add {
        inner.entry(k).or_insert(v);
    }
    if let Some(t) = outer.pointer_mut("/content/0/text") {
        *t = Value::String(Value::Object(inner).to_string());
    }
    outer.to_string()
}

#[cfg(test)]
#[path = "disposal_tests.rs"]
mod tests;
