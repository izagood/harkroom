//! S5.3 C1c-4d — **암묵 위임 판정 기록**(위임 재설계 P4). 에이전트가 쓴 글이 에이전트를 불렀으면 그 부름이 위임이었을지 판정해
//! `delegation_implicit_log` 에 한 줄 적는다. **의무는 세우지 않는다** — 답할 의무는 `agent.call` 에만 있다(FX3b).
//!
//! - 위임 v2 가 켜졌을 때만 적는다. 옛 스위치 `HARKROOM_DELEGATION_IMPLICIT` 는 읽지 않는다(켬 갈래를 지웠다) — 기록의 `mode` 는 늘 `shadow` 다.
//! - 에이전트가 본문에 글자로 적은 `@에이전트` 는 부름에서 이미 빠져 있어([`super::text_mention_wake`]) 여기까지 오지 않는다.
//!   남는 것은 의무 없이 부른 도구 호출(`agent.call(expect: "none")` 등)이다.
//! - 문장은 골든(`implicit_*`)으로 받는다.
use super::mention_parse::head_mention_run_end;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

/// TS `SHORT_QUESTION_MAX_CHARS`.
pub const SHORT_QUESTION_MAX_CHARS: usize = 200;
/// TS `DELEGATION_MAX_AGE_SEC` — 그림자 판정을 열린 것으로 치는 수명.
pub const DELEGATION_MAX_AGE_SEC: i32 = 24 * 60 * 60;

/// 이 갈래가 [`super::msg_post::MESSAGE_POST_PRIVILEGES`] 위에 더 쓰는 권한. 빠지면 (위임 v2 가 켜졌을 때) 부름이 든 에이전트 글은 맡지 않는다.
/// `SELECT` 는 판정 읽기(`implicit_verdict`)와 [`super::agent_reply_wake::CALLED_SQL`] 가 쓴다.
pub const IMPLICIT_DELEGATION_PRIVILEGES: &[(&str, &str)] = &[
    ("delegation_implicit_log", "INSERT"),
    ("delegation_implicit_log", "SELECT"),
];

/// 기록의 `mode` 칸 — 판정만 적는다는 뜻. 옛 줄(`on`)과 구분된다.
const LOG_MODE: &str = "shadow";

/// JS `String.prototype.trim` 의 공백(유니코드 공백 + BOM).
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// TS `implicitBodyFacts` — 머리 멘션 런을 뺀 본문의 글자 수(코드 포인트)와 짧은 질문 여부.
pub fn body_facts(normalized_body: &str) -> (i32, bool) {
    let rest = js_trim(&normalized_body[head_mention_run_end(normalized_body)..]);
    let chars = rest.chars().count();
    let short = chars <= SHORT_QUESTION_MAX_CHARS && (rest.contains('?') || rest.contains('？'));
    (i32::try_from(chars).unwrap_or(i32::MAX), short)
}

fn plan_link() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // TS `/harkroom:\/\/plan\/([0-9a-f-]{36})\/(s[1-9][0-9]{0,3})\b/gi` — `i` 는 손으로 펼치고, `\b` 는 JS 처럼 ASCII 다.
    R.get_or_init(|| {
        Regex::new(r"[hH][aA][rR][kK][rR][oO][oO][mM]://[pP][lL][aA][nN]/([0-9a-fA-F-]{36})/([sS][1-9][0-9]{0,3})(?-u:\b)")
            .expect("plan link regex")
    })
}

/// TS `planStepFor` — 이 담당이 맡은(끝나지 않은) 단계 중 본문 링크 → 진행 중 하나 → 하나뿐인 것. 애매하면 `None`.
pub fn plan_step_for(
    doc: &Value,
    thread_root_id: &str,
    delegate_id: &str,
    body: &str,
) -> Option<String> {
    let steps = doc.get("steps")?.as_array()?;
    let mine: Vec<&Value> = steps
        .iter()
        .filter(|s| {
            s.get("assigneeId").and_then(Value::as_str) == Some(delegate_id)
                && s.get("state").and_then(Value::as_str) != Some("done")
        })
        .collect();
    if mine.is_empty() {
        return None;
    }
    let root = thread_root_id.to_lowercase();
    let linked: HashSet<&str> = plan_link()
        .captures_iter(body)
        .filter(|c| c[1].to_lowercase() == root)
        .filter_map(|c| c.get(2).map(|m| m.as_str()))
        .collect();
    let id = |s: &&Value| s.get("id").and_then(Value::as_str).map(str::to_owned);
    let by_link: Vec<&&Value> = mine
        .iter()
        .filter(|s| {
            s.get("id")
                .and_then(Value::as_str)
                .is_some_and(|i| linked.contains(i))
        })
        .collect();
    if by_link.len() == 1 {
        return id(by_link[0]);
    }
    let active: Vec<&&Value> = mine
        .iter()
        .filter(|s| s.get("state").and_then(Value::as_str) == Some("active"))
        .collect();
    if active.len() == 1 {
        return id(active[0]);
    }
    if mine.len() == 1 { id(&mine[0]) } else { None }
}

struct Sql {
    callees: String,
    lock: String,
    plan: String,
    verdict: String,
    log: String,
}

/// 그 스레드의 계획 문서를 읽는 문장(`$1` 스레드 뿌리) — 검사에 걸린 판은 읽지 않는다. `agent.call` 의 단계 잇기도 이것을 쓴다.
pub(crate) fn plan_doc_sql() -> &'static str {
    sql().plan.as_str()
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            callees: frag("implicit_agent_callees"),
            lock: frag("implicit_lock"),
            plan: frag("implicit_plan"),
            verdict: frag("implicit_verdict"),
            log: frag("implicit_log_insert"),
        }
    })
}

/// 한 글의 맥락.
pub struct Post<'a> {
    pub message_id: &'a str,
    pub channel_id: &'a str,
    pub thread_root_id: &'a str,
    pub author_id: &'a str,
    pub normalized_body: &'a str,
}

/// 암묵 위임 판정 기록 — `called` 는 부른 순서의 계정들(작성자·inbox 가 안 간 계정은 호출하는 쪽이 이미 뺐다).
/// 그중 에이전트만 판정해 한 줄씩 적는다. 의무 행은 만들지 않는다.
pub async fn record(
    conn: &mut sqlx::PgConnection,
    p: &Post<'_>,
    called: &[&String],
) -> Result<(), sqlx::Error> {
    if called.is_empty() {
        return Ok(());
    }
    let s = sql();
    let agents: HashSet<String> = sqlx::query_scalar::<_, String>(s.callees.as_str())
        .bind(called)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();
    // TS: `called.filter(id => agentCallees.includes(id))` 를 `[...new Set(…)]` 로 — 부른 순서, 겹침 없이.
    let mut seen = HashSet::new();
    let targets: Vec<&str> = called
        .iter()
        .map(|c| c.as_str())
        .filter(|c| agents.contains(*c) && *c != p.author_id && seen.insert(*c))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let (body_chars, short_question) = body_facts(p.normalized_body);
    sqlx::query(s.lock.as_str())
        .bind(p.thread_root_id)
        .execute(&mut *conn)
        .await?;
    let plan: Option<Value> = sqlx::query_scalar(s.plan.as_str())
        .bind(p.thread_root_id)
        .fetch_optional(&mut *conn)
        .await?;
    for to in targets {
        let dirs: Vec<String> = sqlx::query_scalar(s.verdict.as_str())
            .bind(p.thread_root_id)
            .bind(p.author_id)
            .bind(to)
            .bind(DELEGATION_MAX_AGE_SEC)
            .fetch_all(&mut *conn)
            .await?;
        let verdict = if dirs.iter().any(|d| d == "reverse") {
            "reply"
        } else if !dirs.is_empty() {
            "existing"
        } else {
            "open"
        };
        let step = plan
            .as_ref()
            .and_then(|d| plan_step_for(d, p.thread_root_id, to, p.normalized_body));
        sqlx::query(s.log.as_str())
            .bind(p.message_id)
            .bind(p.channel_id)
            .bind(p.thread_root_id)
            .bind(p.author_id)
            .bind(to)
            .bind(verdict)
            .bind(LOG_MODE)
            .bind(step.as_deref())
            .bind(short_question)
            .bind(body_chars)
            .bind(None::<&str>)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn body_facts_skip_head_run() {
        let a = "<@11111111-1111-1111-1111-111111111111> 이거 봐 줄래?";
        assert_eq!(body_facts(a), (8, true));
        assert_eq!(
            body_facts("<@11111111-1111-1111-1111-111111111111>\n 끝"),
            (1, false)
        );
        let long = format!(
            "<@11111111-1111-1111-1111-111111111111> {}?",
            "가".repeat(200)
        );
        assert_eq!(body_facts(&long), (201, false));
    }

    #[test]
    fn plan_step_picks_like_ts() {
        let root = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        let doc = json!({ "steps": [
            { "id": "s1", "assigneeId": "x", "state": "active" },
            { "id": "s2", "assigneeId": "x", "state": "todo" },
            { "id": "s3", "assigneeId": "x", "state": "done" },
            { "id": "s4", "assigneeId": "y", "state": "todo" },
        ]});
        assert_eq!(plan_step_for(&doc, root, "x", "그냥"), Some("s1".into()));
        let body = format!("harkroom://plan/{}/s2 보자", root.to_uppercase());
        assert_eq!(plan_step_for(&doc, root, "x", &body), Some("s2".into()));
        // 단계 id 뒤에 낱말 글자가 붙으면 링크가 아니다(ASCII 경계) — 한글은 경계다(JS 와 같다).
        assert_eq!(
            plan_step_for(&doc, root, "x", &format!("harkroom://plan/{root}/s2x")),
            Some("s1".into())
        );
        assert_eq!(
            plan_step_for(&doc, root, "x", &format!("harkroom://plan/{root}/s2가")),
            Some("s2".into())
        );
        assert_eq!(plan_step_for(&doc, root, "y", ""), Some("s4".into()));
        assert_eq!(plan_step_for(&doc, root, "z", ""), None);
        let two = json!({ "steps": [
            { "id": "s1", "assigneeId": "x", "state": "todo" },
            { "id": "s2", "assigneeId": "x", "state": "todo" },
        ]});
        assert_eq!(plan_step_for(&two, root, "x", ""), None);
    }
}
