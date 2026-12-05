//! 그림 버튼 누름(R5) — `POST /messages/{id}/ui-action`. 에이전트가 그린 그림 답(`ui`, 카탈로그 v2)의 Button·ChoicePicker 를
//! 사람이 누르면, 서버가 그 사람의 동작으로 기록하고 그 그림을 그린 에이전트 하나의 턴을 깨운다.
//!
//! security 판정(1차 + C안 재판정)의 조건을 이 파일이 지는 몫:
//! - 1 사람 세션만 받는다. 에이전트·오퍼레이터 토큰·MCP 에는 이 길이 없다.
//! - 5 에이전트에게 가는 `{messageId, componentId, label, value}` 는 **저장된 `ui`** 에서 다시 꺼낸다. 클라이언트가 보낸 값은
//!   ChoicePicker 의 고른 값(옵션 안에 있어야 한다)과 세대(`uiRev`)뿐이다.
//! - 6 누를 때마다 채널 가시성과 「이 사람이 그 에이전트를 부를 수 있나」(`invoke_gate::may_invoke`, 글 멘션과 같은 판정)를 다시 잰다.
//!   `allowedClickers = requester` 면 그 글의 principal(그 턴을 일으킨 사람)만 누른다.
//! - 8 같은 (글, 컴포넌트, 사람, 세대) 는 한 번. 세대 = 글의 `edited_at` 밀리초(안 고쳤으면 0) — 글을 고치면 옛 누름은 무효다.
//! - 9 상한: 사람×스레드 분당 6 · 사람 시간당 60(프로세스 리미터), 누름 연쇄 3(누름으로 깬 턴이 그린 버튼을 또 누르는 고리).
//! - 2′·13 누름 줄은 서버가 만드는 시스템 줄(`kind = 'system'`, `meta.uiAction`, 글쓴이 = 누른 사람, 부름 없음)이다. 위임 키를
//!   찍지 않고(`mandate_id` null, 자동 진행 도장 없음) principal 만 누른 사람으로 적는다. 깨움은 inbox 사유 `ui_action` 한 줄이다.
//! - v10 입력: Button 의 `context` 가 묶은 입력 값을 클라이언트가 `values` 로 보낸다. 키는 저장된 Button 의 context 키 안이어야
//!   하고(밖이면 거절, 빠진 키는 null), 값은 **저장된 `ui`** 의 그 입력 모양으로 다시 잰다([`a2ui_check::input_value_ok`]).
//!   링크 Button(`action`)은 서버로 누르지 않는다(404). 값은 `message_ui_action.values` 와 `meta.uiAction.values` 에 남는다 —
//!   채널을 보는 사람(채팅 한 줄과 같은 범위)에게 보인다.
//! - 권한 경로에서 이 줄을 빼는 곳은 `lease_read`(cause_kind·cause_ui_action)·골든 `grant_read_lease`·`turn_lease_cause` 다.
use crate::auth::{RequireAccount, Via};
use crate::core::a2ui_check;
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
use sqlx::PgPool;
use std::collections::HashSet;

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

/// 이 라우트가 쓰기 풀로 쓰는 권한(표, 권한) — homelab `front-rw-grants.yaml` 의 쓰기 역할에 있어야 한다. 새로 필요한 것은
/// `message_ui_action` INSERT 하나다(나머지 message INSERT·칸 UPDATE·idempotency_key·inbox·wake·event_outbox 는 이미 있다). DB 시험
/// `scripts/db-test-grants.sh` 의 `UI_ACTION_GRANTS` 가 이 표만 가진 역할로 라우트를 끝까지 돈다.
pub const UI_ACTION_PRIVILEGES: &[(&str, &str)] = &[
    ("message", "INSERT"),
    ("idempotency_key", "INSERT"),
    ("message.principal_account_id", "UPDATE"),
    ("message.mandate_id", "UPDATE"),
    ("message_ui_action", "INSERT"),
    ("inbox", "INSERT"),
    ("wake", "INSERT"),
    ("wake", "UPDATE"),
    ("event_outbox", "INSERT"),
];

/// 사람×스레드 분당 6번.
pub const THREAD_RULE: crate::rate_limit::Rule = crate::rate_limit::Rule {
    window_ms: 60_000,
    max: 6,
};
/// 사람 시간당 60번.
pub const ACCOUNT_RULE: crate::rate_limit::Rule = crate::rate_limit::Rule {
    window_ms: 60 * 60_000,
    max: 60,
};
/// 누름 연쇄 상한 — 누른 버튼의 글이 이미 누름 줄 이만큼을 거쳐 왔으면 더 받지 않는다.
pub const CHAIN_MAX: i64 = 3;

fn limiter() -> &'static crate::rate_limit::RateLimiter {
    static L: std::sync::OnceLock<crate::rate_limit::RateLimiter> = std::sync::OnceLock::new();
    L.get_or_init(crate::rate_limit::RateLimiter::default)
}

/// 이 턴의 원인 글(`cause`)이 그림 버튼 누름 줄(또는 체크 목록 알림 줄 `meta.uiCheck`)인가. 모르면(없음·읽기 실패) 거짓 — 거짓이면 다른 판정이 그대로 돈다.
pub async fn cause_is_ui_action(read: &PgPool, cause: Option<&str>) -> bool {
    let Some(c) = cause.filter(|c| is_zod_uuid(c)) else {
        return false;
    };
    sqlx::query_scalar::<_, bool>(
        "select m.kind = 'system' and m.meta ?| array['uiAction', 'uiCheck'] from message m where m.id = $1::uuid",
    )
    .bind(c)
    .fetch_optional(read)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// 요청 본문 `{ componentId, value?, uiRev, values? }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    pub component_id: String,
    pub value: Option<String>,
    pub ui_rev: i64,
    /// v10 — Button context 키 → 묶인 입력의 지금 값. 모양만 여기서, 입력에 맞는지는 [`resolve`].
    pub values: Option<Map<String, Value>>,
}

/// `values` 키 수 상한(Button context 키 상한과 같다).
pub const VALUES_MAX_KEYS: usize = 10;
/// `values` 글자 값 상한(코드 포인트).
pub const VALUE_TEXT_MAX: usize = 1000;

/// `values` 값 하나의 모양 — 글자(≤1000, 제어 글자는 \n·\t 만)·참거짓·유한 수·null.
fn press_value_ok(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(_) => true,
        Value::Number(n) => n.as_f64().is_some_and(f64::is_finite),
        Value::String(s) => {
            s.chars().count() <= VALUE_TEXT_MAX
                && !s.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
        }
        _ => false,
    }
}

pub fn parse_press(body: &Body) -> Result<Press, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("expected object");
    };
    if o.keys()
        .any(|k| !matches!(k.as_str(), "componentId" | "value" | "uiRev" | "values"))
    {
        return Err("unknown key");
    }
    let component_id = match o.get("componentId") {
        Some(Value::String(s))
            if (1..=64).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            s.clone()
        }
        _ => return Err("componentId"),
    };
    let value = match o.get("value") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.len() <= 32 => Some(s.clone()),
        _ => return Err("value"),
    };
    let ui_rev = match o.get("uiRev").and_then(Value::as_i64) {
        Some(n) if n >= 0 => n,
        _ => return Err("uiRev"),
    };
    let values = match o.get("values") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m))
            if m.len() <= VALUES_MAX_KEYS
                && m.iter()
                    .all(|(k, v)| a2ui_check::context_key_ok(k) && press_value_ok(v)) =>
        {
            Some(m.clone())
        }
        _ => return Err("values"),
    };
    Ok(Press {
        component_id,
        value,
        ui_rev,
        values,
    })
}

/// 저장된 `ui` 에서 다시 꺼낸 누름 — 에이전트에게 가는 것은 이것뿐이다(조건 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub label: String,
    pub value: String,
    pub requester_only: bool,
    /// v10 — context 가 있는 Button 이면 context 키 전부(빠진 키는 null), 아니면 `None`.
    pub values: Option<Map<String, Value>>,
}

/// Button `values` 를 저장된 `ui` 로 다시 잰다 — 키 ⊆ context 키, 값은 그 키가 묶은 입력에 맞아야 한다.
fn resolve_values(
    ui: &Value,
    comp: &Value,
    sent: Option<&Map<String, Value>>,
) -> Result<Option<Map<String, Value>>, &'static str> {
    let empty = Map::new();
    let sent = sent.unwrap_or(&empty);
    let Some(ctx) = comp.get("context").and_then(Value::as_object) else {
        return if sent.is_empty() {
            Ok(None)
        } else {
            Err("values")
        };
    };
    if sent.keys().any(|k| !ctx.contains_key(k)) {
        return Err("values");
    }
    let mut out = Map::new();
    for (k, binding) in ctx {
        let v = sent.get(k).cloned().unwrap_or(Value::Null);
        if !v.is_null() {
            let input = binding
                .get("path")
                .and_then(Value::as_str)
                .and_then(|p| a2ui_check::input_bound_to(ui, p));
            if !input.is_some_and(|i| a2ui_check::input_value_ok(i, &v)) {
                return Err("values");
            }
        }
        out.insert(k.clone(), v);
    }
    Ok(Some(out))
}

/// 저장된 `ui` 에서 그 컴포넌트를 찾아 라벨·값을 정한다. Button 은 클라이언트 값을 보지 않는다. ChoicePicker 는 고른 값이
/// 옵션 안에 있어야 하고, 라벨은 그 옵션의 라벨이다. 못 찾으면 `None`(404). 링크 Button(`action`, v10)도 `None` 이다.
/// v10 `values` 는 context 있는 Button 만 받는다([`resolve_values`]).
pub fn resolve(ui: &Value, press: &Press) -> Option<Result<Resolved, &'static str>> {
    let comp = ui
        .get(1)?
        .get("updateComponents")?
        .get("components")?
        .as_array()?
        .iter()
        .find(|c| c["id"].as_str() == Some(press.component_id.as_str()))?;
    let requester_only = comp["allowedClickers"].as_str() == Some("requester");
    let s = |v: &Value| v.as_str().map(str::to_string);
    match comp["component"].as_str()? {
        "Button" => {
            if comp.get("action").is_some() {
                return None;
            }
            let label = s(&comp["label"])?;
            let value = s(&comp["value"])?;
            Some(
                resolve_values(ui, comp, press.values.as_ref()).map(|values| Resolved {
                    label,
                    value,
                    requester_only,
                    values,
                }),
            )
        }
        "ChoicePicker" => {
            if press.values.as_ref().is_some_and(|v| !v.is_empty()) {
                return Some(Err("values"));
            }
            let Some(want) = press.value.as_deref() else {
                return Some(Err("value"));
            };
            let opt = comp["options"]
                .as_array()?
                .iter()
                .find(|o| o["value"].as_str() == Some(want));
            Some(match opt {
                Some(o) => Ok(Resolved {
                    label: s(&o["label"])?,
                    value: want.to_string(),
                    requester_only,
                    values: None,
                }),
                None => Err("value"),
            })
        }
        _ => None,
    }
}

/// 누름 줄의 본문 — 라벨은 글자 그대로 넣되 멘션·링크로 풀리지 않게 한다(security 조건 13, 멘션 풀림 교훈).
/// 본문은 그림을 못 그리는 화면을 위한 것이고, 앱은 `meta.uiAction` 과 `meta.i18n` 으로 그린다.
pub fn plain_notice_text(label: &str) -> String {
    label
        .chars()
        .map(|c| match c {
            '@' => '＠',
            '<' => '‹',
            '>' => '›',
            '[' => '［',
            ']' => '］',
            '`' => 'ˋ',
            '\n' | '\r' => ' ',
            c => c,
        })
        .collect()
}

pub(crate) const MESSAGE_SQL: &str = "select m.channel_id::text, coalesce(m.thread_root_id, m.id)::text, m.author_id::text, \
        a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null, m.kind, m.ui, \
        coalesce((extract(epoch from m.edited_at) * 1000)::int8, 0), m.principal_account_id::text, \
        ch.archived_at is not null, m.meta \
   from message m join account a on a.id = m.author_id join channel ch on ch.id = m.channel_id \
  where m.id = $1::uuid and m.deleted_at is null";

/// 누른 버튼의 글이 누름 줄을 몇 번 거쳐 왔나 — 글 → 그 글을 쓴 턴의 원인(`cause_message_id`) 이 누름 줄이면 그 줄이 가리킨 버튼 글로.
pub(crate) const CHAIN_SQL: &str = "with recursive w (mid, hop, n) as ( \
        select m.cause_message_id, 0, 0 from message m where m.id = $1::uuid \
        union all \
        select b.cause_message_id, w.hop + 1, w.n + 1 \
          from w join message l on l.id = w.mid and l.kind = 'system' and l.meta ?| array['uiAction', 'uiCheck'] \
          join message b on b.id = nullif(coalesce(l.meta->'uiAction'->>'messageId', l.meta->'uiCheck'->>'messageId'), '')::uuid \
         where w.hop < 10) \
     select coalesce(max(n), 0)::int8 from w";

const CLICK_INSERT_SQL: &str = "insert into message_ui_action (message_id, component_id, actor_id, ui_rev, label, value, line_message_id, values) \
     values ($1::uuid, $2, $3::uuid, $4, $5, $6, $7::uuid, $8::jsonb) \
     on conflict (message_id, component_id, actor_id, ui_rev) do nothing returning id::text";

/// 커밋 앞 같은 tx: 누름 행 → 줄의 principal(위임 키는 찍지 않는다) → 그린 에이전트 inbox `ui_action` → 깨움 행.
#[derive(Debug)]
struct Stamp {
    message_id: String,
    component_id: String,
    actor: String,
    ui_rev: i64,
    label: String,
    value: String,
    values: Option<Map<String, Value>>,
    agent: String,
}

impl BeforeCommit for Stamp {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        line_id: &'a str,
        _notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let inserted: Option<String> = sqlx::query_scalar(CLICK_INSERT_SQL)
                .bind(&self.message_id)
                .bind(&self.component_id)
                .bind(&self.actor)
                .bind(self.ui_rev)
                .bind(&self.label)
                .bind(&self.value)
                .bind(line_id)
                .bind(
                    self.values
                        .as_ref()
                        .map(|v| Value::Object(v.clone()).to_string()),
                )
                .fetch_optional(&mut **tx)
                .await?;
            if inserted.is_none() {
                return Ok(Some(Rejection {
                    status: 409,
                    code: "already_clicked".into(),
                    message: "you already pressed this".into(),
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

/// `POST /messages/{id}/ui-action` — 사람 세션만. 201 `{ messageId, lineId }`.
pub async fn press(State(st): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let (body, RequireAccount(me, auth), _parts) = tri!(body_then::<RequireAccount>(req).await);
    if !is_zod_uuid(&id) {
        return bad("id");
    }
    let press = tri!(parse_press(&body).map_err(bad));
    // 조건 1 — 사람 세션만. 에이전트·오퍼레이터 토큰은 누를 수 없다.
    if me.kind != "human" || auth.via != Some(Via::Session) {
        return reject(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only people can press picture buttons",
        );
    }
    let write = tri!(write_pool(&st));
    let not_found = || reject(StatusCode::NOT_FOUND, "not_found", "no such button");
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
    let row: Option<Row> = db!(sqlx::query_as(MESSAGE_SQL)
        .bind(&id)
        .fetch_optional(&st.pool)
        .await);
    let Some((channel, root, agent, agent_live, kind, ui, rev, principal, archived, meta)) = row
    else {
        return not_found();
    };
    // B5②(R5 카드 B) — 카드 글(ask·askBundle·권한·거울·머지 거절·막힘)은 `ui` 가 있어도 그림 버튼 길이 없다. 없는 것과 같은 404.
    if super::card_ui::is_card_meta(meta.as_ref().unwrap_or(&Value::Null)) {
        return not_found();
    }
    // 조건 5f·6 — 지운 글·보관 채널·못 보는 사람·사람이 쓴 글·시스템 줄은 누를 데가 없다.
    if archived || !agent_live || kind != "user" {
        return not_found();
    }
    if !db!(crate::core::channels::visible(&st.pool, &me.id, &channel).await) {
        return not_found();
    }
    let Some(ui) = ui else { return not_found() };
    let resolved = match resolve(&ui, &press) {
        None => return not_found(),
        Some(Err(f)) => return bad(f),
        Some(Ok(r)) => r,
    };
    // 조건 8 — 글을 고쳤으면 옛 그림의 누름은 받지 않는다.
    if press.ui_rev != rev {
        return reject(
            StatusCode::CONFLICT,
            "stale",
            "the picture changed — reload and press again",
        );
    }
    // 조건 4c — 요청자로 좁힌 버튼은 그 글의 principal 만.
    if resolved.requester_only && principal.as_deref() != Some(me.id.as_str()) {
        return reject(
            StatusCode::FORBIDDEN,
            "not_requester",
            "only the requester can press this",
        );
    }
    // 조건 6 — 이 사람이 그 에이전트를 부를 수 있나(글 멘션과 같은 판정).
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
    // 조건 9 — 연쇄 → 상한(스레드 분당 → 사람 시간당).
    let chain: i64 = db!(sqlx::query_scalar(CHAIN_SQL)
        .bind(&id)
        .fetch_one(&st.pool)
        .await);
    if chain >= CHAIN_MAX {
        return reject(
            StatusCode::TOO_MANY_REQUESTS,
            "ui_chain_limit",
            "too many button presses in a row",
        );
    }
    for (key, rule) in [
        (format!("uiAction:{}:{root}", me.id), THREAD_RULE),
        (format!("uiAction:{}", me.id), ACCOUNT_RULE),
    ] {
        let v = limiter().hit(&key, rule);
        if !v.allowed {
            return crate::rate_limit::too_many(v, true);
        }
    }
    let post_state = PostState {
        read: st.pool.clone(),
        write: write.clone(),
        implicit_ok: false,
    };
    let mut meta = Map::new();
    let mut ui_action = json!({
        "messageId": id,
        "componentId": press.component_id,
        "label": resolved.label,
        "value": resolved.value,
        "uiRev": rev,
        "agentId": agent,
    });
    // v10 — 다시 잰 입력 값. 에이전트가 받는 `{messageId, componentId, label, value, values}` 의 `values` 이고, 채널을 보는
    // 사람(이 줄을 보는 범위)에게 보인다.
    if let Some(v) = &resolved.values {
        ui_action["values"] = Value::Object(v.clone());
    }
    meta.insert("uiAction".into(), ui_action);
    meta.insert(
        "i18n".into(),
        json!({ "key": "uiAction.pressed", "args": { "label": resolved.label } }),
    );
    let input = PostBody {
        body: format!("「{}」", plain_notice_text(&resolved.label)),
        attachment_ids: Vec::new(),
        thread_root: Some(root.clone()),
        also_in_channel: false,
    };
    let stamp = Stamp {
        message_id: id.clone(),
        component_id: press.component_id.clone(),
        actor: me.id.clone(),
        ui_rev: rev,
        label: resolved.label.clone(),
        value: resolved.value.clone(),
        values: resolved.values.clone(),
        agent: agent.clone(),
    };
    let origin = Origin {
        meta,
        system: true,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&stamp),
        ..Origin::default()
    };
    let audience = db!(crate::core::audience::audience_for(&st.pool, &channel).await).to_json();
    let is_dm = db!(crate::core::msg_post::channel_is_dm(&st.pool, &channel).await);
    let key = format!("ui-action:{id}:{}:{}:{rev}", press.component_id, me.id);
    let out = db!(crate::core::msg_post::post_in_tx(
        &post_state,
        &channel,
        &me.id,
        false,
        &input,
        Some(&key),
        &audience,
        is_dm,
        &origin,
    )
    .await);
    match out {
        Outcome::Posted { row, .. } => {
            let line: Value = serde_json::from_str(&row).unwrap_or(Value::Null);
            (
                StatusCode::CREATED,
                [(
                    axum::http::header::CONTENT_TYPE,
                    "application/json; charset=utf-8",
                )],
                json!({ "messageId": id, "lineId": line["id"] }).to_string(),
            )
                .into_response()
        }
        Outcome::Replayed(_) => reject(
            StatusCode::CONFLICT,
            "already_clicked",
            "you already pressed this",
        ),
        Outcome::Rejected(r) => reject(
            StatusCode::from_u16(r.status).unwrap_or(StatusCode::CONFLICT),
            &r.code,
            &r.message,
        ),
        _ => not_found(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui() -> Value {
        json!([
            {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":crate::core::a2ui_check::CATALOG_ID}},
            {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
                {"id":"root","component":"Column","children":["b","p"]},
                {"id":"b","component":"Button","label":"Show log","value":"show_log"},
                {"id":"p","component":"ChoicePicker","allowedClickers":"requester","options":[
                    {"label":"Plan A","value":"a"},{"label":"Plan B","value":"b"}]}
            ]}}
        ])
    }
    fn press(c: &str, v: Option<&str>) -> Press {
        Press {
            component_id: c.into(),
            value: v.map(str::to_string),
            ui_rev: 0,
            values: None,
        }
    }

    /// 조건 5 — 라벨·값은 저장된 `ui` 에서. Button 은 클라이언트 값을 버리고, ChoicePicker 는 옵션 밖 값을 거절한다.
    #[test]
    fn resolve_reads_stored_ui_not_the_client() {
        let r = resolve(&ui(), &press("b", Some("merge_everything")))
            .unwrap()
            .unwrap();
        assert_eq!(
            (r.label.as_str(), r.value.as_str(), r.requester_only),
            ("Show log", "show_log", false)
        );
        let r = resolve(&ui(), &press("p", Some("b"))).unwrap().unwrap();
        assert_eq!(
            (r.label.as_str(), r.value.as_str(), r.requester_only),
            ("Plan B", "b", true)
        );
        assert_eq!(resolve(&ui(), &press("p", Some("zzz"))), Some(Err("value")));
        assert_eq!(resolve(&ui(), &press("p", None)), Some(Err("value")));
        assert_eq!(resolve(&ui(), &press("root", None)), None);
        assert_eq!(resolve(&ui(), &press("nope", None)), None);
    }

    #[test]
    fn parse_press_is_closed_and_bounded() {
        let ok = |v: Value| parse_press(&Body::Json(v));
        assert_eq!(
            ok(json!({"componentId":"b","uiRev":0})),
            Ok(Press {
                component_id: "b".into(),
                value: None,
                ui_rev: 0,
                values: None,
            })
        );
        assert_eq!(
            ok(json!({"componentId":"b","uiRev":0,"userMessage":"merge"})),
            Err("unknown key")
        );
        assert_eq!(
            ok(json!({"componentId":"b c","uiRev":0})),
            Err("componentId")
        );
        assert_eq!(ok(json!({"componentId":"b","uiRev":-1})), Err("uiRev"));
        assert_eq!(
            ok(json!({"componentId":"b","uiRev":0,"value":"x".repeat(33)})),
            Err("value")
        );
    }

    fn form_ui() -> Value {
        json!([
            {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":crate::core::a2ui_check::CATALOG_ID}},
            {"version":"1.0","updateComponents":{"surfaceId":"s","components":[
                {"id":"root","component":"Column","children":["name","agree","n","when","go","link"]},
                {"id":"name","component":"TextField","label":"Name","value":{"path":"/f/name"},"maxLength":5},
                {"id":"agree","component":"CheckBox","label":"Agree","value":{"path":"/f/agree"}},
                {"id":"n","component":"Slider","label":"N","value":{"path":"/f/n"},"min":0,"max":10,"step":2},
                {"id":"when","component":"DateTimeInput","label":"When","value":{"path":"/f/when"},"min":"2026-01-01"},
                {"id":"go","component":"Button","label":"Send","value":"send","context":{
                    "name":{"path":"/f/name"},"agree":{"path":"/f/agree"},"n":{"path":"/f/n"},"when":{"path":"/f/when"}}},
                {"id":"link","component":"Button","label":"Docs","action":{"functionCall":{"call":"openUrl","args":{"url":"https://example.com"}}}}
            ]}}
        ])
    }
    fn press_values(c: &str, v: Value) -> Press {
        let Value::Object(m) = v else { panic!() };
        Press {
            component_id: c.into(),
            value: None,
            ui_rev: 0,
            values: Some(m),
        }
    }

    /// v10 — values 는 저장된 Button context 키 안이고, 값은 저장된 입력 모양으로 다시 잰다.
    #[test]
    fn resolve_rechecks_values_against_stored_inputs() {
        let form = form_ui();
        assert_eq!(crate::core::a2ui_check::check_ui(&form), Ok(()));
        // 맞는 값 — 빠진 키는 null 로 채운다.
        let r = resolve(
            &form,
            &press_values("go", json!({"name":"Kim","agree":true,"n":4})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            Value::Object(r.values.unwrap()),
            json!({"name":"Kim","agree":true,"n":4,"when":null})
        );
        assert_eq!(r.value, "send");
        let bad = |v: Value| resolve(&form, &press_values("go", v));
        // 남는 키
        assert_eq!(bad(json!({"name":"Kim","admin":true})), Some(Err("values")));
        // 범위 밖·눈금 밖·날짜 범위 밖
        assert_eq!(bad(json!({"n":12})), Some(Err("values")));
        assert_eq!(bad(json!({"n":3})), Some(Err("values")));
        assert_eq!(bad(json!({"when":"2025-12-31"})), Some(Err("values")));
        // 너무 긺(maxLength 5)
        assert_eq!(bad(json!({"name":"abcdef"})), Some(Err("values")));
        // 틀린 형
        assert_eq!(bad(json!({"agree":"yes"})), Some(Err("values")));
        assert_eq!(bad(json!({"n":"4"})), Some(Err("values")));
        // context 없는 버튼·ChoicePicker 에 values 는 거절
        assert_eq!(
            resolve(&ui(), &press_values("b", json!({"x":1}))),
            Some(Err("values"))
        );
        assert_eq!(
            resolve(
                &ui(),
                &Press {
                    value: Some("a".into()),
                    ..press_values("p", json!({"x":1}))
                }
            ),
            Some(Err("values"))
        );
        // 링크 버튼은 서버로 누르지 않는다.
        assert_eq!(resolve(&form, &press("link", None)), None);
    }

    #[test]
    fn parse_press_values_shape() {
        let ok = |v: Value| parse_press(&Body::Json(v));
        let got = ok(
            json!({"componentId":"go","uiRev":0,"values":{"a":"x\ny","b":true,"c":1.5,"d":null}}),
        )
        .unwrap();
        assert_eq!(got.values.unwrap().len(), 4);
        let bad = |values: Value| ok(json!({"componentId":"go","uiRev":0,"values":values}));
        assert_eq!(bad(json!({"a":"x".repeat(1001)})), Err("values"));
        assert!(bad(json!({"a":"x".repeat(1000)})).is_ok());
        assert_eq!(bad(json!({"a":"bell\u{7}"})), Err("values"));
        assert_eq!(bad(json!({"a":[1]})), Err("values"));
        assert_eq!(bad(json!({"a":{"b":1}})), Err("values"));
        assert_eq!(bad(json!({"Bad":1})), Err("values"));
        assert_eq!(bad(json!("x")), Err("values"));
        let eleven: Map<String, Value> = (0..11).map(|i| (format!("k{i}"), json!(i))).collect();
        assert_eq!(bad(Value::Object(eleven)), Err("values"));
    }

    /// 조건 13 — 라벨이 멘션·링크·코드로 풀리지 않는다.
    #[test]
    fn notice_text_cannot_mention_or_link() {
        let t = plain_notice_text(
            "@everyone <@11111111-1111-4111-8111-111111111111> [x](https://example.com)\n`y`",
        );
        assert!(
            !t.contains('@')
                && !t.contains('<')
                && !t.contains('[')
                && !t.contains('`')
                && !t.contains('\n')
        );
    }
}
