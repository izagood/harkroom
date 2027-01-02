//! S5.4 — 에이전트 지우기. TS `routes/accountRoutes.ts` 의 `DELETE /accounts/agents/:id` 와 `services/agents.ts` 의
//! `deleteAgentAccount` 를 옮긴다.
//!
//! - 순서는 TS 와 같다: `requireCap('agent.manage', {kind:'agent', param:'id'})`(401·403) → 경로 zod(400) →
//!   지우지 않은 에이전트인가(404 `no such agent`) → 한 트랜잭션(사진 칸 비우기·묘비 이름·PAT 거두기·팀원·자동멘션·배정·
//!   비밀 grant 정지·호출자·대리·MCP·대기 wake 취소·기억·푸시 기기) → 옛 사진 파일 정리 → `avatar.changed` →
//!   감사 `agent.deleted {handle, revokedPats}` → 204.
//! - K2c: 같은 tx 에서 이 에이전트만 쓰던 「키 넣기」 줄의 키(비밀)를 같이 지운다(`exec_key_remove::drop_for_agent`) —
//!   그 권한이 없으면 건너뛴다. 감사에 `keysDeleted`(수)만 더한다.
//! - 같은 tx 에서 이 에이전트의 사용 허용 줄을 거둔다([`super::use_grant_revoke`]).
//! - 쓰기 권한은 [`AGENT_DELETE_PRIVILEGES`] — 없으면 `main.rs` 가 이 줄을 붙이지 않아 TS 에 남는다.
use super::attachment_store::LocalStorage;
use crate::auth::Auth;
use crate::directory::{internal, json_err};
use crate::perm::{Target, TargetKind, require_cap};
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, emit_event, record_audit};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;

pub const AGENT_DELETE_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.handle", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("account.avatar_attachment_id", "SELECT"),
    ("account.avatar_source_attachment_id", "SELECT"),
    ("account.deleted_at", "UPDATE"),
    ("account.disabled_at", "UPDATE"),
    ("account.handle", "UPDATE"),
    ("account.avatar_attachment_id", "UPDATE"),
    ("account.avatar_source_attachment_id", "UPDATE"),
    ("account.avatar_crop", "UPDATE"),
    ("agent_team.name", "SELECT"),
    ("handle_group.handle", "SELECT"),
    ("pat.account_id", "SELECT"),
    ("pat.revoked_at", "SELECT"),
    ("pat.label", "SELECT"),
    ("pat.revoked_at", "UPDATE"),
    ("agent_team_member", "DELETE"),
    ("agent_team_member.agent_account_id", "SELECT"),
    ("channel_auto_mention", "DELETE"),
    ("channel_auto_mention.agent_account_id", "SELECT"),
    ("agent_assignment", "DELETE"),
    ("agent_assignment.agent_id", "SELECT"),
    // 지운 배정의 오퍼레이터 — 그 오퍼레이터에 `unassign` 을 보낸다.
    ("agent_assignment.operator_id", "SELECT"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
    ("agent_invoker", "DELETE"),
    ("agent_invoker.agent_id", "SELECT"),
    ("agent_owner_delegate", "DELETE"),
    ("agent_owner_delegate.agent_id", "SELECT"),
    ("agent_owner_delegate.delegate_id", "SELECT"),
    ("agent_mcp_server", "DELETE"),
    ("agent_mcp_server.agent_id", "SELECT"),
    ("agent_wake.account_id", "SELECT"),
    ("agent_wake.fired_at", "SELECT"),
    ("agent_wake.canceled_at", "SELECT"),
    ("agent_wake.canceled_at", "UPDATE"),
    ("agent_memory", "DELETE"),
    ("agent_memory.account_id", "SELECT"),
    ("push_device", "DELETE"),
    ("push_device.account_id", "SELECT"),
    // 옛 사진 정리(`releaseAvatarFiles`).
    ("attachment", "DELETE"),
    ("attachment.id", "SELECT"),
    ("attachment.message_id", "SELECT"),
    ("attachment.storage_key", "SELECT"),
    ("workspace_profile.icon_attachment_id", "SELECT"),
    ("artifact_version.attachment_id", "SELECT"),
    ("artifact_version.cover_attachment_id", "SELECT"),
    ("event_outbox", "INSERT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

pub struct AgentDeleteState {
    pub write: PgPool,
    pub storage: LocalStorage,
    pub trust: Arc<TrustProxy>,
}

pub(crate) const DELETED_HANDLE_PREFIX: &str = "deleted-";

/// `freeDeletedHandle` — 묘비 이름. 앞 8자, 겹치면 24자, 그래도 겹치면 난수 12바이트.
pub(crate) async fn free_deleted_handle(
    tx: &mut sqlx::PgConnection,
    id: &str,
) -> Result<String, sqlx::Error> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    for n in [8usize, 24] {
        let cand = format!("{DELETED_HANDLE_PREFIX}{}", &hex[..n.min(hex.len())]);
        let taken: Option<i32> = sqlx::query_scalar(
            "select 1 from account where lower(handle) = lower($1) and id <> $2::uuid \
             union all select 1 from agent_team where lower(name) = lower($1) \
             union all select 1 from handle_group where lower(handle) = lower($1)",
        )
        .bind(&cand)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if taken.is_none() {
            return Ok(cand);
        }
    }
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).expect("os random");
    Ok(format!("{DELETED_HANDLE_PREFIX}{}", hex::encode(b)))
}

#[derive(Debug)]
pub struct Removed {
    handle: String,
    revoked_pats: Vec<String>,
    avatar_ids: Vec<Option<String>>,
    /// 지워진 배정의 오퍼레이터(없었으면 빈 목록).
    operator_ids: Vec<String>,
    /// 같이 지운 「키 넣기」 키 수(K2c — 꺼져 있으면 0).
    keys_deleted: u64,
}

impl Removed {
    /// 감사에 적을 것.
    pub(super) fn detail(&self) -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::from_iter([
            ("handle".to_owned(), json!(self.handle)),
            ("revokedPats".to_owned(), json!(self.revoked_pats)),
            ("keysDeleted".to_owned(), json!(self.keys_deleted)),
        ])
    }

    /// 지우기 전 이름.
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// 같이 지운 「키 넣기」 키 수.
    pub fn keys_deleted(&self) -> u64 {
        self.keys_deleted
    }
}

/// `deleteAgentAccount` — 없거나 이미 지웠으면 `None`.
async fn delete_agent_account(
    pool: &PgPool,
    id: &str,
    by_id: Option<&str>,
) -> Result<Option<Removed>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let removed = delete_in(&mut tx, id, by_id).await?;
    tx.commit().await?;
    Ok(removed)
}

/// 목록 잠금들은 계정 행 잠금보다 먼저 잡는다(넣기와 같은 순서). 「키 넣기」가 꺼져 있으면 그 잠금은 없다. 같은 tx 에서 다시 불러도 된다.
pub(super) async fn lock(tx: &mut sqlx::PgConnection, id: &str) -> Result<(), sqlx::Error> {
    super::use_grant_revoke::lock(&mut *tx).await?;
    super::exec_key_remove::lock_agent(tx, id).await
}

/// 같은 일을 부르는 쪽의 트랜잭션에서 한다. 커밋한 뒤 [`after_delete`] 를 부른다.
pub(super) async fn delete_in(
    tx: &mut sqlx::PgConnection,
    id: &str,
    by_id: Option<&str>,
) -> Result<Option<Removed>, sqlx::Error> {
    lock(&mut *tx, id).await?;
    let handle: Option<String> = sqlx::query_scalar(
        "select handle from account where id = $1::uuid and kind = 'agent' and deleted_at is null",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(handle) = handle else {
        return Ok(None);
    };
    // 외부 실행 에이전트면 봇·허용 줄을 계정 줄보다 먼저 잠그고 토큰·웹훅 값·허용을 거둔다 — 답 쓰기가 봇 → 계정 순서로 잠근다.
    super::external_admin::close_on_delete(&mut *tx, id).await?;
    let pics: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "select avatar_attachment_id::text, avatar_source_attachment_id::text from account \
          where id = $1::uuid for update",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let tombstone = free_deleted_handle(&mut *tx, id).await?;
    sqlx::query(
        "update account set deleted_at = now(), disabled_at = coalesce(disabled_at, now()), handle = $2, \
                avatar_attachment_id = null, avatar_source_attachment_id = null, avatar_crop = null \
          where id = $1::uuid",
    )
    .bind(id)
    .bind(&tombstone)
    .execute(&mut *tx)
    .await?;
    let revoked_pats: Vec<String> = sqlx::query_scalar(
        "update pat set revoked_at = now() where account_id = $1::uuid and revoked_at is null returning label",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let operator_ids: Vec<String> = sqlx::query_scalar(
        "delete from agent_assignment where agent_id = $1::uuid returning operator_id::text",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for sql in [
        "delete from agent_team_member where agent_account_id = $1::uuid",
        "delete from channel_auto_mention where agent_account_id = $1::uuid",
        "update secret_grant set suspended_at = now(), suspend_reason = 'agent_deleted' \
          where agent_id = $1::uuid and suspended_at is null",
        "delete from agent_invoker where agent_id = $1::uuid",
        "delete from agent_owner_delegate where agent_id = $1::uuid or delegate_id = $1::uuid",
        "delete from agent_mcp_server where agent_id = $1::uuid",
        "update agent_wake set canceled_at = now() \
          where account_id = $1::uuid and fired_at is null and canceled_at is null",
        "delete from agent_memory where account_id = $1::uuid",
        "delete from push_device where account_id = $1::uuid",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    super::use_grant_revoke::revoke_agent(&mut *tx, id, by_id).await?;
    super::agent_role::close_on_delete(&mut *tx, id, by_id).await?;
    // K2c — 이 에이전트만 쓰던 「키 넣기」 줄은 키(비밀)까지 같이 지운다. 다른 목록이 쓰는 줄은 남는다.
    let keys_deleted = super::exec_key_remove::drop_for_agent(&mut *tx, id).await?;
    let (a, s) = pics.unwrap_or((None, None));
    Ok(Some(Removed {
        handle,
        revoked_pats,
        avatar_ids: vec![a, s],
        operator_ids,
        keys_deleted,
    }))
}

/// 에이전트를 지우고 사용 중지와 같은 길로 거둔다([`super::agent_disable::withdraw`]) — `by` 는 지운 사람의 handle,
/// `by_id` 는 그 계정 id(거둔 사용 허용 줄에 적는다).
/// 없거나 이미 지웠으면 `None`.
pub async fn remove_agent(
    pool: &PgPool,
    id: &str,
    by: &str,
    by_id: Option<&str>,
) -> Result<Option<Removed>, sqlx::Error> {
    let removed = delete_agent_account(pool, id, by_id).await?;
    if let Some(r) = &removed {
        put_away(pool, id, by, r).await;
    }
    Ok(removed)
}

async fn put_away(pool: &PgPool, id: &str, by: &str, r: &Removed) {
    // 허용 줄이 있는 기기까지 거두므로, 허용 표 맞추기(그 줄들을 지운다)는 그 뒤다.
    super::agent_disable::withdraw(pool, id, by, r.operator_ids.clone()).await;
    super::device_allow::sync(Some(id));
}

/// [`delete_in`] 을 커밋한 뒤의 일 — 도는 러너를 거두고, 옛 사진을 정리한다. 감사는 부르는 쪽이 그 트랜잭션에서 적는다.
pub(super) async fn after_delete(
    pool: &PgPool,
    storage: &LocalStorage,
    id: &str,
    by: &str,
    removed: &Removed,
) {
    put_away(pool, id, by, removed).await;
    tidy(pool, storage, id, removed).await;
}

/// `DELETE /accounts/agents/{id}`.
pub async fn delete_agent(
    State(st): State<Arc<AgentDeleteState>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let target = Target {
        kind: TargetKind::Agent,
        id: &id,
    };
    let actor = match require_cap(&st.write, &auth, "agent.manage", Some(target)).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !crate::lists::is_zod_uuid(&id) {
        // 문구는 TS(zod 오류 JSON)와 다르다 — 대조는 상태·코드만 본다.
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    // 지우기부터 감사까지 한 일이다 — 요청이 끊겨도 끝까지 간다.
    let job = async move { delete_and_record(&st, &id, &actor, ip).await };
    match super::agent_disable::detached(job).await {
        Some(Ok(true)) => StatusCode::NO_CONTENT.into_response(),
        Some(Ok(false)) => json_err(StatusCode::NOT_FOUND, "not_found", "no such agent"),
        Some(Err(e)) => internal(e),
        None => json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        ),
    }
}

/// 지우고, 거두고, 옛 사진을 정리한다. 감사는 부르는 쪽이 그 트랜잭션에서 적는다. 없거나 이미 지웠으면 `false`.
async fn delete_and_record(
    st: &AgentDeleteState,
    id: &str,
    actor: &crate::auth::Account,
    ip: Option<String>,
) -> Result<bool, sqlx::Error> {
    let Some(removed) = remove_agent(&st.write, id, &actor.handle, Some(&actor.id)).await? else {
        return Ok(false);
    };
    tidy(&st.write, &st.storage, id, &removed).await;
    record_audit(
        &st.write,
        AuditEntry {
            action: "agent.deleted",
            actor_id: Some(&actor.id),
            actor_handle: Some(&actor.handle),
            target: Some(id),
            ip: ip.as_deref(),
            detail: serde_json::Value::Object(removed.detail()),
        },
    )
    .await;
    Ok(true)
}

async fn tidy(write: &PgPool, storage: &LocalStorage, id: &str, removed: &Removed) {
    super::avatar_write::release_files(write, storage, removed.avatar_ids.clone()).await;
    let ev = json!({ "type": "avatar.changed", "accountId": id, "avatarAttachmentId": null });
    match write.acquire().await {
        Ok(mut conn) => {
            if let Err(e) = emit_event(&mut conn, &ev).await {
                eprintln!(
                    "front: avatar.changed event failed: {}",
                    crate::db_trace::kind(&e)
                );
            }
        }
        Err(e) => eprintln!(
            "front: avatar.changed event failed: {}",
            crate::db_trace::kind(&e)
        ),
    }
}

pub fn routes(
    st: AgentDeleteState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AgentDeleteState>>::new()
        .delete("/accounts/agents/{id}", delete_agent)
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
    fn privileges_cover_release() {
        for p in [
            ("attachment", "DELETE"),
            ("event_outbox", "INSERT"),
            ("pat.revoked_at", "UPDATE"),
        ] {
            assert!(AGENT_DELETE_PRIVILEGES.contains(&p), "{p:?}");
        }
    }

    // 지운 에이전트의 러너는 기다리지 않고 거둔다 — 프레임은 오퍼레이터가 아는 `unassign` 꼴이어야 한다.
    #[test]
    fn unassign_frame_is_a_known_server_frame_without_drain() {
        let f = crate::core::agent_disable::unassign_frame("00000000-0000-4000-8000-000000000001");
        assert_eq!(f["type"], "unassign");
        assert_eq!(f["drain"], false);
        assert!(crate::core::operator_hub::parse_server_frame(&f.to_string()).is_some());
        assert!(AGENT_DELETE_PRIVILEGES.contains(&("agent_assignment.operator_id", "SELECT")));
    }
}
