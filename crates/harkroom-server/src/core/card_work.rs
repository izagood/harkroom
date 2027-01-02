//! 권한 카드의 [이 일의 스레드에 더하기] — 카드를 세운 턴의 일(`auth_work_card`)이 매달린 **뿌리 일의 위임장**에 머지 줄 하나를 더한다.
//!
//! - **켬은 하나다.** 머지 판정이 일에 묶인 위임장을 보게 되는 때에만 [`enable_merge`] 를 부른다. 그 전에는 이 카드를 세우지도, 누름을
//!   받지도 않는다 — 카드가 일의 범위를 말하는 때와 판정이 그렇게 보는 때가 갈라지지 않는다. 도구 허락은 다른 켬이다.
//! - **판정은 하나다.** 카드를 세울 때·보는 사람마다의 버튼·누를 때 모두 머지 판정과 같은 [`reach`] 를 쓴다.
//! - **더하는 사람**은 뿌리 일을 시킨 사람, 곧 그 위임장을 맡긴 사람뿐이다. 카드는 누구나 보는 글이라 뿌리의 이름·채널을 싣지 않고,
//!   볼 수 있는 사람에게만 [`view_route`] 가 준다.
//! - **범위**는 일 하나가 아니다. 줄은 뿌리 스레드의 위임장에 서므로, 같은 사람이 그 스레드에서 따로 시킨 일과 나중에 시킬 일에도 쓰인다.
//!   카드의 글이 그렇게 말해야 한다.
//! - 어느 일인지 보이는 원래 카드에서만 더한다 — 거울·묶음·글 답은 [`write`] 가 거절한다.
//! - **누가 쓰나**: 에이전트의 주인이 더하면 그 일을 맡은 에이전트 모두가 쓴다 — 다른 스레드로 넘겨받은 에이전트도다(소유자 결정
//!   2026-12-27). 주인 아닌 사람이 더하면 청한 에이전트 하나만 쓴다. 카드는 어느 쪽인지 말한다([`Place::everyone`]). 줄이 비어 있어도
//!   머지 판정은 뿌리까지의 담당이 모두 위임장 주인의 에이전트일 때만 연다([`reach`]).
//! - 하나라도 어긋나면 쓰기 없이 거절한다. 다른 승인 길로 넘기지 않는다.
use super::auth_work_shadow::{Closed, Reach, Seen, origin_recorded, reach};
use super::decide_approve::{
    APPROVE_AUDIT, APPROVE_UPDATE_CARD, APPROVE_UPDATE_REQUEST, ApproveArgs, ApproveOutcome,
    MANDATE_LINE_FAILED_STATUS, READ_LOCKED_TARGET, TIMES, TOOL_GRANT_TTL, line_via,
    mandate_core_on, mandate_line_failed_message, new_mandate_core_on, non_owner_approve_on,
    owner_notice, refused,
};
use super::decide_core::{
    AuditDetail, Decision, LockedRequest, audit_detail, channel_visible_conn,
    may_decide_for_unlocked,
};
use super::mandate_card_thread::{
    MANDATE_CREATED_AUDIT, can_open_mandate, mandate_for_card_thread,
};
use super::mandate_line_write::{
    LINE_AUDIT, LineArgs, LineKind, add_line_from_request, can_add_line, line_scope,
};
use super::msg_read::is_uuid;
use super::permission_card::PERMISSION_GRANT_TTL_MS;
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::OnceLock;

/// 선택지 id. 추천 표지를 달지 않는다 — 묶음의 「추천대로 모두」가 이 허락을 고르지 않는다.
pub const OPTION: &str = "approve_work";
const ANSWER: &[&str] = &[OPTION];

static MERGE: OnceLock<PgPool> = OnceLock::new();

/// 머지 판정이 일에 묶인 위임장을 보기 시작할 때 부른다(프로세스에 한 번). `pool` 은 그 판정이 읽는 풀이다.
pub fn enable_merge(pool: PgPool) {
    let _ = MERGE.set(pool);
}

pub fn merge_on() -> bool {
    MERGE.get().is_some()
}

pub const NOT_WORK_CARD: &str = "this card was not raised to add to a piece of work";
pub const ONLY_WORK: &str =
    "this card adds to a piece of work — choose that, this one merge, or deny";
/// 켜기 전에 선, 표지 없는 머지 카드의 오래 가는 승인.
pub const OLD_CARD: &str = "this card was raised before merges were judged by work — only this one merge or deny; ask again for a new card";
pub const WORK_CLOSED: &str =
    "that work can no longer take a permission — it ended, was stopped, or changed hands";
pub const NOT_REQUESTER: &str =
    "only the person who asked for the work this card belongs to can add to it";
pub const ORIGINAL_ONLY: &str =
    "this can only be added from the original card, where the work it belongs to is shown";
pub const NOT_REACHABLE: &str = "merge permission is judged by the work a turn belongs to, and this turn has no work that can take one — \
     try the merge, then raise message.ask with the mergeDenialId for this one merge";

/// 카드에 적힌 일.
const CARD_WORK_SQL: &str =
    "select auth_work_id::text from auth_work_card where message_id = $1::uuid";
/// 뿌리 일의 자리(채널·스레드)와 시킨 글.
const ROOT_SQL: &str = "select k.channel_id::text, k.thread_root_id::text, k.source_message_id::text \
     from auth_work k join channel c on c.id = k.channel_id where k.id = $1::uuid";
/// 뿌리 스레드 `$1`(채널 `$2`)에 `$4` 가 맡기는, 주인 `$3` 의 위임장을 세울 수 있나 — 머리 글이 맡기는 사람의 글이거나, 맡기는 사람이
/// 주인이면 그의 에이전트 글이다(주인이 워크스페이스 owner·admin 이면 누가 쓴 글이든). 쓰기 전에
/// 버튼을 가르는 값이고, 세울 때 [`mandate_for_card_thread`] 가 다시 본다.
const OPENABLE_SQL: &str = concat!(
    "select exists (select 1 from message m where m.id = $1::uuid and m.channel_id = $2::uuid \
     and m.deleted_at is null and not (coalesce(m.meta, '{}'::jsonb) ? 'automation') \
     and (m.author_id = $4::uuid or ($3::uuid = $4::uuid and (exists (\
          select 1 from agent_config c where c.account_id = m.author_id and c.owner_account_id = $3::uuid) \
       or ",
    super::mandate_card_thread::workspace_admin_sql!("$3"),
    "))) and ",
    super::mandate_card_thread::thread_free_sql!("$3", "$4"),
    ")"
);
/// 카드가 일에 더하는 카드인가 — 서버가 카드 meta 에 적은 표지.
const MARKED_SQL: &str =
    "select coalesce(meta->'permissionRequest' ? 'work', false) from message where id = $1::uuid";
const REQUEST_SQL: &str = "select p.card_message_id::text, p.channel_id::text, p.status = 'pending' and p.expires_at > now() \
     from permission_request p where p.id = $1::uuid and p.agent_id = $2::uuid and p.kind = 'merge'";
/// 시킨 글의 본문과, 그것이 카드면 사람이 한 답(고른 선택지의 글이나 직접 쓴 글). 카드의 본문은 에이전트가 쓴 것이라 시킨 말로 보이지 않는다.
const SOURCE_SQL: &str = "select case when s.card then null else s.body end, s.card, \
            case when s.card then coalesce(nullif(s.ask->>'answeredText', ''), \
              (select o->>'label' from jsonb_array_elements(case when jsonb_typeof(s.ask->'options') = 'array' then s.ask->'options' else '[]'::jsonb end) o \
                where o->>'id' = s.ask->>'answeredWith' limit 1), '') end \
       from (select m.body, m.meta->'ask' as ask, coalesce(m.meta->>'kind' = 'ask', false) as card \
               from message m where m.id = $1::uuid and m.deleted_at is null) s";
/// 카드에서 선 일의 이름 앞머리 — `answer` 칸을 모르는 앱이 그대로 보인다.
const ANSWERED: &str = "카드에 답함";

/// 더할 수 있는 뿌리.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub reach: Reach,
    pub owner: String,
    pub channel: String,
    pub thread: String,
    pub source: Option<String>,
}

impl Place {
    /// 뿌리를 시킨 사람이 더한 줄을 그 일을 맡은 에이전트 모두가 쓰나 — [`add_line_from_request`] 가 줄을 좁히는 규칙과 같다.
    pub fn everyone(&self) -> bool {
        self.owner == self.reach.requester
    }
}

/// `agent` 가 맡은 일 `work` 의 뿌리에 지금 줄을 더할 수 있나. 살아 있는 위임장이 없으면 뿌리를 시킨 사람이 세울 수 있어야 한다.
pub async fn place(
    conn: &mut PgConnection,
    work: &str,
    agent: &str,
) -> sqlx::Result<Result<Place, Closed>> {
    let r = match reach(conn, work, agent, &mut Seen::default()).await? {
        Ok(r) => r,
        Err(c) => return Ok(Err(c)),
    };
    let Some(owner) = r.owner.clone() else {
        return Ok(Err(Closed::OtherOwner));
    };
    let at: Option<(String, String, Option<String>)> = sqlx::query_as(ROOT_SQL)
        .bind(&r.root)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((channel, thread, source)) = at else {
        return Ok(Err(Closed::Broken));
    };
    if r.mandate.is_none() {
        let openable: bool = sqlx::query_scalar(OPENABLE_SQL)
            .bind(&thread)
            .bind(&channel)
            .bind(&owner)
            .bind(&r.requester)
            .fetch_one(&mut *conn)
            .await?;
        if !openable {
            return Ok(Err(Closed::NoMandate));
        }
    }
    Ok(Ok(Place {
        reach: r,
        owner,
        channel,
        thread,
        source,
    }))
}

/// 지금 턴이 세우는 머지 카드를 무엇으로 세우나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// 머지 판정이 아직 일을 보지 않는다 — 지금까지의 카드 그대로.
    Off,
    /// 일에 더하는 카드.
    Add,
    /// 판정은 일을 보는데 더할 수 있는 일이 없다 — 오래 가는 선택지를 두지 않는다.
    Closed,
}

/// `cause` 는 오퍼레이터가 넘긴 턴의 원인 글이다(아니면 `None`). 못 읽으면 `Closed` 다.
pub async fn offer(agent: &str, cause: Option<&str>) -> Offer {
    let Some(pool) = MERGE.get() else {
        return Offer::Off;
    };
    let ok = async {
        let mut conn = pool.acquire().await?;
        let Some(work) = super::wake_origin::handed_work(&mut conn, agent, cause).await else {
            return Ok(false);
        };
        // 출처를 모르는 턴의 머지는 판정이 닫는다 — 더해도 열리지 않으니 권하지 않는다.
        if !origin_recorded(&mut conn, agent, cause).await? {
            return Ok(false);
        }
        Ok::<_, sqlx::Error>(place(&mut conn, &work, agent).await?.is_ok())
    };
    match ok.await {
        Ok(true) => Offer::Add,
        Ok(false) => Offer::Closed,
        Err(e) => {
            eprintln!("card work: not read ({})", crate::db_trace::kind(&e));
            Offer::Closed
        }
    }
}

/// 카드 meta 의 오래 가는 선택지를 [이 일의 스레드에 더하기]로 바꾼다. 위임장 칩은 카드가 선 스레드의 것이라 뺀다.
/// `label` 은 옛 앱이 그대로 보이는 글이다 — 뿌리의 이름을 싣지 않는다.
pub fn mark(meta: &mut Map<String, Value>) {
    drop_standing(meta);
    if let Some(Value::Array(os)) = meta.get_mut("ask").and_then(|a| a.get_mut("options")) {
        os.insert(
            0,
            json!({ "id": OPTION, "label": "이 일의 스레드에 더하기" }),
        );
    }
    let Some(Value::Object(pr)) = meta.get_mut("permissionRequest") else {
        return;
    };
    pr.insert("work".into(), json!({}));
    if let Some(Value::Object(l)) = pr.get_mut("line").and_then(|l| l.get_mut("limits")) {
        l.insert(OPTION.into(), json!({ "untilMs": PERMISSION_GRANT_TTL_MS }));
    }
}

/// 오래 가는 선택지와 위임장 칩을 뺀다. 표지 `work` 는 남긴다 — 이 카드의 옛 승인도 쓰기에서 막힌다.
pub fn drop_standing(meta: &mut Map<String, Value>) {
    const OLD: [&str; 3] = ["approve_mandate", "approve_new_mandate", "approve"];
    if let Some(Value::Array(os)) = meta.get_mut("ask").and_then(|a| a.get_mut("options")) {
        os.retain(|o| {
            o.get("id")
                .and_then(Value::as_str)
                .is_none_or(|id| !OLD.contains(&id))
        });
    }
    let Some(Value::Object(pr)) = meta.get_mut("permissionRequest") else {
        return;
    };
    pr.remove("mandate");
    pr.remove("mandateId");
    pr.insert("work".into(), json!({ "closed": true }));
    if let Some(Value::Object(l)) = pr.get_mut("line").and_then(|l| l.get_mut("limits")) {
        l.retain(|k, _| !OLD.contains(&k.as_str()));
    }
}

/// 머지 카드의 승인이 이 카드의 선택지와 맞나 — 어긋나면 거절. 일 카드의 옛 승인과, 일 카드 아닌 카드의 [이 일의 스레드에 더하기]를 막는다.
/// 표지 없는 카드는 켜기 전에 선 것이다: 켠 뒤에는 오래 가는 승인을 막고 [이번 한 번]만 받는다.
pub async fn mismatch(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    decision: Decision,
) -> sqlx::Result<Option<ApproveOutcome>> {
    let work = decision == Decision::ApproveWork;
    if !work && (locked.kind != "merge" || !merge_on()) {
        return Ok(None);
    }
    let marked = match locked.card_message_id.as_deref() {
        Some(card) if locked.kind == "merge" => sqlx::query_scalar::<_, bool>(MARKED_SQL)
            .bind(card)
            .fetch_optional(conn)
            .await?
            .unwrap_or(false),
        _ => false,
    };
    Ok(match (marked, decision) {
        (true, Decision::ApproveWork | Decision::ApproveOnce) => None,
        (true, _) => Some(refused(409, "bad_decision", ONLY_WORK)),
        (false, Decision::ApproveWork) => Some(refused(409, "bad_decision", NOT_WORK_CARD)),
        (false, Decision::ApproveOnce) => None,
        (false, _) => Some(refused(409, "old_card", OLD_CARD)),
    })
}

/// 카드의 뿌리에 `actor` 가 더할 수 있나. 거절이면 (상태, 코드, 말).
async fn may_add(
    conn: &mut PgConnection,
    card: &str,
    agent: &str,
    actor: &str,
) -> sqlx::Result<Result<Place, (u16, &'static str, &'static str)>> {
    let work: Option<String> = sqlx::query_scalar(CARD_WORK_SQL)
        .bind(card)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(work) = work else {
        return Ok(Err((409, "work_closed", WORK_CLOSED)));
    };
    // 시킨 사람이 아니거나 뿌리를 못 보는 사람에게는 닫힌 까닭을 말하지 않는다 — 어느 쪽이든 같은 거절이다.
    let p = match place(conn, &work, agent).await? {
        Ok(p) if p.reach.requester == actor => p,
        _ if !asked(conn, &work, actor).await? => {
            return Ok(Err((403, "not_requester", NOT_REQUESTER)));
        }
        _ => return Ok(Err((409, "work_closed", WORK_CLOSED))),
    };
    if !channel_visible_conn(conn, &p.channel, actor).await? {
        return Ok(Err((403, "not_requester", NOT_REQUESTER)));
    }
    Ok(Ok(p))
}

/// `actor` 가 일 `work` 의 뿌리를 시켰나.
async fn asked(conn: &mut PgConnection, work: &str, actor: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "select exists (select 1 from auth_work k join auth_work r on r.id = k.root_id \
          where k.id = $1::uuid and r.requester_account_id = $2::uuid)",
    )
    .bind(work)
    .bind(actor)
    .fetch_one(conn)
    .await
}

/// 쓰기 전 판정 — 더할 카드와 뿌리. 읽기만 한다.
async fn ready_place<'a>(
    conn: &mut PgConnection,
    locked: &'a LockedRequest,
    args: ApproveArgs<'_>,
    as_owner: bool,
) -> sqlx::Result<Result<(&'a str, Place), ApproveOutcome>> {
    if args.bundle_message_id.is_some() || args.mirror_message_id.is_some() || args.chat.is_some() {
        return Ok(Err(refused(409, "bad_decision", ORIGINAL_ONLY)));
    }
    let ready = merge_on() && mandate_core_on() && (as_owner || non_owner_approve_on());
    let (Some(card), true) = (locked.card_message_id.as_deref(), ready) else {
        return Ok(Err(refused(409, "work_closed", WORK_CLOSED)));
    };
    if args.has_once {
        return Ok(Err(refused(409, "bad_decision", NOT_WORK_CARD)));
    }
    Ok(
        match may_add(conn, card, args.agent_id, args.actor_id).await? {
            Ok(p) => Ok((card, p)),
            Err((s, c, m)) => Err(refused(s, c, m)),
        },
    )
}

/// 지금 누르면 더해지나 — [`write`] 의 판정만, 잠그지도 쓰지도 않는다.
pub async fn can_write(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    as_owner: bool,
) -> sqlx::Result<bool> {
    let Ok((card, place)) = ready_place(conn, locked, args, as_owner).await? else {
        return Ok(false);
    };
    let (target, now): (String, String) =
        sqlx::query_as("select target, now()::text from permission_request where id = $1::uuid")
            .bind(args.request_id)
            .fetch_one(&mut *conn)
            .await?;
    let line = LineArgs {
        mandate_id: place.reach.mandate.as_deref().unwrap_or_default(),
        request_id: args.request_id,
        target: &target,
        card_message_id: Some(card),
        agent_id: args.agent_id,
        actor_id: args.actor_id,
        via: line_via(args),
        kind: LineKind::MergeWork,
        now: &now,
        until: None,
        merge_once: None,
    };
    if place.reach.mandate.is_some() {
        return can_add_line(conn, line).await;
    }
    Ok(new_mandate_core_on()
        && line_scope(line).is_ok()
        && can_open_mandate(
            conn,
            &place.owner,
            args.actor_id,
            &place.channel,
            &place.thread,
            &now,
        )
        .await?
        .is_some())
}

/// [이 일의 스레드에 더하기]의 쓰기 — 요청 줄을 잠근 tx 안에서 부른다. 카드의 표지는 [`mismatch`] 가 먼저 봤다. 거절이면 커밋하지 않는다.
pub async fn write(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    as_owner: bool,
) -> sqlx::Result<ApproveOutcome> {
    let (card, place) = match ready_place(conn, locked, args, as_owner).await? {
        Ok(v) => v,
        Err(no) => return Ok(no),
    };
    let (target, channel_id, thread_root_id): (String, Option<String>, Option<String>) =
        sqlx::query_as(READ_LOCKED_TARGET)
            .bind(args.request_id)
            .fetch_one(&mut *conn)
            .await?;
    let (now, now_iso, expires, expires_iso): (String, String, String, String) =
        sqlx::query_as(TIMES)
            .bind(TOOL_GRANT_TTL)
            .fetch_one(&mut *conn)
            .await?;
    let mut created = None;
    let mandate_id = match place.reach.mandate.clone() {
        Some(m) => m,
        None if !new_mandate_core_on() => {
            return Ok(refused(409, "work_closed", WORK_CLOSED));
        }
        None => {
            let made = mandate_for_card_thread(
                conn,
                &place.owner,
                args.actor_id,
                &place.channel,
                &place.thread,
                &now,
            )
            .await?;
            // 세운 것을 머지 판정이 찾는지 다시 본다 — 다르면 쓰지 않는다.
            let found = may_add(conn, card, args.agent_id, args.actor_id).await?;
            match (made, found) {
                (Some(made), Ok(p))
                    if p.reach.mandate.as_deref() == Some(made.mandate_id.as_str()) =>
                {
                    let id = made.mandate_id.clone();
                    created = made.inserted.then_some(made);
                    id
                }
                _ => return Ok(refused(409, "work_closed", WORK_CLOSED)),
            }
        }
    };
    let line = add_line_from_request(
        conn,
        LineArgs {
            mandate_id: &mandate_id,
            request_id: args.request_id,
            target: &target,
            card_message_id: Some(card),
            agent_id: args.agent_id,
            actor_id: args.actor_id,
            via: line_via(args),
            kind: LineKind::MergeWork,
            now: &now,
            until: Some(&expires_iso),
            merge_once: None,
        },
    )
    .await?;
    if !line.ok() {
        return Ok(refused(
            MANDATE_LINE_FAILED_STATUS,
            "mandate_line_failed",
            mandate_line_failed_message(line.code()),
        ));
    }
    sqlx::query(APPROVE_UPDATE_REQUEST)
        .bind(args.request_id)
        .bind(args.actor_id)
        .bind(&now)
        .bind(Some(expires.as_str()))
        .bind(None::<&str>)
        .execute(&mut *conn)
        .await?;
    // 카드에는 뿌리의 위임장 id 를 적지 않는다 — 카드가 선 채널의 누구나 읽는다.
    let mut patch = json!({
        "status": "granted", "decidedAt": now_iso, "decidedBy": args.actor_id,
        "grantExpiresAt": expires_iso, "decidedByOwner": as_owner,
        "work": { "everyone": place.everyone() },
    });
    if let Some(id) = line.line_id() {
        patch["lineId"] = json!(id);
    }
    sqlx::query(APPROVE_UPDATE_CARD)
        .bind(card)
        .bind(patch.to_string())
        .execute(&mut *conn)
        .await?;
    let detail = audit_detail(&AuditDetail {
        request_id: args.request_id,
        kind: locked.kind.as_str(),
        target: target.as_str(),
        channel_id: channel_id.as_deref(),
        as_owner,
        thread_root_id: thread_root_id.as_deref(),
        grant_expires_at: Some(expires_iso.as_str()),
        grant_mode: None,
        bundle_message_id: args.bundle_message_id,
        mirror_message_id: args.mirror_message_id,
        chat: args.chat,
    });
    sqlx::query(APPROVE_AUDIT)
        .bind(args.actor_id)
        .bind(args.agent_id)
        .bind(crate::direct::audit_detail(detail).to_string())
        .execute(&mut *conn)
        .await?;
    if let Some(made) = &created {
        sqlx::query(MANDATE_CREATED_AUDIT)
            .bind(args.actor_id)
            .bind(&made.mandate_id)
            .bind(
                crate::direct::audit_detail(made.audit_detail(&place.channel, &place.thread))
                    .to_string(),
            )
            .execute(&mut *conn)
            .await?;
    }
    let (action, detail) = line.audit(args.request_id);
    sqlx::query(LINE_AUDIT)
        .bind(action)
        .bind(args.actor_id)
        .bind(args.agent_id)
        .bind(crate::direct::audit_detail(detail).to_string())
        .execute(&mut *conn)
        .await?;
    Ok(ApproveOutcome::Granted {
        status: "granted",
        approval_expires_at: None,
        card_message_id: locked.card_message_id.clone(),
        owner_notice: owner_notice(
            as_owner,
            args,
            &locked.kind,
            &target,
            channel_id.as_deref(),
            thread_root_id.as_deref(),
            "granted",
            Some(&expires_iso),
        ),
        grant_expires_at: Some(expires_iso),
        grant_mode: None,
        answer_candidates: ANSWER,
    })
}

/// 뿌리를 못 보거나, 요청·카드가 없거나, 꺼져 있을 때의 답 — 셋을 가르지 않는다.
pub fn hidden() -> Value {
    json!({ "visible": false, "canAdd": false, "why": null, "name": null, "answer": null, "messageId": null, "open": null, "everyone": null, "canRevoke": false })
}

/// 보는 사람 `viewer` 에게 이 카드가 말할 것. `session` 은 사람 세션인가 — 아니면 버튼이 없다.
pub async fn view(
    conn: &mut PgConnection,
    agent: &str,
    request: &str,
    viewer: &str,
    session: bool,
) -> sqlx::Result<Value> {
    let row: Option<(Option<String>, Option<String>, bool)> = sqlx::query_as(REQUEST_SQL)
        .bind(request)
        .bind(agent)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((Some(card), Some(card_channel), pending)) = row else {
        return Ok(hidden());
    };
    // 카드를 볼 수 없으면 뿌리를 볼 수 있어도 말하지 않는다.
    if !channel_visible_conn(conn, &card_channel, viewer).await? {
        return Ok(hidden());
    }
    let work: Option<String> = sqlx::query_scalar(CARD_WORK_SQL)
        .bind(&card)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(work) = work else {
        return Ok(hidden());
    };
    let root: Option<String> =
        sqlx::query_scalar("select root_id::text from auth_work where id = $1::uuid")
            .bind(&work)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    let at: Option<(String, String, Option<String>)> = sqlx::query_as(ROOT_SQL)
        .bind(root.as_deref())
        .fetch_optional(&mut *conn)
        .await?;
    let Some((channel, thread, source)) = at else {
        return Ok(hidden());
    };
    if !channel_visible_conn(conn, &channel, viewer).await? {
        return Ok(hidden());
    }
    let place = place(conn, &work, agent).await?;
    let open = place.is_ok();
    let everyone = place.as_ref().ok().map(Place::everyone);
    let mine = place.is_ok_and(|p| p.reach.requester == viewer);
    // 더할 수 없는 까닭 하나 — 화면이 「시킨 사람만」을 시킨 본인에게 말하지 않게 한다.
    let why = if !open {
        Some("closed")
    } else if !mine {
        Some("not_requester")
    } else if !pending {
        Some("not_pending")
    } else if !session
        || may_decide_for_unlocked(
            conn,
            agent,
            viewer,
            Some(&card_channel),
            super::decide_stage::Need::stage(super::decide_stage::STANDING),
        )
        .await?
        .ok
        .is_none()
    {
        Some("cannot_decide")
    } else {
        None
    };
    let seen: Option<(Option<String>, bool, Option<String>)> = match source.as_deref() {
        Some(s) => {
            sqlx::query_as(SOURCE_SQL)
                .bind(s)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };
    let found = seen.is_some();
    let (body, card, answer) = seen.unwrap_or_default();
    let named = super::mcp::permission_request::chip_name(
        None,
        if card {
            answer.as_deref()
        } else {
            body.as_deref()
        },
    );
    // 화면은 `answer` 로 제 언어의 앞머리를 붙이고, `name` 은 옛 앱이 그대로 쓴다.
    let (name, answer) = match card {
        true => {
            let a = named.unwrap_or_default();
            let n = match a.is_empty() {
                true => ANSWERED.to_owned(),
                false => format!("{ANSWERED}: {a}"),
            };
            (Some(n), Some(a))
        }
        false => (named, None),
    };
    Ok(json!({
        "visible": true, "canAdd": why.is_none(), "why": why, "open": open, "everyone": everyone, "canRevoke": false,
        "name": name, "answer": answer,
        "messageId": found.then_some(source).flatten().unwrap_or(thread),
    }))
}

/// 위임장 주인에게는 이 카드로 더한 허락을 뺄 수 있다고 덧붙인다 — 카드나 뿌리를 볼 수 있는지는 보지 않고, 머지 판정이 다시 꺼졌어도
/// 그렇다(빼는 길도 주인인지만 본다).
/// 다른 칸은 그대로 둔다.
pub async fn with_revoke(
    mut v: Value,
    agent: &str,
    request: &str,
    viewer: &str,
) -> sqlx::Result<Value> {
    if super::work_line_revoke::offered(agent, request, viewer).await? {
        v["canRevoke"] = json!(true);
    }
    Ok(v)
}

/// `GET /agents/{id}/permission-requests/{request}/work`.
pub async fn view_route(
    RequireAccount(me, auth): RequireAccount,
    Path((agent, request)): Path<(String, String)>,
) -> Response {
    if !is_uuid(&agent) || !is_uuid(&request) {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "ids must be uuids");
    }
    let session = super::decide_routes::human_session(&me, &auth);
    let v = match MERGE.get() {
        None => Ok(hidden()),
        Some(pool) => match pool.acquire().await {
            Ok(mut c) => view(&mut c, &agent, &request, &me.id, session).await,
            Err(e) => Err(e),
        },
    };
    let v = match v {
        Ok(v) if session => with_revoke(v, &agent, &request, &me.id).await,
        v => v,
    };
    match v {
        Ok(v) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/json; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            v.to_string(),
        )
            .into_response(),
        Err(e) => internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::permission_card as pc;

    fn card(mandate: bool) -> Map<String, Value> {
        let once = pc::Once {
            number: 7,
            head_sha: "a".repeat(40),
            reason: "no_mandate_line".into(),
            failed_checks: vec![],
        };
        let chip = mandate.then(|| ("m1", json!({ "id": "m1", "name": "비밀 이름" })));
        let pr = pc::merge_request_meta(
            "r",
            "a",
            Some("o"),
            "repo:o/r",
            "why",
            &once,
            "t0",
            "t1",
            chip,
        );
        pc::merge_card_meta(pr, false)
    }

    fn ids(m: &Map<String, Value>) -> Vec<&str> {
        m["ask"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect()
    }

    /// 오래 가는 선택지는 하나로 바뀌고, 위임장의 이름·id 는 카드에 남지 않는다. [이번 한 번]의 한도는 그대로다.
    #[test]
    fn a_work_card_offers_only_the_work() {
        for with in [true, false] {
            let mut m = card(with);
            mark(&mut m);
            assert_eq!(ids(&m), ["approve_work", "deny"]);
            assert!(m["ask"]["options"][0].get("recommended").is_none());
            let pr = &m["permissionRequest"];
            assert_eq!(pr["work"], json!({}));
            assert!(pr.get("mandate").is_none() && pr.get("mandateId").is_none());
            let mut limits: Vec<_> = pr["line"]["limits"].as_object().unwrap().keys().collect();
            limits.sort();
            assert_eq!(limits, ["approve_once", "approve_work"]);
            assert!(!Value::Object(m).to_string().contains("비밀"));
        }
        let mut m = card(true);
        drop_standing(&mut m);
        assert_eq!(ids(&m), ["deny"]);
        assert_eq!(m["permissionRequest"]["work"], json!({ "closed": true }));
    }
}
