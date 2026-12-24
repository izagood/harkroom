//! S5.4 TM3 — `GET /agents/:agentId/model-options`. TS `routes/threadAgentModelRoutes.ts` 의 그 줄과 `agentModelOptions`
//! (`offeredModels` 스냅숏 갈래 · `readPickable`)를 옮긴다.
//!
//! - 순서(TS 와 같다): 인증(401) → 경로 zod uuid(400 `invalid_request`) → 사람만(403 `human_only`) → 없는 에이전트(404 `not_found`)
//!   → 200 `{ harness, model, effort, pickable, models? }`(그 키 순서).
//! - 하네스 목록은 **오퍼레이터 코어가 Rust 일 때만** 같은 답이다 — 그때 TS 허브는 비어 능력 스냅숏(`operator_capability`)만 읽는다.
//!   `main.rs` 는 오퍼레이터 코어가 켜졌을 때만 이 줄을 붙인다.
//! - 읽기 풀만 쓴다([`AGENT_MODEL_OPTIONS_PRIVILEGES`]).
use super::mcp::model_options::{HarnessModel, OPTS_SQL, offered_models, read_pickable};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// 읽기 풀 권한 — 칸 단위.
pub const AGENT_MODEL_OPTIONS_PRIVILEGES: &[(&str, &str)] = &[
    ("account.id", "SELECT"),
    ("account.kind", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("agent_config.account_id", "SELECT"),
    ("agent_config.harness", "SELECT"),
    ("agent_config.model", "SELECT"),
    ("agent_config.effort", "SELECT"),
    ("agent_config.agent_pickable_models", "SELECT"),
    ("agent_assignment.agent_id", "SELECT"),
    ("agent_assignment.operator_id", "SELECT"),
    ("operator_capability.operator_id", "SELECT"),
    ("operator_capability.body", "SELECT"),
    ("operator_capability.seen_at", "SELECT"),
];

fn q(s: &str) -> String {
    Value::from(s).to_string()
}

fn opt(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_owned(), q)
}

/// TS `{ id, ...label, ...efforts }` 그 키 순서.
fn models_text(ms: &[HarnessModel]) -> String {
    let items: Vec<String> = ms
        .iter()
        .map(|m| {
            let mut s = format!("{{\"id\":{}", q(&m.id));
            if let Some(l) = &m.label {
                s.push_str(&format!(",\"label\":{}", q(l)));
            }
            if let Some(e) = &m.efforts {
                s.push_str(&format!(",\"efforts\":{}", json!(e)));
            }
            s.push('}');
            s
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// TS `agentModelOptions` 의 몸통.
fn body_text(
    harness: &str,
    model: Option<&str>,
    effort: Option<&str>,
    pickable: &[(String, Vec<String>)],
    models: Option<&[HarnessModel]>,
) -> String {
    let picks: Vec<String> = pickable
        .iter()
        .map(|(m, e)| format!("{{\"model\":{},\"efforts\":{}}}", q(m), json!(e)))
        .collect();
    let mut s = format!(
        "{{\"harness\":{},\"model\":{},\"effort\":{},\"pickable\":[{}]",
        q(harness),
        opt(model),
        opt(effort),
        picks.join(",")
    );
    if let Some(ms) = models {
        s.push_str(&format!(",\"models\":{}", models_text(ms)));
    }
    s.push('}');
    s
}

pub async fn model_options(
    State(read): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(agent): Path<String>,
) -> Response {
    if !crate::lists::is_zod_uuid(&agent) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "params: invalid uuid",
        );
    }
    if me.kind != "human" {
        return json_err(
            StatusCode::FORBIDDEN,
            "human_only",
            "모델 지정은 사람만 바꾼다",
        );
    }
    let pool = read.as_ref();
    #[allow(clippy::type_complexity)]
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<Value>,
    )> = match sqlx::query_as(OPTS_SQL)
        .bind(&agent)
        .fetch_optional(pool)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    let Some((harness, model, effort, pickable)) = row else {
        return json_err(StatusCode::NOT_FOUND, "not_found", "no such agent");
    };
    let harness = harness.unwrap_or_else(|| "claude-code".into());
    // MO5 — 배정 기기 하나가 아니라 턴을 받을 수 있는 기기 전부가 밝힌 목록의 교집합.
    let models = match offered_models(pool, &agent, &harness).await {
        Ok(m) => m,
        Err(e) => return internal(e),
    };
    let mut body = body_text(
        &harness,
        model.as_deref(),
        effort.as_deref(),
        &read_pickable(pickable.as_ref()),
        models.as_deref(),
    );
    // H8b — 기본 하네스 밖 하네스(집합)마다 그 하네스의 기본 모델·effort 와 기기 목록. 칩 고르개가 하네스별로 묶어 보인다.
    // 읽기 역할이 `agent_harness` 를 못 읽으면 싣지 않는다(옛 답 그대로 — 고르개는 기본 하네스만 보인다).
    if super::thread_models_read::READ_HARNESS_MODELS.load(std::sync::atomic::Ordering::Relaxed) {
        let rows: Vec<(String, Option<String>, Option<String>)> = match sqlx::query_as(OTHERS_SQL)
            .bind(&agent)
            .bind(&harness)
            .fetch_all(pool)
            .await
        {
            Ok(r) => r,
            Err(e) => return internal(e),
        };
        let mut items = Vec::with_capacity(rows.len());
        for (h, m, e) in rows {
            let ms = match offered_models(pool, &agent, &h).await {
                Ok(m) => m,
                Err(e) => return internal(e),
            };
            items.push(harness_text(&h, m.as_deref(), e.as_deref(), ms.as_deref()));
        }
        body.pop();
        body.push_str(&format!(",\"harnesses\":[{}]}}", items.join(",")));
    }
    json_ok(body)
}

/// 기본 하네스 밖 집합 줄 — (하네스, 모델, effort), 집합 순서. 모델은 늘 비운다 — 「하네스별 기본 모델」을 걷어 임대가 그 칸을
/// 보지 않는다([`super::lease_model`]). 답의 칸은 옛 앱이 읽으므로 남긴다.
pub const OTHERS_SQL: &str = "select harness, null::text as model, effort from agent_harness \
     where agent_id = $1::uuid and harness <> $2 order by position, harness";

/// `harnesses[]` 한 줄 — `{ harness, model, effort, models? }`.
fn harness_text(
    harness: &str,
    model: Option<&str>,
    effort: Option<&str>,
    models: Option<&[HarnessModel]>,
) -> String {
    let mut s = format!(
        "{{\"harness\":{},\"model\":{},\"effort\":{}",
        q(harness),
        opt(model),
        opt(effort)
    );
    if let Some(ms) = models {
        s.push_str(&format!(",\"models\":{}", models_text(ms)));
    }
    s.push('}');
    s
}

pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/agents/{agentId}/model-options", model_options)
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
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_key_order_like_ts() {
        let picks = vec![("opus".to_owned(), vec!["high".to_owned()])];
        assert_eq!(
            body_text("claude-code", None, Some("low"), &picks, None),
            r#"{"harness":"claude-code","model":null,"effort":"low","pickable":[{"model":"opus","efforts":["high"]}]}"#
        );
        let ms = vec![
            HarnessModel {
                id: "a".into(),
                label: Some("A".into()),
                efforts: None,
            },
            HarnessModel {
                id: "b".into(),
                label: None,
                efforts: Some(vec!["x".into()]),
            },
        ];
        assert_eq!(
            body_text("codex", Some("m"), None, &[], Some(&ms)),
            r#"{"harness":"codex","model":"m","effort":null,"pickable":[],"models":[{"id":"a","label":"A"},{"id":"b","efforts":["x"]}]}"#
        );
        assert!(body_text("h", None, None, &[], Some(&[])).ends_with(r#""models":[]}"#));
    }

    #[test]
    fn harness_line_like_options() {
        assert_eq!(
            harness_text("codex", Some("gpt-5"), None, None),
            r#"{"harness":"codex","model":"gpt-5","effort":null}"#
        );
        let ms = vec![HarnessModel {
            id: "gpt-5".into(),
            label: None,
            efforts: Some(vec!["high".into()]),
        }];
        assert_eq!(
            harness_text("codex", None, Some("high"), Some(&ms)),
            r#"{"harness":"codex","model":null,"effort":"high","models":[{"id":"gpt-5","efforts":["high"]}]}"#
        );
        assert!(OTHERS_SQL.contains("harness <> $2"));
    }
}
