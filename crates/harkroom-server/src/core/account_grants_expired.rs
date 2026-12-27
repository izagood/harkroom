//! 만료된 명령 허락을 한 번에 지운다 — `DELETE /accounts/{id}/expired-grants?capability=tool.allow` → `{ removed }`.
//!
//! - 권한은 하나씩 거두기([`super::account_grant_revoke`])와 같다: 그 에이전트의 소유자나 admin.
//! - `tool.allow` 만 받는다. 다른 능력은 400.
//! - 만료 판정은 **지우는 문장 안에서** DB 시계로 한다 — 화면을 연 뒤 기한을 늘린 줄은 지워지지 않는다.
//! - 이미 쓰이지 않는 줄만 지우므로 할 수 있는 일은 바뀌지 않는다. 위임장 줄(`mandate_line`)은 건드리지 않는다.
//! - 지운 것이 있을 때만 감사 `grant.expired_cleared` 한 줄과 `grant.changed` 를 낸다.
use super::account_grant_revoke::AccountGrantRevokeState;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use crate::write::{AuditEntry, emit_event, record_audit};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;
use std::sync::Arc;

/// 거두기 권한([`super::account_grant_revoke::ACCOUNT_GRANT_REVOKE_PRIVILEGES`]) 위에 더 드는 것. 없으면 이 길만 서지 않는다.
pub const EXPIRED_GRANTS_PRIVILEGES: &[(&str, &str)] = &[("account_grant.expires_at", "SELECT")];

const CAP: &str = "tool.allow";
/// 감사 한 줄에 적는 규칙 수의 상한(나머지는 수로만).
const AUDIT_SCOPES: usize = 100;

const DELETE_SQL: &str = "delete from account_grant where account_id = $1::uuid and capability = $2 \
     and expires_at is not null and expires_at <= now() returning scope";

pub async fn clear(
    State(st): State<Arc<AccountGrantRevokeState>>,
    RequireAccount(me, _): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let cap = url::form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "capability")
        .map(|(_, v)| v.into_owned());
    if !crate::lists::is_zod_uuid(&id) || cap.as_deref() != Some(CAP) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let owns = match sqlx::query_scalar::<_, i32>(
        "select 1 from agent_config where account_id = $1::uuid and owner_account_id = $2::uuid",
    )
    .bind(&id)
    .bind(&me.id)
    .fetch_optional(&st.write)
    .await
    {
        Ok(v) => v.is_some(),
        Err(e) => return internal(e),
    };
    if !owns && !me.is_admin {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "소유자나 admin 만 거둔다",
        );
    }
    let scopes: Vec<String> = match sqlx::query_scalar(DELETE_SQL)
        .bind(&id)
        .bind(CAP)
        .fetch_all(&st.write)
        .await
    {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    if !scopes.is_empty() {
        let ip = crate::writes_settings::ip_of(&parts, &st.trust);
        let shown = &scopes[..scopes.len().min(AUDIT_SCOPES)];
        record_audit(
            &st.write,
            AuditEntry {
                action: "grant.expired_cleared",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&id),
                ip: ip.as_deref(),
                detail: json!({ "capability": CAP, "count": scopes.len(), "scopes": shown }),
            },
        )
        .await;
        let ev = json!({ "type": "grant.changed", "accountId": id, "audience": "all" });
        let sent = match st.write.acquire().await {
            Ok(mut conn) => emit_event(&mut conn, &ev).await,
            Err(e) => Err(e),
        };
        if let Err(e) = sent {
            eprintln!(
                "front: grant.expired_cleared event failed: {}",
                e.as_database_error().map_or("io", |_| "db")
            );
        }
    }
    json_ok(json!({ "removed": scopes.len() }).to_string())
}
