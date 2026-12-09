//! MCP `thread.title` — 스레드에 처음 답하는 에이전트가 제목 한 줄을 **한 번** 적는다(마이그 250, [`crate::core::thread_title`]).
//!
//! - 인자: `threadRootId`(uuid), `title`(1~80자, 한 줄로 접는다).
//! - 에이전트만. 루트·가시성은 계획판 도구와 같은 관문([`super::plan_write::gate`]).
//! - 에이전트 칸이 이미 있으면 바꾸지 않고 `already: true` 와 지금 값을 돌려준다 — 한 번 정하면 그대로다.
//!   사람이 고친 제목이 있어도 에이전트 칸은 채운다(사람이 비우면 그 값으로 돌아간다).
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::thread_title::{TitleWrite, Wrote, clean_title, write};
use serde_json::{Value, json};
use sqlx::PgPool;

fn parse(args: &Value) -> Result<(String, String), (&'static str, String)> {
    let o = args
        .as_object()
        .ok_or(("invalid_request", "arguments must be an object".to_string()))?;
    let root = match o.get("threadRootId") {
        Some(Value::String(s)) if crate::core::channels::is_uuid(s) => s.clone(),
        _ => return Err(("invalid_request", "threadRootId must be a uuid".into())),
    };
    let title = match o.get("title") {
        Some(Value::String(s)) => match clean_title(s) {
            Ok(Some(t)) => t,
            Ok(None) => return Err(("invalid_request", "title is empty".into())),
            Err(()) => {
                return Err((
                    "invalid_request",
                    "title is longer than 80 characters".into(),
                ));
            }
        },
        _ => return Err(("invalid_request", "title must be a string".into())),
    };
    Ok((root, title))
}

pub async fn answer(
    read: &PgPool,
    write_pool: Option<&PgPool>,
    me: &Account,
    args: &Value,
) -> Option<String> {
    let (root, title) = match parse(args) {
        Ok(p) => p,
        Err((code, m)) => return Some(err(code, &m)),
    };
    if me.kind != "agent" {
        return Some(err(
            "agents_only",
            "thread.title is written by agents; people edit the title in the app",
        ));
    }
    let channel = match super::plan_write::gate(read, me, &root).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    let Some(w) = write_pool else {
        return Some(err(
            "unavailable",
            "thread titles are not writable on this server (missing grants)",
        ));
    };
    Some(match write(w, &me.id, &channel, &root, &TitleWrite::AgentOnce(title)).await {
        Err(_) => err("internal", "the write failed; it was not retried"),
        Ok(Wrote { row, changed }) => text_result(
            &json!({ "ok": true, "title": row.to_json(), "already": !changed, "channelId": channel }).to_string(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_checks_root_and_title() {
        let root = "11111111-1111-4111-8111-111111111111";
        assert_eq!(
            parse(&json!({ "threadRootId": root, "title": " 창 제목\n고치기 " })),
            Ok((root.to_string(), "창 제목 고치기".to_string()))
        );
        assert!(parse(&json!({ "threadRootId": "x", "title": "a" })).is_err());
        assert!(parse(&json!({ "threadRootId": root, "title": "  " })).is_err());
        assert!(parse(&json!({ "threadRootId": root, "title": "가".repeat(81) })).is_err());
        assert!(parse(&json!({ "threadRootId": root })).is_err());
    }
}
