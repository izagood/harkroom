//! S5.4 AT6 — 자동화 고치기(`PATCH /automations/:id`). TS `routes/automationRoutes.ts` 의 같은 줄과
//! `services/automations.ts::updateAutomation` 을 옮긴다.
//!
//! - 판정 순서는 TS 와 같다: `requireAccount`(401) → 본문 해석(fastify 400·415) → 에이전트 403 `agents_cannot_automate` →
//!   경로 id(400 `invalid_request`) → zod(`.strict()`) → `gateFor`(채널을 바꿀 때) → 켜기인데 승인 전이면 409 `not_approved` →
//!   내 것이 아니거나 지운 것은 404 → UPDATE → 200 `{automation}`.
//! - zod 판정은 Rust 가 끝낸다(`parse_patch` 가 `None` 이면 400 `invalid_request`). TS 로 넘기는 갈래는 없다. 다음 회차를
//!   못 세면(저장된 트리거가 깨졌을 때뿐) 500 `internal` 과 서버 로그다.
//! - 시간 트리거로 바뀌면 수신 칸을 **null 로 지우기만** 한다(같은 tx 의 따로 문장 — 읽지 않으므로 SELECT 권한이 없다).
//! - 본문·트리거·채널이 바뀌면 `mandate_session_at` 을 다시 찍고 위임장을 `automation_changed` 로 끝낸다. 끄기면 `automation_off`.
//!   트리거 비교는 TS 처럼 `JSON.stringify` 글자 비교 — 새 값은 zod 키 순서, 옛 값은 jsonb 키 순서.
//! - 권한은 [`AUTOMATION_PATCH_PRIVILEGES`] + [`super::perm_card::PERM_CARD_PRIVILEGES`] — 없으면 TS 에 남는다.
use super::automation_approve::{broken, invalid_body};
use super::automation_speaker;
use super::mcp::automation_propose::{
    PatchArgs, jsonb_order, parse_patch, stringify_ordered, zod_trigger_order,
};
use super::perm_card::refresh_mandate_cards;
use crate::auth::{Account, RequireAccount, Via};
use crate::directory::{internal, json_err};
use crate::loops::automation::end_automation_mandates_tx;
use crate::write::Body;
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;

/// 쓰기 풀이 쓰는 칸 권한(WHERE·`returning`·회차 join 의 SELECT, SET 의 UPDATE). 위임 끝내기·카드 몫은 `PERM_CARD_PRIVILEGES`.
pub const AUTOMATION_PATCH_PRIVILEGES: &[(&str, &str)] = &[
    ("automation.id", "SELECT"),
    ("automation.owner_id", "SELECT"),
    ("automation.channel_id", "SELECT"),
    ("automation.name", "SELECT"),
    ("automation.body", "SELECT"),
    ("automation.trigger", "SELECT"),
    ("automation.enabled", "SELECT"),
    ("automation.next_at", "SELECT"),
    ("automation.paused_reason", "SELECT"),
    ("automation.consecutive_failures", "SELECT"),
    ("automation.ingress_enabled_at", "SELECT"),
    ("automation.debounce_sec", "SELECT"),
    ("automation.proposed_by", "SELECT"),
    ("automation.approved_at", "SELECT"),
    ("automation.created_at", "SELECT"),
    ("automation.updated_at", "SELECT"),
    ("automation.deleted_at", "SELECT"),
    ("automation.name", "UPDATE"),
    ("automation.body", "UPDATE"),
    ("automation.channel_id", "UPDATE"),
    ("automation.trigger", "UPDATE"),
    ("automation.enabled", "UPDATE"),
    ("automation.next_at", "UPDATE"),
    ("automation.paused_reason", "UPDATE"),
    ("automation.consecutive_failures", "UPDATE"),
    ("automation.debounce_sec", "UPDATE"),
    ("automation.updated_at", "UPDATE"),
    ("automation.mandate_session_at", "UPDATE"),
    ("automation.ingress_enabled_at", "UPDATE"),
    ("automation.ingress_token_hash", "UPDATE"),
    ("automation.ingress_secret_enc", "UPDATE"),
    ("automation_run.id", "SELECT"),
    ("automation_run.automation_id", "SELECT"),
    ("automation_run.status", "SELECT"),
    ("automation_run.trigger_kind", "SELECT"),
    ("automation_run.created_at", "SELECT"),
    ("automation_run.message_id", "SELECT"),
    ("automation_run.error", "SELECT"),
    ("mandate.automation_id", "SELECT"),
];

/// 고치기 앞의 값. 줄을 잠가 판정과 쓰기 사이에 바뀌지 않게 한다.
const CUR_SQL: &str = "select a.name, a.body, a.channel_id::text, a.trigger, a.enabled, a.debounce_sec, a.approved_at is not null as approved \
     from automation a where a.id = $1::uuid and a.owner_id = $2::uuid and a.deleted_at is null for update";

#[derive(Debug, Clone)]
pub(crate) struct Cur {
    pub(crate) name: String,
    pub(crate) body: String,
    pub(crate) channel: String,
    pub(crate) trigger: Value,
    pub(crate) enabled: bool,
    pub(crate) debounce: Option<i32>,
    pub(crate) approved: bool,
}

/// 주인 `owner` 의 자동화를 잠그고 읽는다.
pub(crate) async fn load(
    conn: &mut PgConnection,
    id: &str,
    owner: &str,
) -> sqlx::Result<Option<Cur>> {
    type Row = (String, String, String, Value, bool, Option<i32>, bool);
    let row: Option<Row> = sqlx::query_as(CUR_SQL)
        .bind(id)
        .bind(owner)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(
        |(name, body, channel, trigger, enabled, debounce, approved)| Cur {
            name,
            body,
            channel,
            trigger,
            enabled,
            debounce,
            approved,
        },
    ))
}

/// 누가 고치나.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Writer<'a> {
    /// 주인. `session` 은 로그인한 앱에서 왔나.
    Person { session: bool },
    /// 설정을 맡은 에이전트가 바로 — 사람의 승인으로 남기지 않는다.
    Agent(&'a str),
    /// 그 에이전트가 낸 변경을 주인이 승인 카드에서 승인했다. 카드는 바뀐 줄만 보이므로, 에이전트가 쓴 본문이었으면 주인의 글이 되지 않는다.
    /// 어느 쪽이든 자동화의 위임장까지 연 것은 아니다.
    Approved(&'a str),
}

pub(crate) struct Wrote {
    pub(crate) view: String,
    /// 끝낸 위임장 — 커밋한 뒤 카드를 고친다([`refresh_mandate_cards`]).
    pub(crate) ended: Vec<String>,
}

/// 시간 트리거로 바뀌면 수신을 닫는다(065) — 지우기만 한다.
pub(crate) const CLEAR_INGRESS_SQL: &str = "update automation set ingress_enabled_at = null, ingress_token_hash = null, ingress_secret_enc = null \
     where id = $1::uuid and owner_id = $2::uuid and deleted_at is null";

const SESSION_SQL: &str = "update automation set mandate_session_at = case when $2 then now() else null end where id = $1::uuid";

const BODY_LIMIT: usize = 1024 * 1024;

pub struct PatchState {
    pub read: PgPool,
    pub write: PgPool,
}

/// TS `JSON.stringify(patch.trigger) !== JSON.stringify(cur.trigger)`.
fn trigger_changed(new: &Value, cur: &Value) -> bool {
    stringify_ordered(new, &zod_trigger_order) != stringify_ordered(cur, &jsonb_order)
}

/// 읽어 둔([`load`]) 자동화에 쓴다. 판정은 부르는 쪽이 끝냈다. 수신 키 지우기, 글쓴이, 사람 승인 표시, 위임장 끝내기까지 이 트랜잭션에서 한다.
/// `Err` 는 다음 회차를 셀 수 없는 일정이고 아무것도 쓰지 않았다.
pub(crate) async fn write_in(
    conn: &mut PgConnection,
    id: &str,
    owner: &str,
    cur: &Cur,
    p: &PatchArgs,
    by: Writer<'_>,
) -> sqlx::Result<Result<Wrote, &'static str>> {
    let trigger_text = p
        .trigger
        .as_ref()
        .map(|t| stringify_ordered(t, &zod_trigger_order));
    let reschedule = p.trigger.is_some() || (p.enabled == Some(true) && !cur.enabled);
    let next_at = if reschedule {
        let text = trigger_text
            .clone()
            .unwrap_or_else(|| cur.trigger.to_string());
        let now = super::msg_post::now_ms();
        match crate::core::automation_approve::initial_next_at(&text, now) {
            Some(v) => v,
            None => return Ok(Err("trigger is not a readable schedule")),
        }
    } else {
        None
    };
    // 밖에서 부르지 않는 시작 조건으로 바꾸면 수신 키를 지운다.
    let kind = p.trigger.as_ref().unwrap_or(&cur.trigger).get("kind");
    if matches!(kind.and_then(Value::as_str), Some("schedule" | "failure")) {
        sqlx::query(CLEAR_INGRESS_SQL)
            .bind(id)
            .bind(owner)
            .execute(&mut *conn)
            .await?;
    }
    let view: String = sqlx::query_scalar(super::automations_read::PATCH_SQL)
        .bind(id)
        .bind(owner)
        .bind(&p.name)
        .bind(&p.body)
        .bind(&p.channel)
        .bind(&trigger_text)
        .bind(p.enabled)
        .bind(reschedule)
        .bind(next_at)
        .bind(p.enabled == Some(true))
        .bind(p.debounce.is_some())
        .bind(p.debounce.flatten())
        .fetch_one(&mut *conn)
        .await?;
    let changed = p.body.as_ref().is_some_and(|b| *b != cur.body)
        || p.channel.as_ref().is_some_and(|c| *c != cur.channel)
        || p.trigger
            .as_ref()
            .is_some_and(|t| trigger_changed(t, &cur.trigger));
    // 사람의 승인으로 남길 것인가. `None` 은 있던 표시를 그대로 둔다.
    let vouched = match by {
        Writer::Person { session } => {
            // 에이전트가 쓴 본문은 주인이 앱에서 그 본문을 저장할 때만 주인의 글이 된다. 시각만 고친 저장은 본문을 승인한 것이 아니다.
            let spoken = automation_speaker::get(conn, id).await?.is_some();
            let takes = spoken && session && p.body.is_some();
            if takes {
                automation_speaker::set(conn, id, None).await?;
            }
            changed.then_some(session && (!spoken || takes))
        }
        Writer::Agent(_) | Writer::Approved(_) => {
            let content = p.name.is_some()
                || p.body.is_some()
                || p.channel.is_some()
                || p.trigger.is_some()
                || p.debounce.is_some();
            match by {
                Writer::Agent(agent) if content => {
                    automation_speaker::set(conn, id, Some(agent)).await?;
                }
                Writer::Approved(agent)
                    if content && automation_speaker::get(conn, id).await?.is_some() =>
                {
                    automation_speaker::set(conn, id, Some(agent)).await?;
                }
                _ => {}
            }
            // 기다리던 수정 제안은 고치기 전의 값에 대고 쓴 것이다 — 주인이 보지 못한 조합이 승인되지 않게 거둔다.
            sqlx::query("delete from automation_edit where automation_id = $1::uuid")
                .bind(id)
                .execute(&mut *conn)
                .await?;
            (content || p.enabled == Some(true)).then_some(false)
        }
    };
    if let Some(vouched) = vouched {
        sqlx::query(SESSION_SQL)
            .bind(id)
            .bind(vouched)
            .execute(&mut *conn)
            .await?;
    }
    let reason = if changed {
        Some("automation_changed")
    } else if p.enabled == Some(false) && cur.enabled {
        Some("automation_off")
    } else if !matches!(by, Writer::Person { .. }) && vouched.is_some() {
        Some("automation_changed")
    } else {
        None
    };
    let ended = match reason {
        Some(r) => end_automation_mandates_tx(conn, id, r).await?,
        None => Vec::new(),
    };
    Ok(Ok(Wrote { view, ended }))
}

/// `PATCH /automations/:id`.
pub async fn patch(
    State(st): State<Arc<PatchState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, raw) = req.into_parts();
    let Ok(bytes) = to_bytes(raw, BODY_LIMIT).await else {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "Request body is too large",
        );
    };
    let body = match crate::write::fastify_body(&parts.headers, &bytes) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if me.kind == "agent" {
        return json_err(
            StatusCode::FORBIDDEN,
            "agents_cannot_automate",
            "agents cannot create or change automations",
        );
    }
    if !crate::lists::is_zod_uuid(&id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let parsed = match &body {
        Body::Json(v) => parse_patch(v),
        _ => None,
    };
    let Some(p) = parsed else {
        return invalid_body();
    };
    let by_session = me.kind == "human" && auth.via == Some(Via::Session);
    apply(&st, &me, by_session, &id, p, None).await
}

/// 판정하고 쓴다 — 사람이 고치기와 수정 제안 승인([`super::automation_edit::approve`])이 같이 지난다.
/// `edit` 가 있으면 그 제안을 같은 트랜잭션에서 거둔다. 그 사이 바뀌었으면 아무것도 쓰지 않는다.
pub(crate) async fn apply(
    st: &PatchState,
    me: &Account,
    by_session: bool,
    id: &str,
    p: PatchArgs,
    edit: Option<&str>,
) -> Response {
    if let Some(ch) = &p.channel {
        let exists: Option<i32> =
            match sqlx::query_scalar("select 1 from channel where id = $1::uuid")
                .bind(ch)
                .fetch_optional(&st.read)
                .await
            {
                Ok(v) => v,
                Err(e) => return internal(e),
            };
        if exists.is_none() {
            return json_err(
                StatusCode::NOT_FOUND,
                "channel_not_found",
                "channel not found",
            );
        }
        let gate: Option<(bool, bool)> = match sqlx::query_as(crate::core::msg_post::gate_sql())
            .bind(ch)
            .bind(&me.id)
            .fetch_optional(&st.read)
            .await
        {
            Ok(v) => v,
            Err(e) => return internal(e),
        };
        if let Some((visible, archived)) = gate {
            if !visible {
                return json_err(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "not a member of this channel",
                );
            }
            if archived {
                return json_err(
                    StatusCode::FORBIDDEN,
                    "channel_archived",
                    "archived channels are read-only",
                );
            }
        }
    }
    if let Some(t) = &p.trigger
        && let Some(r) = super::automation_failure::refuse(&st.read, &me.id, t).await
    {
        return r;
    }
    // 아래에서 돌아가면 tx 는 버려지며 되돌린다.
    let mut tx = match st.write.begin().await {
        Ok(t) => t,
        Err(e) => return internal(e),
    };
    let cur = match load(&mut tx, id, &me.id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return json_err(StatusCode::NOT_FOUND, "not_found", "automation not found");
        }
        Err(e) => return internal(e),
    };
    if p.enabled == Some(true) && !cur.approved {
        return json_err(
            StatusCode::CONFLICT,
            "not_approved",
            "approve the proposal first",
        );
    }
    if let Some(edit) = edit {
        match sqlx::query(super::automation_edit::TAKE_SQL)
            .bind(id)
            .bind(edit)
            .execute(&mut *tx)
            .await
        {
            Ok(r) if r.rows_affected() == 0 => return super::automation_edit::edit_changed(),
            Ok(_) => {}
            Err(e) => return internal(e),
        }
    }
    let by = Writer::Person {
        session: by_session,
    };
    let Wrote { view, ended } = match write_in(&mut tx, id, &me.id, &cur, &p, by).await {
        Ok(Ok(w)) => w,
        Ok(Err(why)) => return broken(&format!("patch: {why}")),
        Err(e) => return internal(e),
    };
    if let Err(e) = tx.commit().await {
        return internal(e);
    }
    refresh_mandate_cards(&st.write, &ended).await;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        format!("{{\"automation\":{view}}}"),
    )
        .into_response()
}

pub fn routes(
    st: PatchState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PatchState>>::new()
        .patch("/automations/{id}", patch)
        .post(
            "/automations/{id}/edits/{editId}/approve",
            super::automation_edit::approve,
        )
        .delete(
            "/automations/{id}/edits/{editId}",
            super::automation_edit::decline,
        )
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
    use serde_json::json;

    #[test]
    fn never_selects_ingress_secrets() {
        let q = super::super::automations_read::PATCH_SQL;
        assert!(!q.contains("ingress_token") && !q.contains("ingress_secret"));
        assert!(!CLEAR_INGRESS_SQL.contains("returning"));
        for (c, p) in AUTOMATION_PATCH_PRIVILEGES {
            if c.contains("ingress_token") || c.contains("ingress_secret") {
                assert_eq!(*p, "UPDATE");
            }
        }
    }

    #[test]
    fn patch_is_strict_and_nullable_debounce() {
        assert!(parse_patch(&json!({"nope": 1})).is_none());
        assert!(parse_patch(&json!({"name": null})).is_none());
        let p = parse_patch(&json!({"debounceSec": null, "enabled": true})).unwrap();
        assert_eq!(p.debounce, Some(None));
        assert_eq!(p.enabled, Some(true));
        assert_eq!(parse_patch(&json!({})).unwrap().debounce, None);
    }

    #[test]
    fn trigger_compare_follows_js_stringify_key_order() {
        // 같은 webhook — 키 하나라 순서가 같다.
        assert!(!trigger_changed(
            &json!({"kind": "webhook"}),
            &json!({"kind": "webhook"})
        ));
        // jsonb 는 짧은 키 먼저(tz·freq·kind·time) — zod 순서(kind·freq·time·tz)와 글자가 다르다(TS 도 바뀐 것으로 본다).
        let t = json!({"kind": "schedule", "freq": "daily", "time": "09:00", "tz": "UTC"});
        assert!(trigger_changed(
            &t,
            &json!({"tz": "UTC", "freq": "daily", "kind": "schedule", "time": "09:00"})
        ));
    }
}
