//! X5a — 에이전트 하네스 **집합** 읽기(migration 244 `agent_harness`).
//!
//! - `GET /accounts/agents/{agentId}/harnesses` → `{harnesses: [기본 하네스, 그 밖의 하네스 …]}`. 소유자·admin 만.
//! - H9(옛 계약 걷기): 자리 2 이후를 통째로 고치던 `PUT …/harnesses` 는 걷었다. 집합은 줄 넣기(허용 줄 더하기·키 넣기·단계 PUT)가
//!   247 트리거로 맞추고(새 하네스 = grant 정지·감사), 기본 하네스는 에이전트 PATCH 가 244 트리거로 맞춘다. 앱은 이 PUT 을 부르지 않는다.
//! - `position` 은 이제 **뜻이 없다** — 기본 하네스가 1 이고 나머지는 더해진 차례일 뿐, 고르기(`cred_tier`)는 읽지 않는다. 칸은
//!   옛 판으로 되돌릴 수 있게 남긴다(drop 없음). 목록 차례는 보여 주기용이다.
//! - 이 표를 읽는 것은 하네스 집합 고르기(`cred_tier::TIER_SQL_MULTI`)·하네스별 모델(`agent_harness_model`)·에이전트 목록의
//!   `harnesses` 칸([`sets_for`], `operator_stop::list_agents`)이다.
//! - 권한은 [`AGENT_HARNESS_PRIVILEGES`] — 없으면 `main.rs` 가 이 줄을 붙이지 않는다(앱은 404 면 절을 그리지 않는다).
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::trust_proxy::TrustProxy;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;

/// 쓰기 풀에 있어야 하는 권한 — homelab GRANT 와 같아야 한다. H9 로 PUT 을 걷어 읽기 칸만 남았다(GRANT 는 그대로 둬도 된다 —
/// 남는 INSERT·DELETE·`secret_grant` UPDATE 는 다른 길이 쓴다).
pub const AGENT_HARNESS_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("agent_harness", "SELECT"),
];

#[derive(Clone)]
pub struct AgentHarnessState {
    pub write: PgPool,
    pub trust: Arc<TrustProxy>,
}

const OWNER_SQL: &str = "select c.owner_account_id::text, c.harness
 from account a join agent_config c on c.account_id = a.id
 where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
/// 보여 주기 차례(기본 하네스가 자리 1 이라 맨 앞, 나머지는 더해진 차례). 표에 줄이 없으면(244 앞에서 만든 줄이 어떤 까닭으로
/// 빠졌을 때) 기본 하네스 하나로 본다.
pub const LIST_SQL: &str =
    "select h.harness from agent_harness h where h.agent_id = $1::uuid order by h.position";
/// 정지 까닭 — 에이전트 PATCH 와 같은 글자(앱·`exec_line_status` 가 이 글자로 「정의가 바뀌어 멈춤」을 보인다). 줄 넣기 길들이 쓴다.
pub const SUSPEND_REASON: &str = "definition_changed";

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

/// E(목록 카드) — 여러 에이전트의 하네스 집합을 한 번에. 차례는 [`LIST_SQL`] 과 같다(자리 1 = 기본 하네스가 맨 앞).
/// 줄이 없는 에이전트는 답에 안 나온다 — 부르는 쪽이 기본 하네스 하나로 본다.
pub const SETS_SQL: &str = "select h.agent_id::text, array_agg(h.harness order by h.position) \
 from agent_harness h where h.agent_id = any($1::uuid[]) group by h.agent_id";

/// 목록용 읽기 — 권한 판정은 호출자 몫(목록 SQL 이 이미 소유자·admin 으로 거른 id 만 넘긴다).
pub async fn sets_for(
    pool: &PgPool,
    agent_ids: &[String],
) -> Result<std::collections::HashMap<String, Vec<String>>, sqlx::Error> {
    if agent_ids.is_empty() {
        return Ok(Default::default());
    }
    let rows: Vec<(String, Vec<String>)> = sqlx::query_as(SETS_SQL)
        .bind(agent_ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().collect())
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

pub fn routes(
    st: AgentHarnessState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AgentHarnessState>>::new()
        .get("/accounts/agents/{agentId}/harnesses", get)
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
