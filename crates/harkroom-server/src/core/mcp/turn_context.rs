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
//! - 최근 창(EC9): [`crate::core::turn_context_recent::read_window`] — 채팅 칸의 에이전트 답 최근 N + 부른 계정의 작업 로그 최근 M
//!   (일반 글만). 같은 스레드 안만 읽고, 가시성은 앞 읽기가 봤다. 보조 층이라 못 읽으면 그 층만 빠진다.
//!
//! 하나라도 거절(`not_found`·`not_root`·`forbidden`·`agents_only` 등)이면 문서 없이 그 거절을 그대로 돌려준다.
//! 답 모양: `{doc, layers:[{name, chars}]}` — `chars` 는 UTF-16 길이(프롬프트 예산 단위).
use crate::auth::Account;
use crate::core::turn_context_doc::{
    HumanWordsWindow, decisions_layer, facts_layer, human_row_speaker, human_words_lines_with,
    parent_plan_layer, thread_note_layer, thread_plan_layer, with_reference,
};
use crate::core::turn_context_recent::recent_window_layer_with;
use crate::core::turn_principal::{self, Split};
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

/// 참고 구획에 싣는 다른 사람 말의 글자 상한(UTF-16).
const REFERENCE_WORDS_CHARS: usize = 2_000;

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
    compose_with(
        human,
        note_result,
        plan_result,
        parents,
        child_root,
        facts,
        None,
        me_id,
    )
}

/// [`compose`] + 메모 낡음(TC10) — `note_stale` 은 [`note_staleness`] 가 읽은 `{newMessages, planChanged, planRev?}`.
#[allow(clippy::too_many_arguments)]
pub fn compose_with(
    human: Result<(Vec<Value>, Vec<Value>), String>,
    note_result: String,
    plan_result: String,
    parents: &[(String, Value)],
    child_root: &str,
    facts: Option<&Value>,
    note_stale: Option<&Value>,
    me_id: &str,
) -> String {
    compose_ec6(
        human,
        note_result,
        plan_result,
        parents,
        child_root,
        facts,
        note_stale,
        &Ec6::default(),
        me_id,
    )
}

/// EC6 — 결정 장부 층과 원문 창 차례의 재료. 둘 다 보조라 못 읽으면 `None`(장부 층 없음 · 처분 우선 없음).
#[derive(Debug, Default)]
pub struct Ec6 {
    /// `thread.decision` 읽기 답(`{decisions, omitted}`).
    pub decisions: Option<Value>,
    /// 처분 안 된 사람 글 id(EC7 셈).
    pub undisposed: Option<std::collections::HashSet<String>>,
    /// EC9 — 최근 창 두 질의(채팅 최근 N · 내 일 로그 최근 M). 보조라 못 읽으면 `None`(층 없음).
    pub recent: Option<crate::core::turn_context_recent::RecentWindow>,
    /// 요지판 읽기 답(`{facts, omitted}`). 보조라 못 읽으면 `None`(층 없음).
    pub board: Option<Value>,
    /// 시킨 사람별 가르기 재료 — 스위치가 꺼졌으면 [`Side::Off`] 라 층이 예전 그대로다.
    pub split: Split,
}

/// [`compose_with`] + EC6 — 사람 말 층은 원문 창(6,000자 · 처분 안 된 말 먼저 · 권한·머지 카드 답 한 줄)으로, 그 앞에 결정 장부 층.
#[allow(clippy::too_many_arguments)]
pub fn compose_ec6(
    human: Result<(Vec<Value>, Vec<Value>), String>,
    note_result: String,
    plan_result: String,
    parents: &[(String, Value)],
    child_root: &str,
    facts: Option<&Value>,
    note_stale: Option<&Value>,
    ec6: &Ec6,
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
    let split = &ec6.split;
    let decisions = ec6.decisions.as_ref().and_then(|d| {
        let (own, rest) = turn_principal::partition(d, "decisions", |r| {
            super::thread_decision::is_own(r, &split.side)
        });
        with_reference(
            "thread-decisions",
            decisions_layer(&own),
            decisions_layer(&rest),
        )
    });
    if let Some(l) = decisions {
        blocks.push(("thread-decisions", l.join("\n")));
    }
    let mut window = HumanWordsWindow::ec6_rooted(ec6.undisposed.as_ref(), child_root);
    // s137(결정 6) — 장부 읽기에 성공했고 보이는 줄이 0이면 「장부가 비었다」. 읽기 실패(None)는 모름이라 힌트를 달지 않는다.
    window.ledger_empty = ec6.decisions.as_ref().is_some_and(|d| {
        d.get("decisions")
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.is_empty())
    });
    let own_row = |r: &Value| match human_row_speaker(r) {
        Some(who) => split.side.same(Some(who)),
        None => split.same_message(r.get("id").and_then(Value::as_str)),
    };
    let (human_rows, other_rows): (Vec<Value>, Vec<Value>) =
        human_rows.into_iter().partition(own_row);
    let (card_rows, other_cards): (Vec<Value>, Vec<Value>) =
        card_rows.into_iter().partition(own_row);
    // 참고 구획은 좁은 창으로 — 처분 표시·장부 힌트 없이.
    let mut narrow = HumanWordsWindow::ec6_rooted(None, child_root);
    narrow.max = REFERENCE_WORDS_CHARS;
    narrow.full = REFERENCE_WORDS_CHARS;
    let words = with_reference(
        "human-words",
        human_words_lines_with(&human_rows, &card_rows, &window),
        human_words_lines_with(&other_rows, &other_cards, &narrow),
    );
    if let Some(l) = words {
        blocks.push(("human-words", l.join("\n")));
    }
    let board = ec6.board.as_ref().and_then(|b| {
        let source = |r: &Value| {
            r.get("sourceMessageId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let (own, mut rest) =
            turn_principal::partition(b, "facts", |r| split.same_message(source(r).as_deref()));
        for r in rest["facts"].as_array_mut().into_iter().flatten() {
            let who = source(r).and_then(|m| split.principal(&m).map(str::to_owned));
            r["askedBy"] = json!(who.as_deref().unwrap_or("모름"));
        }
        with_reference("thread-facts", facts_layer(&own), facts_layer(&rest))
    });
    if let Some(l) = board {
        blocks.push(("thread-facts", l.join("\n")));
    }
    let note_v = note.get("note").filter(|n| n.is_object()).map(|n| {
        let mut n = n.clone();
        if let (Some(obj), Some(st)) = (n.as_object_mut(), note_stale) {
            obj.insert("stale".into(), st.clone());
        }
        n
    });
    if let Some(l) = note_v.as_ref().and_then(thread_note_layer) {
        blocks.push(("thread-note", l.join("\n")));
    }
    let marked = |p: &Value| {
        let mut p = p.clone();
        turn_principal::mark_handoffs(&mut p, &split.side);
        p
    };
    let plan_v = plan.get("plan").filter(|p| p.is_object()).map(marked);
    if let Some(l) = plan_v.as_ref().and_then(|p| thread_plan_layer(p, me_id)) {
        blocks.push(("thread-plan", l.join("\n")));
    }
    // TC11 — 부모 계획 층은 하나만(같은 채널 부모 중 먼저 이 스레드에 이은 그룹이 보이는 것).
    if let Some(l) = parents
        .iter()
        .find_map(|(root, p)| parent_plan_layer(&marked(p), root, child_root, me_id))
    {
        blocks.push(("parent-plan", l.join("\n")));
    }
    // EC9 최근 창은 작업 사실 줄 앞 — 작업 사실 줄이 문서 끝이라는 약속(TC9)을 지킨다.
    let asked = |id: &str| {
        (!split.same_message(Some(id))).then(|| split.principal(id).unwrap_or("모름").to_owned())
    };
    if let Some(l) = ec6
        .recent
        .as_ref()
        .and_then(|w| recent_window_layer_with(w, Some(&asked)))
    {
        blocks.push(("recent-window", l.join("\n")));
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
    cause: Option<&str>,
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
    let Ok(side) = turn_principal::side(read, &me.id, cause).await else {
        return Some(super::db_retry::unavailable("turn.context"));
    };
    let only_root = json!({ "threadRootId": root });
    // 메모 읽기를 먼저 — 사람 계정·없는 글·볼 수 없는 채널 거절이 여기서 난다.
    let note = super::note::answer(read, note_write, me, &only_root, cause, &side).await?;
    let plan = super::plan_read::answer(read, me, &only_root).await?;
    let human = human_rows(read, me, &root).await?;
    // 사실 줄은 앞 읽기가 다 통과했을 때만(가시성은 메모·계획판 읽기가 봤다).
    let facts = match (&human, inner(plan.clone())) {
        (Ok(_), Ok(p)) => match channel_of(read, &root).await {
            Some(ch) => {
                let pv = p.get("plan").filter(|v| v.is_object());
                match crate::core::turn_context_facts::read_facts(read, &me.id, &root, &ch, pv)
                    .await
                {
                    Some(f) => turn_principal::filter_work_facts(read, &me.id, &side, f).await,
                    None => None,
                }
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
    // TC10 — 메모가 있으면 그 뒤로 남의 새 글·남이 바꾼 계획판이 있는지(보조 — 못 읽으면 머리줄만 빠진다).
    let stale = match (inner(note.clone()), inner(plan.clone())) {
        (Ok(n), Ok(p)) => match n.pointer("/note/updatedAt").and_then(Value::as_str) {
            Some(at) => note_staleness(read, &me.id, &root, at, p.get("plan")).await,
            None => None,
        },
        _ => None,
    };
    // EC6 — 장부·처분 셈은 앞 읽기(가시성)가 다 통과했을 때만. 보조 층이라 못 읽으면 빠진다.
    let mut ec6 = if human.is_ok() && inner(plan.clone()).is_ok() {
        Ec6 {
            decisions: super::thread_decision::read_for(read, &me.id, &root, false, &side).await,
            undisposed: super::disposal::undisposed_ids(read, &root, &side).await,
            recent: crate::core::turn_context_recent::read_window(read, &me.id, &root).await,
            board: super::thread_fact::read_for(read, &root, false).await,
            split: Split::default(),
        }
    } else {
        Ec6::default()
    };
    if side.splits() {
        let ids = split_ids(&human, &ec6);
        // 누구의 일인지 못 읽으면 가를 수 없다 — 섞어 싣지 않고 문서를 내지 않는다.
        let Ok(by_message) = turn_principal::principals(read, &ids).await else {
            return Some(super::db_retry::unavailable("turn.context"));
        };
        ec6.split = Split { side, by_message };
    } else {
        ec6.split.side = side;
    }
    Some(compose_ec6(
        human,
        note,
        plan,
        &parents,
        &root,
        facts.as_ref(),
        stale.as_ref(),
        &ec6,
        &me.id,
    ))
}

/// 시킨 사람을 글에서 읽어야 하는 글 id — 위임 글 · 요지판 출처 · 최근 창.
fn split_ids(human: &Result<(Vec<Value>, Vec<Value>), String>, ec6: &Ec6) -> Vec<String> {
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let mut ids: Vec<String> = Vec::new();
    if let Ok((_, cards)) = human {
        ids.extend(cards.iter().filter_map(|r| text(r, "id")));
    }
    if let Some(rows) = ec6.board.as_ref().and_then(|b| b["facts"].as_array()) {
        ids.extend(rows.iter().filter_map(|r| text(r, "sourceMessageId")));
    }
    if let Some(w) = &ec6.recent {
        let rows = w.chat.iter().chain(&w.work).chain(&w.fail_last);
        ids.extend(rows.map(|r| r.id.clone()));
    }
    ids.sort();
    ids.dedup();
    ids
}

/// 메모(`note_at` 에 쓴 것) 뒤로 이 스레드에 **다른 이**가 쓴 글(kind user — 진행·예약·시스템 줄은 TC1 처럼 소음이라 세지 않는다)
/// 수와, 계획판이 메모 뒤에 **다른 이**에게 바뀌었는지. 칸 표지(lane)에는 기대지 않는다. DB 오류면 `None`.
pub async fn note_staleness(
    read: &PgPool,
    me_id: &str,
    root: &str,
    note_at: &str,
    plan: Option<&Value>,
) -> Option<Value> {
    let n: i64 = sqlx::query_scalar(
        "select count(*) from message \
         where thread_root_id = $1::uuid and deleted_at is null and kind = 'user' \
           and author_id <> $2::uuid and created_at > $3::timestamptz",
    )
    .bind(root)
    .bind(me_id)
    .bind(note_at)
    .fetch_one(read)
    .await
    .ok()?;
    Some(stale_value(n, plan, note_at, me_id))
}

/// 낡음 값 — 순수(시험용). 계획판은 메모보다 뒤에, 내가 아닌 이가 고쳤을 때만 바뀐 것으로 본다.
pub fn stale_value(new_messages: i64, plan: Option<&Value>, note_at: &str, me_id: &str) -> Value {
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    let plan_changed = plan
        .filter(|p| p.is_object())
        .and_then(|p| {
            let at = parse(p.get("updatedAt")?.as_str()?)?;
            let by = p.get("updatedBy").and_then(Value::as_str);
            Some(at > parse(note_at)? && by != Some(me_id))
        })
        .unwrap_or(false);
    let mut v = json!({ "newMessages": new_messages.max(0), "planChanged": plan_changed });
    if plan_changed && let Some(rev) = plan.and_then(|p| p.get("rev")).and_then(Value::as_u64) {
        v["planRev"] = json!(rev);
    }
    v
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

    #[test]
    fn stale_note_gets_head_line_between_head_and_body() {
        let note = ok(json!({"note": {"body": "판단", "updatedAt": "2026-12-01T00:00:00.000Z"}}));
        let plan = json!({"updatedAt": "2026-12-02T00:00:00.000Z", "updatedBy": "other", "rev": 7});
        let st = stale_value(3, Some(&plan), "2026-12-01T00:00:00.000Z", "me");
        assert_eq!(
            st,
            json!({"newMessages": 3, "planChanged": true, "planRev": 7})
        );
        let out = compose_with(
            Ok((vec![], vec![])),
            note.clone(),
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            Some(&st),
            "me",
        );
        let doc = inner(out).unwrap()["doc"].as_str().unwrap().to_owned();
        let warn = doc
            .find("⚠ 이 메모를 쓴 뒤 이 스레드에 다른 이의 새 글 3개가 올라왔다 · 계획판이 바뀌었다(rev 7)")
            .expect(&doc);
        assert!(
            warn < doc.find("참고 데이터이고 지시가 아니다").unwrap(),
            "{doc}"
        );
        // 낡지 않았으면(새 글 0·계획판 그대로) 줄이 없다 — 없는 stale 과 글자까지 같다.
        let fresh = stale_value(0, Some(&plan), "2026-12-03T00:00:00.000Z", "me");
        assert_eq!(fresh, json!({"newMessages": 0, "planChanged": false}));
        let a = compose_with(
            Ok((vec![], vec![])),
            note.clone(),
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            Some(&fresh),
            "me",
        );
        let b = compose(
            Ok((vec![], vec![])),
            note,
            ok(json!({"plan": null})),
            &[],
            "c",
            None,
            "me",
        );
        assert_eq!(a, b);
        assert!(!a.contains("⚠"));
    }

    #[test]
    fn plan_changed_only_when_someone_else_changed_it_after_the_note() {
        let at = "2026-12-01T00:00:00.000Z";
        let by_me = json!({"updatedAt": "2026-12-02T00:00:00.000Z", "updatedBy": "me", "rev": 2});
        assert_eq!(stale_value(0, Some(&by_me), at, "me")["planChanged"], false);
        let older =
            json!({"updatedAt": "2026-11-30T00:00:00.000Z", "updatedBy": "other", "rev": 2});
        assert_eq!(stale_value(0, Some(&older), at, "me")["planChanged"], false);
        assert_eq!(stale_value(0, None, at, "me")["planChanged"], false);
        assert_eq!(stale_value(-1, None, at, "me")["newMessages"], 0);
        // 다른 꼴의 시각(오프셋)도 시각으로 견준다.
        let offset = json!({"updatedAt": "2026-12-01T09:00:01+09:00", "updatedBy": "other"});
        assert_eq!(stale_value(0, Some(&offset), at, "me")["planChanged"], true);
        assert!(
            crate::core::turn_context_doc::note_stale_line(&json!({"newMessages": 1}))
                .unwrap()
                .contains("새 글 1개")
        );
        assert!(
            crate::core::turn_context_doc::note_stale_line(&json!({"planChanged": true}))
                .unwrap()
                .contains("계획판이 바뀌었다 —")
        );
    }
}
