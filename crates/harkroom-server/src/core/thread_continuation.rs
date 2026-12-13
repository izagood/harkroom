//! 스레드 이어 가기 — 사람 화면의 길(C8). 에이전트 길(MCP `thread.continue`)과 **같은** [`thread_chain::link`] 로 적는다.
//!
//! - `GET    /threads/{rootId}/continuation` — `{ from, to[] }`. 채널을 볼 수 있는 계정이면 읽는다. 앞·뒤 스레드는
//!   같은 채널의 지워지지 않은 스레드 머리만 싣는다(이음으로 새로 보이게 되는 글이 없다).
//! - `POST   /threads/{rootId}/continuation` `{ fromRootId }` — 사람 세션만. 두 스레드 모두 사람 관문(머리·보관 안 됨·보임)을
//!   지나고 같은 채널이어야 한다. 순환은 거절, 한 번만 적힌다(같은 앞 스레드면 `already: true`, 다른 스레드면 409).
//! - `DELETE /threads/{rootId}/continuation` — **사람만 이음을 푼다**(security r1). 두 스레드 모두 보는 사람이어야 한다.
//!   쓰기 역할에 `thread_continuation` DELETE 가 없으면 이 길만 503 `unavailable` 이다 — 선택 권한이라 서버 기동은 막지 않는다.
//!
//! [`thread_chain::link`]: super::mcp::thread_chain::link
use super::mcp::thread_chain::{self, Linked};
use super::msg_read::channel_visible;
use super::thread_plan_read::ROOT_SQL;
use super::thread_title::human_gate;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 풀기에 있어야 하는 권한 — **선택**이다. 없으면 풀기만 꺼진다(`unavailable`).
pub const THREAD_CONTINUATION_UNLINK_PRIVILEGES: &[(&str, &str)] =
    &[("thread_continuation", "DELETE")];

const BODY_LIMIT: usize = 4 * 1024;

const FROM_SQL: &str = "select t.from_root_id::text from thread_continuation t \
     join message m on m.id = t.from_root_id and m.deleted_at is null and m.thread_root_id is null \
     join message me on me.id = t.root_id and me.channel_id = m.channel_id \
     where t.root_id = $1::uuid";
const TO_SQL: &str = "select t.root_id::text from thread_continuation t \
     join message m on m.id = t.root_id and m.deleted_at is null and m.thread_root_id is null \
     join message me on me.id = t.from_root_id and me.channel_id = m.channel_id \
     where t.from_root_id = $1::uuid order by t.created_at, t.root_id";
const RAW_FROM_SQL: &str =
    "select from_root_id::text from thread_continuation where root_id = $1::uuid";
const DELETE_SQL: &str =
    "delete from thread_continuation where root_id = $1::uuid and from_root_id = $2::uuid";

pub struct ContinuationState {
    /// 읽기·잇기(SELECT·INSERT) — `thread_chain::THREAD_CONTINUATION_PRIVILEGES`.
    pub write: PgPool,
    /// 풀기(DELETE) — 권한이 있을 때만.
    pub unlink: Option<PgPool>,
}

fn not_found() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "thread not found")
}

/// 읽기 관문 — 스레드 머리이고 부른 계정이 그 채널을 본다.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(thread_title::human_gate 와 같다).
async fn read_gate(w: &PgPool, me_id: &str, root: &str) -> Result<String, Response> {
    if !crate::lists::is_zod_uuid(root) {
        return Err(not_found());
    }
    let channel = match sqlx::query_as::<_, (String, bool)>(ROOT_SQL)
        .bind(root)
        .fetch_optional(w)
        .await
    {
        Ok(Some((c, true))) => c,
        Ok(_) => return Err(not_found()),
        Err(e) => return Err(internal(e)),
    };
    match channel_visible(w, me_id, &channel).await {
        Ok(true) => Ok(channel),
        Ok(false) => Err(not_found()),
        Err(e) => Err(internal(e)),
    }
}

/// `{ from, to[] }` — 같은 채널의 살아 있는 스레드 머리만.
pub async fn view(w: &PgPool, root: &str) -> sqlx::Result<Value> {
    let from: Option<String> = sqlx::query_scalar(FROM_SQL)
        .bind(root)
        .fetch_optional(w)
        .await?;
    let to: Vec<String> = sqlx::query_scalar(TO_SQL).bind(root).fetch_all(w).await?;
    Ok(json!({ "threadRootId": root, "from": from, "to": to }))
}

/// `GET /threads/{rootId}/continuation`.
pub async fn get_continuation(
    State(st): State<Arc<ContinuationState>>,
    RequireAccount(me, _auth): RequireAccount,
    Path(root): Path<String>,
) -> Response {
    let root = root.to_lowercase();
    if let Err(r) = read_gate(&st.write, &me.id, &root).await {
        return r;
    }
    match view(&st.write, &root).await {
        Ok(v) => json_ok(v.to_string()),
        Err(e) => internal(e),
    }
}

/// `POST /threads/{rootId}/continuation` `{ fromRootId }` — 사람이 잇는다.
pub async fn post_continuation(
    State(st): State<Arc<ContinuationState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(root): Path<String>,
    req: Request,
) -> Response {
    let Ok(bytes) = to_bytes(req.into_body(), BODY_LIMIT).await else {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "body too large",
        );
    };
    let root = root.to_lowercase();
    let from = match serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| {
        v.get("fromRootId")
            .and_then(Value::as_str)
            .map(str::to_lowercase)
    }) {
        Some(f) if crate::lists::is_zod_uuid(&f) => f,
        _ => {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "fromRootId must be a uuid",
            );
        }
    };
    if from == root {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "a thread cannot continue from itself",
        );
    }
    let channel = match human_gate(&st.write, &me, auth.via, &root).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let from_channel = match human_gate(&st.write, &me, auth.via, &from).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    if channel != from_channel {
        return json_err(
            StatusCode::BAD_REQUEST,
            "other_channel",
            "a thread continues only from a thread in the same channel",
        );
    }
    if thread_chain::ancestors(&st.write, &from)
        .await
        .iter()
        .any(|a| a == &root)
    {
        return json_err(
            StatusCode::CONFLICT,
            "cycle",
            "that thread already continues from this one",
        );
    }
    match thread_chain::link(&st.write, &me.id, &root, &from).await {
        Err(e) => internal(e),
        Ok(Linked::Other(cur)) => (
            StatusCode::CONFLICT,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            json!({ "error": { "code": "already_continued",
                "message": "this thread already continues from another thread" },
                "fromRootId": cur })
            .to_string(),
        )
            .into_response(),
        Ok(l) => json_ok(
            json!({ "ok": true, "threadRootId": root, "fromRootId": from,
                "already": l == Linked::Already, "channelId": channel })
            .to_string(),
        ),
    }
}

/// `DELETE /threads/{rootId}/continuation` — 사람이 이음을 푼다. 두 스레드 모두 보는 사람만.
pub async fn delete_continuation(
    State(st): State<Arc<ContinuationState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(root): Path<String>,
) -> Response {
    let root = root.to_lowercase();
    if let Err(r) = human_gate(&st.write, &me, auth.via, &root).await {
        return r;
    }
    let Some(unlink) = st.unlink.as_ref() else {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "unlinking threads is not enabled on this server (missing grants)",
        );
    };
    let from: Option<String> = match sqlx::query_scalar(RAW_FROM_SQL)
        .bind(&root)
        .fetch_optional(&st.write)
        .await
    {
        Ok(f) => f,
        Err(e) => return internal(e),
    };
    let Some(from) = from else {
        return json_ok(json!({ "ok": true, "removed": false }).to_string());
    };
    // 앞 스레드도 보는 사람이어야 한다 — 못 보는 스레드와의 이음을 건드리지 않는다.
    if let Err(r) = human_gate(&st.write, &me, auth.via, &from).await {
        return r;
    }
    match sqlx::query(DELETE_SQL)
        .bind(&root)
        .bind(&from)
        .execute(unlink)
        .await
    {
        Ok(r) => {
            eprintln!(
                "front: thread continuation unlinked root={root} from={from} by={}",
                me.id
            );
            json_ok(
                json!({ "ok": true, "removed": r.rows_affected() == 1, "fromRootId": from })
                    .to_string(),
            )
        }
        Err(e) => internal(e),
    }
}

/// 코어 라우터에 합칠 줄 — 인증은 `route_layer`, CORS 는 `layer`.
pub fn routes(
    st: ContinuationState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<ContinuationState>>::new()
        .get("/threads/{rootId}/continuation", get_continuation)
        .post("/threads/{rootId}/continuation", post_continuation)
        .delete("/threads/{rootId}/continuation", delete_continuation)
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
