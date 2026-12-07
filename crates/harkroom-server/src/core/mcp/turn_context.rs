//! TC12a — `turn.context`(읽기 전용): 부른 에이전트 계정으로 이 스레드의 턴 맥락 문서를 조립해 돌려준다.
//! 러너는 아직 이것을 쓰지 않는다(그림자·전환은 뒤 단계).
//!
//! 권한은 새로 짓지 않는다 — 층마다 **기존 읽기를 부른 계정 그대로** 다시 쓴다:
//! - 메모: [`super::note::answer`] 의 읽기(본문 없이) — 그 계정 자신의 메모만, 볼 수 없는 채널은 `forbidden`.
//! - 계획판: [`super::plan_read::answer`] — 같은 채널 가시성 검사.
//!
//! - 사람 말(TC3): [`super::tools::message_read`] 두 번 — 작성자 사람·글 kind user, 그리고 meta.kind ask·delegation(카드 답·위임 원점).
//!   같은 채널 가시성 검사이고, 같은 스레드 안만 읽는다(위쪽 사슬은 링크만).
//!
//! - 부모 계획(TC11): 이 스레드를 그룹으로 이은 부모 스레드(`thread_plan_link`)의 계획판을 [`super::plan_read::answer`] 로 부른 계정
//!   그대로 읽는다. **같은 채널의 부모만**(다른 채널 부모를 펼치면 대리 노출) — 보조 층이라 못 읽으면 그 층만 빠진다.
//!
//! - 작업 사실 줄(TC9): [`crate::core::turn_context_facts::read_facts`] — 부른 계정 자신의 위임·예약·카드·내 단계 PR·다른 턴.
//!   거절이 아니라 보조 층이라, 못 읽으면 그 층만 빠진다.
//!
//! 하나라도 거절(`not_found`·`not_root`·`forbidden`·`agents_only` 등)이면 문서 없이 그 거절을 그대로 돌려준다.
//! 답 모양: `{doc, layers:[{name, chars}]}` — `chars` 는 UTF-16 길이(프롬프트 예산 단위).
use crate::auth::Account;
use crate::core::turn_context_doc::{
    human_words_lines, parent_plan_layer, thread_note_layer, thread_plan_layer,
};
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

/// 사람 말 층 읽기 한 쪽의 쪽 수 상한 — 쪽마다 [`HUMAN_PAGE`] 줄(러너 `human_words_pin::read_rows` 와 같다).
pub const HUMAN_PAGES: usize = 10;
pub const HUMAN_PAGE: i64 = 500;

/// 층 읽기 결과로 답을 짓는다(순수 — 시험용으로 따로 둔다). `human` 은 사람 말 두 읽기의 행(거절이면 `Err(원래 결과)`).
pub fn compose(
    human: Result<(Vec<Value>, Vec<Value>), String>,
    note_result: String,
    plan_result: String,
    parents: &[(String, Value)],
    child_root: &str,
    facts: Option<&Value>,
    me_id: &str,
) -> String {
    let (human_rows, card_rows) = match human {
        Ok(v) => v,
        Err(refused) => return refused,
    };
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
    if let Some(l) = human_words_lines(&human_rows, &card_rows) {
        blocks.push(("human-words", l.join("\n")));
    }
    let note_v = note.get("note").filter(|n| n.is_object());
    if let Some(l) = note_v.and_then(thread_note_layer) {
        blocks.push(("thread-note", l.join("\n")));
    }
    let plan_v = plan.get("plan").filter(|p| p.is_object());
    if let Some(l) = plan_v.and_then(|p| thread_plan_layer(p, me_id)) {
        blocks.push(("thread-plan", l.join("\n")));
    }
    // TC11 — 부모 계획 층은 하나만(같은 채널 부모 중 먼저 이 스레드에 이은 그룹이 보이는 것).
    if let Some(l) = parents
        .iter()
        .find_map(|(root, p)| parent_plan_layer(p, root, child_root, me_id))
    {
        blocks.push(("parent-plan", l.join("\n")));
    }
    if let Some(l) = facts.and_then(crate::core::turn_context_facts::work_facts_layer) {
        blocks.push(("work-facts", l.join("\n")));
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
    let human = human_rows(read, me, &root).await?;
    // 사실 줄은 앞 읽기가 다 통과했을 때만(가시성은 메모·계획판 읽기가 봤다).
    let facts = match (&human, inner(plan.clone())) {
        (Ok(_), Ok(p)) => match channel_of(read, &root).await {
            Some(ch) => {
                let pv = p.get("plan").filter(|v| v.is_object());
                crate::core::turn_context_facts::read_facts(read, &me.id, &root, &ch, pv).await
            }
            None => None,
        },
        _ => None,
    };
    let parents = if human.is_ok() && inner(plan.clone()).is_ok() {
        parent_plans(read, me, &root).await
    } else {
        Vec::new()
    };
    Some(compose(
        human,
        note,
        plan,
        &parents,
        &root,
        facts.as_ref(),
        &me.id,
    ))
}

/// 부모 계획 층에서 볼 부모 수 상한 — 한 스레드가 여러 부모 그룹에 이어질 수 있다.
const PARENT_MAX: i64 = 3;

/// TC11 — 이 스레드를 그룹으로 이은 **같은 채널의** 부모 스레드들과 그 계획판(`thread.plan` 읽기의 `plan`). 부른 계정 그대로
/// [`super::plan_read::answer`] 를 부르므로 가시성 검사는 그쪽 것이다. DB 오류·거절·계획 없음은 그 부모만 빠진다.
async fn parent_plans(read: &PgPool, me: &Account, root: &str) -> Vec<(String, Value)> {
    let parents: Vec<String> = sqlx::query_scalar(
        "select l.parent_root::text from thread_plan_link l \
         join message c on c.id = l.child_root \
         join message p on p.id = l.parent_root and p.deleted_at is null \
         where l.child_root = $1::uuid and p.channel_id = c.channel_id \
         order by l.parent_root limit $2",
    )
    .bind(root)
    .bind(PARENT_MAX)
    .fetch_all(read)
    .await
    .unwrap_or_default();
    let mut out = Vec::new();
    for parent in parents {
        let Some(res) =
            super::plan_read::answer(read, me, &json!({ "threadRootId": parent })).await
        else {
            continue;
        };
        if let Ok(v) = inner(res)
            && let Some(p) = v.get("plan").filter(|p| p.is_object())
        {
            out.push((parent, p.clone()));
        }
    }
    out
}

/// 스레드 머리의 채널 — 메모 읽기가 이미 볼 수 있는 머리인지 봤다. 없으면 `None`(DB 오류도 → TS 와 같은 길).
async fn channel_of(read: &PgPool, root: &str) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "select channel_id::text from message where id = $1::uuid and deleted_at is null",
    )
    .bind(root)
    .fetch_optional(read)
    .await
    .ok()?
}

/// `message.read` 를 since 커서로 [`HUMAN_PAGES`] 쪽까지 — 오래된 것부터 온다. 거절이면 `Err(원래 결과)`.
async fn read_rows(
    read: &PgPool,
    me: &Account,
    base: &Value,
) -> Option<Result<Vec<Value>, String>> {
    let mut rows: Vec<Value> = Vec::new();
    let mut since = 0i64;
    for _ in 0..HUMAN_PAGES {
        let mut args = base.clone();
        args["since"] = json!(since);
        args["limit"] = json!(HUMAN_PAGE);
        let out = super::tools::message_read(read, me, &args).await?;
        let page = match inner(out) {
            Ok(v) => v,
            Err(refused) => return Some(Err(refused)),
        };
        let Some(msgs) = page.get("messages").and_then(Value::as_array) else {
            return Some(Ok(rows));
        };
        let n = msgs.len();
        if let Some(last) = msgs
            .last()
            .and_then(|m| m.get("seq"))
            .and_then(Value::as_i64)
        {
            since = last;
        }
        rows.extend(msgs.iter().cloned());
        if (n as i64) < HUMAN_PAGE {
            break;
        }
    }
    Some(Ok(rows))
}

/// 사람 말 층의 두 읽기 — 사람 글(작성자 사람·kind user), 카드·위임(meta.kind ask·delegation).
async fn human_rows(
    read: &PgPool,
    me: &Account,
    root: &str,
) -> Option<Result<(Vec<Value>, Vec<Value>), String>> {
    let channel = channel_of(read, root).await?;
    let human = json!({"channelId": channel, "threadRootId": root, "authorKind": "human", "kinds": ["user"]});
    let cards =
        json!({"channelId": channel, "threadRootId": root, "metaKinds": ["ask", "delegation"]});
    let h = match read_rows(read, me, &human).await? {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    let c = match read_rows(read, me, &cards).await? {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    Some(Ok((h, c)))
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
        let out = compose(
            Ok((vec![], vec![])),
            refused.clone(),
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            "me",
        );
        assert_eq!(out, refused);
        assert!(!out.contains("\"doc\""));
        let out = compose(
            Ok((vec![], vec![])),
            ok(json!({"note": null})),
            refused.clone(),
            &[],
            "c",
            None,
            "me",
        );
        assert_eq!(out, refused);
        let out = compose(
            Err(refused.clone()),
            ok(json!({"note": null})),
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            "me",
        );
        assert_eq!(out, refused);
    }

    #[test]
    fn layers_report_sizes() {
        let out = compose(
            Ok((vec![], vec![])),
            ok(json!({"note": {"body": "판단", "updatedAt": "2026-12-01T00:00:00.000Z"}})),
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            "me",
        );
        let v = inner(out).unwrap();
        let doc = v["doc"].as_str().unwrap();
        assert!(doc.starts_with("<thread-note>"));
        assert_eq!(v["layers"][0]["name"], "thread-note");
        assert_eq!(v["layers"][0]["chars"], doc.encode_utf16().count());
        assert_eq!(v["layers"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn human_words_layer_comes_first() {
        let human = vec![
            json!({"id": "00000000-0000-4000-8000-000000000001", "seq": 3, "kind": "user",
            "authorId": "00000000-0000-4000-8000-0000000000bb", "createdAt": "2026-12-01T00:00:00.000Z", "body": "진행해"}),
        ];
        let out = compose(
            Ok((human, vec![])),
            ok(json!({"note": {"body": "판단", "updatedAt": "2026-12-01T00:00:00.000Z"}})),
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            "me",
        );
        let v = inner(out).unwrap();
        assert_eq!(v["layers"][0]["name"], "human-words");
        assert_eq!(v["layers"][1]["name"], "thread-note");
        assert!(v["doc"].as_str().unwrap().starts_with("<human-words>"));
    }

    #[test]
    fn work_facts_layer_comes_last() {
        let facts = json!({"wakes": [{"messageId": "00000000-0000-4000-8000-000000000004", "wakeAt": "2026-12-01T01:00:00Z"}]});
        let out = compose(
            Ok((vec![], vec![])),
            ok(json!({"note": {"body": "판단", "updatedAt": "2026-12-01T00:00:00.000Z"}})),
            ok(json!({"plan": null})),
            &[],
            "c",
            Some(&facts),
            "me",
        );
        let v = inner(out).unwrap();
        assert_eq!(v["layers"][1]["name"], "work-facts");
        assert!(v["doc"].as_str().unwrap().ends_with("</work-facts>"));
    }

    #[test]
    fn parent_plan_layer_sits_between_plan_and_facts() {
        let child = "00000000-0000-4000-8000-0000000000c1";
        let parent = "00000000-0000-4000-8000-0000000000a1";
        let pplan = json!({"doc": {"goal": "부모", "groups": [{"id": "g1", "title": "하위", "linkedRootId": child}]},
            "rev": 1, "updatedAt": "2026-12-01T00:00:00.000Z"});
        let unrelated = json!({"doc": {"goal": "다른 부모", "groups": [{"id": "g1", "title": "남"}]},
            "rev": 1, "updatedAt": "2026-12-01T00:00:00.000Z"});
        let facts = json!({"wakes": [{"messageId": "00000000-0000-4000-8000-000000000004", "wakeAt": "2026-12-01T01:00:00Z"}]});
        let out = compose(
            Ok((vec![], vec![])),
            ok(json!({"note": {"body": "판단", "updatedAt": "2026-12-01T00:00:00.000Z"}})),
            ok(json!({"plan": null})),
            &[("x".into(), unrelated), (parent.into(), pplan)],
            child,
            Some(&facts),
            "me",
        );
        let v = inner(out).unwrap();
        let names: Vec<&str> = v["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["thread-note", "parent-plan", "work-facts"]);
        assert!(
            v["doc"]
                .as_str()
                .unwrap()
                .contains(&format!("harkroom://message/{parent}"))
        );
    }
}
