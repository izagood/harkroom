//! S5.4 A2a — `agent.modelOptions`(TS mcpPlugin.ts `agent.modelOptions` → routes/threadAgentModelRoutes.ts `agentModelOptions`
//! · services/operatorCapabilities.ts `offeredModels` · services/agentModelPicks.ts `readPickable`).
//!
//! **오퍼레이터 코어가 Rust 에 있을 때만**(`McpWrites::relay_moved`) 답한다. 그때 TS 허브는 비어 있어 TS 도 능력 스냅숏
//! (`operator_capability`, `seen_at` 이 [`SNAPSHOT_FRESH_SEC`] 초 안)만 읽는다 — Rust 가 같은 표를 같은 조건으로 읽으면 같은 답이다.
//! 코어가 TS 에 있으면 하네스 목록이 TS 허브(프로세스 메모리)에만 있으니 TS 가 답한다.
//!
//! CR2 — 자격 줄 해석이 켜져 있으면([`crate::core::agent_exec_credential::pool`]) 허용된 자격 줄을 `credentials` 로 싣는다
//! (id·이름·종류·기본 여부·그 줄이 도는 하네스만 — 주소·비밀·풀 이름·기기는 읽지 않는다). 없으면 칸 자체가 없다.
//! 하네스 고르기가 켜진 서버는 줄 하네스(비면 기본)가 에이전트 하네스 집합 안인 줄을 싣는다(H12-D — codex 풀 줄도 보인다).
//!
//! H12-D — 바깥 `harness`·`defaultModel`·`defaultEffort`·`pickable` 은 기본 하네스(`agent_config.harness`) 것이다. 집합에
//! 다른 하네스가 있으면 `harnesses[]` 에 하네스마다 `{ harness, defaultModel, defaultEffort, pickable }`(`agent_harness.model`·
//! `effort`, 허용 목록 ∩ 그 하네스로 밝힌 기기 목록)을 싣는다. 집합이 기본 하나뿐이면 칸이 없다.
//!
//! 글자는 TS `jsonResult` = `JSON.stringify` 와 같게 키 순서를 손으로 짓는다(serde_json 맵은 키를 정렬한다).
//! 인자가 zod 를 못 지나거나(ASCII 밖 handle 포함 — UTF-16 길이·`lower` 차이를 피한다) DB 오류면 `None`(→ TS).
use crate::auth::Account;
use serde_json::Value;
use sqlx::PgPool;

/// TS `SNAPSHOT_FRESH_SEC`.
pub const SNAPSHOT_FRESH_SEC: i32 = 180;

const FIND_SQL: &str = "select id::text from account where lower(handle) = lower($1) and kind = 'agent' and deleted_at is null";
pub(crate) const OPTS_SQL: &str = "select c.harness, c.model, c.effort, c.agent_pickable_models \
       from account a left join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
pub(crate) const SNAPSHOT_SQL: &str = "select body from operator_capability \
      where operator_id = $1::uuid and seen_at > now() - make_interval(secs => $2)";

const SELF_REASON: &str = "자기 자신의 모델은 고를 수 없다 — 사람만 바꾼다";
const EMPTY_REASON: &str = "그 에이전트의 소유자가 고를 수 있는 모델을 켜지 않았다";

fn s(v: &str) -> String {
    Value::from(v).to_string()
}

fn opt_s(v: Option<&str>) -> String {
    v.map(s).unwrap_or_else(|| "null".into())
}

fn str_list(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|x| s(x)).collect::<Vec<_>>().join(","))
}

/// zod `handle: z.string().min(1).max(64)`. ASCII 만 받는다(그 밖은 TS).
pub fn parse_handle(args: &Value) -> Option<&str> {
    let h = args.as_object()?.get("handle")?.as_str()?;
    (h.is_ascii() && (1..=64).contains(&h.len())).then_some(h)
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

/// TS 도구 본문의 `pickable` 교집합(결정 11) — 글자로.
pub fn pickable_text(
    pickable: &[(String, Vec<String>)],
    models: Option<&[HarnessModel]>,
) -> (String, usize) {
    let mut out = Vec::new();
    for (model, efforts) in pickable {
        let offered = models.and_then(|ms| ms.iter().find(|m| &m.id == model));
        if models.is_some() && offered.is_none() {
            continue;
        }
        let efforts: Vec<String> = match offered.and_then(|o| o.efforts.as_ref()) {
            Some(ok) => efforts.iter().filter(|x| ok.contains(x)).cloned().collect(),
            None => efforts.clone(),
        };
        let label = offered
            .and_then(|o| o.label.as_deref())
            .map(|l| format!(",\"label\":{}", s(l)))
            .unwrap_or_default();
        out.push(format!(
            "{{\"id\":{}{label},\"efforts\":{}}}",
            s(model),
            str_list(&efforts)
        ));
    }
    let n = out.len();
    (format!("[{}]", out.join(",")), n)
}

/// `credentials` 칸의 글자(앞 쉼표 포함). 비면 빈 글자 — 칸을 내지 않는다(꺼진 서버의 답은 전과 글자까지 같다).
pub fn credentials_text(
    credentials: &[crate::core::thread_credential::CredentialOption],
) -> String {
    if credentials.is_empty() {
        return String::new();
    }
    format!(
        ",\"credentials\":{}",
        crate::core::thread_credential::options_text(credentials)
    )
}

/// `harnesses[]` 한 줄 — `{ harness, defaultModel, defaultEffort, pickable }`(바깥 답의 기본 하네스 칸과 같은 이름).
pub fn harness_text(
    harness: &str,
    model: Option<&str>,
    effort: Option<&str>,
    picks: &str,
) -> String {
    format!(
        "{{\"harness\":{},\"defaultModel\":{},\"defaultEffort\":{},\"pickable\":{picks}}}",
        s(harness),
        opt_s(model),
        opt_s(effort)
    )
}

/// `harnesses` 칸의 글자(앞 쉼표 포함). 비면 빈 글자 — 하네스가 하나뿐인 에이전트의 답은 전과 글자까지 같다.
pub fn harnesses_text(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    format!(",\"harnesses\":[{}]", items.join(","))
}

fn unknown(handle: &str) -> String {
    super::tools::err("unknown_handle", &format!("no agent with handle @{handle}"))
}

pub async fn answer(pool: &PgPool, me: &Account, args: &Value) -> Option<String> {
    let handle = parse_handle(args)?;
    let found: Vec<String> = sqlx::query_scalar(FIND_SQL)
        .bind(handle.strip_prefix('@').unwrap_or(handle))
        .fetch_all(pool)
        .await
        .ok()?;
    // TS 는 `rows[0]` — 둘 이상이면 어느 줄인지 정해지지 않으니 TS 로.
    let agent_id = match found.as_slice() {
        [] => return Some(unknown(handle)),
        [one] => one.clone(),
        _ => return None,
    };
    if agent_id == me.id {
        return Some(super::respond::text_result(&format!(
            "{{\"agentId\":{},\"pickable\":[],\"reason\":{}}}",
            s(&agent_id),
            s(SELF_REASON)
        )));
    }
    #[allow(clippy::type_complexity)]
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<Value>,
    )> = sqlx::query_as(OPTS_SQL)
        .bind(&agent_id)
        .fetch_optional(pool)
        .await
        .ok()?;
    let Some((harness, model, effort, pickable)) = row else {
        return Some(unknown(handle));
    };
    let harness = harness.unwrap_or_else(|| "claude-code".into());
    let models = offered_models(pool, &agent_id, &harness).await.ok()?;
    let (picks, n) = pickable_text(&read_pickable(pickable.as_ref()), models.as_deref());
    // CR2 — 자격 줄도 새 해석이 켜진 서버에서만. 소유자가 허용했고 지금 하네스로 쓸 수 있는 줄의 id·이름·종류만 싣는다
    // (`agent.call` 의 `agentModels[].credentialId` 로 그 스레드의 자격을 처음 정할 때 쓴다).
    let credentials = match crate::core::agent_exec_credential::pool() {
        Some(p) => crate::core::thread_credential::options(p, &agent_id)
            .await
            .unwrap_or_else(|_| {
                eprintln!("agent.modelOptions: credential list read failed");
                Vec::new()
            }),
        None => Vec::new(),
    };
    let credentials_txt = credentials_text(&credentials);
    // H12-D — 기본 하네스 밖 집합 하네스(`agent_harness`)마다 그 하네스의 기본 모델·effort 와 고를 수 있는 모델
    // (허용 목록 ∩ 그 하네스로 밝힌 기기 목록). 집합이 기본 하네스 하나뿐이거나 읽기 역할이 집합을 못 읽으면 칸을 내지 않는다
    // (옛 답 그대로). 사람 화면의 model-options `harnesses` 와 같은 줄·같은 순서다.
    let mut harness_n = 0;
    let harnesses_txt = if crate::core::thread_models_read::READ_HARNESS_MODELS
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        let rows: Vec<(String, Option<String>, Option<String>)> =
            sqlx::query_as(crate::core::agent_model_options::OTHERS_SQL)
                .bind(&agent_id)
                .bind(&harness)
                .fetch_all(pool)
                .await
                .ok()?;
        let allow = read_pickable(pickable.as_ref());
        let mut items = Vec::with_capacity(rows.len());
        for (h, m, e) in rows {
            let ms = offered_models(pool, &agent_id, &h).await.ok()?;
            let (p, k) = pickable_text(&allow, ms.as_deref());
            harness_n += k;
            items.push(harness_text(&h, m.as_deref(), e.as_deref(), &p));
        }
        harnesses_text(&items)
    } else {
        String::new()
    };
    let reason = if n == 0 && harness_n == 0 && credentials.is_empty() {
        format!(",\"reason\":{}", s(EMPTY_REASON))
    } else {
        String::new()
    };
    Some(super::respond::text_result(&format!(
        "{{\"agentId\":{},\"harness\":{},\"defaultModel\":{},\"defaultEffort\":{},\"pickable\":{picks}{harnesses_txt}{credentials_txt}{reason}}}",
        s(&agent_id),
        s(&harness),
        opt_s(model.as_deref()),
        opt_s(effort.as_deref()),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn handle_follows_zod() {
        assert_eq!(parse_handle(&json!({"handle": "alice"})), Some("alice"));
        assert_eq!(
            parse_handle(&json!({"handle": "@bob.x-1"})),
            Some("@bob.x-1")
        );
        assert_eq!(parse_handle(&json!({"handle": ""})), None);
        assert_eq!(parse_handle(&json!({"handle": "a".repeat(65)})), None);
        assert_eq!(parse_handle(&json!({"handle": "가"})), None);
        assert_eq!(parse_handle(&json!({"handle": 1})), None);
        assert_eq!(parse_handle(&json!({})), None);
    }

    #[test]
    fn credentials_text_carries_only_pick_fields() {
        assert_eq!(credentials_text(&[]), "");
        assert_eq!(
            credentials_text(&[(
                "c1".into(),
                "team".into(),
                "pool".into(),
                true,
                "codex".into()
            )]),
            r#","credentials":[{"id":"c1","name":"team","kind":"pool","isDefault":true,"harness":"codex"}]"#
        );
    }

    #[test]
    fn harnesses_line_per_harness() {
        assert_eq!(harnesses_text(&[]), "");
        let allow = read_pickable(Some(&json!([
            {"model": "claude-opus", "efforts": ["high"]},
            {"model": "gpt-5", "efforts": ["low", "high"]}
        ])));
        let codex = vec![HarnessModel {
            id: "gpt-5".into(),
            label: None,
            efforts: Some(vec!["high".into()]),
        }];
        // codex 로 밝힌 기기 목록과 겹치는 허용 모델만 — claude 모델은 codex 칸에 안 보인다.
        let (p, k) = pickable_text(&allow, Some(&codex));
        assert_eq!(k, 1);
        let line = harness_text("codex", Some("gpt-5"), None, &p);
        assert_eq!(
            line,
            r#"{"harness":"codex","defaultModel":"gpt-5","defaultEffort":null,"pickable":[{"id":"gpt-5","efforts":["high"]}]}"#
        );
        assert_eq!(
            harnesses_text(std::slice::from_ref(&line)),
            format!(r#","harnesses":[{line}]"#)
        );
    }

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
    fn pickable_intersects_like_ts() {
        let pick = read_pickable(Some(&json!([
            {"model": "m1", "efforts": ["low", "max"]},
            {"model": "m9", "efforts": ["high"]},
            {"model": "", "efforts": []},
            {"model": "m2"},
            "junk"
        ])));
        assert_eq!(pick.len(), 3);
        // 하네스 목록을 모르면 허용 목록 그대로, label 없음.
        let (t, n) = pickable_text(&pick, None);
        assert_eq!(n, 3);
        assert_eq!(
            t,
            r#"[{"id":"m1","efforts":["low","max"]},{"id":"m9","efforts":["high"]},{"id":"m2","efforts":[]}]"#
        );
        let models = vec![
            HarnessModel {
                id: "m1".into(),
                label: Some("M one".into()),
                efforts: Some(vec!["low".into(), "high".into()]),
            },
            HarnessModel {
                id: "m2".into(),
                label: None,
                efforts: None,
            },
        ];
        let (t, n) = pickable_text(&pick, Some(&models));
        assert_eq!(n, 2);
        assert_eq!(
            t,
            r#"[{"id":"m1","label":"M one","efforts":["low"]},{"id":"m2","efforts":[]}]"#
        );
        let (t, n) = pickable_text(&[], Some(&models));
        assert_eq!((t.as_str(), n), ("[]", 0));
    }
}
