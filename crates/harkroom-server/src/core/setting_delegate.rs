//! 설정을 바꿔도 되는 에이전트의 지정(`setting_delegate`, 324) — 주기·거두기·목록. 스위치 `HARKROOM_SETTING_CHANGE`(기본 꺼짐).
//!
//! - 지정은 그 에이전트의 **소유자**가 로그인한 앱에서만 준다. 에이전트와 API 토큰은 이 길에 닿지 못하고, MCP 도구는 없다.
//! - 거두기는 소유자, 지정한 사람, 관리자가 한다. 스위치가 꺼져 있어도 거둘 수 있다.
//! - 지정된 에이전트가 무엇을 바꿀 수 있나는 [`super::setting_judge`] 가, 바꾼 기록은 [`super::setting_change`] 가 맡는다.
//! - 표나 권한이 없으면 `main.rs` 가 이 줄들을 붙이지 않고 [`enable`] 도 부르지 않는다 — 그러면 [`on`] 은 늘 거짓이다.
use super::shared_instructions::human_session;
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, record_audit};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 지정·판정·기록이 쓰는 권한.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("setting_delegate", "SELECT"),
    ("setting_delegate", "INSERT"),
    ("setting_delegate.revoked_at", "UPDATE"),
    ("setting_delegate.revoked_by", "UPDATE"),
    ("setting_change", "SELECT"),
    ("setting_change", "INSERT"),
    ("account", "SELECT"),
    ("account_grant", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("automation", "SELECT"),
    ("workspace_skill", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 표와 권한이 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

/// 지금 에이전트가 설정을 바꿀 수 있는가.
pub fn on() -> bool {
    READY.load(Ordering::Acquire) && super::switches::read(&super::switches::SETTING_CHANGE) == "on"
}

pub struct DelegateState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

fn admin(me: &Account) -> bool {
    me.role == "owner" || me.role == "admin"
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    json_err(status, code, message)
}

fn needs_human() -> Response {
    refuse(
        StatusCode::FORBIDDEN,
        "human_session_required",
        "only a signed-in human can manage which agents may change settings",
    )
}

fn not_an_agent() -> Response {
    refuse(StatusCode::NOT_FOUND, "not_found", "no such agent")
}

/// 살아 있는 에이전트 `$1` 의 소유자. 행이 없으면 그런 에이전트가 없다.
const OWNER_SQL: &str = "select c.owner_account_id::text from account a join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";

/// 소유자가 바뀌기 전에 남이 준 줄 — 새 소유자가 지정할 때 닫는다.
const CLOSE_STALE_SQL: &str = "update setting_delegate set revoked_at = now(), revoked_by = $2::uuid \
      where agent_id = $1::uuid and revoked_at is null and granted_by <> $2::uuid returning id::text";

const GIVE_SQL: &str = "insert into setting_delegate (agent_id, granted_by) values ($1::uuid, $2::uuid) \
      on conflict (agent_id) where revoked_at is null do nothing returning id::text";

const REVOKE_SQL: &str = "update setting_delegate d set revoked_at = now(), revoked_by = $2::uuid \
      where d.agent_id = $1::uuid and d.revoked_at is null \
        and ($3 or d.granted_by = $2::uuid or exists (select 1 from agent_config c \
              where c.account_id = d.agent_id and c.owner_account_id = $2::uuid)) \
      returning d.id::text";

/// 관리자는 전부, 그 밖의 사람은 자기가 지정했거나 자기 소유인 에이전트만. `live` 가 거짓이면 판정이 쓰지 않는 줄이다(소유자가 바뀜 등).
const LIST_SQL: &str = "select d.agent_id::text, d.granted_by::text, \
            to_char(d.granted_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
            coalesce(c.owner_account_id = d.granted_by and a.deleted_at is null and g.kind = 'human' \
              and g.role <> 'guest' and g.deleted_at is null and g.disabled_at is null, false) \
       from setting_delegate d join account a on a.id = d.agent_id join account g on g.id = d.granted_by \
       left join agent_config c on c.account_id = d.agent_id \
      where d.revoked_at is null and ($2 or d.granted_by = $1::uuid or c.owner_account_id = $1::uuid) \
      order by d.granted_at, d.id";

async fn list(
    State(st): State<Arc<DelegateState>>,
    RequireAccount(me, auth): RequireAccount,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    let rows: Result<Vec<(String, String, String, bool)>, _> = sqlx::query_as(LIST_SQL)
        .bind(&me.id)
        .bind(admin(&me))
        .fetch_all(&st.write)
        .await;
    match rows {
        Err(e) => internal(e),
        Ok(rows) => {
            let delegates: Vec<Value> = rows
                .into_iter()
                .map(|(agent, by, at, live)| {
                    json!({ "agentId": agent, "grantedBy": by, "grantedAt": at, "live": live })
                })
                .collect();
            json_ok(json!({ "enabled": on(), "delegates": delegates }).to_string())
        }
    }
}

async fn give_tx(pool: &PgPool, agent: &str, me: &str) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let stale: Vec<String> = sqlx::query_scalar(CLOSE_STALE_SQL)
        .bind(agent)
        .bind(me)
        .fetch_all(&mut *tx)
        .await?;
    for d in &stale {
        super::setting_card::close_of_delegate(&mut tx, d, me).await?;
    }
    let id = sqlx::query_scalar(GIVE_SQL)
        .bind(agent)
        .bind(me)
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

/// 지정을 거두고, 그 지정으로 기다리던 승인 카드를 닫는다.
async fn revoke_tx(pool: &PgPool, agent: &str, me: &Account) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let gone: Option<String> = sqlx::query_scalar(REVOKE_SQL)
        .bind(agent)
        .bind(&me.id)
        .bind(admin(me))
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(d) = &gone {
        super::setting_card::close_of_delegate(&mut tx, d, &me.id).await?;
    }
    tx.commit().await?;
    Ok(gone)
}

async fn audit(st: &DelegateState, me: &Account, ip: Option<&str>, action: &str, agent: &str) {
    record_audit(
        &st.write,
        AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(agent),
            ip,
            detail: json!({}),
        },
    )
    .await;
}

async fn give(
    State(st): State<Arc<DelegateState>>,
    Path(agent): Path<String>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !on() {
        return refuse(
            StatusCode::CONFLICT,
            "setting_change_off",
            "changing settings through an agent is turned off on this server",
        );
    }
    if !is_zod_uuid(&agent) {
        return not_an_agent();
    }
    let owner: Option<Option<String>> = match sqlx::query_scalar(OWNER_SQL)
        .bind(&agent)
        .fetch_optional(&st.write)
        .await
    {
        Ok(o) => o,
        Err(e) => return internal(e),
    };
    match owner {
        None => return not_an_agent(),
        Some(o) if o.as_deref() != Some(me.id.as_str()) || me.role == "guest" => {
            return refuse(
                StatusCode::FORBIDDEN,
                "forbidden",
                "only the agent's owner can let it change settings",
            );
        }
        Some(_) => {}
    }
    let given = match give_tx(&st.write, &agent, &me.id).await {
        Ok(g) => g,
        Err(e) => return internal(e),
    };
    if given.is_some() {
        let (parts, _) = req.into_parts();
        let ip = crate::writes_settings::ip_of(&parts, &st.trust);
        audit(&st, &me, ip.as_deref(), "setting_delegate.given", &agent).await;
    }
    json_ok(json!({ "agentId": agent, "grantedBy": me.id }).to_string())
}

async fn revoke(
    State(st): State<Arc<DelegateState>>,
    Path(agent): Path<String>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !is_zod_uuid(&agent) {
        return not_an_agent();
    }
    let gone = match revoke_tx(&st.write, &agent, &me).await {
        Ok(g) => g,
        Err(e) => return internal(e),
    };
    // 없는 지정과 거둘 수 없는 지정을 가르지 않는다.
    if gone.is_none() {
        return refuse(
            StatusCode::NOT_FOUND,
            "not_found",
            "there is no such permission that you can revoke",
        );
    }
    let (parts, _) = req.into_parts();
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    audit(&st, &me, ip.as_deref(), "setting_delegate.revoked", &agent).await;
    json_ok(json!({ "agentId": agent }).to_string())
}

pub fn routes(
    st: DelegateState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<DelegateState>>::new()
        .get("/setting-delegates", list)
        .put("/accounts/{id}/setting-delegate", give)
        .delete("/accounts/{id}/setting-delegate", revoke)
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
