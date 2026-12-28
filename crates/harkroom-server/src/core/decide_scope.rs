//! MG3 — 범위 카드(「이 범위 안 머지」)의 승인 쓰기. [`super::decide_approve::approve_write`] 가 요청 줄을 잠근 tx 안에서 부른다.
//!
//! 승인은 **줄 하나**가 전부다 — `account_grant` 를 쓰지 않는다. 줄은 자동 진행을 켠 글의 위임장(`thread_plan.auto_mandate`)에
//! `via = 'scope'`, `agent_ids = [요청한 에이전트]` 로 선다. 허용 방식이라 아래가 **모두** 맞을 때만 쓴다:
//! - 요청 줄이 kind `scope` 이고 선택지가 `approve_scope` 다(어긋나면 409 `bad_decision`).
//! - 누른 사람이 **에이전트 소유자**다(호출 범위만 있는 사람은 403).
//! - 원본 카드의 버튼이다(거울·묶음·글 승인은 409) — 사람 세션은 입구가 본다.
//! - 계획판을 `for share` 로 잠그고 청할 때와 같은 판정을 다시 돌린 값이 **카드에 실린 limits 와 글자까지 같다**
//!   (그 사이 자동 진행이 꺼졌거나 다시 켜졌거나 관리자가 바뀌었으면 409, 쓰기 없음).
//!
//! 잠금은 자동 진행 끄기와 세운다: 끄기가 먼저 커밋했으면 여기서 `auto_off`, 승인이 먼저면 끄기가 같은 tx 에서 이 줄을 회수한다
//! ([`super::merge_scope::revoke_for_thread`]). 같은 스레드·같은 저장소의 살아 있는 옛 범위 줄은 새 줄을 쓰기 전에 회수한다.
//! 쓰는 칸이 없는 서버·꺼진 스위치는 쓰기 없이 거절한다(다른 길로 넘기지 않는다).
use super::decide_approve::{
    APPROVE_AUDIT, APPROVE_UPDATE_CARD, APPROVE_UPDATE_REQUEST, ApproveArgs, ApproveOutcome,
    MANDATE_LINE_FAILED_STATUS, READ_LOCKED_TARGET, TIMES, line_via, mandate_core_on,
    mandate_line_failed_message, refused, without_lock,
};
use super::decide_core::{AuditDetail, Decision, LockedRequest, audit_detail};
use super::mandate_line_write::{
    LINE_AUDIT, LineArgs, LineKind, add_line_from_request, can_add_line,
};
use super::mcp::permission_scope as ps;
use super::merge_scope as ms;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;

/// 범위 승인이 승인 풀에서 더 쓰는 칸 — homelab GRANT 와 같아야 한다. 승인 칸·위임장 줄 칸
/// ([`super::decide_approve::APPROVE_PRIVILEGES`]·[`super::decide_approve::MANDATE_LINE_PRIVILEGES`])에 더한다.
/// `for share` 는 그 표의 UPDATE 칸이 하나라도 있어야 한다 — 자동 진행 끄기가 이미 쓰는 `thread_plan.auto_mandate` 를 든다.
pub const SCOPE_APPROVE_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_plan.root_id", "SELECT"),
    ("thread_plan.doc", "SELECT"),
    ("thread_plan.auto_until", "SELECT"),
    ("thread_plan.auto_at", "SELECT"),
    ("thread_plan.auto_range", "SELECT"),
    ("thread_plan.auto_mandate", "SELECT"),
    ("thread_plan.auto_mandate", "UPDATE"),
    ("message.id", "SELECT"),
    ("message.meta", "SELECT"),
    ("mandate_line.id", "SELECT"),
    ("mandate_line.via", "SELECT"),
    ("mandate_line.scope", "SELECT"),
    ("mandate_line.limits", "SELECT"),
    ("mandate_line.revoked_at", "SELECT"),
    ("mandate_line.revoked_at", "UPDATE"),
];

static SCOPE_CORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 범위 승인을 쓸 수 있는가 — 기동 때 [`check_scope_core`] 가 정한다. 위임장 줄 칸(C1)이 꺼져 있으면 같이 꺼진다.
pub fn scope_core_on() -> bool {
    mandate_core_on()
        && ms::revoke_core_on()
        && SCOPE_CORE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 승인 풀에 [`SCOPE_APPROVE_PRIVILEGES`] 가 다 있는가 — 스위치가 `off` 가 아닐 때 기동에서 한 번. 없으면 「merge scope approve off」.
pub async fn check_scope_core(pool: &sqlx::PgPool) -> bool {
    // 회수 칸이 먼저다 — 회수할 수 없으면 줄을 세우지 않는다.
    let revoke = matches!(
        crate::write::missing_in(pool, ms::REVOKE_PRIVILEGES, &[]).await,
        Ok(m) if m.is_empty()
    );
    if !revoke {
        eprintln!("front: merge scope revoke off — missing privileges or check failed");
    }
    ms::set_revoke_core(revoke);
    let on = match crate::write::missing_in(pool, SCOPE_APPROVE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: merge scope approve off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!(
                "front: merge scope approve off — privilege check failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    };
    SCOPE_CORE.store(on, std::sync::atomic::Ordering::Relaxed);
    on && revoke
}

/// 시험용 — 권한 대조 없이 켠다(DB 시험이 승인 코어를 직접 부른다).
pub fn set_scope_core_for_test(on: bool) {
    ms::set_revoke_core(on);
    SCOPE_CORE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub const BAD_DECISION_SCOPE: &str =
    "a scope request is approved only with its own approve_scope button, by the agent's owner";
pub const SCOPE_OWNER_ONLY: &str = "only the agent's owner can approve a merge scope";
pub const SCOPE_UNAVAILABLE: &str = "scope approval is not available on this server";
pub const SCOPE_CHANGED: &str =
    "auto progress changed after this card was raised — the agent has to ask again";
pub const SCOPE_NO_MANDATE: &str = "this auto progress run has no mandate to hold the scope — turn it on again from your own message";

/// 계획판 줄 잠금 — 자동 진행 끄기(UPDATE)와 세운다.
const LOCK_PLAN: &str = "select doc::text, auto_until, (extract(epoch from auto_at) * 1000)::bigint, \
       coalesce(auto_range, '{}'::jsonb)::text, auto_mandate::text \
     from thread_plan where root_id = $1::uuid for share";
/// 카드에 실린 limits(청할 때 서버가 적은 값).
const CARD_LIMITS: &str = "select (meta->'permissionRequest'->'line'->'limits'->'approve_scope')::text \
     from message where id = $1::uuid";
/// 같은 스레드·같은 저장소의 살아 있는 옛 범위 줄을 회수한다.
const REVOKE_SAME: &str = "update mandate_line set revoked_at = $3::timestamptz \
     where via = 'scope' and revoked_at is null and limits->>'thread' = $1 and scope = $2 returning id::text";
const REVOKE_AUDIT: &str = "insert into audit_log (action, actor_id, target, detail) \
     values ('mandate.line.revoked', $1::uuid, $2, $3::jsonb)";

type PlanLock = (String, Option<String>, Option<i64>, String, Option<String>);

/// 쓰기 전 차례 판정(순수) — `None` 이면 쓰기로 간다.
#[allow(clippy::too_many_arguments)]
pub fn precheck(
    kind: &str,
    decision: Decision,
    has_once: bool,
    expired: bool,
    as_owner: bool,
    via: &str,
    has_card: bool,
    mode: ms::Mode,
    core_on: bool,
) -> Option<(u16, &'static str, &'static str)> {
    if kind != "scope" || decision != Decision::ApproveScope || has_once {
        return Some((409, "bad_decision", BAD_DECISION_SCOPE));
    }
    if expired {
        return Some((
            409,
            "request_expired",
            super::card_state::REQUEST_EXPIRED_MESSAGE,
        ));
    }
    if !as_owner {
        return Some((403, "forbidden", SCOPE_OWNER_ONLY));
    }
    if via != "button" || !has_card {
        return Some((409, "bad_decision", BAD_DECISION_SCOPE));
    }
    if mode == ms::Mode::Off {
        return Some((409, "scope_off", ps::refusal_message("scope_off")));
    }
    if !core_on {
        return Some((409, "scope_unavailable", SCOPE_UNAVAILABLE));
    }
    None
}

/// 쓸 줄 — [`ready_scope`] 가 판정을 다 지난 값.
struct ReadyScope<'a> {
    card: &'a str,
    target: String,
    channel_id: Option<String>,
    thread: String,
    ready: ps::Ready,
    limits: Value,
    mandate_id: String,
}

/// 쓰기 전 판정 — 계획판은 `plan_sql` 로 읽는다(쓸 때는 잠그는 [`LOCK_PLAN`]).
#[allow(clippy::too_many_arguments)]
async fn ready_scope<'a>(
    conn: &mut PgConnection,
    locked: &'a LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
    mode: ms::Mode,
    owners: &ms::Owners,
    core_on: bool,
    plan_sql: &'static str,
) -> sqlx::Result<Result<ReadyScope<'a>, ApproveOutcome>> {
    if let Some((status, code, message)) = precheck(
        &locked.kind,
        decision,
        args.has_once,
        locked.expired,
        as_owner,
        line_via(args),
        locked.card_message_id.is_some(),
        mode,
        core_on,
    ) {
        return Ok(Err(refused(status, code, message)));
    }
    let Some(card) = locked.card_message_id.as_deref() else {
        return Ok(Err(refused(409, "bad_decision", BAD_DECISION_SCOPE)));
    };
    let (target, channel_id, thread_root_id): (String, Option<String>, Option<String>) =
        sqlx::query_as(READ_LOCKED_TARGET)
            .bind(args.request_id)
            .fetch_one(&mut *conn)
            .await?;
    let Some(thread) = thread_root_id.as_deref() else {
        return Ok(Err(refused(
            409,
            "auto_off",
            ps::refusal_message("auto_off"),
        )));
    };
    // 계획판을 잠그고 청할 때와 같은 판정을 다시 돌린다 — 값은 계획판 줄에서만 온다.
    let plan: Option<PlanLock> = sqlx::query_as(plan_sql)
        .bind(thread)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((doc, auto_until, auto_at, range, auto_mandate)) = plan else {
        return Ok(Err(refused(
            409,
            "auto_off",
            ps::refusal_message("auto_off"),
        )));
    };
    let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
    let range_steps = serde_json::from_str::<Map<String, Value>>(&range)
        .map(|m| m.len())
        .unwrap_or(0);
    let row = ps::PlanRow {
        doc: &doc,
        auto_until: auto_until.as_deref(),
        auto_at_ms: auto_at,
        range_steps,
    };
    let repo = target.strip_prefix("repo:").unwrap_or(&target);
    let ready = match ps::decide(
        mode,
        owners,
        repo,
        args.agent_id,
        Some(&row),
        super::msg_post::now_ms(),
    ) {
        Ok(r) if r.scope == target => r,
        Ok(_) => {
            return Ok(Err(refused(
                409,
                "bad_repo",
                ps::refusal_message("bad_repo"),
            )));
        }
        Err(c) => return Ok(Err(refused(409, c, ps::refusal_message(c)))),
    };
    // 소유자가 본 카드와 지금 설 줄이 글자까지 같은가(회차·끝점·횟수·기한·게이트·base).
    let limits = ps::limits_json(&ready, thread);
    let shown: Option<Option<String>> = sqlx::query_scalar(CARD_LIMITS)
        .bind(card)
        .fetch_optional(&mut *conn)
        .await?;
    let shown: Option<Value> = shown.flatten().and_then(|s| serde_json::from_str(&s).ok());
    if shown.as_ref() != Some(&limits) {
        return Ok(Err(refused(409, "scope_changed", SCOPE_CHANGED)));
    }
    let Some(mandate_id) = auto_mandate else {
        return Ok(Err(refused(409, "mandate_unavailable", SCOPE_NO_MANDATE)));
    };
    Ok(Ok(ReadyScope {
        card,
        channel_id,
        thread: thread.to_owned(),
        ready,
        limits,
        mandate_id,
        target,
    }))
}

/// 지금 누르면 승인되나 — [`write`] 의 판정만, 잠그지도 쓰지도 않는다.
pub async fn can_write(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
) -> sqlx::Result<bool> {
    let r = ready_scope(
        conn,
        locked,
        args,
        decision,
        as_owner,
        ms::mode(),
        &ms::Owners::from_env(),
        scope_core_on(),
        without_lock(LOCK_PLAN, " for share"),
    )
    .await?;
    let Ok(r) = r else { return Ok(false) };
    let now: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&mut *conn)
        .await?;
    can_add_line(
        conn,
        LineArgs {
            mandate_id: &r.mandate_id,
            request_id: args.request_id,
            target: &r.target,
            card_message_id: Some(r.card),
            agent_id: args.agent_id,
            actor_id: args.actor_id,
            via: ms::VIA,
            kind: LineKind::MergeScope,
            now: &now,
            until: None,
            merge_once: Some(&r.limits),
        },
    )
    .await
}

pub async fn write(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
) -> sqlx::Result<ApproveOutcome> {
    write_with(
        conn,
        locked,
        args,
        decision,
        as_owner,
        ms::mode(),
        &ms::Owners::from_env(),
        scope_core_on(),
    )
    .await
}

/// [`write`] 의 몸통 — 스위치·허용 owner·칸 여부를 인자로 받는다(시험이 직접 부른다).
#[allow(clippy::too_many_arguments)]
pub async fn write_with(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
    mode: ms::Mode,
    owners: &ms::Owners,
    core_on: bool,
) -> sqlx::Result<ApproveOutcome> {
    let r = match ready_scope(
        conn, locked, args, decision, as_owner, mode, owners, core_on, LOCK_PLAN,
    )
    .await?
    {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    let ReadyScope {
        card,
        target,
        channel_id,
        thread,
        ready,
        limits,
        mandate_id,
    } = r;
    let thread = thread.as_str();
    let (now, now_iso, _, _): (String, String, String, String) = sqlx::query_as(TIMES)
        .bind(super::decide_approve::TOOL_GRANT_TTL)
        .fetch_one(&mut *conn)
        .await?;
    let replaced: Vec<String> = sqlx::query_scalar(REVOKE_SAME)
        .bind(thread)
        .bind(&target)
        .bind(&now)
        .fetch_all(&mut *conn)
        .await?;
    let line = add_line_from_request(
        conn,
        LineArgs {
            mandate_id: &mandate_id,
            request_id: args.request_id,
            target: &target,
            card_message_id: Some(card),
            agent_id: args.agent_id,
            actor_id: args.actor_id,
            via: ms::VIA,
            kind: LineKind::MergeScope,
            now: &now,
            until: None,
            merge_once: Some(&limits),
        },
    )
    .await?;
    if !line.ok() {
        // 줄이 승인의 전부다 — 커밋하지 않으므로 위의 회수도 되돌아간다.
        return Ok(refused(
            MANDATE_LINE_FAILED_STATUS,
            "mandate_line_failed",
            mandate_line_failed_message(line.code()),
        ));
    }
    for id in &replaced {
        let detail =
            json!({ "lineId": id, "via": ms::VIA, "thread": thread, "reason": "replaced" });
        sqlx::query(REVOKE_AUDIT)
            .bind(args.actor_id)
            .bind(format!("mandate_line:{id}"))
            .bind(crate::direct::audit_detail(detail).to_string())
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(APPROVE_UPDATE_REQUEST)
        .bind(args.request_id)
        .bind(args.actor_id)
        .bind(&now)
        .bind(Some(ready.until.as_str()))
        .bind(None::<&str>)
        .execute(&mut *conn)
        .await?;
    let mut patch = json!({
        "status": "granted", "decidedAt": now_iso, "decidedBy": args.actor_id,
        "grantExpiresAt": ready.until, "decidedByOwner": true,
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
        as_owner: true,
        thread_root_id: Some(thread),
        grant_expires_at: Some(ready.until.as_str()),
        grant_mode: None,
        bundle_message_id: None,
        mirror_message_id: None,
        chat: None,
    });
    sqlx::query(APPROVE_AUDIT)
        .bind(args.actor_id)
        .bind(args.agent_id)
        .bind(crate::direct::audit_detail(detail).to_string())
        .execute(&mut *conn)
        .await?;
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
        card_message_id: Some(card.to_owned()),
        grant_expires_at: Some(ready.until),
        grant_mode: None,
        answer_candidates: ANSWER_SCOPE,
        owner_notice: None,
    })
}

const ANSWER_SCOPE: &[&str] = &[ps::APPROVE];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_button_on_a_scope_card_writes() {
        use Decision::*;
        let ok = |kind, d, once, expired, owner, via, card, mode, core| {
            precheck(kind, d, once, expired, owner, via, card, mode, core).map(|r| r.1)
        };
        let s = ms::Mode::Shadow;
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                false,
                false,
                true,
                "button",
                true,
                s,
                true
            ),
            None
        );
        // 꼴이 어긋나면 누구든 bad_decision — 다른 카드의 범위 선택지, 범위 카드의 다른 승인.
        for (kind, d) in [
            ("merge", ApproveScope),
            ("tool", ApproveScope),
            ("command", ApproveScope),
            ("scope", Approve),
            ("scope", ApproveMandate),
            ("scope", ApproveNewMandate),
            ("scope", ApproveOnce),
            ("scope", ApproveHour),
            ("scope", ApproveTurn),
        ] {
            assert_eq!(
                ok(kind, d, false, false, true, "button", true, s, true),
                Some("bad_decision"),
                "{kind} {d:?}"
            );
        }
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                true,
                false,
                true,
                "button",
                true,
                s,
                true
            ),
            Some("bad_decision")
        );
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                false,
                true,
                true,
                "button",
                true,
                s,
                true
            ),
            Some("request_expired")
        );
        // 소유자가 아니면 403 — 호출 범위만으로는 안 된다.
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                false,
                false,
                false,
                "button",
                true,
                s,
                true
            ),
            Some("forbidden")
        );
        for via in ["mirror", "bundle", "chat", "scope", ""] {
            assert_eq!(
                ok(
                    "scope",
                    ApproveScope,
                    false,
                    false,
                    true,
                    via,
                    true,
                    s,
                    true
                ),
                Some("bad_decision"),
                "{via}"
            );
        }
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                false,
                false,
                true,
                "button",
                false,
                s,
                true
            ),
            Some("bad_decision")
        );
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                false,
                false,
                true,
                "button",
                true,
                ms::Mode::Off,
                true
            ),
            Some("scope_off")
        );
        assert_eq!(
            ok(
                "scope",
                ApproveScope,
                false,
                false,
                true,
                "button",
                true,
                s,
                false
            ),
            Some("scope_unavailable")
        );
    }
}
