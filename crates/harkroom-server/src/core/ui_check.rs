//! 체크 목록 ✓(카탈로그 v5 `Checklist`) — `POST /messages/{id}/ui-check`. 에이전트가 그린 목록의 항목을 사람이 켜고 끈다.
//! 항목마다 공유 상태 한 행(`message_ui_check`)이고, ✓ 는 줄을 세우지도 턴을 깨우지도 않는다. `notify = all_done` 인 목록이
//! 처음 다 찼을 때만 그린 에이전트를 한 번 깨운다.
//!
//! security 설계 판정의 조건을 이 파일이 지는 몫:
//! - 1 쓰는 길은 이 사람 세션 라우트 하나다(에이전트·오퍼레이터 토큰·MCP 쓰기 없음). (컴포넌트, 항목) id 는 **저장된 `ui`** 에서
//!   다시 찾아 있을 때만 받는다. 사람이 쓴 글·시스템 줄·지운 글·보관 채널·꺼진 에이전트·카드 글은 404.
//! - 2 누를 때마다 채널 가시성·`invoke_gate::may_invoke`·requester 를 다시 잰다. 상한: 사람×스레드 분당 30 · 사람 시간당 300
//!   (프로세스 안 리미터 — 서버 replicas 1 을 전제로 한다).
//! - 3 ✓ 한 사람은 계정 id 로만 저장·전달한다(표시 이름·handle 없음). 라벨은 저장하지 않고 이벤트에도 싣지 않는다.
//! - 4 `all_done` 깨움은 (글, 컴포넌트)당 한 번 — `message_ui_check_notify` 기본 키가 지킨다. 해제해도 다시 무장하지 않는다.
//! - 5 깨움 줄(`kind = 'system'`, `meta.uiCheck`, 글쓴이 = 마지막 ✓ 한 사람, 부름 없음, 위임 키 없음)은 사람 원인이 아니다 —
//!   `lease_read`·골든 `grant_read_lease`·`turn_lease_cause` 가 누름 줄(`meta.uiAction`)과 같은 자리에서 뺀다.
//! - 7 행의 `label_hash` 가 지금 라벨과 다르면 그 ✓ 는 없는 것으로 읽는다.
//! - 10 스위치 `HARKROOM_UI_CHECKLIST`(기본 off)가 꺼져 있으면 라우트는 404, `message.post` 는 Checklist 를 받지 않는다.
use crate::auth::{RequireAccount, Via};
use crate::core::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, Rejection,
};
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::routes::AppState;
use crate::write::Body;
use crate::writes_settings::{bad, body_then, write_pool};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}
macro_rules! db {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return internal(e),
        }
    };
}

pub const SWITCH_ENV: &str = "HARKROOM_UI_CHECKLIST";
pub const COMPONENT: &str = "Checklist";

/// 스위치 글자 → 켜졌나(순수). `on` 만 켠다 — 그 밖(없음·오타)은 꺼짐이다.
pub fn parse_switch(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("on")
    )
}

pub fn switch_on() -> bool {
    parse_switch(crate::env_once::get(&crate::env_once::UI_CHECKLIST))
}

/// 이 라우트가 쓰기 풀로 쓰는 권한(표, 권한) — homelab `front-rw-grants.yaml` 의 쓰기 역할에 있어야 한다. 새로 필요한 것은
/// `message_ui_check` SELECT·INSERT·UPDATE 와 `message_ui_check_notify` SELECT·INSERT 다(나머지는 누름 길과 같다).
/// DB 시험 `scripts/db-test-grants.sh` 의 `UI_CHECK_GRANTS` 가 이 표만 가진 역할로 라우트를 끝까지 돈다.
pub const UI_CHECK_PRIVILEGES: &[(&str, &str)] = &[
    ("message_ui_check", "SELECT"),
    ("message_ui_check", "INSERT"),
    ("message_ui_check", "UPDATE"),
    ("message_ui_check_notify", "SELECT"),
    ("message_ui_check_notify", "INSERT"),
    ("message", "INSERT"),
    ("idempotency_key", "INSERT"),
    ("message.principal_account_id", "UPDATE"),
    ("message.mandate_id", "UPDATE"),
    ("inbox", "INSERT"),
    ("wake", "INSERT"),
    ("wake", "UPDATE"),
    ("event_outbox", "INSERT"),
];

/// 기동 뒤 첫 요청 때 한 번 — 쓰기 역할이 두 표를 쓸 수 있나. 못 쓰면(마이그레이션·GRANT 가 아직) 스위치가 켜져 있어도 꺼진 것으로
/// 본다(fail-closed, 조건 8). 권한을 준 뒤에는 서버를 다시 띄워야 켜진다.
const PROBE_SQL: &str = "select coalesce(has_table_privilege(to_regclass('message_ui_check'), 'SELECT, INSERT, UPDATE'), false) \
        and coalesce(has_table_privilege(to_regclass('message_ui_check_notify'), 'SELECT, INSERT'), false)";

async fn usable(write: &PgPool) -> bool {
    static READY: tokio::sync::OnceCell<bool> = tokio::sync::OnceCell::const_new();
    if !switch_on() {
        return false;
    }
    *READY
        .get_or_init(|| async {
            let ok = sqlx::query_scalar::<_, bool>(PROBE_SQL)
                .fetch_one(write)
                .await
                .unwrap_or(false);
            if !ok {
                eprintln!(
                    "ui_check: {SWITCH_ENV} is on but the write role cannot use message_ui_check — checklist stays off"
                );
            }
            ok
        })
        .await
}

/// 사람×스레드 분당 30번.
pub const THREAD_RULE: crate::rate_limit::Rule = crate::rate_limit::Rule {
    window_ms: 60_000,
    max: 30,
};
/// 사람 시간당 300번.
pub const ACCOUNT_RULE: crate::rate_limit::Rule = crate::rate_limit::Rule {
    window_ms: 60 * 60_000,
    max: 300,
};

fn limiter() -> &'static crate::rate_limit::RateLimiter {
    static L: std::sync::OnceLock<crate::rate_limit::RateLimiter> = std::sync::OnceLock::new();
    L.get_or_init(crate::rate_limit::RateLimiter::default)
}

/// 요청 본문 `{ componentId, itemId, checked }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub component_id: String,
    pub item_id: String,
    pub checked: bool,
}

fn id_ok(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn parse_check(body: &Body) -> Result<Check, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("expected object");
    };
    if o.keys()
        .any(|k| !matches!(k.as_str(), "componentId" | "itemId" | "checked"))
    {
        return Err("unknown key");
    }
    let component_id = match o.get("componentId") {
        Some(Value::String(s)) if id_ok(s, 64) => s.clone(),
        _ => return Err("componentId"),
    };
    let item_id = match o.get("itemId") {
        Some(Value::String(s)) if id_ok(s, 32) => s.clone(),
        _ => return Err("itemId"),
    };
    let Some(Value::Bool(checked)) = o.get("checked") else {
        return Err("checked");
    };
    Ok(Check {
        component_id,
        item_id,
        checked: *checked,
    })
}

/// 라벨 지문 — 저장된 그림에서 꺼낸 라벨의 sha256(hex). 라벨 자체는 행에 두지 않는다.
pub fn label_hash(label: &str) -> String {
    hex::encode(Sha256::digest(label.as_bytes()))
}

/// 저장된 `ui` 의 Checklist 하나 — (항목 id, 라벨 지문) 목록과 좁히기·알림 설정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    pub id: String,
    pub items: Vec<(String, String)>,
    pub requester_only: bool,
    pub notify_all_done: bool,
}

/// 저장된 `ui` 의 Checklist 들. 꼴이 어긋난 컴포넌트는 건너뛴다.
pub fn lists(ui: &Value) -> Vec<List> {
    let comps = ui
        .get(1)
        .and_then(|m| m.get("updateComponents"))
        .and_then(|u| u.get("components"))
        .and_then(Value::as_array);
    let mut out = Vec::new();
    for c in comps.into_iter().flatten() {
        if c["component"].as_str() != Some(COMPONENT) {
            continue;
        }
        let (Some(id), Some(items)) = (c["id"].as_str(), c["items"].as_array()) else {
            continue;
        };
        let items: Vec<(String, String)> = items
            .iter()
            .filter_map(|i| {
                Some((
                    i["id"].as_str()?.to_string(),
                    label_hash(i["label"].as_str()?),
                ))
            })
            .collect();
        out.push(List {
            id: id.to_string(),
            items,
            requester_only: c["allowedClickers"].as_str() == Some("requester"),
            notify_all_done: c["notify"].as_str() == Some("all_done"),
        });
    }
    out
}

/// 그림에 Checklist 가 있나 — `message.post` 입구가 스위치와 함께 본다(조건 10).
pub fn has_checklist(ui: &Value) -> bool {
    ui.get(1)
        .and_then(|m| m.get("updateComponents"))
        .and_then(|u| u.get("components"))
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|c| c["component"].as_str() == Some(COMPONENT)))
}

const ROWS_SQL: &str = "select component_id, item_id, checked, actor_id::text, label_hash, \
        to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
   from message_ui_check where message_id = $1::uuid";

type StateRow = (String, String, bool, String, String, String);

/// `uiState` — `{ componentId: { itemId: { checked, actorId, updatedAt } } }`. 지금 그림에 있는 항목이고 라벨 지문이 같은 행만 싣는다.
pub fn project_state(ui: &Value, rows: &[StateRow]) -> Value {
    let by: HashMap<(&str, &str), &StateRow> = rows
        .iter()
        .map(|r| ((r.0.as_str(), r.1.as_str()), r))
        .collect();
    let mut out = Map::new();
    for l in lists(ui) {
        let mut items = Map::new();
        for (item, hash) in &l.items {
            if let Some(r) = by.get(&(l.id.as_str(), item.as_str()))
                && &r.4 == hash
            {
                items.insert(
                    item.clone(),
                    json!({ "checked": r.2, "actorId": r.3, "updatedAt": r.5 }),
                );
            }
        }
        out.insert(l.id, Value::Object(items));
    }
    Value::Object(out)
}

/// 행 JSON 끝에 `uiState` 를 붙인다 — 스위치가 켜져 있을 때만(꺼져 있으면 칸이 없다 = 앱은 읽기 전용으로 그린다).
/// Checklist 가 없는 글은 DB 를 묻지 않고 `{}`. 읽기 실패도 `{}`(✓ 없음으로 보인다).
pub async fn attach(conn: &mut sqlx::PgConnection, body: &mut String) {
    if !switch_on() || !body.ends_with('}') {
        return;
    }
    let mut state = json!({});
    if body.contains("\"Checklist\"")
        && let Ok(v) = serde_json::from_str::<Value>(body)
        && v["kind"].as_str() == Some("user")
        && has_checklist(&v["ui"])
        && let Some(id) = v["id"].as_str().filter(|i| is_zod_uuid(i))
    {
        let rows: Vec<StateRow> = sqlx::query_as(ROWS_SQL)
            .bind(id)
            .fetch_all(&mut *conn)
            .await
            .unwrap_or_default();
        state = project_state(&v["ui"], &rows);
    }
    body.pop();
    body.push_str(",\"uiState\":");
    body.push_str(&state.to_string());
    body.push('}');
}

/// 새 글 이벤트(`message.created`)에 빈 `uiState` 를 붙인다 — 새 글에는 ✓ 가 없다. 고친 글 이벤트에는 붙이지 않는다(앱이 앞 값을 지킨다).
pub fn attach_event(e: &mut Value) {
    if !switch_on() || e.get("type").and_then(Value::as_str) != Some("message.created") {
        return;
    }
    if let Some(m) = e.get_mut("message").and_then(Value::as_object_mut) {
        m.insert("uiState".into(), json!({}));
    }
}

const UPSERT_SQL: &str = "insert into message_ui_check (message_id, component_id, item_id, checked, actor_id, label_hash) \
     values ($1::uuid, $2, $3, $4, $5::uuid, $6) \
     on conflict (message_id, component_id, item_id) do update \
        set checked = excluded.checked, actor_id = excluded.actor_id, label_hash = excluded.label_hash, updated_at = now() \
     returning to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

const NOTIFIED_SQL: &str = "select exists(select 1 from message_ui_check_notify where message_id = $1::uuid and component_id = $2)";

const NOTIFY_INSERT_SQL: &str = "insert into message_ui_check_notify (message_id, component_id, line_message_id) \
     values ($1::uuid, $2, $3::uuid) on conflict (message_id, component_id) do nothing returning 1";

/// 목록이 다 찼나 — 지금 그림의 모든 항목이 같은 라벨 지문으로 ✓ 되어 있다(순수).
pub fn all_done(list: &List, rows: &[StateRow]) -> bool {
    !list.items.is_empty()
        && list.items.iter().all(|(item, hash)| {
            rows.iter()
                .any(|r| r.0 == list.id && &r.1 == item && r.2 && &r.4 == hash)
        })
}

/// 깨움 줄의 커밋 앞 같은 tx: (글, 컴포넌트) 알림 행 — 이미 있으면 줄을 세우지 않는다(한 번, 조건 4) → 줄의 principal(위임 키 없음)
/// → 그린 에이전트 inbox `ui_action` → 깨움 행.
#[derive(Debug)]
struct Notify {
    message_id: String,
    component_id: String,
    actor: String,
    agent: String,
}

impl BeforeCommit for Notify {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        line_id: &'a str,
        _notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let first: Option<i32> = sqlx::query_scalar(NOTIFY_INSERT_SQL)
                .bind(&self.message_id)
                .bind(&self.component_id)
                .bind(line_id)
                .fetch_optional(&mut **tx)
                .await?;
            if first.is_none() {
                return Ok(Some(Rejection {
                    status: 409,
                    code: "already_notified".into(),
                    message: "already notified".into(),
                }));
            }
            sqlx::query(super::msg_post::UI_ACTION_STAMP_SQL)
                .bind(line_id)
                .bind(&self.actor)
                .execute(&mut **tx)
                .await?;
            sqlx::query(
                "insert into inbox (account_id, message_id, reason) values ($1::uuid, $2::uuid, 'ui_action')",
            )
            .bind(&self.agent)
            .bind(line_id)
            .execute(&mut **tx)
            .await?;
            super::wake_write::along_one(tx, line_id, &self.agent).await?;
            crate::write::emit_event(
                tx,
                &json!({ "type": "inbox.updated", "accountId": self.agent }),
            )
            .await?;
            Ok(None)
        })
    }
}

fn reject(status: StatusCode, code: &str, msg: &str) -> Response {
    json_err(status, code, msg)
}

/// `POST /messages/{id}/ui-check` — 사람 세션만. 200 `{ componentId, itemId, checked, actorId, updatedAt }`.
pub async fn check(State(st): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let (body, RequireAccount(me, auth), _parts) = tri!(body_then::<RequireAccount>(req).await);
    let not_found = || reject(StatusCode::NOT_FOUND, "not_found", "no such checklist item");
    // 조건 10 — 꺼져 있으면 이 길은 없다(행이 생기지 않는다).
    if !switch_on() {
        return not_found();
    }
    if !is_zod_uuid(&id) {
        return bad("id");
    }
    let check = tri!(parse_check(&body).map_err(bad));
    // 조건 1 — 사람 세션만.
    if me.kind != "human" || auth.via != Some(Via::Session) {
        return reject(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only people can tick checklist items",
        );
    }
    let write = tri!(write_pool(&st));
    if !usable(write).await {
        return not_found();
    }
    type Row = (
        String,
        String,
        String,
        bool,
        String,
        Option<Value>,
        i64,
        Option<String>,
        bool,
        Option<Value>,
    );
    let row: Option<Row> = db!(sqlx::query_as(super::ui_action::MESSAGE_SQL)
        .bind(&id)
        .fetch_optional(&st.pool)
        .await);
    let Some((channel, root, agent, agent_live, kind, ui, _rev, principal, archived, meta)) = row
    else {
        return not_found();
    };
    if super::card_ui::is_card_meta(meta.as_ref().unwrap_or(&Value::Null)) {
        return not_found();
    }
    if archived || !agent_live || kind != "user" {
        return not_found();
    }
    if !db!(crate::core::channels::visible(&st.pool, &me.id, &channel).await) {
        return not_found();
    }
    let Some(ui) = ui else { return not_found() };
    // 조건 1 — (컴포넌트, 항목)은 저장된 그림에 있어야 한다. 라벨 지문도 거기서 꺼낸다.
    let Some(list) = lists(&ui).into_iter().find(|l| l.id == check.component_id) else {
        return not_found();
    };
    let Some(hash) = list
        .items
        .iter()
        .find(|(i, _)| i == &check.item_id)
        .map(|(_, h)| h.clone())
    else {
        return not_found();
    };
    if list.requester_only && principal.as_deref() != Some(me.id.as_str()) {
        return reject(
            StatusCode::FORBIDDEN,
            "not_requester",
            "only the requester can tick this",
        );
    }
    // 조건 2 — 이 사람이 그 에이전트를 부를 수 있나(글 멘션과 같은 판정).
    let invokable = {
        let mut conn = db!(st.pool.acquire().await);
        let facts = db!(crate::core::invoke_gate::invoke_facts(
            &mut conn,
            std::slice::from_ref(&agent)
        )
        .await);
        match facts.get(&agent) {
            None => false,
            Some(f) => db!(crate::core::invoke_gate::may_invoke(
                &mut conn,
                f,
                &crate::core::invoke_gate::Ctx {
                    caller_id: &me.id,
                    channel_id: &channel,
                    via: crate::core::invoke_gate::Via::Mention,
                    reply_grant_thread_id: Some(&root),
                },
            )
            .await),
        }
    };
    if !invokable {
        return reject(
            StatusCode::FORBIDDEN,
            "not_invokable",
            "you cannot call this agent here",
        );
    }
    for (key, rule) in [
        (format!("uiCheck:{}:{root}", me.id), THREAD_RULE),
        (format!("uiCheck:{}", me.id), ACCOUNT_RULE),
    ] {
        let v = limiter().hit(&key, rule);
        if !v.allowed {
            return crate::rate_limit::too_many(v, true);
        }
    }
    let audience = db!(crate::core::audience::audience_for(&st.pool, &channel).await).to_json();
    let updated_at: String = {
        let mut tx = db!(write.begin().await);
        let at: String = db!(sqlx::query_scalar(UPSERT_SQL)
            .bind(&id)
            .bind(&check.component_id)
            .bind(&check.item_id)
            .bind(check.checked)
            .bind(&me.id)
            .bind(&hash)
            .fetch_one(&mut *tx)
            .await);
        // 조건 6 — 받는 사람은 채널 기준. 라벨은 싣지 않는다.
        db!(crate::write::emit_event(
            &mut tx,
            &json!({
                "type": "message.ui_state", "channelId": channel, "messageId": id,
                "componentId": check.component_id, "itemId": check.item_id, "checked": check.checked,
                "actorId": me.id, "updatedAt": at, "audience": audience,
            }),
        )
        .await);
        db!(tx.commit().await);
        at
    };
    if check.checked && list.notify_all_done {
        // ✓ 는 이미 저장됐다 — 알림이 실패해도 ✓ 응답은 그대로다.
        if let Err(e) = notify_once(&st, write, &id, &channel, &root, &agent, &me.id, &list).await {
            eprintln!(
                "ui_check: all_done notify failed ({})",
                super::wake_write::kind_of(&e)
            );
        }
    }
    (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        json!({
            "componentId": check.component_id, "itemId": check.item_id, "checked": check.checked,
            "actorId": me.id, "updatedAt": updated_at,
        })
        .to_string(),
    )
        .into_response()
}

/// 목록이 다 찼고 아직 알린 적이 없으면 깨움 줄 하나를 세운다. 동시에 두 요청이 여기까지 와도 알림 행의 기본 키가 하나만 통과시킨다.
#[allow(clippy::too_many_arguments)]
async fn notify_once(
    st: &AppState,
    write: &PgPool,
    id: &str,
    channel: &str,
    root: &str,
    agent: &str,
    actor: &str,
    list: &List,
) -> Result<(), sqlx::Error> {
    let rows: Vec<StateRow> = sqlx::query_as(ROWS_SQL).bind(id).fetch_all(write).await?;
    if !all_done(list, &rows) {
        return Ok(());
    }
    let already: bool = sqlx::query_scalar(NOTIFIED_SQL)
        .bind(id)
        .bind(&list.id)
        .fetch_one(write)
        .await?;
    if already {
        return Ok(());
    }
    // 누름 연쇄 상한을 같이 센다 — 누름·알림으로 깬 턴이 그린 목록이 또 깨우는 고리.
    let chain: i64 = sqlx::query_scalar(super::ui_action::CHAIN_SQL)
        .bind(id)
        .fetch_one(&st.pool)
        .await?;
    if chain >= super::ui_action::CHAIN_MAX {
        return Ok(());
    }
    let total = list.items.len();
    let mut meta = Map::new();
    meta.insert(
        "uiCheck".into(),
        json!({ "messageId": id, "componentId": list.id, "total": total, "agentId": agent }),
    );
    meta.insert(
        "i18n".into(),
        json!({ "key": "system.uiCheck.allDone", "args": { "total": total } }),
    );
    let input = PostBody {
        body: format!("☑ {total}/{total}"),
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_string()),
        also_in_channel: false,
    };
    let stamp = Notify {
        message_id: id.to_string(),
        component_id: list.id.clone(),
        actor: actor.to_string(),
        agent: agent.to_string(),
    };
    let origin = Origin {
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&stamp),
        ..Origin::default()
    };
    let post_state = PostState {
        read: st.pool.clone(),
        write: write.clone(),
        implicit_ok: false,
    };
    let audience = crate::core::audience::audience_for(&st.pool, channel)
        .await?
        .to_json();
    let is_dm = crate::core::msg_post::channel_is_dm(&st.pool, channel).await?;
    let key = format!("ui-check:{id}:{}", list.id);
    // 결과는 보지 않는다 — 줄이 섰거나(Posted), 이미 알렸거나(Replayed·Rejected) 둘 다 끝이다.
    let _: Outcome = crate::core::msg_post::post_in_tx(
        &post_state,
        channel,
        actor,
        false,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui() -> Value {
        json!([
            {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":crate::core::a2ui_check::CATALOG_ID}},
            {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
                {"id":"root","component":"Column","children":["c","d"]},
                {"id":"c","component":"Checklist","notify":"all_done","items":[
                    {"id":"tests","label":"Tests pass"},{"id":"docs","label":"Docs updated"}]},
                {"id":"d","component":"Checklist","allowedClickers":"requester","items":[{"id":"one","label":"One"}]}
            ]}}
        ])
    }
    fn row(c: &str, i: &str, checked: bool, label: &str) -> StateRow {
        (
            c.into(),
            i.into(),
            checked,
            "11111111-1111-4111-8111-111111111111".into(),
            label_hash(label),
            "2026-01-01T00:00:00.000Z".into(),
        )
    }

    #[test]
    fn switch_is_off_unless_on() {
        assert!(parse_switch(Some(" ON ")));
        for v in [
            None,
            Some(""),
            Some("off"),
            Some("shadow"),
            Some("1"),
            Some("true"),
        ] {
            assert!(!parse_switch(v), "{v:?}");
        }
    }

    #[test]
    fn parse_check_is_closed_and_bounded() {
        let ok = |v: Value| parse_check(&Body::Json(v));
        assert_eq!(
            ok(json!({"componentId":"c","itemId":"tests","checked":true})),
            Ok(Check {
                component_id: "c".into(),
                item_id: "tests".into(),
                checked: true
            })
        );
        assert_eq!(
            ok(json!({"componentId":"c","itemId":"tests","checked":true,"label":"Merge approved"})),
            Err("unknown key")
        );
        assert_eq!(
            ok(json!({"componentId":"c","itemId":"a b","checked":true})),
            Err("itemId")
        );
        assert_eq!(
            ok(json!({"componentId":"c","itemId":"x".repeat(33),"checked":true})),
            Err("itemId")
        );
        assert_eq!(
            ok(json!({"componentId":"c","itemId":"tests","checked":1})),
            Err("checked")
        );
        assert_eq!(
            ok(json!({"componentId":"c","itemId":"tests"})),
            Err("checked")
        );
    }

    /// 조건 1 — 목록·항목은 저장된 그림에서만 나온다.
    #[test]
    fn lists_come_from_the_stored_picture() {
        let l = lists(&ui());
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].id, "c");
        assert!(l[0].notify_all_done && !l[0].requester_only);
        assert_eq!(
            l[0].items[0],
            ("tests".to_string(), label_hash("Tests pass"))
        );
        assert!(l[1].requester_only && !l[1].notify_all_done);
        assert!(has_checklist(&ui()));
        assert!(!has_checklist(
            &json!([{}, {"updateComponents":{"components":[{"id":"root","component":"Text"}]}}])
        ));
        assert!(!has_checklist(&Value::Null));
    }

    /// 조건 3·7 — 상태에는 계정 id 만 있고, 라벨이 바뀐 항목·사라진 항목·모르는 컴포넌트의 행은 싣지 않는다.
    #[test]
    fn state_drops_rows_whose_label_changed() {
        let rows = vec![
            row("c", "tests", true, "Tests pass"),
            row("c", "docs", true, "Deploy approved"),
            row("c", "gone", true, "Gone"),
            row("zzz", "tests", true, "Tests pass"),
        ];
        let s = project_state(&ui(), &rows);
        assert_eq!(
            s,
            json!({ "c": { "tests": { "checked": true, "actorId": "11111111-1111-4111-8111-111111111111",
                                      "updatedAt": "2026-01-01T00:00:00.000Z" } }, "d": {} })
        );
        assert!(!s.to_string().contains("Tests pass"));
    }

    #[test]
    fn all_done_needs_every_current_item() {
        let l = &lists(&ui())[0];
        assert!(!all_done(l, &[row("c", "tests", true, "Tests pass")]));
        assert!(!all_done(
            l,
            &[
                row("c", "tests", true, "Tests pass"),
                row("c", "docs", false, "Docs updated")
            ]
        ));
        assert!(!all_done(
            l,
            &[
                row("c", "tests", true, "Tests pass"),
                row("c", "docs", true, "Old label")
            ]
        ));
        assert!(all_done(
            l,
            &[
                row("c", "tests", true, "Tests pass"),
                row("c", "docs", true, "Docs updated")
            ]
        ));
    }
}
