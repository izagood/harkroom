//! TC12a — `turn.context`(읽기 전용): 부른 에이전트 계정으로 이 스레드의 턴 맥락 문서를 조립해 돌려준다.
//! 러너는 아직 이것을 쓰지 않는다(그림자·전환은 뒤 단계).
//!
//! 권한은 새로 짓지 않는다 — 층마다 **기존 읽기를 부른 계정 그대로** 다시 쓴다:
//! - 메모: [`super::note::answer`] 의 읽기(본문 없이) — 그 계정 자신의 메모만, 볼 수 없는 채널은 `forbidden`.
//! - 계획판: [`super::plan_read::answer`] — 같은 채널 가시성 검사.
//!
//! 둘 중 하나라도 거절(`not_found`·`not_root`·`forbidden`·`agents_only` 등)이면 문서 없이 그 거절을 그대로 돌려준다.
//! 답 모양: `{doc, layers:[{name, chars}]}` — `chars` 는 UTF-16 길이(프롬프트 예산 단위).
use crate::auth::Account;
use crate::core::turn_context_doc::{thread_note_layer, thread_plan_layer};
use serde_json::{Value, json};
use sqlx::PgPool;

/// 도구 결과(`{"content":[{"type":"text","text":…}]}`)의 안쪽 JSON. 거절(`isError`)이면 `Err(원래 결과)`.
fn inner(result: String) -> Result<Value, String> {
    let outer: Value = match serde_json::from_str(&result) {
        Ok(v) => v,
        Err(_) => return Err(result),
    };
    if outer.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(result);
    }
    let Some(text) = outer.pointer("/content/0/text").and_then(Value::as_str) else {
        return Err(result);
    };
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.get("error").is_none() => Ok(v),
        _ => Err(result),
    }
}

/// 층 읽기 결과 두 개로 답을 짓는다(순수 — 시험용으로 따로 둔다).
pub fn compose(note_result: String, plan_result: String, me_id: &str) -> String {
    let note = match inner(note_result) {
        Ok(v) => v,
        Err(refused) => return refused,
    };
    let plan = match inner(plan_result) {
        Ok(v) => v,
        Err(refused) => return refused,
    };
    let mut layers = Vec::new();
    let mut blocks = Vec::new();
    let note_v = note.get("note").filter(|n| n.is_object());
    if let Some(l) = note_v.and_then(thread_note_layer) {
        blocks.push(("thread-note", l.join("\n")));
    }
    let plan_v = plan.get("plan").filter(|p| p.is_object());
    if let Some(l) = plan_v.and_then(|p| thread_plan_layer(p, me_id)) {
        blocks.push(("thread-plan", l.join("\n")));
    }
    for (name, text) in &blocks {
        layers.push(json!({"name": name, "chars": text.encode_utf16().count()}));
    }
    let doc = blocks
        .iter()
        .map(|(_, t)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    super::respond::text_result(&json!({"doc": doc, "layers": layers}).to_string())
}

pub async fn answer(
    read: &PgPool,
    note_write: &PgPool,
    me: &Account,
    args: &Value,
) -> Option<String> {
    let root = match args.get("threadRootId") {
        Some(Value::String(s)) if crate::core::channels::is_uuid(s) => s.clone(),
        Some(Value::String(_)) => {
            return Some(super::note::sdk_invalid(
                "turn.context",
                &[("threadRootId", "Invalid uuid".into())],
            ));
        }
        _ => {
            return Some(super::note::sdk_invalid(
                "turn.context",
                &[("threadRootId", "Required".into())],
            ));
        }
    };
    let only_root = json!({ "threadRootId": root });
    // 메모 읽기를 먼저 — 사람 계정·없는 글·볼 수 없는 채널 거절이 여기서 난다.
    let note = super::note::answer(read, note_write, me, &only_root).await?;
    let plan = super::plan_read::answer(read, me, &only_root).await?;
    Some(compose(note, plan, &me.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(v: Value) -> String {
        super::super::respond::text_result(&v.to_string())
    }

    #[test]
    fn refusal_passes_through_without_doc() {
        let refused = super::super::tools::err("forbidden", "not a member of this channel");
        let out = compose(refused.clone(), ok(json!({"plan": null})), "me");
        assert_eq!(out, refused);
        assert!(!out.contains("\"doc\""));
        let out = compose(ok(json!({"note": null})), refused.clone(), "me");
        assert_eq!(out, refused);
    }

    #[test]
    fn layers_report_sizes() {
        let out = compose(
            ok(json!({"note": {"body": "판단", "updatedAt": "2026-12-01T00:00:00.000Z"}})),
            ok(json!({"plan": null})),
            "me",
        );
        let v = inner(out).unwrap();
        let doc = v["doc"].as_str().unwrap();
        assert!(doc.starts_with("<thread-note>"));
        assert_eq!(v["layers"][0]["name"], "thread-note");
        assert_eq!(v["layers"][0]["chars"], doc.encode_utf16().count());
        assert_eq!(v["layers"].as_array().unwrap().len(), 1);
    }
}
