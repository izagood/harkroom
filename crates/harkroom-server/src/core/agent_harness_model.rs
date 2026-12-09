//! H8(H0 D4) — 하네스별 기본 모델·effort(`agent_harness.model·effort`, migration 248) 읽기·쓰기.
//! 설계: H0 최종 시안 harkroom://message/34c873f7-2385-40ce-9ba3-a65ed17247e2 (H8 줄).
//!
//! - `GET /accounts/agents/{agentId}/harness-models` → `{primary, harnesses: [{harness, model, effort}]}` (자리 차례).
//!   소유자·admin 만. 표에 줄이 없으면 기본 하네스 하나(모델 칸 비움).
//! - `PUT /accounts/agents/{agentId}/harness-models/{harness}` 본문 `{model, effort}`(문자열 또는 null — null·빈 글자는 「하네스 기본」).
//!   사람·**소유자**만.
//!   - 그 하네스가 이 에이전트의 하네스 집합(`agent_harness`)에 있어야 한다(아니면 404 `harness_not_in_set`). 집합은 허용 줄에서
//!     저절로 맞춰진다(H1 D3) — 이 길로 집합이 넓어지지 않는다.
//!   - **기본 하네스는 이 길로 바꾸지 않는다**(409 `primary_via_agent`). 기본 하네스의 모델은 에이전트 설정의 모델 칸
//!     (`agent_config.model`)이 정한다 — 같은 값을 두 곳에 두면 `lease_model` 차례(하네스 행 → 기본 하네스면 에이전트 기본)에서
//!     어느 쪽이 이기는지 사람이 헷갈린다.
//!   - 값은 `thread_model_set` 과 같은 모양(400 `bad_model_value`), 그리고 **허용 모델 목록 안**에서만: 그 에이전트의 턴을 받을 수
//!     있는 기기들이 그 하네스로 밝힌 목록의 교집합(`offered_models`, 400 `model_not_offered`·`effort_not_offered`).
//!     아는 기기가 없으면 좁히지 않는다(스레드 모델 고르기와 같다).
//!   - 감사 `agent.harness_model.set`.
//! - 이 칸을 읽는 것은 임대 모델 고르기(`lease_model`, H3)다. 러너가 `lease.model` 로 짓는 것은 H6.
//! - 권한은 [`AGENT_HARNESS_MODEL_PRIVILEGES`] — 없으면 `main.rs` 가 이 줄을 붙이지 않는다(앱은 404 면 절을 그리지 않는다).
use super::mcp::model_options::offered_models;
use super::thread_model_set::{
    EFFORT_MAX, MODEL_ID_MAX, axis_valid, clean_axis, offered_verdict, parse_body,
};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, record_audit};
use axum::body::to_bytes;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 풀에 있어야 하는 권한 — homelab GRANT 와 같아야 한다(migration 248 머리 주석의 GRANT + 허용 모델 목록 읽기).
pub const AGENT_HARNESS_MODEL_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("agent_harness.agent_id", "SELECT"),
    ("agent_harness.harness", "SELECT"),
    ("agent_harness.position", "SELECT"),
    ("agent_harness.model", "SELECT"),
    ("agent_harness.effort", "SELECT"),
    ("agent_harness.model", "UPDATE"),
    ("agent_harness.effort", "UPDATE"),
    // 허용 모델 목록(MO5 `offered_models`) — 스레드 모델 고르기와 같은 칸.
    ("agent_assignment.agent_id", "SELECT"),
    ("agent_assignment.operator_id", "SELECT"),
    ("operator_capability.operator_id", "SELECT"),
    ("operator_capability.body", "SELECT"),
    ("operator_capability.seen_at", "SELECT"),
    ("audit_log", "INSERT"),
];

const BODY_LIMIT: usize = 16 * 1024;

#[derive(Clone)]
pub struct AgentHarnessModelState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

const OWNER_SQL: &str = "select c.owner_account_id::text, c.harness
 from account a join agent_config c on c.account_id = a.id
 where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
const LIST_SQL: &str = "select h.harness, h.model, h.effort from agent_harness h \
 where h.agent_id = $1::uuid order by h.position";
/// 집합 안의 그 하네스만 고친다 — 0행이면 집합 밖(404). 소유 확인도 같은 문장에 묶는다(security n3 — 앞의
/// `owner_of` 와 이 UPDATE 사이에 소유자가 넘어가면 옛 소유자가 한 번 쓸 수 있었다). 그 틈에 걸리면 0행이라 404 로 끝난다.
const UPDATE_SQL: &str = "update agent_harness set model = $3, effort = $4 \
 where agent_id = $1::uuid and harness = $2 \
 and exists(select 1 from agent_config where account_id = $1::uuid and owner_account_id = $5::uuid) \
 returning harness";

/// 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub harness: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

fn row_json(r: &Row) -> Value {
    json!({ "harness": r.harness, "model": r.model, "effort": r.effort })
}

/// 읽은 행 → 답 줄(순수). 줄이 없으면 기본 하네스 하나, 기본 하네스 행이 빠졌으면 맨 앞에 넣는다(`agent_harness::list` 와 같다).
pub fn rows_with_primary(primary: &str, rows: Vec<Row>) -> Vec<Row> {
    if rows.iter().any(|r| r.harness == primary) {
        return rows;
    }
    let mut out = vec![Row {
        harness: primary.to_owned(),
        model: None,
        effort: None,
    }];
    out.extend(rows);
    out
}

/// 쓰기를 막은 까닭(순수 판정 — 소유·집합은 DB 가 본다).
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    PrimaryViaAgent,
}

/// 기본 하네스는 에이전트 설정이 정한다(순수).
pub fn primary_verdict(primary: &str, harness: &str) -> Result<(), Refusal> {
    if primary == harness {
        Err(Refusal::PrimaryViaAgent)
    } else {
        Ok(())
    }
}

/// 하네스 이름 꼴(`agent_harness.harness` 와 같은 1~32자, 소문자·숫자·`-`).
fn harness_name_ok(h: &str) -> bool {
    (1..=32).contains(&h.len())
        && h.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn ok(v: Value) -> Response {
    (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        v.to_string(),
    )
        .into_response()
}

async fn owner_of(
    pool: &PgPool,
    agent_id: &str,
) -> Result<Option<(Option<String>, String)>, sqlx::Error> {
    sqlx::query_as(OWNER_SQL)
        .bind(agent_id)
        .fetch_optional(pool)
        .await
}

/// `GET /accounts/agents/{agentId}/harness-models`.
pub async fn get(
    State(st): State<Arc<AgentHarnessModelState>>,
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
    let Some((owner, primary)) = (match owner_of(&st.write, &agent_id).await {
        Ok(r) => r,
        Err(e) => return internal(e),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    };
    if !me.is_admin && owner.as_deref() != Some(me.id.as_str()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "owner_only",
            "이 에이전트의 소유자만 본다",
        );
    }
    let rows: Vec<(String, Option<String>, Option<String>)> = match sqlx::query_as(LIST_SQL)
        .bind(&agent_id)
        .fetch_all(&st.write)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let rows = rows_with_primary(
        &primary,
        rows.into_iter()
            .map(|(harness, model, effort)| Row {
                harness,
                model,
                effort,
            })
            .collect(),
    );
    ok(json!({ "primary": primary, "harnesses": rows.iter().map(row_json).collect::<Vec<_>>() }))
}

/// `PUT /accounts/agents/{agentId}/harness-models/{harness}`.
pub async fn put(
    State(st): State<Arc<AgentHarnessModelState>>,
    RequireAccount(me, _): RequireAccount,
    Path((agent_id, harness)): Path<(String, String)>,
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
    if !is_zod_uuid(&agent_id) || !harness_name_ok(&harness) {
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
            "하네스별 기본 모델은 사람이 정한다",
        );
    }
    let Ok((raw_model, raw_effort)) = parse_body(&bytes) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "invalid body");
    };
    let model = clean_axis(raw_model.as_deref(), MODEL_ID_MAX);
    let effort = clean_axis(raw_effort.as_deref(), EFFORT_MAX);
    if !axis_valid(model.as_deref()) || !axis_valid(effort.as_deref()) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_model_value",
            "모델·effort 는 영숫자로 시작하고 영숫자·._:/[]- 만 쓴다",
        );
    }
    let w = &st.write;
    let Some((owner, primary)) = (match owner_of(w, &agent_id).await {
        Ok(r) => r,
        Err(e) => return internal(e),
    }) else {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    };
    if owner.as_deref() != Some(me.id.as_str()) {
        return json_err(
            StatusCode::FORBIDDEN,
            "owner_only",
            "이 에이전트의 소유자만 정한다",
        );
    }
    if primary_verdict(&primary, &harness).is_err() {
        return (
            StatusCode::CONFLICT,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            json!({ "error": "primary_via_agent",
                "message": "기본 하네스의 모델은 에이전트 설정의 모델 칸에서 바꾼다", "primary": primary })
            .to_string(),
        )
            .into_response();
    }
    // 허용 모델 목록 — 그 에이전트의 턴을 받을 기기들이 **그 하네스로** 밝힌 목록의 교집합. 아는 기기가 없으면 좁히지 않는다.
    if model.is_some() || effort.is_some() {
        match offered_models(w, &agent_id, &harness).await {
            Ok(Some(models)) => {
                if let Err((code, msg)) =
                    offered_verdict(&harness, None, &models, model.as_deref(), effort.as_deref())
                {
                    return json_err(StatusCode::BAD_REQUEST, code, &msg);
                }
            }
            Ok(None) => {}
            Err(e) => return internal(e),
        }
    }
    let hit: Option<String> = match sqlx::query_scalar(UPDATE_SQL)
        .bind(&agent_id)
        .bind(&harness)
        .bind(model.as_deref())
        .bind(effort.as_deref())
        .bind(&me.id)
        .fetch_optional(w)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    if hit.is_none() {
        return json_err(
            StatusCode::NOT_FOUND,
            "harness_not_in_set",
            "이 에이전트의 하네스 집합에 없는 하네스다 — 그 하네스의 풀·키 줄을 먼저 넣는다",
        );
    }
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    record_audit(
        w,
        AuditEntry {
            action: "agent.harness_model.set",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(&agent_id),
            ip: ip.as_deref(),
            detail: json!({ "harness": harness, "model": model, "effort": effort }),
        },
    )
    .await;
    ok(row_json(&Row {
        harness,
        model,
        effort,
    }))
}

pub fn routes(
    st: AgentHarnessModelState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AgentHarnessModelState>>::new()
        .get("/accounts/agents/{agentId}/harness-models", get)
        .put("/accounts/agents/{agentId}/harness-models/{harness}", put)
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
    fn update_binds_owner_in_the_same_statement() {
        // security n3 — 소유 확인과 쓰기가 한 문장이어야 그 사이 소유자가 바뀌어도 옛 소유자가 못 쓴다.
        assert!(UPDATE_SQL.contains("owner_account_id = $5::uuid"));
        assert!(UPDATE_SQL.contains("where agent_id = $1::uuid and harness = $2"));
    }

    fn r(h: &str, m: Option<&str>) -> Row {
        Row {
            harness: h.into(),
            model: m.map(Into::into),
            effort: None,
        }
    }

    #[test]
    fn primary_row_is_always_listed_first_when_missing() {
        assert_eq!(
            rows_with_primary("claude-code", vec![]),
            vec![r("claude-code", None)]
        );
        assert_eq!(
            rows_with_primary("claude-code", vec![r("codex", Some("gpt-5"))]),
            vec![r("claude-code", None), r("codex", Some("gpt-5"))]
        );
        let both = vec![r("claude-code", None), r("codex", Some("gpt-5"))];
        assert_eq!(
            rows_with_primary("claude-code", both.clone()),
            both,
            "있으면 차례 그대로"
        );
    }

    #[test]
    fn primary_harness_model_goes_through_agent_settings() {
        assert_eq!(
            primary_verdict("claude-code", "claude-code"),
            Err(Refusal::PrimaryViaAgent)
        );
        assert_eq!(primary_verdict("claude-code", "codex"), Ok(()));
    }

    #[test]
    fn harness_path_shape() {
        assert!(harness_name_ok("codex"));
        assert!(harness_name_ok("claude-code"));
        assert!(!harness_name_ok(""));
        assert!(!harness_name_ok("Codex"));
        assert!(!harness_name_ok("co dex"));
        assert!(!harness_name_ok(&"a".repeat(33)));
    }

    #[test]
    fn offered_list_narrows_models_per_harness() {
        use super::super::mcp::model_options::HarnessModel;
        let ms = vec![HarnessModel {
            id: "gpt-5".into(),
            label: None,
            efforts: Some(vec!["low".into(), "high".into()]),
        }];
        assert!(offered_verdict("codex", None, &ms, Some("gpt-5"), Some("high")).is_ok());
        assert_eq!(
            offered_verdict("codex", None, &ms, Some("opus"), None)
                .unwrap_err()
                .0,
            "model_not_offered"
        );
        assert_eq!(
            offered_verdict("codex", None, &ms, Some("gpt-5"), Some("max"))
                .unwrap_err()
                .0,
            "effort_not_offered"
        );
    }
}
