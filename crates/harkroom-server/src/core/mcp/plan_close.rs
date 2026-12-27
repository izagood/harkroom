//! MCP `thread.plan.item` 의 `closed` 칸 — 계획 닫기·다시 열기(EC8, 결정 카드 7).
//!
//! - 닫힌 계획은 문서에 `closed: { sourceMessageId, by, closedBy, at }` 를 둔다. 끝나지 않은 단계는 처분 대상에서 빠지고
//!   (`core::plan_dispose::Disposition::Closed`), 그 스레드 작업의 목적 다시 알림은 `plan_closed` 로 건너뛴다(`core::objective_loop`).
//! - 닫는 근거는 **사람의 글**이다 — 자동 진행 켜기(`plan_auto`)와 같은 규칙: 쓰는 이가 관리 에이전트이고, 근거 글이 이 스레드의
//!   사람 글이며, 그 글이 **지금 이 에이전트 턴 임대의 원인**이어야 한다. 아무 사람 글이나 골라 닫지 못한다.
//! - 다시 열기(`closed: null`)는 관리 에이전트면 된다 — 일을 다시 맡는 쪽이라 근거를 묻지 않는다.
//! - 자동 진행이 켜진 계획은 닫지 않는다(`auto_on` — 먼저 `auto: null`). 닫힌 계획은 자동 진행을 켜지 않는다(`plan_closed`).
//! - 문서의 다른 칸·단계는 건드리지 않는다. 다른 쓰기(`thread.plan`·`thread.plan.item`)는 닫힘 칸을 앞 판 그대로 잇는다.
//! - 순서: zod → 에이전트만(`agents_only`) → 다른 칸 없이(`closed_alone`) → 루트·가시성 → 잠그고 판정(`no_plan`·`flagged`·
//!   `not_manager`·`auto_on`·`source_not_cause`·`invalid_source`·`source_hidden`) → 쓰기 + `thread.plan.changed`(같은 tx) →
//!   스레드 안 시스템 줄 → `{ ok, closed, changed }`. 이미 그 상태면 아무것도 쓰지 않고 `changed: false`.
//! - 새 칸·새 권한이 없다 — 문서(`doc`)·`rev`·`updated_at`·`updated_by` 와 자동 진행 켜기가 이미 읽는 칸만 쓴다.
use super::plan_input::parse_closed;
use super::plan_write::{emit_changed, gate};
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::msg_post::PostState;
use crate::core::plan_dispose::plan_closed;
use crate::core::thread_plan_auto_off::post_line;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

const AGENTS_ONLY: &str = "계획 닫기는 관리 에이전트만 적는다.";
const CLOSED_ALONE: &str = "closed 는 type: \"plan\" 과 함께, 다른 칸 없이 쓴다.";

/// 잠그고 읽기 — 문서, 표시 금지 까닭, 자동 진행이 켜졌나.
const LOCK_SQL: &str = "select doc::text, flag_reason, (auto_until is not null) \
     from thread_plan where root_id = $1::uuid for update";
/// 지금 이 에이전트 턴의 원인 글인가(`plan_auto` 와 같다). 끝났거나 만료된 임대는 세지 않는다.
const LEASE_SQL: &str = "select 1::int4 from secret_turn_lease \
     where agent_id = $1::uuid and cause_message_id = $2::uuid and ended_at is null and expires_at > now() limit 1";
/// 근거 글 — 이 스레드의, 지워지지 않은, 자동화가 쓰지 않은 사람 글(`plan_auto` 와 같다). 가시성은 따로 본다.
const SOURCE_SQL: &str = "select m.id::text, m.author_id::text, m.channel_id::text \
     from message m join account a on a.id = m.author_id \
     where m.id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid and m.deleted_at is null \
       and m.kind = 'user' and not jsonb_exists(m.meta, 'automation') \
       and a.kind = 'human' and a.deleted_at is null and a.disabled_at is null";
/// 닫기 — 문서에 `closed` 칸만 더한다. 시각은 ms 까지.
const CLOSE_SQL: &str = concat!(
    "update thread_plan set doc = doc || jsonb_build_object('closed', jsonb_build_object(\
       'sourceMessageId', $2::text, 'by', $3::text, 'closedBy', $4::text, 'at', ",
    crate::iso!("now()"),
    ")), rev = rev + 1, updated_at = greatest(now(), updated_at + interval '1 millisecond'), updated_by = $4::uuid \
     where root_id = $1::uuid returning channel_id::text, rev::int8, doc::text"
);
/// 다시 열기 — `closed` 칸만 뺀다.
const REOPEN_SQL: &str = "update thread_plan set doc = doc - 'closed', rev = rev + 1, \
       updated_at = greatest(now(), updated_at + interval '1 millisecond'), updated_by = $2::uuid \
     where root_id = $1::uuid returning channel_id::text, rev::int8, doc::text";

fn q(s: &str) -> String {
    Value::from(s).to_string()
}

/// 거절 — 코드만(`plan_auto` 와 같은 꼴).
fn refused(code: &str) -> String {
    text_result(&format!("{{\"error\":{{\"code\":{}}}}}", q(code)))
}

fn internal() -> String {
    err("internal", "the write failed; it was not retried")
}

fn manager_is(doc: &Value, agent: &str) -> bool {
    doc.get("managerId")
        .and_then(Value::as_str)
        .is_some_and(|m| m.eq_ignore_ascii_case(agent))
}

/// `{ ok, closed, changed }` — `closed` 는 지금 판의 닫힘 칸(열렸으면 null).
fn done_text(doc: &Value, changed: bool) -> String {
    let closed = doc
        .get("closed")
        .filter(|c| c.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    text_result(&format!(
        "{{\"ok\":true,\"closed\":{closed},\"changed\":{changed}}}"
    ))
}

/// 시스템 줄 — 닫음(근거 글 링크를 함께 써 사람이 잘못 읽힌 것을 바로 본다)·다시 엶.
fn line(closed: Option<(&str, &str)>, agent: &str) -> (String, Map<String, Value>) {
    let mut meta = Map::new();
    match closed {
        Some((source, by)) => {
            meta.insert(
                "planClosedState".into(),
                json!({ "closed": true, "sourceMessageId": source, "by": by, "closedBy": agent }),
            );
            meta.insert(
                "i18n".into(),
                json!({ "key": "system.plan.closed", "args": { "accountId": by } }),
            );
            (
                format!(
                    "■ 계획 닫힘 · 남은 단계는 처분·다시 알림에서 빠진다 · 근거 harkroom://message/{source}"
                ),
                meta,
            )
        }
        None => {
            meta.insert(
                "planClosedState".into(),
                json!({ "closed": false, "by": agent }),
            );
            meta.insert(
                "i18n".into(),
                json!({ "key": "system.plan.reopened", "args": {} }),
            );
            ("■ 계획 다시 열림".to_owned(), meta)
        }
    }
}

/// 쓴 결과 — 바뀐 판의 문서와, 닫았으면 (근거 글, 쓴 사람).
struct Wrote {
    doc: Value,
    changed: bool,
    closed: Option<(String, String)>,
}

/// 닫기·다시 열기 tx. `Err(code)` 는 거절(되감았다).
async fn write(
    w: &PgPool,
    root: &str,
    agent: &str,
    source: Option<&str>,
) -> sqlx::Result<Result<Wrote, &'static str>> {
    let mut tx = w.begin().await?;
    let cur: Option<(String, Option<String>, bool)> = sqlx::query_as(LOCK_SQL)
        .bind(root)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((doc, flag, auto_on)) = cur else {
        return Ok(Err("no_plan"));
    };
    let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
    if !manager_is(&doc, agent) {
        return Ok(Err("not_manager"));
    }
    let Some(source) = source else {
        // 다시 열기.
        if !plan_closed(&doc) {
            tx.commit().await?;
            return Ok(Ok(Wrote {
                doc,
                changed: false,
                closed: None,
            }));
        }
        let (channel, rev, doc): (String, i64, String) = sqlx::query_as(REOPEN_SQL)
            .bind(root)
            .bind(agent)
            .fetch_one(&mut *tx)
            .await?;
        let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
        emit_changed(&mut tx, &channel, root, rev, &doc, agent).await?;
        tx.commit().await?;
        return Ok(Ok(Wrote {
            doc,
            changed: true,
            closed: None,
        }));
    };
    if flag.is_some_and(|f| !f.is_empty()) {
        return Ok(Err("flagged"));
    }
    if plan_closed(&doc) {
        tx.commit().await?;
        return Ok(Ok(Wrote {
            doc,
            changed: false,
            closed: None,
        }));
    }
    if auto_on {
        return Ok(Err("auto_on"));
    }
    let lease: Option<i32> = sqlx::query_scalar(LEASE_SQL)
        .bind(agent)
        .bind(source)
        .fetch_optional(&mut *tx)
        .await?;
    if lease.is_none() {
        return Ok(Err("source_not_cause"));
    }
    let src: Option<(String, String, String)> = sqlx::query_as(SOURCE_SQL)
        .bind(source)
        .bind(root)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((source, by, channel)) = src else {
        return Ok(Err("invalid_source"));
    };
    // 근거 글을 쓴 사람이 지금도 그 채널을 볼 수 있어야 한다.
    let visible: Option<bool> = sqlx::query_scalar(crate::core::msg_read::visible_sql())
        .bind(&by)
        .bind(&channel)
        .fetch_optional(&mut *tx)
        .await?;
    if visible == Some(false) {
        return Ok(Err("source_hidden"));
    }
    let (channel, rev, doc): (String, i64, String) = sqlx::query_as(CLOSE_SQL)
        .bind(root)
        .bind(&source)
        .bind(&by)
        .bind(agent)
        .fetch_one(&mut *tx)
        .await?;
    let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
    emit_changed(&mut tx, &channel, root, rev, &doc, agent).await?;
    tx.commit().await?;
    Ok(Ok(Wrote {
        doc,
        changed: true,
        closed: Some((source, by)),
    }))
}

/// `thread.plan.item` 의 `closed` 칸. `closed` 가 없거나 zod 가 거절할 꼴이면 `None`.
pub async fn answer(read: &PgPool, post: &PostState, me: &Account, args: &Value) -> Option<String> {
    let item = parse_closed(args)?;
    if me.kind != "agent" {
        return Some(err("agents_only", AGENTS_ONLY));
    }
    if !item.alone {
        return Some(err("closed_alone", CLOSED_ALONE));
    }
    let channel = match gate(read, me, &item.root).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    Some(
        match write(&post.write, &item.root, &me.id, item.source.as_deref()).await {
            Err(_) => internal(),
            Ok(Err(code)) => refused(code),
            Ok(Ok(w)) if !w.changed => done_text(&w.doc, false),
            Ok(Ok(w)) => {
                let (body, meta) = line(
                    w.closed.as_ref().map(|(s, b)| (s.as_str(), b.as_str())),
                    &me.id,
                );
                if post_line(
                    post,
                    &channel,
                    &item.root,
                    &me.id,
                    body,
                    meta,
                    "threadPlanClose",
                )
                .await
                .is_err()
                {
                    return Some(internal());
                }
                done_text(&w.doc, true)
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const M: &str = "00000000-0000-4000-8000-0000000000b1";
    const H: &str = "00000000-0000-4000-8000-0000000000c1";

    #[test]
    fn lines_carry_the_source_and_i18n() {
        let (body, meta) = line(Some((M, H)), A);
        assert!(body.contains(&format!("harkroom://message/{M}")), "{body}");
        assert_eq!(
            meta["planClosedState"],
            json!({ "closed": true, "sourceMessageId": M, "by": H, "closedBy": A })
        );
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.plan.closed", "args": { "accountId": H } })
        );
        let (body, meta) = line(None, A);
        assert_eq!(body, "■ 계획 다시 열림");
        assert_eq!(meta["planClosedState"], json!({ "closed": false, "by": A }));
        assert_eq!(meta["i18n"]["key"], "system.plan.reopened");
    }

    #[test]
    fn answer_carries_the_closed_field_or_null() {
        let closed = json!({ "goal": "g", "closed": { "sourceMessageId": M, "by": H, "closedBy": A, "at": "t" } });
        let t = done_text(&closed, true);
        assert!(t.contains("sourceMessageId") && t.contains("true"), "{t}");
        let open = json!({ "goal": "g" });
        assert!(done_text(&open, false).contains("null"));
        // 거절은 코드만.
        assert!(!refused("auto_on").contains("message"));
    }

    #[test]
    fn manager_check_ignores_case() {
        let doc = json!({ "managerId": A.to_uppercase() });
        assert!(manager_is(&doc, A));
        assert!(!manager_is(&doc, M));
    }
}
