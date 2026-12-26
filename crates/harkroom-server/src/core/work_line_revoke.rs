//! [이 일의 스레드에 더하기]([`super::card_work`])로 선 허락 빼기 — `DELETE /permission-requests/{request}/line`.
//!
//! - 카드는 뿌리의 위임장 id 를 싣지 않으므로 요청 id 로 부른다. 답에도 위임장·뿌리를 싣지 않는다.
//! - **그 카드가 더한 줄 하나만** 뺀다. `mandate_line.request_id` 는 [이번 한 번]과 다른 카드의 줄에도 적히므로 요청의 상태, 카드의 표지,
//!   `auth_work_card`, 줄의 능력과 한도까지 본다.
//! - **위임장의 주인**만, 사람 세션으로만 뺀다. 주인 확인은 빼는 `UPDATE` 의 조건이다. 그 밖의 거절은 모두 같은 404 다 —
//!   주인에게만 이미 뺐다고(409) 말한다. 카드나 뿌리를 볼 수 있는지, 머지 판정이 켜져 있는지는 묻지 않는다.
//! - 빼기, 카드의 `lineRevokedAt`, 감사는 한 트랜잭션이다. 하나라도 실패하면 줄은 그대로 남는다.
//! - 막는 것은 다음 판정부터다. 이미 판정을 지난 머지와 머지 큐에 든 PR 은 멈추지 않고, 다른 허락이 있으면 그것으로 통과한다.
use super::mandate_line_revoke::CARD_SQL;
use crate::auth::{Auth, AuthPools};
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use std::sync::{Arc, OnceLock};

/// 이 길이 붙었나 — 붙은 풀을 담는다. 붙지 않았으면 카드가 빼기를 권하지 않는다([`offered`]).
static POOL: OnceLock<PgPool> = OnceLock::new();

/// 이 길이 쓰는 칸 권한. 카드 `message.updated` 몫은 `PERM_CARD_PRIVILEGES`.
pub const WORK_LINE_REVOKE_PRIVILEGES: &[(&str, &str)] = &[
    ("mandate.id", "SELECT"),
    ("mandate.owner_account_id", "SELECT"),
    ("mandate.ended_at", "SELECT"),
    ("mandate_line.id", "SELECT"),
    ("mandate_line.mandate_id", "SELECT"),
    ("mandate_line.cap", "SELECT"),
    ("mandate_line.scope", "SELECT"),
    ("mandate_line.via", "SELECT"),
    ("mandate_line.limits", "SELECT"),
    ("mandate_line.request_id", "SELECT"),
    ("mandate_line.revoked_at", "SELECT"),
    ("mandate_line.revoked_at", "UPDATE"),
    ("permission_request.id", "SELECT"),
    ("permission_request.agent_id", "SELECT"),
    ("permission_request.kind", "SELECT"),
    ("permission_request.status", "SELECT"),
    ("permission_request.card_message_id", "SELECT"),
    ("auth_work_card.message_id", "SELECT"),
    ("audit_log", "INSERT"),
];

/// 요청 `$1` 의 카드가 일에 더한 줄 `l` — 그 위임장의 주인이 `$2` 일 때만.
macro_rules! added_line {
    () => {
        "d.id = l.mandate_id and d.owner_account_id = $2::uuid \
         and p.id = $1::uuid and l.request_id = p.id and p.kind = 'merge' and p.status = 'granted' \
         and l.cap = 'merge' and not (l.limits ? 'uses') \
         and c.message_id = p.card_message_id and m.id = p.card_message_id \
         and m.meta->'permissionRequest' ? 'work'"
    };
}

const REVOKE_SQL: &str = concat!(
    "update mandate_line l set revoked_at = now() \
     from mandate d, permission_request p, auth_work_card c, message m where ",
    added_line!(),
    " and l.revoked_at is null \
     returning l.id::text, l.mandate_id::text, l.scope, l.via, \
     to_char(l.revoked_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
);
const HAD_SQL: &str = concat!(
    "select exists (select 1 from mandate_line l, mandate d, permission_request p, auth_work_card c, message m where ",
    added_line!(),
    ")"
);
/// 지금 빼서 뜻이 있나 — 줄이 살아 있고 기한이 남았고 위임장이 끝나지 않았다. `$3` 은 경로의 에이전트.
const OFFER_SQL: &str = concat!(
    "select exists (select 1 from mandate_line l, mandate d, permission_request p, auth_work_card c, message m where ",
    added_line!(),
    " and p.agent_id = $3::uuid and l.revoked_at is null and d.ended_at is null \
      and (l.limits->>'until')::timestamptz > now())"
);

type Revoked = (String, String, String, String, String);

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// (줄 id, 뺀 시각).
    Revoked(String, String),
    Already,
    NotFound,
}

/// 요청 `request` 의 카드가 더한 줄을 주인 `actor` 가 뺀다.
pub async fn revoke(pool: &PgPool, request: &str, actor: &str) -> sqlx::Result<Outcome> {
    let mut tx = pool.begin().await?;
    let row: Option<Revoked> = sqlx::query_as(REVOKE_SQL)
        .bind(request)
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((line, mandate, scope, via, at)) = row else {
        let had: bool = sqlx::query_scalar(HAD_SQL)
            .bind(request)
            .bind(actor)
            .fetch_one(&mut *tx)
            .await?;
        return Ok(if had {
            Outcome::Already
        } else {
            Outcome::NotFound
        });
    };
    let detail = json!({
        "mandateId": mandate, "lineId": line, "cap": "merge", "scope": scope, "via": via,
        "requestId": request,
    });
    sqlx::query(
        "insert into audit_log (action, actor_id, target, detail) \
         values ('mandate.line.revoked', $1::uuid, $2, $3::jsonb)",
    )
    .bind(actor)
    .bind(&mandate)
    .bind(crate::direct::audit_detail(detail).to_string())
    .execute(&mut *tx)
    .await?;
    let cards: Vec<String> = sqlx::query_scalar(CARD_SQL)
        .bind(request)
        .bind(json!({ "lineRevokedAt": at }).to_string())
        .fetch_all(&mut *tx)
        .await?;
    for card in cards {
        super::ask_sync::announce_updated(&mut tx, &card).await?;
    }
    tx.commit().await?;
    Ok(Outcome::Revoked(line, at))
}

/// `viewer` 가 이 요청의 카드로 더한 줄을 지금 뺄 수 있나.
pub async fn can_revoke(
    conn: &mut PgConnection,
    agent: &str,
    request: &str,
    viewer: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(OFFER_SQL)
        .bind(request)
        .bind(viewer)
        .bind(agent)
        .fetch_one(conn)
        .await
}

/// 카드에 빼기를 둘까. 이 길이 붙지 않았으면 아니다. 머지 판정의 켬과는 따로다.
pub async fn offered(agent: &str, request: &str, viewer: &str) -> sqlx::Result<bool> {
    let Some(pool) = POOL.get() else {
        return Ok(false);
    };
    let mut conn = pool.acquire().await?;
    can_revoke(&mut conn, agent, request, viewer).await
}

fn not_found() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such permission")
}

/// `DELETE /permission-requests/{request}/line`.
pub async fn delete_line(
    State(pool): State<Arc<PgPool>>,
    Path(request): Path<String>,
    req: Request,
) -> Response {
    let auth = req.extensions().get::<Auth>().cloned().unwrap_or_default();
    let Some(me) = auth.account.clone() else {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    };
    if !is_zod_uuid(&request) || !super::decide_routes::human_session(&me, &auth) {
        return not_found();
    }
    match revoke(&pool, &request, &me.id).await {
        Ok(Outcome::Revoked(line, at)) => {
            json_ok(json!({ "ok": true, "lineId": line, "revokedAt": at }).to_string())
        }
        Ok(Outcome::Already) => json_err(
            StatusCode::CONFLICT,
            "already_revoked",
            "permission already removed",
        ),
        Ok(Outcome::NotFound) => not_found(),
        Err(e) => internal(e),
    }
}

/// `write` 는 [`WORK_LINE_REVOKE_PRIVILEGES`] 를 가진 풀이다.
pub fn routes(
    write: PgPool,
    auth: AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let _ = POOL.set(write.clone());
    let t = Table::<Arc<PgPool>>::new()
        .delete("/permission-requests/{request}/line", delete_line)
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
        router: t.router.with_state(Arc::new(write)),
        http: t.http,
        sockets: t.sockets,
    }
}
