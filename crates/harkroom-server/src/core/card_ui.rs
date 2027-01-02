//! R5 카드 통합 B, Q1 — 읽을 때 붙이는 `uiOrigin`·`cardUi`(서버 투영). DB 에 쓰지 않는다(새 칸 없음, `message.ui` 도 안 쓴다 — B5③).
//!
//! - [`ui_origin`] 은 전함수다. 순서가 규칙이다(security B4): `kind != 'user'` → null, `ui` 가 있으면 `agent`(meta 가 무엇이든),
//!   서버 권한 칸(`permissionRequest`·`permissionMirror`·`mergeDenial`·`blocked`) → `server_grant`, ask·askBundle → `server_choice`.
//! - [`project_card_ui`] 는 같은 글의 meta 만 읽는다. 보는 사람에 따른 값(답한 것·열림·내 차례·allowedClickers)은 트리에 없다(B7) —
//!   모든 보는 사람에게 같은 트리다. 누르는 컴포넌트의 `value` 는 위치 토큰("0","1",…)뿐이고, 화면은 그 위치를 meta 로 옮긴다(Q0 ②).
//! - askBundle 트리는 줄 **위치**(BundleRow `item`)만 싣는다 — 원본 카드의 상태(답·닫힘·옵션)는 서버가 읽지도 싣지도 않는다.
//!   그래서 여기서는 가시성(channel_visible)을 다시 잴 것이 없다(B8). 화면이 원본을 열 때 보는 사람의 가시성으로 읽는다.
//! - ScopeList 값은 서버가 적은 레코드 칸에서만 온다(사유 글 아님). 에이전트가 쓴 글(ask 물음·권한 사유)은 `agent-*` Text 에만(B9).
//! - 지은 트리는 서버 층 검사([`a2ui_check::assert_server_tree`])로 단언한다. 실패·크기 초과면 `None`(B6 — 화면은 옛 카드).
use super::a2ui_check::{self, CATALOG_ID, UiUse};
use serde_json::{Value, json};

pub const ORIGIN_AGENT: &str = "agent";
pub const ORIGIN_SERVER_CHOICE: &str = "server_choice";
pub const ORIGIN_SERVER_GRANT: &str = "server_grant";

/// 서버만 쓰는 권한 카드 칸. 하나라도 있으면 `server_grant`.
const GRANT_KEYS: [&str; 4] = [
    "permissionRequest",
    "permissionMirror",
    "mergeDenial",
    "blocked",
];
/// ui-action 이 받지 않는 카드 글의 meta 칸(B5②).
const CARD_KEYS: [&str; 6] = [
    "ask",
    "askBundle",
    "permissionRequest",
    "permissionMirror",
    "mergeDenial",
    "blocked",
];
const SURFACE: &str = "card";
/// 선택지 라벨 상한 = 스키마 `choiceOptionLabel` = message.ask 입구 상한(200). 입구가 받은 글을 그대로 보인다 —
/// 40 으로 자르면 말줄임 없이 뒤가 사라졌다. 자르기는 입구 밖 옛 행을 위한 방어로만 남긴다.
const OPTION_LABEL_MAX: usize = a2ui_check::CHOICE_OPTION_LABEL_MAX;
const SCOPE_VALUE_MAX: usize = 200;
const REPLY_LABEL: &str = "Reply";

fn present(meta: &Value, key: &str) -> bool {
    meta.get(key).is_some_and(|v| !v.is_null())
}

/// shared `readAskMeta` 와 같은 판정(권한 카드 예외는 3단계가 먼저 잡으므로 여기서는 2..=5 개만).
fn read_ask(meta: &Value) -> Option<&Value> {
    if meta.get("kind")?.as_str()? != "ask" {
        return None;
    }
    let ask = meta.get("ask")?;
    let options = ask.get("options")?.as_array()?;
    if !(super::ask::ASK_MIN_OPTIONS..=super::ask::ASK_MAX_OPTIONS).contains(&options.len()) {
        return None;
    }
    if !options
        .iter()
        .all(|o| o["id"].is_string() && o["label"].is_string())
    {
        return None;
    }
    let to = ask.get("to")?;
    match to.get("kind")?.as_str()? {
        "human" => {}
        "account" if to["accountId"].is_string() => {}
        _ => return None,
    }
    Some(ask)
}

/// shared `askTakesText`.
fn ask_takes_text(meta: &Value) -> bool {
    [
        "permissionRequest",
        "permissionMirror",
        "mergeDenial",
        "chainBackstop",
        super::device_wait::CARD_KEY,
    ]
    .iter()
    .all(|k| meta.get(k).is_none())
}

/// 출처 도장(B4) — 전함수, 순서 고정.
pub fn ui_origin(kind: &str, ui: &Value, meta: &Value) -> Option<&'static str> {
    if kind != "user" {
        return None;
    }
    if !ui.is_null() {
        return Some(ORIGIN_AGENT);
    }
    if GRANT_KEYS.iter().any(|k| present(meta, k)) {
        return Some(ORIGIN_SERVER_GRANT);
    }
    if read_ask(meta).is_some() || meta.get("kind").and_then(Value::as_str) == Some("askBundle") {
        return Some(ORIGIN_SERVER_CHOICE);
    }
    None
}

/// ui-action(그림 버튼 누름)이 받지 않는 카드 글인가(B5②). `ui` 가 있어도 카드면 404 다.
pub fn is_card_meta(meta: &Value) -> bool {
    matches!(
        meta.get("kind").and_then(Value::as_str),
        Some("ask" | "askBundle")
    ) || CARD_KEYS.iter().any(|k| present(meta, k))
}

fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn surface(components: Vec<Value>) -> Value {
    json!([
        { "version": "1.0", "createSurface": { "surfaceId": SURFACE, "catalogId": CATALOG_ID } },
        { "version": "1.0", "updateComponents": { "surfaceId": SURFACE, "components": components } },
    ])
}

fn with_root(mut children: Vec<Value>) -> Option<Value> {
    if children.is_empty() {
        return None;
    }
    let ids: Vec<Value> = children.iter().map(|c| c["id"].clone()).collect();
    let mut all = vec![json!({ "id": "root", "component": "Column", "children": ids })];
    all.append(&mut children);
    Some(surface(all))
}

fn ask_tree(meta: &Value) -> Option<Value> {
    let ask = read_ask(meta)?;
    let mut out = Vec::new();
    if let Some(p) = ask
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        out.push(
            json!({ "id": "agent-prompt", "component": "Text", "text": p, "variant": "body" }),
        );
    }
    let options: Vec<Value> = ask["options"]
        .as_array()?
        .iter()
        .enumerate()
        .map(|(i, o)| {
            json!({ "label": truncate(o["label"].as_str().unwrap_or(""), OPTION_LABEL_MAX), "value": i.to_string() })
        })
        .collect();
    out.push(json!({ "id": "choice", "component": "ChoicePicker", "options": options }));
    if ask_takes_text(meta) {
        out.push(json!({ "id": "text", "component": "TextField", "label": REPLY_LABEL }));
    }
    with_root(out)
}

/// 묶음 카드 — 줄 위치만. 원본 카드(`rootId`)의 상태는 읽지 않는다(B8).
fn bundle_tree(meta: &Value) -> Option<Value> {
    let items = meta.get("askBundle")?.get("items")?.as_array()?;
    let out = (0..items.len())
        .map(|i| json!({ "id": format!("item-{i}"), "component": "BundleRow", "item": i }))
        .collect();
    with_root(out)
}

fn scalar(v: Option<&Value>) -> Option<String> {
    let s = match v? {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    Some(truncate(&s, SCOPE_VALUE_MAX))
}

fn row(rows: &mut Vec<Value>, field: &str, v: Option<String>) {
    if let Some(v) = v {
        rows.push(json!({ "field": field, "value": v }));
    }
}

/// 권한 요청(또는 그 거울) 레코드의 범위 줄 — 서버가 적은 칸만. `reason` 은 여기 오지 않는다.
fn permission_scope(pr: &Value) -> Vec<Value> {
    let mut rows = Vec::new();
    let target = scalar(pr.get("target"));
    match pr.get("kind").and_then(Value::as_str) {
        Some("merge") => row(
            &mut rows,
            "repo",
            target.map(|t| t.strip_prefix("repo:").unwrap_or(&t).to_string()),
        ),
        _ => row(&mut rows, "rule", target),
    }
    if let Some(once) = pr.get("once") {
        row(&mut rows, "pr", scalar(once.get("number")));
        row(&mut rows, "head", scalar(once.get("headSha")));
    }
    row(&mut rows, "account", scalar(pr.get("agentId")));
    row(&mut rows, "channel", scalar(pr.get("channelId")));
    row(&mut rows, "expires", scalar(pr.get("expiresAt")));
    rows
}

fn ask_options(meta: &Value) -> Option<&Value> {
    meta.get("ask")?.get("options")
}

/// 같은 글의 `meta.ask.options` 에 이 id 의 선택지가 있나.
fn ask_has_option(meta: &Value, id: &str) -> bool {
    super::permission_card::offers(ask_options(meta), id)
}

/// [승인]·[다시 승인]이 답할 선택지가 있나.
fn has_standing_option(meta: &Value) -> bool {
    super::permission_card::offers_standing(ask_options(meta))
}

fn grant_tree(meta: &Value) -> Option<Value> {
    let mut out = Vec::new();
    let mut scope = Vec::new();
    let mut grants: Vec<&str> = Vec::new();
    let mut account = false;
    // 위치가 적힌 카드는 이 그림에 저장소와 위치를 적을 칸이 없다 — 앱의 카드가 그린다. 거울도 같다.
    if ["permissionRequest", "permissionMirror"].iter().any(|k| {
        meta.get(k)
            .and_then(|r| r.get(super::grant_place::META_KEY))
            .is_some_and(Value::is_object)
    }) {
        return None;
    }
    // 여러 스레드가 같이 기다리는 카드와 그 다른 스레드의 줄도 앱이 그린다 — 이 그림에는 허락이 미치는 스레드와 [카드 보기]를 적을 칸이 없다.
    if meta.pointer("/permissionMirror/sameRequest") == Some(&Value::Bool(true))
        || meta
            .pointer("/permissionRequest/alsoThreads")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    {
        return None;
    }
    if let Some(pr) = meta.get("permissionRequest").filter(|v| v.is_object()) {
        // 단추가 셋인 명령 카드는 이 그림이 시킨 사람·7일 경고·[이번 한 번]을 말하지 못한다 — 앱의 카드가 그린다.
        if pr
            .get(super::approval_line::META_KEY)
            .is_some_and(Value::is_object)
        {
            return None;
        }
        // 일에 더하는 카드는 보는 사람마다 다르다(어느 일인지, 버튼이 있는지) — 투영하지 않고 앱의 카드가 그린다.
        if pr.get("work").is_some() {
            return None;
        }
        if let Some(r) = pr
            .get("reason")
            .and_then(Value::as_str)
            .filter(|r| !r.is_empty())
        {
            out.push(
                json!({ "id": "agent-note", "component": "Text", "text": r, "variant": "body" }),
            );
        }
        scope = permission_scope(pr);
        match pr.get("status").and_then(Value::as_str) {
            None | Some("pending") => {
                // [승인] — 누르면 같은 글의 ask 선택지 가운데 주 승인(`approve_mandate`→`approve_new_mandate`→`approve`)을 답한다
                // (데스크톱 `permissionOptionFor`·모바일 `card_press`). 그런 선택지가 없는 카드(CI 거절 카드, 위임장을 세울 수
                // 없어 [위임장 만들고 더하기]를 뺀 카드)에서는 눌러도 요청이 가지 않으니 싣지 않는다 — [이번 한 번]이 주 버튼이다.
                if has_standing_option(meta) {
                    grants.push("approve");
                }
                grants.push("decline");
                // [이번 턴만] — 같은 글의 ask 선택지에 `approve_turn` 이 있을 때만(위임장 있는 tool 카드, Q4).
                if ask_has_option(meta, "approve_turn") {
                    grants.push("approve_turn");
                }
                if pr.get("once").is_some_and(Value::is_object) {
                    grants.push("approve_once");
                    account = true;
                }
            }
            // [다시 승인]도 같은 선택지로 답한다 — 없으면 싣지 않는다.
            Some("expired") if has_standing_option(meta) => grants.push("reapprove"),
            _ => {}
        }
    } else if let Some(md) = meta.get("mergeDenial").filter(|v| v.is_object()) {
        row(&mut scope, "repo", scalar(md.get("repo")));
        row(&mut scope, "pr", scalar(md.get("number").or(md.get("pr"))));
        row(&mut scope, "head", scalar(md.get("headSha")));
        row(&mut scope, "account", scalar(md.get("agentId")));
        // 이미 줬거나(granted) PR 이 닫혀 쓸모없어진(obsolete) 거절에는 버튼이 없다(MergeDenialPanel 과 같다).
        if md.get("granted").is_none_or(Value::is_null)
            && md.get("obsolete").is_none_or(Value::is_null)
        {
            grants.push("grant_7d");
        }
    } else if let Some(b) = meta.get("blocked").filter(|v| v.is_object()) {
        row(
            &mut scope,
            "rule",
            scalar(b.get("lastCode").or(b.get("code"))),
        );
        row(&mut scope, "account", scalar(b.get("agentId")));
    } else if let Some(m) = meta.get("permissionMirror").filter(|v| v.is_object()) {
        // 거울은 보기만 한다 — 결정 버튼은 원본 카드에 있다.
        scope = permission_scope(m);
    }
    if !scope.is_empty() {
        out.push(json!({ "id": "scope", "component": "ScopeList", "rows": scope }));
    }
    for g in grants {
        out.push(json!({ "id": format!("grant-{g}"), "component": "GrantButton", "grant": g }));
    }
    if account {
        out.push(json!({ "id": "account", "component": "AccountSelect" }));
    }
    with_root(out)
}

/// 서버 투영(Q1). `origin` 이 서버 층일 때만 트리를 짓고, 서버 층 검사를 지나야 돌려준다(B6).
pub fn project_card_ui(meta: &Value, origin: Option<&str>) -> Option<Value> {
    // 소유자 확인 카드는 앱이 소유자에게만 내용을 따로 받아 그린다 — 허락 버튼이 있는 공용 트리를 싣지 않는다.
    if meta
        .pointer("/permissionRequest/kind")
        .and_then(Value::as_str)
        .is_some_and(super::owner_ask::is_kind)
    {
        return None;
    }
    let (tree, usage) = match origin? {
        ORIGIN_SERVER_CHOICE => {
            let t = if meta.get("kind").and_then(Value::as_str) == Some("askBundle") {
                bundle_tree(meta)
            } else {
                ask_tree(meta)
            };
            (t?, UiUse::ServerChoice)
        }
        ORIGIN_SERVER_GRANT => (grant_tree(meta)?, UiUse::ServerGrant),
        _ => return None,
    };
    a2ui_check::assert_server_tree(&tree, usage).ok()?;
    Some(tree)
}

/// 행 JSON(`kind`·`ui`·`meta` 가 있는 메시지 객체 글자)의 맨 끝에 `uiOrigin`·`cardUi` 를 붙인다. 다시 파싱해 칸 순서를
/// 바꾸지 않는다 — 끝 `}` 앞에 끼운다. 못 읽는 행은 그대로 둔다.
pub fn attach(body: &mut String) {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return;
    };
    let origin = ui_origin(v["kind"].as_str().unwrap_or(""), &v["ui"], &v["meta"]);
    let card = project_card_ui(&v["meta"], origin);
    if body.ends_with('}') {
        body.pop();
        body.push_str(",\"uiOrigin\":");
        body.push_str(&json!(origin).to_string());
        body.push_str(",\"cardUi\":");
        body.push_str(&card.unwrap_or(Value::Null).to_string());
        body.push('}');
    }
}

/// 실시간 이벤트(`message.created`·`message.updated`)의 `message` 에 목록·읽기와 같은 `uiOrigin`·`cardUi` 를 붙인다(Q4).
/// 같은 순수 함수다 — 보는 사람 값 없음(모든 받는 사람이 같은 트리). outbox 줄의 `message.ui` 는 그대로 둔다.
pub fn attach_event(e: &mut Value) {
    if !matches!(
        e.get("type").and_then(Value::as_str),
        Some("message.created" | "message.updated")
    ) {
        return;
    }
    let Some(m) = e.get_mut("message").and_then(Value::as_object_mut) else {
        return;
    };
    let null = Value::Null;
    let kind = m.get("kind").and_then(Value::as_str).unwrap_or("");
    let origin = ui_origin(
        kind,
        m.get("ui").unwrap_or(&null),
        m.get("meta").unwrap_or(&null),
    );
    let card = project_card_ui(m.get("meta").unwrap_or(&null), origin);
    m.insert("uiOrigin".into(), json!(origin));
    m.insert("cardUi".into(), card.unwrap_or(Value::Null));
}

#[cfg(test)]
#[path = "card_ui_tests.rs"]
mod tests;
