//! X5a — 에이전트 하네스 **집합** 설정(migration 244 `agent_harness`). 설계 최종판 X5 줄을 X5a·X5b·X5c 로 나눈 첫 판
//! (harkroom://message/2c37f12f-a8be-4171-b9e8-72fa38301450).
//!
//! - `GET /accounts/agents/{agentId}/harnesses` → `{harnesses: [첫 하네스, 더 돌릴 하네스 …]}` (자리 차례). 소유자·admin 만.
//! - `PUT /accounts/agents/{agentId}/harnesses` 본문 `{harnesses: [...]}` — 사람·**소유자**만. 자리 2 부터 통째로 바꾼다.
//!   - 첫 칸은 지금 `agent_config.harness` 와 같아야 한다(아니면 409 `primary_via_agent`). 첫 하네스를 바꾸는 길은 지금처럼
//!     에이전트 PATCH 하나다 — 정의 변경 감사·grant 정지가 거기 있다. 여기서 바꾸면 그 문을 비켜 간다.
//!   - 이름은 러너가 돌릴 수 있는 하네스(`RUNNABLE`)만, 겹치지 않게, 8개까지.
//!   - 하네스를 **더하면**(자리 2 부터, 앞 집합에 없던 것) 에이전트 PATCH 의 정의 변경과 같이 비밀 부여를 정지하고
//!     `secret.grant.suspended`(까닭 `definition_changed`, 칸 `harnesses`) 감사를 남긴다(X5b·security ①). 빼기만 하면 그대로.
//! - 이 표를 읽는 것은 하네스 집합 고르기(X5b, `HARKROOM_CRED_TIER=on` ∧ 권한일 때만 — `cred_tier::TIER_SQL_MULTI`)다.
//! - 권한은 [`AGENT_HARNESS_PRIVILEGES`] — 없으면 `main.rs` 가 이 줄을 붙이지 않는다(앱은 404 면 절을 그리지 않는다).
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, Body, record_audit};
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 풀에 있어야 하는 권한 — homelab GRANT 와 같아야 한다. `for update of c` 는 `agent_config` 의 UPDATE 칸 하나를 요구한다
/// (에이전트 PATCH 가 이미 쓰는 칸). 감사 줄(`audit_log` INSERT)은 이미 있는 쓰기 코어 권한이다.
pub const AGENT_HARNESS_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("agent_config.harness", "UPDATE"),
    ("agent_harness", "SELECT"),
    ("agent_harness", "INSERT"),
    ("agent_harness", "DELETE"),
    // X5b — 하네스를 더하면 비밀 부여 정지(에이전트 PATCH 와 같은 칸, 운영 역할에 이미 있다).
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("secret_grant.suspended_at", "UPDATE"),
    ("secret_grant.suspend_reason", "UPDATE"),
];

/// shared `RUNNABLE_HARNESSES` — 에이전트 PATCH 가 받는 목록과 같은 것을 쓴다.
pub const RUNNABLE: &[&str] = super::agent_create::HARNESSES;
/// 한 에이전트가 가질 수 있는 하네스 수(표의 `position between 1 and 16` 보다 좁다).
pub const MAX_HARNESSES: usize = 8;
const BODY_LIMIT: usize = 64 * 1024;

#[derive(Clone)]
pub struct AgentHarnessState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

/// 본문 `{harnesses: [...]}` 검사. 앞뒤 공백은 허락하지 않는다(이름은 고정 목록이다).
/// 첫 칸은 지금 첫 하네스와 같은지 [`save`] 가 본다 — 옛 에이전트의 첫 하네스가 목록 밖이어도 자리 2 를 고칠 수 있게 여기서는 길이만 본다.
pub fn parse(body: &Body) -> Option<Vec<String>> {
    let Body::Json(Value::Object(m)) = body else {
        return None;
    };
    let Some(Value::Array(a)) = m.get("harnesses") else {
        return None;
    };
    if a.is_empty() || a.len() > MAX_HARNESSES {
        return None;
    }
    let mut out: Vec<String> = Vec::with_capacity(a.len());
    for (i, v) in a.iter().enumerate() {
        let Value::String(s) = v else { return None };
        let known = if i == 0 {
            (1..=32).contains(&s.len()) && s.trim() == s
        } else {
            RUNNABLE.contains(&s.as_str())
        };
        if !known || out.iter().any(|x| x == s) {
            return None;
        }
        out.push(s.clone());
    }
    Some(out)
}

/// 쓰기를 막은 까닭 — 응답 코드와 같다.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    NotFound,
    OwnerOnly,
    /// 첫 칸이 지금 첫 하네스와 다르다. 지금 값을 같이 돌려준다.
    PrimaryViaAgent(String),
}

const OWNER_SQL: &str = "select c.owner_account_id::text, c.harness
 from account a join agent_config c on c.account_id = a.id
 where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
const LOCK_SQL: &str = "select c.owner_account_id::text, c.harness
 from account a join agent_config c on c.account_id = a.id
 where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null
 for update of c";
/// 자리 차례. 표에 줄이 없으면(244 앞에서 만든 줄이 어떤 까닭으로 빠졌을 때) 첫 하네스 하나로 본다.
pub const LIST_SQL: &str =
    "select h.harness from agent_harness h where h.agent_id = $1::uuid order by h.position";
/// 정지 까닭 — 에이전트 PATCH 와 같은 글자(앱·`exec_line_status` 가 이 글자로 「정의가 바뀌어 멈춤」을 보인다).
pub const SUSPEND_REASON: &str = "definition_changed";
const SUSPEND_ALL_SQL: &str = "update secret_grant set suspended_at = now(), suspend_reason = $2 where agent_id = $1::uuid and suspended_at is null";
const ANY_SUSPENDED_SQL: &str =
    "select 1 from secret_grant where agent_id = $1::uuid and suspended_at is not null limit 1";
const DROP_REST_SQL: &str = "delete from agent_harness where agent_id = $1::uuid and position > 1";
const PRIMARY_SQL: &str =
    "insert into agent_harness (agent_id, harness, position) values ($1::uuid, $2, 1)
 on conflict do nothing";
const ADD_SQL: &str = "insert into agent_harness (agent_id, harness, position)
 select $1::uuid, h, (n + 1)::int from unnest($2::text[]) with ordinality as t(h, n)";

/// 읽기 — 소유자 판정은 호출자 몫. 줄이 없으면 `primary` 하나.
pub async fn list(
    pool: &PgPool,
    agent_id: &str,
    primary: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<String> = sqlx::query_scalar(LIST_SQL)
        .bind(agent_id)
        .fetch_all(pool)
        .await?;
    Ok(if rows.is_empty() {
        vec![primary.to_owned()]
    } else {
        rows
    })
}

/// 쓰기 본체 — 사람 판정·본문 검사 뒤에 부른다. 첫 하네스 행을 잠근 채 자리 2 이후를 통째로 바꾼다
/// (같은 때 PATCH 가 첫 하네스를 바꾸면 그 트리거와 엇갈리지 않게).
pub async fn save(
    pool: &PgPool,
    me_id: &str,
    agent_id: &str,
    harnesses: &[String],
) -> Result<Result<Saved, Refusal>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row: Option<(Option<String>, String)> = sqlx::query_as(LOCK_SQL)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((owner, primary)) = row else {
        return Ok(Err(Refusal::NotFound));
    };
    if owner.as_deref() != Some(me_id) {
        return Ok(Err(Refusal::OwnerOnly));
    }
    if harnesses.first().map(String::as_str) != Some(primary.as_str()) {
        return Ok(Err(Refusal::PrimaryViaAgent(primary)));
    }
    let before: Vec<String> = sqlx::query_scalar(LIST_SQL)
        .bind(agent_id)
        .fetch_all(&mut *tx)
        .await?;
    let added = added_of(&before, &primary, harnesses);
    // X5b·security — 하네스를 **더하면** 정의 변경이다(다른 하네스는 샌드박스·설정 읽기·readonly 강제가 다르다). 에이전트 PATCH 의
    // `definition_changed` 와 같이 비밀 부여를 정지한다 — 같은 tx 라 표가 바뀌었는데 부여가 살아 있는 틈이 없다. 빼기만 하면 그대로.
    let mut suspended = 0;
    let mut any_suspended = false;
    if !added.is_empty() {
        use super::exec_key_guard as guard;
        // 이 길은 사람 세션의 소유자만 온다(`put` 이 거른다) — PATCH 의 K3 규칙과 같다.
        let q = if guard::keeps_entered(guard::enabled(), true, &["harnesses"]) {
            sqlx::query(guard::SUSPEND_KEEP_ENTERED_SQL)
                .bind(agent_id)
                .bind(SUSPEND_REASON)
                .bind(me_id)
        } else {
            sqlx::query(SUSPEND_ALL_SQL)
                .bind(agent_id)
                .bind(SUSPEND_REASON)
        };
        suspended = q.execute(&mut *tx).await?.rows_affected();
        any_suspended = suspended > 0
            || sqlx::query_scalar::<_, i32>(ANY_SUSPENDED_SQL)
                .bind(agent_id)
                .fetch_optional(&mut *tx)
                .await?
                .is_some();
    }
    sqlx::query(DROP_REST_SQL)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(PRIMARY_SQL)
        .bind(agent_id)
        .bind(&primary)
        .execute(&mut *tx)
        .await?;
    let rest: Vec<String> = harnesses[1..].to_vec();
    if !rest.is_empty() {
        sqlx::query(ADD_SQL)
            .bind(agent_id)
            .bind(&rest)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Ok(Saved {
        harnesses: harnesses.to_vec(),
        added,
        suspended,
        any_suspended,
    }))
}

/// 쓰기 결과.
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    pub harnesses: Vec<String>,
    /// 새로 더한 하네스(자리 2 부터, 앞 집합에 없던 것). 비어 있지 않으면 비밀 부여를 정지했다.
    pub added: Vec<String>,
    /// 이번에 정지한 부여 수.
    pub suspended: u64,
    /// 정지된 부여가 하나라도 있나(이번 것·앞서 정지된 것) — PATCH 와 같이 이때 감사 줄을 남긴다.
    pub any_suspended: bool,
}

/// 더한 하네스(순수) — 새 집합의 자리 2 부터 중 앞 집합(없으면 첫 하네스 하나)에 없던 것. 순서는 새 집합 차례.
pub fn added_of(before: &[String], primary: &str, after: &[String]) -> Vec<String> {
    let had = |h: &str| {
        if before.is_empty() {
            h == primary
        } else {
            before.iter().any(|b| b == h)
        }
    };
    after.iter().skip(1).filter(|h| !had(h)).cloned().collect()
}

fn ok_json(list: &[String]) -> Response {
    (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        json!({ "harnesses": list }).to_string(),
    )
        .into_response()
}

/// `GET /accounts/agents/{agentId}/harnesses`.
pub async fn get(
    State(st): State<Arc<AgentHarnessState>>,
    RequireAccount(me, _): RequireAccount,
    Path(agent_id): Path<String>,
) -> Response {
    if !is_zod_uuid(&agent_id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    let row: Option<(Option<String>, String)> = match sqlx::query_as(OWNER_SQL)
        .bind(&agent_id)
        .fetch_optional(&st.write)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let Some((owner, primary)) = row else {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    };
    if !me.is_admin && owner.as_deref() != Some(me.id.as_str()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "owner_only",
            "이 에이전트의 소유자만 본다",
        );
    }
    match list(&st.write, &agent_id, &primary).await {
        Ok(l) => ok_json(&l),
        Err(e) => internal(e),
    }
}

/// `PUT /accounts/agents/{agentId}/harnesses`.
pub async fn put(
    State(st): State<Arc<AgentHarnessState>>,
    RequireAccount(me, _): RequireAccount,
    Path(agent_id): Path<String>,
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
    if !is_zod_uuid(&agent_id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid",
        );
    }
    if me.kind != "human" {
        return json_err(
            StatusCode::FORBIDDEN,
            "human_only",
            "하네스 집합은 사람이 정한다",
        );
    }
    let Some(harnesses) = parse(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "invalid body");
    };
    let saved = match save(&st.write, &me.id, &agent_id, &harnesses).await {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let saved = match saved {
        Ok(l) => l,
        Err(Refusal::NotFound) => {
            return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
        }
        Err(Refusal::OwnerOnly) => {
            return json_err(
                StatusCode::FORBIDDEN,
                "owner_only",
                "이 에이전트의 소유자만 정한다",
            );
        }
        Err(Refusal::PrimaryViaAgent(p)) => {
            return (
                StatusCode::CONFLICT,
                [(
                    axum::http::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )],
                json!({ "error": "primary_via_agent",
                    "message": "첫 하네스는 에이전트 설정의 하네스 칸에서 바꾼다", "primary": p })
                .to_string(),
            )
                .into_response();
        }
    };
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    record_audit(
        &st.write,
        AuditEntry {
            action: "agent.harnesses.set",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&agent_id),
            ip: ip.as_deref(),
            detail: json!({ "harnesses": saved.harnesses, "added": saved.added }),
        },
    )
    .await;
    if saved.any_suspended {
        record_audit(
            &st.write,
            AuditEntry {
                action: "secret.grant.suspended",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&agent_id),
                ip: ip.as_deref(),
                detail: json!({ "reason": SUSPEND_REASON, "fields": ["harnesses"],
                    "suspended": saved.suspended, "added": saved.added }),
            },
        )
        .await;
    }
    ok_json(&saved.harnesses)
}

pub fn routes(
    st: AgentHarnessState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AgentHarnessState>>::new()
        .get("/accounts/agents/{agentId}/harnesses", get)
        .put("/accounts/agents/{agentId}/harnesses", put)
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
    #[test]
    fn added_is_only_new_rest_harnesses() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            added_of(
                &v(&["claude-code"]),
                "claude-code",
                &v(&["claude-code", "codex"])
            ),
            v(&["codex"])
        );
        assert!(
            added_of(
                &v(&["claude-code", "codex", "pi"]),
                "claude-code",
                &v(&["claude-code", "pi"])
            )
            .is_empty(),
            "빼기만 하면 더한 것 없음"
        );
        assert!(
            added_of(
                &v(&["claude-code", "pi", "codex"]),
                "claude-code",
                &v(&["claude-code", "codex", "pi"])
            )
            .is_empty(),
            "차례만 바꾸면 더한 것 없음"
        );
        assert_eq!(
            added_of(&[], "claude-code", &v(&["claude-code", "opencode"])),
            v(&["opencode"]),
            "줄이 없으면 첫 하네스 하나로 본다"
        );
    }

    use super::*;

    fn b(v: Value) -> Body {
        Body::Json(v)
    }

    #[test]
    fn parse_takes_runnable_unique_ordered_names() {
        assert_eq!(
            parse(&b(json!({ "harnesses": ["claude-code", "codex"] }))),
            Some(vec!["claude-code".into(), "codex".into()])
        );
        assert_eq!(parse(&b(json!({ "harnesses": [] }))), None);
        assert_eq!(parse(&b(json!({ "harnesses": ["codex", "codex"] }))), None);
        assert_eq!(
            parse(&b(json!({ "harnesses": ["claude-code", "gemini"] }))),
            None
        );
        assert_eq!(
            parse(&b(json!({ "harnesses": ["claude-code", " codex"] }))),
            None
        );
        assert_eq!(parse(&b(json!({ "harnesses": [" codex"] }))), None);
        // 첫 칸은 지금 첫 하네스면 목록 밖이어도 된다(판정은 save).
        assert_eq!(
            parse(&b(json!({ "harnesses": ["gemini", "codex"] }))),
            Some(vec!["gemini".into(), "codex".into()])
        );
        assert_eq!(parse(&b(json!({ "harnesses": [1] }))), None);
        assert_eq!(parse(&b(json!({ "harnesses": "codex" }))), None);
        assert_eq!(parse(&Body::None), None);
        let nine: Vec<&str> = RUNNABLE
            .iter()
            .cycle()
            .take(MAX_HARNESSES + 1)
            .copied()
            .collect();
        assert_eq!(parse(&b(json!({ "harnesses": nine }))), None);
    }
}
