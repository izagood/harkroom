//! S5.3 C1c-4c — MCP `message.post` 의 몸통. TS `mcp/mcpPlugin.ts` 의 같은 도구를 옮긴다: 채널 가시성 → 모델 신고 meta →
//! `postMessage`(원인 입력과 함께, [`crate::core::msg_post::post_in_tx`]) → `postedResult`.
//!
//! - **TS 로 넘기는 것**(`None` — 아무것도 쓰지 않았다): zod 가 받지 않을 인자(모양을 모르면 넘긴다) ·
//!   자른 자리가 서로게이트 쌍을 가르는 모델 신고([`cause_link::trimmed_model`]) · `post_in_tx` 가 TS 몫이라고 한
//!   글(상한에 막힌 부름·암묵 위임을 모르는 부름·TS 몫 스레드) · DB 오류(트랜잭션이 버려져 아무것도 남지 않았다 — TS 가 같은 요청을 다시 돈다).
//! - REST 와 다른 점(TS 와 같다): 보관된 채널도 막지 않는다(`assertChannelVisible` 만) · 링크 미리보기·글 승인이 없어 본문 가드가
//!   없다 — 그래서 메시지 링크가 든 글도 Rust 가 맡고, 정체 판정의 「같은 대화 링크」 갈래가 여기서 닿는다 · 재시도 키가 없다 ·
//!   본문 공백 거절(refine)이 없다(`min(1)` 만).
//! - 원인: `cause`(모양만 본 헤더)는 깊이에, 사슬 고리·principal·위임·`meta.turnId` 는 **오퍼레이터를 거친 요청**의 헤더만(TS
//!   `chainCause`·`storedTurnId`).
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::a2ui_check;
use crate::core::a2ui_hint;
use crate::core::audience::audience_for;
use crate::core::cause_link;
use crate::core::delegate_write;
use crate::core::delegation_paths;
use crate::core::msg_edit::MAX_MESSAGE_BODY_CHARS;
use crate::core::msg_post::{self, Origin, Outcome, PostBody, PostState};
use crate::core::msg_read::{channel_visible, is_uuid};
use serde_json::{Map, Value};

/// zod `attachmentIds.max(10)`.
const MAX_ATTACHMENTS: usize = 10;

/// TS `BAD_THREAD_MESSAGE`.
const BAD_THREAD: &str = "threadRootId must be a top-level message in this channel";

/// zod 가 받는 인자. 모르는 키는 zod 처럼 버린다.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    channel: String,
    post: PostBody,
    /// 다듬은 모델 신고(빈 값이면 없음).
    model: Option<String>,
    /// A2UI 그림 답(R1b-2) — [`ui_arg`] 를 지난 값. `message.post`([`answer`])만 채운다.
    ui: Option<Value>,
}

/// zod `inputSchema` 를 그대로 받는 인자만 `Some`. 틀린 꼴·서로게이트 쌍이 갈리는 모델은 `None`(→ TS 가 검증 오류나 그 갈래를 낸다).
fn parse(args: &Value) -> Option<Args> {
    let Value::Object(o) = args else { return None };
    let channel = o
        .get("channelId")?
        .as_str()
        .filter(|s| is_uuid(s))?
        .to_owned();
    let body = o.get("body")?.as_str()?;
    let n = body.encode_utf16().count();
    if n == 0 || n > MAX_MESSAGE_BODY_CHARS {
        return None;
    }
    let thread_root = match o.get("threadRootId") {
        None => None,
        Some(Value::String(r)) if is_uuid(r) => Some(r.clone()),
        _ => return None,
    };
    let also = match o.get("alsoInChannel") {
        None => false,
        Some(Value::Bool(b)) => *b,
        _ => return None,
    };
    let attachment_ids = match o.get("attachmentIds") {
        None => vec![],
        Some(Value::Array(a)) if a.len() <= MAX_ATTACHMENTS => {
            let mut ids = Vec::with_capacity(a.len());
            for x in a {
                ids.push(x.as_str().filter(|s| is_uuid(s))?.to_owned());
            }
            ids
        }
        _ => return None,
    };
    let model = match o.get("model") {
        None => None,
        Some(Value::String(m)) => {
            let n = m.encode_utf16().count();
            if n == 0 || n > cause_link::MODEL_ID_MAX {
                return None;
            }
            cause_link::trimmed_model(m)?
        }
        _ => return None,
    };
    Some(Args {
        channel,
        post: PostBody {
            body: body.to_owned(),
            attachment_ids,
            // TS `postMessage` — 머리가 없으면 false.
            also_in_channel: also && thread_root.is_some(),
            thread_root,
        },
        model,
        ui: None,
    })
}

/// `ui` 가 문자열로 올 때 받는 원문 바이트 상한 — 간격·들여쓰기가 섞여도 받도록 검증 상한의 네 배까지만 파싱한다.
/// 파싱 뒤에는 [`a2ui_check::check_ui`] 가 간격 없는 바이트로 다시 잰다(security R1b-2 ①).
const UI_STRING_MAX_BYTES: usize = 4 * a2ui_check::UI_MAX_BYTES;

/// `message.post` 의 `ui`(R1b-2). 없거나 `null` 이면 없음. 객체면 그대로, 문자열이면 **길이를 먼저 재고** 파싱한다.
/// 그다음 크기 → 스키마 → 구조([`a2ui_check::check_ui`]). 거절은 code·id·틀린 자리만 싣는다 — `ui` 원문은 오류·로그에 싣지 않는다(②).
fn ui_arg(args: &Value) -> Result<Option<Value>, String> {
    let v = match args.get("ui") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => {
            if s.len() > UI_STRING_MAX_BYTES {
                return Err(ui_err(
                    &a2ui_check::UiReject {
                        code: "too_large",
                        id: None,
                    },
                    None,
                ));
            }
            // serde 의 오류 글에는 걸린 자리와 바라는 글자만 있고 원문은 없다.
            serde_json::from_str::<Value>(s).map_err(|e| {
                err(
                    "ui_invalid",
                    &format!(
                        "ui 문자열이 JSON 으로 읽히지 않는다({e}, 전체 {} 바이트) — 괄호의 짝을 맞추거나, 문자열로 싸지 말고 배열 그대로 보내라",
                        s.len()
                    ),
                )
            })?
        }
        Some(v) => v.clone(),
    };
    // 받은 것의 크기를 먼저 본다 — 상한을 넘으면 펴지 않는다.
    a2ui_check::check_size(&v).map_err(|r| ui_err(&r, None))?;
    // 컴포넌트를 겹쳐 적었으면 편 것을 보고 싣는다 — 아래 검사는 편 것 전체를 처음부터 본다.
    let v = a2ui_hint::flatten_nested(&v).unwrap_or(v);
    // 체크 목록(카탈로그 v5)은 스위치가 켜져 있을 때만 받는다 — 꺼져 있으면 검증기가 알든 모르든 여기서 거절한다.
    if crate::core::ui_check::has_checklist(&v) && !crate::core::ui_check::switch_on() {
        return Err(ui_err(
            &a2ui_check::UiReject {
                code: "unsupported",
                id: None,
            },
            None,
        ));
    }
    a2ui_check::check_ui_for(&v, a2ui_check::UiUse::Agent).map_err(|r| {
        let hint = match r.code {
            "schema" => a2ui_hint::schema_hint(&v),
            "no_root" => Some("one component must have the id \"root\"".to_owned()),
            _ => None,
        };
        ui_err(&r, hint.as_deref())
    })?;
    Ok(Some(v))
}

/// `ui` 거절 오류 — `ui_invalid` 에 거절 낱말(`reason`)·걸린 컴포넌트 id·틀린 자리(`hint`)만 싣는다.
fn ui_err(r: &a2ui_check::UiReject, hint: Option<&str>) -> String {
    let mut msg = format!("ui 를 받지 않았다: {}", r.code);
    if let Some(id) = &r.id {
        msg.push_str(&format!(" (component {id})"));
    }
    if let Some(hint) = hint {
        msg.push_str(&format!(" — {hint}"));
    }
    text_result(&format!(
        "{{\"error\":{{\"code\":\"ui_invalid\",\"reason\":{},\"message\":{}}}}}",
        Value::from(r.code),
        Value::from(msg)
    ))
}

/// TS `postedResult` — 못 부른 이름(호출 범위 밖)을 앞세운다. 사슬 상한에 막힌 부름은 없다(O1).
fn posted_result(row: &str, notified: &[String], extra: &str) -> Option<String> {
    posted_result_with(row, notified, extra, &[])
}

/// C1 — 경고 코드. 본문에 적었으나 아무도 깨우지 못한 에이전트 멘션.
const MENTION_NOT_CALLED: &str = "mention_not_called";
/// C1 — 그 경고의 안내 글.
const MENTION_NOT_CALLED_HINT: &str =
    "본문의 @ 는 이 에이전트를 깨우지 못했다. 실제로 부르려면 agent.call 의 `to` 인자에 적어라.";

/// C1 — 깨우지 못한 멘션(`mention_calls::Resolved::missed_handles`)을 이유별 경고 객체로. 이유 순서는 처음 나온 순서, 없으면 빈 목록.
fn mention_warnings(missed: &[(String, &'static str)]) -> Vec<Value> {
    let mut by_reason: Vec<(&'static str, Vec<&str>)> = Vec::new();
    for (handle, reason) in missed {
        match by_reason.iter_mut().find(|(r, _)| r == reason) {
            Some((_, hs)) => {
                if !hs.contains(&handle.as_str()) {
                    hs.push(handle);
                }
            }
            None => by_reason.push((reason, vec![handle])),
        }
    }
    by_reason
        .into_iter()
        .map(|(reason, handles)| {
            let mut o = Map::new();
            o.insert("code".into(), Value::from(MENTION_NOT_CALLED));
            o.insert("handles".into(), Value::from(handles));
            o.insert("reason".into(), Value::from(reason));
            o.insert("hint".into(), Value::from(MENTION_NOT_CALLED_HINT));
            Value::Object(o)
        })
        .collect()
}

/// [`posted_result`] 에 C1 경고(`missed`)를 더한 것 — `missed` 가 비면 글자가 그대로다.
fn posted_result_with(
    row: &str,
    notified: &[String],
    extra: &str,
    missed: &[(String, &'static str)],
) -> Option<String> {
    let v: Value = serde_json::from_str(row).ok()?;
    let handles = |key: &str| -> Vec<String> {
        v.pointer(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|h| format!("@{h}"))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut warnings: Vec<Value> = Vec::new();
    let denied = handles("/meta/mentionDenied");
    // 행 글자는 그대로 싣는다 — 키 순서가 TS `JSON.stringify(row)` 와 같다(REST 응답과 같은 글자).
    let notified = Value::from(notified.to_vec()).to_string();
    if !denied.is_empty() {
        warnings.push(Value::from(format!(
            "{} 를 부르지 못했다: 너는 그 에이전트의 호출 범위(invokeScope) 밖이다. 사람에게 message.ask 로 넘기거나 소유자에게 호출 범위를 물어라.",
            denied.join(", ")
        )));
    }
    // C1 — 옛 글자 경고 뒤에 객체 경고를 잇는다(옛 칸은 그대로).
    warnings.extend(mention_warnings(missed));
    let inner = if warnings.is_empty() {
        format!("{{\"message\":{row},\"notified\":{notified}{extra}}}")
    } else {
        format!(
            "{{\"warnings\":{},\"message\":{row},\"notified\":{notified}{extra}}}",
            Value::from(warnings)
        )
    };
    Some(super::respond::text_result(&super::respond::minify(&inner)))
}

/// LP1 끝 선언 — `message.post` 의 선택 칸 `objective`(`done` | `waiting`)를 글 meta 로 옮긴다([`super::objective`]).
/// 칸이 없으면 빈 meta(지금과 같은 글). 스레드 밖 글에는 선언할 목적이 없어 거절하고, `done` 은 목적 아래 열린 것이 있으면 거절한다 —
/// 거절이면 글을 올리지 않는다(`Err` 가 그 답). 사람 계정의 칸은 버린다(맡은 작업이 없다). 값이 틀리거나 DB 오류면 `None`.
/// `cause` 는 오퍼레이터를 거친 요청의 원인 글 헤더다(아니면 `None`) — 선언과 함께 `objectiveCause` 로 싣는다.
async fn objective_meta(
    st: &PostState,
    me: &Account,
    args: &Value,
    thread: Option<&str>,
    cause: Option<&str>,
) -> Option<Result<Map<String, Value>, String>> {
    let mut meta = Map::new();
    let Some(o) = super::objective::arg(args)?.filter(|_| me.kind == "agent") else {
        return Some(Ok(meta));
    };
    let Some(thread) = thread else {
        return Some(Err(err(
            "objective_needs_thread",
            "objective 는 스레드 안의 글에만 붙인다 — threadRootId 를 준다",
        )));
    };
    if let Some(refused) = super::objective::refusal(&st.read, thread, &me.id, o, cause)
        .await
        .ok()?
    {
        return Some(Err(refused));
    }
    meta.insert(super::objective::META_KEY.into(), Value::from(o.as_str()));
    // LP2 — 이 선언을 한 턴의 원인 글(오퍼레이터가 지은 헤더). 턴 끝 판정이 끝난 임대의 원인 글과 대조한다. 없으면 싣지 않는다 —
    // 그런 선언은 어느 턴의 것으로도 읽히지 않는다.
    if let Some(c) = cause {
        meta.insert(super::objective::META_CAUSE_KEY.into(), Value::from(c));
    }
    Some(Ok(meta))
}

/// `message.post`. `operator` 는 이 요청이 오퍼레이터를 거쳤는가(TS `operatorId`).
pub async fn answer(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    let mut a = parse(args)?;
    a.ui = match ui_arg(args) {
        Ok(v) => v,
        Err(refused) => return Some(refused),
    };
    let bound = cause.filter(|_| operator);
    let mut meta = match objective_meta(st, me, args, a.post.thread_root.as_deref(), bound).await? {
        Ok(m) => m,
        Err(refused) => return Some(refused),
    };
    // EC7 — 「결정 없음」 처분 id(칸 검증은 `route` 가 글 앞에서 했다).
    let told = match crate::core::report_fields::read_news(args, &me.id) {
        Ok(t) => t,
        Err(refused) => return Some(refused),
    };
    super::disposal::put_meta(&mut meta, &super::disposal::parse(args).unwrap_or_default());
    post_with(
        st,
        me,
        a,
        meta,
        Kind::User,
        false,
        false,
        cause,
        turn,
        operator,
        None,
        &[],
        None,
        None,
        told.as_ref().map(|h| h as &dyn msg_post::BeforeCommit),
    )
    .await
}

/// MCP `artifact.publish` 의 게시([`super::artifact_publish::publish`]) — 페이지(·표지) 첨부를 붙인 글을 `artifact` 훅과 같은 tx 로 올린다.
#[allow(clippy::too_many_arguments)]
pub(super) async fn answer_artifact(
    st: &PostState,
    me: &Account,
    channel: &str,
    post_body: PostBody,
    model: Option<String>,
    hook: &super::artifact_write::NewArtifact,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    let a = Args {
        channel: channel.to_owned(),
        post: post_body,
        model,
        ui: None,
    };
    post(
        st,
        me,
        a,
        Map::new(),
        Kind::User,
        false,
        false,
        cause,
        turn,
        operator,
        Some(hook),
    )
    .await
}

/// 에이전트의 모델·연결 고르기는 걷었다 — 옛 러너가 보낸 `agentModels` 를 인자에서 뺀다. 거절하지 않는다(부름은 그대로 선다).
/// 고른 것이 있었으면 참 — 부른 쪽이 [`note_dropped_picks`] 로 결과에 알린다. 빈 배열은 고른 것이 없어 알리지 않는다.
pub(super) fn drop_agent_picks(args: &mut Value) -> bool {
    match args.as_object_mut().and_then(|o| o.remove("agentModels")) {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(_) => true,
    }
}

/// [`note_dropped_picks`] 가 결과에 싣는 말.
const AGENT_PICKS_DROPPED: &str = "agentModels 는 무시했다 — 에이전트가 다른 에이전트의 모델·effort·하네스·연결을 고르는 기능은 없어졌다. 대상은 제 설정대로 돈다";

/// 결과(거절이든 글이든)에 `agentModelsIgnored` 를 싣는다.
pub(super) fn note_dropped_picks(resp: String) -> String {
    let mut add = Map::new();
    add.insert(
        "agentModelsIgnored".into(),
        Value::from(AGENT_PICKS_DROPPED),
    );
    super::disposal::merge(resp, add)
}

/// 글 종류 — TS `postMessage` 의 `kind`·`serverNotice` 조합.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `message.post`·`fail`·`report`.
    User,
    /// `message.progress` — `kind: 'progress'`.
    Progress,
    /// `message.notice` — `kind: 'system'` + `serverNotice`, 원인·턴·모델 신고 없음.
    Notice,
}

/// zod `message.progress` 의 `inputSchema`(channelId·body·threadRootId·model). 모르는 키는 zod 처럼 버린다 — `attachmentIds`·
/// `alsoInChannel`·`agentModels` 도 이 도구에는 없는 키라 버린다(첨부를 붙이거나 채널에 올리지 않는다).
fn parse_progress(args: &Value) -> Option<Args> {
    let Value::Object(o) = args else { return None };
    let kept: Map<String, Value> = o
        .iter()
        .filter(|(k, _)| matches!(k.as_str(), "channelId" | "body" | "threadRootId" | "model"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    parse(&Value::Object(kept))
}

/// S5.4 A1 — `message.progress`. 결과가 아닌 진행 한 줄([`Origin::progress`]).
pub async fn answer_progress(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    let a = parse_progress(args)?;
    post(
        st,
        me,
        a,
        Map::new(),
        Kind::Progress,
        false,
        false,
        cause,
        turn,
        operator,
        None,
    )
    .await
}

/// TS `RUNNER_NOTICE_MAX_PENDING`.
const NOTICE_MAX_PENDING: i64 = 9999;
/// TS `SYSTEM_I18N_MAX_ARG_LENGTH` — `systemI18n` 이 글자 인자를 자르는 길이(UTF-16).
const I18N_MAX_ARG: usize = 200;

/// zod `message.notice` 의 인자.
#[derive(Debug, PartialEq, Eq)]
struct NoticeArgs {
    channel: String,
    thread_root: Option<String>,
    key: String,
    handle: Option<String>,
    pending: Option<i64>,
}

/// zod `message.notice` 의 `inputSchema`. 틀린 꼴이면 `None`(→ TS 가 검증 오류를 낸다).
fn parse_notice(args: &Value) -> Option<NoticeArgs> {
    let Value::Object(o) = args else { return None };
    let channel = o
        .get("channelId")?
        .as_str()
        .filter(|s| is_uuid(s))?
        .to_owned();
    let thread_root = match o.get("threadRootId") {
        None => None,
        Some(Value::String(r)) if is_uuid(r) => Some(r.clone()),
        _ => return None,
    };
    let key = o
        .get("key")?
        .as_str()
        .filter(|k| {
            matches!(*k, "blocked_by_turn" | "fenced" | "controlled") || box_notice(k).is_some()
        })?
        .to_owned();
    let handle = match o.get("handle") {
        None => None,
        Some(Value::String(h)) if h.encode_utf16().count() <= 64 => Some(h.clone()),
        _ => return None,
    };
    // zod `int().min(1).max(9999)` — `3.0` 처럼 JS 에서 정수인 소수도 받는다.
    let pending = match o.get("pending") {
        None => None,
        Some(v) => Some(super::tools::js_int(v).filter(|n| (1..=NOTICE_MAX_PENDING).contains(n))?),
    };
    Some(NoticeArgs {
        channel,
        thread_root,
        key,
        handle,
        pending,
    })
}

/// TS `HANDLE_RE` `/^[A-Za-z0-9_.-]{1,64}$/`.
fn notice_handle(h: Option<&str>) -> Option<&str> {
    h.filter(|h| {
        (1..=64).contains(&h.len())
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    })
}

/// 샌드박스에서 명령이 같은 까닭으로 두 번 막혔을 때의 줄 — i18n 키와 본문. 어디에 닿으려 했는지는 명령이 정한 글자라 받지 않는다.
fn box_notice(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "box_network" => (
            "system.runner.boxNetwork",
            "(이 에이전트의 명령이 밖으로 연결하려다 같은 까닭으로 두 번 막혔다 — 샌드박스가 열어 두지 않은 곳이다. 결과가 일부 빠졌을 수 있다)",
        ),
        "box_files" => (
            "system.runner.boxFiles",
            "(이 에이전트의 명령이 작업 폴더 밖이나 보호된 파일에 닿으려다 같은 까닭으로 두 번 막힌 것으로 보인다. 결과가 일부 빠졌을 수 있다)",
        ),
        "box_tools" => (
            "system.runner.boxTools",
            "(이 에이전트의 명령이 docker 나 유닉스 소켓처럼 샌드박스에서 쓸 수 없는 것을 쓰려다 같은 까닭으로 두 번 막힌 것으로 보인다. 결과가 일부 빠졌을 수 있다)",
        ),
        _ => return None,
    })
}

/// TS `runnerNotice(key, agentId, { handle, pending })` — 본문과 `meta.i18n`. 서버가 짓는다(자유 본문을 받지 않는다).
fn runner_notice(n: &NoticeArgs, agent: &str) -> (String, Value) {
    let clip = |s: &str| -> String {
        // TS `slice(0, 200)` 은 UTF-16 단위 — handle 은 ASCII 라 바이트와 같다. agentId 는 uuid 다.
        s.chars().take(I18N_MAX_ARG).collect()
    };
    if let Some((key, body)) = box_notice(&n.key) {
        let i18n = serde_json::json!({ "key": key, "args": { "agentId": clip(agent) } });
        return (body.to_owned(), i18n);
    }
    match n.key.as_str() {
        "blocked_by_turn" => (
            "(이 스레드에서 앞 턴이 아직 돌고 있습니다 — 이 글은 그 턴이 끝나면 읽습니다. 바로 멈추려면 도는 턴 목록이나 그 턴의 터미널 창에서 「멈추기」를 누르세요)".to_owned(),
            serde_json::json!({ "key": "system.runner.blockedByTurn", "args": { "agentId": clip(agent) } }),
        ),
        "fenced" => (
            "(다른 실행이 이 스레드를 넘겨받아 이 턴을 접었다 — 이쪽이 서버와 끊긴 사이 스레드를 맡은 시간이 지났다. 남은 일은 넘겨받은 쪽이 잇는다)".to_owned(),
            serde_json::json!({ "key": "system.runner.fenced", "args": { "agentId": clip(agent) } }),
        ),
        _ => {
            let handle = notice_handle(n.handle.as_deref());
            let pending = n.pending.unwrap_or(1).clamp(1, NOTICE_MAX_PENDING);
            let body = format!(
                "(지금 {} 이(가) 직접 조종 중입니다 — 이 멘션은 대기 {pending}건째입니다. 조종이 끝나면 처리합니다: 터미널에서 AI 도구를 종료하거나, 에이전트 화면에서 「조종 끝내기」)",
                handle.unwrap_or("책임자")
            );
            let i18n = match handle {
                Some(h) => serde_json::json!({ "key": "system.runner.controlled", "args": { "agentId": clip(agent), "handle": clip(h), "pending": pending } }),
                None => serde_json::json!({ "key": "system.runner.controlledByOwner", "args": { "agentId": clip(agent), "pending": pending } }),
            };
            (body, i18n)
        }
    }
}

/// S5.4 A1 — `message.notice`(러너 알림 줄). `runner` 는 [`super::bg_claim::runner`](오퍼레이터를 거쳤고 원인·턴 헤더가 원시값으로도
/// 없다). 오퍼레이터를 안 거쳤으면 TS 와 같이 `runner_only` 다. 거쳤는데 헤더가 있으면(꼴이 틀린 헤더는 TS 가 「없음」으로 볼 수 있다)
/// TS 에 넘긴다 — 좁히는 쪽으로만 틀린다.
pub async fn answer_notice(
    st: &PostState,
    me: &Account,
    args: &Value,
    operator: bool,
    runner: bool,
) -> Option<String> {
    let n = parse_notice(args)?;
    if !operator {
        return Some(err("runner_only", "message.notice 는 러너만 부른다"));
    }
    if !runner {
        return None;
    }
    let (body, i18n) = runner_notice(&n, &me.id);
    let mut meta = Map::new();
    meta.insert("i18n".into(), i18n);
    let a = Args {
        channel: n.channel,
        post: PostBody {
            body,
            attachment_ids: Vec::new(),
            also_in_channel: false,
            thread_root: n.thread_root,
        },
        model: None,
        ui: None,
    };
    post(
        st,
        me,
        a,
        meta,
        Kind::Notice,
        false,
        false,
        None,
        None,
        operator,
        None,
    )
    .await
}

/// `message.fail` 의 zod 인자 중 Rust 가 맡는 것 — 표지(`code`) 없는 실패만(C3b-2c-1).
#[derive(Debug, PartialEq, Eq)]
struct FailArgs {
    args: Args,
    retryable: bool,
    what: Option<String>,
    reason: Option<String>,
    /// zod `z.enum(FAILURE_CODES)` — 넷 다 Rust 가 맡는다(`account_gate` 는 차례 주인·inbox 까지, [`GateNotify`]).
    code: Option<&'static str>,
    /// `account_gate` 의 차례 주인 재료 — 그 턴을 띄운 멘션과 관문이 선 풀·계정 순번. 다른 표지에서는 읽고 버린다.
    mention_id: Option<String>,
    pool_rank: Option<i64>,
    account_rank: Option<i64>,
    /// zod `z.enum(PROVIDER_LANE_FAILURE_CODES)` — `code` 와 상관없이 받되 meta 에는 `provider_lane` 일 때만 붙는다.
    lane_code: Option<&'static str>,
    /// s245 W-B — 러너가 실은 「풀리는 때」(ms). 한도 대기 길([`crate::core::quota_wait`])만 읽는다.
    wait_until_ms: Option<i64>,
    /// 러너가 「이 실패의 이유는 전부 기다리면 풀리는 한도다」라고 실은 칸(`waitOnly: true`). 없거나 참이 아니면 거짓 —
    /// 「대기 줄만」은 이 칸이 참일 때만 실패 글을 건너뛴다(칸을 모르는 러너의 실패 글은 그대로 선다).
    wait_only: bool,
}

/// TS `FAILURE_CODES` 중 Rust 가 답하는 것 — 전부.
const RUST_FAILURE_CODES: &[&str] = &[
    "thread_model_rejected",
    "provider_lane",
    "inject_unconfirmed",
    "account_gate",
    "folder_trust",
    "slow_start",
    "canceled",
    crate::core::quota_wait::RATE_LIMITED_CODE,
];

/// 사람이 그 터미널에서 한 번 답하면 풀리는 턴 시작 관문 — 차례 주인(`awaitingAccountId`)·🙋 를 받는다.
/// `slow_start`(물음 없이 시작이 늦다)는 관문이 아니다 — 차례 주인 없이 ⏳ 로 센다(`loops::thread_status`).
/// `canceled`(사람이 그 턴을 멈췄다)도 관문·막힘이 아니다 — 「멈춤」으로 센다.
pub fn is_gate_code(c: &str) -> bool {
    matches!(c, "account_gate" | "folder_trust")
}

/// 턴이 아직 끝나지 않았는데 러너가 올리는 시작 통지 — 턴은 그 자리에서 이어질 수 있고, 끝나면 실패 글이 따로 선다.
fn is_start_notice(c: &str) -> bool {
    is_gate_code(c) || matches!(c, "slow_start" | "inject_unconfirmed")
}

/// TS `getThreadAgentModel(...)?.stale` — 그 스레드에 이 에이전트의 모델 지정이 있으면 `Some(stale)`.
const THREAD_AGENT_MODEL_STALE_SQL: &str = "select (t.harness is distinct from coalesce(c.harness, 'claude-code')) \
     from thread_agent_model t left join agent_config c on c.account_id = t.agent_id \
     where t.thread_root_id = $1::uuid and t.agent_id = $2::uuid";

/// `provider_lane` 실패 중 **자격 줄 때문에** 막힌 까닭(s307 ③) — 이때만 그 턴이 고른 자격 id 를 `credentialId` 로 싣는다
/// ([`failure_credential`]).
/// 서버 자격 판정(`agent_exec_credential::Denial::code`)의 코드·풀 조합 길의 `combo_*`·키 줄 값 사슬의 `wrong_channel`.
/// 그 밖의 까닭(주소 꼴·하네스 판·로그인 파일 등)은 자격 줄을 바꿔도 풀리지 않으므로 싣지 않는다.
const CREDENTIAL_LANE_CODES: &[&str] = &[
    "credential_blocked",
    "wrong_channel",
    "combo_pool_unknown",
    "combo_not_allowed",
    "combo_unusable",
    "combo_thread_mismatch",
    "combo_mode_mismatch",
    "combo_bad_url",
    "combo_bad_answer",
];

/// 그 스레드에 이 에이전트로 고정된 자격 줄 id(`thread_agent_credential`). 줄이 지워져 비었으면(set null) 없다.
/// 그 표를 고치는 다른 길과 같이 **쓰기 풀**에서 읽는다 — 읽기 역할에는 이 표 권한이 없을 수 있다.
const THREAD_PINNED_CREDENTIAL_SQL: &str = "select credential_id::text from thread_agent_credential \
     where thread_root_id = $1::uuid and agent_id = $2::uuid and credential_id is not null";

/// [`THREAD_PINNED_CREDENTIAL_SQL`] 을 읽는다. 못 읽으면(권한 없음·DB 오류) 없는 것으로 친다.
pub async fn pinned_credential(pool: &sqlx::PgPool, root: &str, agent: &str) -> Option<String> {
    sqlx::query_scalar(THREAD_PINNED_CREDENTIAL_SQL)
        .bind(root)
        .bind(agent)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

/// 그 턴의 기동 답이 **실제로 고른** 자격 줄(C3) — 그 (에이전트, 스레드)의 최근 임대에 적힌 `credential_id`.
/// 임대는 발급 때(X3a) 또는 기동 답 때 고른 줄을 적는다. 고정→선호로 바뀐 뒤에는 고정 줄이 비었거나 옛 줄이라
/// 실제 쓴 줄과 다를 수 있다 — 실패 줄이 엉뚱한 자격을 가리키지 않게 이것을 먼저 본다.
/// 원인 글(`mentionId`·원인 헤더)이 있으면 그 임대를, 없으면 가장 최근 임대를 고른다. 15분보다 오래된 임대는 보지 않는다
/// (그 실패와 상관없는 지난 턴).
const TURN_LEASE_CREDENTIAL_SQL: &str = "select credential_id::text from secret_turn_lease \
     where agent_id = $1::uuid and thread_root_id = $2::uuid and credential_id is not null \
       and created_at > now() - interval '15 minutes' \
     order by (cause_message_id::text = $3) desc nulls last, created_at desc limit 1";

/// 자격 계열 실패에 실을 자격 id — 그 턴 임대가 고른 줄([`TURN_LEASE_CREDENTIAL_SQL`])이 먼저, 없으면 스레드 고정 줄.
/// 못 읽으면(권한 없음·DB 오류) 다음 것으로 넘어가고, 둘 다 없으면 싣지 않는다.
pub async fn failure_credential(
    pool: &sqlx::PgPool,
    root: &str,
    agent: &str,
    cause: Option<&str>,
) -> Option<String> {
    let leased: Option<String> = sqlx::query_scalar(TURN_LEASE_CREDENTIAL_SQL)
        .bind(agent)
        .bind(root)
        .bind(cause)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    match leased {
        Some(c) => Some(c),
        None => pinned_credential(pool, root, agent).await,
    }
}

/// 이 실패에 고칠 자격 id 를 찾아야 하나 — 표지가 살아 있는 `provider_lane` 이고 까닭이 자격 계열일 때만.
fn wants_credential(f: &FailArgs, keep_code: bool) -> bool {
    keep_code
        && f.code == Some("provider_lane")
        && f.lane_code
            .is_some_and(|l| CREDENTIAL_LANE_CODES.contains(&l))
}

/// `failure_meta` 가 만든 `failure` 에 `credentialId` 를 더한다.
fn put_credential(meta: &mut Map<String, Value>, credential: &str) {
    if let Some(Value::Object(failure)) = meta.get_mut("failure") {
        failure.insert("credentialId".into(), Value::String(credential.into()));
    }
}

/// 이 스레드의 턴이 모델과 연결의 짝 때문에 막히나 — (연결 줄 id, 연결 이름, 모델). 못 읽으면 `None`: 러너가 적은 글이 그대로 선다.
async fn model_mismatch(
    w: &sqlx::PgPool,
    agent: &str,
    root: &str,
    channel: &str,
) -> Option<(String, String, crate::core::model_pair::Misfit)> {
    let read = async {
        let Some((id, m)) = crate::core::cred_tier::mismatch_now(w, agent, root, channel).await?
        else {
            return Ok(None);
        };
        let name: Option<String> =
            sqlx::query_scalar("select name from exec_credential where id = $1::uuid")
                .bind(&id)
                .fetch_optional(w)
                .await?;
        Ok::<_, sqlx::Error>(name.map(|n| (id, n, m)))
    };
    read.await.unwrap_or_else(|e| {
        eprintln!(
            "message.fail: model mismatch read failed ({})",
            crate::db_trace::kind(&e)
        );
        None
    })
}

/// 다른 연결로 넘기지 않는 지정 때문에 돌지 못한 턴.
struct PickStop {
    body: String,
    credential: Option<String>,
    name: Option<String>,
    miss: Option<crate::core::cred_tier::Miss>,
    /// 「꼭 이 연결로」 표시가 있었는가.
    required: bool,
}

/// 실패한 턴에 지정된 연결을 어떻게 할까.
enum PickEnd {
    /// 다른 연결로 넘기지 않는 지정 때문에 못 돌았다 — 지정은 끝났다.
    Stop(PickStop),
    /// 한도가 풀리면 이어질 턴이다 — 지정을 대기 줄로 옮긴다. 줄이 서지 않으면 부르는 쪽이 끝낸다([`end_pick`]).
    Carry(crate::core::run_pick::Held),
}

/// 이 스레드의 턴에 지정된 연결을 끝내거나 잇는다. `refused` 는 러너가 자격 거절로 알린 실패인가 — 이미 시작한 턴과
/// 「꼭 이 연결로」 표시가 없는 지정은 그때만 지정의 멈춤이다. `waits` 는 이 실패가 대기 줄로 이어질 것인가. `call` 은 실패한 턴을 띄운 글이다 — 이 스레드의
/// 글이 아니면 지정을 건드리지 않고, 모르면 자격 거절일 때 안 쓴 지정만 본다(거절 글에 부름을 싣지 않는 옛 러너).
/// 못 읽으면 `None`: 러너가 적은 글이 그대로 선다.
#[allow(clippy::too_many_arguments)]
async fn turn_pick_failed(
    w: &sqlx::PgPool,
    agent: &str,
    root: &str,
    channel: &str,
    refused: bool,
    waits: bool,
    call: Option<&str>,
) -> Option<PickEnd> {
    use crate::core::{cred_tier, run_pick};
    let read = async {
        if !run_pick::on(agent) {
            return Ok(None);
        }
        match call {
            Some(call) if !run_pick::in_thread(w, call, root).await? => return Ok(None),
            None if !refused => return Ok(None),
            _ => {}
        }
        let Some(s) = run_pick::live_on_fail(w, agent, root, call).await? else {
            return Ok(None);
        };
        // 지우기 전에 까닭을 읽는다.
        let cred_tier::TurnNow { binds, miss } =
            cred_tier::turn_now(w, agent, root, channel).await?;
        // 표시가 없어도 다른 연결로 넘기지 않는 지정이면 자격 거절은 그 지정의 멈춤이다.
        let stops = if refused {
            s.required || binds
        } else {
            s.required && !s.started
        };
        if !stops && waits {
            return Ok(Some(PickEnd::Carry(s.held)));
        }
        run_pick::end(w, agent, root, &s.held).await?;
        if !stops {
            return Ok(None);
        }
        Ok::<_, sqlx::Error>(Some(PickEnd::Stop(PickStop {
            body: run_pick::fail_body(s.name.as_deref(), miss, s.required),
            credential: s.credential_id,
            name: s.name,
            miss,
            required: s.required,
        })))
    };
    read.await.unwrap_or_else(|e| {
        eprintln!(
            "message.fail: turn credential pick read failed ({})",
            crate::db_trace::kind(&e)
        );
        None
    })
}

/// 대기 줄이 서지 않아 이어질 턴이 없다 — 옮기려던 지정을 끝낸다. 실패는 로그 한 줄.
async fn end_pick(
    w: &sqlx::PgPool,
    agent: &str,
    root: Option<&str>,
    held: Option<&crate::core::run_pick::Held>,
) {
    if let (Some(root), Some(held)) = (root, held)
        && let Err(e) = crate::core::run_pick::end(w, agent, root, held).await
    {
        eprintln!(
            "message.fail: turn credential pick not ended ({})",
            crate::db_trace::kind(&e)
        );
    }
}

/// 이 실패가 기다리면 풀리는 것인가([`crate::core::quota_wait::classify`]) — 429 표지는 글에 싣지 않아도 갈래로는 읽는다.
fn fail_wait(f: &FailArgs, keep_code: bool) -> Option<crate::core::quota_wait::Wait> {
    use crate::core::quota_wait::{RATE_LIMITED_CODE, classify};
    classify(
        f.code.filter(|c| keep_code || *c == RATE_LIMITED_CODE),
        f.lane_code,
        f.wait_until_ms,
    )
}

/// 앱이 지정한 연결 때문에 멈춘 줄을 제 언어로 그릴 재료. 모르는 것(지워진 연결의 이름·못 읽은 까닭)은 `null` 이다.
/// 「꼭 이 연결로」 표시가 없던 지정에만 `required: false` 를 싣는다. 까닭은 이것 하나라 모델 짝 재료는 뺀다.
fn put_turn_pick(meta: &mut Map<String, Value>, stop: &PickStop) {
    if let Some(Value::Object(failure)) = meta.get_mut("failure") {
        failure.remove("modelMismatch");
        let mut v = serde_json::json!({
            "name": stop.name.as_deref().map(crate::core::cred_line::plain_label),
            "miss": stop.miss.map(crate::core::cred_tier::Miss::tag),
        });
        if !stop.required {
            v["required"] = Value::Bool(false);
        }
        failure.insert("turnPick".into(), v);
    }
}

/// 실패 카드가 제 언어로 그릴 재료. `from` 은 고칠 곳이다. `holdsTier` 는 책임자가 아닌 사람이 고른 스레드 모델이라 다음 단계로 넘기지
/// 않은 것일 때만 있다.
fn put_model_mismatch(
    meta: &mut Map<String, Value>,
    connection: &str,
    m: &crate::core::model_pair::Misfit,
) {
    use crate::core::{cred_line::plain_label, model_pair::From};
    if let Some(Value::Object(failure)) = meta.get_mut("failure") {
        let mut v = serde_json::json!({
            "connection": plain_label(connection),
            "from": match m.from {
                // 앱이 아는 말은 `key` 다.
                From::Line => "key",
                From::Thread => "thread",
                From::Agent => "agent",
                From::Missing => "missing",
            },
        });
        // 고르지 않은 연결에는 적을 모델 이름이 없다.
        if m.from != From::Missing {
            v["model"] = Value::String(plain_label(&m.model));
        }
        if m.holds_tier {
            v["holdsTier"] = Value::Bool(true);
        }
        failure.insert("modelMismatch".into(), v);
    }
}

/// 문자열 칸 `z.string().min(1).max(n).optional()` — 없으면 `Some(None)`, 틀린 꼴이면 `None`(→ TS 가 검증 오류를 낸다).
fn opt_str(o: &Map<String, Value>, key: &str, max: usize) -> Option<Option<String>> {
    match o.get(key) {
        None => Some(None),
        Some(Value::String(v)) => {
            let n = v.encode_utf16().count();
            (n >= 1 && n <= max).then(|| Some(v.clone()))
        }
        _ => None,
    }
}

/// zod `message.fail` 의 `inputSchema`. 표지(`code`) 넷을 모두 Rust 가 맡는다.
/// **TS 로 넘기는 것**: 목록 밖 `code`·`laneCode`(zod 오류 글자).
/// 차례 주인 재료(`mentionId`·`claudePoolRank`·`claudeAccountRank`)는 `account_gate` 일 때만 쓴다 — 그 밖에는 zod 꼴만
/// 보고 버린다(러너의 침묵·혼자 꺼짐·보고 누락 통지가 `mentionId` 만 싣는다). 꼴이 틀리면 zod 오류 글자를 위해 TS 로 넘긴다.
/// 옛 러너의 `account` 도 zod 처럼 받고 버린다.
fn parse_fail(args: &Value) -> Option<FailArgs> {
    let Value::Object(o) = args else { return None };
    let code = match o.get("code") {
        None => None,
        Some(Value::String(c)) => Some(*RUST_FAILURE_CODES.iter().find(|k| **k == c)?),
        _ => return None,
    };
    let lane_code = match o.get("laneCode") {
        None => None,
        Some(Value::String(c)) => Some(
            *harkroom_proto::p1::PROVIDER_LANE_FAILURE_CODES
                .iter()
                .find(|k| **k == c)?,
        ),
        _ => return None,
    };
    let mention_id = match o.get("mentionId") {
        None => None,
        Some(Value::String(m)) if is_uuid(m) => Some(m.clone()),
        _ => return None,
    };
    for k in ["claudePoolRank", "claudeAccountRank"] {
        if o.get(k).is_some_and(|v| !zod_rank(v)) {
            return None;
        }
    }
    let rank = |k: &str| o.get(k).and_then(Value::as_f64).map(|f| f as i64);
    let (pool_rank, account_rank) = (rank("claudePoolRank"), rank("claudeAccountRank"));
    let retryable = match o.get("retryable") {
        Some(Value::Bool(b)) => *b,
        _ => return None,
    };
    let what = opt_str(o, "what", 500)?;
    let reason = opt_str(o, "reason", 1000)?;
    // zod `z.string().datetime({ offset: true }).optional()` — 꼴은 zod 관문이 먼저 본다. 여기서는 서버가 읽는 꼴만 값으로 삼는다.
    let wait_until_ms = match o.get("waitUntil") {
        None => None,
        Some(Value::String(s)) => wait_until(s),
        _ => return None,
    };
    // 꼴(불리언)은 zod 관문이 먼저 본다 — 여기서는 `true` 만 참으로 읽는다.
    let wait_only = matches!(o.get("waitOnly"), Some(Value::Bool(true)));
    match o.get("account") {
        None => {}
        Some(Value::String(a)) if a.encode_utf16().count() <= 80 => {}
        _ => return None,
    }
    // 글 칸(채널·본문·머리·모델)은 `message.post` 와 같은 zod 다. fail 에 없는 칸은 zod 가 버리므로 걸러 낸 뒤 넘긴다.
    let mut base = Map::new();
    for k in ["channelId", "body", "threadRootId", "model"] {
        if let Some(v) = o.get(k) {
            base.insert(k.to_owned(), v.clone());
        }
    }
    let args = parse(&Value::Object(base))?;
    Some(FailArgs {
        args,
        retryable,
        what,
        reason,
        code,
        mention_id,
        pool_rank,
        account_rank,
        lane_code,
        wait_until_ms,
        wait_only,
    })
}

/// `waitUntil` → ms. 시간대 붙은 ISO 8601 을 읽고, 못 읽으면 없는 것으로 친다(그 실패는 기다림이 아니게 된다).
fn wait_until(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// zod `z.number().int().min(1).max(99)` — JSON 수 중 소수부 없는 1~99(`3.0` 도 int 로 받는다).
fn zod_rank(v: &Value) -> bool {
    v.as_f64()
        .is_some_and(|f| f.fract() == 0.0 && (1.0..=99.0).contains(&f))
}

/// TS `FailureMeta` 의 `failure` — `{ retryable, what?, reason?, code?, awaitingAccountId?, claudePoolRank?, claudeAccountRank?, laneCode? }`.
/// `keep_code` 는 TS `keepCode`(`thread_model_rejected` 는 살아 있는 스레드 모델 지정이 있을 때만, `canceled` 는 서버의 멈춤 기록이 있을 때만, 다른 표지는 늘 참).
/// 차례 주인·순번은 `account_gate` 에만, `laneCode` 는 `provider_lane` 에만 붙는다.
fn failure_meta(f: &FailArgs, keep_code: bool, awaiting: Option<&str>) -> Map<String, Value> {
    let mut failure = Map::new();
    failure.insert("retryable".into(), Value::Bool(f.retryable));
    if let Some(w) = &f.what {
        failure.insert("what".into(), Value::String(w.clone()));
    }
    if let Some(r) = &f.reason {
        failure.insert("reason".into(), Value::String(r.clone()));
    }
    if let Some(c) = f.code.filter(|_| keep_code) {
        failure.insert("code".into(), Value::String(c.into()));
        // 폴더 신뢰 확인(`folder_trust`)도 사람이 한 번 답하면 풀리는 관문이라 차례 주인을 싣는다. 순번은 계정 관문만 —
        // 폴더 문제는 계정과 무관하다(시안 v1).
        if is_gate_code(c)
            && let Some(a) = awaiting
        {
            failure.insert("awaitingAccountId".into(), Value::String(a.into()));
        }
        if c == "account_gate" {
            if let Some(r) = f.pool_rank {
                failure.insert("claudePoolRank".into(), Value::from(r));
            }
            if let Some(r) = f.account_rank {
                failure.insert("claudeAccountRank".into(), Value::from(r));
            }
        }
        if let Some(l) = f.lane_code.filter(|_| c == "provider_lane") {
            failure.insert("laneCode".into(), Value::String(l.into()));
        }
    }
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::String("failure".into()));
    meta.insert("failure".into(), Value::Object(failure));
    meta
}

/// `message.fail` 이 인자로 적은 것 — 그 턴을 띄운 글과, 멈춤이라고 알렸나.
#[derive(Clone, Copy)]
struct FailedBy<'a> {
    mention: &'a str,
    canceled: bool,
}

/// `message.fail`(C3b-2c-1) — TS 와 같이 채널 가시성 → 실패 meta + 모델 신고 → `postMessage` → `postedResult`. 작성자가 담당인 안 닫힌
/// 위임 항목이 이 스레드에 있으면(실패가 그 항목을 닫는다) 코어가 TS 로 넘긴다([`Origin::closes_delegation`]).
pub async fn answer_fail(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    let mut f = parse_fail(args)?;
    // 멈춘 부름이 뒤늦게 429 로 접으면 예약을 세우지 않는다 — 사람이 멈춘 일이 다시 깨어난다. 「멈춤」 글로 닫는다.
    if f.code == Some(crate::core::quota_wait::RATE_LIMITED_CODE)
        && let Some(root) = &f.args.post.thread_root
        && crate::core::stop_record::stopped(
            &st.write,
            &me.id,
            &f.args.channel,
            root,
            f.mention_id.as_deref().or(cause),
        )
        .await
    {
        f.code = Some("canceled");
        f.retryable = true;
        f.what = None;
        f.reason = None;
        f.wait_until_ms = None;
        f.args.post.body = crate::core::quota_wait::STOPPED_BODY.to_owned();
    }
    let keep_code = match f.code {
        Some("thread_model_rejected") => match &f.args.post.thread_root {
            None => false,
            Some(root) => sqlx::query_scalar::<_, bool>(THREAD_AGENT_MODEL_STALE_SQL)
                .bind(root)
                .bind(&me.id)
                .fetch_optional(&st.read)
                .await
                .ok()?
                .is_some_and(|stale| !stale),
        },
        // 서버가 아는 멈춤과 맞을 때만 「멈춤」이다. 없으면 표지만 떼고 보통 실패로 세운다 — 글은 거절하지 않는다.
        Some("canceled") => match &f.args.post.thread_root {
            None => false,
            Some(root) => {
                crate::core::stop_record::stopped(
                    &st.write,
                    &me.id,
                    &f.args.channel,
                    root,
                    f.mention_id.as_deref().or(cause),
                )
                .await
            }
        },
        // 429 로 접은 부름 — 표지는 대기 줄을 고르는 데만 쓰고 글에는 싣지 않는다(대기 줄을 못 세우면 보통 실패다).
        Some(crate::core::quota_wait::RATE_LIMITED_CODE) => false,
        _ => true,
    };
    // TS: `account_gate` 의 차례 주인은 서버가 정한다 — 그 턴을 띄운 멘션(`mentionId`, 없으면 원인 헤더)이 이 에이전트를 실제로
    // 깨웠고 작성자가 그 채널을 볼 수 있는 사람일 때만(`gateAwaitingAccount`). 못 정해도 표지는 남긴다.
    let gate = keep_code && f.code.is_some_and(is_gate_code);
    let awaiting: Option<String> = match f.mention_id.as_deref().or(cause) {
        Some(source) if gate => sqlx::query_scalar(super::message_ask::gate_awaiting_sql())
            .bind(&me.id)
            .bind(source)
            .bind(&f.args.channel)
            .fetch_optional(&st.read)
            .await
            .ok()?,
        _ => None,
    };
    let mut meta = failure_meta(&f, keep_code, awaiting.as_deref());
    // 러너가 턴 밖에서 스스로 올린 통지에만 표지를 적는다 — 턴의 요청에는 오퍼레이터가 원인과 턴 id 를 붙인다.
    if me.kind == "agent" && operator && cause.is_none() && turn.is_none() {
        crate::core::failure_repeat::mark(&mut meta, crate::core::failure_repeat::RUNNER);
    }
    // s307 ③: 자격 때문에 막힌 실패면 화면이 [자격 고치기]로 바로 갈 수 있게 그 턴이 고른 자격 줄 id 를 싣는다(C3 — 임대
    // 값이 먼저, 없으면 스레드 고정). 못 읽으면 싣지 않고 실패 글은 그대로 올린다 — 이 칸 때문에 실패 보고가 막히면 안 된다.
    if wants_credential(&f, keep_code)
        && let Some(root) = &f.args.post.thread_root
        && let Some(c) =
            failure_credential(&st.write, root, &me.id, f.mention_id.as_deref().or(cause)).await
    {
        put_credential(&mut meta, &c);
    }
    // 모델과 맞는 연결이 없어 띄우지 않은 턴 — 러너는 고정 코드만 알므로 모델·연결 이름과 고칠 곳은 여기서 적는다.
    if keep_code
        && operator
        && f.code == Some("provider_lane")
        && f.lane_code == Some("combo_unusable")
        && let Some(root) = f.args.post.thread_root.clone()
        && let Some((id, name, m)) = model_mismatch(&st.write, &me.id, &root, &f.args.channel).await
    {
        f.args.post.body = crate::core::model_pair::fail_body(&name, &m);
        put_credential(&mut meta, &id);
        put_model_mismatch(&mut meta, &name, &m);
    }
    // 방식은 글 작성자(인증된 계정)로 읽는다 — 시험이 열린 동안 시험 계정에게만 시험 값이 보인다(`switches::read_traced`).
    let (wait_mode, wait_trial) = crate::core::quota_wait::switch_for(Some(&me.id));
    // 턴에 지정한 연결은 그 턴이 실패로 끝나면 함께 끝난다 — 한도가 풀리면 이어질 턴이면 대기 줄로 옮긴다.
    // 다른 연결로 넘기지 않는 지정 때문에 못 돈 것이면 그 까닭을 적는다.
    let mut carried = None;
    if operator
        && me.kind == "agent"
        && !f.code.is_some_and(is_start_notice)
        // 턴 표지만 있고 원인 글이 없는 것은 어느 부름인지 모르는 턴의 글이다.
        && (cause.is_some() || turn.is_none())
        && let Some(root) = f.args.post.thread_root.clone()
    {
        let waits =
            wait_mode == crate::core::quota_wait::Switch::On && fail_wait(&f, keep_code).is_some();
        // 원인 글이 먼저다. 원인 글도 턴 id 도 없는 것만 러너가 스스로 올린 실패라 `mentionId` 를 믿는다.
        let call = cause.or(f.mention_id.as_deref());
        match turn_pick_failed(
            &st.write,
            &me.id,
            &root,
            &f.args.channel,
            f.lane_code == Some("combo_unusable"),
            waits,
            call,
        )
        .await
        {
            Some(PickEnd::Stop(stop)) => {
                put_turn_pick(&mut meta, &stop);
                if let Some(c) = &stop.credential {
                    put_credential(&mut meta, c);
                }
                f.args.post.body = stop.body;
                // 멈춘 채 끝난 부름이다 — 한도가 풀리는 때나 429 표지가 실려 있어도 기다렸다 다시 뜨지 않는다.
                f.code = f
                    .code
                    .filter(|c| *c != crate::core::quota_wait::RATE_LIMITED_CODE);
                f.wait_until_ms = None;
                f.wait_only = false;
            }
            Some(PickEnd::Carry(held)) => carried = Some(held),
            None => {}
        }
    }
    let hook = awaiting.map(|account| GateNotify { account });
    // s362 — 러너가 스스로 올리는 실패 글은 원인 헤더가 없다. 그 턴을 띄운 글(`mentionId`)은 의무 고르기와, 실패한 턴의 일로 스레드 머리
    // 주인을 깨울 때만 쓴다. 멈춤 표지는 떼기 전의 것으로 본다.
    let mention = f.mention_id.clone();
    let told_canceled = f.code == Some("canceled");
    // 한도 대기 줄에 적을 「시킨 사람」을 찾는 원인 글 — 오퍼레이터를 거친 요청만. 원인 헤더가 있으면 그것뿐이고, 없을 때(러너가
    // 스스로 올린 실패)만 `mentionId` 다. 턴 표지가 있는데 원인이 없는 요청은 부른 글이 없는 턴이다 — 인자로 채우지 않는다.
    let wait_cause = cause
        .map(str::to_owned)
        .or_else(|| f.mention_id.clone().filter(|_| turn.is_none()))
        .filter(|_| operator);
    // s245 W-B — 기다리면 풀리는 실패(풀리는 때를 실은 한도)는 의무를 닫지 않고, 글이 선 뒤 대기 줄을 세운다.
    // 스레드 밖 글은 대기 줄을 세울 자리가 없어 지금처럼 닫는다.
    // 스위치가 `shadow` 면 같은 판정을 측정 한 줄로만 남기고 지금처럼 닫는다(대기 줄·예약 없음).
    let wait_root = f
        .args
        .post
        .thread_root
        .clone()
        .filter(|_| me.kind == "agent" && wait_mode != crate::core::quota_wait::Switch::Off);
    let wait = wait_root
        .clone()
        .and_then(|root| fail_wait(&f, keep_code).map(|w| (w, root)));
    // 연속 대기 수에는 상한이 없다(`turn.wake` 와 같다).
    let wait = match wait {
        Some((w, root)) => {
            if wait_mode == crate::core::quota_wait::Switch::Shadow {
                crate::core::measure::record(crate::core::quota_wait::shadow_event(
                    &me.id,
                    &f.args.channel,
                    &root,
                    w,
                    msg_post::now_ms(),
                ));
                None
            } else {
                Some((w, root))
            }
        }
        None => None,
    };
    let channel = f.args.channel.clone();
    // 429 로 접은 부름 — 줄과 예약을 먼저 세우고, 섰을 때만 기다린다고 답한다. 러너는 이 답을 받은 뒤에야 읽음 처리하고 허가를 놓는다.
    // 못 세웠으면 아래로 내려가 보통 실패 글로 의무를 닫는다(조용히 사라지지 않게).
    let mut wait = wait;
    let mut line_failed = false;
    if f.code == Some(crate::core::quota_wait::RATE_LIMITED_CODE) {
        use crate::core::quota_wait::{self, Handled, Scheduled, on_event, schedule_picked};
        // 기다림이 꺼져 있거나(그림자 포함) 스레드 밖이다 — 글을 세우지 않는다. 러너는 허가가 끝날 때까지 스스로 다시 한다.
        let Some((w, root)) = wait.clone() else {
            return Some(err("wait_off", "quota wait is off"));
        };
        match channel_visible(&st.read, &me.id, &channel).await {
            Ok(true) => {}
            Ok(false) => return Some(err("forbidden", "not a member of this dm channel")),
            Err(_) => return None,
        }
        let note = |h| {
            crate::core::measure::record(on_event(&me.id, &channel, &root, Some(w), h, wait_trial));
        };
        let (by, pick) = (wait_cause.as_deref(), carried.as_ref());
        match schedule_picked(st, &channel, &root, &me.id, w, by, pick).await {
            Ok(Scheduled::Posted(row)) => {
                note(Handled::LineOnly);
                // 오래 이어졌다 — 대기는 그대로 두고 사람에게 한 번 알린다. 알림이 막혀도 줄은 섰으므로 기다린다는 답을 낸다.
                if quota_wait::retry_of(&row) == Some(quota_wait::RATE_LIMIT_TELL_AT) {
                    match quota_wait::tell_rate_limit(st, &channel, &root, &me.id).await {
                        Ok(true) => {}
                        Ok(false) => {
                            eprintln!("message.fail: rate limit note for {root} not posted")
                        }
                        Err(e) => eprintln!("message.fail: rate limit note for {root} failed: {e}"),
                    }
                }
                return Some(waiting_result(false));
            }
            Ok(Scheduled::AlreadyWaiting) => {
                note(Handled::AlreadyWaiting);
                return Some(waiting_result(true));
            }
            Ok(Scheduled::NotPosted) => line_failed = true,
            Err(e) => {
                eprintln!("message.fail: rate limit wait line for {root} failed: {e}");
                line_failed = true;
            }
        }
        if line_failed {
            note(Handled::LineFailed);
            wait = None;
            end_pick(&st.write, &me.id, Some(&root), carried.as_ref()).await;
        }
    }
    // 자격② 나머지 — 「대기 줄만」이 켜져 있으면 대기 줄을 먼저 세우고, **새로 섰을 때만** 실패 글을 건너뛴다. 도구 답은 그 대기 줄이다
    // (러너는 답의 글 id·seq 를 읽는다). 이미 걸려 있었거나 줄을 못 세웠으면 아래 지금 길로 간다 — 실패 글이 그대로 선다.
    let (line_only, line_only_trial) = crate::core::quota_wait::line_only_for(Some(&me.id));
    if crate::core::quota_wait::skips_failure_post(
        wait_mode,
        line_only,
        wait.is_some(),
        f.wait_only,
        hook.is_some(),
    ) && let Some((w, root)) = wait.as_ref()
    {
        use crate::core::quota_wait::{Handled, Scheduled, on_event, schedule_picked};
        // 글을 세우는 길(`post_full`)과 같은 검사를 같은 차례로 — 줄을 세우기 전에 본다.
        match channel_visible(&st.read, &me.id, &channel).await {
            Ok(true) => {}
            Ok(false) => return Some(err("forbidden", "not a member of this dm channel")),
            Err(_) => return None,
        }
        let (by, pick) = (wait_cause.as_deref(), carried.as_ref());
        match schedule_picked(st, &channel, root, &me.id, *w, by, pick).await {
            Ok(Scheduled::Posted(row)) => {
                if let Some(out) = posted_result(&row, &[], "") {
                    crate::core::measure::record(on_event(
                        &me.id,
                        &channel,
                        root,
                        Some(*w),
                        Handled::LineOnly,
                        line_only_trial,
                    ));
                    return Some(out);
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("message.fail: quota wait line for {root} failed: {e}"),
        }
    }
    let out = post_full(
        st,
        me,
        f.args,
        meta,
        Kind::User,
        wait.is_none(),
        false,
        cause,
        turn,
        operator,
        None,
        &[],
        None,
        None,
        hook.as_ref().map(|h| h as &dyn msg_post::BeforeCommit),
        None,
        None,
        mention.as_deref().map(|mention| FailedBy {
            mention,
            canceled: told_canceled,
        }),
    )
    .await?;
    if is_error_result(&out) {
        end_pick(&st.write, &me.id, wait_root.as_deref(), carried.as_ref()).await;
    }
    // 거절 답(`{"error":…}`)이면 글이 서지 않았다 — 대기 줄도 세우지 않는다. 대기 줄을 못 세워도 실패 글의 답은 그대로 낸다.
    // 켜진 길은 글이 선 실패마다 판정 한 줄을 남긴다(`quota.wait`) — 기다림이 아닌 실패가 지금처럼 닫혔는지도 여기서 보인다.
    if wait_mode == crate::core::quota_wait::Switch::On
        && !line_failed
        && let Some(root) = wait_root
        && !is_error_result(&out)
    {
        use crate::core::quota_wait::{Handled, Scheduled, on_event, schedule_picked};
        let (w, handled) = match wait {
            Some((w, _)) => {
                let (by, pick) = (wait_cause.as_deref(), carried.as_ref());
                match schedule_picked(st, &channel, &root, &me.id, w, by, pick).await {
                    Ok(Scheduled::Posted(_)) => (Some(w), Handled::Waited),
                    Ok(Scheduled::AlreadyWaiting) => (Some(w), Handled::AlreadyWaiting),
                    Ok(Scheduled::NotPosted) => {
                        end_pick(&st.write, &me.id, Some(&root), pick).await;
                        (Some(w), Handled::AlreadyWaiting)
                    }
                    Err(e) => {
                        end_pick(&st.write, &me.id, Some(&root), pick).await;
                        eprintln!("message.fail: quota wait line for {root} failed: {e}");
                        (Some(w), Handled::LineFailed)
                    }
                }
            }
            None => (None, Handled::Closed),
        };
        crate::core::measure::record(on_event(&me.id, &channel, &root, w, handled, wait_trial));
    }
    Some(out)
}

/// 429 로 접은 부름의 답 — 대기 줄이 섰다(`already` 면 이미 걸려 있던 줄에 기댄다).
fn waiting_result(already: bool) -> String {
    let text = serde_json::json!({ "waiting": true, "already": already }).to_string();
    serde_json::json!({ "content": [{ "type": "text", "text": text }] }).to_string()
}

/// 도구 답이 거절(`{"error":{…}}`)인가 — [`err`] 가 지은 꼴.
fn is_error_result(out: &str) -> bool {
    serde_json::from_str::<Value>(out)
        .ok()
        .and_then(|v| {
            v.pointer("/content/0/text")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v.get("error").is_some())
}

/// TS `notifyGateAwaiting` — 차례 주인이 이 글로 알림을 못 받는 자리(남이 세운 스레드에서 불렀다 등)면 같은 tx 에서
/// inbox 에 `thread_reply` 로 넣는다(숨긴 채널도 다시 보이는 사유). 이미 받았으면 두 번 넣지 않는다.
#[derive(Debug)]
pub(super) struct GateNotify {
    account: String,
}

impl msg_post::BeforeCommit for GateNotify {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        notified: &'a std::collections::HashSet<String>,
    ) -> msg_post::BeforeCommitFuture<'a> {
        Box::pin(async move {
            if notified.contains(&self.account) {
                return Ok(None);
            }
            let mut seen = notified.clone();
            crate::core::mention_fanout::insert_inbox_many(
                tx,
                std::slice::from_ref(&self.account),
                message_id,
                "thread_reply",
                &mut seen,
                None,
                &crate::core::wake_origin::Stamp::unknown(
                    crate::core::wake_origin::WakeOrigin::AgentCall,
                ),
            )
            .await?;
            Ok(None)
        })
    }
}

/// `message.ask` 의 평범한 카드(사람 앞·거울/머지 거절 없음, `supersedes` 는 글이 선 뒤 닫는다) — [`super::message_ask::answer_plain`] 이 고른 인자와 ask meta 로
/// `message.post` 와 같은 길(가시성 → 모델 신고 → `postMessage` → `postedResult`)을 탄다. `sub` 는 `channelId`·`body`·`model`·`threadRootId` 만.
#[allow(clippy::too_many_arguments)]
pub(super) async fn answer_ask(
    st: &PostState,
    me: &Account,
    sub: &Value,
    meta: Map<String, Value>,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    supersedes: &[&str],
    plan_step: Option<&str>,
    push_to: Option<&str>,
) -> Option<String> {
    let a = parse(sub)?;
    post_with(
        st,
        me,
        a,
        meta,
        Kind::User,
        false,
        false,
        cause,
        turn,
        operator,
        None,
        supersedes,
        plan_step.map(PlanHook::LinkCard),
        push_to,
        None,
    )
    .await
}

/// 권한 카드 글([`super::message_ask`] 의 머지 거절 카드) — 세운 글의 id·`notified` 를 돌려준다. 거절(`forbidden`·`bad_thread` 등)은
/// `Err(답)`, 재생·TS 로 넘길 꼴·DB 오류는 `None`(→ TS: 재생이면 TS 가 같은 키로 답한다).
#[allow(clippy::too_many_arguments)]
pub(super) async fn post_card(
    st: &PostState,
    me: &Account,
    sub: &Value,
    meta: Map<String, Value>,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    before_commit: Option<&dyn msg_post::BeforeCommit>,
) -> Option<Result<(String, Vec<String>), String>> {
    Some(
        match post_service(st, me, sub, meta, cause, turn, operator, before_commit).await? {
            Ok((row, notified)) => Ok((
                serde_json::from_str::<Value>(&row)
                    .ok()?
                    .get("id")?
                    .as_str()?
                    .to_owned(),
                notified,
            )),
            Err(e) => Err(e),
        },
    )
}

/// P6-4e — MCP `message.askBundle` 의 새 묶음(`bundleId` 없음). TS `upsertAskBundle` 의 새 묶음 갈래 + 핸들러:
/// 가시성 → 줄 준비(거울 검사) → `postMessage`(서비스 호출, meta `{...모델 신고, kind: 'askBundle', askBundle: { items }}`)
/// → 커밋 뒤 담긴 원본 알림·묶음 푸시([`crate::core::ask_bundle_add::after_new`]) → `postedResult`.
/// 넘길 원본(권한 거울)·같은 글자를 못 내는 사본·재생·쓰기 전 DB 오류는 `None`(→ TS). `bundle` 은 묶음 권한 풀
/// (`ASK_BUNDLE_ADD_PRIVILEGES`) — 커밋 뒤 알림·푸시를 거기서 쓴다.
#[allow(clippy::too_many_arguments)]
pub(super) async fn answer_bundle_new(
    st: &PostState,
    bundle: &sqlx::PgPool,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    use crate::core::ask_bundle_add::{Added, after_new, parse_args, prepare_new, refusal_json};
    let a = parse_args(args)?;
    if a.bundle.is_some() {
        return None;
    }
    let items = match prepare_new(&st.read, &me.id, &a).await.ok()? {
        Ok(items) => items,
        Err(Added::Forbidden) => return Some(err("forbidden", "not a member of this dm channel")),
        Err(Added::Refused(code, root)) => {
            return Some(super::respond::text_result(&refusal_json(
                code,
                root.as_deref(),
            )));
        }
        Err(Added::Handoff | Added::Bundle(_)) => return None,
    };
    let mut sub = Map::new();
    for k in ["channelId", "threadRootId", "body", "model"] {
        if let Some(v) = args.get(k) {
            sub.insert(k.into(), v.clone());
        }
    }
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("askBundle"));
    meta.insert("askBundle".into(), serde_json::json!({ "items": items }));
    let (row, notified) = match post_service(
        st,
        me,
        &Value::Object(sub),
        meta,
        cause,
        turn,
        operator,
        None,
    )
    .await?
    {
        Ok(v) => v,
        Err(e) => return Some(e),
    };
    let id = serde_json::from_str::<Value>(&row)
        .ok()
        .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned));
    // 다름(기록): TS 는 알림·푸시 DB 오류를 도구 오류로 던진다. Rust 는 묶음 글이 이미 섰으므로 기록만 하고 글 답을 낸다.
    if let Some(id) = id
        && let Err(e) = after_new(bundle, &me.id, a.channel, &id, &a.roots, &notified, cause).await
    {
        eprintln!("message.askBundle: announce/push for {id} failed: {e}");
    }
    posted_result(&row, &notified, "")
}

/// 서비스 `postMessage` 를 바로 부르는 카드 글(권한 카드·묶음 카드) — 커밋된 글(JSON)과 `notified`. 거절은 `Err(답)`,
/// 재생·TS 로 넘길 꼴·DB 오류는 `None`(→ TS).
#[allow(clippy::too_many_arguments)]
async fn post_service(
    st: &PostState,
    me: &Account,
    sub: &Value,
    mut meta: Map<String, Value>,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    before_commit: Option<&dyn msg_post::BeforeCommit>,
) -> Option<Result<(String, Vec<String>), String>> {
    let a = parse(sub)?;
    match channel_visible(&st.read, &me.id, &a.channel).await {
        Ok(true) => {}
        Ok(false) => return Some(Err(err("forbidden", "not a member of this dm channel"))),
        Err(_) => return None,
    }
    cause_link::reported_model_meta(
        &st.read,
        &me.id,
        a.model.as_deref(),
        a.post.thread_root.as_deref(),
        &mut meta,
    )
    .await
    .ok()?;
    let is_dm = msg_post::channel_is_dm(&st.read, &a.channel).await.ok()?;
    let audience = audience_for(&st.read, &a.channel).await.ok()?.to_json();
    let origin = Origin {
        wake_origin: None,
        human_session: false,
        calls_as: None,
        lane_cause: None,
        ui: None,
        plan_auto_stamp: None,
        defer_inbox_events: false,
        chat_ask_rust: false,
        close_asks_after_commit: false,
        chain_cause: cause.filter(|_| operator),
        turn_id: turn.filter(|_| operator),
        meta,
        server_notice: false,
        closes_delegation: false,
        result_step: None,
        duty_cause: None,
        failed_turn: None,
        call_obligation: None,
        tool_call: false,
        told: &[],
        delegation: None,
        system: false,
        progress: false,
        wake: false,
        no_mentions: false,
        before_commit,
        // TS 권한 카드(`permissionRequests.ts`)·묶음 카드(`askBundles.ts`)는 서비스 `postMessage` 를 바로 부른다 — 라우트 몫인 글로 카드 고르기
        // (`applyChatApproval`)가 없다. 꺼 두면 스레드에 열린 옛 카드(대체될 권한 카드 등)가 있을 때 [`TS_THREAD_SQL`] 의
        // ask 갈래가 참이 돼 까닭 없이 TS 로 넘어간다(P6-2b bus-e2e 「옛 요청에 카드 → 옛 카드 닫기」).
        service_call: true,
    };
    let out = msg_post::post_in_tx(
        st,
        &a.channel,
        &me.id,
        me.kind == "agent",
        &a.post,
        None,
        &audience,
        is_dm,
        &origin,
    )
    .await
    .ok()?;
    match out {
        Outcome::ToTs | Outcome::Replayed(_) => None,
        Outcome::Rejected(r) => Some(Err(err(&r.code, &r.message))),
        Outcome::BadThread => Some(Err(err("bad_thread", BAD_THREAD))),
        Outcome::BadAttachment => Some(Err(err(
            "bad_attachment",
            "attachments must be your own, unused uploads",
        ))),
        Outcome::Posted { row, notified, .. } => Some(Ok((row, notified))),
    }
}

/// shared `REPORT_MAX_ITEMS`·`REPORT_MAX_NEXT`.
const REPORT_MAX_ITEMS: usize = 20;
const REPORT_MAX_NEXT: usize = 4;

/// `z.array(z.string().min(1).max(max)).max(REPORT_MAX_ITEMS)` — 없으면 빈 목록, 틀린 꼴이면 `None`.
fn str_list(o: &Map<String, Value>, key: &str, max: usize) -> Option<Vec<String>> {
    match o.get(key) {
        None => Some(Vec::new()),
        Some(Value::Array(a)) if a.len() <= REPORT_MAX_ITEMS => a
            .iter()
            .map(|x| {
                let t = x.as_str()?;
                let n = t.encode_utf16().count();
                (n >= 1 && n <= max).then(|| t.to_owned())
            })
            .collect(),
        _ => None,
    }
}

/// zod `message.report` 의 `inputSchema` → (글 인자, `report` meta). **TS 로 넘기는 것**(fail-closed): `planStepId` 가 있으면(계획 단계
/// 갱신·머리 없음 `bad_request` 는 TS 몫) · zod 가 받지 않을 꼴 · 안전한 정수가 아닌 `durationMs`.
fn parse_report(args: &Value) -> Option<(Args, Map<String, Value>)> {
    let Value::Object(o) = args else { return None };
    // `planStepId` 는 [`answer_report`] 가 따로 읽는다 — 여기서는 zod 꼴만 본다.
    if o.get("planStepId")
        .is_some_and(|v| !super::message_ask::plan_step_ok(v))
    {
        return None;
    }
    let checks = match o.get("checks") {
        Some(_) => str_list(o, "checks", 300).filter(|c| !c.is_empty())?,
        None => return None,
    };
    let files = str_list(o, "files", 400)?;
    let remaining = str_list(o, "remaining", 300)?;
    // EC4 `result`(단계 결과 글, 160자) — 글자가 아니면 zod 가 받지 않을 꼴이다.
    if o.get("result").is_some_and(|v| {
        !v.as_str()
            .is_some_and(|s| (1..=160).contains(&s.trim().encode_utf16().count()))
    }) {
        return None;
    }
    let duration = match o.get("durationMs") {
        None => None,
        // `int().nonnegative()` — JS 안전 정수 안의 u64 만 맡는다(소수점·큰 수는 TS 가 판정).
        Some(Value::Number(n)) => Some(n.as_u64().filter(|v| *v < (1u64 << 53))?),
        _ => return None,
    };
    let next = match o.get("next") {
        None => Vec::new(),
        Some(Value::Array(a)) if a.len() <= REPORT_MAX_NEXT => {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                let Value::Object(n) = x else { return None };
                let id = opt_str(n, "id", 64)??;
                let label = opt_str(n, "label", 200)??;
                // z.object 는 모르는 키를 버린다.
                let mut item = Map::new();
                item.insert("id".into(), Value::String(id));
                item.insert("label".into(), Value::String(label));
                out.push(Value::Object(item));
            }
            out
        }
        _ => return None,
    };
    let mut base = Map::new();
    for k in ["channelId", "body", "threadRootId", "model"] {
        if let Some(v) = o.get(k) {
            base.insert(k.to_owned(), v.clone());
        }
    }
    let a = parse(&Value::Object(base))?;
    let mut report = Map::new();
    report.insert("checks".into(), Value::from(checks));
    if !files.is_empty() {
        report.insert("files".into(), Value::from(files));
    }
    if !remaining.is_empty() {
        report.insert("remaining".into(), Value::from(remaining));
    }
    if let Some(d) = duration {
        report.insert("durationMs".into(), Value::from(d));
    }
    if !next.is_empty() {
        report.insert("next".into(), Value::Array(next));
    }
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::String("report".into()));
    meta.insert("report".into(), Value::Object(report));
    Some((a, meta))
}

/// `message.report`(C3b-2c-3) — TS 와 같이 채널 가시성 → 보고 meta + 모델 신고 → `postMessage`(작성자가 담당인 안 닫힌 위임 항목을
/// 같은 tx 에서 닫는다 — C3b-2c-2 코어) → 커밋 뒤 예약 접기 → `postedResult`(+ `foldedWakes`).
pub async fn answer_report(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    let (a, mut meta) = parse_report(args)?;
    // 「확인하지 못한 것」·「원인과 과정」·소식 번호 — 스위치가 꺼져 있으면 읽지 않는다([`crate::core::report_fields`]).
    let fields = match crate::core::report_fields::read(args) {
        Ok(f) => f,
        Err(refused) => return Some(refused),
    };
    fields.put_meta(&mut meta);
    let told = fields.told(&me.id);
    // EC7 — 「결정 없음」 처분 id(칸 검증은 `route` 가 글 앞에서 했다).
    super::disposal::put_meta(&mut meta, &super::disposal::parse(args).unwrap_or_default());
    let thread = a.post.thread_root.clone().filter(|_| me.kind == "agent");
    let step = args.get("planStepId").and_then(Value::as_str);
    // TC8 — 「남은 것」은 그 단계의 인계 칸으로 간다(남은 것이 없으면 있던 인계를 그대로 둔다).
    let handoff = meta
        .get("report")
        .and_then(|r| r.get("remaining"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .and_then(|r| crate::core::plan_graph::handoff_from_remaining(&r));
    // EC4 — 단계 결과 칸: `result` 가 있으면 그것, 비면 본문 첫 줄(160자).
    let result = crate::core::plan_graph::result_from_report(
        args.get("result").and_then(Value::as_str),
        args.get("body").and_then(Value::as_str).unwrap_or(""),
    );
    if step.is_some() {
        // TS 순서: 채널 가시성 → `planStepId` 인데 스레드 없음 `bad_request`.
        if a.post.thread_root.is_none() {
            return match channel_visible(&st.read, &me.id, &a.channel).await {
                Ok(true) => Some(err(
                    "bad_request",
                    "planStepId 는 threadRootId 와 함께 준다(그 스레드의 계획 단계)",
                )),
                Ok(false) => Some(err("forbidden", "not a member of this dm channel")),
                Err(_) => None,
            };
        }
        // 계획 쓰기 권한이 모자란 풀이면 지금처럼 TS(`message.ask` 의 `planStepId` 와 같은 관문).
        if !super::message_ask::plan_step_ready(st).await? {
            return None;
        }
    }
    let resp = post_with(
        st,
        me,
        a,
        meta,
        Kind::User,
        true,
        true,
        cause,
        turn,
        operator,
        None,
        &[],
        step.map(|s| PlanHook::Complete(s, handoff.as_deref(), result.as_deref())),
        None,
        told.as_ref().map(|h| h as &dyn msg_post::BeforeCommit),
    )
    .await?;
    // N9c — 보고는 받되, 목적 아래 열린 것(넘긴 일·내가 관리자인 계획의 안 끝난 단계)이 남았으면 뿌리가 닫히지 않고 기다린다는 것을
    // 알린다. `planStepId` 로 이번에 끝낸 단계는 글이 선 뒤에 읽으므로 빠진다. 읽기가 실패하면 알림 없이 그대로 돌려준다.
    let Some(thread) = thread else {
        return Some(resp);
    };
    let hint = super::objective::open_under(&st.read, &thread, &me.id)
        .await
        .ok()
        .and_then(super::objective::report_hint);
    Some(match hint {
        Some(h) => super::objective::with_hint(resp, &h),
        None => resp,
    })
}

/// 글이 선 뒤 계획판을 고치는 갈래(TS `threadPlanHooks.ts`).
#[derive(Clone, Copy)]
pub(super) enum PlanHook<'a> {
    /// `message.ask` 의 `planStepId` — 그 단계에 카드를 잇는다.
    LinkCard(&'a str),
    /// `message.report` 의 `planStepId` — 그 단계를 done 으로. 둘째 칸은 「남은 것」으로 지은 인계 글(TC8).
    /// 셋째 칸은 단계 결과 글(EC4).
    Complete(&'a str, Option<&'a str>, Option<&'a str>),
}

#[allow(clippy::too_many_arguments)]
async fn post(
    st: &PostState,
    me: &Account,
    a: Args,
    meta: Map<String, Value>,
    kind: Kind,
    closes_delegation: bool,
    fold: bool,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    artifact: Option<&super::artifact_write::NewArtifact>,
) -> Option<String> {
    post_with(
        st,
        me,
        a,
        meta,
        kind,
        closes_delegation,
        fold,
        cause,
        turn,
        operator,
        artifact,
        &[],
        None,
        None,
        None,
    )
    .await
}

/// [`post`] 에 `message.ask` 의 대신하기(`supersedes`)를 더한 것 — 새 카드가 선 **뒤**(커밋 뒤, 재생이 아닐 때) TS `supersedeAsk` 처럼
/// 옛 카드를 하나씩 닫는다([`super::message_ask::supersede_ask`]).
#[allow(clippy::too_many_arguments)]
async fn post_with(
    st: &PostState,
    me: &Account,
    a: Args,
    meta: Map<String, Value>,
    kind: Kind,
    closes_delegation: bool,
    fold: bool,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    artifact: Option<&super::artifact_write::NewArtifact>,
    supersedes: &[&str],
    plan_hook: Option<PlanHook<'_>>,
    push_to: Option<&str>,
    before_commit: Option<&dyn msg_post::BeforeCommit>,
) -> Option<String> {
    post_full(
        st,
        me,
        a,
        meta,
        kind,
        closes_delegation,
        fold,
        cause,
        turn,
        operator,
        artifact,
        supersedes,
        plan_hook,
        push_to,
        before_commit,
        None,
        None,
        None,
    )
    .await
}

/// [`post_with`] 에 C1 `agent.call` 의 대상(`call`)을 더한 것 — 있으면 결과에 `called`·`notCalled` 를 싣는다.
#[allow(clippy::too_many_arguments)]
async fn post_full(
    st: &PostState,
    me: &Account,
    a: Args,
    mut meta: Map<String, Value>,
    kind: Kind,
    closes_delegation: bool,
    fold: bool,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    artifact: Option<&super::artifact_write::NewArtifact>,
    supersedes: &[&str],
    plan_hook: Option<PlanHook<'_>>,
    push_to: Option<&str>,
    before_commit: Option<&dyn msg_post::BeforeCommit>,
    call: Option<&CallTargets>,
    oblige: Option<&CallOblige<'_>>,
    failed: Option<FailedBy<'_>>,
) -> Option<String> {
    // TS `if (mirrorOf) await syncAskMirrors(pool, mirrorOf)` — 검사와 발행 사이에 원본이 정해졌으면 새 거울을 곧바로 닫는다.
    let mirror_root = meta
        .get("ask")
        .and_then(|x| x.get("mirrorOf"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    match channel_visible(&st.read, &me.id, &a.channel).await {
        Ok(true) => {}
        Ok(false) => return Some(err("forbidden", "not a member of this dm channel")),
        Err(_) => return None,
    }
    // TS `message.notice` 는 모델 신고를 싣지 않는다(meta 는 `i18n` 하나).
    if kind != Kind::Notice {
        cause_link::reported_model_meta(
            &st.read,
            &me.id,
            a.model.as_deref(),
            a.post.thread_root.as_deref(),
            &mut meta,
        )
        .await
        .ok()?;
    }
    // s307 ② — 오퍼레이터를 거친 턴의 글이면 그 턴이 실제 쓴 자격 줄 id 를 싣는다(서버가 임대에서 읽는다).
    if operator && me.kind == "agent" && kind != Kind::Notice {
        turn_credential_meta(&st.write, &me.id, a.post.thread_root.as_deref(), &mut meta).await;
    }
    let is_dm = msg_post::channel_is_dm(&st.read, &a.channel).await.ok()?;
    let audience = audience_for(&st.read, &a.channel).await.ok()?.to_json();
    let origin = Origin {
        wake_origin: None,
        human_session: false,
        calls_as: None,
        lane_cause: None,
        ui: a.ui.clone(),
        plan_auto_stamp: None,
        defer_inbox_events: false,
        // 대신하기 카드(P6-4b) — 스레드에 옛 카드가 열려 있으니 [`msg_post::post_in_tx`] 의 카드 답 갈래(`TS_THREAD_SQL`)가 TS 로 넘긴다.
        // 그러나 TS `closeAsksByReply` 는 REST 라우트의 사람 글에서만 불리고(MCP `message.ask` 는 닿지 않는다), 에이전트 글은 Rust 도
        // 카드를 닫지 않는다 — 그래서 에이전트의 대신하기 카드만 그 갈래를 끈다(사람 작성자는 지금처럼 TS).
        chat_ask_rust: !supersedes.is_empty() && me.kind == "agent",
        close_asks_after_commit: false,
        chain_cause: cause.filter(|_| operator),
        turn_id: turn.filter(|_| operator),
        meta,
        server_notice: kind == Kind::Notice,
        closes_delegation,
        // s333 — `message.report` 의 `planStepId`(확인을 지난 것): 그 단계에 걸린 의무만 닫는다.
        result_step: match plan_hook {
            Some(PlanHook::Complete(step, _, _)) => Some(step),
            _ => None,
        },
        // s362 — 러너가 올리는 실패 글의 `mentionId`(오퍼레이터를 거친 요청만). 닫을 의무를 고를 때 막는 쪽으로만 쓴다.
        duty_cause: failed.map(|f| f.mention).filter(|_| operator),
        // 원인 헤더도 턴 표지도 없는 글(러너가 스스로 올린 실패)만 — 헤더가 있으면 그것이 원인이고 인자로 채우지 않는다.
        failed_turn: failed
            .filter(|f| operator && cause.is_none() && turn.is_none() && !f.canceled)
            .map(|f| f.mention),
        call_obligation: oblige.map(|o| delegate_write::CallObligation {
            targets: o.targets,
            unreachable: o.unreachable,
            close_on: o.close_on,
            plan_step: o.plan_step,
            plan_doc: o.plan_doc,
            expect_omitted: o.expect_omitted,
            paths: o.paths,
            report_to: o.report_to.clone(),
        }),
        // C2 — `agent.call` 이 `to` 로 지은 머리 멘션은 도구가 만든 호출이다.
        tool_call: call.is_some(),
        // 의무 없는 부름(`expect: "none"`)만 — 의무 있는 부름은 담당의 하위 일이 따로 선다.
        told: match (call, oblige) {
            (Some(c), None) => &c.named,
            _ => &[],
        },
        delegation: None,
        system: kind == Kind::Notice,
        progress: kind == Kind::Progress,
        wake: false,
        no_mentions: false,
        before_commit: artifact
            .map(|h| h as &dyn msg_post::BeforeCommit)
            .or(before_commit),
        service_call: false,
    };
    let out = msg_post::post_in_tx(
        st,
        &a.channel,
        &me.id,
        me.kind == "agent",
        &a.post,
        None,
        &audience,
        is_dm,
        &origin,
    )
    .await
    .ok()?;
    match out {
        Outcome::ToTs | Outcome::Replayed(_) => None,
        // TS `failure === 'rejected'` — `{ error: { code, message } }`.
        Outcome::Rejected(r) => Some(err(&r.code, &r.message)),
        Outcome::BadThread => Some(err("bad_thread", BAD_THREAD)),
        Outcome::BadAttachment => Some(err(
            "bad_attachment",
            "attachments must be your own, unused uploads",
        )),
        // 에이전트 글은 새 위임을 만들지 않는다(`mandate` 는 사람 글만) — 감사 줄이 없다.
        Outcome::Posted {
            row,
            notified,
            missed_handles,
            delegation_id,
            ..
        } => {
            let new_id = serde_json::from_str::<Value>(&row)
                .ok()
                .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_owned));
            let mut plan_extra = String::new();
            if let Some(new_id) = new_id.clone() {
                if let Some(root) = &mirror_root {
                    let r: Result<(), sqlx::Error> = async {
                        let mut conn = st.write.acquire().await?;
                        crate::core::ask_sync::sync_ask_mirrors(
                            &mut conn,
                            "message.ask mirrorOf",
                            root,
                        )
                        .await
                    }
                    .await;
                    if let Err(e) = r {
                        eprintln!("message.ask: mirror sync for {root} failed: {e}");
                    }
                }
                for old in supersedes {
                    super::message_ask::supersede_ask(&st.write, old, &new_id, &me.id).await;
                }
                // TS: 이름으로 정한 받는 사람이 이 글로 inbox 를 받지 않았으면 `enqueueAskPush`(에이전트면 문장이 아무것도 넣지 않는다).
                if let Some(to) = push_to.filter(|t| !notified.iter().any(|n| n == t))
                    && let Err(e) =
                        sqlx::query(crate::core::permission_card::enqueue_ask_push_sql())
                            .bind(to)
                            .bind(&new_id)
                            .execute(&st.write)
                            .await
                {
                    eprintln!("message.ask: ask push for {new_id} failed: {e}");
                }
            }
            // TS `message.report` — 보고가 선 **뒤**(커밋 뒤) 따로 예약을 접는다. 접기가 막혀도 보고는 되돌리지 않는다(TS `.catch(() => [])`).
            let extra = match (fold, a.post.thread_root.as_deref()) {
                (true, Some(root)) => {
                    let folded = fold_wakes_on_report(&st.write, &me.id, root, origin.turn_id)
                        .await
                        .unwrap_or_default();
                    let folded =
                        crate::core::principal_read::hide_wakes(&st.read, &me.id, cause, folded)
                            .await;
                    if folded.is_empty() {
                        String::new()
                    } else {
                        format!(",\"foldedWakes\":[{}]", folded.join(","))
                    }
                }
                _ => match artifact.and_then(|h| h.published()) {
                    // TS `postedResult(message, notified, { artifact: published })`.
                    Some((id, version)) => format!(
                        ",\"artifact\":{{\"artifactId\":{},\"version\":{version}}}",
                        Value::from(id)
                    ),
                    None => String::new(),
                },
            };
            // 계획 단계 갱신은 보고·예약 접기 **뒤**(TS 순서). 답 칸 순서도 TS `{ plan, ...foldedExtra }` 대로 plan 이 먼저다.
            // 재생이 아닐 때만(재생은 TS 가 답한다).
            if let (Some(hook), Some(root), Some(new_id)) =
                (plan_hook, a.post.thread_root.as_deref(), new_id.as_deref())
            {
                let r = match hook {
                    // TS `linkPlanCard`(`message.ask` 의 `planStepId`).
                    PlanHook::LinkCard(step) => {
                        super::plan_write::link_plan_card(
                            &st.write, &me.id, root, &a.channel, step, new_id,
                        )
                        .await
                    }
                    // TS `completePlanStep`(`message.report` 의 `planStepId`).
                    PlanHook::Complete(step, handoff, result) => {
                        // 누구의 일인지 못 읽으면 인계 칸은 두고 단계만 끝낸다.
                        use crate::core::turn_principal::{Side, side, unmarked_open};
                        let (plan_side, handoff) = match side(&st.read, &me.id, cause).await {
                            Ok(s) => (s, handoff),
                            Err(_) => (Side::Others(Vec::new()), None),
                        };
                        let unmarked = unmarked_open(&st.read, &me.id, root, &plan_side)
                            .await
                            .unwrap_or(false);
                        super::plan_write::complete_plan_step(
                            &st.write,
                            &me.id,
                            root,
                            &a.channel,
                            step,
                            handoff.map(str::to_owned),
                            result.map(str::to_owned),
                            &plan_side,
                            unmarked,
                        )
                        .await
                    }
                };
                match r {
                    Ok(plan) => plan_extra = format!(",\"plan\":{plan}"),
                    // 다름(기록): TS 는 이 DB 오류를 도구 오류로 던진다. Rust 는 글이 이미 섰으므로 기록만 하고 `plan` 칸 없이 답한다.
                    Err(e) => eprintln!("mcp: plan hook failed: {e}"),
                }
            }
            // C1 `agent.call` — 부른 대상·못 부른 대상. 게이트가 막은 대상은 글의 `meta.mentionDenied` 에서 읽는다(판정을 다시 하지 않는다).
            let mut call_extra = call.map(|c| c.result_extra(&row)).unwrap_or_default();
            // U1 — 의무 있는 부름: 의무 id 를 싣고(기한 `deadlineAt` 은 N9f 에서 걷었다), 계획판 칸이 있으면 부모 계획의 그룹을 잇는다(위임은 이미 섰다 — 막혀도 되돌리지 않는다).
            if let (Some(o), Some(d)) = (oblige, &delegation_id) {
                call_extra.push_str(&format!(
                    ",\"delegationId\":{},\"expect\":{}",
                    Value::from(d.as_str()),
                    Value::from(o.close_on.as_str())
                ));
                if let (Some((parent, group)), Some(root)) = (o.plan, a.post.thread_root.as_deref())
                {
                    match super::plan_write::link_plan_group(
                        &st.read, &st.write, &me.id, parent, group, root,
                    )
                    .await
                    {
                        Ok(plan) => plan_extra = format!(",\"plan\":{plan}"),
                        Err(e) => eprintln!("agent.call: plan link {group} failed: {e}"),
                    }
                }
                // HD4′ — 의무가 걸린 단계가 `pending` 이면 `active` 로(표시용, 스위치가 켜졌을 때만). 위임은 이미 섰다.
                if super::plan_write::call_active_on()
                    && let Some(root) = a.post.thread_root.as_deref()
                    && let Some((step, rev)) =
                        activate_called_step(st, &me.id, root, &a.channel, d).await
                {
                    call_extra.push_str(&format!(
                        ",\"planStepActivated\":{{\"id\":{},\"rev\":{rev}}}",
                        Value::from(step)
                    ));
                }
            }
            posted_result_with(
                &row,
                &notified,
                &format!("{plan_extra}{extra}{call_extra}"),
                &missed_handles,
            )
        }
    }
}

/// HD4′ — 방금 선 의무 `delegation` 에 걸린 계획 단계를 읽어 `pending` 이면 `active` 로 바꾼다. 바뀌었으면 (단계 id, 새 판 번호).
/// 단계가 안 걸렸거나, 계획 쓰기 권한이 모자라거나, DB 오류면 `None`(기록만 — 위임은 이미 섰다).
pub async fn activate_called_step(
    st: &crate::core::msg_post::PostState,
    me: &str,
    root: &str,
    channel: &str,
    delegation: &str,
) -> Option<(String, i64)> {
    use super::plan_write::{PLAN_WRITE_PRIVILEGES, PLAN_WRITE_SEQUENCE_PRIVILEGES};
    let step: Option<String> =
        match sqlx::query_scalar("select plan_step_id from team_delegation where id = $1::uuid")
            .bind(delegation)
            .fetch_optional(&st.read)
            .await
        {
            Ok(v) => v.flatten(),
            Err(e) => {
                eprintln!("agent.call: plan step read failed: {e}");
                return None;
            }
        };
    let step = step?;
    let missing = crate::write::missing_in(
        &st.write,
        PLAN_WRITE_PRIVILEGES,
        PLAN_WRITE_SEQUENCE_PRIVILEGES,
    )
    .await
    .ok()?;
    if !missing.is_empty() {
        return None;
    }
    match super::plan_write::activate_plan_step(&st.write, me, root, channel, &step).await {
        Ok(rev) => rev.map(|r| (step, r)),
        Err(e) => {
            eprintln!("agent.call: plan step {step} activate failed: {e}");
            None
        }
    }
}

/// C1 `agent.call` 의 대상 — `to` 인자에서 풀어낸 에이전트와, 풀지 못한 이름.
#[derive(Debug, Default, PartialEq, Eq)]
struct CallTargets {
    /// (계정 id, handle) — `to` 순서, 겹침 없음.
    agents: Vec<(String, String)>,
    /// `agents` 가운데 `to` 가 handle·id 로 바로 가리킨 계정 id — 팀으로만 들어온 팀원은 없다.
    named: Vec<String>,
    /// (적힌 글자, 이유) — `unknown`·`not_agent`·`self`·`gate_denied`(팀의 호출 범위)·`empty_team`·`disabled`(펼친 팀의 꺼진 팀원).
    not_called: Vec<(String, &'static str)>,
    /// T2 — `to` 에 적힌 팀을 펼친 것 `(팀 id, 팀 이름, 펼친 팀원 handle)`. 팀원은 `agents` 에 들어가 **각자** 호출 게이트를 지난다.
    teams: Vec<(String, String, Vec<String>)>,
}

/// T2 — `to` 의 비교 글자([`call_key`]) → 팀으로 푼 결과.
type CallTeams = std::collections::HashMap<String, crate::core::mention_calls::TeamCall>;

impl CallTargets {
    /// `to` 를 계정 행(`(id, handle, kind)`)으로 가른다. `@` 머리는 떼고 handle 은 소문자로 본다.
    ///
    /// T2: 계정으로 풀리지 않은 칸이 `teams` 에 있으면 팀이다 — 팀의 호출 범위가 막으면 `gate_denied`, 아니면 팀원(나는 뺀다)을 `agents` 에
    /// 더한다. 팀원은 `to` 에 handle 로 적은 것과 **같은 자리**에 서므로 뒤의 판정(접속·호출 게이트·principal)이 한 줄도 다르지 않다.
    fn split(
        to: &[String],
        rows: &[(String, String, String)],
        me: &str,
        teams: &CallTeams,
    ) -> Self {
        use crate::core::mention_calls::TeamCall;
        let mut out = Self::default();
        for raw in to {
            let key = call_key(raw);
            let hit = rows
                .iter()
                .find(|(id, handle, _)| *id == key || handle.eq_ignore_ascii_case(&key));
            match hit {
                None => match teams.get(&key) {
                    None => out.not_called.push((raw.clone(), "unknown")),
                    Some(TeamCall::Denied(_)) => out.not_called.push((raw.clone(), "gate_denied")),
                    Some(TeamCall::Members {
                        team_id,
                        name,
                        members,
                        skipped,
                    }) => {
                        // 펼칠 때 빠진 팀원(사람·꺼진 에이전트)도 이유와 함께 싣는다 — 말없이 빠지지 않는다.
                        for (handle, why) in skipped {
                            if !out.not_called.iter().any(|(h, w)| h == handle && w == why) {
                                out.not_called.push((handle.clone(), why));
                            }
                        }
                        let others: Vec<&(String, String)> =
                            members.iter().filter(|(id, _)| id != me).collect();
                        if others.is_empty() {
                            out.not_called.push((raw.clone(), "empty_team"));
                            continue;
                        }
                        if !out.teams.iter().any(|(t, _, _)| t == team_id) {
                            out.teams.push((
                                team_id.clone(),
                                name.clone(),
                                others.iter().map(|(_, h)| h.clone()).collect(),
                            ));
                        }
                        for (id, handle) in others {
                            if !out.agents.iter().any(|(i, _)| i == id) {
                                out.agents.push((id.clone(), handle.clone()));
                            }
                        }
                    }
                },
                Some((_, _, kind)) if kind != "agent" => {
                    out.not_called.push((raw.clone(), "not_agent"))
                }
                Some((id, _, _)) if id == me => out.not_called.push((raw.clone(), "self")),
                Some((id, handle, _)) => {
                    if !out.named.contains(id) {
                        out.named.push(id.clone());
                    }
                    if !out.agents.iter().any(|(i, _)| i == id) {
                        out.agents.push((id.clone(), handle.clone()));
                    }
                }
            }
        }
        out
    }

    /// 본문 머리 런에 이미 적힌 대상은 빼고 나머지를 머리 멘션으로 앞세운다 — 옛 경로가 그대로 판정·저장한다.
    fn head_body(&self, body: &str) -> String {
        use crate::core::mention_parse::{head_mention_run_end, mentioned_handles, mentioned_ids};
        let head = &body[..head_mention_run_end(body)];
        let (handles, ids) = (mentioned_handles(head), mentioned_ids(head));
        let mut out = String::new();
        for (id, handle) in &self.agents {
            if handles.iter().any(|h| h.eq_ignore_ascii_case(handle)) || ids.contains(id) {
                continue;
            }
            out.push('@');
            out.push_str(handle);
            out.push(' ');
        }
        out.push_str(body);
        out
    }

    /// 결과에 잇는 `,"called":[…],"notCalled":[…]` — `row` 는 선 글(JSON).
    fn result_extra(&self, row: &str) -> String {
        let denied: Vec<String> = serde_json::from_str::<Value>(row)
            .ok()
            .and_then(|v| v.pointer("/meta/mentionDenied").cloned())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|h| h.as_str().map(str::to_ascii_lowercase))
            .collect();
        let mut called: Vec<&str> = Vec::new();
        let mut not_called: Vec<Value> = Vec::new();
        let entry = |handle: &str, reason: &str| {
            let mut o = Map::new();
            o.insert("handle".into(), Value::from(handle));
            o.insert("reason".into(), Value::from(reason));
            Value::Object(o)
        };
        for (id, handle) in &self.agents {
            if denied.contains(&handle.to_ascii_lowercase()) {
                not_called.push(entry(handle, "gate_denied"));
            } else {
                called.push(id);
            }
        }
        for (raw, reason) in &self.not_called {
            not_called.push(entry(raw, reason));
        }
        // T2 — 팀을 펼쳤을 때만 싣는다(팀 없는 부름의 결과 꼴은 그대로다). 누가 깨었는지는 `called`·`notCalled` 가 정본이다.
        let teams = if self.teams.is_empty() {
            String::new()
        } else {
            let list: Vec<Value> = self
                .teams
                .iter()
                .map(|(id, name, members)| {
                    let mut o = Map::new();
                    o.insert("teamId".into(), Value::from(id.as_str()));
                    o.insert("team".into(), Value::from(name.as_str()));
                    o.insert("members".into(), Value::from(members.clone()));
                    Value::Object(o)
                })
                .collect();
            format!(",\"teams\":{}", Value::from(list))
        };
        format!(
            ",\"called\":{},\"notCalled\":{}{teams}",
            Value::from(called),
            Value::from(not_called)
        )
    }
}

/// `to` 한 칸의 비교 글자 — `@` 머리를 떼고 소문자로.
fn call_key(raw: &str) -> String {
    raw.trim().trim_start_matches('@').to_ascii_lowercase()
}

/// `agent.call` 의 `expect` — 이 부름이 무엇으로 끝나는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// 알리기 — 의무 없음. 적어야만 고른다(`expect: "none"`).
    None,
    /// 담당의 `message.report`·`message.fail`·중단·위임자의 닫기로 닫히는 의무(시간으로 닫는 자동 닫힘은 없다). `expect` 를 비우면 이것이다.
    Report,
    /// 담당의 첫 답글로 닫히는 의무(묻기).
    Reply,
}

/// 의무 있는 부름을 글 쓰기에 넘기는 묶음.
struct CallOblige<'a> {
    targets: &'a [(String, String)],
    unreachable: &'a [String],
    close_on: delegate_write::CloseOn,
    /// (부모 계획 스레드, 그룹 id).
    plan: Option<(&'a str, &'a str)>,
    /// `planStepId` — 이 스레드 계획에 있는 단계(확인을 지난 것).
    plan_step: Option<&'a str>,
    /// 이 스레드의 계획 문서 — 없으면 단계를 잇지 않는다.
    plan_doc: Option<&'a Value>,
    /// `expect` 를 비워 기본값으로 선 의무인가 — 측정에만 쓴다.
    expect_omitted: bool,
    /// `paths` — 정규화를 지난 경로. 안 적었으면 빈 목록.
    paths: &'a [String],
    /// `reportTo` — 검사를 지난 (채널, 스레드 머리). 앵커와 같으면 이미 뺐다.
    report_to: Option<(String, String)>,
}

/// 보고처가 그 채널의 스레드 머리인가 — `turn.wake` 의 `wake_report_head` 와 같은 문장.
const REPORT_HEAD_SQL: &str = "select 1 from message where id = $1::uuid and channel_id = $2::uuid \
       and thread_root_id is null and deleted_at is null";

/// zod 가 받는 `agent.call` 인자.
struct CallArgs {
    post: Args,
    to: Vec<String>,
    expect: Expect,
    /// `expect` 칸이 없었다 — 기본값([`Expect::Report`])으로 읽었다.
    expect_omitted: bool,
    deadline_sec: Option<i64>,
    plan_root: Option<String>,
    plan_group: Option<String>,
    plan_step: Option<String>,
    /// `paths` — 받은 그대로(정규화 앞). 칸이 없거나 빈 배열이면 빈 목록.
    paths: Vec<String>,
    /// `reportTo` — (채널, 스레드 머리) 꼴만 본 것. 볼 수 있는지·스레드 머리인지는 [`answer_call`] 이 본다.
    report_to: Option<(String, String)>,
}

/// zod 가 받는 `agent.call` 인자. 틀린 꼴은 `None`.
fn parse_call(args: &Value) -> Option<CallArgs> {
    let Value::Object(o) = args else { return None };
    let Value::Array(list) = o.get("to")? else {
        return None;
    };
    // `to` 의 개수 상한은 없다(소유자 결정 2026-12-13 — 단순 숫자 상한 삭제). 비면 거절.
    if list.is_empty() {
        return None;
    }
    let mut to = Vec::with_capacity(list.len());
    for x in list {
        let s = x.as_str()?;
        let n = s.encode_utf16().count();
        if n == 0 || n > 64 || call_key(s).is_empty() {
            return None;
        }
        to.push(s.to_owned());
    }
    // U3 — 비우면 일 넘기기(`report`)다. 알리기는 `none` 을 적어야 한다.
    let (expect, expect_omitted) = match o.get("expect") {
        None => (Expect::Report, true),
        Some(v) => (
            match v.as_str()? {
                "none" => Expect::None,
                "report" => Expect::Report,
                "reply" => Expect::Reply,
                _ => return None,
            },
            false,
        ),
    };
    let deadline_sec = match o.get("deadlineSec") {
        None => None,
        Some(d @ Value::Number(_)) => Some(super::tools::js_int(d).filter(|d| {
            (super::delegate_gate::DEADLINE_MIN..=super::delegate_gate::DEADLINE_MAX).contains(d)
        })?),
        Some(_) => return None,
    };
    let plan_root = match o.get("planRootId") {
        None => None,
        Some(v) => Some(v.as_str().filter(|s| is_uuid(s))?.to_owned()),
    };
    let plan_group = match o.get("planGroupId") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|s| super::delegate_gate::plan_group_ok(s))?
                .to_owned(),
        ),
    };
    let plan_step = match o.get("planStepId") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|_| super::message_ask::plan_step_ok(v))?
                .to_owned(),
        ),
    };
    // F1e-1 — 꼴(배열·개수·길이)만 여기서 본다. 글자·마디 규칙은 [`delegation_paths::normalize`] 가 거절 글과 함께 본다.
    let paths = match o.get("paths") {
        None => Vec::new(),
        Some(Value::Array(list)) if list.len() <= delegation_paths::MAX_PATHS => {
            let mut out = Vec::with_capacity(list.len());
            for x in list {
                let s = x.as_str()?;
                let n = s.encode_utf16().count();
                if n == 0 || n > delegation_paths::MAX_PATH_CHARS {
                    return None;
                }
                out.push(s.to_owned());
            }
            out
        }
        Some(_) => return None,
    };
    // P1 — `turn.wake` 의 `reportTo` 와 같은 꼴: 두 칸 다 uuid, 다른 키 없음.
    let report_to = match o.get("reportTo") {
        None => None,
        Some(Value::Object(r)) if r.len() == 2 => Some((
            r.get("channelId")?
                .as_str()
                .filter(|s| is_uuid(s))?
                .to_owned(),
            r.get("threadRootId")?
                .as_str()
                .filter(|s| is_uuid(s))?
                .to_owned(),
        )),
        Some(_) => return None,
    };
    // 글 칸은 `message.post` 와 같은 규칙으로 읽되, 이 도구에 없는 키(첨부·채널 올리기)는 버린다.
    let mut post = Map::new();
    for k in ["channelId", "threadRootId", "body", "model"] {
        if let Some(v) = o.get(k) {
            post.insert(k.into(), v.clone());
        }
    }
    Some(CallArgs {
        post: parse(&Value::Object(post))?,
        to,
        expect,
        expect_omitted,
        deadline_sec,
        plan_root,
        plan_group,
        plan_step,
        paths,
        report_to,
    })
}

/// 의무 없는 부름(`expect: "none"`)에 실을 수 없는 칸.
const CALL_NEEDS_EXPECT_MSG: &str =
    "deadlineSec·planRootId·planGroupId·planStepId 는 expect 가 report 나 reply 일 때만 준다";
/// `paths` 는 의무 있는 부름에만 적는다 — 알리기에는 순서를 볼 일이 없다.
const CALL_PATHS_NEEDS_EXPECT_MSG: &str = "paths 는 expect 가 report 나 reply 일 때만 준다";
/// 자기 조각에는 경로를 적지 않는다 — 같은 에이전트의 같은 스레드는 원래 턴 하나라 순서를 따로 볼 것이 없다.
const CALL_PATHS_SELF_MSG: &str =
    "paths 는 남에게 넘기는 일에만 준다 — to 가 나 하나뿐인 부름에서는 뺀다";
/// 위임 행에 경로 칸이 아직 없는 서버.
const CALL_PATHS_UNAVAILABLE_MSG: &str =
    "이 서버는 아직 paths 를 받지 못한다 — paths 를 빼고 다시 부른다";
/// `reportTo` 는 결말이 돌아오는 부름에만 — 알리기에는 돌려줄 결과가 없다.
const CALL_REPORT_TO_NEEDS_EXPECT_MSG: &str = "reportTo 는 expect 가 report 나 reply 일 때만 준다";
/// 자기 조각의 결과는 내 스레드로 모인다 — 보고처를 따로 두지 않는다.
const CALL_REPORT_TO_SELF_MSG: &str =
    "reportTo 는 남에게 넘기는 일에만 준다 — to 가 나 하나뿐인 부름에서는 뺀다";
/// 위임 행에 보고처 칸이 아직 없는 서버.
const CALL_REPORT_TO_UNAVAILABLE_MSG: &str =
    "이 서버는 아직 reportTo 를 받지 못한다 — reportTo 를 빼고 다시 부른다";
/// 보고처가 스레드 머리가 아니다.
const CALL_REPORT_TO_HEAD_MSG: &str =
    "reportTo.threadRootId 는 그 채널의 최상위 글(스레드 머리) id 여야 한다";
/// `planStepId` 인데 그 스레드에 계획이 없다.
const CALL_STEP_NO_PLAN_MSG: &str = "planStepId 를 줬지만 이 스레드에 계획이 없다 — planStepId 를 빼거나 thread.plan 으로 먼저 세운다";
/// `planStepId` 가 그 스레드 계획에 없는 단계다.
const CALL_STEP_UNKNOWN_MSG: &str =
    "planStepId 가 이 스레드 계획에 없는 단계다 — thread.plan 으로 단계 id 를 확인한다";
/// 의무 있는 부름은 스레드 안에서만 선다 — 결말이 돌아올 자리가 그 스레드다.
const CALL_NEEDS_THREAD_MSG: &str = "expect 가 report 나 reply 면 threadRootId 를 준다";
/// `expect` 를 비운 부름은 일 넘기기(`report`)다 — 스레드 없이 비우면 의무 없는 글로 낮춰 세우지 않고 거절한다.
const CALL_DEFAULT_NEEDS_THREAD_MSG: &str = "expect 를 비우면 report 다 — threadRootId 를 주거나, 알리기만 할 것이면 expect: \"none\" 을 적는다";

/// C1 `agent.call` — 대상을 본문이 아니라 `to` 인자로 받아 부른다. 대상을 머리 멘션으로 앞세운 글을 `message.post` 와 **같은 경로**
/// ([`post_full`])로 세운다 — 호출 게이트·principal·감사·측정·inbox 가 머리 멘션과 한 줄도 다르지 않다.
///
/// U1: `expect` 가 `report`·`reply` 면 그 글이 위임 글(`meta.kind = 'delegation'`)이 되고, **같은 판정을 지난 대상에게만** 같은 tx 에서
/// 의무가 선다([`msg_post::Origin::call_obligation`]). 게이트를 따로 재지 않으므로 건너뛰는 길이 없다. `obligations` 는 의무 쓰기
/// 권한([`delegate_write::DELEGATE_WRITE_PRIVILEGES`])이 있는가.
#[allow(clippy::too_many_arguments)]
pub async fn answer_call(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
    obligations: bool,
) -> Option<String> {
    use crate::core::invoke_gate::{self, Ctx, Via};
    let CallArgs {
        post: mut a,
        to,
        expect,
        expect_omitted,
        deadline_sec,
        plan_root,
        plan_group,
        plan_step,
        paths: raw_paths,
        report_to: raw_report_to,
    } = parse_call(args)?;
    if me.kind != "agent" {
        return Some(err("agent_only", "agent.call is for agents"));
    }
    // F1e-1 — 경로는 아무것도 읽거나 쓰기 전에 정규화한다. 틀린 경로·받지 못하는 서버는 글을 세우지 않고 거절한다
    // (경로 없이 조용히 세우면 부른 쪽은 적힌 줄 안다).
    let paths = if raw_paths.is_empty() {
        Vec::new()
    } else {
        if expect == Expect::None {
            return Some(err("bad_request", CALL_PATHS_NEEDS_EXPECT_MSG));
        }
        match delegation_paths::normalize(&raw_paths) {
            Ok(_) if !delegation_paths::write_ready() => {
                return Some(err("paths_unavailable", CALL_PATHS_UNAVAILABLE_MSG));
            }
            Ok(p) => p,
            Err(e) => return Some(err("bad_paths", e.message())),
        }
    };
    let plan = match (expect, &plan_root, &plan_group) {
        (Expect::None, None, None) if deadline_sec.is_none() && plan_step.is_none() => None,
        (Expect::None, _, _) => return Some(err("bad_request", CALL_NEEDS_EXPECT_MSG)),
        (_, None, None) => None,
        (_, Some(r), Some(g)) => Some((r.as_str(), g.as_str())),
        _ => return Some(err("bad_request", super::delegate_gate::PLAN_PAIR_MSG)),
    };
    let root = a.post.thread_root.clone();
    if expect != Expect::None {
        let Some(root) = root.as_deref() else {
            let msg = if expect_omitted {
                CALL_DEFAULT_NEEDS_THREAD_MSG
            } else {
                CALL_NEEDS_THREAD_MSG
            };
            return Some(err("bad_request", msg));
        };
        if plan.is_some_and(|(r, _)| r.eq_ignore_ascii_case(root)) {
            return Some(err("self_link", super::delegate_gate::SELF_LINK_MSG));
        }
        // 의무 쓰기 권한이 없는 서버 — 의무 없는 글로 낮춰 세우지 않는다.
        if !obligations {
            return None;
        }
    }
    // 채널을 볼 수 있는가를 **무엇을 읽기 전에** 잰다 — 아래의 대상 풀기·접속 읽기·계획 읽기는 답의 거절 코드로 드러나므로, 이 판정이
    // 글을 세우는 길([`post_full`])에만 있으면 못 보는 채널에 대해서도 그 읽기의 결과가 나간다.
    match channel_visible(&st.read, &me.id, &a.channel).await {
        Ok(true) => {}
        Ok(false) => return Some(err("forbidden", "not a member of this dm channel")),
        Err(_) => return None,
    }
    // P1 보고처 — `turn.wake` 의 검사와 같다: 볼 수 있는 채널의 스레드 머리. 앵커와 같으면 싣지 않는다.
    let report_to = match raw_report_to {
        None => None,
        Some(_) if expect == Expect::None => {
            return Some(err("bad_request", CALL_REPORT_TO_NEEDS_EXPECT_MSG));
        }
        Some((_, rt)) if root.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&rt)) => None,
        Some(_) if !crate::core::call_report_to::write_ready() => {
            return Some(err("report_to_unavailable", CALL_REPORT_TO_UNAVAILABLE_MSG));
        }
        Some((rc, rt)) => {
            match channel_visible(&st.read, &me.id, &rc).await {
                Ok(true) => {}
                Ok(false) => {
                    return Some(err("forbidden", "reportTo: not a member of that channel"));
                }
                Err(_) => return None,
            }
            match sqlx::query(REPORT_HEAD_SQL)
                .bind(&rt)
                .bind(&rc)
                .fetch_optional(&st.read)
                .await
            {
                Ok(Some(_)) => Some((rc, rt)),
                Ok(None) => return Some(err("bad_report_to", CALL_REPORT_TO_HEAD_MSG)),
                Err(_) => return None,
            }
        }
    };
    let keys: Vec<String> = to.iter().map(|t| call_key(t)).collect();
    let (ids, handles): (Vec<String>, Vec<String>) = keys.into_iter().partition(|k| is_uuid(k));
    let mut conn = st.read.acquire().await.ok()?;
    let rows = crate::core::mention_calls::accounts_for_call(&mut conn, &handles, &ids)
        .await
        .ok()?;
    // T2 — 계정으로 풀리지 않은 칸은 팀으로 본다. 팀의 호출 범위만 여기서 재고, 팀원은 아래에서 `to` 에 handle 로 적은 것과 같은 길을 탄다.
    let mut teams = CallTeams::new();
    for raw in &to {
        let key = call_key(raw);
        if teams.contains_key(&key)
            || rows
                .iter()
                .any(|(id, handle, _)| *id == key || handle.eq_ignore_ascii_case(&key))
        {
            continue;
        }
        if let Some(t) =
            crate::core::mention_calls::team_for_call(&mut conn, &key, &me.id, &a.channel)
                .await
                .ok()?
        {
            teams.insert(key, t);
        }
    }
    let mut targets = CallTargets::split(&to, &rows, &me.id, &teams);
    // F1a 자기 쪼개기 — `to` 가 나 하나뿐인 `expect: "report"` 는 자기 조각 길([`super::delegate_gate`])로 간다(스위치·게이트·쓰기가 한 벌).
    if expect == Expect::Report
        && targets.agents.is_empty()
        && !targets.not_called.is_empty()
        && targets.not_called.iter().all(|(_, why)| *why == "self")
    {
        drop(conn);
        if !paths.is_empty() {
            return Some(err("bad_request", CALL_PATHS_SELF_MSG));
        }
        if report_to.is_some() {
            return Some(err("bad_request", CALL_REPORT_TO_SELF_MSG));
        }
        if args.get("devices").is_some()
            && crate::core::device_pick::mode(&me.id) == Some(crate::core::device_pick::Mode::On)
        {
            return Some(err(
                "bad_request",
                "devices is not accepted when you call yourself; use turn.wake with devices to move to another device",
            ));
        }
        let mut d = Map::new();
        for k in [
            "channelId",
            "threadRootId",
            "body",
            "model",
            "deadlineSec",
            "planRootId",
            "planGroupId",
        ] {
            if let Some(v) = args.get(k) {
                d.insert(k.into(), v.clone());
            }
        }
        d.insert("to".into(), Value::from(vec![me.handle.clone()]));
        return super::delegate_gate::answer(
            &st.read,
            Some(st),
            me,
            &Value::Object(d),
            cause,
            turn,
            operator,
        )
        .await;
    }
    let refuse = |code: &str, msg: String, handles: Vec<String>| {
        // 자기 조각의 `not_invokable` 과 같은 꼴 — `{ error: { code, message, handles } }`.
        super::respond::text_result(&format!(
            "{{\"error\":{{\"code\":{},\"message\":{},\"handles\":{}}}}}",
            Value::from(code),
            Value::from(msg),
            Value::from(handles)
        ))
    };
    // 팀을 펼친 뒤의 대상 수에도 상한이 없다 — 팀 전체를 한 번에 부를 수 있다.
    if targets.agents.is_empty() {
        let names: Vec<String> = targets.not_called.iter().map(|(h, _)| h.clone()).collect();
        // s362 ③ — 대상이 나 하나뿐이면 까닭을 말한다: 자기 조각은 `expect: "report"` 로만 선다(reply·none 은 자기에게 못 건다).
        let only_self = !targets.not_called.is_empty()
            && targets.not_called.iter().all(|(_, why)| *why == "self");
        let text = if only_self {
            format!(
                "cannot call: {} — that is yourself. To split your own work into a piece, call yourself with expect: \"report\"",
                names.join(", ")
            )
        } else {
            format!(
                "cannot call: {} — not an agent you can call",
                names.join(", ")
            )
        };
        return Some(refuse("not_callable", text, names));
    }
    // 의무는 접속한 담당에게만 선다 — 접속하지 않은 대상은 부르지 않고 `notCalled` 에 싣는다.
    let mut unreachable: Vec<String> = Vec::new();
    if expect != Expect::None {
        let all: Vec<String> = targets.agents.iter().map(|(id, _)| id.clone()).collect();
        let mut online: Vec<String> = sqlx::query_scalar(super::delegate_gate::ONLINE_SQL)
            .bind(&all)
            .fetch_all(&mut *conn)
            .await
            .ok()?;
        // 러너를 반납한 풀 에이전트는 접속 줄이 없어도 부를 수 있다(부름 → 깨움 → 러너 빌림). 못 읽으면 예전처럼 접속한 대상만 부른다.
        let offline = super::delegate_gate::offline_of(&all, &online);
        if !offline.is_empty() {
            // 쥔 읽기 연결을 놓고 읽는다 — 기기 셈은 다른 연결을 빌리므로, 쥔 채로 기다리면 읽기 연결이 묶이고 닿는 대상도 거절된다.
            drop(conn);
            let rows = super::delegate_gate::wake_devices(&st.read, &offline).await;
            conn = st.read.acquire().await.ok()?;
            let hub = crate::core::operator_hub::process_hub();
            online.extend(super::delegate_gate::pool_wakeable(hub.as_ref(), rows));
        }
        // 기기를 고른 부름은 그 기기가 꺼져 있어도 세운다 — 켜질 때까지 기다린다. 고를 수 있는지는 아래에서 본다.
        for (id, _) in &targets.agents {
            if !online.contains(id)
                && crate::core::device_wait::waits_for(
                    &st.write,
                    id,
                    root.as_deref(),
                    args.get("devices").is_some(),
                )
                .await
            {
                online.push(id.clone());
            }
        }
        let (on, off): (Vec<_>, Vec<_>) = std::mem::take(&mut targets.agents)
            .into_iter()
            .partition(|(id, _)| online.contains(id));
        targets.agents = on;
        for (_, handle) in off {
            unreachable.push(handle.clone());
            targets.not_called.push((handle, "unreachable"));
        }
        if targets.agents.is_empty() {
            return Some(refuse(
                "unreachable",
                format!(
                    "cannot call: {} — not connected, nothing was posted",
                    unreachable.join(", ")
                ),
                unreachable,
            ));
        }
    }
    // 의무가 걸릴 계획 단계 — 이 스레드의 계획 문서를 읽기로 한 번 본다. 인자(`planStepId`)가 있으면 그 계획에 있는 단계여야 하고
    // (없으면 아무것도 쓰지 않고 거절한다 — 틀린 단계에 잇지 않는다), 없으면 글 tx 가 담당으로 미루어 잡는다. 인자 없는 부름은
    // 계획을 못 읽어도 막지 않는다(단계만 비운다).
    let plan_doc: Option<Value> = match (expect, root.as_deref()) {
        (Expect::None, _) | (_, None) => None,
        (_, Some(r)) => {
            // 계획은 스레드 뿌리만으로 읽힌다 — 그 뿌리가 이 채널의 최상위 글인지 먼저 본다(글 tx 의 첫 줄과 같은 판정). 아니면 다른
            // 채널 스레드의 계획이 읽힌다.
            match msg_post::thread_root_in_channel(&mut conn, r, &a.channel).await {
                Ok(true) => {}
                Ok(false) => return Some(err("bad_thread", BAD_THREAD)),
                Err(_) => return None,
            }
            let read: Result<Option<Value>, _> =
                sqlx::query_scalar(crate::core::implicit_delegation::plan_doc_sql())
                    .bind(r)
                    .fetch_optional(&mut *conn)
                    .await;
            match (read, plan_step.as_deref()) {
                (Ok(doc), None) => doc,
                (Err(_), None) => None,
                (Err(_), Some(_)) => return None,
                (Ok(None), Some(_)) => {
                    return Some(err("no_plan", CALL_STEP_NO_PLAN_MSG));
                }
                (Ok(Some(doc)), Some(step)) => {
                    if !delegate_write::plan_has_step(&doc, step) {
                        return Some(err("unknown_item", CALL_STEP_UNKNOWN_MSG));
                    }
                    Some(doc)
                }
            }
        }
    };
    // 모두 막힐 부름은 글을 세우기 전에 거절한다 — 멘션과 같은 게이트를 읽기로 한 번 본다. 글을 세울 때 옛 경로가 다시 판정하므로
    // 이 앞 판정은 거절을 앞당길 뿐 누구도 더 열어 주지 않는다.
    let agent_ids: Vec<String> = targets.agents.iter().map(|(id, _)| id.clone()).collect();
    let facts = invoke_gate::invoke_facts_ordered(&mut conn, &agent_ids)
        .await
        .ok()?;
    let ctx = Ctx {
        caller_id: &me.id,
        channel_id: &a.channel,
        via: Via::Mention,
        reply_grant_thread_id: a.post.thread_root.as_deref(),
    };
    let mut any_open = false;
    for f in &facts {
        if invoke_gate::may_invoke(&mut conn, f, &ctx).await.ok()? {
            any_open = true;
            break;
        }
    }
    drop(conn);
    // 원인(principal)이 있는 턴은 옛 경로가 principal 로 열어 줄 수 있어 앞당겨 거절하지 않는다.
    if !any_open && cause.filter(|_| operator).is_none() {
        let names: Vec<String> = targets.agents.iter().map(|(_, h)| h.clone()).collect();
        return Some(refuse(
            "not_invokable",
            format!(
                "cannot call: {} — not an agent you may invoke",
                names.join(", ")
            ),
            names,
        ));
    }
    // 이 부름이 돌 기기([`crate::core::device_pick`]). 꺼져 있으면 모르는 키처럼 버린다.
    let mut picked: Option<(String, Vec<String>, String)> = None;
    if let [(target, _)] = targets.agents.as_slice()
        && crate::core::device_pick::mode(target) == Some(crate::core::device_pick::Mode::On)
    {
        use crate::core::device_pick::{self as dp, Refusal};
        let list = match dp::parse_list(args) {
            Ok(l) => l,
            Err(m) => return Some(err("bad_request", m)),
        };
        if let Some(list) = list {
            let no = |r: Refusal| Some(err(r.code(), r.message()));
            let Some(owner) =
                dp::owner_asked(&st.write, &me.id, cause.filter(|_| operator), target)
                    .await
                    .ok()?
            else {
                return no(Refusal::NotOwner);
            };
            match dp::check(&st.write, target, root.as_deref(), &list)
                .await
                .ok()?
            {
                Ok(d) => picked = Some((target.clone(), d, owner)),
                Err(r) => return no(r),
            }
        }
    } else if args.get("devices").is_some()
        && targets.agents.iter().any(|(t, _)| {
            crate::core::device_pick::mode(t) == Some(crate::core::device_pick::Mode::On)
        })
    {
        return Some(err(
            "bad_request",
            "devices needs exactly one agent in to; call them one by one",
        ));
    }
    let on_post = picked
        .as_ref()
        .map(|(agent, devices, owner)| crate::core::device_pick::OnPost {
            agent,
            devices,
            owner,
            by: &me.id,
            posted: Default::default(),
        });
    let body = targets.head_body(&a.post.body);
    if body.encode_utf16().count() > MAX_MESSAGE_BODY_CHARS {
        return Some(err(
            "body_too_long",
            "body with the called handles exceeds the message limit",
        ));
    }
    a.post.body = body;
    // 계획 잇기는 글 **뒤**라 되돌릴 수 없다 — 계획 쓰기 권한이 없으면 글을 쓰기 전에 물러난다.
    if plan.is_some() {
        use super::plan_write::{PLAN_WRITE_PRIVILEGES, PLAN_WRITE_SEQUENCE_PRIVILEGES};
        let missing = crate::write::missing_in(
            &st.write,
            PLAN_WRITE_PRIVILEGES,
            PLAN_WRITE_SEQUENCE_PRIVILEGES,
        )
        .await
        .ok()?;
        if !missing.is_empty() {
            return None;
        }
    }
    // 알리기(`expect: "none"`) 부름은 글 meta 에 표지를 남긴다 — 글 → 작업 라우팅([`crate::core::work_route`])이 이 글로 받은
    // 에이전트마다 뿌리 작업(목적)을 세우지 않게 한다. 세우면 목적 루프가 「끝났다」 선언 없이 끝난 알림 턴을 다시 부른다.
    let mut call_meta = Map::new();
    if expect == Expect::None {
        call_meta.insert(
            crate::core::work_route::CALL_EXPECT_META.to_owned(),
            Value::from(crate::core::work_route::CALL_EXPECT_NONE),
        );
    }
    let oblige = match expect {
        Expect::None => None,
        Expect::Report | Expect::Reply => Some(CallOblige {
            targets: &targets.agents,
            unreachable: &unreachable,
            close_on: if expect == Expect::Reply {
                delegate_write::CloseOn::Reply
            } else {
                delegate_write::CloseOn::Report
            },
            plan,
            plan_step: plan_step.as_deref(),
            plan_doc: plan_doc.as_ref(),
            expect_omitted,
            paths: &paths,
            report_to,
        }),
    };
    let out = post_full(
        st,
        me,
        a,
        call_meta,
        Kind::User,
        false,
        false,
        cause,
        turn,
        operator,
        None,
        &[],
        None,
        None,
        on_post.as_ref().map(|h| h as &dyn msg_post::BeforeCommit),
        Some(&targets),
        oblige.as_ref(),
        None,
    )
    .await;
    if let Some(h) = &on_post
        && let Some(message) = h.posted.get()
        && out.is_some()
    {
        crate::core::device_pick::audit_pick(
            &st.write,
            me,
            h.agent,
            h.owner,
            message,
            h.devices,
            "agent.call",
        )
        .await;
    }
    out
}

/// 골든 문장 — TS `FOLD_WAKES_ON_REPORT_SQL`·`STAMP_WAKE_CLOSED_SQL`.
pub(super) fn fold_sql() -> &'static (String, String) {
    static S: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        (frag("fold_wakes_on_report"), frag("stamp_wake_closed"))
    })
}

/// 접힌 예약 한 줄 — TS `closedWatchView` 의 키 순서(`id`·`reason`·`wakeAt`·`messageId`·`threadRootId`·`reportTo?`).
pub(super) fn closed_watch_view(
    id: &str,
    wake_at: &str,
    message_id: &str,
    body: Option<&str>,
    deleted: bool,
    report: Option<&(String, String)>,
    thread_root: &str,
) -> String {
    let s = |x: &str| Value::from(x).to_string();
    let reason = match (deleted, body) {
        (false, Some(b)) => s(b),
        _ => "null".to_owned(),
    };
    let report = report
        .map(|(c, t)| {
            format!(
                ",\"reportTo\":{{\"channelId\":{},\"threadRootId\":{}}}",
                s(c),
                s(t)
            )
        })
        .unwrap_or_default();
    format!(
        "{{\"id\":{},\"reason\":{reason},\"wakeAt\":{},\"messageId\":{},\"threadRootId\":{}{report}}}",
        s(id),
        s(wake_at),
        s(message_id),
        s(thread_root)
    )
}

pub(super) type FoldRow = (
    String,
    String,
    String,
    Option<String>,
    bool,
    Option<Value>,
    String,
);

/// TS `foldWakesOnReport` → `announceReportWakes` → `announceWakeRows` — 작성자의 열린 예약 중 이 스레드에 걸렸거나 이 스레드로 보고하는
/// 것을 접는다(같은 턴이 건 것은 남김). 한 tx 로 접고·닫힌 시각을 적고·신호를 outbox 에 낸다. 돌려주는 것은 `foldedWakes` 의 JSON 조각들.
async fn fold_wakes_on_report(
    write: &sqlx::PgPool,
    account: &str,
    root: &str,
    turn: Option<&str>,
) -> Result<Vec<String>, sqlx::Error> {
    use crate::core::{turn_settle, wake_preempt};
    let (fold, stamp) = fold_sql();
    let mut tx = write.begin().await?;
    let rows: Vec<FoldRow> = sqlx::query_as(fold.as_str())
        .bind(root)
        .bind(account)
        .bind(root)
        .bind(turn)
        .fetch_all(&mut *tx)
        .await?;
    if rows.is_empty() {
        tx.commit().await?;
        return Ok(Vec::new());
    }
    let ids: Vec<String> = rows.iter().map(|r| r.2.clone()).collect();
    let at = turn_settle::now_iso(&mut tx).await?;
    sqlx::query(stamp.as_str())
        .bind(&ids)
        .bind(at)
        .bind("canceledAt")
        .execute(&mut *tx)
        .await?;
    let mut signal = wake_preempt::Preempted::default();
    let mut views = Vec::with_capacity(rows.len());
    for (id, wake_at, message_id, body, deleted, report_to, thread_root) in rows {
        let report = report_to.as_ref().and_then(turn_settle::report_to);
        views.push(closed_watch_view(
            &id,
            &wake_at,
            &message_id,
            body.as_deref(),
            deleted,
            report.as_ref(),
            &thread_root,
        ));
        if let Some(r) = report {
            signal.report.push(r);
        }
        signal.rows.push(message_id);
    }
    wake_preempt::announce(&mut tx, &signal).await?;
    tx.commit().await?;
    Ok(views)
}

/// 이 턴이 실제 쓴 자격 — 글쓴 에이전트의 그 스레드 살아 있는 임대 중 가장 최근 것의 `credential_id`(마이그레이션 217).
/// 같은 스레드에서 같은 에이전트의 턴이 겹치면 최근 임대를 고른다. 이 쿼리는 글 tx 밖(쓰기 풀)에서 돈다 — 실패해도
/// tx 를 깨지 않고 칸만 빠진다(표시용).
const TURN_CREDENTIAL_SQL: &str = "select credential_id::text from secret_turn_lease \
      where agent_id = $1::uuid and thread_root_id = $2::uuid and credential_id is not null \
        and ended_at is null and expires_at > now() \
      order by created_at desc limit 1";

/// 그 (에이전트, 스레드)의 살아 있는 최근 임대가 쓴 자격 줄 id. 읽지 못하면 None(DB 시험이 부른다).
pub async fn turn_used_credential(w: &sqlx::PgPool, agent: &str, root: &str) -> Option<String> {
    sqlx::query_scalar(TURN_CREDENTIAL_SQL)
        .bind(agent)
        .bind(root)
        .fetch_optional(w)
        .await
        .ok()
        .flatten()
}

async fn turn_credential_meta(
    w: &sqlx::PgPool,
    agent: &str,
    thread_root: Option<&str>,
    meta: &mut Map<String, Value>,
) {
    let Some(root) = thread_root else { return };
    if let Some(id) = turn_used_credential(w, agent, root).await {
        meta.insert("credentialId".into(), Value::String(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const C: &str = "11111111-1111-1111-1111-111111111111";
    const R: &str = "22222222-2222-2222-2222-222222222222";

    #[test]
    fn parse_like_zod() {
        let a = parse(&json!({ "channelId": C, "body": " ", "extra": 1 })).expect("min(1) only");
        assert_eq!(a.post.body, " ");
        assert!(!a.post.also_in_channel);
        let a = parse(&json!({ "channelId": C, "body": "x", "threadRootId": R, "alsoInChannel": true, "model": " opus " }))
            .expect("full");
        assert!(a.post.also_in_channel);
        assert_eq!(a.model.as_deref(), Some("opus"));
        // 공백뿐인 모델은 zod 를 지나고 meta 가 없다.
        assert_eq!(
            parse(&json!({ "channelId": C, "body": "x", "model": "  " })).map(|a| a.model),
            Some(None)
        );
        // ASCII 밖 모델도 JS `trim` 처럼 다듬어 Rust 가 맡는다.
        assert_eq!(
            parse(&json!({ "channelId": C, "body": "x", "model": "\u{3000}오푸스 " }))
                .map(|a| a.model),
            Some(Some("오푸스".into()))
        );
        for bad in [
            json!({ "channelId": C, "body": "" }),
            json!({ "channelId": "x", "body": "a" }),
            json!({ "channelId": C, "body": "a", "threadRootId": null }),
            json!({ "channelId": C, "body": "a", "alsoInChannel": "yes" }),
            json!({ "channelId": C, "body": "a", "attachmentIds": [1] }),
            json!({ "channelId": C, "body": "a", "attachmentIds": vec![C; 11] }),
            json!({ "channelId": C, "body": "a", "model": "" }),
            json!({ "channelId": C, "body": "a", "model": "x".repeat(121) }),
            json!({ "channelId": C, "body": "a", "model": format!("{}😀", "a".repeat(119)) }),
            json!({ "channelId": C, "body": "a".repeat(8001) }),
        ] {
            assert!(parse(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn report_parse_like_zod() {
        let (a, m) = parse_report(&json!({ "channelId": C, "body": "x", "threadRootId": R, "checks": ["c"], "files": [],
            "remaining": ["r"], "durationMs": 5, "next": [{ "id": "n", "label": "l", "x": 1 }], "alsoInChannel": true }))
        .expect("report");
        // report 에 없는 칸(alsoInChannel)은 zod 가 버린다.
        assert!(!a.post.also_in_channel);
        assert_eq!(
            Value::Object(m),
            json!({ "kind": "report", "report": { "checks": ["c"], "remaining": ["r"], "durationMs": 5, "next": [{ "id": "n", "label": "l" }] } })
        );
        // `planStepId` 는 Rust 가 맡는다(계획 단계 done) — 꼴만 zod 와 같이 본다.
        assert!(
            parse_report(&json!({ "channelId": C, "body": "x", "threadRootId": R, "checks": ["c"], "planStepId": "s33" }))
                .is_some()
        );
        for bad in [
            json!({ "channelId": C, "body": "x", "checks": ["c"], "planStepId": "s0" }),
            json!({ "channelId": C, "body": "x", "checks": ["c"], "planStepId": "s12345" }),
            json!({ "channelId": C, "body": "x", "checks": ["c"], "planStepId": 1 }),
            json!({ "channelId": C, "body": "x", "checks": [] }),
            json!({ "channelId": C, "body": "x" }),
            json!({ "channelId": C, "body": "x", "checks": [""] }),
            json!({ "channelId": C, "body": "x", "checks": ["c"], "durationMs": 1.5 }),
            json!({ "channelId": C, "body": "x", "checks": ["c"], "durationMs": -1 }),
            json!({ "channelId": C, "body": "x", "checks": ["c"], "next": [{ "id": "n" }] }),
            json!({ "channelId": C, "body": "x", "checks": ["c"], "next": [{ "id": "a", "label": "l" }, { "id": "b", "label": "l" }, { "id": "c", "label": "l" }, { "id": "d", "label": "l" }, { "id": "e", "label": "l" }] }),
        ] {
            assert!(parse_report(&bad).is_none(), "{bad}");
        }
        // agentModels 는 report 에 없는 칸 — zod 처럼 버린다.
        assert!(
            parse_report(
                &json!({ "channelId": C, "body": "x", "checks": ["c"], "agentModels": [] })
            )
            .is_some()
        );
    }

    #[test]
    fn closed_watch_view_like_ts() {
        let r = ("c".to_owned(), "t".to_owned());
        assert_eq!(
            closed_watch_view(
                "i",
                "2030-01-02T03:04:05.678Z",
                "m",
                Some("why"),
                false,
                Some(&r),
                "h"
            ),
            r#"{"id":"i","reason":"why","wakeAt":"2030-01-02T03:04:05.678Z","messageId":"m","threadRootId":"h","reportTo":{"channelId":"c","threadRootId":"t"}}"#
        );
        assert_eq!(
            closed_watch_view("i", "w", "m", Some("why"), true, None, "h"),
            r#"{"id":"i","reason":null,"wakeAt":"w","messageId":"m","threadRootId":"h"}"#
        );
    }

    #[test]
    fn credential_id_only_for_credential_lane_failures() {
        let fail = |v: Value| parse_fail(&v).expect("fail");
        let lane = |l: &str| {
            fail(
                json!({ "channelId": C, "body": "x", "retryable": false, "code": "provider_lane", "laneCode": l }),
            )
        };
        // 자격 계열 까닭은 모두 허용 목록 안에 있다(목록 밖이면 parse_fail 이 TS 로 넘겨 이 칸에 닿지 않는다).
        for l in CREDENTIAL_LANE_CODES {
            assert!(
                harkroom_proto::p1::PROVIDER_LANE_FAILURE_CODES.contains(l),
                "{l}"
            );
            assert!(wants_credential(&lane(l), true), "{l}");
            // 표지가 지워졌으면(keep_code false) 싣지 않는다.
            assert!(!wants_credential(&lane(l), false), "{l}");
        }
        // 자격 줄을 바꿔도 안 풀리는 까닭에는 싣지 않는다.
        for l in [
            "lane_unset",
            "bad_base_url",
            "harness_version",
            "harness_login_present",
            "unknown",
        ] {
            assert!(!wants_credential(&lane(l), true), "{l}");
        }
        // 다른 표지에 laneCode 가 따라와도(meta 에서 버려진다) 싣지 않는다. 표지 없는 실패도.
        assert!(!wants_credential(
            &fail(
                json!({ "channelId": C, "body": "x", "retryable": true, "code": "account_gate", "laneCode": "credential_blocked" })
            ),
            true
        ));
        assert!(!wants_credential(
            &fail(
                json!({ "channelId": C, "body": "x", "retryable": true, "laneCode": "credential_blocked" })
            ),
            true
        ));
        // 싣는 자리는 failure 안, laneCode 옆이다.
        let f = lane("credential_blocked");
        let mut m = failure_meta(&f, true, None);
        put_credential(&mut m, R);
        assert_eq!(
            Value::Object(m),
            json!({ "kind": "failure", "failure": {
                "retryable": false, "code": "provider_lane", "laneCode": "credential_blocked", "credentialId": R
            } })
        );
    }

    #[test]
    fn fail_parse_like_zod() {
        let f = parse_fail(&json!({ "channelId": C, "body": "x", "retryable": true, "what": "w", "account": "old", "alsoInChannel": true }))
            .expect("plain fail");
        assert!(f.retryable);
        assert_eq!(f.what.as_deref(), Some("w"));
        assert_eq!(f.reason, None);
        // fail 에 없는 칸(alsoInChannel)은 zod 가 버린다.
        assert!(!f.args.post.also_in_channel);
        let m = Value::Object(failure_meta(&f, true, None));
        assert_eq!(
            m,
            json!({ "kind": "failure", "failure": { "retryable": true, "what": "w" } })
        );
        for bad in [
            // 목록 밖 표지·까닭 코드는 zod 오류 글자를 위해 TS 로.
            json!({ "channelId": C, "body": "x", "retryable": true, "code": "nope" }),
            json!({ "channelId": C, "body": "x", "retryable": true, "code": null }),
            json!({ "channelId": C, "body": "x", "retryable": true, "code": "provider_lane", "laneCode": "nope" }),
            json!({ "channelId": C, "body": "x", "retryable": true, "laneCode": 1 }),
            // 차례 주인 재료의 zod 꼴 오류는 TS 가 낸다.
            json!({ "channelId": C, "body": "x", "retryable": true, "mentionId": "not-a-uuid" }),
            json!({ "channelId": C, "body": "x", "retryable": true, "mentionId": null }),
            json!({ "channelId": C, "body": "x", "retryable": true, "claudePoolRank": 0 }),
            json!({ "channelId": C, "body": "x", "retryable": true, "claudePoolRank": 100 }),
            json!({ "channelId": C, "body": "x", "retryable": true, "claudeAccountRank": 1.5 }),
            json!({ "channelId": C, "body": "x", "retryable": true, "claudeAccountRank": "1" }),
            // zod 오류는 TS 가 낸다.
            json!({ "channelId": C, "body": "x" }),
            json!({ "channelId": C, "body": "x", "retryable": "yes" }),
            json!({ "channelId": C, "body": "x", "retryable": true, "what": "" }),
            json!({ "channelId": C, "body": "x", "retryable": true, "reason": "r".repeat(1001) }),
            json!({ "channelId": C, "body": "x", "retryable": true, "account": "a".repeat(81) }),
            json!({ "channelId": C, "body": "", "retryable": true }),
            json!({ "channelId": "x", "body": "x", "retryable": true }),
        ] {
            assert!(parse_fail(&bad).is_none(), "{bad}");
        }
        // 표지 없는 차례 주인 재료(러너의 침묵·혼자 꺼짐·보고 누락 통지)는 zod 꼴만 보고 버린다 — meta 는 표지 없는 실패와 같다.
        let f = parse_fail(&json!({
            "channelId": C, "body": "x", "retryable": false, "what": "w",
            "mentionId": R, "claudePoolRank": 1, "claudeAccountRank": 99.0
        }))
        .expect("mentionId without code");
        assert_eq!(
            Value::Object(failure_meta(&f, true, None)),
            json!({ "kind": "failure", "failure": { "retryable": false, "what": "w" } })
        );
        // account_gate — 차례 주인·순번은 이 표지에만 붙는다. 차례 주인을 못 정하면 그 칸만 빠진다.
        let gate = parse_fail(&json!({
            "channelId": C, "body": "x", "retryable": true, "code": "account_gate",
            "mentionId": R, "claudePoolRank": 1, "claudeAccountRank": 3.0, "laneCode": "lane_unset"
        }))
        .expect("account_gate is rust");
        assert_eq!(
            Value::Object(failure_meta(&gate, true, Some(R))),
            json!({ "kind": "failure", "failure": {
                "retryable": true, "code": "account_gate", "awaitingAccountId": R, "claudePoolRank": 1, "claudeAccountRank": 3
            } })
        );
        assert_eq!(
            Value::Object(failure_meta(&gate, true, None)),
            json!({ "kind": "failure", "failure": { "retryable": true, "code": "account_gate", "claudePoolRank": 1, "claudeAccountRank": 3 } })
        );
        // folder_trust — 차례 주인은 싣고 순번은 버린다(폴더 문제는 계정과 무관). slow_start — 차례 주인도 없다.
        let trust = parse_fail(&json!({
            "channelId": C, "body": "x", "retryable": false, "code": "folder_trust",
            "mentionId": R, "claudePoolRank": 1, "claudeAccountRank": 2
        }))
        .expect("folder_trust is rust");
        assert_eq!(
            Value::Object(failure_meta(&trust, true, Some(R))),
            json!({ "kind": "failure", "failure": { "retryable": false, "code": "folder_trust", "awaitingAccountId": R } })
        );
        let slow = parse_fail(
            &json!({ "channelId": C, "body": "x", "retryable": false, "code": "slow_start" }),
        )
        .expect("slow_start is rust");
        assert_eq!(
            Value::Object(failure_meta(&slow, true, Some(R))),
            json!({ "kind": "failure", "failure": { "retryable": false, "code": "slow_start" } })
        );
        assert!(
            is_gate_code("account_gate")
                && is_gate_code("folder_trust")
                && !is_gate_code("slow_start")
        );
        // Rust 가 맡는 다른 표지. keepCode 가 참이면 붙고, laneCode 는 provider_lane 에만 따라 붙는다.
        let meta = |v: Value, keep: bool| {
            Value::Object(failure_meta(&parse_fail(&v).expect("code"), keep, None))
        };
        assert_eq!(
            meta(
                json!({ "channelId": C, "body": "x", "retryable": true, "code": "inject_unconfirmed", "mentionId": R, "claudePoolRank": 2 }),
                true
            ),
            json!({ "kind": "failure", "failure": { "retryable": true, "code": "inject_unconfirmed" } })
        );
        assert_eq!(
            meta(
                json!({ "channelId": C, "body": "x", "retryable": true, "code": "provider_lane", "laneCode": "unknown" }),
                true
            ),
            json!({ "kind": "failure", "failure": { "retryable": true, "code": "provider_lane", "laneCode": "unknown" } })
        );
        assert_eq!(
            meta(
                json!({ "channelId": C, "body": "x", "retryable": true, "code": "inject_unconfirmed", "laneCode": "unknown" }),
                true
            ),
            json!({ "kind": "failure", "failure": { "retryable": true, "code": "inject_unconfirmed" } })
        );
        assert_eq!(
            meta(
                json!({ "channelId": C, "body": "x", "retryable": true, "laneCode": "unknown" }),
                true
            ),
            json!({ "kind": "failure", "failure": { "retryable": true } })
        );
        // thread_model_rejected 인데 살아 있는 지정이 없으면(keepCode 거짓) 글은 올리고 표지만 뺀다.
        assert_eq!(
            meta(
                json!({ "channelId": C, "body": "x", "retryable": false, "code": "thread_model_rejected" }),
                false
            ),
            json!({ "kind": "failure", "failure": { "retryable": false } })
        );
        assert_eq!(
            meta(
                json!({ "channelId": C, "body": "x", "retryable": false, "code": "thread_model_rejected" }),
                true
            ),
            json!({ "kind": "failure", "failure": { "retryable": false, "code": "thread_model_rejected" } })
        );
        // agentModels 는 fail 에 없는 칸 — zod 처럼 버린다.
        assert!(
            parse_fail(
                &json!({ "channelId": C, "body": "x", "retryable": false, "agentModels": [] })
            )
            .is_some()
        );
    }

    #[test]
    fn result_shape_like_ts() {
        let row = r#"{"id":"m","meta":{"mentionDenied":["bot","b2"]},"body":"x"}"#;
        let t = posted_result(row, &["a".into()], "").unwrap();
        let v: Value = serde_json::from_str(&t).unwrap();
        let inner = v
            .pointer("/content/0/text")
            .and_then(Value::as_str)
            .unwrap();
        assert!(
            inner.starts_with(r#"{"warnings":["@bot, @b2 를 부르지 못했다"#),
            "{inner}"
        );
        assert!(inner.ends_with(r#""message":{"id":"m","meta":{"mentionDenied":["bot","b2"]},"body":"x"},"notified":["a"]}"#));
        let t = posted_result(
            r#"{"id":"m","meta":{"mentionChainCapped":["b2"],"mentionChainLimit":8,"mentionDenied":["x"]}}"#,
            &[],
            "",
        )
        .unwrap();
        let v: Value = serde_json::from_str(&t).unwrap();
        let inner: Value = serde_json::from_str(
            v.pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap(),
        )
        .unwrap();
        // 옛 글에 남은 상한 meta 는 경고가 되지 않는다 — 호출 범위 밖만 알린다.
        let w = inner["warnings"].as_array().unwrap();
        assert_eq!(w.len(), 1);
        assert!(
            w[0].as_str()
                .unwrap()
                .starts_with("@x 를 부르지 못했다: 너는")
        );
        let t = posted_result(r#"{"id":"m","meta":{}}"#, &[], "").unwrap();
        assert!(
            t.contains(r#"{\"message\":{\"id\":\"m\",\"meta\":{}},\"notified\":[]}"#),
            "{t}"
        );
    }

    #[test]
    fn mention_warning_shape_and_absence() {
        // 경고가 없으면 글자가 옛 결과와 같다.
        let row = r#"{"id":"m","meta":{}}"#;
        assert_eq!(
            posted_result_with(row, &[], "", &[]),
            posted_result(row, &[], "")
        );
        assert!(mention_warnings(&[]).is_empty());
        let missed = vec![
            ("alpha".to_string(), "not_head_mention"),
            ("beta".to_string(), "gate_denied"),
            ("gamma".to_string(), "not_head_mention"),
            ("alpha".to_string(), "not_head_mention"),
        ];
        let w = mention_warnings(&missed);
        assert_eq!(w.len(), 2);
        assert_eq!(
            w[0],
            json!({"code":"mention_not_called","handles":["alpha","gamma"],"reason":"not_head_mention","hint":MENTION_NOT_CALLED_HINT})
        );
        assert_eq!(w[1]["reason"], "gate_denied");
        assert_eq!(w[1]["handles"], json!(["beta"]));
        let t = posted_result_with(row, &[], "", &missed).unwrap();
        let v: Value = serde_json::from_str(&t).unwrap();
        let inner: Value = serde_json::from_str(
            v.pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(inner["warnings"].as_array().unwrap().len(), 2);
        assert_eq!(inner["message"]["id"], "m");
    }

    /// 옛 러너가 보낸 고르기는 모양이 틀려도 거절하지 않고 버린다 — 부름은 서고 결과에 알린다.
    #[test]
    fn agent_picks_are_dropped_and_told() {
        use crate::core::mcp::zod_gate::{Verdict, check};
        let ch = "11111111-1111-4111-8111-111111111111";
        for (picks, told) in [
            (
                json!([{ "agentId": ch, "model": "m", "effort": "high" }]),
                true,
            ),
            (
                json!([{ "agentId": ch, "credentialId": ch, "harness": "codex" }]),
                true,
            ),
            (json!([{ "agentId": "x" }]), true),
            (json!("x"), true),
            (json!([]), false),
            (Value::Null, false),
        ] {
            let mut call = json!({ "channelId": ch, "to": ["a"], "body": "x", "expect": "none", "agentModels": picks });
            let mut post = json!({ "channelId": ch, "body": "x", "agentModels": picks });
            assert_eq!(check("agent.call", &call), Verdict::Pass, "{call}");
            assert_eq!(check("message.post", &post), Verdict::Pass, "{post}");
            assert_eq!(drop_agent_picks(&mut call), told, "{call}");
            assert_eq!(drop_agent_picks(&mut post), told, "{post}");
            assert!(call.get("agentModels").is_none() && post.get("agentModels").is_none());
            assert!(parse_call(&call).is_some() && parse(&post).is_some());
        }
        assert!(!drop_agent_picks(
            &mut json!({ "channelId": ch, "body": "x" })
        ));
        let told = note_dropped_picks(crate::core::mcp::respond::text_result(
            r#"{"message":{"id":"m"}}"#,
        ));
        let outer: Value = serde_json::from_str(&told).unwrap();
        let inner: Value =
            serde_json::from_str(outer["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["message"]["id"], "m");
        assert_eq!(inner["agentModelsIgnored"], AGENT_PICKS_DROPPED);
    }

    #[test]
    fn call_args_like_schema() {
        let ch = "11111111-1111-4111-8111-111111111111";
        let ok =
            json!({"channelId": ch, "to": ["@alpha", "beta"], "body": "x", "alsoInChannel": true});
        let c = parse_call(&ok).unwrap();
        assert_eq!(c.to, vec!["@alpha", "beta"]);
        assert!(!c.post.post.also_in_channel && c.post.post.attachment_ids.is_empty());
        // U3 — `expect` 를 비우면 일 넘기기(`report`)이고, 비웠다는 표시가 남는다.
        assert_eq!(c.expect, Expect::Report);
        assert!(c.expect_omitted);
        assert!(c.deadline_sec.is_none());
        // U1 — 의무 칸.
        let full = json!({"channelId": ch, "threadRootId": ch, "to": ["a"], "body": "x", "expect": "reply",
            "deadlineSec": 60, "planRootId": ch, "planGroupId": "g1"});
        let c = parse_call(&full).unwrap();
        assert_eq!(c.expect, Expect::Reply);
        assert_eq!(c.deadline_sec, Some(60));
        assert_eq!(c.plan_root.as_deref(), Some(ch));
        assert_eq!(c.plan_group.as_deref(), Some("g1"));
        assert!(c.plan_step.is_none());
        // 계획 단계 칸 — `message.report`·`message.ask` 와 같은 꼴.
        let step = json!({"channelId": ch, "threadRootId": ch, "to": ["a"], "body": "x", "expect": "report", "planStepId": "s12"});
        assert_eq!(parse_call(&step).unwrap().plan_step.as_deref(), Some("s12"));
        for bad in ["s0", "s12345", "g1", "S1", ""] {
            let v = json!({"channelId": ch, "to": ["a"], "body": "x", "planStepId": bad});
            assert!(parse_call(&v).is_none(), "{v}");
        }
        let v = json!({"channelId": ch, "to": ["a"], "body": "x", "planStepId": 1});
        assert!(parse_call(&v).is_none());
        // `to` 개수 상한은 없다 — 9명 이상도 받고, 등록된 스키마(zod 관문)도 통과시킨다.
        let many: Vec<String> = (0..20).map(|i| format!("a{i}")).collect();
        let wide = json!({"channelId": ch, "to": many, "body": "x"});
        assert_eq!(parse_call(&wide).unwrap().to.len(), 20);
        // 비면 여전히 거절한다.
        assert!(parse_call(&json!({"channelId": ch, "to": [], "body": "x"})).is_none());
        // 등록된 스키마(zod 관문)도 같은 꼴을 받고 거른다.
        use crate::core::mcp::zod_gate::{Verdict, check};
        assert_eq!(check("agent.call", &wide), Verdict::Pass);
        assert_eq!(check("agent.call", &step), Verdict::Pass);
        // F1e-1 경로 칸 — 꼴(배열·16개·1~200자)만 여기서 거른다. 글자·마디는 정규화가 거절 글과 함께 본다.
        assert!(c.paths.is_empty());
        let with = json!({"channelId": ch, "threadRootId": ch, "to": ["a"], "body": "x", "paths": ["./src/a/", "no*"]});
        assert_eq!(parse_call(&with).unwrap().paths, vec!["./src/a/", "no*"]);
        assert_eq!(check("agent.call", &with), Verdict::Pass);
        let empty =
            json!({"channelId": ch, "threadRootId": ch, "to": ["a"], "body": "x", "paths": []});
        assert!(parse_call(&empty).unwrap().paths.is_empty());
        let many: Vec<String> = (0..17).map(|i| format!("p{i}")).collect();
        for bad in [
            json!("src"),
            json!([1]),
            json!([""]),
            json!(["a".repeat(201)]),
            json!(many),
            Value::Null,
        ] {
            let v = json!({"channelId": ch, "threadRootId": ch, "to": ["a"], "body": "x", "paths": bad});
            assert!(parse_call(&v).is_none(), "{v}");
            assert!(matches!(check("agent.call", &v), Verdict::Reject(_)), "{v}");
        }
        let v = json!({"channelId": ch, "to": ["a"], "body": "x", "planStepId": "s0"});
        assert!(matches!(check("agent.call", &v), Verdict::Reject(_)));
        let report = json!({"channelId": ch, "to": ["a"], "body": "x", "expect": "report"});
        let c = parse_call(&report).unwrap();
        assert!(c.expect == Expect::Report && !c.expect_omitted);
        let none = json!({"channelId": ch, "to": ["a"], "body": "x", "expect": "none"});
        let c = parse_call(&none).unwrap();
        assert!(c.expect == Expect::None && !c.expect_omitted);
        for bad in [
            json!({"channelId": ch, "to": ["a"], "body": "x", "expect": "wait"}),
            json!({"channelId": ch, "to": ["a"], "body": "x", "expect": null}),
            json!({"channelId": ch, "to": ["a"], "body": "x", "deadlineSec": 59}),
            json!({"channelId": ch, "to": ["a"], "body": "x", "deadlineSec": 21601}),
            json!({"channelId": ch, "to": ["a"], "body": "x", "deadlineSec": "60"}),
            json!({"channelId": ch, "to": ["a"], "body": "x", "planRootId": "x"}),
            json!({"channelId": ch, "to": ["a"], "body": "x", "planGroupId": "g0"}),
        ] {
            assert!(parse_call(&bad).is_none(), "{bad}");
        }
        for bad in [
            json!({"channelId": ch, "body": "x"}),
            json!({"channelId": ch, "to": [], "body": "x"}),
            json!({"channelId": ch, "to": [1], "body": "x"}),
            json!({"channelId": ch, "to": ["@"], "body": "x"}),
            json!({"channelId": ch, "to": ["a"], "body": ""}),
            json!({"channelId": "x", "to": ["a"], "body": "x"}),
            json!({"channelId": ch, "to": "a", "body": "x"}),
        ] {
            assert!(parse_call(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn call_targets_split_head_and_result() {
        let rows = vec![
            ("id-a".to_string(), "alpha".to_string(), "agent".to_string()),
            ("id-b".to_string(), "beta".to_string(), "agent".to_string()),
            ("id-h".to_string(), "human".to_string(), "human".to_string()),
            ("id-me".to_string(), "me".to_string(), "agent".to_string()),
        ];
        let to: Vec<String> = ["@Alpha", "beta", "id-a", "human", "ghost", "me"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let t = CallTargets::split(&to, &rows, "id-me", &CallTeams::new());
        assert!(t.teams.is_empty());
        assert_eq!(t.named, ["id-a", "id-b"]);
        assert_eq!(
            t.agents,
            vec![
                ("id-a".into(), "alpha".into()),
                ("id-b".into(), "beta".into())
            ]
        );
        assert_eq!(
            t.not_called,
            vec![
                ("human".to_string(), "not_agent"),
                ("ghost".to_string(), "unknown"),
                ("me".to_string(), "self")
            ]
        );
        // 머리에 이미 있는 대상은 겹쳐 적지 않는다.
        assert_eq!(t.head_body("hello"), "@alpha @beta hello");
        assert_eq!(t.head_body("@beta hello"), "@alpha @beta hello");
        assert_eq!(t.head_body("@alpha @beta hello"), "@alpha @beta hello");
        // 머리 밖의 멘션은 부름이 아니다 — 앞세운다.
        assert_eq!(t.head_body("hi @alpha"), "@alpha @beta hi @alpha");
        let extra = t.result_extra(r#"{"id":"m","meta":{"mentionDenied":["beta"]}}"#);
        let v: Value = serde_json::from_str(&format!("{{\"x\":1{extra}}}")).unwrap();
        assert_eq!(v["called"], json!(["id-a"]));
        assert_eq!(
            v["notCalled"][0],
            json!({"handle":"beta","reason":"gate_denied"})
        );
        assert_eq!(v["notCalled"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn call_targets_expand_teams_into_members() {
        use crate::core::mention_calls::TeamCall;
        let rows = vec![
            ("id-a".to_string(), "alpha".to_string(), "agent".to_string()),
            ("id-me".to_string(), "me".to_string(), "agent".to_string()),
        ];
        let mut teams = CallTeams::new();
        teams.insert(
            "crew".into(),
            TeamCall::Members {
                team_id: "t-1".into(),
                name: "Crew".into(),
                // 나(팀장이어도)·이미 적힌 대상은 겹치지 않는다.
                members: vec![
                    ("id-a".into(), "alpha".into()),
                    ("id-c".into(), "gamma".into()),
                    ("id-me".into(), "me".into()),
                ],
                skipped: vec![("hugo".into(), "not_agent"), ("zed".into(), "disabled")],
            },
        );
        teams.insert("closed".into(), TeamCall::Denied("Closed".into()));
        teams.insert(
            "solo".into(),
            TeamCall::Members {
                team_id: "t-2".into(),
                name: "solo".into(),
                members: vec![("id-me".into(), "me".into())],
                skipped: vec![],
            },
        );
        let to: Vec<String> = ["alpha", "@Crew", "closed", "solo", "ghost", "crew"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let t = CallTargets::split(&to, &rows, "id-me", &teams);
        // 바로 가리킨 것은 따로 안다 — 팀으로만 들어온 팀원은 없다.
        assert_eq!(t.named, ["id-a"]);
        // 팀원은 `to` 에 handle 로 적은 것과 같은 자리(`agents`)에 선다 — 팀 칸으로 따로 깨우지 않는다.
        assert_eq!(
            t.agents,
            vec![
                ("id-a".into(), "alpha".into()),
                ("id-c".into(), "gamma".into())
            ]
        );
        assert_eq!(
            t.not_called,
            vec![
                // 펼친 팀에서 빠진 팀원 — 팀을 두 번 적어도(`@Crew`·`crew`) 한 번만 실린다.
                ("hugo".to_string(), "not_agent"),
                ("zed".to_string(), "disabled"),
                ("closed".to_string(), "gate_denied"),
                ("solo".to_string(), "empty_team"),
                ("ghost".to_string(), "unknown"),
            ]
        );
        assert_eq!(
            t.teams,
            vec![(
                "t-1".to_string(),
                "Crew".to_string(),
                vec!["alpha".to_string(), "gamma".to_string()]
            )]
        );
        // 본문에는 팀 이름이 아니라 팀원 handle 이 머리 멘션으로 선다 — 옛 경로가 팀원마다 호출 게이트를 잰다.
        assert_eq!(t.head_body("go"), "@alpha @gamma go");
        // 게이트가 막은 팀원은 `notCalled` 로 — 팀을 통해 불렀어도 건너뛰지 않는다.
        let extra = t.result_extra(r#"{"id":"m","meta":{"mentionDenied":["gamma"]}}"#);
        let v: Value = serde_json::from_str(&format!("{{\"x\":1{extra}}}")).unwrap();
        assert_eq!(v["called"], json!(["id-a"]));
        assert_eq!(
            v["notCalled"][0],
            json!({"handle":"gamma","reason":"gate_denied"})
        );
        assert_eq!(
            v["teams"],
            json!([{"teamId":"t-1","team":"Crew","members":["alpha","gamma"]}])
        );
    }

    #[test]
    fn progress_drops_post_only_keys() {
        // zod `message.progress` 에는 첨부·채널 올리기·모델 지정 키가 없다 — 버리고 받는다.
        let a = parse_progress(&json!({
            "channelId": C, "body": "x", "threadRootId": R,
            "alsoInChannel": true, "attachmentIds": ["bad"], "agentModels": {}
        }))
        .expect("unknown keys stripped");
        assert!(a.post.attachment_ids.is_empty());
        assert!(!a.post.also_in_channel);
        assert_eq!(a.post.thread_root.as_deref(), Some(R));
        assert!(parse_progress(&json!({ "channelId": C, "body": "" })).is_none());
        assert!(parse_progress(&json!({ "channelId": "x", "body": "a" })).is_none());
    }

    #[test]
    fn notice_args_like_zod() {
        let n = parse_notice(&json!({ "channelId": C, "key": "fenced", "body": "ignored" }))
            .expect("ok");
        assert_eq!(n.key, "fenced");
        assert!(parse_notice(&json!({ "channelId": C, "key": "other" })).is_none());
        assert!(
            parse_notice(&json!({ "channelId": C, "key": "controlled", "pending": 0 })).is_none()
        );
        assert!(
            parse_notice(&json!({ "channelId": C, "key": "controlled", "pending": 10000 }))
                .is_none()
        );
        assert!(
            parse_notice(&json!({ "channelId": C, "key": "controlled", "pending": 2.5 })).is_none()
        );
        assert!(
            parse_notice(&json!({ "channelId": C, "key": "controlled", "handle": "a".repeat(65) }))
                .is_none()
        );
        assert!(
            parse_notice(&json!({ "channelId": C, "key": "fenced", "threadRootId": "x" }))
                .is_none()
        );
    }

    #[test]
    fn runner_notice_like_ts() {
        let n = |key: &str, handle: Option<&str>, pending: Option<i64>| NoticeArgs {
            channel: C.into(),
            thread_root: None,
            key: key.into(),
            handle: handle.map(str::to_owned),
            pending,
        };
        let (b, i) = runner_notice(&n("blocked_by_turn", None, None), R);
        assert!(b.starts_with("(이 스레드에서 앞 턴이"));
        assert_eq!(
            i,
            json!({ "key": "system.runner.blockedByTurn", "args": { "agentId": R } })
        );
        let (_, i) = runner_notice(&n("fenced", None, None), R);
        assert_eq!(i["key"], "system.runner.fenced");
        for (key, i18n) in [
            ("box_network", "system.runner.boxNetwork"),
            ("box_files", "system.runner.boxFiles"),
            ("box_tools", "system.runner.boxTools"),
        ] {
            let asked = parse_notice(&json!({ "channelId": C, "key": key })).unwrap();
            let (b, i) = runner_notice(&asked, R);
            assert!(b.contains("두 번 막"), "{b}");
            assert_eq!(i, json!({ "key": i18n, "args": { "agentId": R } }));
        }
        let (b, i) = runner_notice(&n("controlled", Some("bob.x-1"), Some(3)), R);
        assert!(
            b.contains("지금 bob.x-1 이(가)") && b.contains("대기 3건째"),
            "{b}"
        );
        assert_eq!(
            i,
            json!({ "key": "system.runner.controlled", "args": { "agentId": R, "handle": "bob.x-1", "pending": 3 } })
        );
        // HANDLE_RE 밖이면 「책임자」 + controlledByOwner, pending 없으면 1.
        let (b, i) = runner_notice(&n("controlled", Some("bad handle"), None), R);
        assert!(
            b.contains("지금 책임자 이(가)") && b.contains("대기 1건째"),
            "{b}"
        );
        assert_eq!(
            i,
            json!({ "key": "system.runner.controlledByOwner", "args": { "agentId": R, "pending": 1 } })
        );
    }

    /// R1b-2 — `message.post` 의 `ui`: 없음·null·객체·문자열을 받고, 거절은 code·id·틀린 자리만 싣는다(원문을 되돌리지 않는다).
    #[test]
    fn ui_arg_accepts_and_refuses_without_echo() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../../../packages/shared/a2ui/cases.json"
        ))
        .unwrap();
        let case = |name: &str| {
            cases["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name)
                .unwrap()["ui"]
                .clone()
        };
        let good = case("text-only");
        assert_eq!(ui_arg(&json!({})), Ok(None));
        assert_eq!(ui_arg(&json!({ "ui": null })), Ok(None));
        assert_eq!(ui_arg(&json!({ "ui": good })), Ok(Some(good.clone())));
        // 문자열(들여쓴 JSON 도)은 읽어서 같은 값으로 싣는다.
        let pretty = serde_json::to_string_pretty(&good).unwrap();
        assert_eq!(ui_arg(&json!({ "ui": pretty })), Ok(Some(good.clone())));

        let reason = |r: Result<Option<Value>, String>| -> Value {
            let e = r.unwrap_err();
            let v: Value = serde_json::from_str(&e).unwrap();
            let inner: Value =
                serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(inner["error"]["code"], "ui_invalid");
            inner["error"].clone()
        };
        // 체크 목록은 스위치(`HARKROOM_UI_CHECKLIST`, 기본 꺼짐)가 꺼져 있으면 검증기에 닿기 전에 거절한다.
        let list = json!([
            good[0].clone(),
            {"version": good[1]["version"].clone(), "updateComponents": {
                "surfaceId": good[1]["updateComponents"]["surfaceId"].clone(),
                "components": [{"id": "root", "component": "Checklist",
                                "items": [{"id": "one", "label": "One"}]}]}}
        ]);
        assert!(!crate::core::ui_check::switch_on());
        assert_eq!(
            reason(ui_arg(&json!({ "ui": list })))["reason"],
            "unsupported"
        );
        // 스키마 거절 — 원문(본문 글자)은 오류에 없다.
        let mut bad = good.clone();
        let secret = "ZZ-ui-original-text-ZZ";
        bad[1]["updateComponents"]["components"][0]["html"] = json!(secret);
        let e = reason(ui_arg(&json!({ "ui": bad })));
        assert_eq!(e["reason"], "schema");
        let told = e["message"].as_str().unwrap();
        assert!(
            told.contains("ui[1].updateComponents.components[0]") && !told.contains(secret),
            "{told}"
        );
        // 문자열이 깨졌으면 어디서 깨졌는지만 말한다.
        let mut cut = good
            .to_string()
            .replace("\"root\"", &format!("\"{secret}\""));
        cut.pop();
        let e = reason(ui_arg(&json!({ "ui": cut })));
        let told = e["message"].as_str().unwrap();
        assert!(told.contains("column") && !told.contains(secret), "{told}");
        // 겹쳐 적은 컴포넌트는 펴서 받는다.
        let mut inline = good.clone();
        inline[1]["updateComponents"]["components"] = json!([
            {"id": "root", "component": "Column", "children": [{"component": "Text", "text": "x"}]}
        ]);
        let got = ui_arg(&json!({ "ui": inline })).unwrap().unwrap();
        assert_eq!(
            got[1]["updateComponents"]["components"][0]["children"],
            json!(["auto-1"])
        );
        // 겹쳐 적은 것도 펴기 전에 크기로 거절한다. 펴면 `duplicate_id` 가 될 것이 `too_large` 로 끝난다.
        let mut wide = inline.clone();
        let twins = vec![json!({"id": "root", "component": "Text", "text": "x"}); 2_000];
        wide[1]["updateComponents"]["components"][0]["children"] = json!(twins);
        assert!(wide.to_string().len() > a2ui_check::UI_MAX_BYTES);
        for ui in [json!(wide.to_string()), wide] {
            assert_eq!(reason(ui_arg(&json!({ "ui": ui })))["reason"], "too_large");
        }
        // R5 카드 B(Q1, security 712d9104): `answer` 입구(에이전트 층)는 서버 층 컴포넌트를 `unsupported` 로 거절한다.
        let server = crate::core::card_ui::project_card_ui(
            &json!({ "kind": "ask", "ask": { "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }], "to": { "kind": "human" } } }),
            Some(crate::core::card_ui::ORIGIN_SERVER_CHOICE),
        )
        .unwrap();
        // v10: ask 트리의 TextField(바인딩 없는 ask 꼴)는 에이전트 층에서 `bad_binding` 이다.
        let e = reason(ui_arg(&json!({ "ui": server })));
        assert_eq!(e["reason"], "bad_binding");
        assert!(!e.to_string().contains(secret));
        // 구조 거절은 걸린 id 를 싣는다.
        let e = reason(ui_arg(&json!({ "ui": case("orphan") })));
        assert!(e["message"].as_str().unwrap().contains("component"));
        // 상한 — 검증 상한을 넘는 객체, 파싱 전에 길이로 거절하는 문자열.
        assert_eq!(
            reason(ui_arg(&json!({ "ui": case("too-large") })))["reason"],
            "too_large"
        );
        let long = format!("[{}]", " ".repeat(UI_STRING_MAX_BYTES));
        assert_eq!(
            reason(ui_arg(&json!({ "ui": long })))["reason"],
            "too_large"
        );
        // JSON 이 아닌 문자열 — 원문을 싣지 않는다.
        let e = reason(ui_arg(&json!({ "ui": format!("not json {secret}") })));
        assert!(!e.to_string().contains(secret));
    }
}
