//! API 키 연결 관리 HTTP 길 — [`super::exec_combo`] 의 읽기·쓰기를 그대로 내놓는다.
//!
//! | 줄 | 누가 |
//! |---|---|
//! | `GET`·`POST /exec/key-links` · `PUT`·`DELETE /exec/key-links/{id}` | 소유자·관리자인 사람(그 비밀의 소유자) |
//!
//! 옛 실행 조합 길(`/exec/combos`·`/exec/agents/{agentId}/combos…`)은 걷어 냈다 — 자격은 `/exec/credentials` 가 맡는다.
//!
//! - **판정은 전부 [`super::exec_combo`] 가 한다** — 이 파일은 요청을 풀고 답을 싸기만 한다. 에이전트 계정·오퍼레이터 토큰은
//!   읽기도 403 이다. MCP 도구로는 내놓지 않는다.
//! - 키 연결은 비밀을 **id 로** 받는다(`secretId`). 비밀 값은 읽지도 내보내지도 않는다.
//! - 쓰기는 감사 로그에 남긴다(`exec.*`). 감사 기록이 실패해도 답은 바꾸지 않는다.
//! - 권한이 없으면 `main.rs` 가 이 길을 붙이지 않는다 — 그때는 404 다(나머지 서버는 그대로 돈다).
use super::exec_combo::{self as ec, ComboError, KeyLinkInput};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, record_audit};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

#[derive(Clone)]
pub struct ExecComboState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

type St = State<Arc<ExecComboState>>;

/// 오류 → 상태·코드. 권한 없음과 「남의 것」은 같은 403 이다(대상이 있는지 알려 주지 않는다).
pub fn status_of(e: &ComboError) -> (StatusCode, &'static str) {
    match e {
        ComboError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        // 상태는 전과 같은 403 이다 — 코드를 모르는 옛 앱은 지금처럼 일반 실패로 읽는다.
        ComboError::PoolNotOnDevice => (StatusCode::FORBIDDEN, "pool_not_on_agent_device"),
        // 키 넣기 길(`exec_key_enter::enter_route`)과 같은 코드다.
        ComboError::DeviceGateOff => (StatusCode::CONFLICT, "device_gate_off"),
        ComboError::GrantSuspended => (StatusCode::CONFLICT, super::grant_keep::PAUSED_CODE),
        ComboError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        ComboError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        ComboError::Conflict => (StatusCode::CONFLICT, "conflict"),
        ComboError::Db(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

pub(crate) fn fail(e: ComboError) -> Response {
    let (status, code) = status_of(&e);
    match e {
        ComboError::Db(e) => internal(e),
        ComboError::Invalid(field) => json_err(status, code, &format!("{field}: invalid")),
        ComboError::Forbidden => json_err(status, code, "not allowed"),
        ComboError::PoolNotOnDevice => json_err(
            status,
            code,
            "the pool is not on a device this agent runs on",
        ),
        ComboError::DeviceGateOff => json_err(
            status,
            code,
            "giving a key to an agent needs the device check to be on",
        ),
        ComboError::GrantSuspended => json_err(status, code, super::grant_keep::PAUSED_MESSAGE),
        ComboError::NotFound => json_err(status, code, "no such item"),
        ComboError::Conflict => json_err(status, code, "name taken or still in use"),
    }
}

pub(crate) fn json_ok(status: StatusCode, v: Value) -> Response {
    (
        status,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        v.to_string(),
    )
        .into_response()
}

pub(crate) fn body_json(raw: &Bytes) -> Result<Value, ComboError> {
    match serde_json::from_slice::<Value>(raw) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(ComboError::Invalid("body")),
    }
}

pub(crate) async fn audit(
    st: &ExecComboState,
    parts: &Parts,
    me: &crate::auth::Account,
    action: &str,
    target: &str,
    detail: Value,
) {
    let ip = crate::writes_settings::ip_of(parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(target),
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
}

// ── 키 연결 ───────────────────────────────────────────────────────────

pub async fn list_key_links(State(st): St, RequireAccount(me, auth): RequireAccount) -> Response {
    match ec::list_key_links(&st.write, &me, &auth).await {
        Ok(v) => json_ok(StatusCode::OK, json!({ "keyLinks": v })),
        Err(e) => fail(e),
    }
}

pub async fn create_key_link(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !ec::can_manage(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let input = match body_json(&raw).and_then(|b| KeyLinkInput::parse(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 만들기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match ec::create_key_link(&st.write, &me, &auth, &input).await {
            Ok(id) => {
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.key_link.created",
                    &id,
                    json!({ "name": input.name, "secretId": input.secret_id }),
                )
                .await;
                json_ok(StatusCode::CREATED, json!({ "id": id }))
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub async fn update_key_link(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    parts: Parts,
    raw: Bytes,
) -> Response {
    if !ec::can_manage(&me, &auth) {
        return fail(ComboError::Forbidden);
    }
    let input = match body_json(&raw).and_then(|b| KeyLinkInput::parse(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // 고치기부터 답까지 한 일이다 — 요청이 끊겨도, 저장됐으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match ec::update_key_link(&st.write, &me, &auth, &id, &input).await {
            Ok(()) => {
                audit(
                    &st,
                    &parts,
                    &me,
                    "exec.key_link.updated",
                    &id,
                    json!({ "name": input.name, "secretId": input.secret_id }),
                )
                .await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub async fn delete_key_link(
    State(st): St,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    parts: Parts,
) -> Response {
    // 지우기부터 답까지 한 일이다 — 요청이 끊겨도, 지워졌으면 감사까지 간다.
    super::agent_disable::detached(async move {
        match ec::delete_key_link(&st.write, &me, &auth, &id).await {
            Ok(()) => {
                audit(&st, &parts, &me, "exec.key_link.deleted", &id, json!({})).await;
                StatusCode::NO_CONTENT.into_response()
            }
            Err(e) => fail(e),
        }
    })
    .await
    .unwrap_or_else(|| fail(ComboError::Db(sqlx::Error::WorkerCrashed)))
}

pub fn routes(
    st: ExecComboState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<ExecComboState>>::new()
        .get("/exec/key-links", list_key_links)
        .post("/exec/key-links", create_key_link)
        .put("/exec/key-links/{id}", update_key_link)
        .delete("/exec/key-links/{id}", delete_key_link)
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
    fn errors_map_to_statuses() {
        assert_eq!(status_of(&ComboError::Forbidden).0, StatusCode::FORBIDDEN);
        assert_eq!(
            status_of(&ComboError::Invalid("name")),
            (StatusCode::BAD_REQUEST, "invalid_request")
        );
        assert_eq!(status_of(&ComboError::NotFound).0, StatusCode::NOT_FOUND);
        assert_eq!(status_of(&ComboError::Conflict).0, StatusCode::CONFLICT);
        assert_eq!(
            status_of(&ComboError::DeviceGateOff),
            (StatusCode::CONFLICT, "device_gate_off")
        );
    }

    /// 다른 기기의 풀 거절은 403 그대로이고 코드만 다르다. 문구에 기기·풀 이름을 싣지 않는다.
    #[tokio::test]
    async fn pool_on_another_device_keeps_403_with_its_own_code() {
        for (e, code, message) in [
            (ComboError::Forbidden, "forbidden", "not allowed"),
            (
                ComboError::PoolNotOnDevice,
                "pool_not_on_agent_device",
                "the pool is not on a device this agent runs on",
            ),
        ] {
            let r = fail(e);
            assert_eq!(r.status(), StatusCode::FORBIDDEN);
            let b = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
            let v: Value = serde_json::from_slice(&b).unwrap();
            assert_eq!(v, json!({ "error": { "code": code, "message": message } }));
        }
    }

    #[test]
    fn body_must_be_a_json_object() {
        for bad in ["", "[]", "\"x\"", "{", "null"] {
            assert!(
                matches!(
                    body_json(&Bytes::from(bad)),
                    Err(ComboError::Invalid("body"))
                ),
                "{bad}"
            );
        }
        assert!(body_json(&Bytes::from("{\"name\":\"a\"}")).is_ok());
    }
}
