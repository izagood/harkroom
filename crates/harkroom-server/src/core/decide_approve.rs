//! S5.3 B2 — 권한 카드 **승인** 중 소유자만 하는 길(TS `decidePermissionRequest` 의 그 갈래):
//! - `tool` + `approve` → 7일 `tool.allow` grant(`account_grant` upsert, `allow_agent_cause = false`) + 감사 `grant.given`.
//! - `command` + `approve_once`·`approve_hour` → 명령을 **다시 판정**한 뒤 1시간 `command_grant`(요청 줄의 `file_digests` 를 옮김).
//!
//! 둘 다 요청 줄 `granted`·카드 meta·감사 `permission.approved`·`grant.changed`(outbox) 를 **한 tx** 에 쓴다.
//!
//! S5.3 C1 — 요청 줄에 위임장(`mandate_id`)이 있으면 tool 7일 승인(`approve`·`approve_mandate`)은 grant 와 함께 그 위임장에 줄 하나를
//! 적고([`super::mandate_line_write`], savepoint — 줄이 실패해도 결정은 남는다), `approve_turn`(이번 턴만)은 grant 없이 줄 하나가
//! 승인의 전부라 줄이 실패하면 409 `mandate_line_failed` 로 아무것도 커밋하지 않는다. 줄 감사(`mandate.line.added`·`add_failed`)도 같은 tx.
//!
//! S5.3 C3 — 위임장 있는 command `approve_once`·`approve_hour` 도 1시간 `command_grant` 와 함께 그 위임장에 cap `command` 줄 하나
//! (기한 1시간, 「이번 한 번」은 `uses: 1`)를 적는다. grant 를 썼으므로 줄이 실패하면 savepoint 로 줄만 되돌리고 결정은 남긴다(TS 와 같음).
//!
//! 맡는 꼴은 [`super::decide_core::rust_takes`] 가 정한다(그 목록 밖은 처음부터 TS). 소유자가 아닌 사람의 승인은 쓰기 없는 거절까지
//! Rust 가 답하고, 쓰는 길은 소유자 알림 줄을 쓸 칸이 있을 때만 맡는다(없으면 쓰기 전에 TS).
//!
//! TS 와 다른 점(덜 여는 쪽): TS 는 감사·`grant.given`·이벤트를 커밋 **뒤**에 쓰고 실패를 삼킨다. 여기서는 결정과 같은 tx 라
//! 감사가 실패하면 grant 도 남지 않는다(`internal`, TS 로 넘기지 않음).
use super::decide_core::{
    AfterVerdict, AuditDetail, Decision, FORBIDDEN_MESSAGE, LockRetryError, LockedRequest,
    MAX_RESTARTS, Recheck, Shape, Verdict, after_verdict, audit_detail, has_lock_fn_privilege,
    lock_request, may_decide_for_locked, recheck_locked, retry_lock_once,
};
use super::decide_stage::Need;
use super::mandate_card_thread::{
    MANDATE_CREATED_AUDIT, Made, can_open_mandate, card_stamp_sql, mandate_delegator,
    mandate_for_card_thread, request_stamp_sql,
};
use super::mandate_line_write::{
    LINE_AUDIT, LineArgs, LineKind, add_line_from_request, can_add_line, line_scope,
};
use super::msg_read::is_uuid;
use super::permission_card::{offers, offers_standing};
use super::readiness::Gate;
use harkroom_proto::tool_rules::{ExactCommandVerdict, validate_exact_command};
use serde_json::{Value, json};
use sqlx::PgConnection;

/// 승인 쓰기 역할의 표·칸 권한. 거절의 칸([`super::decide_core::DENY_PRIVILEGES`])에 grant·이벤트 쓰기를 더한다.
/// 이것과 잠금 함수 EXECUTE 가 **둘 다** 있을 때만 [`approve_pool`] 이 풀을 준다(fail-closed — 없으면 TS 가 받는다).
pub const APPROVE_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request.status", "UPDATE"),
    ("permission_request.decided_at", "UPDATE"),
    ("permission_request.decided_by", "UPDATE"),
    ("permission_request.grant_expires_at", "UPDATE"),
    ("permission_request.grant_mode", "UPDATE"),
    ("message.meta", "UPDATE"),
    ("audit_log", "INSERT"),
    ("command_grant", "INSERT"),
    ("account_grant", "INSERT"),
    ("account_grant.granted_by", "UPDATE"),
    ("account_grant.granted_at", "UPDATE"),
    ("account_grant.expires_at", "UPDATE"),
    ("account_grant.allow_agent_cause", "UPDATE"),
    ("event_outbox", "INSERT"),
];
/// S5.3 C1 — 있는 위임장에 줄을 쓰는 칸. [`APPROVE_PRIVILEGES`] 에 더해 이것도 다 있을 때만 위임장 있는 승인을 Rust 가 맡는다
/// ([`mandate_core_on`], fail-closed — 없으면 「permission mandate core off」를 남기고 그 꼴은 TS). `for share` 는 그 표의 UPDATE 칸이
/// 하나라도 있어야 하므로 `mandate.last_activity_at` UPDATE 를 함께 요구한다.
pub const MANDATE_LINE_PRIVILEGES: &[(&str, &str)] = &[
    ("mandate", "SELECT"),
    ("mandate.last_activity_at", "UPDATE"),
    ("mandate_line", "INSERT"),
    // 자동화 위임장의 유효성(골든 `grant_valid_mandate_owner`)이 읽는 4칸만 — 표 단위 SELECT 를 요구하면 운영 쓰기 롤이
    // 수신 비밀 칸(`ingress_token_hash`·`ingress_secret_enc`)까지 읽게 된다(security 11-18, `tests/automation_grant.rs` 가 본다).
    ("automation.id", "SELECT"),
    ("automation.deleted_at", "SELECT"),
    ("automation.enabled", "SELECT"),
    ("automation.approved_at", "SELECT"),
    ("agent_config", "SELECT"),
];

static MANDATE_CORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// S5.3 C2 — 카드 스레드에 위임장을 **새로 세우는** 칸(`approve_new_mandate`). [`MANDATE_LINE_PRIVILEGES`] 에 더해 이것도 다 있을 때만
/// 위임장 없는 `approve_new_mandate` 를 Rust 가 맡는다(fail-closed — 없으면 「permission new mandate core off」, 그 꼴은 TS).
/// 머리 글 `for update` 는 `message` 의 UPDATE 칸(`message.meta`, [`APPROVE_PRIVILEGES`])으로 된다.
pub const NEW_MANDATE_PRIVILEGES: &[(&str, &str)] = &[
    ("mandate.owner_account_id", "INSERT"),
    ("mandate.delegator_account_id", "INSERT"),
    ("mandate.root_message_id", "INSERT"),
    ("mandate.channel_id", "INSERT"),
    ("mandate.thread_root_id", "INSERT"),
    ("mandate.created_at", "INSERT"),
    ("mandate.last_activity_at", "INSERT"),
    ("message.mandate_id", "UPDATE"),
    ("permission_request.mandate_id", "UPDATE"),
];

static NEW_MANDATE_CORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 위임장 없는 `approve_new_mandate`(C2)를 Rust 가 맡는가 — [`check_mandate_core`] 가 C1 칸과 함께 정한다.
pub fn new_mandate_core_on() -> bool {
    mandate_core_on() && NEW_MANDATE_CORE.load(std::sync::atomic::Ordering::Relaxed)
}

/// S5.3 C3 — 위임장 있는 command 승인을 Rust 가 맡는가. 새 칸은 없다 — 줄은 C1 칸([`MANDATE_LINE_PRIVILEGES`]), 명령 grant 는
/// B2 칸([`APPROVE_PRIVILEGES`] 의 `command_grant` INSERT)으로 쓴다. 그래서 C1 스위치를 그대로 따른다(fail-closed —
/// C1 이 꺼지면 「permission mandate command core off」를 남기고 그 꼴은 TS).
pub fn mandate_command_core_on() -> bool {
    mandate_core_on()
}

/// 위임장 있는 승인(C1)을 Rust 가 맡는가 — 기동 때 [`check_mandate_core`] 가 정한다.
pub fn mandate_core_on() -> bool {
    MANDATE_CORE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 승인 풀에 [`MANDATE_LINE_PRIVILEGES`] 가 다 있는가 — 기동 때 한 번. 없으면 「permission mandate core off」.
pub async fn check_mandate_core(pool: &sqlx::PgPool) -> bool {
    let on = match crate::write::missing_in(pool, MANDATE_LINE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: permission mandate core off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!(
                "front: permission mandate core off — privilege check failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    };
    MANDATE_CORE.store(on, std::sync::atomic::Ordering::Relaxed);
    if !on {
        eprintln!("front: permission mandate command core off — follows permission mandate core");
    }
    let new_on = on
        && match crate::write::missing_in(pool, NEW_MANDATE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: permission new mandate core off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!(
                    "front: permission new mandate core off — privilege check failed ({})",
                    crate::db_trace::kind(&e)
                );
                false
            }
        };
    NEW_MANDATE_CORE.store(new_on, std::sync::atomic::Ordering::Relaxed);
    on
}

/// S5.4 12e — 승인 길이 만료를 만났을 때 그 자리에서 카드를 닫는 칸(TS `expirePermissionRequests(requestId)`).
/// 만료 루프와 같은 칸([`crate::loops::permission_expire::PERMISSION_EXPIRE_PRIVILEGES`]) — 승인 칸에 더해 `inbox` INSERT 가 새로 든다.
/// 다 있을 때만 승인 길의 만료 409 를 Rust 가 답한다(fail-closed — 없으면 「permission decide expire core off」, 그 꼴은 TS).
static DECIDE_EXPIRE_CORE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 승인 길의 만료(409 `request_expired` + 카드 닫기)를 Rust 가 맡는가.
pub fn decide_expire_core_on() -> bool {
    DECIDE_EXPIRE_CORE.load(std::sync::atomic::Ordering::Relaxed)
}

static DENY_EXPIRE_CORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 거절 길의 만료(409 `request_expired` + 카드 닫기)를 Rust 가 맡는가 — 거절 풀에 만료 칸이 다 있을 때만.
pub fn deny_expire_core_on() -> bool {
    DENY_EXPIRE_CORE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 거절 풀에 만료 칸이 다 있는가 — 기동 때 한 번(거절 칸에 더해 `inbox`·`event_outbox` INSERT·시퀀스 USAGE).
pub async fn check_deny_expire_core(pool: &sqlx::PgPool) -> bool {
    let on = expire_privileges_ok(pool, "deny").await;
    DENY_EXPIRE_CORE.store(on, std::sync::atomic::Ordering::Relaxed);
    on
}

/// 승인 풀에 만료 칸이 다 있는가 — 기동 때 한 번.
pub async fn check_decide_expire_core(pool: &sqlx::PgPool) -> bool {
    let on = expire_privileges_ok(pool, "decide").await;
    DECIDE_EXPIRE_CORE.store(on, std::sync::atomic::Ordering::Relaxed);
    on
}

async fn expire_privileges_ok(pool: &sqlx::PgPool, which: &str) -> bool {
    use crate::loops::permission_expire as pe;
    match crate::write::missing_in(
        pool,
        pe::PERMISSION_EXPIRE_PRIVILEGES,
        pe::PERMISSION_EXPIRE_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: permission {which} expire core off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!(
                "front: permission {which} expire core off — privilege check failed ({})",
                crate::db_trace::kind(&e)
            );
            false
        }
    }
}

/// TS `request_expired` 문구(골든).
/// TS `select reason from merge_denial where id = $1`(merge 7일 승인의 CI 거절 대조, 쓰기 전).
const DENIAL_REASON: &str = "select reason from merge_denial where id = $1::uuid";
/// TS `MERGE_NO_MANDATE_MESSAGE`(골든).
pub const MERGE_NO_MANDATE_MESSAGE: &str = "a merge cannot be approved for 7 days without a mandate on this thread — approve the merge once from the refusal card, or approve from a thread you started";
pub use super::card_state::REQUEST_EXPIRED_MESSAGE;

pub const APPROVE_SEQUENCE_PRIVILEGES: &[(&str, &str)] = &[("event_outbox_id_seq", "USAGE")];

/// TS `PERMISSION_GRANT_TTL_MS`(7일)·`COMMAND_GRANT_TTL_MS`(1시간) — 시험이 TS 원문과 대조한다.
pub const TOOL_GRANT_TTL: &str = "7 days";
pub const COMMAND_GRANT_TTL: &str = "1 hour";

pub async fn approve_pool(pool: &sqlx::PgPool) -> Option<sqlx::PgPool> {
    match crate::write::missing_in(pool, APPROVE_PRIVILEGES, APPROVE_SEQUENCE_PRIVILEGES).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => {
            eprintln!("front: permission approve core off — missing privileges {m:?}");
            return None;
        }
        Err(e) => {
            eprintln!(
                "front: permission approve core off — privilege check failed ({})",
                crate::db_trace::kind(&e)
            );
            return None;
        }
    }
    match has_lock_fn_privilege(pool).await {
        Ok(true) => Some(pool.clone()),
        Ok(false) => {
            eprintln!("front: permission approve core off — no EXECUTE on the lock fn");
            None
        }
        Err(e) => {
            eprintln!(
                "front: permission approve core off — lock fn check failed ({})",
                crate::db_trace::kind(&e)
            );
            None
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ApproveArgs<'a> {
    pub agent_id: &'a str,
    pub request_id: &'a str,
    pub actor_id: &'a str,
    /// `approve`·`approve_mandate`·`approve_turn`·`approve_once`·`approve_hour`.
    pub option: &'a str,
    /// 카드 길이면 카드 meta 에 1회 머지 값(`permissionRequest.once`)이 있는가 — TS `onceFromCard`(REST `approve-once` 는 본문). 머지 거절 카드가 아니면 쓰기 없는 409 `not_once`.
    pub has_once: bool,
    /// 카드의 1회 머지 값(TS `onceFromCard`, gh 계정은 비움 — 오퍼레이터가 고른다). 머지 [이번 한 번]만 쓴다.
    pub once: Option<&'a super::decide_merge_once::Once>,
    pub bundle_message_id: Option<&'a str>,
    /// S5.5 d — 거울 카드에서 왔으면 그 거울 글 id(카드 meta `decidedVia`·감사·위임장 줄 `via: 'mirror'`).
    pub mirror_message_id: Option<&'a str>,
    /// P3b-2 — 글 승인에서 왔으면 그 글(카드 meta `decidedVia`·감사·위임장 줄 `via: 'chat'`).
    pub chat: Option<super::decide_core::ChatVia<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApproveOutcome {
    /// 쓰고 커밋했다. 카드 답은 호출자 몫 — `answer_candidates` 중 카드에 있는 첫 것(TS `answerOptionId`).
    Granted {
        /// TS 결과 `status` — `granted` 또는 머지 1회의 `approved_once`.
        status: &'static str,
        /// 머지 1회 승인의 기한(TS `approvalExpiresAt`).
        approval_expires_at: Option<String>,
        card_message_id: Option<String>,
        grant_expires_at: Option<String>,
        grant_mode: Option<&'static str>,
        answer_candidates: &'static [&'static str],
        /// P3 B4e — 소유자가 아닌 사람의 승인이면 커밋·카드 답 뒤에 소유자에게 알릴 거리(TS `notifyOwnerOfUserDecision`).
        owner_notice: Option<Box<super::decide_owner_notice::OwnerNotice>>,
    },
    Refused {
        status: u16,
        code: &'static str,
        message: String,
    },
    HandToTs,
}

#[derive(Debug)]
pub enum ApproveError {
    Lock(LockRetryError),
    RestartsExhausted,
}

/// TS `not_once` 문구(골든).
/// TS `decidePermissionRequest` 의 `bad_decision` 문구(골든).
pub const BAD_DECISION_COMMAND_MANDATE: &str =
    "an exact-command request is approved once (or for an hour) — not for a mandate";
pub const BAD_DECISION_TURN: &str =
    "only a tool request on a mandate thread can be approved for one turn";
pub const BAD_DECISION_WEEK: &str = "7 days is only for an exact-command request";
pub const BAD_DECISION_HOUR: &str = "once/hour is only for an exact-command request";
pub const NOT_OFFERED: &str =
    "this card does not offer a lasting approval — choose one of the options on the card";
const CARD_OPTIONS: &str = "select meta->'ask'->'options' from message where id = $1::uuid";
pub const NOT_ONCE_MESSAGE: &str = "only a card raised from a merge refusal can approve one merge";

pub(super) fn refused(
    status: u16,
    code: &'static str,
    message: impl Into<String>,
) -> ApproveOutcome {
    ApproveOutcome::Refused {
        status,
        code,
        message: message.into(),
    }
}

fn not_found() -> ApproveOutcome {
    refused(
        404,
        "not_found",
        "no such permission request for this agent",
    )
}

pub const NOT_GRANTABLE_MESSAGE: &str =
    "this command is no longer grantable — the agent has to ask again";

/// TS `answerOptionId` 후보 — command: `[hour→approve_hour | approve_once, approve_once]`, tool: `[approve, approve_mandate, approve_new_mandate, approve, approve_once]`.
const ANSWER_HOUR: &[&str] = &["approve_hour", "approve_once"];
const ANSWER_COMMAND_TURN: &[&str] = &["approve_turn", "approve_once"];
const ANSWER_WEEK: &[&str] = &[super::approval_line::OPTION_WEEK, "approve_once"];
const ANSWER_ONCE: &[&str] = &["approve_once", "approve_once"];
const ANSWER_TOOL: &[&str] = &[
    "approve",
    "approve_mandate",
    "approve_new_mandate",
    "approve",
    "approve_once",
];
/// TS 후보는 `[decision, approve_mandate, …]` 라 approve_mandate 가 두 번 나온다 — 첫 일치를 고르므로 뒤의 것은 빼도 같다(security 낮음).
const ANSWER_TOOL_MANDATE: &[&str] = &[
    "approve_mandate",
    "approve_new_mandate",
    "approve",
    "approve_once",
];
/// TS `[approve_new_mandate, approve_mandate, approve_new_mandate, …]` — 같은 이유로 뒤의 approve_new_mandate 를 뺐다.
const ANSWER_TOOL_NEW_MANDATE: &[&str] = &[
    "approve_new_mandate",
    "approve_mandate",
    "approve",
    "approve_once",
];
const ANSWER_TOOL_TURN: &[&str] = &[
    "approve_turn",
    "approve_mandate",
    "approve_new_mandate",
    "approve",
    "approve_once",
];

pub const MANDATE_LINE_FAILED_STATUS: u16 = 409;

/// TS `mandate_unavailable` 문구(approve_new_mandate 가 이 스레드에 위임장을 세울 수 없을 때). 카드·묶음 답 입구는 이것을 받으면
/// `approve`(7일)로 한 번 더 한다(TS `decide` 와 같음, merge 는 처음부터 TS).
pub const MANDATE_UNAVAILABLE_MESSAGE: &str =
    "a mandate cannot be started on this thread — approve from a thread you started";

/// TS `mandate_line_failed` 문구.
pub fn mandate_line_failed_message(code: &str) -> String {
    format!(
        "the line could not be added to the mandate ({code}) — nothing was approved; the agent has to ask again"
    )
}

/// 결정 시각 하나(ms 로 자름 — TS `Date` 와 같은 정밀도)와 기한($1 interval). 모든 칸·카드·감사가 이 값을 쓴다.
/// (결정 시각, 결정 시각 ISO, 기한, 기한 ISO).
pub(super) const TIMES: &str = "with t as (select date_trunc('milliseconds', now()) as n) \
     select n::text, to_char(n at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
     (n + $1::interval)::text, to_char((n + $1::interval) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') from t";

/// 잠근 요청 줄의 나머지 칸(같은 tx, 이미 잠김).
pub(super) const READ_LOCKED_TARGET: &str = "select target, channel_id::text, thread_root_id::text \
     from permission_request where id = $1::uuid";

/// TS 와 같은 INSERT(`file_digests` 는 요청 줄에서 옮긴다). $5 single_use, $6 기한, $9 결정 시각.
pub const INSERT_COMMAND_GRANT: &str = "insert into command_grant (agent_id, channel_id, thread_root_id, command, single_use, \
     expires_at, granted_by, request_id, created_at, file_digests, lease_id) \
     select $1::uuid, $2::uuid, $3::uuid, $4, $5, $6::timestamptz, $7::uuid, $8::uuid, $9::timestamptz, r.file_digests, \
     r.origin_lease_id \
     from permission_request r where r.id = $8::uuid returning id::text";

fn insert_turn_grant_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| super::approval_line::insert_turn_grant(INSERT_COMMAND_GRANT))
}

/// TS 의 account_grant upsert — 소유자 승인(`byUser = false`)이라 늘 덮는다(`allow_agent_cause` 는 끈다).
pub const UPSERT_TOOL_GRANT: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
     values ($1::uuid, 'tool.allow', $2, $3::uuid, $4::timestamptz, false) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false";

/// merge 7일 승인의 account_grant upsert — capability 만 다르고 [`UPSERT_TOOL_GRANT`] 와 같다(소유자 승인이라 늘 덮는다).
pub const UPSERT_MERGE_GRANT: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
     values ($1::uuid, 'repo.merge', $2, $3::uuid, $4::timestamptz, false) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false";

/// P3 B4b — 소유자가 아닌 사람의 7일 승인 upsert(TS 와 같은 `where`): **살아 있는** grant 는 덮지 않는다(security 9 — 재승인으로
/// 기한을 늘리거나 소유자의 grant 를 제 이름으로 바꾸지 않는다). 시킨 사람별 줄([`super::grant_key`])이
/// 남아 있을 수 있어 같은 규칙의 살아 있는 줄이 하나라도 있으면 쓰지 않는다. 덮지 않았으면 줄이 돌아오지 않는다. $5 결정 시각.
pub const UPSERT_TOOL_GRANT_BY_USER: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
     select $1::uuid, 'tool.allow', $2, $3::uuid, $4::timestamptz, false \
      where not exists (select 1 from account_grant o where o.account_id = $1::uuid and o.capability = 'tool.allow' and o.scope = $2 \
        and o.repo = '' and o.repo_path = '' \
        and (o.expires_at is null or o.expires_at > $5::timestamptz)) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false \
       where account_grant.expires_at is not null and account_grant.expires_at <= $5::timestamptz \
     returning 1";
/// [`UPSERT_TOOL_GRANT_BY_USER`] 의 merge 판(capability 만 다르다).
pub const UPSERT_MERGE_GRANT_BY_USER: &str = "insert into account_grant (account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
     select $1::uuid, 'repo.merge', $2, $3::uuid, $4::timestamptz, false \
      where not exists (select 1 from account_grant o where o.account_id = $1::uuid and o.capability = 'repo.merge' and o.scope = $2 \
        and (o.expires_at is null or o.expires_at > $5::timestamptz)) \
     on conflict on constraint account_grant_pkey do update \
       set granted_by = excluded.granted_by, granted_at = now(), expires_at = excluded.expires_at, allow_agent_cause = false \
       where account_grant.expires_at is not null and account_grant.expires_at <= $5::timestamptz \
     returning 1";
/// 덮지 않은 grant 의 기한 — 카드·요청 줄·줄 기한에 그 값을 쓴다(TS 와 같음, 기한 없는 grant 면 새 기한을 그대로 둔다).
pub const KEPT_GRANT_EXPIRES: &str = "select expires_at::text, \
     to_char(expires_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
     from account_grant where account_id = $1::uuid and capability = $2 and scope = $3 and repo = '' and repo_path = '' \
     order by account_grant.expires_at desc nulls first limit 1";
/// TS `decidePermissionRequest` 의 `agentOwner`(소유자가 아닌 사람이 위임장을 세울 때 그 주인).
pub const AGENT_OWNER_SQL: &str =
    "select owner_account_id::text from agent_config where account_id = $1::uuid";
/// P3 B4 — 소유자가 아닌 사람의 승인 쓰기 칸(소유자 길에 더해). 덮지 않기 `where`·`returning`·기한 다시 읽기가 `account_grant` 를 읽는다.
pub const NON_OWNER_APPROVE_PRIVILEGES: &[(&str, &str)] = &[
    ("account_grant.account_id", "SELECT"),
    ("account_grant.capability", "SELECT"),
    ("account_grant.scope", "SELECT"),
    ("account_grant.expires_at", "SELECT"),
    ("account_grant.repo", "SELECT"),
    ("account_grant.repo_path", "SELECT"),
    ("agent_config.owner_account_id", "SELECT"),
];
/// P3 B4 — 소유자가 아닌 사람의 승인을 Rust 가 쓰는가. B4f(TS 대조 블록)와 함께 켰다 — 알림 칸이 없으면 [`non_owner_approve_on`] 이 거짓(TS).
pub const NON_OWNER_APPROVE_WIRED: bool = true;

/// 소유자가 아닌 사람의 승인 쓰기를 Rust 가 맡는가 — 코드가 다 붙었고([`NON_OWNER_APPROVE_WIRED`]) 소유자 알림 줄(B4e)을 쓸 수 있을 때만
/// ([`super::decide_owner_notice::owner_notice_core_on`], fail-closed). 아니면 쓰기 전에 TS 로 넘긴다.
pub fn non_owner_approve_on() -> bool {
    NON_OWNER_APPROVE_WIRED && super::decide_owner_notice::owner_notice_core_on()
}

pub const APPROVE_UPDATE_REQUEST: &str = "update permission_request set status = 'granted', decided_at = $3::timestamptz, \
     decided_by = $2::uuid, grant_expires_at = $4::timestamptz, grant_mode = $5 where id = $1::uuid";
pub const APPROVE_UPDATE_CARD: &str = super::decide_core::DENY_UPDATE_CARD;
pub const APPROVE_AUDIT: &str = "insert into audit_log (action, actor_id, target, detail) \
     values ('permission.approved', $1::uuid, $2, $3::jsonb)";
pub const GRANT_GIVEN_AUDIT: &str = "insert into audit_log (action, actor_id, target, detail) \
     values ('grant.given', $1::uuid, $2, $3::jsonb)";

/// 요청 줄을 잠근 뒤 같은 tx 에서 승인을 쓴다. 상태 대조 순서·문구는 TS 와 같다(거절과 같은 앞부분).
/// 위임장 줄의 `via`(TS `LineVia` — 입구의 `via.kind`).
pub fn line_via(args: ApproveArgs<'_>) -> &'static str {
    if args.bundle_message_id.is_some() {
        "bundle"
    } else if args.mirror_message_id.is_some() {
        "mirror"
    } else if args.chat.is_some() {
        "chat"
    } else {
        "button"
    }
}

/// P3 B4e — 소유자가 아닌 사람의 승인이면 알림 거리(TS `asOwner === false && decision !== 'deny'`, 기한은 `approval ?? grant`).
/// 요청 줄에 채널·스레드가 없으면(드문 옛 꼴) 알릴 스레드가 없어 만들지 않는다.
#[allow(clippy::too_many_arguments)]
pub(super) fn owner_notice(
    as_owner: bool,
    args: ApproveArgs<'_>,
    kind: &str,
    target: &str,
    channel_id: Option<&str>,
    thread_root_id: Option<&str>,
    status: &'static str,
    expires_at: Option<&str>,
) -> Option<Box<super::decide_owner_notice::OwnerNotice>> {
    if as_owner {
        return None;
    }
    Some(Box::new(super::decide_owner_notice::OwnerNotice {
        request_id: args.request_id.to_owned(),
        agent_id: args.agent_id.to_owned(),
        actor_id: args.actor_id.to_owned(),
        kind: kind.to_owned(),
        target: target.to_owned(),
        channel_id: channel_id?.to_owned(),
        thread_root_id: thread_root_id?.to_owned(),
        status,
        expires_at: expires_at.map(str::to_owned),
    }))
}

/// 잠근(또는 읽은) 요청 줄로 정한, 이 승인이 갈 길.
enum Step {
    /// 쓰기 없이 끝난다.
    Stop(ApproveOutcome),
    /// 범위 카드([`super::decide_scope`]).
    Scope,
    /// [이 일의 스레드에 더하기]([`super::card_work`]).
    Work,
    /// 머지 [이번 한 번]. 위임장은 이 사람이 맡긴 것만 남긴 줄이다.
    MergeOnce(LockedRequest),
    Grant(Box<Grant>),
}

/// [`Step::Grant`] 가 쓸 것.
struct Grant {
    locked: LockedRequest,
    target: String,
    channel_id: Option<String>,
    thread_root_id: Option<String>,
    by_line: bool,
    turn: bool,
    week: bool,
    line_only: bool,
    new_mandate: bool,
    ttl: &'static str,
    grant_mode: Option<&'static str>,
    candidates: &'static [&'static str],
    merge_denial: Option<String>,
    /// 7일을 묶을 위치 — 묶지 않는 허가이거나 꺼져 있으면 `None`([`super::grant_place`]).
    place: Option<super::grant_place::Place>,
    /// 허가 줄에 시킨 사람을 적는가([`super::grant_key`]) — 판정할 때 읽은 값을 쓸 때까지 쓴다.
    by_principal: bool,
}

fn stop(status: u16, code: &'static str, message: impl Into<String>) -> Step {
    Step::Stop(refused(status, code, message))
}

/// 도구 카드의 오래 가는 승인과 명령 카드의 되풀이해 쓰는 승인(1시간·7일)은 그 카드에 있는 선택지일 때만 받는다. 카드나 선택지를 못 찾으면 없는 것이다.
/// 머지 카드는 [`super::card_work::mismatch`] 가 본다.
async fn not_offered(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    decision: Decision,
) -> sqlx::Result<Option<ApproveOutcome>> {
    let exact = match (locked.kind.as_str(), decision) {
        ("tool", Decision::Approve | Decision::ApproveMandate | Decision::ApproveNewMandate) => {
            None
        }
        ("command", Decision::ApproveWeek) => Some(super::approval_line::OPTION_WEEK),
        ("command", Decision::ApproveHour) => Some("approve_hour"),
        _ => return Ok(None),
    };
    let options: Option<Value> = sqlx::query_scalar(CARD_OPTIONS)
        .bind(locked.card_message_id.as_deref())
        .fetch_optional(conn)
        .await?
        .flatten();
    let offered = match exact {
        Some(id) => offers(options.as_ref(), id),
        None => offers_standing(options.as_ref()),
    };
    Ok((!offered).then(|| refused(409, "bad_decision", NOT_OFFERED)))
}

/// 쓰기 전 판정 — 누를 때([`approve_write`])와 카드에 단추를 둘지 볼 때([`can_approve`])가 같이 쓴다. 읽기만 한다.
async fn step(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
) -> sqlx::Result<Step> {
    // 끝난 상태 → 거절은 한 곳(`card_state`)에서 정한다.
    if let Some(t) = super::card_state::terminal_refusal(&locked.status) {
        return Ok(stop(t.status, t.code, t.message));
    }
    // 일에 더하는 카드 — 카드의 선택지와 다른 승인을 먼저 막는다. 켜지지 않았으면 아래 길은 그대로다.
    if let Some(no) = super::card_work::mismatch(conn, locked, decision).await? {
        return Ok(Step::Stop(no));
    }
    if let Some(no) = not_offered(conn, locked, decision).await? {
        return Ok(Step::Stop(no));
    }
    // MG3 — 범위 요청·범위 선택지는 제 갈래에서만 정한다(grant 없이 줄 하나, 소유자의 카드 버튼만).
    if locked.kind == "scope" || decision == Decision::ApproveScope {
        return Ok(Step::Scope);
    }
    if locked.expired {
        // TS 는 이 자리에서 카드를 만료로 닫는다 — 그 일은 TS 가 한다(쓰기 전).
        return Ok(Step::Stop(ApproveOutcome::HandToTs));
    }
    if decision == Decision::ApproveWork {
        return Ok(Step::Work);
    }
    // S5.4 — 머지 거절 카드의 [이번 한 번](rust_takes 가 거절 기록 있음·위임장 없음·카드 once 있음만 들인다).
    if decision == Decision::ApproveOnce && locked.kind == "merge" {
        // P3 B4c — 소유자가 아닌 사람의 [이번 한 번]은 gh 계정을 비운다(TS `decisions.ts` security F1). 비소유자 쓰기는 B4e 가 붙기
        // 전까지 TS 로 넘긴다([`NON_OWNER_APPROVE_WIRED`]).
        if !as_owner && !non_owner_approve_on() {
            return Ok(Step::Stop(ApproveOutcome::HandToTs));
        }
        // TS 는 1회 승인 기록 뒤 C-3 대조로 위임장을 좁히고 그 위임장에 once 줄을 쓴다 — 대조는 읽기뿐이라 여기서 먼저 해도 같다.
        if let (false, Some(m)) = (as_owner, locked.mandate_id.as_deref())
            && mandate_delegator(conn, m).await?.as_deref() != Some(args.actor_id)
        {
            let narrowed = LockedRequest {
                mandate_id: None,
                ..locked.clone()
            };
            return Ok(Step::MergeOnce(narrowed));
        }
        return Ok(Step::MergeOnce(locked.clone()));
    }
    // TS `decidePermissionRequest`: command 가 아닌 카드의 `approve_once` 는 머지 거절 카드 + once 일 때만 — 그 밖은 쓰기 없이 409.
    if decision == Decision::ApproveOnce && locked.kind != "command" {
        return Ok(stop(409, "not_once", NOT_ONCE_MESSAGE));
    }
    // 0-1 ② — TS 의 바로 다음 줄: command 요청에 1회 머지 값(`once`)이 붙어 오면 쓰기 없이 409 `not_once`.
    if locked.kind == "command" && args.has_once {
        return Ok(stop(409, "not_once", NOT_ONCE_MESSAGE));
    }
    // S5.4 11d — TS 와 같은 차례의 쓰기 없는 409 `bad_decision` 셋(소유자 승인만 여기 온다 — 위임장 줄 지우기 갈래 없음).
    if locked.kind == "command"
        && matches!(
            decision,
            Decision::ApproveMandate | Decision::ApproveNewMandate
        )
    {
        return Ok(stop(409, "bad_decision", BAD_DECISION_COMMAND_MANDATE));
    }
    // P3 B4a(C-3·D2) — 소유자가 아닌 사람의 승인은 **그 사람이 맡긴** 위임장에만 줄을 적는다. 소유자·남이 맡긴 위임장이면 위임장이
    // 없는 것으로 친다(TS 와 같은 자리: [이번 턴만]·merge 위임장 대조보다 먼저). B4e 전에는 [이번 턴만]이면 지금처럼 TS.
    let narrowed: LockedRequest;
    let locked = match locked.mandate_id.as_deref() {
        Some(_) if !as_owner && !non_owner_approve_on() => {
            if decision == Decision::ApproveTurn {
                return Ok(Step::Stop(ApproveOutcome::HandToTs));
            }
            locked
        }
        Some(m) if !as_owner => {
            if mandate_delegator(conn, m).await?.as_deref() == Some(args.actor_id) {
                locked
            } else {
                narrowed = LockedRequest {
                    mandate_id: None,
                    ..locked.clone()
                };
                &narrowed
            }
        }
        _ => locked,
    };
    // 명령 카드의 [이번 실행만]·[7일] — 켜져 있을 때만. 꺼지면 이미 선 카드의 그 단추도 쓰기 없이 409 다.
    let by_line = locked.kind == "command" && super::approval_line::on(args.agent_id);
    if decision == Decision::ApproveWeek && !by_line {
        return Ok(stop(409, "bad_decision", BAD_DECISION_WEEK));
    }
    if decision == Decision::ApproveTurn
        && !by_line
        && (locked.kind != "tool"
            || locked.mandate_id.is_none()
            || locked.card_message_id.is_none())
    {
        return Ok(stop(409, "bad_decision", BAD_DECISION_TURN));
    }
    if decision == Decision::ApproveHour && locked.kind != "command" {
        return Ok(stop(409, "bad_decision", BAD_DECISION_HOUR));
    }
    // S5.4 12e — 소유자가 아닌 사람의 승인은 쓰기 없는 거절(위)까지만 Rust. 쓰는 길은 소유자 알림 줄(B4e)이 붙을 때까지 TS.
    if !as_owner && !non_owner_approve_on() {
        return Ok(Step::Stop(ApproveOutcome::HandToTs));
    }
    let (target, channel_id, thread_root_id): (String, Option<String>, Option<String>) =
        sqlx::query_as(READ_LOCKED_TARGET)
            .bind(args.request_id)
            .fetch_one(&mut *conn)
            .await?;
    let turn = decision == Decision::ApproveTurn && !by_line;
    let week = decision == Decision::ApproveWeek;
    // 14d — TS D1: 위임장 있는 merge `approve_mandate` 는 grant 를 쓰지 않는다(줄이 실패하면 결정 전체를 되돌린다).
    // P3 B3 — merge `approve_new_mandate` 도 같다(TS `writesStandingGrant`: merge 는 `approve` 만 grant). 위임장이 없으면 아래에서
    // 세우고, 못 세우면 409 로 끝나므로 여기를 지나 쓰는 길에는 언제나 위임장이 있다.
    let line_only = locked.kind == "merge"
        && matches!(
            decision,
            Decision::ApproveMandate | Decision::ApproveNewMandate
        );
    let (ttl, grant_mode, candidates) = match (locked.kind.as_str(), decision) {
        ("command", Decision::ApproveHour) => (COMMAND_GRANT_TTL, Some("hour"), ANSWER_HOUR),
        // 0-1 — 옛 앱의 command `approve` 는 [이번 한 번]과 같다(TS 도 1회 `command_grant`·`grantMode: once` 로 답한다).
        ("command", Decision::ApproveOnce | Decision::Approve) => {
            (COMMAND_GRANT_TTL, Some("once"), ANSWER_ONCE)
        }
        ("command", Decision::ApproveTurn) => (
            COMMAND_GRANT_TTL,
            Some(super::approval_line::MODE_TURN),
            ANSWER_COMMAND_TURN,
        ),
        ("command", Decision::ApproveWeek) => (
            TOOL_GRANT_TTL,
            Some(super::approval_line::MODE_WEEK),
            ANSWER_WEEK,
        ),
        ("tool", Decision::Approve) => (TOOL_GRANT_TTL, None, ANSWER_TOOL),
        // S5.4 12e — merge 7일 승인. 14d — 위임장이 있어도(TS `writesStandingGrant`: `approve` 는 grant + 그 위임장에 merge 줄).
        ("merge", Decision::Approve) => (TOOL_GRANT_TTL, None, ANSWER_TOOL),
        // 14d — 위임장 있는 merge `approve_mandate`(D1): grant 없이 그 위임장의 merge 줄 하나가 승인의 전부.
        ("merge", Decision::ApproveMandate) if locked.mandate_id.is_some() => {
            (TOOL_GRANT_TTL, None, ANSWER_TOOL_MANDATE)
        }
        // 13d — TS D1: merge 는 위임장 없이 7일 승인으로 넘어가지 않는다(쓰기 없음, 거절 기록 대조보다 먼저).
        ("merge", Decision::ApproveMandate) if locked.mandate_id.is_none() => {
            return Ok(stop(409, "mandate_unavailable", MERGE_NO_MANDATE_MESSAGE));
        }
        ("tool", Decision::ApproveMandate) => (TOOL_GRANT_TTL, None, ANSWER_TOOL_MANDATE),
        ("tool" | "merge", Decision::ApproveNewMandate) => {
            (TOOL_GRANT_TTL, None, ANSWER_TOOL_NEW_MANDATE)
        }
        // [이번 턴만] — grant 없이 줄 하나가 승인의 전부(기한 칸은 비운다, TS 와 같음).
        ("tool", Decision::ApproveTurn) => (COMMAND_GRANT_TTL, None, ANSWER_TOOL_TURN),
        // rust_takes 가 거른다 — 여기 오면 맡지 않는다(쓰기 전).
        _ => return Ok(Step::Stop(ApproveOutcome::HandToTs)),
    };
    // 7일 허가를 시킨 사람별로 가르는데 그 칸을 아직 확인하지 못했으면 새로 주지 않는다. 1회·이번 실행과 위임장의 줄만 쓰는 승인은 그대로다.
    let writes_grant = !turn && !line_only && (week || locked.kind != "command");
    let by_principal = match super::grant_key::gate(args.agent_id) {
        Gate::Waiting if writes_grant => {
            return Ok(stop(409, "not_grantable", NOT_GRANTABLE_MESSAGE));
        }
        g => g == Gate::Open,
    };
    // 위치에 묶어야 하는 7일 — 요청 줄에 위치가 없으면 저장하지 않고, 있으면 그 위치째로만 저장한다.
    let place = if week || (locked.kind == "tool" && !turn) {
        let rule = if week {
            format!("Bash({target})")
        } else {
            target.clone()
        };
        match super::grant_place::for_grant(conn, args.agent_id, args.request_id, &rule).await? {
            Ok(p) => p,
            Err(_) => return Ok(stop(409, "not_grantable", NOT_GRANTABLE_MESSAGE)),
        }
    } else {
        None
    };
    // 위임장 있는 승인은 C1 칸이 다 있을 때만(fail-closed), [이번 턴만]은 위임장과 카드 글이 있어야 한다(아니면 TS 409 `bad_decision`).
    if locked.mandate_id.is_some() && !mandate_core_on() {
        return Ok(Step::Stop(ApproveOutcome::HandToTs));
    }
    // C3 — 위임장 있는 command 는 그 스위치로(지금은 C1 과 같다, fail-closed).
    if locked.mandate_id.is_some() && grant_mode.is_some() && !mandate_command_core_on() {
        return Ok(Step::Stop(ApproveOutcome::HandToTs));
    }
    if turn && (locked.mandate_id.is_none() || locked.card_message_id.is_none()) {
        return Ok(Step::Stop(ApproveOutcome::HandToTs));
    }
    // C2 — 위임장 없는 [이 스레드로 위임장 만들고 더하기]는 C2 칸까지 다 있을 때만(fail-closed, 쓰기 전).
    // 위치에 묶은 허가는 위임장에 줄을 쓰지 않으므로 새로 세우지도 않는다.
    let new_mandate =
        decision == Decision::ApproveNewMandate && locked.mandate_id.is_none() && place.is_none();
    if new_mandate && !new_mandate_core_on() {
        return Ok(Step::Stop(ApproveOutcome::HandToTs));
    }
    // S5.4 13d — 거절 기록이 붙은 merge 카드의 7일 승인: TS 처럼 CI 거절이면 400 `ci_card_once_only`(security D4, 커밋 없음).
    // `merge_denial.reason` 읽기 칸은 [`super::decide_merge_once::MERGE_ONCE_PRIVILEGES`] 에 있다 — 꺼져 있으면 쓰기 전에 TS.
    // 사유 대조 자체는 TS 차례대로 위임장 세우기 뒤에 한다(P3 B3).
    let merge_denial = match (locked.denial_id.as_deref(), locked.kind.as_str()) {
        (Some(denial_id), "merge") => {
            if !super::decide_merge_once::merge_once_on() {
                return Ok(Step::Stop(ApproveOutcome::HandToTs));
            }
            Some(denial_id.to_owned())
        }
        _ => None,
    };
    Ok(Step::Grant(Box::new(Grant {
        locked: locked.clone(),
        target,
        channel_id,
        thread_root_id,
        by_line,
        turn,
        week,
        line_only,
        new_mandate,
        ttl,
        grant_mode,
        candidates,
        merge_denial,
        place,
        by_principal,
    })))
}

pub async fn approve_write(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
) -> sqlx::Result<ApproveOutcome> {
    let g = match step(conn, locked, args, decision, as_owner).await? {
        Step::Stop(no) => return Ok(no),
        Step::Scope => {
            return super::decide_scope::write(conn, locked, args, decision, as_owner).await;
        }
        Step::Work => return super::card_work::write(conn, locked, args, as_owner).await,
        Step::MergeOnce(l) => return merge_once_write(conn, &l, args, as_owner).await,
        Step::Grant(g) => *g,
    };
    let rule = grant_rule(&g);
    let Grant {
        locked,
        target,
        channel_id,
        thread_root_id,
        by_line,
        turn,
        week,
        line_only,
        new_mandate,
        ttl,
        grant_mode,
        candidates,
        merge_denial,
        place,
        by_principal,
    } = g;
    let locked = &locked;
    let (now, now_iso, expires, expires_iso): (String, String, String, String) =
        sqlx::query_as(TIMES)
            .bind(ttl)
            .fetch_one(&mut *conn)
            .await?;
    // grant 를 쓰는 갈래만 기한이 있다(TS `grantExpiresAt`).
    let (mut expires, mut expires_iso) = if turn {
        (None, None)
    } else {
        (Some(expires), Some(expires_iso))
    };

    // C2 — 머리 글을 잠그고(잠금 7단계) 위임장을 세우거나 잇는다. 못 세우면 409 `mandate_unavailable`(커밋 없음) — 입구가 approve 로
    // 한 번 더 한다. 세웠으면 요청 줄·카드 글(이 요청의 에이전트가 쓴 것만)에 키를 적는다(TS 와 같은 차례: grant 보다 먼저).
    let mut mandate_id = locked.mandate_id.clone();
    let mut created: Option<Made> = None;
    // P3 B4a — 위임장의 주인은 언제나 에이전트 소유자다. 소유자가 아닌 사람이 세우면 그 사람이 맡긴 사람이고, 소유자가 없는 에이전트면
    // 세우지 않는다(TS `agentOwner` 없음 — tool 은 아래 그 사람 이름의 grant, merge 는 409 `mandate_unavailable`).
    let mandate_owner = if new_mandate {
        mandate_owner(conn, args, as_owner).await?
    } else {
        None
    };
    if let Some(owner) = mandate_owner.as_deref() {
        let (Some(ch), Some(root)) = (channel_id.as_deref(), thread_root_id.as_deref()) else {
            return Ok(refused(
                409,
                "mandate_unavailable",
                MANDATE_UNAVAILABLE_MESSAGE,
            ));
        };
        let Some(made) =
            mandate_for_card_thread(conn, owner, args.actor_id, ch, root, &now).await?
        else {
            return Ok(refused(
                409,
                "mandate_unavailable",
                MANDATE_UNAVAILABLE_MESSAGE,
            ));
        };
        sqlx::query(request_stamp_sql())
            .bind(args.request_id)
            .bind(&made.mandate_id)
            .execute(&mut *conn)
            .await?;
        if let Some(card) = locked.card_message_id.as_deref() {
            sqlx::query(card_stamp_sql())
                .bind(card)
                .bind(&made.mandate_id)
                .bind(args.agent_id)
                .execute(&mut *conn)
                .await?;
        }
        mandate_id = Some(made.mandate_id.clone());
        created = made.inserted.then_some(made);
    }
    // TS D1·C-3(D2): merge 는 위임장 없이 7일 승인으로 넘어가지 않는다 — 소유자 없는 에이전트라 세우지 못한 경우(위 갈래를 건너뜀).
    if line_only && mandate_id.is_none() {
        return Ok(refused(
            409,
            "mandate_unavailable",
            MERGE_NO_MANDATE_MESSAGE,
        ));
    }
    // TS 차례: 위임장 세우기(못 세우면 409 `mandate_unavailable`) 다음에 CI 거절 카드 확인 — 둘 다 걸리는 merge
    // `approve_new_mandate` 는 `mandate_unavailable` 이 먼저다. 409/400 이면 커밋하지 않으므로 위에서 세운 위임장도 되돌아간다.
    if let Some(denial_id) = merge_denial.as_deref()
        && let Some(no) = ci_once_only(conn, denial_id).await?
    {
        return Ok(no);
    }

    let mut command_grant_id: Option<String> = None;
    let mut tool_scope: Option<String> = None;
    let rule = match rule {
        Ok(r) => r,
        Err(no) => return Ok(no),
    };
    if let Some(mode) = grant_mode.filter(|_| !week) {
        let id: String = sqlx::query_scalar(if mode == super::approval_line::MODE_TURN {
            insert_turn_grant_sql()
        } else {
            INSERT_COMMAND_GRANT
        })
        .bind(args.agent_id)
        .bind(channel_id.as_deref())
        .bind(thread_root_id.as_deref())
        .bind(&target)
        .bind(mode == "once")
        .bind(expires.as_deref())
        .bind(args.actor_id)
        .bind(args.request_id)
        .bind(&now)
        .fetch_one(&mut *conn)
        .await?;
        command_grant_id = Some(id);
    } else if locked.kind == "merge" && !line_only {
        // TS: capability `repo.merge`, scope 는 저장한 꼴(`repo:owner/name`) 그대로.
        let principal = grant_principal(conn, args, by_principal).await?;
        if as_owner {
            let mut q = sqlx::query(match &principal {
                Some(_) => super::grant_key::UPSERT_MERGE_GRANT,
                None => UPSERT_MERGE_GRANT,
            })
            .bind(args.agent_id)
            .bind(&target)
            .bind(args.actor_id)
            .bind(expires.as_deref());
            if let Some(p) = &principal {
                q = q.bind(p);
            }
            q.execute(&mut *conn).await?;
        } else if let Some(kept) = upsert_grant_by_user(
            conn,
            match &principal {
                Some(_) => super::grant_key::UPSERT_MERGE_GRANT_BY_USER,
                None => UPSERT_MERGE_GRANT_BY_USER,
            },
            "repo.merge",
            &target,
            args,
            expires.as_deref(),
            &now,
            principal.as_deref(),
        )
        .await?
        {
            (expires, expires_iso) = (Some(kept.0), Some(kept.1));
        }
        tool_scope = Some(target.clone());
    } else if !turn && !line_only {
        // merge 의 줄만 쓰는 갈래(line_only)는 grant 가 없다 — 여기로 떨어지면 `tool:<채널>:repo:…` grant 를 잘못 쓴다(P3 B3 CI).
        let Some(ch) = channel_id.as_deref() else {
            // 채널 없는 tool 요청은 없다(요청 길이 채널을 요구) — 꼴이 다르면 TS.
            return Ok(ApproveOutcome::HandToTs);
        };
        let scope = format!("tool:{ch}:{rule}");
        let principal = grant_principal(conn, args, by_principal).await?;
        if let Some(p) = &place {
            let row = super::grant_place::Row {
                agent: args.agent_id,
                scope: &scope,
                actor: args.actor_id,
                as_owner,
                principal: principal.as_deref(),
                expires: expires.as_deref(),
                now: &now,
            };
            if let Some(kept) = super::grant_place::write(conn, row, p).await? {
                (expires, expires_iso) = (Some(kept.0), Some(kept.1));
            }
        } else if as_owner {
            let mut q = sqlx::query(match &principal {
                Some(_) => super::grant_key::UPSERT_TOOL_GRANT,
                None => UPSERT_TOOL_GRANT,
            })
            .bind(args.agent_id)
            .bind(&scope)
            .bind(args.actor_id)
            .bind(expires.as_deref());
            if let Some(p) = &principal {
                q = q.bind(p);
            }
            q.execute(&mut *conn).await?;
        } else if let Some(kept) = upsert_grant_by_user(
            conn,
            match &principal {
                Some(_) => super::grant_key::UPSERT_TOOL_GRANT_BY_USER,
                None => UPSERT_TOOL_GRANT_BY_USER,
            },
            "tool.allow",
            &scope,
            args,
            expires.as_deref(),
            &now,
            principal.as_deref(),
        )
        .await?
        {
            (expires, expires_iso) = (Some(kept.0), Some(kept.1));
        }
        tool_scope = Some(scope);
    }
    // C1 — 위임장이 있으면 그 위임장에 줄 하나(TS `addLineFromRequest`, savepoint). [이번 턴만]은 줄이 승인의 전부라 실패하면
    // 결정 전체를 되돌린다(409 `mandate_line_failed`, 커밋하지 않음). 7일 승인·command(C3)는 grant 를 썼으므로 줄만 되돌리고 결정은 남긴다.
    // 위치에 묶은 허가도 grant 한 곳에만 적는다 — 줄에는 위치 칸이 없다.
    // 명령 카드의 [이번 실행만]·[7일]은 grant 한 곳에만 적는다 — 위임장의 명령 줄은 1시간짜리라 뜻이 다르다.
    let line = match mandate_id
        .as_deref()
        .filter(|_| !week && place.is_none() && !(by_line && decision == Decision::ApproveTurn))
    {
        Some(mandate_id) => {
            let out = add_line_from_request(
                conn,
                LineArgs {
                    mandate_id,
                    request_id: args.request_id,
                    target: &target,
                    card_message_id: locked.card_message_id.as_deref(),
                    agent_id: args.agent_id,
                    actor_id: args.actor_id,
                    via: line_via(args),
                    kind: match grant_mode {
                        // C3 — command: 1시간, 「이번 한 번」이면 uses 1(TS `addLineFromRequest` command 갈래).
                        Some(mode) => LineKind::Command {
                            once: mode == "once",
                        },
                        None if turn => LineKind::Turn,
                        None if locked.kind == "merge" => LineKind::MergeStanding,
                        None => LineKind::Standing,
                    },
                    now: &now,
                    until: expires_iso.as_deref(),
                    merge_once: None,
                },
            )
            .await?;
            if (turn || line_only) && !out.ok() {
                return Ok(refused(
                    MANDATE_LINE_FAILED_STATUS,
                    "mandate_line_failed",
                    mandate_line_failed_message(out.code()),
                ));
            }
            Some(out)
        }
        None => None,
    };
    sqlx::query(APPROVE_UPDATE_REQUEST)
        .bind(args.request_id)
        .bind(args.actor_id)
        .bind(&now)
        .bind(expires.as_deref())
        .bind(grant_mode)
        .execute(&mut *conn)
        .await?;
    if let Some(card) = locked.card_message_id.as_deref() {
        let mut patch = json!({
            "status": "granted", "decidedAt": now_iso, "decidedBy": args.actor_id,
        });
        if let Some(e) = &expires_iso {
            patch["grantExpiresAt"] = json!(e);
        }
        if let Some(m) = grant_mode {
            patch["grantMode"] = json!(m);
        }
        if let Some(id) = line.as_ref().and_then(|l| l.line_id()) {
            patch["lineId"] = json!(id);
        }
        if let Some(v) = super::decide_core::decided_via(
            args.bundle_message_id,
            args.mirror_message_id,
            args.chat,
        ) {
            patch["decidedVia"] = v;
        }
        patch["decidedByOwner"] = Value::Bool(as_owner);
        sqlx::query(APPROVE_UPDATE_CARD)
            .bind(card)
            .bind(patch.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let detail = audit_detail(&AuditDetail {
        request_id: args.request_id,
        kind: locked.kind.as_str(),
        target: target.as_str(),
        channel_id: channel_id.as_deref(),
        as_owner,
        thread_root_id: thread_root_id.as_deref(),
        grant_expires_at: expires_iso.as_deref(),
        grant_mode: grant_mode.zip(command_grant_id.as_deref()),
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
        // TS `auditMandateCreated`(커밋 뒤) — 여기서는 같은 tx. channel·머리는 위에서 확인했다.
        let detail = made.audit_detail(
            channel_id.as_deref().unwrap_or_default(),
            thread_root_id.as_deref().unwrap_or_default(),
        );
        sqlx::query(MANDATE_CREATED_AUDIT)
            .bind(args.actor_id)
            .bind(&made.mandate_id)
            .bind(crate::direct::audit_detail(detail).to_string())
            .execute(&mut *conn)
            .await?;
    }
    if let Some(l) = &line {
        let (action, detail) = l.audit(args.request_id);
        sqlx::query(LINE_AUDIT)
            .bind(action)
            .bind(args.actor_id)
            .bind(args.agent_id)
            .bind(crate::direct::audit_detail(detail).to_string())
            .execute(&mut *conn)
            .await?;
    }
    if let Some(scope) = &tool_scope {
        let mut given = json!({
            "capability": if locked.kind == "merge" { "repo.merge" } else { "tool.allow" }, "scope": scope, "expiresAt": expires_iso,
            "allowAgentCause": false, "via": "permission_request", "requestId": args.request_id,
        });
        if let Some(p) = &place {
            given["repo"] = json!(p.repo());
            given["repoPath"] = json!(p.path());
        }
        sqlx::query(GRANT_GIVEN_AUDIT)
            .bind(args.actor_id)
            .bind(args.agent_id)
            .bind(crate::direct::audit_detail(given).to_string())
            .execute(&mut *conn)
            .await?;
    }
    // TS: command 이거나 grant 를 썼을 때만(이번 턴만은 grant 가 없어 이벤트도 없다).
    if !turn && !line_only {
        crate::write::emit_event(
            conn,
            &json!({ "type": "grant.changed", "accountId": args.agent_id, "audience": "all" }),
        )
        .await?;
    }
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
            expires_iso.as_deref(),
        ),
        grant_expires_at: expires_iso,
        grant_mode,
        answer_candidates: candidates,
    })
}

/// 허가할 규칙·명령을 승인 시점에 다시 판정한다 — 저장 뒤 판정이 좁아졌으면 열지 않는다. 7일은 카드를 세울 때와 같은 판정으로 규칙을
/// 다시 짓고, 명령은 TS 와 같은 조건(ok 이고 정규형이 원문과 같음)이다.
#[allow(clippy::result_large_err)]
fn grant_rule(g: &Grant) -> Result<String, ApproveOutcome> {
    let no = || refused(409, "not_grantable", NOT_GRANTABLE_MESSAGE);
    if g.week {
        return super::approval_line::week_rule(&g.target).map_err(|_| no());
    }
    if g.grant_mode.is_some() {
        match validate_exact_command(&g.target) {
            ExactCommandVerdict::Ok { command, .. } if command == g.target => {}
            _ if g.by_line && super::approval_line::approvable(&g.target) => {}
            _ => return Err(no()),
        }
    }
    Ok(g.target.clone())
}

/// 새로 세울 위임장의 주인.
async fn mandate_owner(
    conn: &mut PgConnection,
    args: ApproveArgs<'_>,
    as_owner: bool,
) -> sqlx::Result<Option<String>> {
    if as_owner {
        return Ok(Some(args.actor_id.to_owned()));
    }
    Ok(sqlx::query_scalar::<_, Option<String>>(AGENT_OWNER_SQL)
        .bind(args.agent_id)
        .fetch_optional(conn)
        .await?
        .flatten())
}

/// CI 거절에서 선 카드면 오래 가는 승인을 받지 않는다.
async fn ci_once_only(
    conn: &mut PgConnection,
    denial_id: &str,
) -> sqlx::Result<Option<ApproveOutcome>> {
    let reason: Option<String> = sqlx::query_scalar(DENIAL_REASON)
        .bind(denial_id)
        .fetch_optional(conn)
        .await?;
    Ok((reason.as_deref() == Some("ci_not_green"))
        .then(|| refused(400, "ci_card_once_only", super::merge_denial_grant::CI_ONCE)))
}

/// 지금 누르면 승인되나 — [`approve_write`] 와 같은 판정을 쓰지도 잠그지도 않고 돌린다. 카드에 단추를 둘지 볼 때만 쓰고,
/// 실제 승인은 이 값을 믿지 않는다.
async fn can_approve(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    decision: Decision,
    as_owner: bool,
) -> sqlx::Result<bool> {
    let g = match step(conn, locked, args, decision, as_owner).await? {
        Step::Stop(_) => return Ok(false),
        Step::Scope => {
            return super::decide_scope::can_write(conn, locked, args, decision, as_owner).await;
        }
        Step::Work => return super::card_work::can_write(conn, locked, args, as_owner).await,
        Step::MergeOnce(l) => return can_merge_once(conn, &l, args).await,
        Step::Grant(g) => *g,
    };
    let writes_rule = !g.turn && !g.line_only && (g.week || g.grant_mode.is_none());
    if grant_rule(&g).is_err()
        || (writes_rule && g.locked.kind != "merge" && g.channel_id.is_none())
    {
        return Ok(false);
    }
    let (now, _, _, until): (String, String, String, String) = sqlx::query_as(TIMES)
        .bind(g.ttl)
        .fetch_one(&mut *conn)
        .await?;
    let mut mandate = g.locked.mandate_id.clone();
    if g.new_mandate {
        let owner = mandate_owner(conn, args, as_owner).await?;
        if let Some(owner) = owner.as_deref() {
            let (Some(ch), Some(root)) = (g.channel_id.as_deref(), g.thread_root_id.as_deref())
            else {
                return Ok(false);
            };
            match can_open_mandate(conn, owner, args.actor_id, ch, root, &now).await? {
                Some(m) => mandate = m,
                None => return Ok(false),
            }
        } else if g.line_only {
            return Ok(false);
        }
    }
    if let Some(d) = g.merge_denial.as_deref()
        && ci_once_only(conn, d).await?.is_some()
    {
        return Ok(false);
    }
    // 줄이 승인의 전부인 갈래만 줄이 서야 한다. 새로 세울 위임장이면 줄을 막을 것은 범위뿐이다.
    if !g.turn && !g.line_only {
        return Ok(true);
    }
    let line = LineArgs {
        mandate_id: mandate.as_deref().unwrap_or_default(),
        request_id: args.request_id,
        target: &g.target,
        card_message_id: g.locked.card_message_id.as_deref(),
        agent_id: args.agent_id,
        actor_id: args.actor_id,
        via: line_via(args),
        kind: if g.turn {
            LineKind::Turn
        } else {
            LineKind::MergeStanding
        },
        now: &now,
        until: Some(&until),
        merge_once: None,
    };
    match mandate {
        Some(_) => can_add_line(conn, line).await,
        None => Ok(line_scope(line).is_ok()),
    }
}

/// 허가 줄에 적을 시킨 사람 — 시킨 사람별로 가를 때만 요청 줄에서 읽는다(꺼져 있으면 `None`, 새 칸을 건드리지 않는다).
async fn grant_principal(
    conn: &mut PgConnection,
    args: ApproveArgs<'_>,
    by_principal: bool,
) -> sqlx::Result<Option<String>> {
    if !by_principal {
        return Ok(None);
    }
    sqlx::query_scalar(super::grant_key::REQUEST_PRINCIPAL_SQL)
        .bind(args.request_id)
        .fetch_one(&mut *conn)
        .await
        .map(Some)
}

/// P3 B4b — 소유자가 아닌 사람의 7일 grant(TS `kept` 갈래). 살아 있는 grant 를 덮지 않았으면 그 grant 의 기한(`timestamptz` 글자,
/// ISO)을 돌려준다 — 호출자가 카드·요청 줄·줄 기한에 쓴다. 기한 없는 grant 면 `None`(TS 와 같이 새 기한을 그대로 둔다).
#[allow(clippy::too_many_arguments)]
async fn upsert_grant_by_user(
    conn: &mut PgConnection,
    sql: &'static str,
    capability: &str,
    scope: &str,
    args: ApproveArgs<'_>,
    expires: Option<&str>,
    now: &str,
    principal: Option<&str>,
) -> sqlx::Result<Option<(String, String)>> {
    let mut q = sqlx::query_scalar(sql)
        .bind(args.agent_id)
        .bind(scope)
        .bind(args.actor_id)
        .bind(expires)
        .bind(now);
    if let Some(p) = principal {
        q = q.bind(p);
    }
    let wrote: Option<i32> = q.fetch_optional(&mut *conn).await?;
    if wrote.is_some() {
        return Ok(None);
    }
    let mut q = sqlx::query_as(match principal {
        Some(_) => super::grant_key::KEPT_GRANT_EXPIRES,
        None => KEPT_GRANT_EXPIRES,
    })
    .bind(args.agent_id)
    .bind(capability)
    .bind(scope);
    if let Some(p) = principal {
        q = q.bind(p);
    }
    let kept: Option<(Option<String>, Option<String>)> = q.fetch_optional(&mut *conn).await?;
    Ok(match kept {
        Some((Some(e), Some(iso))) => Some((e, iso)),
        _ => None,
    })
}

type DenialRow = (
    String,
    String,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    bool,
    String,
    Vec<String>,
    bool,
    bool,
);

/// [이번 한 번]에 드는 거절 기록과 카드가 보인 값. 없으면 쓰기 없는 거절이다.
#[allow(clippy::result_large_err)]
fn once_args<'a>(
    locked: &'a LockedRequest,
    args: ApproveArgs<'a>,
) -> Result<(&'a str, &'a super::decide_merge_once::Once), ApproveOutcome> {
    let Some(denial_id) = locked.denial_id.as_deref().filter(|_| args.has_once) else {
        return Err(refused(409, "not_once", NOT_ONCE_MESSAGE));
    };
    match args.once {
        Some(once) if super::decide_merge_once::merge_once_on() => Ok((denial_id, once)),
        _ => Err(ApproveOutcome::HandToTs),
    }
}

/// 거절 기록을 `sql` 로 읽어 카드가 보인 값과 대조한다 — 기록과 `ci_override`.
async fn read_once(
    conn: &mut PgConnection,
    args: ApproveArgs<'_>,
    denial_id: &str,
    once: &super::decide_merge_once::Once,
    now: &str,
    sql: &'static str,
) -> sqlx::Result<Result<(DenialRow, bool), ApproveOutcome>> {
    use super::decide_merge_once as m;
    let row: Option<DenialRow> = sqlx::query_as(sql)
        .bind(denial_id)
        .bind(now)
        .fetch_optional(conn)
        .await?;
    let view = row.as_ref().map(|r| m::DenialView {
        agent_id: &r.1,
        expired: r.7,
        obsolete: r.10,
        head_moved: r.11,
        number: r.3,
        head_sha: &r.4,
        reason: &r.8,
        failed_checks: &r.9,
    });
    let ci_override = match m::check_once(args.agent_id, once, view.as_ref()) {
        m::OnceCheck::Go { ci_override } => ci_override,
        m::OnceCheck::Refused {
            status,
            code,
            message,
        } => return Ok(Err(refused(status, code, message))),
    };
    Ok(row.map(|r| (r, ci_override)).ok_or_else(not_found))
}

/// [`merge_once_write`] 의 판정만 — 잠그지 않는다.
async fn can_merge_once(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
) -> sqlx::Result<bool> {
    use super::decide_merge_once as m;
    let Ok((denial_id, once)) = once_args(locked, args) else {
        return Ok(false);
    };
    let (now, unused): (String, bool) = match sqlx::query_as(
        "select now()::text, used_at is null from merge_denial where id = $1::uuid",
    )
    .bind(denial_id)
    .fetch_optional(&mut *conn)
    .await?
    {
        Some(v) => v,
        None => return Ok(false),
    };
    let sql = without_lock(m::READ_DENIAL_LOCKED_SQL, " for update of d");
    Ok(unused
        && read_once(conn, args, denial_id, once, &now, sql)
            .await?
            .is_ok())
}

/// 머지 거절 카드의 [이번 한 번] — TS `insertApprovalFromDenial` + `decidePermissionRequest` 의 그 갈래. 같은 tx, 감사도 tx 안.
/// 거절 기록·once 값이 없으면 쓰기 없이 409 `not_once`. 스위치 꺼짐·못 읽은 once 값은 쓰기 전에 TS.
async fn merge_once_write(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    as_owner: bool,
) -> sqlx::Result<ApproveOutcome> {
    use super::decide_merge_once as m;
    // 0-1 ② — TS: `r.kind !== 'merge' || !r.denialId || !args.once` 면 쓰기 없이 409 `not_once`. 거절 기록이 없거나 1회 머지
    // 값이 아예 없는 꼴은 스위치와 무관하게 여기서 답한다(읽기뿐). 값은 있는데 정수로 못 읽은 드문 꼴(`has_once` 인데 `once`
    // 없음)과 스위치 꺼짐만 쓰기 전에 TS.
    let (denial_id, once) = match once_args(locked, args) {
        Ok(v) => v,
        Err(no) => return Ok(no),
    };
    // TS `decisions.ts`: `if (once && !verdict.asOwner) once = { ...once, ghUser: null }` — gh 계정 고르기는 소유자만(security F1).
    let narrowed;
    let once = if as_owner {
        once
    } else {
        narrowed = m::Once {
            gh_user: None,
            ..once.clone()
        };
        &narrowed
    };
    let (now, now_iso, expires, expires_iso): (String, String, String, String) =
        sqlx::query_as(TIMES)
            .bind(m::APPROVAL_TTL)
            .fetch_one(&mut *conn)
            .await?;
    let (row, ci_override) =
        match read_once(conn, args, denial_id, once, &now, m::READ_DENIAL_LOCKED_SQL).await? {
            Ok(v) => v,
            Err(no) => return Ok(no),
        };
    let (d_id, d_agent, scope, number, head_sha, d_channel, d_root, _, reason, failed, _, _) = row;
    let used: Option<String> = sqlx::query_scalar(m::USE_DENIAL_SQL)
        .bind(&d_id)
        .bind(&now)
        .bind(args.actor_id)
        .fetch_optional(&mut *conn)
        .await?;
    if used.is_none() {
        return Ok(refused(409, "denial_used", m::DENIAL_USED_MESSAGE));
    }
    let checks: Vec<String> = if ci_override { failed } else { Vec::new() };
    let approval_id: String = sqlx::query_scalar(m::INSERT_APPROVAL_SQL)
        .bind(&d_id)
        .bind(&d_agent)
        .bind(&scope)
        .bind(number)
        .bind(&head_sha)
        .bind(once.gh_user.as_deref())
        .bind(once.relax_checks)
        .bind(d_channel.as_deref())
        .bind(d_root.as_deref())
        .bind(args.actor_id)
        .bind(&now)
        .bind(&expires)
        .bind(ci_override)
        .bind(&checks)
        .fetch_one(&mut *conn)
        .await?;
    let (target, channel_id, thread_root_id): (String, Option<String>, Option<String>) =
        sqlx::query_as(READ_LOCKED_TARGET)
            .bind(args.request_id)
            .fetch_one(&mut *conn)
            .await?;
    // S5.4 15d — 위임장이 있으면 그 위임장에 이 PR·head 1회 merge 줄(TS `addLineFromRequest` once 갈래). 승인 기록이 승인의 전부라
    // 줄이 실패해도 결정은 그대로(savepoint, TS 와 같음 — `mandate_line_failed` 는 7일·이번 턴 갈래만).
    let line = match locked.mandate_id.as_deref() {
        Some(mandate_id) => {
            let limits = json!({
                "pr": number, "head": head_sha, "uses": 1, "ghUser": once.gh_user, "ciOverride": ci_override,
            });
            Some(
                super::mandate_line_write::add_line_from_request(
                    conn,
                    super::mandate_line_write::LineArgs {
                        mandate_id,
                        request_id: args.request_id,
                        target: &target,
                        card_message_id: locked.card_message_id.as_deref(),
                        agent_id: args.agent_id,
                        actor_id: args.actor_id,
                        via: line_via(args),
                        kind: LineKind::MergeOnce,
                        now: &now,
                        until: None,
                        merge_once: Some(&limits),
                    },
                )
                .await?,
            )
        }
        None => None,
    };
    sqlx::query(m::MERGE_ONCE_UPDATE_REQUEST)
        .bind(args.request_id)
        .bind(args.actor_id)
        .bind(&now)
        .execute(&mut *conn)
        .await?;
    if let Some(card) = locked.card_message_id.as_deref() {
        let mut patch = json!({
            "status": "approved_once", "decidedAt": now_iso, "decidedBy": args.actor_id,
            "approvedOnce": { "ghUser": once.gh_user, "relaxChecks": once.relax_checks, "expiresAt": expires_iso },
        });
        if let Some(id) = line.as_ref().and_then(|l| l.line_id()) {
            patch["lineId"] = json!(id);
        }
        if let Some(v) = super::decide_core::decided_via(
            args.bundle_message_id,
            args.mirror_message_id,
            args.chat,
        ) {
            patch["decidedVia"] = v;
        }
        patch["decidedByOwner"] = Value::Bool(as_owner);
        sqlx::query(APPROVE_UPDATE_CARD)
            .bind(card)
            .bind(patch.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let mut once_detail = json!({
        "agentId": args.agent_id, "requestId": args.request_id, "approvalId": approval_id,
        "denialId": denial_id, "reason": reason, "number": number, "headSha": head_sha,
        "ghUser": once.gh_user,
    });
    if once.gh_user.is_none() {
        once_detail["ghUserChosenBy"] = json!("operator");
    }
    once_detail["relaxChecks"] = json!(once.relax_checks);
    once_detail["expiresAt"] = json!(expires_iso);
    sqlx::query(m::MERGE_ONCE_AUDIT)
        .bind(args.actor_id)
        .bind(&scope)
        .bind(crate::direct::audit_detail(once_detail).to_string())
        .execute(&mut *conn)
        .await?;
    let detail = audit_detail(&AuditDetail {
        request_id: args.request_id,
        kind: locked.kind.as_str(),
        target: target.as_str(),
        channel_id: channel_id.as_deref(),
        as_owner,
        thread_root_id: thread_root_id.as_deref(),
        grant_expires_at: None,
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
    if let Some(l) = &line {
        let (action, detail) = l.audit(args.request_id);
        sqlx::query(LINE_AUDIT)
            .bind(action)
            .bind(args.actor_id)
            .bind(args.agent_id)
            .bind(crate::direct::audit_detail(detail).to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(ApproveOutcome::Granted {
        status: "approved_once",
        owner_notice: owner_notice(
            as_owner,
            args,
            &locked.kind,
            &target,
            channel_id.as_deref(),
            thread_root_id.as_deref(),
            "approved_once",
            Some(expires_iso.as_str()),
        ),
        approval_expires_at: Some(expires_iso),
        card_message_id: locked.card_message_id.clone(),
        grant_expires_at: None,
        grant_mode: None,
        answer_candidates: m::ANSWER_MERGE_ONCE,
    })
}

enum Admit {
    Go(Decision, bool),
    Restart,
    Stop(ApproveOutcome),
}

/// 요청 줄과 판정으로 이 승인을 들이나 — 누를 때와 카드에 단추를 둘지 볼 때가 같이 쓴다.
fn admit(
    args: ApproveArgs<'_>,
    agent: &str,
    channel: Option<&str>,
    locked: Option<&LockedRequest>,
    v: &Verdict,
) -> Admit {
    // 소유자 확인 카드의 허락은 `owner_ask::approve` 하나뿐이다 — 버튼 답·묶음·거울·글 승인은 모두 여기서 멈춘다.
    if locked.is_some_and(|l| super::owner_ask::is_kind(&l.kind)) {
        return Admit::Stop(refused(
            409,
            super::owner_ask::UPDATE_REQUIRED,
            super::owner_ask::UPDATE_REQUIRED_MESSAGE,
        ));
    }
    let shape = Shape {
        option: args.option,
        kind: "",
        has_mandate: false,
        has_denial: false,
        has_once: args.has_once,
        via_mirror: args.mirror_message_id.is_some(),
    };
    let d = match recheck_locked(agent, channel, locked, shape) {
        Recheck::Go(d) => d,
        Recheck::Restart => return Admit::Restart,
        Recheck::HandToTs => return Admit::Stop(ApproveOutcome::HandToTs),
        Recheck::Gone => return Admit::Stop(not_found()),
    };
    if d == Decision::Deny {
        return Admit::Stop(ApproveOutcome::HandToTs);
    }
    // S5.4 12e — 소유자가 아닌 사람(`AfterVerdict::HandToTs`)도 여기서는 들인다: 쓰기 없는 거절까지만 Rust, 쓰는 길은
    // [`approve_write`] 가 쓰기 전에 TS 로 넘긴다.
    let as_owner = match after_verdict(v, d) {
        AfterVerdict::Forbidden => {
            return Admit::Stop(refused(403, "forbidden", FORBIDDEN_MESSAGE));
        }
        AfterVerdict::HandToTs => false,
        AfterVerdict::Go { as_owner } => as_owner,
    };
    Admit::Go(d, as_owner)
}

/// 이 선택지를 누르면 되나 — `v` 는 그 선택지가 드는 단계로 한 판정이다. 읽기만 하고 잠그지 않는다.
pub async fn can_press(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    v: &Verdict,
) -> sqlx::Result<bool> {
    if can_press_as(conn, locked, args, v).await? {
        return Ok(true);
    }
    // 도구 카드에서 위임장을 못 세우면 [`decide_approve`] 가 7일 승인으로 한 번 더 한다.
    if args.option != "approve_new_mandate" || locked.kind != "tool" || !new_mandate_core_on() {
        return Ok(false);
    }
    let again = ApproveArgs {
        option: "approve",
        ..args
    };
    can_press_as(conn, locked, again, v).await
}

async fn can_press_as(
    conn: &mut PgConnection,
    locked: &LockedRequest,
    args: ApproveArgs<'_>,
    v: &Verdict,
) -> sqlx::Result<bool> {
    let ch = locked.channel_id.as_deref();
    match admit(args, &locked.agent_id, ch, Some(locked), v) {
        Admit::Go(d, as_owner) => can_approve(conn, locked, args, d, as_owner).await,
        _ => Ok(false),
    }
}

/// 잠그는 문장에서 잠금만 뺀다 — 단추를 둘지 보는 읽기가 누를 때와 같은 문장을 쓰게 한다.
pub(super) fn without_lock(sql: &'static str, lock: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static S: OnceLock<Mutex<HashMap<&'static str, &'static str>>> = OnceLock::new();
    let mut m = S
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry(sql).or_insert_with(|| {
        assert_eq!(sql.matches(lock).count(), 1, "잠금의 꼴이 바뀌었다: {sql}");
        Box::leak(sql.replace(lock, "").into_boxed_str())
    })
}

const PEEK_REQUEST: &str =
    "select agent_id::text, channel_id::text from permission_request where id = $1::uuid";

async fn approve_attempt(
    pool: &sqlx::PgPool,
    args: ApproveArgs<'_>,
) -> sqlx::Result<Option<ApproveOutcome>> {
    if !is_uuid(args.request_id) || !is_uuid(args.agent_id) || !is_uuid(args.actor_id) {
        return Ok(Some(not_found()));
    }
    let mut tx = pool.begin().await?;
    let first: Option<(String, Option<String>)> = sqlx::query_as(PEEK_REQUEST)
        .bind(args.request_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((agent, channel)) = first else {
        return Ok(Some(not_found()));
    };
    if agent != args.agent_id {
        return Ok(Some(not_found()));
    }
    let asker = super::decide_core::card_asker_if_staged(&mut tx, &agent, args.request_id).await?;
    let need = Need::card(super::decide_stage::stage_of(args.option), asker.as_deref());
    let v = may_decide_for_locked(&mut tx, &agent, args.actor_id, channel.as_deref(), need).await?;
    let locked = lock_request(&mut tx, args.request_id).await?;
    let (d, as_owner) = match admit(args, &agent, channel.as_deref(), locked.as_ref(), &v) {
        Admit::Go(d, as_owner) => (d, as_owner),
        Admit::Restart => return Ok(None),
        Admit::Stop(no) => return Ok(Some(no)),
    };
    let Some(locked) = locked else {
        return Ok(Some(not_found()));
    };
    // S5.4 12e — 기다리던 요청이 만료됐으면 TS 처럼 결정 tx 를 버리고 그 요청만 만료로 닫은 뒤 409(쓰는 칸이 다 있을 때만).
    if locked.status == "pending" && locked.expired && decide_expire_core_on() {
        tx.rollback().await?;
        crate::loops::permission_expire::expire_permission_requests(pool, Some(args.request_id))
            .await?;
        return Ok(Some(refused(
            409,
            "request_expired",
            REQUEST_EXPIRED_MESSAGE,
        )));
    }
    let out = approve_write(&mut tx, &locked, args, d, as_owner).await?;
    if matches!(out, ApproveOutcome::Granted { .. }) {
        tx.commit().await?;
    }
    Ok(Some(out))
}

/// 승인 입구 — [`super::decide_core::decide_deny`] 와 같은 재시도·다시 하기 규칙.
pub async fn decide_approve(
    pool: &sqlx::PgPool,
    args: ApproveArgs<'_>,
) -> Result<ApproveOutcome, ApproveError> {
    let out = approve_once_shape(pool, args).await?;
    // TS `decide`: [이 스레드로 위임장 만들고 더하기]인데 위임장을 세울 수 없으면 7일 승인으로 한 번 더 한다.
    // P3 B3 — merge 는 넘어가지 않는다(D1: 소유자의 7일 merge grant 는 모든 위임장에 상시 줄로 펼쳐진다). TS `isMergeRequest` 처럼
    // 요청 줄의 kind 를 다시 읽는다(잠금 없음 — TS 도 결정 tx 밖에서 읽는다).
    if args.option == "approve_new_mandate"
        && matches!(
            &out,
            ApproveOutcome::Refused {
                code: "mandate_unavailable",
                ..
            }
        )
        && !is_merge_request(pool, args.request_id).await?
    {
        return approve_once_shape(
            pool,
            ApproveArgs {
                option: "approve",
                ..args
            },
        )
        .await;
    }
    Ok(out)
}

/// TS `isMergeRequest` — 요청 줄이 merge 인가(없으면 아니다). 잠그지 않는다.
async fn is_merge_request(pool: &sqlx::PgPool, request_id: &str) -> Result<bool, ApproveError> {
    let kind: Option<String> =
        sqlx::query_scalar("select kind from permission_request where id = $1::uuid")
            .bind(request_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| ApproveError::Lock(LockRetryError::Other(e)))?;
    Ok(kind.as_deref() == Some("merge"))
}

async fn approve_once_shape(
    pool: &sqlx::PgPool,
    args: ApproveArgs<'_>,
) -> Result<ApproveOutcome, ApproveError> {
    for _ in 0..=MAX_RESTARTS {
        match retry_lock_once(|| approve_attempt(pool, args)).await {
            Ok(Some(out)) => return Ok(out),
            Ok(None) => continue,
            Err(e) => return Err(ApproveError::Lock(e)),
        }
    }
    Err(ApproveError::RestartsExhausted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_via_follows_entry() {
        let base = ApproveArgs {
            agent_id: "a",
            request_id: "r",
            actor_id: "u",
            option: "approve",
            has_once: false,
            once: None,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        };
        assert_eq!(line_via(base), "button");
        let m = ApproveArgs {
            mirror_message_id: Some("m"),
            ..base
        };
        assert_eq!(line_via(m), "mirror");
        let b = ApproveArgs {
            bundle_message_id: Some("b"),
            ..base
        };
        assert_eq!(line_via(b), "bundle");
    }

    #[test]
    fn tool_approve_once_routing() {
        use super::super::decide_core::rust_takes;
        let base = Shape {
            option: "approve_once",
            kind: "tool",
            has_mandate: false,
            has_denial: false,
            has_once: false,
            via_mirror: false,
        };
        assert_eq!(rust_takes(base), Some(Decision::ApproveOnce));
        let mandate = Shape {
            has_mandate: true,
            ..base
        };
        assert_eq!(rust_takes(mandate), Some(Decision::ApproveOnce));
        // S5.5 d — 거울에서 누른 머지 [이번 한 번](원본 카드의 once·거절 기록)도 Rust.
        assert_eq!(
            rust_takes(Shape {
                kind: "merge",
                has_once: true,
                has_denial: true,
                via_mirror: true,
                ..base
            }),
            Some(Decision::ApproveOnce)
        );
        // 0-1 ② — 쓰기 없는 409 `not_once` 꼴도 Rust: once 가 붙은 tool·command, 거절 기록이나 once 가 없는 merge.
        for s in [
            Shape {
                has_once: true,
                ..base
            },
            Shape {
                kind: "merge",
                ..base
            },
            Shape {
                kind: "merge",
                has_denial: true,
                ..base
            },
            Shape {
                kind: "merge",
                has_once: true,
                ..base
            },
            Shape {
                kind: "command",
                has_once: true,
                ..base
            },
        ] {
            assert_eq!(rust_takes(s), Some(Decision::ApproveOnce), "{s:?}");
        }
        // 거절 기록이 붙은 tool·command, `approve_once` 가 아닌 선택지에 붙은 once 는 TS.
        for s in [
            Shape {
                has_denial: true,
                ..base
            },
            Shape {
                has_once: true,
                has_denial: true,
                ..base
            },
            Shape {
                kind: "command",
                has_once: true,
                has_denial: true,
                ..base
            },
            Shape {
                option: "approve_hour",
                kind: "command",
                has_once: true,
                ..base
            },
            Shape {
                option: "approve",
                kind: "merge",
                has_once: true,
                has_denial: true,
                ..base
            },
        ] {
            assert_eq!(rust_takes(s), None, "{s:?}");
        }
        // S5.4 — 머지 거절 카드의 [이번 한 번](once·거절 기록·위임장 없음)은 Rust.
        let merge_once = Shape {
            kind: "merge",
            has_once: true,
            has_denial: true,
            ..base
        };
        assert_eq!(rust_takes(merge_once), Some(Decision::ApproveOnce));
        let with_mandate = Shape {
            has_mandate: true,
            ..merge_once
        };
        assert_eq!(rust_takes(with_mandate), Some(Decision::ApproveOnce));
    }

    #[test]
    fn not_once_message_matches_ts() {
        assert_eq!(
            NOT_ONCE_MESSAGE,
            "only a card raised from a merge refusal can approve one merge"
        );
    }

    #[test]
    fn answer_candidates_follow_ts_order() {
        assert_eq!(ANSWER_HOUR[0], "approve_hour");
        assert_eq!(ANSWER_ONCE[0], "approve_once");
        assert_eq!(ANSWER_TOOL[0], "approve");
    }

    #[test]
    fn privileges_extend_deny() {
        for p in super::super::decide_core::DENY_PRIVILEGES {
            assert!(APPROVE_PRIVILEGES.contains(p), "{p:?}");
        }
    }
}
