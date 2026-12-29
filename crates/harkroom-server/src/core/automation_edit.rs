//! 이미 있는 자동화의 수정 제안 — 에이전트가 MCP `automation.propose` 에 `automationId` 를 주면 여기로 온다.
//!
//! - 제안은 `automation_edit` 에만 적는다. 자동화는 주인이 앱에서 승인할 때까지 지금 값으로 돈다.
//! - 고칠 수 있는 것은 **부른 에이전트의 주인** 것이고 이미 승인된 것뿐이다. 남의 것·없는 것·지운 것은 같은 `not_found` 다.
//! - 지금 값과 다른 칸만 적는다. 그 사이 주인이 다른 칸을 고쳤으면 승인해도 그 칸은 그대로 남는다.
//! - 다시 제안하면 앞 제안을 덮고 id 가 바뀐다. 승인·거절은 id 를 지정하므로, 화면에서 본 뒤 바뀐 제안에는 듣지 않는다(409 `edit_changed`).
//! - 승인은 사람이 고치기와 같은 길([`super::automation_patch::apply`])을 지난다 — 채널 권한·스위치를 그때 다시 보고, 위임장을 끝낸다.
//!   켜짐은 바꾸지 않는다.
use super::automation_failure::{self, Refusal};
use super::automation_patch::{PatchState, apply};
use super::mcp::automation_propose::{Args, OWNER_OF_AGENT_SQL, PatchArgs, can_post};
use super::mcp::{db_retry, respond, tools::err};
use crate::auth::{Account, RequireAccount, Via};
use crate::directory::{internal, json_err};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 풀에 있어야 하는 권한 — 없으면 제안을 받지 않는다(제안이 없으면 승인할 것도 없다).
pub const AUTOMATION_EDIT_PRIVILEGES: &[(&str, &str)] = &[
    ("automation_edit", "SELECT"),
    ("automation_edit", "INSERT"),
    ("automation_edit", "UPDATE"),
    ("automation_edit", "DELETE"),
];

const TOOL: &str = "automation.propose";

const CUR_SQL: &str = "select a.name, a.body, a.channel_id::text, a.trigger::text, a.debounce_sec, a.approved_at is not null \
     from automation a where a.id = $1::uuid and a.owner_id = $2::uuid and a.deleted_at is null";

const UPSERT_SQL: &str = "insert into automation_edit (automation_id, proposed_by, name, body, channel_id, trigger, debounce_sec) \
     values ($1::uuid, $2::uuid, $3, $4, $5::uuid, $6::jsonb, $7) \
     on conflict (automation_id) do update set id = gen_random_uuid(), proposed_by = excluded.proposed_by, name = excluded.name, \
     body = excluded.body, channel_id = excluded.channel_id, trigger = excluded.trigger, debounce_sec = excluded.debounce_sec, \
     created_at = now() returning id::text";

/// 주인이 볼 목록(`GET /automations` 의 `edits`). null 인 칸은 「그대로」다.
pub(crate) const LIST_SQL: &str = "select coalesce(json_agg(json_build_object('id', e.id, 'automationId', e.automation_id, \
     'proposedBy', e.proposed_by, 'name', e.name, 'body', e.body, 'channelId', e.channel_id, 'trigger', e.trigger, \
     'debounceSec', e.debounce_sec, 'createdAt', to_char(e.created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) \
     order by e.created_at), '[]')::text from automation_edit e join automation a on a.id = e.automation_id \
     where a.owner_id = $1::uuid and a.deleted_at is null";

const LOAD_SQL: &str = "select e.name, e.body, e.channel_id::text, e.trigger::text, e.debounce_sec from automation_edit e \
     join automation a on a.id = e.automation_id \
     where e.automation_id = $1::uuid and e.id = $2::uuid and a.owner_id = $3::uuid and a.deleted_at is null";

/// 승인·거절이 제안을 거두는 문장 — 0줄이면 그 사이 바뀌었거나 이미 끝난 것이다.
pub(crate) const TAKE_SQL: &str =
    "delete from automation_edit where automation_id = $1::uuid and id = $2::uuid";

/// 제안을 적는다. 답은 MCP 도구 결과 글자다.
pub(crate) async fn propose(
    read: &PgPool,
    write: &PgPool,
    me: &Account,
    id: &str,
    a: &Args,
) -> String {
    if a.for_handle.is_some() {
        return err(
            "forbidden",
            "only your own owner can approve a change to an existing automation; drop forHandle",
        );
    }
    let owner: Option<String> = match sqlx::query_scalar(OWNER_OF_AGENT_SQL)
        .bind(&me.id)
        .fetch_optional(read)
        .await
    {
        Ok(o) => o,
        Err(_) => return db_retry::read_failed(TOOL),
    };
    let Some(owner) = owner else {
        return err("no_owner", "this agent has no owner");
    };
    match crate::write::missing_in(write, AUTOMATION_EDIT_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => {
            eprintln!("front: automation edit off — missing privileges {m:?}");
            return err(
                "edit_unavailable",
                "this server cannot store changes to existing automations yet",
            );
        }
        Err(_) => return db_retry::read_failed(TOOL),
    }
    type Cur = (String, String, String, String, Option<i32>, bool);
    let cur: Option<Cur> = match sqlx::query_as(CUR_SQL)
        .bind(id)
        .bind(&owner)
        .fetch_optional(read)
        .await
    {
        Ok(c) => c,
        Err(_) => return db_retry::read_failed(TOOL),
    };
    let Some((name, body, channel, trigger, debounce, approved)) = cur else {
        return err("not_found", "your owner has no automation with this id");
    };
    if !approved {
        return err(
            "not_approved",
            "this one is still a pending proposal; ask the owner to delete it, then propose a new one without automationId",
        );
    }
    let new_name = (a.name != name).then_some(&a.name);
    let new_body = (a.body != body).then_some(&a.body);
    let new_channel = (!a.channel.eq_ignore_ascii_case(&channel)).then_some(&a.channel);
    let new_trigger = (serde_json::from_str::<Value>(&trigger).ok().as_ref() != Some(&a.trigger))
        .then_some(&a.trigger);
    // 0 은 「모으지 않는다」 — 비어 있는 것과 같다.
    let new_debounce = a.debounce.filter(|d| *d != debounce.unwrap_or(0));
    let changed: Vec<&str> = [
        ("name", new_name.is_some()),
        ("body", new_body.is_some()),
        ("channelId", new_channel.is_some()),
        ("trigger", new_trigger.is_some()),
        ("debounceSec", new_debounce.is_some()),
    ]
    .into_iter()
    .filter_map(|(k, on)| on.then_some(k))
    .collect();
    if changed.is_empty() {
        return err("no_change", "the automation already looks like this");
    }
    if let Some(c) = new_channel {
        match can_post(read, &owner, c).await {
            Ok(true) => {}
            Ok(false) => return err("forbidden", "the approver cannot post in this channel"),
            Err(_) => return db_retry::read_failed(TOOL),
        }
    }
    if let Some(t) = new_trigger {
        match automation_failure::check(read, &owner, t).await {
            Ok(None) => {}
            Ok(Some(r)) => return refused(r),
            Err(_) => return db_retry::read_failed(TOOL),
        }
    }
    let saved: Result<String, sqlx::Error> = sqlx::query_scalar(UPSERT_SQL)
        .bind(id)
        .bind(&me.id)
        .bind(new_name)
        .bind(new_body)
        .bind(new_channel)
        .bind(new_trigger.map(Value::to_string))
        .bind(new_debounce)
        .fetch_one(write)
        .await;
    match saved {
        Ok(edit) => respond::text_result(
            &json!({
                "edit": { "id": edit, "automationId": id, "changed": changed },
                "next": "Nothing changes until the owner approves. Tell the owner in chat: Settings › Automations › Approve."
            })
            .to_string(),
        ),
        Err(_) => {
            eprintln!("front: mcp tool db write failed tool={TOOL} at=edit");
            err("internal", "the write failed; it was not retried")
        }
    }
}

/// 지켜볼 채널·스위치의 거절 — 새 제안과 수정 제안이 같은 글자를 낸다.
pub(crate) fn refused(r: Refusal) -> String {
    let msg = match r {
        Refusal::Off => "this server does not watch for repeated failures",
        Refusal::Hidden => "the approver cannot see one of the watched channels",
    };
    err(r.code(), msg)
}

pub(crate) fn edit_changed() -> Response {
    json_err(
        StatusCode::CONFLICT,
        "edit_changed",
        "this change was replaced or already handled",
    )
}

/// 사람만, 그리고 경로가 id 두 개일 때만.
fn gate(me: &Account, id: &str, edit: &str) -> Option<Response> {
    if me.kind == "agent" {
        return Some(json_err(
            StatusCode::FORBIDDEN,
            "agents_cannot_automate",
            "agents cannot create or change automations",
        ));
    }
    if !crate::lists::is_zod_uuid(id) || !crate::lists::is_zod_uuid(edit) {
        return Some(json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        ));
    }
    None
}

/// `POST /automations/:id/edits/:editId/approve` — 200 `{automation}`.
pub async fn approve(
    State(st): State<Arc<PatchState>>,
    RequireAccount(me, auth): RequireAccount,
    Path((id, edit)): Path<(String, String)>,
) -> Response {
    if let Some(r) = gate(&me, &id, &edit) {
        return r;
    }
    type Row = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i32>,
    );
    let row: Option<Row> = match sqlx::query_as(LOAD_SQL)
        .bind(&id)
        .bind(&edit)
        .bind(&me.id)
        .fetch_optional(&st.write)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let Some((name, body, channel, trigger, debounce)) = row else {
        return edit_changed();
    };
    let trigger = match trigger.map(|t| serde_json::from_str::<Value>(&t)) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(_)) => {
            return super::automation_approve::broken("edit: stored trigger is not json");
        }
    };
    // 모으는 창은 밖에서 오는 이벤트에만 뜻이 있다 — 시간·실패 조건으로 바뀌면 비운다(앱의 고치기 칸과 같다).
    let no_window = trigger.as_ref().is_some_and(|t| {
        matches!(
            t.get("kind").and_then(Value::as_str),
            Some("schedule" | "failure")
        )
    });
    let p = PatchArgs {
        name,
        channel,
        body,
        trigger,
        enabled: None,
        debounce: if no_window {
            Some(None)
        } else {
            debounce.map(|d| Some(d).filter(|d| *d > 0))
        },
    };
    let by_session = me.kind == "human" && auth.via == Some(Via::Session);
    apply(&st, &me, by_session, &id, p, Some(&edit)).await
}

/// `DELETE /automations/:id/edits/:editId` — 제안만 지운다. 자동화는 그대로다. 204.
pub async fn decline(
    State(st): State<Arc<PatchState>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, edit)): Path<(String, String)>,
) -> Response {
    if let Some(r) = gate(&me, &id, &edit) {
        return r;
    }
    let mine: Option<i32> = match sqlx::query_scalar(
        "select 1 from automation where id = $1::uuid and owner_id = $2::uuid and deleted_at is null",
    )
    .bind(&id)
    .bind(&me.id)
    .fetch_optional(&st.write)
    .await
    {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    if mine.is_none() {
        return edit_changed();
    }
    match sqlx::query(TAKE_SQL)
        .bind(&id)
        .bind(&edit)
        .execute(&st.write)
        .await
    {
        Ok(r) if r.rows_affected() == 0 => edit_changed(),
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => internal(e),
    }
}
