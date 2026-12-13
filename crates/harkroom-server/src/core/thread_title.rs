//! 스레드 제목(마이그 250 `thread_title`) — 사람의 고치기(`PUT`·`DELETE /threads/{rootId}/title`)와 에이전트의 한 번 적기
//! (MCP `thread.title`, [`crate::core::mcp::thread_title`])가 같은 쓰기 함수를 지난다.
//!
//! - 앱이 보이는 제목은 「사람 > 계획판 목표 > 에이전트 > 첫 글 규칙 제목」 순으로 앱이 고른다. 서버는 사람·에이전트 두 칸만 둔다.
//! - 에이전트 칸은 **한 번 정하면 그대로다** — 이미 있으면 바꾸지 않고 `already: true` 로 지금 값을 돌려준다.
//! - 사람 칸은 덮어쓰고, 비우면(`DELETE` 또는 빈 글자) null 이 되어 자동 제목으로 돌아간다.
//! - 바뀌면 같은 트랜잭션에서 `thread.title.changed` 를 그 채널 청중에게 낸다.
//! - 목록 행에는 `msg_list::attach_thread_title` 이 루트 행에 `threadTitle` 을 싣는다.
use super::audience::audience_on;
use super::msg_post::gate_sql;
use super::msg_read::channel_visible;
use super::thread_plan_read::ROOT_SQL;
use crate::auth::{RequireAccount, Via};
use crate::directory::{internal, json_err, json_ok};
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 역할에 있어야 하는 권한 — homelab GRANT 와 같아야 한다.
pub const THREAD_TITLE_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_title", "SELECT"),
    ("thread_title", "INSERT"),
    ("thread_title", "UPDATE"),
    ("event_outbox", "INSERT"),
];
/// 시퀀스 권한 — `event_outbox.id` 는 bigserial.
pub const THREAD_TITLE_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("event_outbox_id_seq", "USAGE")];

/// 제목 상한(글자) — 마이그 250 의 check 와 같다.
pub const MAX_THREAD_TITLE: usize = 80;

const BODY_LIMIT: usize = 16 * 1024;

/// 지금 값. 둘 다 없으면 줄이 없는 것과 같다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleRow {
    pub agent: Option<String>,
    pub manual: Option<String>,
}

impl TitleRow {
    /// 앱에 싣는 꼴 — `{ agent, manual }`(없는 칸은 null). 둘 다 없으면 null.
    pub fn to_json(&self) -> Value {
        if self.agent.is_none() && self.manual.is_none() {
            return Value::Null;
        }
        json!({ "agent": self.agent, "manual": self.manual })
    }
}

/// 제목이 상한(80자)을 넘었다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleTooLong;

/// 앞뒤 공백·줄바꿈을 걷고 한 줄로 만든다. 빈 글자면 `None`, 상한을 넘으면 `Err`.
pub fn clean_title(raw: &str) -> Result<Option<String>, TitleTooLong> {
    let one: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.is_empty() {
        return Ok(None);
    }
    if one.chars().count() > MAX_THREAD_TITLE {
        return Err(TitleTooLong);
    }
    Ok(Some(one))
}

/// 쓰기 종류.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleWrite {
    /// 에이전트가 처음 적는다 — 이미 있으면 아무것도 안 바꾼다.
    AgentOnce(String),
    /// 사람이 고친다(`None` = 비움 → 자동으로 돌아감).
    Manual(Option<String>),
}

/// 쓴 결과 — `changed` 가 거짓이면 이벤트를 내지 않았다(에이전트 칸이 이미 있었음 또는 같은 값).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrote {
    pub row: TitleRow,
    pub changed: bool,
}

/// 한 트랜잭션에서 쓰고, 바뀌었으면 `thread.title.changed` 를 낸다. 루트·가시성 검사는 부르는 쪽 몫이다.
pub async fn write(
    w: &PgPool,
    who: &str,
    channel: &str,
    root: &str,
    what: &TitleWrite,
) -> sqlx::Result<Wrote> {
    let mut tx = w.begin().await?;
    let before: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "select agent_title, manual_title from thread_title where thread_root_id = $1::uuid for update",
    )
    .bind(root)
    .fetch_optional(&mut *tx)
    .await?;
    let before = before
        .map(|(agent, manual)| TitleRow { agent, manual })
        .unwrap_or_default();
    let after = match what {
        TitleWrite::AgentOnce(t) => {
            if before.agent.is_some() {
                tx.rollback().await?;
                return Ok(Wrote {
                    row: before,
                    changed: false,
                });
            }
            sqlx::query(
                "insert into thread_title (thread_root_id, agent_title, agent_set_by, agent_set_at) \
                 values ($1::uuid, $2, $3::uuid, now()) \
                 on conflict (thread_root_id) do update set agent_title = excluded.agent_title, \
                   agent_set_by = excluded.agent_set_by, agent_set_at = now(), updated_at = now() \
                 where thread_title.agent_title is null",
            )
            .bind(root)
            .bind(t)
            .bind(who)
            .execute(&mut *tx)
            .await?;
            TitleRow {
                agent: Some(t.clone()),
                manual: before.manual.clone(),
            }
        }
        TitleWrite::Manual(t) => {
            if before.manual == *t {
                tx.rollback().await?;
                return Ok(Wrote {
                    row: before,
                    changed: false,
                });
            }
            sqlx::query(
                "insert into thread_title (thread_root_id, manual_title, manual_set_by, manual_set_at) \
                 values ($1::uuid, $2, $3::uuid, now()) \
                 on conflict (thread_root_id) do update set manual_title = excluded.manual_title, \
                   manual_set_by = excluded.manual_set_by, manual_set_at = now(), updated_at = now()",
            )
            .bind(root)
            .bind(t.as_deref())
            .bind(who)
            .execute(&mut *tx)
            .await?;
            TitleRow {
                agent: before.agent.clone(),
                manual: t.clone(),
            }
        }
    };
    let audience = audience_on(&mut tx, channel).await?.to_json();
    crate::write::emit_event(
        &mut tx,
        &json!({
            "type": "thread.title.changed",
            "channelId": channel,
            "rootId": root,
            "title": after.to_json(),
            "audience": audience,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Wrote {
        row: after,
        changed: true,
    })
}

// ─── HTTP(사람) ───

#[derive(Clone)]
pub struct TitleState {
    pub write: PgPool,
}

fn code_err(status: StatusCode, code: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        format!("{{\"error\":{{\"code\":{}}}}}", Value::from(code)),
    )
        .into_response()
}

/// 사람·세션·루트·보관 안 됨·보임을 확인하고 채널 id 를 돌려준다.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy 1.99).
pub(crate) async fn human_gate(
    w: &PgPool,
    me: &crate::auth::Account,
    via: Option<Via>,
    root: &str,
) -> Result<String, Response> {
    if me.kind != "human" || via != Some(Via::Session) {
        return Err(code_err(StatusCode::FORBIDDEN, "human_only"));
    }
    if !crate::lists::is_zod_uuid(root) {
        return Err(code_err(StatusCode::NOT_FOUND, "not_found"));
    }
    let channel = match sqlx::query_as::<_, (String, bool)>(ROOT_SQL)
        .bind(root)
        .fetch_optional(w)
        .await
    {
        Ok(Some((c, true))) => c,
        Ok(Some((_, false))) => return Err(code_err(StatusCode::NOT_FOUND, "not_root")),
        Ok(None) => return Err(code_err(StatusCode::NOT_FOUND, "not_found")),
        Err(e) => return Err(internal(e)),
    };
    match sqlx::query_as::<_, (bool, bool)>(gate_sql())
        .bind(&channel)
        .bind(&me.id)
        .fetch_optional(w)
        .await
    {
        Ok(Some((true, true))) => return Err(code_err(StatusCode::FORBIDDEN, "channel_archived")),
        Ok(_) => {}
        Err(e) => return Err(internal(e)),
    }
    match channel_visible(w, &me.id, &channel).await {
        Ok(true) => Ok(channel),
        Ok(false) => Err(code_err(StatusCode::NOT_FOUND, "forbidden")),
        Err(e) => Err(internal(e)),
    }
}

fn answer(w: Wrote) -> Response {
    json_ok(json!({ "ok": true, "title": w.row.to_json(), "changed": w.changed }).to_string())
}

/// `PUT /threads/{rootId}/title` `{ title }` — 사람이 고친다. 빈 글자는 비움(자동으로 돌아감).
pub async fn put_title(
    State(st): State<Arc<TitleState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(root): Path<String>,
    req: Request,
) -> Response {
    let Ok(bytes) = to_bytes(req.into_body(), BODY_LIMIT).await else {
        return code_err(StatusCode::PAYLOAD_TOO_LARGE, "fst_err_ctp_body_too_large");
    };
    let channel = match human_gate(&st.write, &me, auth.via, &root).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let title = match serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.get("title").cloned())
    {
        Some(Value::String(s)) => match clean_title(&s) {
            Ok(t) => t,
            Err(TitleTooLong) => {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "title: too long",
                );
            }
        },
        Some(Value::Null) => None,
        _ => return json_err(StatusCode::BAD_REQUEST, "invalid_request", "title: invalid"),
    };
    match write(
        &st.write,
        &me.id,
        &channel,
        &root,
        &TitleWrite::Manual(title),
    )
    .await
    {
        Ok(w) => answer(w),
        Err(e) => internal(e),
    }
}

/// `DELETE /threads/{rootId}/title` — 사람이 고친 제목을 비운다(자동으로 돌아감).
pub async fn delete_title(
    State(st): State<Arc<TitleState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(root): Path<String>,
) -> Response {
    let channel = match human_gate(&st.write, &me, auth.via, &root).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    match write(
        &st.write,
        &me.id,
        &channel,
        &root,
        &TitleWrite::Manual(None),
    )
    .await
    {
        Ok(w) => answer(w),
        Err(e) => internal(e),
    }
}

/// 코어 라우터에 합칠 줄 — 인증은 `route_layer`, CORS 는 `layer`.
pub fn routes(
    st: TitleState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<TitleState>>::new()
        .put("/threads/{rootId}/title", put_title)
        .delete("/threads/{rootId}/title", delete_title)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_folds_whitespace_and_caps_length() {
        assert_eq!(
            clean_title("  창 제목\n 고치기 "),
            Ok(Some("창 제목 고치기".into()))
        );
        assert_eq!(clean_title(" \n "), Ok(None));
        assert_eq!(clean_title(&"가".repeat(80)), Ok(Some("가".repeat(80))));
        assert_eq!(clean_title(&"가".repeat(81)), Err(TitleTooLong));
    }

    #[test]
    fn row_json_is_null_when_both_empty() {
        assert_eq!(TitleRow::default().to_json(), Value::Null);
        let r = TitleRow {
            agent: Some("a".into()),
            manual: None,
        };
        assert_eq!(r.to_json(), json!({ "agent": "a", "manual": null }));
    }
}
