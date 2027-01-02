//! S5.3 C3b-1 — 선택 카드에 답하기·닫기. TS `routes/messageRoutes.ts` 의 `POST /channels/:id/messages/:messageId/ask-answer`·
//! `ask-close` 와 `services/messages.ts` 의 `recordAskAnswer`·`answerAskRow`·`closeAsk`·`closeAskRow`·`readAskRow`, shared 의
//! `readAskMeta`·`askTakesText` 를 옮긴다. 뒤처리(깨움·거울·묶음)는 `core/ask_sync.rs`.
//!
//! - 순서가 규칙이다(TS 와 같다): 인증(401) → 경로(400) → 본문(400) → 볼 수 있는가(403) → 이 채널의 글인가(404) → 판정 → 쓰기 → 이벤트.
//! - **권한 카드는 결정 길이 먼저 본다.** 권한 카드(`permissionRequest`)와 그 거울(`permissionMirror`)에 선택지로 온 답은
//!   `decide_routes` 의 쓰기 없는 거절·거절·승인 입구가 차례로 맡고, 글 답·닫기는 보통 물음 길로 Rust 가 답한다([`hand_plain_to_ts`]).
//!   그 입구들이 맡지 않은 권한 카드 답(맡는 꼴 목록 밖·쓰는 칸이 없는 서버·표지 없이 요청 줄만 가리키는 카드)과 종류(`meta.kind`)·
//!   모양을 못 읽는 카드만 읽어 둔 본문 그대로 TS 로 넘긴다([`hand_answer_to_ts`]).
//!   사슬 백스톱·옛 머지 거절 카드(와 그 거울)의 답하기·닫기는 Rust 가 맡는다 — TS 에서도 보통 물음 길이다([`ANSWER_TS_MARKERS`]).
//! - 판정·쓰기·깨움·이벤트는 쓰기 풀의 **한 트랜잭션**이다. `Err` 면 500 이고 답·닫힘도 되돌아간다. 깨움 실패만 TS 처럼 삼킨다
//!   (SAVEPOINT — 답은 남는다).
//! - 이벤트 순서는 TS 그대로: 거울 경로는 원본 `message.updated` → 거울 맞추기(묶음 → 거울마다 깨움·`message.updated`) →
//!   라우트가 돌려줄 행의 `message.updated`(거울 맞추기가 이미 보낸 것과 겹쳐도 TS 처럼 한 번 더).
use super::ask_sync::{AskWake, announce_updated, sync_ask_mirrors, wake_asker};
use super::audience::audience_for;
use super::msg_read::{channel_visible, is_uuid, message_by_id};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::net::SocketAddr;
use std::sync::Arc;

/// 이 줄이 쓰는 권한 — homelab GRANT 와 같아야 한다. 글은 `meta` 칸만 고친다.
pub const ASK_PRIVILEGES: &[(&str, &str)] = &[
    ("message.meta", "UPDATE"),
    ("inbox", "INSERT"),
    ("event_outbox", "INSERT"),
];
pub const ASK_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("event_outbox_id_seq", "USAGE")];

/// TS shared `ASK_TEXT_OPTION_ID`·`ASK_TEXT_MAX_CHARS`·`ASK_MIN_OPTIONS`·`ASK_MAX_OPTIONS`.
pub const ASK_TEXT_OPTION_ID: &str = "__text__";
pub const ASK_TEXT_MAX_CHARS: usize = 2000;
pub(crate) const ASK_MIN_OPTIONS: usize = 2;
pub(crate) const ASK_MAX_OPTIONS: usize = 5;
use crate::write::BODY_LIMIT;
const LABEL: &str = "ask";

/// 이 카드들의 결정은 Rust 가 하지 않는다(C3b-3). TS `askTakesText` 가 보는 표지와 같다.
pub(crate) const TS_ONLY_MARKERS: &[&str] = &[
    "permissionRequest",
    "permissionMirror",
    "mergeDenial",
    "chainBackstop",
];

#[derive(Clone)]
pub struct AskState {
    pub read: PgPool,
    pub write: PgPool,
    /// C3b-3c — 권한 카드 **거절** 쓰기 풀([`super::decide_core::deny_pool`] 이 두 겹 검사로 준 것). `None` 이면 거절도 TS 가 맡는다.
    pub deny: Option<PgPool>,
    /// S5.3 B2 — 권한 카드 **승인**(소유자, tool 7일·command 1회/1시간) 쓰기 풀([`super::decide_approve::approve_pool`]). `None` 이면 TS.
    pub approve: Option<PgPool>,
    /// P3 B4e — 소유자가 아닌 사람의 승인 뒤 소유자 알림 줄을 쓰는 글 상태(`decide_owner_notice`). `None` 이면 그 쓰기는 TS 가 맡는다.
    pub owner_notice: Option<super::msg_post::PostState>,
}

/// 답을 어디서 눌렀나(`meta.ask.answeredOn`) — 서버가 적고, 사람이 그 카드의 글을 보고 답했는지를 [`super::card_root`] 가 본다. 일괄·글·권한
/// 결정의 답에는 적지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnsweredOn {
    /// 로그인 세션으로 카드 원본에서.
    Original,
    /// 원본이지만 로그인 세션이 아니다.
    Token,
    /// 다른 자리에 옮긴 거울에서.
    Mirror,
    /// 묶음 카드의 한 줄에서.
    Bundle,
}

impl AnsweredOn {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            AnsweredOn::Original => "original",
            AnsweredOn::Token => "token",
            AnsweredOn::Mirror => "mirror",
            AnsweredOn::Bundle => "bundle",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum To {
    Human,
    Account(String),
}

/// TS `readAskMeta` 가 돌려주는 것 중 여기서 쓰는 칸.
#[derive(Debug, Clone)]
pub(super) struct Ask {
    pub(super) options: Vec<String>,
    pub(super) to: To,
    pub(super) mirror_of: Option<String>,
    pub(super) answered: bool,
    pub(super) closed: bool,
}

impl Ask {
    /// `to.kind == 'human'` — 사람 앞 물음인가(C3b-3a 거울 판정이 쓴다).
    pub(super) fn to_human(&self) -> bool {
        self.to == To::Human
    }
}

/// TS `isPermissionCardMeta`.
fn is_permission_card_meta(meta: &Value) -> bool {
    meta.get("permissionRequest").is_some_and(Value::is_object)
        || meta
            .get("permissionMirror")
            .is_some_and(|m| m.is_object() && m.get("rootId").is_some_and(Value::is_string))
}

/// TS shared `readAskMeta` — 못 알아보면 None.
pub(super) fn read_ask_meta(meta: &Value) -> Option<Ask> {
    if meta.get("kind").and_then(Value::as_str) != Some("ask") {
        return None;
    }
    let ask = meta.get("ask").filter(|a| a.is_object())?;
    let options = ask.get("options")?.as_array()?;
    let min = if is_permission_card_meta(meta) {
        1
    } else {
        ASK_MIN_OPTIONS
    };
    if options.len() < min || options.len() > ASK_MAX_OPTIONS {
        return None;
    }
    let mut ids = Vec::with_capacity(options.len());
    for o in options {
        let id = o.get("id").and_then(Value::as_str)?;
        o.get("label").and_then(Value::as_str)?;
        ids.push(id.to_owned());
    }
    let to = ask.get("to")?;
    let to = match to.get("kind").and_then(Value::as_str) {
        Some("human") => To::Human,
        Some("account") => To::Account(to.get("accountId").and_then(Value::as_str)?.to_owned()),
        _ => return None,
    };
    let truthy_str = |k: &str| {
        ask.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let present = |k: &str| ask.get(k).is_some_and(|v| !v.is_null());
    Some(Ask {
        options: ids,
        to,
        mirror_of: truthy_str("mirrorOf"),
        answered: present("answeredWith"),
        closed: present("closedAt"),
    })
}

/// JS 의 참인 값(TS `if (meta.permissionRequest)`) — null·false·0·빈 글자만 거짓이다.
fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// TS shared `askTakesText`.
fn ask_takes_text(meta: &Value) -> bool {
    meta.is_object() && !has_marker(meta, TS_ONLY_MARKERS) && !has_marker(meta, DEVICE_WAIT)
}

const DEVICE_WAIT: &[&str] = &[super::device_wait::CARD_KEY];

/// 거울이면 원본에 그 표지가 있나.
async fn root_has(conn: &mut PgConnection, ask: &Ask, marks: &[&str]) -> sqlx::Result<bool> {
    Ok(match &ask.mirror_of {
        Some(root) => meta_of(conn, root)
            .await?
            .is_some_and(|m| has_marker(&m, marks)),
        None => false,
    })
}

fn has_marker(meta: &Value, markers: &[&str]) -> bool {
    markers.iter().any(|k| meta.get(*k).is_some())
}

/// 답하기·닫기(`ask-answer`·`ask-close`)에서 아직 TS 가 맡는 표지 — 권한 카드와 그 거울뿐이다.
/// 사슬 백스톱(`chainBackstop`)·옛 머지 거절(`mergeDenial`) 카드는 TS 에서도 보통 물음 길(`decide` → `recordAskAnswer`,
/// `closeAsk`)이라 Rust 가 맡는다 — 글로 쓴 답의 거절은 [`ask_takes_text`] 가 TS 처럼 네 표지 모두로 한다.
const ANSWER_TS_MARKERS: &[&str] = &["permissionRequest", "permissionMirror"];

async fn meta_of<'e, E: sqlx::PgExecutor<'e>>(ex: E, id: &str) -> sqlx::Result<Option<Value>> {
    sqlx::query_scalar("select meta from message where id = $1::uuid and deleted_at is null")
        .bind(id)
        .fetch_optional(ex)
        .await
        .map(Option::flatten)
}

async fn is_permission_request_card(pool: &PgPool, id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "select exists(select 1 from permission_request where card_message_id = $1::uuid)",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

/// 이 카드를 TS 에 넘기나 — 닫힌 쪽: 확신할 수 없으면 넘긴다. 사슬·머지 거절 카드는 넘기지 않는다([`ANSWER_TS_MARKERS`]).
pub(super) async fn hand_answer_to_ts(pool: &PgPool, id: &str) -> sqlx::Result<bool> {
    hand_to_ts_with(pool, id, ANSWER_TS_MARKERS, true).await
}

/// 글로 쓴 답·닫기(`ask-answer` 의 `text`, `ask-close`)는 권한 카드와 그 거울도 Rust 가 맡는다 — TS 에서 이 둘은 권한 결정
/// 길(`decide`)을 타지 않고 보통 물음 길(`recordAskAnswer`·`closeAsk`)을 그대로 탄다. 글 답은 그 안에서 403 으로 거절되고
/// (`permissionRequest` 표지·`askTakesText`·권한 카드 원본), 닫기는 보통 카드처럼 닫힌다. 모양을 못 읽는 카드는 여전히 넘긴다.
async fn hand_plain_to_ts(pool: &PgPool, id: &str) -> sqlx::Result<bool> {
    hand_to_ts_with(pool, id, &[], false).await
}

/// `permission` — 권한 요청 줄이 가리키는 카드(표지 없이도)를 넘기나.
async fn hand_to_ts_with(
    pool: &PgPool,
    id: &str,
    markers: &[&str],
    permission: bool,
) -> sqlx::Result<bool> {
    let Some(meta) = meta_of(pool, id).await? else {
        return Ok(true);
    };
    let Some(ask) = read_ask_meta(&meta) else {
        return Ok(true);
    };
    if has_marker(&meta, markers) || (permission && is_permission_request_card(pool, id).await?) {
        return Ok(true);
    }
    // 거울 표지가 문자열이 아니거나 uuid 가 아니면 못 읽은 것이다.
    match meta.get("ask").and_then(|a| a.get("mirrorOf")) {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s.is_empty() => {}
        Some(Value::String(s)) if is_uuid(s) => {}
        Some(_) => return Ok(true),
    }
    if let Some(root) = &ask.mirror_of
        && let Some(root_meta) = meta_of(pool, root).await?
        && (read_ask_meta(&root_meta).is_none()
            || has_marker(&root_meta, markers)
            || (permission && is_permission_request_card(pool, root).await?))
    {
        return Ok(true);
    }
    Ok(false)
}

async fn is_human(conn: &mut PgConnection, id: &str) -> sqlx::Result<bool> {
    let k: Option<String> = sqlx::query_scalar("select kind from account where id = $1::uuid")
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(k.as_deref() == Some("human"))
}

/// TS `readAskRow` — (ask, channelId, meta).
pub(super) async fn read_ask_row(
    conn: &mut PgConnection,
    id: &str,
) -> sqlx::Result<Option<(Ask, String, Value)>> {
    let row: Option<(Value, String)> = sqlx::query_as(
        "select meta, channel_id::text from message where id = $1::uuid and deleted_at is null",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?;
    Ok(row.and_then(|(meta, ch)| read_ask_meta(&meta).map(|a| (a, ch, meta))))
}

#[derive(Debug)]
pub(super) enum Outcome {
    NotFound,
    Forbidden,
    UnknownOption,
    AlreadyAnswered,
    /// 보류할 수 없는 카드이거나 보류할 사람이 아니다.
    HoldRefused,
    Row(String),
}

/// TS `answerAskRow` — 답을 적고 물어본 쪽을 깨운다. 경합에서 졌으면 None.
/// **닫힌 카드는 「글로 답해 닫힌」(`replied`)·「보류한」(`held`) 것만 늦은 답을 받는다**(화면의 「그래도 고르기」) — 답하지 않기·대체·만료·사유 없는 옛 닫힘은
/// 답도 깨움도 없이 None 이다. `decided`(권한 결정 길)만 예외다.
#[allow(clippy::too_many_arguments)]
async fn answer_ask_row(
    conn: &mut PgConnection,
    id: &str,
    option: &str,
    actor: &str,
    text: Option<&str>,
    answered_via: Option<&str>,
    answered_on: AnsweredOn,
    skip_wake_if_inbox_for: Option<&str>,
    decided: bool,
) -> sqlx::Result<Option<String>> {
    // 직접 쓴 답만 `answeredText` 를 싣는다 — 보통 답의 meta 모양은 그대로다(TS 와 같은 문장 둘).
    const ANSWERED: &str = "update message set meta = jsonb_set(jsonb_set(jsonb_set(jsonb_set(meta::jsonb, '{ask,answeredWith}', to_jsonb($2::text)), \
                '{ask,answeredBy}', to_jsonb($3::text)), '{ask,answeredAt}', to_jsonb(now())), '{ask,answeredOn}', to_jsonb($4::text)) \
          where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null \
            and (meta->'ask'->>'closedAt' is null or meta->'ask'->>'closedReason' in ('replied', 'held')) \
          returning author_id::text, meta->'loopStall'->>'workId', meta ? 'stuckCard'";
    const ANSWERED_TEXT: &str = "update message set meta = jsonb_set(jsonb_set(jsonb_set(jsonb_set(jsonb_set(meta::jsonb, '{ask,answeredWith}', to_jsonb($2::text)), \
                '{ask,answeredBy}', to_jsonb($3::text)), '{ask,answeredAt}', to_jsonb(now())), '{ask,answeredText}', to_jsonb($4::text)), \
                '{ask,answeredOn}', to_jsonb($5::text)) \
          where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null \
            and (meta->'ask'->>'closedAt' is null or meta->'ask'->>'closedReason' in ('replied', 'held')) \
          returning author_id::text, meta->'loopStall'->>'workId', meta ? 'stuckCard'";
    // 권한 결정을 커밋한 뒤 그 카드에 적는 답 — 결정권·시한은 결정 tx 가 이미 봤으므로 닫힘 사유는 대체만 거른다.
    const ANSWERED_DECIDED: &str = "update message set meta = jsonb_set(jsonb_set(jsonb_set(meta::jsonb, '{ask,answeredWith}', to_jsonb($2::text)), \
                '{ask,answeredBy}', to_jsonb($3::text)), '{ask,answeredAt}', to_jsonb(now())) \
          where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null \
            and meta->'ask'->>'closedReason' is distinct from 'superseded' \
          returning author_id::text, meta->'loopStall'->>'workId', meta ? 'stuckCard'";
    // 묶음 「추천대로 일괄」의 답 — 사람이 그 줄을 골라 누르지 않았다는 표지(TS `answeredVia`, security F1). 직접 쓴 답과는 겹치지 않는다.
    const ANSWERED_VIA: &str = "update message set meta = jsonb_set(jsonb_set(jsonb_set(jsonb_set(meta::jsonb, '{ask,answeredWith}', to_jsonb($2::text)), \
                '{ask,answeredBy}', to_jsonb($3::text)), '{ask,answeredAt}', to_jsonb(now())), '{ask,answeredVia}', to_jsonb($4::text)) \
          where id = $1::uuid and deleted_at is null and meta->'ask'->>'answeredWith' is null \
            and (meta->'ask'->>'closedAt' is null or meta->'ask'->>'closedReason' in ('replied', 'held')) \
          returning author_id::text, meta->'loopStall'->>'workId', meta ? 'stuckCard'";
    let sql = match (text, answered_via) {
        (Some(_), _) => ANSWERED_TEXT,
        (None, Some(_)) => ANSWERED_VIA,
        (None, None) if decided => ANSWERED_DECIDED,
        (None, None) => ANSWERED,
    };
    let mut q = sqlx::query_as::<_, (Option<String>, Option<String>, bool)>(sql)
        .bind(id)
        .bind(option)
        .bind(actor);
    if let Some(t) = text {
        q = q.bind(t).bind(answered_on.as_str());
    } else if let Some(v) = answered_via {
        q = q.bind(v);
    } else if !decided {
        q = q.bind(answered_on.as_str());
    }
    let Some((author, stall_work, stuck)) = q.fetch_optional(&mut *conn).await? else {
        return Ok(None);
    };
    // 목적 루프의 멈춤 카드(LP3) — 답을 작업 행에 옮긴다(같은 tx). 「목적 닫기」면 담당을 깨우지 않는다.
    let quiet = match stall_work.as_deref() {
        Some(w) => !super::objective_stall::on_answer(&mut *conn, id, w, option, actor).await?,
        None => false,
    };
    // 막혀서 서버가 세운 카드 — 「돌아가는 방법」과 직접 쓴 답만 카드의 에이전트를 깨운다.
    let quiet = quiet || (stuck && !super::stuck_card::on_answer(&mut *conn, id, option).await?);
    // V2 — 멈춤 카드에서 「방향 바꿈」을 골랐다(측정 한 줄, 시험 판정이 센다). 카드 작성자가 담당이다.
    if let (Some(_), Some(a)) = (stall_work.as_deref(), author.as_deref())
        && option == super::objective_stall::OPTION_REDIRECT
    {
        let trial = super::objective_stall::redirect_for(a).1;
        super::measure::record(super::objective_stall::redirect_event(a, id, trial));
    }
    // 글로 답했을 때(P5) 물어본 쪽이 그 글로 이미 깨었으면(`thread_reply`·멘션) 다시 깨우지 않는다(TS `skipWakeIfInboxFor`).
    let woken = match (skip_wake_if_inbox_for, author.as_deref()) {
        (Some(m), Some(a)) => {
            sqlx::query_scalar::<_, bool>(woken_sql())
                .bind(a)
                .bind(m)
                .fetch_one(&mut *conn)
                .await?
        }
        _ => false,
    };
    if !woken && !quiet {
        wake_asker(conn, LABEL, author.as_deref(), actor, id, AskWake::Answered).await;
    }
    // V4 — 카드가 계획 단계에 이어져 있으면 그 단계의 담당도(스위치). 「목적 닫기」 답이면 건너뛴다.
    if !quiet {
        super::ask_step_wake::after_answer(
            conn,
            LABEL,
            id,
            author.as_deref(),
            actor,
            skip_wake_if_inbox_for,
        )
        .await;
    }
    message_by_id(&mut *conn, id).await
}

/// 닫는 까닭 — 「답하지 않기」(그만둠)와 「지금은 안 고름」(보류). 글 meta 의 `ask.closedReason` 에 그대로 적힌다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseReason {
    Declined,
    Held,
}

impl CloseReason {
    fn as_str(self) -> &'static str {
        match self {
            CloseReason::Declined => "declined",
            CloseReason::Held => "held",
        }
    }
}

/// `ask-close` 본문 — 비었거나 `reason` 이 없으면 옛 앱 그대로 「답하지 않기」다. 모르는 까닭은 거절한다(뜻을 바꿔 닫지 않는다).
fn parse_close(v: Option<&Value>) -> Option<CloseReason> {
    match v.and_then(|v| v.get("reason")) {
        None | Some(Value::Null) => Some(CloseReason::Declined),
        Some(Value::String(s)) if s == "declined" => Some(CloseReason::Declined),
        Some(Value::String(s)) if s == "held" => Some(CloseReason::Held),
        Some(_) => None,
    }
}

/// 막혀서 서버가 세운 카드([`super::stuck_card`])인가 — 거울이면 원본을 본다.
async fn is_stuck_card(conn: &mut PgConnection, meta: &Value, ask: &Ask) -> sqlx::Result<bool> {
    const MARK: &[&str] = &[super::stuck_card::META_KEY];
    Ok(match &ask.mirror_of {
        Some(root) => meta_of(conn, root)
            .await?
            .is_some_and(|m| has_marker(&m, MARK)),
        None => has_marker(meta, MARK),
    })
}

/// 보류할 수 있는 카드 — 사람 앞 보통 선택 카드뿐이다. 권한·머지 거절·사슬 카드와 멈춤 카드는 저마다 닫는 길이 따로 있다.
fn may_hold(meta: &Value, ask: &Ask) -> bool {
    ask.to == To::Human
        && !has_marker(meta, TS_ONLY_MARKERS)
        && !has_marker(meta, &["loopStall", super::stuck_card::META_KEY])
}

/// TS `closeAskRow` — 답 없이 닫고 깨운다(까닭은 `reason`). 이미 답했거나 닫혔으면 None.
async fn close_ask_row(
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    reason: CloseReason,
) -> sqlx::Result<Option<String>> {
    let closed: Option<(Option<String>, bool)> = sqlx::query_as(
        "update message set meta = jsonb_set(jsonb_set(jsonb_set(meta::jsonb, '{ask,closedAt}', to_jsonb(now())), \
                '{ask,closedBy}', to_jsonb($2::text)), '{ask,closedReason}', to_jsonb($3::text)) \
          where id = $1::uuid and deleted_at is null \
            and meta->'ask'->>'answeredWith' is null and meta->'ask'->>'closedAt' is null \
          returning author_id::text, meta ? 'stuckCard'",
    )
    .bind(id)
    .bind(actor)
    .bind(reason.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    let Some((author, stuck)) = closed else {
        return Ok(None);
    };
    // 막혀서 서버가 세운 카드는 에이전트가 물은 것이 아니다 — 닫혀도 깨우지 않는다.
    if !stuck {
        wake_asker(conn, LABEL, author.as_deref(), actor, id, AskWake::Closed).await;
    }
    message_by_id(&mut *conn, id).await
}

/// TS `recordAskAnswer`(라우트가 부르는 꼴 — `viaPermissionDecision`·`answeredVia`·`skipWakeIfInboxFor` 없음).
#[allow(clippy::too_many_arguments)]
pub(super) async fn record_ask_answer(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    option: &str,
    written: Option<&str>,
    answered_via: Option<&str>,
    answered_on: AnsweredOn,
) -> sqlx::Result<Outcome> {
    record_ask_answer_with(
        read,
        conn,
        id,
        actor,
        option,
        written,
        answered_via,
        answered_on,
        None,
        false,
    )
    .await
}

/// 선택지 하나로 답한다 — 라우트의 보통 물음 길([`record_ask_answer`]) 그대로다(대상·선택지 검사 포함). 답이 적혔으면 `true`.
/// 라우트 밖(DB 시험)에서 그 길을 그대로 태울 때 쓴다.
pub async fn answer_with_option(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    option: &str,
) -> sqlx::Result<bool> {
    let out = record_ask_answer(
        read,
        conn,
        id,
        actor,
        option,
        None,
        None,
        AnsweredOn::Original,
    )
    .await?;
    Ok(matches!(out, Outcome::Row(_)))
}

/// 사람이 카드를 보류로 닫는다 — 라우트의 닫기 길([`close_ask`]) 그대로다(대상·보류할 수 있는 카드 검사 포함). 닫혔으면 `true`.
/// 라우트 밖(DB 시험)에서 그 길을 그대로 태울 때 쓴다.
pub async fn hold_card(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
) -> sqlx::Result<bool> {
    let out = close_ask(read, conn, id, actor, false, CloseReason::Held).await?;
    Ok(matches!(out, Outcome::Row(_)))
}

/// 사람이 카드를 「답하지 않기」로 닫는다 — [`hold_card`] 와 같이 라우트의 닫기 길 그대로다(DB 시험용).
pub async fn decline_card(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
) -> sqlx::Result<bool> {
    let out = close_ask(read, conn, id, actor, false, CloseReason::Declined).await?;
    Ok(matches!(out, Outcome::Row(_)))
}

/// TS `recordAskAnswer(… answeredVia: 'chat', skipWakeIfInboxFor)` — 사람이 글로 고른 답(P5, [`super::chat_approval_ask`]).
pub(super) async fn record_chat_answer(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    option: &str,
    posted_message_id: &str,
) -> sqlx::Result<Outcome> {
    record_ask_answer_with(
        read,
        conn,
        id,
        actor,
        option,
        None,
        Some("chat"),
        AnsweredOn::Token,
        Some(posted_message_id),
        false,
    )
    .await
}

/// 머지 거절 카드의 once 칸(`permissionRequest.once`) — [이번 한 번]이 선택지가 아니라 이 칸으로 그려지는 카드.
fn has_merge_once(meta: &Value) -> bool {
    meta.get("permissionRequest")
        .and_then(|p| p.get("once"))
        .is_some_and(Value::is_object)
}

/// TS `recordAskAnswer(… viaPermissionDecision: true)` — 권한 결정을 **커밋한 뒤** 카드에 답을 적는 길(C3b-3c).
/// 권한 카드 표지(`permissionRequest`) 거절만 건너뛴다. 결정권 판정은 이미 결정 tx 가 했다.
pub(super) async fn record_permission_answer(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    option: &str,
) -> sqlx::Result<Outcome> {
    record_ask_answer_with(
        read,
        conn,
        id,
        actor,
        option,
        None,
        None,
        AnsweredOn::Token,
        None,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn record_ask_answer_with(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    option: &str,
    written: Option<&str>,
    answered_via: Option<&str>,
    answered_on: AnsweredOn,
    skip_wake: Option<&str>,
    via_permission: bool,
) -> sqlx::Result<Outcome> {
    let Some(meta) = meta_of(&mut *conn, id).await? else {
        return Ok(Outcome::NotFound);
    };
    let Some(ask) = read_ask_meta(&meta) else {
        return Ok(Outcome::NotFound);
    };
    if written.is_none()
        && !ask.options.iter().any(|o| o == option)
        && !(via_permission && option == "approve_once" && has_merge_once(&meta))
    {
        return Ok(Outcome::UnknownOption);
    }
    if !via_permission && meta.get("permissionRequest").is_some_and(js_truthy) {
        return Ok(Outcome::Forbidden);
    }
    // 제 길([`super::device_wait::answer`])로만 답한다 — 묶음·글·거울로는 답하지 못한다.
    if has_marker(&meta, DEVICE_WAIT) || root_has(conn, &ask, DEVICE_WAIT).await? {
        return Ok(Outcome::Forbidden);
    }
    match &ask.to {
        To::Account(a) if a != actor => return Ok(Outcome::Forbidden),
        To::Human if !is_human(conn, actor).await? => return Ok(Outcome::Forbidden),
        _ => {}
    }
    if written.is_some() && (!ask_takes_text(&meta) || !is_human(conn, actor).await?) {
        return Ok(Outcome::Forbidden);
    }
    // 막혀서 서버가 세운 카드는 받는 사람만 답한다. 거울에 온 답도 원본으로 본다.
    let own = ask.mirror_of.as_deref().unwrap_or(id);
    let stuck = is_stuck_card(conn, &meta, &ask).await?;
    if stuck && !super::stuck_card::may_answer(&mut *conn, own, actor, option).await? {
        return Ok(Outcome::Forbidden);
    }
    if let Some(root) = &ask.mirror_of
        && let Some((root_ask, root_channel, root_meta)) = read_ask_row(conn, root).await?
    {
        if root_meta.get("permissionRequest").is_some() {
            return Ok(Outcome::Forbidden);
        }
        if root_ask.to != To::Human {
            return Ok(Outcome::Forbidden);
        }
        if written.is_none() && !root_ask.options.iter().any(|o| o == option) {
            return Ok(Outcome::UnknownOption);
        }
        if written.is_some() && !ask_takes_text(&root_meta) {
            return Ok(Outcome::Forbidden);
        }
        if !channel_visible(read, actor, &root_channel).await? {
            return Ok(Outcome::Forbidden);
        }
        let root_row = answer_ask_row(
            conn,
            root,
            option,
            actor,
            written,
            answered_via,
            AnsweredOn::Mirror,
            skip_wake,
            false,
        )
        .await?;
        if root_row.is_some() {
            announce_updated(conn, root).await?;
        }
        sync_ask_mirrors(conn, LABEL, root).await?;
        if root_row.is_none() {
            return Ok(Outcome::AlreadyAnswered);
        }
        return Ok(match message_by_id(&mut *conn, id).await? {
            Some(r) => Outcome::Row(r),
            None => Outcome::NotFound,
        });
    }
    let Some(row) = answer_ask_row(
        conn,
        id,
        option,
        actor,
        written,
        answered_via,
        answered_on,
        skip_wake,
        via_permission,
    )
    .await?
    else {
        return Ok(Outcome::AlreadyAnswered);
    };
    if ask.mirror_of.is_none() {
        sync_ask_mirrors(conn, LABEL, id).await?;
    }
    Ok(Outcome::Row(row))
}

fn meta_of_row(row: &str) -> Value {
    serde_json::from_str::<Value>(row)
        .ok()
        .and_then(|v| v.get("meta").cloned())
        .unwrap_or(Value::Null)
}

/// 다시 읽은 행으로 경합 결과를 가른다(TS `closeAsk` 의 `after`).
async fn after_close(
    conn: &mut PgConnection,
    id: &str,
    need_closed: bool,
) -> sqlx::Result<Option<Outcome>> {
    let Some(after) = message_by_id(&mut *conn, id).await? else {
        return Ok(Some(Outcome::NotFound));
    };
    let ask = read_ask_meta(&meta_of_row(&after));
    if ask.as_ref().is_some_and(|a| a.answered) {
        return Ok(Some(Outcome::AlreadyAnswered));
    }
    if !need_closed || ask.as_ref().is_some_and(|a| a.closed) {
        return Ok(Some(Outcome::Row(after)));
    }
    Ok(None)
}

/// TS `closeAsk`.
async fn close_ask(
    read: &PgPool,
    conn: &mut PgConnection,
    id: &str,
    actor: &str,
    actor_is_admin: bool,
    reason: CloseReason,
) -> sqlx::Result<Outcome> {
    let found: Option<(Value, Option<String>)> = sqlx::query_as(
        "select meta, author_id::text from message where id = $1::uuid and deleted_at is null",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((meta, asker)) = found else {
        return Ok(Outcome::NotFound);
    };
    let Some(ask) = read_ask_meta(&meta) else {
        return Ok(Outcome::NotFound);
    };
    if ask.answered {
        return Ok(Outcome::AlreadyAnswered);
    }
    if has_marker(&meta, DEVICE_WAIT) || root_has(conn, &ask, DEVICE_WAIT).await? {
        return Ok(Outcome::Forbidden);
    }
    // 막혀서 서버가 세운 카드는 닫기도 받는 사람만 한다 — 다른 사람이 닫아 물음을 없애지 못한다.
    let own = ask.mirror_of.as_deref().unwrap_or(id);
    if is_stuck_card(conn, &meta, &ask).await?
        && !super::stuck_card::may_answer(&mut *conn, own, actor, super::stuck_card::OPTION_WAIT)
            .await?
    {
        return Ok(Outcome::Forbidden);
    }
    let actor_is_human = is_human(conn, actor).await?;
    let may_answer = match &ask.to {
        To::Human => actor_is_human,
        To::Account(a) => a == actor,
    };
    if !may_answer && asker.as_deref() != Some(actor) && !actor_is_admin {
        return Ok(Outcome::Forbidden);
    }
    // 보류는 그 카드를 고를 사람만, 보류할 수 있는 카드에만 한다 — 세운 쪽·관리자의 닫기는 보류가 아니다.
    if reason == CloseReason::Held && !(may_answer && actor_is_human && may_hold(&meta, &ask)) {
        return Ok(Outcome::HoldRefused);
    }
    if let (Some(root), true) = (&ask.mirror_of, actor_is_human)
        && let Some((root_ask, root_channel, root_meta)) = read_ask_row(conn, root).await?
        && root_ask.to == To::Human
        && channel_visible(read, actor, &root_channel).await?
    {
        if reason == CloseReason::Held && !may_hold(&root_meta, &root_ask) {
            return Ok(Outcome::HoldRefused);
        }
        if close_ask_row(conn, root, actor, reason).await?.is_some() {
            announce_updated(conn, root).await?;
        }
        sync_ask_mirrors(conn, LABEL, root).await?;
        if let Some(o) = after_close(conn, id, true).await? {
            return Ok(o);
        }
    }
    let Some(row) = close_ask_row(conn, id, actor, reason).await? else {
        return Ok(after_close(conn, id, false)
            .await?
            .unwrap_or(Outcome::NotFound));
    };
    if ask.mirror_of.is_none() {
        sync_ask_mirrors(conn, LABEL, id).await?;
    }
    Ok(Outcome::Row(row))
}

fn bad_request() -> Response {
    // 문구는 TS(zod 오류 JSON)와 다르다 — 대조는 상태만 본다(`msg_read.rs` 와 같은 약속).
    json_err(StatusCode::BAD_REQUEST, "invalid_request", "body: invalid")
}

fn no_request() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such choice request")
}

pub(super) fn ok_json(body: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body,
    )
        .into_response()
}

/// 판정 결과의 응답 — `Row` 는 그 행, 그 밖은 TS 와 같은 상태·코드.
fn reply(o: Outcome) -> Response {
    match o {
        Outcome::Row(r) => ok_json(r),
        Outcome::NotFound => no_request(),
        Outcome::Forbidden => json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "this choice is addressed to someone else",
        ),
        Outcome::UnknownOption => json_err(
            StatusCode::BAD_REQUEST,
            "unknown_option",
            "no such option in this request",
        ),
        Outcome::AlreadyAnswered => json_err(
            StatusCode::CONFLICT,
            "already_answered",
            "this choice is already answered",
        ),
        Outcome::HoldRefused => json_err(
            StatusCode::CONFLICT,
            "hold_not_allowed",
            "this card cannot be put on hold",
        ),
    }
}

/// JS `String.prototype.trim` 이 지우는 것(유니코드 공백 + BOM).
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

enum Answer {
    Option(String),
    Text(String),
}

/// TS 의 zod union(`{optionId}` 또는 `{text}`) — 다른 칸은 무시한다.
fn parse_answer(v: &Value) -> Option<Answer> {
    let o = v.as_object()?;
    match (o.get("optionId"), o.get("text")) {
        (Some(Value::String(id)), None) => {
            let n = id.encode_utf16().count();
            (1..=64).contains(&n).then(|| Answer::Option(id.clone()))
        }
        (None, Some(Value::String(t))) => {
            let t = js_trim(t);
            let n = t.encode_utf16().count();
            ((1..=ASK_TEXT_MAX_CHARS).contains(&n) && !t.contains('\0'))
                .then(|| Answer::Text(t.to_owned()))
        }
        _ => None,
    }
}

/// 공통 앞부분: 경로 → 볼 수 있는가 → 이 채널의 글인가. 통과하면 None.
async fn gate(st: &AskState, me: &str, channel: &str, message: &str) -> Option<Response> {
    match channel_visible(&st.read, me, channel).await {
        Ok(true) => {}
        Ok(false) => {
            return Some(json_err(
                StatusCode::FORBIDDEN,
                "forbidden",
                "not a member of this dm channel",
            ));
        }
        Err(e) => return Some(internal(e)),
    }
    let here: Result<bool, sqlx::Error> = sqlx::query_scalar(
        "select exists(select 1 from message where id = $1::uuid and channel_id = $2::uuid and deleted_at is null)",
    )
    .bind(message)
    .bind(channel)
    .fetch_one(&st.read)
    .await;
    match here {
        Ok(true) => None,
        Ok(false) => Some(no_request()),
        Err(e) => Some(internal(e)),
    }
}

type Boxed<'c> =
    std::pin::Pin<Box<dyn std::future::Future<Output = sqlx::Result<Outcome>> + Send + 'c>>;

/// 판정 → 쓰기 → 라우트의 `message.updated` → 커밋. 한 트랜잭션.
async fn commit_with<F>(st: &AskState, channel: &str, f: F) -> Response
where
    F: for<'c> FnOnce(&'c PgPool, &'c mut PgConnection) -> Boxed<'c>,
{
    let audience = match audience_for(&st.read, channel).await {
        Ok(a) => a.to_json(),
        Err(e) => return internal(e),
    };
    let r: sqlx::Result<Outcome> = async {
        let mut tx = st.write.begin().await?;
        let out = f(&st.read, &mut tx).await?;
        if let Outcome::Row(row) = &out {
            let message: Value =
                serde_json::from_str(row).map_err(|e| sqlx::Error::Decode(e.into()))?;
            crate::write::emit_event(
                &mut tx,
                &json!({ "type": "message.updated", "message": message, "audience": audience }),
            )
            .await?;
        }
        // 거절도 커밋한다 — 거울 경로는 진 경합에서도 거울을 맞춘다(TS 와 같다). 거절에 쓰기가 없으면 빈 커밋이다.
        tx.commit().await?;
        Ok(out)
    }
    .await;
    match r {
        Ok(o) => reply(o),
        Err(e) => internal(e),
    }
}

pub(super) async fn to_ts(
    peer: SocketAddr,
    parts: axum::http::request::Parts,
    bytes: axum::body::Bytes,
) -> Response {
    crate::proxy::forward(
        ConnectInfo(peer),
        Request::from_parts(parts, Body::from(bytes)),
    )
    .await
}

/// 본문을 fastify 처럼 읽는다(한도 413 → 형식 400/415, `write::fastify_body`). 넘길 때 쓰려고 바이트도 돌려준다.
/// TS 처럼 인증보다 앞서지는 않는다 — 인증은 `route_layer` 라 익명은 본문과 상관없이 401 이다(`msg_edit`·`msg_delete` 와 같다).
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(CI clippy 1.99).
pub(super) async fn read_bytes(
    headers: &axum::http::HeaderMap,
    body: Body,
) -> Result<(axum::body::Bytes, Option<Value>), Response> {
    let bytes = to_bytes(body, BODY_LIMIT).await.map_err(|_| {
        json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fst_err_ctp_body_too_large",
            "Request body is too large",
        )
    })?;
    let parsed = crate::write::fastify_body(headers, &bytes)?;
    Ok((
        bytes,
        match parsed {
            crate::write::Body::Json(v) => Some(v),
            _ => None,
        },
    ))
}

/// `POST /channels/{id}/messages/{messageId}/ask-answer`.
pub async fn answer(
    State(st): State<Arc<AskState>>,
    RequireAccount(me, auth): RequireAccount,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((id, message)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !is_uuid(&id) || !is_uuid(&message) {
        return bad_request();
    }
    let (parts, body) = req.into_parts();
    let bytes = match read_bytes(&parts.headers, body).await {
        Ok((b, Some(v))) => match parse_answer(&v) {
            Some(a) => (b, a),
            None => return bad_request(),
        },
        Ok(_) => return bad_request(),
        Err(r) => return r,
    };
    let (bytes, ans) = bytes;
    if let Some(r) = gate(&st, &me.id, &id, &message).await {
        return r;
    }
    // 스위치를 바꾸는 카드의 승인은 이 길 하나다 — 표 쓰기와 카드 답이 한 트랜잭션이다.
    if let Answer::Option(o) = &ans
        && let super::decide_routes::Taken::Done(r) =
            super::switch_card::answer(&st, &me, &auth, &message, o).await
    {
        return r;
    }
    // 꺼진 기기를 기다리는 일의 물음 — 주인의 로그인 세션만 답한다.
    if let Answer::Option(o) = &ans
        && let Some(r) = super::device_wait::answer(&st, &me, &auth, &message, o).await
    {
        return r;
    }
    // 하네스 통과 기록을 적는 카드의 승인도 이 길 하나다.
    if let Answer::Option(o) = &ans
        && let super::decide_routes::Taken::Done(r) =
            super::harness_pass::answer(&st, &me, &auth, &message, o).await
    {
        return r;
    }
    // 0-1 ⑤ — 권한 카드에 선택지로 온 답 중 TS 가 쓰기 없이 거절하는 꼴(사람 세션 아님·요청 줄 없음·모르는 선택지).
    if let Answer::Option(o) = &ans
        && let super::decide_routes::Taken::Done(r) =
            super::decide_routes::answer_card_refuse(&st, &me, &auth, &message, o).await
    {
        return r;
    }
    // C3b-3c — 권한 카드의 거절은 3b 코어가 정한다(S5.5 d 부터 진짜 거울도 — 원본 요청을 정한다).
    if let Answer::Option(o) = &ans
        && let super::decide_routes::Taken::Done(r) =
            super::decide_routes::answer_card_deny(&st, &me, &auth, &message, o).await
    {
        return r;
    }
    // S5.3 B2 — 승인(맡는 꼴은 `decide_core::rust_takes`). 코어가 맡지 않은 꼴만 아래 `hand_answer_to_ts` 가 TS 로 넘긴다.
    if let Answer::Option(o) = &ans
        && let super::decide_routes::Taken::Done(r) =
            super::decide_routes::answer_card_approve(&st, &me, &auth, &message, o).await
    {
        return r;
    }
    let hand = match &ans {
        Answer::Text(_) => hand_plain_to_ts(&st.read, &message).await,
        Answer::Option(_) => hand_answer_to_ts(&st.read, &message).await,
    };
    match hand {
        Ok(false) => {}
        Ok(true) => return to_ts(peer, parts, bytes).await,
        Err(e) => return internal(e),
    }
    let actor = me.id.clone();
    let on = match super::decide_routes::human_session(&me, &auth) {
        true => AnsweredOn::Original,
        false => AnsweredOn::Token,
    };
    let stop = matches!(&ans, Answer::Option(o) if o == super::stuck_card::OPTION_STOP);
    let r = commit_with(&st, &id, move |read, conn| {
        Box::pin(async move {
            match &ans {
                Answer::Text(t) => {
                    record_ask_answer(
                        read,
                        conn,
                        &message,
                        &actor,
                        ASK_TEXT_OPTION_ID,
                        Some(t),
                        None,
                        on,
                    )
                    .await
                }
                Answer::Option(o) => {
                    record_ask_answer(read, conn, &message, &actor, o, None, None, on).await
                }
            }
        })
    })
    .await;
    // 「멈추기」 — 다음 훑기를 기다리지 않는다. 여기서 놓쳐도 훑기가 줍는다.
    if stop && r.status() == StatusCode::OK {
        super::stuck_card::stop_soon();
    }
    r
}

/// `POST /channels/{id}/messages/{messageId}/ask-close`.
pub async fn close(
    State(st): State<Arc<AskState>>,
    RequireAccount(me, _): RequireAccount,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((id, message)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !is_uuid(&id) || !is_uuid(&message) {
        return bad_request();
    }
    let (parts, body) = req.into_parts();
    let (bytes, reason) = match read_bytes(&parts.headers, body).await {
        Ok((b, v)) => match parse_close(v.as_ref()) {
            Some(r) => (b, r),
            None => return bad_request(),
        },
        Err(r) => return r,
    };
    if let Some(r) = gate(&st, &me.id, &id, &message).await {
        return r;
    }
    match hand_plain_to_ts(&st.read, &message).await {
        Ok(false) => {}
        // 넘겨받는 쪽은 까닭을 읽지 않는다 — 보류가 「답하지 않기」로 바뀌어 닫히지 않게 여기서 거절한다.
        Ok(true) if reason == CloseReason::Held => return reply(Outcome::HoldRefused),
        Ok(true) => return to_ts(peer, parts, bytes).await,
        Err(e) => return internal(e),
    }
    let (actor, admin) = (me.id.clone(), me.is_admin);
    commit_with(&st, &id, move |read, conn| {
        Box::pin(async move { close_ask(read, conn, &message, &actor, admin, reason).await })
    })
    .await
}

/// 코어 라우터에 합칠 줄 — `msg_delete.rs` 와 같은 길(인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    st: AskState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<AskState>>::new()
        .post("/channels/{id}/messages/{messageId}/ask-answer", answer)
        .post("/channels/{id}/messages/{messageId}/ask-close", close)
        // C3b-3c — 권한 요청 거절 REST. 거절 풀(`deny`)이 없거나 맡지 않는 꼴이면 핸들러가 TS 로 넘긴다.
        .post(
            "/agents/{id}/permission-requests/{requestId}/deny",
            super::decide_routes::deny_route,
        )
        // S5.3 B2 — 승인 REST(정확한 글자만; `approve-once` 하이픈은 1회 머지라 TS). 승인 풀이 없거나 맡지 않으면 TS.
        .post(
            "/agents/{id}/permission-requests/{requestId}/approve",
            super::decide_routes::approve_route,
        )
        .post(
            "/agents/{id}/permission-requests/{requestId}/approve_once",
            super::decide_routes::approve_once_route,
        )
        .post(
            "/agents/{id}/permission-requests/{requestId}/approve_hour",
            super::decide_routes::approve_hour_route,
        )
        // `approve-once`(1회 머지) — 거절·1회 승인 쓰기 모두 Rust(맡지 않는 꼴은 쓰기 전에 TS).
        .post(
            "/agents/{id}/permission-requests/{requestId}/approve-once",
            super::decide_routes::approve_once_merge_route,
        )
        // 소유자 확인 카드(비밀·외부 API)의 내용과 허락.
        .get(
            "/owner-approvals/{messageId}",
            super::owner_ask::detail_route,
        )
        .post(
            "/owner-approvals/{messageId}/approve",
            super::owner_ask::approve_route,
        )
        // 그 밖의 낱말 — TS zod 처럼 400(고정 경로가 먼저 맞는다).
        .post(
            "/agents/{id}/permission-requests/{requestId}/{decision}",
            super::decide_routes::other_decision_route,
        )
        // C3b-2a — 묶음 카드 REST. 같은 표·같은 칸을 쓰므로 같은 잠금(`ASK_PRIVILEGES`)으로 함께 붙는다.
        .post(
            "/channels/{id}/messages/{messageId}/ask-bundle/answer",
            super::ask_bundle::answer,
        )
        .post(
            "/channels/{id}/messages/{messageId}/ask-bundle/accept-recommended",
            super::ask_bundle::accept_recommended,
        )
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

/// 물어본 쪽이 그 글로 이미 불렸는가 — `$1` 계정, `$2` 글.
pub const WOKEN_SQL: &str =
    "select exists(select 1 from inbox where account_id = $1::uuid and message_id = $2::uuid)";

/// 돌릴 문장 — 에이전트는 깨움 행, 사람은 inbox 줄에서 본다([`super::wake_only::INBOX_SHAPE`]).
pub(crate) fn woken_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        super::wake_only::alone(WOKEN_SQL, super::wake_source::BARE_FROM, " ei where ", 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn woken_reads_agent_rows_from_wakes() {
        let sql = woken_sql();
        assert!(sql.contains(crate::core::wake_only::INBOX_SHAPE));
        assert!(sql.ends_with(") ei where account_id = $1::uuid and message_id = $2::uuid)"));
    }

    fn card(extra: Value) -> Value {
        let mut m = json!({
            "kind": "ask",
            "ask": { "options": [{"id":"a","label":"A"},{"id":"b","label":"B"}], "to": {"kind":"human"} }
        });
        if let (Some(o), Some(e)) = (m.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                o.insert(k.clone(), v.clone());
            }
        }
        m
    }

    #[test]
    fn reads_plain_card() {
        let a = read_ask_meta(&card(json!({}))).expect("ask");
        assert_eq!(a.options, vec!["a", "b"]);
        assert_eq!(a.to, To::Human);
        assert!(a.mirror_of.is_none() && !a.answered && !a.closed);
    }

    #[test]
    fn unknown_kind_is_not_an_ask() {
        assert!(read_ask_meta(&card(json!({ "kind": "askBundle" }))).is_none());
        assert!(read_ask_meta(&card(json!({ "kind": "something_new" }))).is_none());
        assert!(read_ask_meta(&json!({ "ask": {} })).is_none());
    }

    #[test]
    fn one_option_only_for_permission_cards() {
        let one = json!({ "kind": "ask", "ask": { "options": [{"id":"x","label":"X"}], "to": {"kind":"human"} } });
        assert!(read_ask_meta(&one).is_none());
        let mut perm = one.clone();
        perm["permissionRequest"] = json!({});
        assert!(read_ask_meta(&perm).is_some());
    }

    #[test]
    fn markers_route_to_ts_and_block_text() {
        for k in TS_ONLY_MARKERS {
            let m = card(json!({ *k: {} }));
            assert!(has_marker(&m, TS_ONLY_MARKERS), "{k}");
            assert!(!ask_takes_text(&m), "{k}");
            // 답하기·닫기는 권한 카드·거울만 TS 로 넘긴다 — 사슬·머지 거절은 Rust(글 답 거절은 그대로).
            let answer_to_ts = *k == "permissionRequest" || *k == "permissionMirror";
            assert_eq!(has_marker(&m, ANSWER_TS_MARKERS), answer_to_ts, "{k}");
        }
        assert!(ask_takes_text(&card(json!({}))));
    }

    #[test]
    fn close_body_reads_the_reason() {
        let p = |b: &[u8]| parse_close(serde_json::from_slice::<Value>(b).ok().as_ref());
        assert_eq!(parse_close(None), Some(CloseReason::Declined));
        assert_eq!(p(b"{}"), Some(CloseReason::Declined));
        assert_eq!(p(br#"{"reason":null}"#), Some(CloseReason::Declined));
        assert_eq!(p(br#"{"reason":"declined"}"#), Some(CloseReason::Declined));
        assert_eq!(p(br#"{"reason":"held"}"#), Some(CloseReason::Held));
        // 모르는 까닭은 「답하지 않기」로 바꿔 닫지 않는다.
        assert_eq!(p(br#"{"reason":"later"}"#), None);
        assert_eq!(p(br#"{"reason":1}"#), None);
        assert_eq!(CloseReason::Held.as_str(), "held");
    }

    #[test]
    fn only_plain_human_cards_can_be_held() {
        let plain = card(json!({}));
        assert!(may_hold(&plain, &read_ask_meta(&plain).expect("ask")));
        for k in TS_ONLY_MARKERS.iter().chain(["loopStall"].iter()) {
            let m = card(json!({ *k: {} }));
            assert!(!may_hold(&m, &read_ask_meta(&m).expect("ask")), "{k}");
        }
        let mut to_agent = card(json!({}));
        to_agent["ask"]["to"] =
            json!({ "kind": "account", "accountId": "00000000-0000-4000-8000-000000000001" });
        assert!(!may_hold(
            &to_agent,
            &read_ask_meta(&to_agent).expect("ask")
        ));
    }

    #[test]
    fn late_answer_reaches_replied_and_held_only() {
        let src = include_str!("ask.rs");
        let n = src.matches("closedReason' in ('replied', 'held'))").count();
        // 문장 셋(보통·글·묶음) + 이 시험의 글자 하나.
        assert_eq!(n, 4);
    }

    #[test]
    fn body_union() {
        assert!(matches!(
            parse_answer(&serde_json::from_slice(br#"{"optionId":"a"}"#).unwrap()),
            Some(Answer::Option(_))
        ));
        assert!(
            matches!(parse_answer(&serde_json::from_slice(br#"{"text":"  hi  "}"#).unwrap()), Some(Answer::Text(t)) if t == "hi")
        );
        assert!(
            parse_answer(&serde_json::from_slice(br#"{"optionId":"a","text":"x"}"#).unwrap())
                .is_none()
        );
        assert!(parse_answer(&serde_json::from_slice(br#"{"optionId":""}"#).unwrap()).is_none());
        assert!(parse_answer(&serde_json::from_slice(br#"{"text":"   "}"#).unwrap()).is_none());
        assert!(
            parse_answer(&serde_json::from_slice(br#"{"text":"a\u0000b"}"#).unwrap()).is_none()
        );
        assert!(
            parse_answer(&serde_json::from_slice(br#"{"text":"x","optionId":null}"#).unwrap())
                .is_none()
        );
        assert!(parse_answer(&json!([])).is_none());
        let long = format!(r#"{{"text":"{}"}}"#, "가".repeat(ASK_TEXT_MAX_CHARS + 1));
        assert!(parse_answer(&serde_json::from_str(&long).unwrap()).is_none());
    }
}
