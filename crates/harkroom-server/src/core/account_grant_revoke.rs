//! S5.4 — grant 거두기. TS `routes/grantRoutes.ts` 의 `DELETE /accounts/:id/grants/:capability` 를 옮긴다.
//!
//! - 순서는 TS 와 같다: `requireAccount`(401) → 경로 zod(400) → `repo.merge`·`repo.read`·`api.call`·`tool.allow` 는
//!   그 에이전트의 소유자나 admin(아니면 403 `소유자나 admin 만 거둔다`), 나머지는 admin(403 `grant 는 admin 만 거둔다`)
//!   → repo 능력은 scope 를 `repoGrantScope` 로 맞춘다(못 맞추면 원문) → 한 트랜잭션에서 줄 삭제(없으면 404) +
//!   `revokeLinesForGrant`(tool·merge 만) → 감사 `grant.revoked {capability, scope}` → `grant.changed` → 204.
//! - 한 줄만 거두는 길은 [`revoke_one`].
//! - 알려진 차이: repo scope 가 인쇄 가능한 ASCII 가 아니면 정규화하지 않고 원문으로 지운다(TS 는 유니코드 trim·소문자 뒤
//!   다시 맞춰 본다 — 저장된 repo scope 는 모두 ASCII 라 결과가 갈리는 것은 404 문구가 아니라 지울 줄이 없는 경우뿐이다).
//! - 쓰기 권한은 [`ACCOUNT_GRANT_REVOKE_PRIVILEGES`] — 없으면 `main.rs` 가 이 줄을 붙이지 않아 TS 에 남는다.
use crate::auth::{Account, RequireAccount};
use crate::core::mcp::grant_writes::{REVOKE_LINES_FOR_GRANT_SQL, repo_grant_scope};
use crate::core::mcp::reads4::parse_tool_scope;
use crate::directory::{internal, json_err};
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, emit_event, record_audit};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;

/// `grant select (account_id, owner_account_id) on agent_config`,
/// `grant select (account_id, capability, scope), delete on account_grant`,
/// `grant select (revoked_at, cap, scope, agent_ids, request_id), update (revoked_at) on mandate_line`,
/// `grant select (id, agent_id, channel_id) on permission_request`,
/// `grant insert (action, actor_id, actor_handle, target, ip, detail) on audit_log` (+ 이벤트 outbox).
pub const ACCOUNT_GRANT_REVOKE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("account_grant.account_id", "SELECT"),
    ("account_grant.capability", "SELECT"),
    ("account_grant.scope", "SELECT"),
    ("account_grant", "DELETE"),
    ("mandate_line.revoked_at", "SELECT"),
    ("mandate_line.cap", "SELECT"),
    ("mandate_line.scope", "SELECT"),
    ("mandate_line.agent_ids", "SELECT"),
    ("mandate_line.request_id", "SELECT"),
    ("mandate_line.revoked_at", "UPDATE"),
    ("permission_request.id", "SELECT"),
    ("permission_request.agent_id", "SELECT"),
    ("permission_request.channel_id", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

/// 줄 하나만 거두기([`revoke_one`])가 더 드는 것. 없으면 그 길만 서지 않는다.
pub const REVOKE_ONE_PRIVILEGES: &[(&str, &str)] = &[
    ("account_grant.id", "SELECT"),
    ("account_grant.repo", "SELECT"),
    ("account_grant.repo_path", "SELECT"),
];

/// $1 줄 · $2 에이전트.
const CAPABILITY_OF_SQL: &str =
    "select capability from account_grant where id = $1::uuid and account_id = $2::uuid";
const DELETE_ONE_SQL: &str = "delete from account_grant where id = $1::uuid and account_id = $2::uuid and capability = $3 \
     returning scope, repo, repo_path";

pub struct AccountGrantRevokeState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
    /// 만료된 허락 지우기([`super::account_grants_expired`])의 권한까지 있나.
    pub clear_expired: bool,
    /// [`REVOKE_ONE_PRIVILEGES`] 까지 있나.
    pub by_id: bool,
}

fn plain_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// TS `repoGrantScope(scope.replace(/^repo:/i, '')) ?? scope`.
fn normalize_repo_scope(scope: &str) -> String {
    if !plain_ascii(scope) {
        return scope.to_string();
    }
    let rest = if scope.len() >= 5 && scope[..5].eq_ignore_ascii_case("repo:") {
        &scope[5..]
    } else {
        scope
    };
    repo_grant_scope(rest).unwrap_or_else(|| scope.to_string())
}

/// TS `revokeLinesForGrant` 의 (cap, lineScope, channelId) — None 이면 줄을 건드리지 않는다.
fn line_target(capability: &str, scope: &str) -> Option<(&'static str, String, Option<String>)> {
    match capability {
        "tool.allow" => {
            let (ch, rule) = parse_tool_scope(scope)?;
            let line_scope = match harkroom_proto::tool_rules::validate_tool_rule(rule) {
                harkroom_proto::tool_rules::ToolRuleVerdict::Ok { rule, .. } => rule,
                harkroom_proto::tool_rules::ToolRuleVerdict::Refused(_) => rule.to_string(),
            };
            Some(("tool", line_scope, Some(ch.to_string())))
        }
        "repo.merge" => {
            // merge `validateScope`: trim·소문자 뒤 `repo:` 로 시작하면 `repoGrantScope`, 못 맞추면 원문.
            let v = if plain_ascii(scope) {
                let raw = scope.trim_matches(' ').to_ascii_lowercase();
                raw.strip_prefix("repo:").and_then(repo_grant_scope)
            } else {
                None
            };
            Some(("merge", v.unwrap_or_else(|| scope.to_string()), None))
        }
        _ => None,
    }
}

fn owner_caps(cap: &str) -> bool {
    matches!(cap, "repo.merge" | "repo.read" | "api.call" | "tool.allow")
}

async fn owns(pool: &PgPool, agent: &str, me: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar::<_, i32>(
        "select 1 from agent_config where account_id = $1::uuid and owner_account_id = $2::uuid",
    )
    .bind(agent)
    .bind(me)
    .fetch_optional(pool)
    .await
    .map(|r| r.is_some())
}

/// 같은 규칙의 위임장 줄을 거둔다(도구·머지만).
async fn revoke_lines(
    conn: &mut PgConnection,
    agent: &str,
    cap: &str,
    scope: &str,
) -> sqlx::Result<()> {
    if let Some((lc, ls, ch)) = line_target(cap, scope) {
        sqlx::query(REVOKE_LINES_FOR_GRANT_SQL)
            .bind(agent)
            .bind(lc)
            .bind(&ls)
            .bind(ch.as_deref())
            .execute(conn)
            .await?;
    }
    Ok(())
}

/// `DELETE /accounts/{id}/grants/{capability}` — 같은 규칙의 줄을 모두 거둔다.
pub async fn revoke(
    State(st): State<Arc<AccountGrantRevokeState>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, cap)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    if !crate::lists::is_zod_uuid(&id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let mut scope = url::form_urlencoded::parse(parts.uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "scope")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    if owner_caps(&cap) {
        if cap == "repo.merge" || cap == "repo.read" {
            scope = normalize_repo_scope(&scope);
        }
        let owns = match owns(&st.write, &id, &me.id).await {
            Ok(v) => v,
            Err(e) => return internal(e),
        };
        if !owns && !me.is_admin {
            return json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "소유자나 admin 만 거둔다",
            );
        }
    } else if !me.is_admin {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "grant 는 admin 만 거둔다",
        );
    }
    let r = async {
        let mut tx = st.write.begin().await?;
        super::use_grant_revoke::drop_api_grant_of(&mut tx, &id, &cap, &scope).await?;
        let n = sqlx::query(
            "delete from account_grant where account_id = $1::uuid and capability = $2 and scope = $3",
        )
        .bind(&id)
        .bind(&cap)
        .bind(&scope)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if n == 0 {
            tx.rollback().await?;
            return Ok::<bool, sqlx::Error>(false);
        }
        revoke_lines(&mut tx, &id, &cap, &scope).await?;
        tx.commit().await?;
        Ok(true)
    }
    .await;
    match r {
        Ok(true) => {}
        Ok(false) => return json_err(StatusCode::NOT_FOUND, "not_found", "그런 grant 가 없다"),
        Err(e) => return internal(e),
    }
    revoked(
        &st,
        &parts,
        &me,
        &id,
        json!({ "capability": cap, "scope": scope }),
    )
    .await
}

/// 감사 `grant.revoked` 와 `grant.changed` 를 적고 204.
async fn revoked(
    st: &AccountGrantRevokeState,
    parts: &Parts,
    me: &Account,
    id: &str,
    detail: Value,
) -> Response {
    let ip = crate::writes_settings::ip_of(parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action: "grant.revoked",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(id),
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
    let ev = json!({ "type": "grant.changed", "accountId": id, "audience": "all" });
    match st.write.acquire().await {
        Ok(mut conn) => {
            if let Err(e) = emit_event(&mut conn, &ev).await {
                eprintln!(
                    "front: grant.revoked event failed: {}",
                    crate::db_trace::kind(&e)
                );
            }
        }
        Err(e) => eprintln!(
            "front: grant.revoked event failed: {}",
            crate::db_trace::kind(&e)
        ),
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `DELETE /accounts/{id}/grants/by-id/{grant}` — 줄 하나만 거둔다. 같은 규칙의 다른 줄(시킨 사람이나 위치가 다른 것)은 남는다.
///
/// - 누가 거둘 수 있는지는 [`revoke`] 와 같다. 소유자도 admin 도 아니면 줄이 있는지 알려 주지 않는다(늘 403).
/// - 위임장의 같은 규칙 줄은 [`revoke`] 처럼 모두 거둔다 — 그 줄에는 위치가 없어서, 남기면 거둔 곳에서도 통할 수 있다.
pub async fn revoke_one(
    State(st): State<Arc<AccountGrantRevokeState>>,
    RequireAccount(me, _): RequireAccount,
    Path((id, grant)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    if !crate::lists::is_zod_uuid(&id) || !crate::lists::is_zod_uuid(&grant) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let owns = match owns(&st.write, &id, &me.id).await {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    if !owns && !me.is_admin {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "소유자나 admin 만 거둔다",
        );
    }
    let gone = || json_err(StatusCode::NOT_FOUND, "not_found", "그런 grant 가 없다");
    let cap: String = match sqlx::query_scalar(CAPABILITY_OF_SQL)
        .bind(&grant)
        .bind(&id)
        .fetch_optional(&st.write)
        .await
    {
        Ok(Some(c)) => c,
        Ok(None) => return gone(),
        Err(e) => return internal(e),
    };
    if !owner_caps(&cap) && !me.is_admin {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "grant 는 admin 만 거둔다",
        );
    }
    let r = async {
        let mut tx = st.write.begin().await?;
        if cap == "api.call" {
            super::use_grant_revoke::drop_api_grant(&mut tx, &grant).await?;
        }
        let row: Option<(String, String, String)> = sqlx::query_as(DELETE_ONE_SQL)
            .bind(&grant)
            .bind(&id)
            .bind(&cap)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((scope, repo, path)) = row else {
            tx.rollback().await?;
            return Ok::<_, sqlx::Error>(None);
        };
        revoke_lines(&mut tx, &id, &cap, &scope).await?;
        tx.commit().await?;
        Ok(Some((scope, repo, path)))
    }
    .await;
    let (scope, repo, path) = match r {
        Ok(Some(v)) => v,
        Ok(None) => return gone(),
        Err(e) => return internal(e),
    };
    let mut detail = json!({ "capability": cap, "scope": scope, "grantId": grant });
    if !path.is_empty() {
        detail["repo"] = Value::from(repo);
        detail["repoPath"] = Value::from(path);
    }
    revoked(&st, &parts, &me, &id, detail).await
}

pub fn routes(
    st: AccountGrantRevokeState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let mut t = Table::<Arc<AccountGrantRevokeState>>::new()
        .delete("/accounts/{id}/grants/{capability}", revoke);
    if st.by_id {
        t = t.delete("/accounts/{id}/grants/by-id/{grant}", revoke_one);
    }
    if st.clear_expired {
        t = t.delete(
            "/accounts/{id}/expired-grants",
            super::account_grants_expired::clear,
        );
    }
    let t = t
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
    fn repo_scope_normalizes_like_ts() {
        assert_eq!(
            normalize_repo_scope("Repo:Izagood/Harkroom"),
            "repo:izagood/harkroom"
        );
        assert_eq!(normalize_repo_scope("izagood/*"), "repo:izagood/*");
        assert_eq!(normalize_repo_scope("bad scope"), "bad scope");
        assert_eq!(normalize_repo_scope(""), "");
    }

    #[test]
    fn line_targets() {
        assert_eq!(line_target("repo.read", "repo:a/b"), None);
        assert_eq!(
            line_target("repo.merge", "repo:a/b").map(|x| x.1),
            Some("repo:a/b".to_string())
        );
        assert_eq!(line_target("tool.allow", "tool:not-a-uuid:Bash(ls)"), None);
        let ch = "0123abcd-0000-4000-8000-000000000000";
        let t = line_target("tool.allow", &format!("tool:{ch}:Bash(ls)")).unwrap();
        assert_eq!((t.0, t.2.as_deref()), ("tool", Some(ch)));
    }
}
