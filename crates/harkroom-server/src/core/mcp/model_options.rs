//! 하네스가 밝힌 모델 목록 — 사람의 모델 고르개([`crate::core::agent_model_options`]·[`crate::core::thread_model_set`])가 쓴다.
//!
//! 에이전트용 도구 `agent.modelOptions` 는 걷었다(에이전트가 다른 에이전트의 모델·연결을 고르는 기능과 함께, 소유자 결정 2026-12-25).
//! 도구 목록에는 없고, 옛 지시문을 쓰는 러너가 아직 부를 수 있어 당분간 빈 목록([`retired_answer`])으로 답한다.
use serde_json::Value;
use sqlx::PgPool;

/// TS `SNAPSHOT_FRESH_SEC`.
pub const SNAPSHOT_FRESH_SEC: i32 = 180;

pub(crate) const OPTS_SQL: &str = "select c.harness, c.model, c.effort, c.agent_pickable_models \
       from account a left join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
pub(crate) const SNAPSHOT_SQL: &str = "select body from operator_capability \
      where operator_id = $1::uuid and seen_at > now() - make_interval(secs => $2)";

/// [`retired_answer`] 의 까닭.
const RETIRED_REASON: &str =
    "에이전트가 다른 에이전트의 모델·연결을 고르는 기능은 없어졌다 — agentModels 없이 부른다";

/// 걷은 도구 `agent.modelOptions` 의 답 — 고를 수 있는 것이 없다. 인자도 DB 도 보지 않는다.
pub fn retired_answer() -> String {
    super::respond::text_result(&format!(
        "{{\"pickable\":[],\"reason\":{}}}",
        Value::from(RETIRED_REASON)
    ))
}

#[derive(Debug, Clone, PartialEq)]
pub struct HarnessModel {
    pub id: String,
    pub label: Option<String>,
    pub efforts: Option<Vec<String>>,
}

/// TS `narrowModels` — 문자열 `id` 가 있는 항목만, `efforts` 는 문자열만.
fn narrow_models(raw: &Value) -> Option<Vec<HarnessModel>> {
    let arr = raw.as_array()?;
    Some(
        arr.iter()
            .filter_map(|m| {
                let o = m.as_object()?;
                let id = o.get("id")?.as_str()?.to_string();
                let label = o.get("label").and_then(Value::as_str).map(str::to_string);
                let efforts = o.get("efforts").and_then(Value::as_array).map(|a| {
                    a.iter()
                        .filter_map(|e| e.as_str().map(str::to_string))
                        .collect()
                });
                Some(HarnessModel { id, label, efforts })
            })
            .collect(),
    )
}

/// MO5 — 여러 기기가 밝힌 목록의 교집합: 모든 기기에 있는 모델만, 첫 목록 순서·이름표로. effort 는 밝힌 기기들의 교집합
/// (아무도 밝히지 않았으면 `None`). 목록이 하나도 없으면 `None`(모름 — 고르기를 좁히지 않는다).
pub fn intersect_models(sets: &[Vec<HarnessModel>]) -> Option<Vec<HarnessModel>> {
    let (first, rest) = sets.split_first()?;
    Some(
        first
            .iter()
            .filter_map(|m| {
                let mut efforts = m.efforts.clone();
                for set in rest {
                    let other = set.iter().find(|o| o.id == m.id)?;
                    efforts = match (efforts, &other.efforts) {
                        (Some(a), Some(b)) => {
                            Some(a.into_iter().filter(|e| b.contains(e)).collect())
                        }
                        (a, b) => a.or_else(|| b.clone()),
                    };
                }
                Some(HarnessModel {
                    id: m.id.clone(),
                    label: m.label.clone(),
                    efforts,
                })
            })
            .collect(),
    )
}

/// MO5 — 그 에이전트의 턴을 받을 수 있는 기기 전부(배정 + 문지기 켬이면 허용 표에 유효한 기기)가 밝힌 목록의 교집합.
/// 스냅숏이 낡거나 그 하네스를 모르는 기기는 빼고 센다 — 아는 기기가 없으면 `None`(지금처럼 좁히지 않는다).
pub(crate) async fn offered_models(
    pool: &PgPool,
    agent: &str,
    harness: &str,
) -> sqlx::Result<Option<Vec<HarnessModel>>> {
    let mut sets = Vec::new();
    for op in crate::core::gate_shadow::devices_for(pool, agent).await? {
        let body: Option<Value> = sqlx::query_scalar(SNAPSHOT_SQL)
            .bind(&op)
            .bind(SNAPSHOT_FRESH_SEC)
            .fetch_optional(pool)
            .await?;
        if let Some(ms) = body.as_ref().and_then(|b| models_in(b, harness)) {
            sets.push(ms);
        }
    }
    Ok(intersect_models(&sets))
}

/// TS `modelsIn` — 그 하네스가 밝힌 목록. 모르면 `None`.
pub fn models_in(caps: &Value, harness: &str) -> Option<Vec<HarnessModel>> {
    let h = caps
        .as_object()?
        .get("harnesses")?
        .as_object()?
        .get(harness)?;
    narrow_models(h.as_object()?.get("models")?)
}

/// TS `readPickable` — 모양이 틀린 줄은 버린다.
pub fn read_pickable(raw: Option<&Value>) -> Vec<(String, Vec<String>)> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|e| {
            let o = e.as_object()?;
            let model = o.get("model")?.as_str().filter(|m| !m.is_empty())?;
            let efforts = o
                .get("efforts")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Some((model.to_string(), efforts))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn intersect_keeps_common_models_and_efforts() {
        let m = |id: &str, e: Option<&[&str]>| HarnessModel {
            id: id.into(),
            label: None,
            efforts: e.map(|e| e.iter().map(|s| s.to_string()).collect()),
        };
        assert_eq!(intersect_models(&[]), None);
        let a = vec![m("opus", Some(&["low", "high"])), m("sonnet", None)];
        assert_eq!(intersect_models(std::slice::from_ref(&a)), Some(a.clone()));
        let b = vec![
            m("sonnet", Some(&["low"])),
            m("opus", Some(&["high", "max"])),
        ];
        assert_eq!(
            intersect_models(&[a.clone(), b]),
            Some(vec![
                m("opus", Some(&["high"])),
                m("sonnet", Some(&["low"]))
            ])
        );
        assert_eq!(intersect_models(&[a, vec![m("haiku", None)]]), Some(vec![]));
    }

    #[test]
    fn models_in_narrows_like_ts() {
        let caps = json!({"harnesses": {"claude-code": {"models": [
            {"id": "m1", "label": "M one", "efforts": ["low", 3, "high"]},
            {"id": 2},
            {"label": "no id"},
            {"id": "m2", "label": 5}
        ]}}});
        let m = models_in(&caps, "claude-code").unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[0].efforts.as_deref(),
            Some(&["low".to_string(), "high".to_string()][..])
        );
        assert_eq!(m[1].label, None);
        assert_eq!(m[1].efforts, None);
        assert!(models_in(&caps, "codex").is_none());
        assert!(models_in(&json!({"harnesses": []}), "claude-code").is_none());
        assert!(
            models_in(
                &json!({"harnesses": {"claude-code": {"models": {}}}}),
                "claude-code"
            )
            .is_none()
        );
    }

    #[test]
    fn read_pickable_drops_bad_rows() {
        let pick = read_pickable(Some(&json!([
            {"model": "m1", "efforts": ["low", 3]},
            {"model": "", "efforts": []},
            {"model": "m2"},
            "junk"
        ])));
        assert_eq!(
            pick,
            [
                ("m1".to_string(), vec!["low".to_string()]),
                ("m2".to_string(), vec![])
            ]
        );
        assert!(read_pickable(None).is_empty());
    }

    /// 걷은 도구는 목록에 없고, 부르면 빈 목록과 까닭으로 답한다.
    #[test]
    fn retired_tool_is_unlisted_and_answers_empty() {
        let list = crate::core::mcp::lifecycle::tools_list(Some(true)).unwrap();
        assert!(!list.contains("agent.modelOptions") && !list.contains("agentModels"));
        assert!(crate::core::mcp::route::served(true, true).contains(&"agent.modelOptions"));
        let outer: Value = serde_json::from_str(&retired_answer()).unwrap();
        let inner: Value =
            serde_json::from_str(outer["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["pickable"], json!([]));
        assert_eq!(inner["reason"], RETIRED_REASON);
    }
}
