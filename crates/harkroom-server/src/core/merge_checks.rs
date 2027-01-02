//! S5.4 — `POST /agent/merge-checks`(TS `mergeRoutes.ts` → `mergeGrants.ts::checkMerge`) — **부분 이식**.
//!
//! Rust 는 판정 전의 두 갈래만 답한다: 오퍼레이터를 거치지 않은 요청(403 `forbidden`)과 zod 모양이 틀린 본문(400 `bad_request`).
//! 쓰기 풀에 [`MERGE_CHECKS_DENY_PRIVILEGES`] 가 다 있으면 그림자 감사가 비는 이른 거절([`early_denial`] — 403 `lease_invalid`·400 `bad_repo`,
//! `repo.merge.denied` 감사 포함)도 Rust 가 답한다. [`MERGE_CHECKS_ALLOW_PRIVILEGES`] 까지 있으면 흔한 허락 길(위임 스위치 꺼짐·임대에 위임장 없음·
//! 1회 승인 없음·머지 grant 있음·사람 턴 또는 `allow_agent_cause`)도 Rust 가 `repo.merge.checked`·`mandate.shadow` 감사와 함께 답한다.
//! 11차: [`MERGE_CHECKS_CARD_PRIVILEGES`] 까지 있으면 grant 없음(`not_granted` — 사람 턴이면 카드용 `merge_denial`·`denialId`, 아니면 카드 없이)도,
//! 위임장 없는 끝난·만료 임대의 `lease_invalid`(그림자 포함)는 이른 거절 풀로 Rust 가 답한다. 12차: 카드 풀이 있으면 grant 는 있는데 사람 턴이 아닌 갈래(사슬 `causeChainRoot` — 통과면 `viaChain` 허락, 끊기면 `cause_not_human` 카드)도 Rust.
//! P6-8 기준으로 판정 본체(1회 승인 소모·위임 판정·사슬·`merge_denial` 카드·그림자 감사)는 위 풀이 다 있으면 Rust 가 답한다.
//! 아직 TS 로 넘기는 것은 다음뿐이다(넘기는 쪽은 임대를 읽기만 하고 쓰지 않는다):
//! - 위 권한 풀(카드·승인·위임·enforce)이 모자랄 때.
//! - 1회 승인 행이 보였다가 쓰기 풀 peek 에서 사라진 경합(TS 가 다시 판정한다).
//! - 방어용 갈래: 임대 `channel_id`·`thread_root_id`, grant `granted_by` 가 null 인 행. 셋 다 스키마가 `not null` 이라
//!   (086 `secret_turn_lease`, 055 `account_grant`) 실제로는 닿지 않는다 — sqlx 가 `Option` 으로 읽어서 남은 꼴이다.
//! - `merge-results`: int4 를 넘는 PR 번호, `queued` 감시 쓰기 풀이 없을 때.
//!
//! 15a: 위임 스위치가 꺼졌고 [`super::mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES`] 가 있으면, 임대에 위임장이 있어도 위 갈래를 Rust 가 답하고
//! 그림자는 `findLine` 결과(`mandateVerdict`·`lineId`·`lineVia`)를 적는다. 스위치가 켜진 판정(`consumeLine`·`no_mandate_line`)은
//! S5.5 a 부터 [`super::mandate_line_match::MERGE_CHECKS_ENFORCE_PRIVILEGES`]·카드 권한까지 있으면 Rust 가 답한다(없으면 TS).
//!
//! `POST /agent/merge-results`(TS `reportMerge`)도 같은 꼴로 부분 이식한다 — 403 `forbidden`·400 `bad_request` 만 Rust,
//! 읽기 풀([`MERGE_RESULTS_PRIVILEGES`])이 있으면 N1 관문(403 `lease_invalid`·400 `bad_repo`·409 `already_reported`/`not_checked`)도
//! Rust 가 답한다. 글 경로와 [`MERGE_RESULTS_WRITE_PRIVILEGES`] 까지 있으면 받을 `failed` 보고(CI 거절이면 `recordCiDenial`·`denialId` 까지)와 `merged` 보고
//! (무시한 체크 꼬리·`obsoleteMergeCards` 카드 닫기·`noteOnceGhUserUsed` gh 이름 메모 포함)도 Rust 가 적는다 — 시스템 줄·감사·201 `{ messageId }`.
//! `queued` 보고도 Rust 가 적는다. 위임 v2 스위치가 켜졌으면 TS `autoWatchOnQueued` 처럼 머지 스레드에 `until: merged` 감시
//! (`source: merge_queue`)까지 건다 — 감시 쓰기 풀([`super::mcp::pr_watch::PR_WATCH_PRIVILEGES`])이 없거나 스위치를 모르면 쓰기 전에 TS 로 넘긴다.
use super::grant_reads::through_operator;
use super::merge_approval_peek::str_len_ok;
use super::msg_read::is_uuid;
use super::readiness::Gate;
use crate::auth::RequireAccount;
use crate::directory::json_err;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use std::net::SocketAddr;
use std::sync::Arc;

const FORBIDDEN: &str = "only an agent through its operator can do this";
const BAD: &str = "leaseId, token, repo, number and a 40-hex headSha are required";

/// zod `^[A-Za-z0-9][A-Za-z0-9-]{0,38}$`.
fn gh_user_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 39
        && b[0].is_ascii_alphanumeric()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}

/// zod `{ leaseId, token, repo, number, headSha, ghUser? }` 모양만 본다(남는 키는 zod 처럼 무시).
pub fn shape_ok(body: Option<&Value>) -> bool {
    let empty = Map::new();
    let o = match body {
        None => &empty,
        Some(v) => match v.as_object() {
            Some(o) => o,
            None => return false,
        },
    };
    let ok = (|| {
        if !is_uuid(o.get("leaseId")?.as_str()?) {
            return None;
        }
        str_len_ok(o.get("token")?, 1, 200)?;
        str_len_ok(o.get("repo")?, 3, 201)?;
        let n = o.get("number")?.as_f64()?;
        if !(n > 0.0 && n.fract() == 0.0 && n <= 9_007_199_254_740_991.0) {
            return None;
        }
        let h = o.get("headSha")?.as_str()?;
        if !(h.len() == 40 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))) {
            return None;
        }
        if let Some(g) = o.get("ghUser")
            && !gh_user_ok(g.as_str()?)
        {
            return None;
        }
        Some(())
    })();
    ok.is_some()
}

const BAD_RESULT: &str = "leaseId, token, repo, number, headSha and result are required";

/// 키가 없거나 `null` 이면 통과(zod `.nullable().optional()`), 아니면 길이 0..=max 문자열.
fn opt_null_str(o: &Map<String, Value>, k: &str, max: usize) -> Option<()> {
    match o.get(k) {
        None | Some(Value::Null) => Some(()),
        Some(v) => str_len_ok(v, 0, max).map(|_| ()),
    }
}

/// zod `z.array(z.string().max(1000)).max(100)`.
fn str_array_ok(v: &Value) -> Option<()> {
    let a = v.as_array()?;
    if a.len() > 100 {
        return None;
    }
    for x in a {
        str_len_ok(x, 0, 1000)?;
    }
    Some(())
}

/// TS `/agent/merge-results` 의 zod 모양 — `base` + `result`·`mergeSha?`·`error?`·`ciRefusal?`·`ignoredChecks?`·
/// `noPrChecks?`·`ghUserUsed?`(남는 키는 무시).
pub fn results_shape_ok(body: Option<&Value>) -> bool {
    let empty = Map::new();
    let o = match body {
        None => &empty,
        Some(v) => match v.as_object() {
            Some(o) => o,
            None => return false,
        },
    };
    let ok = (|| {
        if !is_uuid(o.get("leaseId")?.as_str()?) {
            return None;
        }
        str_len_ok(o.get("token")?, 1, 200)?;
        str_len_ok(o.get("repo")?, 3, 201)?;
        let n = o.get("number")?.as_f64()?;
        if !(n > 0.0 && n.fract() == 0.0 && n <= 9_007_199_254_740_991.0) {
            return None;
        }
        if !sha_ok(o.get("headSha")?.as_str()?) {
            return None;
        }
        if !matches!(o.get("result")?.as_str()?, "merged" | "queued" | "failed") {
            return None;
        }
        match o.get("mergeSha") {
            None | Some(Value::Null) => {}
            Some(v) => {
                if !sha_ok(v.as_str()?) {
                    return None;
                }
            }
        }
        opt_null_str(o, "error", 1000)?;
        match o.get("ciRefusal") {
            None | Some(Value::Null) => {}
            Some(v) => {
                let c = v.as_object()?;
                str_len_ok(c.get("code")?, 0, 40)?;
                opt_null_str(c, "mergeState", 40)?;
                str_array_ok(c.get("checks")?)?;
            }
        }
        if let Some(v) = o.get("ignoredChecks") {
            str_array_ok(v)?;
        }
        if let Some(v) = o.get("noPrChecks") {
            v.as_bool()?;
        }
        opt_null_str(o, "ghUserUsed", 100)?;
        Some(())
    })();
    ok.is_some()
}

fn sha_ok(h: &str) -> bool {
    h.len() == 40 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// `merge-results` 의 N1 관문(읽기만)에 쓰는 권한. 없으면 관문 없이 403/400 만 Rust 가 답한다.
pub const MERGE_RESULTS_PRIVILEGES: &[(&str, &str)] =
    &[("secret_turn_lease", "SELECT"), ("audit_log", "SELECT")];

/// TS `readLease` 중 이 라우트가 쓰는 칸(보고는 턴이 끝난 뒤 올 수 있어 `ended` 는 보지 않는다).
const RESULTS_LEASE_SQL: &str = "select l.id::text, l.agent_id::text, l.operator_id::text, \
       l.expires_at <= $3::timestamptz \
     from secret_turn_lease l where l.id = $1::uuid and l.token_hash = $2::text";

/// TS `reportMerge` 의 `trail` select.
const TRAIL_SQL: &str = "select action from audit_log \
      where action in ('repo.merge.checked', 'repo.merge.merged', 'repo.merge.queued', 'repo.merge.failed') \
        and target = $1 and detail->>'leaseId' = $2 and (detail->>'number')::int = $3::bigint and detail->>'headSha' = $4";

pub struct ResultsState {
    pub read: Option<sqlx::PgPool>,
    /// 받을 `failed` 보고(CI 거절 아님)를 Rust 가 적는 글 경로 — 쓰기 풀에 [`MERGE_RESULTS_WRITE_PRIVILEGES`] 까지 있을 때만.
    pub post: Option<super::msg_post::PostState>,
    /// 위임 v2 가 켜진 `queued` 보고의 감시(TS `autoWatchOnQueued`)를 거는 풀 — 쓰기 풀에 `PR_WATCH_PRIVILEGES` 가 다 있을 때만.
    pub watch: Option<sqlx::PgPool>,
}

/// 받을 보고 중 Rust 가 적는 갈래(`result: failed`·CI 거절 아님)가 읽고 쓰는 칸. 글 경로 칸은
/// `msg_post::MESSAGE_POST_PRIVILEGES` 로 따로 본다. 하나라도 없으면 받을 보고는 TS 로 넘긴다.
pub const MERGE_RESULTS_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("audit_log", "SELECT"),
    ("audit_log", "INSERT"),
    ("merge_approval.id", "SELECT"),
    ("merge_approval.approved_by", "SELECT"),
    ("merge_approval.ci_override", "SELECT"),
    ("merge_approval.used_lease_id", "SELECT"),
    ("merge_approval.scope", "SELECT"),
    ("merge_approval.pr_number", "SELECT"),
    ("merge_approval.head_sha", "SELECT"),
    ("merge_approval.gh_user", "SELECT"),
    ("merge_approval.approved_checks", "SELECT"),
    ("merge_approval.denial_id", "SELECT"),
    ("merge_denial.id", "SELECT"),
    ("merge_denial.scope", "SELECT"),
    ("merge_denial.pr_number", "SELECT"),
    ("merge_denial.used_at", "SELECT"),
    ("merge_denial.obsoleted_at", "SELECT"),
    ("merge_denial.obsoleted_at", "UPDATE"),
    ("merge_denial.agent_id", "SELECT"),
    ("merge_denial.channel_id", "SELECT"),
    ("merge_denial.thread_root_id", "SELECT"),
    ("merge_denial.head_sha", "SELECT"),
    ("merge_denial.expires_at", "SELECT"),
    ("merge_denial.reason", "SELECT"),
    ("merge_denial.created_at", "SELECT"),
    ("merge_denial.lease_id", "UPDATE"),
    ("merge_denial.failed_checks", "UPDATE"),
    ("merge_denial.agent_id", "INSERT"),
    ("merge_denial.scope", "INSERT"),
    ("merge_denial.pr_number", "INSERT"),
    ("merge_denial.head_sha", "INSERT"),
    ("merge_denial.channel_id", "INSERT"),
    ("merge_denial.thread_root_id", "INSERT"),
    ("merge_denial.lease_id", "INSERT"),
    ("merge_denial.expires_at", "INSERT"),
    ("merge_denial.reason", "INSERT"),
    ("merge_denial.failed_checks", "INSERT"),
    ("permission_request.kind", "SELECT"),
    ("permission_request.status", "SELECT"),
    ("permission_request.target", "SELECT"),
    ("permission_request.denial_id", "SELECT"),
    ("permission_request.id", "SELECT"),
    ("permission_request.agent_id", "SELECT"),
    ("permission_request.card_message_id", "SELECT"),
    ("permission_request.status", "UPDATE"),
    ("permission_request.decided_at", "UPDATE"),
    ("merge_denial.card_message_id", "SELECT"),
    ("message.meta", "UPDATE"),
    ("account_grant", "SELECT"),
    ("agent_config", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("account", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("message", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
];

/// 받을 보고의 임대(채널·스레드까지).
const POST_LEASE_SQL: &str = "select l.id::text, l.agent_id::text, l.operator_id::text, l.channel_id::text, \
       l.thread_root_id::text, l.expires_at <= $3::timestamptz \
     from secret_turn_lease l where l.id = $1::uuid and l.token_hash = $2::text";

/// TS `reportMerge` 의 `trail` select(위임 사슬 뿌리까지).
const POST_TRAIL_SQL: &str = "select action, detail->'viaChain' from audit_log \
      where action in ('repo.merge.checked', 'repo.merge.merged', 'repo.merge.queued', 'repo.merge.failed') \
        and target = $1 and detail->>'leaseId' = $2 and (detail->>'number')::int = $3::bigint and detail->>'headSha' = $4";

/// TS `reportMerge` 의 `usedApproval` select.
const USED_APPROVAL_SQL: &str = "select id::text, approved_by::text, ci_override, approved_checks \
       from merge_approval where used_lease_id = $1::uuid and scope = $2 and pr_number = $3::bigint and head_sha = $4";

/// JS 참 값(`x.viaChain` 의 `&&`).
pub(crate) fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// TS `isCiRefusal`.
pub fn is_ci_refusal(c: Option<&Value>) -> bool {
    let Some(c) = c.and_then(Value::as_object) else {
        return false;
    };
    let code = c.get("code").and_then(Value::as_str);
    code == Some("ci_not_green")
        || (code == Some("not_mergeable")
            && c.get("mergeState").and_then(Value::as_str) == Some("UNSTABLE"))
}

/// Rust 가 적을 수 있는 보고인가 — `failed`(CI 거절 포함)·`merged`(카드 닫기·gh 이름 메모 포함)·`queued`(무시한 체크 포함). 감시
/// 가 필요한 `queued` 는 감시 쓰기 풀이 없으면 `report_failed` 가 TS 로 넘긴다.
pub fn rust_reportable(o: &Value) -> bool {
    matches!(
        o.get("result").and_then(Value::as_str),
        Some("failed" | "merged" | "queued")
    )
}

/// TS `checkNamesForBody` — 이름마다 코드 스팬, 멘션·토큰 글자는 비슷한 글자로.
pub fn check_names_for_body(names: &[String]) -> String {
    names
        .iter()
        .map(|n| {
            format!(
                "`{}`",
                n.replace('`', "'")
                    .replace('@', "＠")
                    .replace('<', "‹")
                    .replace('>', "›")
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// TS `checkNamesText`.
pub fn check_names_text(names: &[String]) -> String {
    names
        .join(", ")
        .replace('@', "＠")
        .replace('<', "‹")
        .replace('>', "›")
}

/// TS `grewAfterApproval` — CI 무시 승인인데 래퍼가 다시 읽은 무시 목록에 승인 때 없던 이름이 있다.
pub fn grew_after_approval(ci_override: bool, ignored: &[String], approved: &[String]) -> bool {
    ci_override && ignored.iter().any(|n| !approved.contains(n))
}

/// TS `ignoredTail`.
fn ignored_tail(ci_override: bool, ignored: &[String], grew: bool) -> String {
    let mut t = String::new();
    if ci_override {
        t.push_str(" · CI 실패 무시 승인");
    }
    if !ignored.is_empty() {
        t.push_str(&format!(" · 무시: {}", check_names_for_body(ignored)));
    }
    if grew {
        t.push_str(" (승인 뒤 늘어남)");
    }
    t
}

/// TS `tailVariant`.
fn tail_variant(ci_override: bool, ignored: &[String], grew: bool) -> Option<&'static str> {
    if ignored.is_empty() {
        None
    } else if !ci_override {
        Some("Ignoring")
    } else if grew {
        Some("CiOverrideGrew")
    } else {
        Some("CiOverride")
    }
}

const APPROVAL_GH_SQL: &str = "select gh_user is null from merge_approval where id = $1::uuid";

const HANDLE_SQL: &str = "select handle from account where id = $1::uuid";

/// TS `merged` 줄(무시한 체크 0개) — `failed_line` 의 meta 를 고쳐 쓴다.
#[allow(clippy::too_many_arguments)]
pub fn merged_line(
    repo: &str,
    number: i64,
    head_sha: &str,
    merge_sha: Option<&str>,
    error: Option<&str>,
    granter: Option<(&str, &str)>,
    granter_id: Option<&str>,
    via_approval: bool,
    ci_override: bool,
    no_pr_checks: bool,
    chain_root_id: Option<&str>,
    ignored: &[String],
    grew: bool,
) -> (String, Map<String, Value>) {
    let (_, mut meta) = failed_line(
        repo,
        number,
        head_sha,
        merge_sha,
        error,
        granter_id,
        via_approval,
        ci_override,
        chain_root_id,
    );
    let sha: String = merge_sha.unwrap_or(head_sha).chars().take(9).collect();
    let tail = ignored_tail(ci_override, ignored, grew);
    let mut body = format!("🔀 {repo}#{number} 머지됨 · {sha}");
    if let Some((_, h)) = granter {
        body.push_str(&format!(" · 권한: {h}"));
    }
    body.push_str(&tail);
    body.push_str(" (래퍼 보고)");
    if let Some(Value::Object(m)) = meta.get_mut("merge") {
        m.insert("result".into(), json!("merged"));
        if !ignored.is_empty() {
            m.insert("ignoredChecks".into(), json!(ignored));
        }
        if grew {
            m.insert("grewAfterApproval".into(), json!(true));
        }
        if no_pr_checks {
            m.insert("noPrChecks".into(), json!(true));
        }
    }
    meta.remove("i18n");
    let clip = |s: &str| super::api_results::js_slice(s, 200);
    if tail.is_empty() {
        let i18n = match granter {
            Some((id, _)) => json!({ "key": "system.merge.mergedGranted", "args": {
                "repo": clip(repo), "number": number, "sha": sha, "granterId": clip(id) } }),
            None => json!({ "key": "system.merge.merged", "args": {
                "repo": clip(repo), "number": number, "sha": sha } }),
        };
        meta.insert("i18n".into(), i18n);
    } else if let (Some(v), Some((id, _))) = (tail_variant(ci_override, ignored, grew), granter) {
        meta.insert(
            "i18n".into(),
            json!({ "key": format!("system.merge.merged{v}"), "args": {
                "repo": clip(repo), "number": number, "sha": sha, "granterId": clip(id),
                "checks": clip(&check_names_text(ignored)) } }),
        );
    }
    (body, meta)
}

/// TS `queued` 줄(무시한 체크 0개) — `merged_line` 의 meta 를 고쳐 쓴다.
#[allow(clippy::too_many_arguments)]
pub fn queued_line(
    repo: &str,
    number: i64,
    head_sha: &str,
    merge_sha: Option<&str>,
    error: Option<&str>,
    granter: Option<(&str, &str)>,
    granter_id: Option<&str>,
    via_approval: bool,
    ci_override: bool,
    no_pr_checks: bool,
    chain_root_id: Option<&str>,
    ignored: &[String],
    grew: bool,
) -> (String, Map<String, Value>) {
    let (_, mut meta) = merged_line(
        repo,
        number,
        head_sha,
        merge_sha,
        error,
        granter,
        granter_id,
        via_approval,
        ci_override,
        no_pr_checks,
        chain_root_id,
        ignored,
        grew,
    );
    let head: String = head_sha.chars().take(9).collect();
    let tail = ignored_tail(ci_override, ignored, grew);
    let mut body = format!("📥 {repo}#{number} 머지 큐에 넣음 · head {head}");
    if let Some((_, h)) = granter {
        body.push_str(&format!(" · 권한: {h}"));
    }
    body.push_str(&tail);
    body.push_str(" (래퍼 보고)");
    if let Some(Value::Object(m)) = meta.get_mut("merge") {
        m.insert("result".into(), json!("queued"));
    }
    meta.remove("i18n");
    let clip = |s: &str| super::api_results::js_slice(s, 200);
    if let (false, Some(v), Some((id, _))) = (
        tail.is_empty(),
        tail_variant(ci_override, ignored, grew),
        granter,
    ) {
        meta.insert(
            "i18n".into(),
            json!({ "key": format!("system.merge.queued{v}"), "args": {
                "repo": clip(repo), "number": number, "head": head, "granterId": clip(id),
                "checks": clip(&check_names_text(ignored)) } }),
        );
    }
    if tail.is_empty() {
        let i18n = match granter {
            Some((id, _)) => json!({ "key": "system.merge.queuedGranted", "args": {
                "repo": clip(repo), "number": number, "head": head, "granterId": clip(id) } }),
            None => json!({ "key": "system.merge.queued", "args": {
                "repo": clip(repo), "number": number, "head": head } }),
        };
        meta.insert("i18n".into(), i18n);
    }
    (body, meta)
}

/// TS `failed` 줄 — 본문과 `meta`(i18n 은 CI 무시 승인 꼬리가 없을 때만).
#[allow(clippy::too_many_arguments)]
pub fn failed_line(
    repo: &str,
    number: i64,
    head_sha: &str,
    merge_sha: Option<&str>,
    error: Option<&str>,
    granter_id: Option<&str>,
    via_approval: bool,
    ci_override: bool,
    chain_root_id: Option<&str>,
) -> (String, Map<String, Value>) {
    let head: String = head_sha.chars().take(9).collect();
    let body = format!("⛔ {repo}#{number} 머지 실패 · head {head} (래퍼 보고)");
    let mut merge = Map::new();
    merge.insert("repo".into(), json!(repo));
    merge.insert("number".into(), json!(number));
    merge.insert("headSha".into(), json!(head_sha));
    merge.insert("mergeSha".into(), json!(merge_sha));
    merge.insert("result".into(), json!("failed"));
    merge.insert("grantedBy".into(), json!(granter_id));
    merge.insert("viaApproval".into(), json!(via_approval));
    merge.insert(
        "error".into(),
        json!(error.map(|e| super::api_results::js_slice(e, 1000))),
    );
    if ci_override {
        merge.insert("ciOverride".into(), json!(true));
    }
    if let Some(c) = chain_root_id {
        merge.insert("chainRootId".into(), json!(c));
    }
    let mut meta = Map::new();
    meta.insert("merge".into(), Value::Object(merge));
    if !ci_override {
        meta.insert(
            "i18n".into(),
            json!({ "key": "system.merge.failed", "args": {
                "repo": super::api_results::js_slice(repo, 200), "number": number, "head": head } }),
        );
    }
    (body, meta)
}

/// 일로 본 판정의 감사 칸 `work` 로, 거절 줄에 자동화 안내를 붙일지 — 자동화 글로 깼거나 그 아래의 턴이고, 닫힌 까닭이 일이나 위임장이 없는
/// 것일 때만이다. 줄만 없거나(카드로 더할 수 있다) 멈췄거나 읽지 못한 거절에는 맞지 않는 안내다.
fn needs_new_post(work: &Value) -> bool {
    use super::auth_work_shadow::Closed;
    work["automation"] == json!(true)
        && [Closed::NoWork, Closed::NoMandate]
            .iter()
            .any(|c| work["closed"] == json!(c.code()))
}

/// 판정 거절 줄 — 래퍼 판정(merge-checks)에서 막힌 머지도 스레드에 보이게 한다(소유자 결정 2026-12-04).
/// 판정을 지나 gh 에서 실패한 줄([`failed_line`])과 같은 꼴이고, 머지 결과 `denied` 로 가른다. `automation`([`needs_new_post`]) 이면
/// 1회 승인으로만 머지하니 새 글로 시키라고 덧붙인다.
pub fn denied_line(
    repo: &str,
    number: i64,
    head_sha: &str,
    code: &str,
    automation: bool,
) -> (String, Map<String, Value>) {
    let head: String = head_sha.chars().take(9).collect();
    let code = super::api_results::js_slice(code, 64);
    let mut body = format!("⛔ {repo}#{number} 머지 거절 · head {head} · {code} (래퍼 판정)");
    let mut key = "system.merge.denied";
    if automation {
        body.push_str(" · 자동화 글에서 이어진 일은 [이번 한 번]으로만 머지한다. 이어서 시키려면 채널에 새 글로 시킨다");
        key = "system.merge.deniedAutomation";
    }
    let mut merge = Map::new();
    merge.insert("repo".into(), json!(repo));
    merge.insert("number".into(), json!(number));
    merge.insert("headSha".into(), json!(head_sha));
    merge.insert("result".into(), json!("denied"));
    merge.insert("code".into(), json!(code));
    let mut meta = Map::new();
    meta.insert("merge".into(), Value::Object(merge));
    meta.insert(
        "i18n".into(),
        json!({ "key": key, "args": {
            "repo": super::api_results::js_slice(repo, 200), "number": number, "head": head, "code": code } }),
    );
    (body, meta)
}

/// 같은 스레드·PR·head·코드의 판정 거절 줄이 이미 있는가 — 래퍼를 되풀이해 불러도 줄은 하나만 선다.
const DENIED_LINE_EXISTS_SQL: &str = "select exists (select 1 from message \
      where channel_id = $1::uuid and thread_root_id = $2::uuid and kind = 'system' and deleted_at is null \
        and meta->'merge'->>'result' = 'denied' and meta->'merge'->>'repo' = $3 \
        and meta->'merge'->>'number' = $4 and meta->'merge'->>'headSha' = $5 and meta->'merge'->>'code' = $6)";

/// 판정 거절 줄을 그 스레드에 세운다(에이전트 이름의 시스템 줄, 머지 결과 줄과 같은 길).
#[allow(clippy::too_many_arguments)]
async fn post_denied_line(
    st: &super::msg_post::PostState,
    agent: &str,
    channel: &str,
    root: &str,
    repo: &str,
    number: i64,
    head_sha: &str,
    code: &str,
    automation: bool,
) -> sqlx::Result<()> {
    use super::msg_post::{Origin, PostBody, channel_is_dm, post_in_tx};
    let w = &st.write;
    let exists: bool = sqlx::query_scalar(DENIED_LINE_EXISTS_SQL)
        .bind(channel)
        .bind(root)
        .bind(repo)
        .bind(number.to_string())
        .bind(head_sha)
        .bind(code)
        .fetch_one(w)
        .await?;
    if exists {
        return Ok(());
    }
    let (body, meta) = denied_line(repo, number, head_sha, code, automation);
    let audience = super::audience::audience_for(w, channel).await?.to_json();
    let is_dm = channel_is_dm(w, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        ..Origin::default()
    };
    post_in_tx(
        st, channel, agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    Ok(())
}

/// `queued` 보고에서 감시를 누가 거는가. 스위치를 모르거나(값 없음) 켜졌는데 감시 쓰기 풀이 없으면 TS(`Err(())`),
/// 꺼졌으면 감시 없이 줄·감사뿐(`Ok(None)`), 켜졌고 풀이 있으면 그 풀로 Rust 가 건다(`Ok(Some)`).
fn queued_watch_pool(
    v2: Option<bool>,
    watch: Option<&sqlx::PgPool>,
) -> Result<Option<&sqlx::PgPool>, ()> {
    match (v2, watch) {
        (None, _) | (Some(true), None) => Err(()),
        (Some(false), _) => Ok(None),
        (Some(true), Some(p)) => Ok(Some(p)),
    }
}

/// 큐 감시가 안 걸린 까닭(`bad_request`·`forbidden`·`too_many`·`error`). 걸렸으면 `None`.
fn queue_watch_skip(
    made: &Result<Result<String, &'static str>, sqlx::Error>,
) -> Option<&'static str> {
    match made {
        Ok(Ok(_)) => None,
        Ok(Err(code)) => Some(code),
        Err(_) => Some("error"),
    }
}

enum Report {
    Refused(&'static str),
    ToTs,
    Posted(String, Option<String>),
}

/// TS `sanitizeCheckNames` — 제어·서식 문자를 빼고 다듬어 80자(UTF-16)로 자르고, 겹침 없이 20개까지.
pub fn sanitize_check_names(names: Option<&Value>) -> Vec<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"[\p{Cc}\p{Cf}\x{2028}\x{2029}]").unwrap());
    let mut out: Vec<String> = Vec::new();
    let Some(arr) = names.and_then(Value::as_array) else {
        return out;
    };
    for n in arr {
        let Some(n) = n.as_str() else { continue };
        let clean = re.replace_all(n, "");
        let clean = super::api_results::js_slice(clean.trim(), 80)
            .trim()
            .to_owned();
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
        }
        if out.len() >= 20 {
            break;
        }
    }
    out
}

/// TS `recordCiDenial` 의 다시 쓰기(같은 head 의 안 쓴 CI 거절 기록).
const CI_REUSE_SQL: &str = "update merge_denial set lease_id = $7::uuid, failed_checks = $9 \
      where id = (select id from merge_denial \
                   where agent_id = $1::uuid and scope = $2 and channel_id = $3::uuid and thread_root_id = $4::uuid and pr_number = $5::bigint and head_sha = $6 \
                     and used_at is null and obsoleted_at is null and expires_at > $8::timestamptz and reason = 'ci_not_green' \
                   order by created_at desc limit 1) \
      returning id::text";

/// TS `obsoleteOtherHeads`(ci = true).
const CI_OBSOLETE_SQL: &str = "update merge_denial set obsoleted_at = $7::timestamptz \
      where agent_id = $1::uuid and scope = $2 and channel_id = $3::uuid and thread_root_id = $4::uuid and pr_number = $5::bigint and head_sha <> $6 \
        and used_at is null and obsoleted_at is null \
        and (reason = 'ci_not_green') = true";

const CI_INSERT_SQL: &str = "insert into merge_denial (agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason, failed_checks) \
     values ($1::uuid, $2, $3::bigint, $4, $5::uuid, $6::uuid, $7::uuid, $8::timestamptz + interval '24 hours', 'ci_not_green', $9) returning id::text";

/// 거절 기록에는 하루 상한이 없다(소유자 결정 2026-12-04, 「상한을 아예 없애」). 상한이 차면 카드용 `denialId` 없이
/// 거절만 나가 에이전트가 까닭을 지어냈다. 같은 PR·head·사유는 다시 쓰고(`*_REUSE_SQL`) 다른 head 는 버리므로
/// 살아 있는 행은 (스레드·PR·사유)마다 하나다.
#[allow(clippy::too_many_arguments)]
async fn record_ci_denial(
    w: &sqlx::PgPool,
    agent: &str,
    scope: &str,
    channel: &str,
    thread_root: &str,
    lease_id: &str,
    number: i64,
    head_sha: &str,
    checks: &[String],
    now: &str,
) -> sqlx::Result<String> {
    let reused: Option<String> = sqlx::query_scalar(CI_REUSE_SQL)
        .bind(agent)
        .bind(scope)
        .bind(channel)
        .bind(thread_root)
        .bind(number)
        .bind(head_sha)
        .bind(lease_id)
        .bind(now)
        .bind(checks)
        .fetch_optional(w)
        .await?;
    if let Some(id) = reused {
        return Ok(id);
    }
    sqlx::query(CI_OBSOLETE_SQL)
        .bind(agent)
        .bind(scope)
        .bind(channel)
        .bind(thread_root)
        .bind(number)
        .bind(head_sha)
        .bind(now)
        .execute(w)
        .await?;
    let id: String = sqlx::query_scalar(CI_INSERT_SQL)
        .bind(agent)
        .bind(scope)
        .bind(number)
        .bind(head_sha)
        .bind(channel)
        .bind(thread_root)
        .bind(lease_id)
        .bind(now)
        .bind(checks)
        .fetch_one(w)
        .await?;
    Ok(id)
}

const GH_CARD_SQL: &str = "update message m \
        set meta = jsonb_set(m.meta, '{permissionRequest}', (m.meta->'permissionRequest') || jsonb_build_object('ghUserUsed', $2::text)) \
       from permission_request r join merge_approval a on a.denial_id = r.denial_id \
      where a.id = $1::uuid and a.gh_user is null and r.status = 'approved_once' and m.id = r.card_message_id \
        and m.deleted_at is null and m.meta ? 'permissionRequest' \
      returning m.id::text";

const GH_MIRROR_SQL: &str = "update message \
          set meta = jsonb_set(meta, '{permissionMirror}', (meta->'permissionMirror') || jsonb_build_object('ghUserUsed', $2::text)) \
        where meta->'ask'->>'mirrorOf' = $1 and deleted_at is null and meta ? 'permissionMirror' \
          and coalesce((meta->'permissionMirror'->>'neutral')::boolean, false) = false \
        returning id::text";

/// TS `noteOnceGhUserUsed` — 카드와 중립 아닌 거울에 고른 gh 이름을 적고 `message.updated` 를 낸다(한 tx).
async fn note_once_gh_user_used(
    w: &sqlx::PgPool,
    approval_id: &str,
    gh_user_used: &str,
) -> sqlx::Result<()> {
    let mut tx = w.begin().await?;
    let cards: Vec<String> = sqlx::query_scalar(GH_CARD_SQL)
        .bind(approval_id)
        .bind(gh_user_used)
        .fetch_all(&mut *tx)
        .await?;
    for card in &cards {
        let mirrors: Vec<String> = sqlx::query_scalar(GH_MIRROR_SQL)
            .bind(card)
            .bind(gh_user_used)
            .fetch_all(&mut *tx)
            .await?;
        for id in std::iter::once(card).chain(mirrors.iter()) {
            if let Some(row) = super::msg_read::message_by_id(&mut *tx, id).await? {
                let message: Value =
                    serde_json::from_str(&row).map_err(|e| sqlx::Error::Decode(e.into()))?;
                if let Some(channel) = message.get("channelId").and_then(Value::as_str) {
                    let audience = super::audience::audience_on(&mut tx, channel)
                        .await?
                        .to_json();
                    crate::write::emit_event(
                        &mut tx,
                        &json!({ "type": "message.updated", "message": message, "audience": audience }),
                    )
                    .await?;
                }
            }
        }
    }
    tx.commit().await
}

/// TS `reportMerge` 의 `failed`(CI 거절 아님) 갈래 — 관문부터 줄·감사까지.
async fn report_failed(
    st: &super::msg_post::PostState,
    watch: Option<&sqlx::PgPool>,
    agent: &str,
    operator: &str,
    o: &Value,
) -> sqlx::Result<Report> {
    use super::merge_approval_peek as pk;
    use super::msg_post::{Origin, Outcome, PostBody, channel_is_dm, post_in_tx};
    let w = &st.write;
    let g = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
    // `queued` 는 위임 v2 스위치가 켜졌을 때 감시(TS `autoWatchOnQueued`)를 건다 — 스위치를 모르거나 감시 풀이 없으면 TS 로.
    let queued_watch = if g("result").as_deref() == Some("queued") {
        match queued_watch_pool(Some(true), watch) {
            Ok(p) => p,
            Err(()) => return Ok(Report::ToTs),
        }
    } else {
        None
    };
    let Some(number) = pk::positive_int(o.get("number").unwrap_or(&Value::Null)) else {
        return Ok(Report::ToTs);
    };
    // TS 의 `(detail->>'number')::int = $3` — int4 를 넘는 PR 번호는 TS 쿼리 오류 갈래다. TS 에 맡긴다.
    if number > i64::from(i32::MAX) {
        return Ok(Report::ToTs);
    }
    let now = pk::db_now(w).await?;
    type Lease = (String, String, Option<String>, String, String, bool);
    let lease: Option<Lease> = sqlx::query_as(POST_LEASE_SQL)
        .bind(g("leaseId").unwrap_or_default())
        .bind(pk::sha256_hex(&g("token").unwrap_or_default()))
        .bind(&now)
        .fetch_optional(w)
        .await?;
    let (lease_id, channel, thread_root): (String, String, String) = match lease {
        Some((id, a, op, c, t, expired))
            if a == agent && op.as_deref() == Some(operator) && !expired =>
        {
            (id, c, t)
        }
        _ => return Ok(Report::Refused("lease_invalid")),
    };
    let Some(scope) = pk::repo_scope(&g("repo").unwrap_or_default()) else {
        return Ok(Report::Refused("bad_repo"));
    };
    let repo = scope["repo:".len()..].to_owned();
    let head_sha = g("headSha").unwrap_or_default();
    let trail: Vec<(String, Option<Value>)> = sqlx::query_as(POST_TRAIL_SQL)
        .bind(&scope)
        .bind(&lease_id)
        .bind(number)
        .bind(&head_sha)
        .fetch_all(w)
        .await?;
    if trail.iter().any(|(a, _)| a != "repo.merge.checked") {
        return Ok(Report::Refused("already_reported"));
    }
    if trail.is_empty() {
        return Ok(Report::Refused("not_checked"));
    }
    let chain_root_id = trail
        .iter()
        .find_map(|(_, v)| v.as_ref().filter(|v| js_truthy(v)))
        .and_then(|v| v.get("rootId"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let owner = repo.split_once('/').map_or(repo.as_str(), |(o, _)| o);
    static GRANT_SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let grant_sql: &'static str = GRANT_SQL.get_or_init(|| {
        format!(
            "select \"grantedBy\"::text from ({}) g",
            super::channels::frag("repo_grant_for")
        )
    });
    let key = super::grant_key::gate(agent);
    let keyed = key == Gate::Open;
    let mut q = sqlx::query_scalar(super::grant_key::merge_read(agent, grant_sql, keyed))
        .bind(agent)
        .bind(vec![scope.clone(), format!("repo:{owner}/*")])
        .bind(&scope)
        .bind(None::<String>)
        .bind("repo.merge");
    if keyed {
        q = q.bind(super::grant_key::merge_asker(w, &lease_id, agent).await?);
    }
    let grant_by: Option<Option<String>> = if key == Gate::Waiting {
        None
    } else {
        q.fetch_optional(w).await?
    };
    let used: Option<(String, String, bool, Vec<String>)> = sqlx::query_as(USED_APPROVAL_SQL)
        .bind(&lease_id)
        .bind(&scope)
        .bind(number)
        .bind(&head_sha)
        .fetch_optional(w)
        .await?;
    let approved_by = used.as_ref().map(|u| u.1.clone());
    let ci_override = used.as_ref().is_some_and(|u| u.2);
    let granter_id = approved_by.clone().or(grant_by.flatten());
    let merge_sha = g("mergeSha");
    let result = g("result");
    let merged = result.as_deref() == Some("merged");
    let queued = result.as_deref() == Some("queued");
    let no_pr_checks = (merged || queued) && o.get("noPrChecks") == Some(&Value::Bool(true));
    let ignored = if merged || queued {
        sanitize_check_names(o.get("ignoredChecks"))
    } else {
        Vec::new()
    };
    let grew = grew_after_approval(
        ci_override,
        &ignored,
        used.as_ref().map_or(&[][..], |u| &u.3[..]),
    );
    let mut gh_memo: Option<(String, String)> = None;
    let (body, mut meta) = if merged || queued {
        // 계정을 비운 승인 + 고른 gh 이름이면 감사에 남기고 `noteOnceGhUserUsed`(카드·거울 고치기)를 한다.
        let gh_used = g("ghUserUsed").filter(|u| gh_user_ok(u));
        if let (Some((id, _, _, _)), Some(u)) = (&used, &gh_used) {
            let blank: Option<bool> = sqlx::query_scalar(APPROVAL_GH_SQL)
                .bind(id)
                .fetch_optional(w)
                .await?;
            match blank {
                Some(true) => gh_memo = Some((id.clone(), u.clone())),
                Some(false) => {}
                None => return Ok(Report::ToTs),
            }
        }
        let handle: Option<String> = match &granter_id {
            Some(id) => {
                sqlx::query_scalar(HANDLE_SQL)
                    .bind(id)
                    .fetch_optional(w)
                    .await?
            }
            None => None,
        };
        let granter = granter_id.as_deref().zip(handle.as_deref());
        let line = if merged { merged_line } else { queued_line };
        line(
            &repo,
            number,
            &head_sha,
            merge_sha.as_deref(),
            g("error").as_deref(),
            granter,
            granter_id.as_deref(),
            approved_by.is_some(),
            ci_override,
            no_pr_checks,
            chain_root_id.as_deref(),
            &ignored,
            grew,
        )
    } else {
        failed_line(
            &repo,
            number,
            &head_sha,
            merge_sha.as_deref(),
            g("error").as_deref(),
            granter_id.as_deref(),
            approved_by.is_some(),
            ci_override,
            chain_root_id.as_deref(),
        )
    };
    if let (Some((_, u)), Some(Value::Object(m))) = (&gh_memo, meta.get_mut("merge")) {
        m.insert("ghUserUsed".into(), json!(u));
        m.insert("ghUserChosenBy".into(), json!("operator"));
    }
    let audience = super::audience::audience_for(w, &channel).await?.to_json();
    let is_dm = channel_is_dm(w, &channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(thread_root.clone()),
        also_in_channel: false,
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        ..Origin::default()
    };
    let row = match post_in_tx(
        st, &channel, agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?
    {
        Outcome::Posted { row, .. } => row,
        Outcome::ToTs => return Ok(Report::ToTs),
        _ => return Ok(Report::Refused("post_failed")),
    };
    let message: Value = serde_json::from_str(&row).map_err(|e| sqlx::Error::Decode(e.into()))?;
    let message_id = message
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut detail = json!({
        "number": number, "headSha": head_sha, "mergeSha": merge_sha, "operatorId": operator,
        "leaseId": lease_id, "messageId": message_id,
    });
    if let Some((id, by, _, _)) = &used {
        detail["approvalId"] = json!(id);
        detail["approvedBy"] = json!(by);
        detail["ciOverride"] = json!(ci_override);
    }
    if !ignored.is_empty() {
        detail["ignoredChecks"] = json!(ignored);
    }
    if grew {
        detail["grewAfterApproval"] = json!(true);
    }
    if let Some((_, u)) = &gh_memo {
        detail["ghUserUsed"] = json!(u);
        detail["ghUserChosenBy"] = json!("operator");
    }
    if no_pr_checks {
        detail["noPrChecks"] = json!(true);
    }
    let ci_checks = (!merged && !queued && is_ci_refusal(o.get("ciRefusal")))
        .then(|| sanitize_check_names(o.get("ciRefusal").and_then(|c| c.get("checks"))));
    let mut denial_id = None;
    if let Some(checks) = &ci_checks {
        denial_id = Some(
            record_ci_denial(
                w,
                agent,
                &scope,
                &channel,
                &thread_root,
                &lease_id,
                number,
                &head_sha,
                checks,
                &now,
            )
            .await?,
        );
        let c = &o["ciRefusal"];
        detail["ciRefusal"] = json!({
            "code": c.get("code").cloned().unwrap_or(Value::Null),
            "mergeState": c.get("mergeState").cloned().unwrap_or(Value::Null),
            "checks": checks,
        });
        detail["denialId"] = json!(denial_id);
    }
    crate::write::record_audit(
        w,
        crate::write::AuditEntry {
            action: if merged {
                "repo.merge.merged"
            } else if queued {
                "repo.merge.queued"
            } else {
                "repo.merge.failed"
            },
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(&scope),
            ip: None,
            detail,
        },
    )
    .await;
    // n6: 계정을 비운 1회 승인이면 그 권한 카드(와 거울)에 고른 이름을 적는다. 실패해도 보고는 남는다.
    if let Some((id, u)) = &gh_memo {
        let _ = note_once_gh_user_used(w, id, u).await;
    }
    // P5: 머지 큐에 넣었으면 머지한 에이전트 이름으로 그 스레드에 `until: merged` 감시를 건다(source=merge_queue). 실패해도 보고는 남는다.
    if let Some(p) = queued_watch {
        let made = super::mcp::pr_watch::auto_watch_on_queued(
            p,
            agent,
            &repo,
            number,
            &head_sha,
            &channel,
            &thread_root,
            Some(&lease_id),
        )
        .await;
        // 감시가 안 걸렸으면 까닭을 감사 줄로 남긴다 — 머지돼도 아무도 깨우지 않는 큐 넣기를 뒤에서 찾을 수 있게.
        if let Some(code) = queue_watch_skip(&made) {
            crate::write::record_audit(
                w,
                crate::write::AuditEntry {
                    action: "repo.merge.queue_watch_skipped",
                    actor_id: Some(agent),
                    actor_handle: None,
                    target: Some(&scope),
                    ip: None,
                    detail: json!({ "number": number, "headSha": head_sha, "leaseId": lease_id, "code": code }),
                },
            )
            .await;
        }
    }
    // 이 PR 을 올린 위임에 머지를 적는다(스위치 `HARKROOM_PR_LINK`). 실패해도 보고는 남는다.
    if merged {
        super::pr_link::merged(w, &scope, number, &head_sha).await;
    }
    // Q3-a: 통과한 판정 뒤의 `merged` 보고면 그 PR 의 기다리는 머지 카드를 모든 에이전트에 걸쳐 닫는다. 실패해도 보고는 남는다.
    if merged {
        let _ = super::merge_closed::obsolete_merge_cards(
            w,
            &scope,
            number,
            "merged",
            agent,
            &now,
            None,
            json!({}),
        )
        .await;
    }
    Ok(Report::Posted(message_id, denial_id))
}

/// N1 관문 전의 거절(`lease_invalid`·`bad_repo`·`already_reported`·`not_checked`) — 쓰기 전 읽기만이라 TS 와 같은 순서로 답한다.
/// `None` 이면 받을 보고 — TS 가 줄·거절 기록·감사를 쓴다.
async fn results_refusal(
    pool: &sqlx::PgPool,
    agent: &str,
    operator: &str,
    o: &Value,
) -> sqlx::Result<Option<&'static str>> {
    let g = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let number = super::merge_approval_peek::positive_int(o.get("number").unwrap_or(&Value::Null));
    let now = super::merge_approval_peek::db_now(pool).await?;
    let lease: Option<(String, String, Option<String>, bool)> = sqlx::query_as(RESULTS_LEASE_SQL)
        .bind(g("leaseId"))
        .bind(super::merge_approval_peek::sha256_hex(&g("token")))
        .bind(&now)
        .fetch_optional(pool)
        .await?;
    let lease_id = match lease {
        Some((id, a, op, expired)) if a == agent && op.as_deref() == Some(operator) && !expired => {
            id
        }
        _ => return Ok(Some("lease_invalid")),
    };
    let Some(scope) = super::merge_approval_peek::repo_scope(&g("repo")) else {
        return Ok(Some("bad_repo"));
    };
    let Some(number) = number else {
        // i64 를 넘는 수 — TS 는 쿼리 오류. TS 에 맡긴다.
        return Ok(None);
    };
    let trail: Vec<String> = sqlx::query_scalar(TRAIL_SQL)
        .bind(&scope)
        .bind(&lease_id)
        .bind(number)
        .bind(g("headSha"))
        .fetch_all(pool)
        .await?;
    if trail.iter().any(|a| a != "repo.merge.checked") {
        return Ok(Some("already_reported"));
    }
    if trail.is_empty() {
        return Ok(Some("not_checked"));
    }
    Ok(None)
}

pub async fn results_route(
    State(st): State<Arc<ResultsState>>,
    RequireAccount(me, auth): RequireAccount,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let (bytes, parsed) = match super::ask::read_bytes(&parts.headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    if !results_shape_ok(parsed.as_ref()) {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD_RESULT);
    }
    if let (Some(post), Some(op), Some(body)) = (
        st.post.as_ref(),
        auth.operator.as_ref().map(|o| o.id.as_str()),
        parsed.as_ref(),
    ) && rust_reportable(body)
    {
        match report_failed(post, st.watch.as_ref(), &me.id, op, body).await {
            Ok(Report::Refused(code)) => {
                let status = match code {
                    "bad_repo" => StatusCode::BAD_REQUEST,
                    "lease_invalid" => StatusCode::FORBIDDEN,
                    _ => StatusCode::CONFLICT,
                };
                return json_err(status, code, &format!("merge result not recorded: {code}"));
            }
            Ok(Report::Posted(id, denial)) => {
                use axum::response::IntoResponse;
                let mut out = json!({ "messageId": id });
                if let Some(d) = denial {
                    out["denialId"] = json!(d);
                }
                return (
                    StatusCode::CREATED,
                    [(
                        axum::http::header::CONTENT_TYPE,
                        "application/json; charset=utf-8",
                    )],
                    out.to_string(),
                )
                    .into_response();
            }
            Ok(Report::ToTs) => {}
            Err(e) => return crate::directory::internal(e),
        }
    }
    if let (Some(pool), Some(op), Some(body)) = (
        st.read.as_ref(),
        auth.operator.as_ref().map(|o| o.id.as_str()),
        parsed.as_ref(),
    ) {
        match results_refusal(pool, &me.id, op, body).await {
            Ok(Some(code)) => {
                let status = match code {
                    "bad_repo" => StatusCode::BAD_REQUEST,
                    "lease_invalid" => StatusCode::FORBIDDEN,
                    _ => StatusCode::CONFLICT,
                };
                return json_err(status, code, &format!("merge result not recorded: {code}"));
            }
            Ok(None) => {}
            Err(e) => return crate::directory::internal(e),
        }
    }
    super::msg_post::to_ts(peer, parts, bytes).await
}

/// `merge-checks` 의 이른 거절(`lease_invalid`·`bad_repo`)을 Rust 가 답할 때 쓰기 풀에 있어야 하는 권한 — 임대 정본 문장
/// (`grant_read_lease`)이 읽는 표와 `repo.merge.denied` 감사 쓰기. 하나라도 없으면 모양이 맞는 요청은 전부 TS 로 넘긴다.
pub const MERGE_CHECKS_DENY_PRIVILEGES: &[(&str, &str)] = &[
    ("secret_turn_lease", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("agent_invoker", "SELECT"),
    ("audit_log", "INSERT"),
];

pub struct ChecksState {
    /// 이른 거절 경로 — 쓰기 풀에 [`MERGE_CHECKS_DENY_PRIVILEGES`] 가 다 있을 때만.
    pub deny: Option<sqlx::PgPool>,
    /// 흔한 허락 길 — 쓰기 풀에 [`MERGE_CHECKS_ALLOW_PRIVILEGES`] 까지 다 있을 때만.
    pub allow: Option<sqlx::PgPool>,
    /// `not_granted` 거절(카드용 `merge_denial`) — [`MERGE_CHECKS_CARD_PRIVILEGES`] 까지 다 있을 때만.
    pub card: Option<sqlx::PgPool>,
    /// 1회 승인 소모(TS `merge_approval` update + 시스템 줄) — 글 경로와 [`MERGE_CHECKS_APPROVAL_PRIVILEGES`] 까지 다 있을 때만.
    pub approve: Option<super::msg_post::PostState>,
    /// 15a: 임대에 위임장이 있어도 그림자(`findLine`)를 Rust 가 돈다 — 쓰기 풀에
    /// [`super::mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES`] 가 다 있을 때만.
    pub mandate: bool,
    /// S5.5 a: 위임 스위치가 켜졌을 때(`consumeLine`·`no_mandate_line`)도 Rust 가 답한다 — `mandate`·`card` 에 더해
    /// [`super::mandate_line_match::MERGE_CHECKS_ENFORCE_PRIVILEGES`] 까지 다 있을 때만.
    pub enforce: bool,
}

/// 1회 승인을 Rust 가 소모할 때 더 있어야 하는 권한(TS `checkMergeByChain` 의 승인 갈래). 글 올리기 권한은 글 경로가 따로 본다.
pub const MERGE_CHECKS_APPROVAL_PRIVILEGES: &[(&str, &str)] = &[
    ("merge_approval.id", "SELECT"),
    ("merge_approval.agent_id", "SELECT"),
    ("merge_approval.scope", "SELECT"),
    ("merge_approval.pr_number", "SELECT"),
    ("merge_approval.head_sha", "SELECT"),
    ("merge_approval.channel_id", "SELECT"),
    ("merge_approval.thread_root_id", "SELECT"),
    ("merge_approval.used_at", "SELECT"),
    ("merge_approval.expires_at", "SELECT"),
    ("merge_approval.ci_override", "SELECT"),
    ("merge_approval.gh_user", "SELECT"),
    ("merge_approval.relax_checks", "SELECT"),
    ("merge_approval.approved_by", "SELECT"),
    ("merge_approval.approved_at", "SELECT"),
    ("merge_approval.used_at", "UPDATE"),
    ("merge_approval.used_lease_id", "UPDATE"),
    ("account", "SELECT"),
    ("audit_log", "INSERT"),
];

/// TS 의 승인 고르기(같은 조건·같은 순서). 소모는 글 tx 안의 [`APPROVAL_CONSUME_SQL`] 이 `used_at is null` 로 한 번만 한다.
const APPROVAL_PEEK_SQL: &str = "select id::text, gh_user, relax_checks, ci_override, approved_by::text, \
       to_char(approved_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') \
     from merge_approval \
     where agent_id = $1::uuid and scope = $2 and pr_number = $3 and head_sha = $4 \
       and channel_id = $5::uuid and thread_root_id = $6::uuid and used_at is null and expires_at > $7::timestamptz \
       and (not ci_override or $8::boolean) \
     order by approved_at desc limit 1";

const APPROVAL_CONSUME_SQL: &str = "update merge_approval set used_at = $2::timestamptz, used_lease_id = $3::uuid \
      where id = $1::uuid and used_at is null and expires_at > $2::timestamptz returning id::text";

/// 글 tx 안에서 승인을 소모한다. 이미 쓰였으면(경합) 거절해 글을 되돌리고 부른 쪽이 TS 로 넘긴다.
#[derive(Debug)]
struct ConsumeApproval {
    id: String,
    now: String,
    lease_id: String,
}

impl super::msg_post::BeforeCommit for ConsumeApproval {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        _message_id: &'a str,
        _notified: &'a std::collections::HashSet<String>,
    ) -> super::msg_post::BeforeCommitFuture<'a> {
        Box::pin(async move {
            let got: Option<String> = sqlx::query_scalar(APPROVAL_CONSUME_SQL)
                .bind(&self.id)
                .bind(&self.now)
                .bind(&self.lease_id)
                .fetch_optional(&mut **tx)
                .await?;
            Ok(got.is_none().then(|| super::msg_post::Rejection {
                status: 409,
                code: "approval_taken".into(),
                message: "approval already used".into(),
            }))
        })
    }
}

/// TS 의 승인 소모 줄 본문과 `meta`(번역 표지 포함).
#[allow(clippy::too_many_arguments)]
pub fn approval_line(
    repo: &str,
    number: i64,
    head_sha: &str,
    id: &str,
    gh_user: Option<&str>,
    relax: bool,
    ci_override: bool,
    approved_by: &str,
    approver: Option<&str>,
) -> (String, Value) {
    let head: String = head_sha.chars().take(9).collect();
    let gh_shown = gh_user.unwrap_or("(실행 기기가 고름)");
    let body = if ci_override {
        format!(
            "🔓 {repo}#{number} CI 실패 무시 승인으로 머지 시도{} · head {head} · gh {gh_shown}",
            approver.map_or(String::new(), |a| format!(" · 승인: {a}"))
        )
    } else {
        format!(
            "🔓 {repo}#{number} 1회 승인으로 머지 시도 · head {head} · gh {gh_shown}{}",
            if relax {
                " · CI 판정은 GitHub 에 맡김"
            } else {
                ""
            }
        )
    };
    let clip = |s: &str| super::api_results::js_slice(s, 200);
    let mut meta = json!({ "mergeApproval": {
        "id": id, "repo": repo, "number": number, "headSha": head_sha, "ghUser": gh_user,
        "relaxChecks": relax, "ciOverride": ci_override, "approvedBy": approved_by } });
    let mut args = json!({ "repo": clip(repo), "number": number, "head": clip(&head) });
    let key = if ci_override {
        if approver.is_none() {
            return (body, meta);
        }
        args["approverId"] = json!(clip(approved_by));
        if gh_user.is_some() {
            "system.merge.approvalUsedCiOverride"
        } else {
            "system.merge.approvalUsedCiOverrideOperatorPick"
        }
    } else {
        match (relax, gh_user.is_some()) {
            (true, true) => "system.merge.approvalUsedRelaxed",
            (true, false) => "system.merge.approvalUsedRelaxedOperatorPick",
            (false, true) => "system.merge.approvalUsed",
            (false, false) => "system.merge.approvalUsedOperatorPick",
        }
    };
    if let Some(u) = gh_user {
        args["ghUser"] = json!(clip(u));
    }
    meta["i18n"] = json!({ "key": key, "args": args });
    (body, meta)
}

type ApprovalRow = (String, Option<String>, bool, bool, String, Option<String>);

/// TS 승인 갈래 — 고른 승인을 글 tx 안에서 소모하고 `repo.merge.checked` 감사·그림자를 남긴다. `None` 이면 TS 몫(아무것도 안 썼다).
#[allow(clippy::too_many_arguments)]
async fn approval_allow(
    st: &super::msg_post::PostState,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    scope: &str,
    number: i64,
    channel: &str,
    root: &str,
    a: ApprovalRow,
    now: &str,
) -> sqlx::Result<Option<Response>> {
    use super::msg_post::{Origin, Outcome, PostBody, channel_is_dm, post_in_tx};
    let w = &st.write;
    let (id, gh_user, relax, ci_override, approved_by, approved_at) = a;
    let head_sha = o.get("headSha").and_then(Value::as_str).unwrap_or_default();
    let repo = &scope["repo:".len()..];
    let by_human = lease.cause_by_human();
    let approver: Option<String> = if ci_override {
        sqlx::query_scalar(HANDLE_SQL)
            .bind(&approved_by)
            .fetch_optional(w)
            .await?
    } else {
        None
    };
    let (body, meta) = approval_line(
        repo,
        number,
        head_sha,
        &id,
        gh_user.as_deref(),
        relax,
        ci_override,
        &approved_by,
        approver.as_deref(),
    );
    let audience = super::audience::audience_for(w, channel).await?.to_json();
    let is_dm = channel_is_dm(w, channel).await?;
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(root.to_owned()),
        also_in_channel: false,
    };
    let hook = ConsumeApproval {
        id: id.clone(),
        now: now.to_owned(),
        lease_id: lease.id.clone(),
    };
    let Value::Object(meta) = meta else {
        return Ok(None);
    };
    let origin = Origin {
        ui: None,
        meta,
        system: true,
        before_commit: Some(&hook),
        ..Origin::default()
    };
    match post_in_tx(
        st, channel, agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?
    {
        Outcome::Posted { .. } => {}
        _ => return Ok(None),
    }
    let mut detail = json!({
        "number": number, "headSha": head_sha, "operatorId": operator, "leaseId": lease.id,
        "grantedBy": approved_by, "approvalId": id, "ghUser": gh_user,
    });
    if gh_user.is_none() {
        detail["ghUserChosenBy"] = json!("operator");
    }
    detail["relaxChecks"] = json!(relax);
    detail["ciOverride"] = json!(ci_override);
    detail["causeByHuman"] = json!(by_human);
    crate::write::record_audit(
        w,
        crate::write::AuditEntry {
            action: "repo.merge.checked",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope),
            ip: None,
            detail,
        },
    )
    .await;
    record_shadow(w, "allowed", agent, scope, o, lease, None, Some(&id)).await;
    Ok(Some(super::grant_reads::ok_no_store(&json!({
        "allowed": true,
        "repo": repo,
        "grantedBy": approved_by,
        "grantedAt": approved_at,
        "causeByHuman": by_human,
        "channelId": lease.channel_id,
        "threadRootId": lease.thread_root_id,
        "approval": { "id": id, "ghUser": gh_user, "relaxChecks": relax, "ciOverride": ci_override },
    }))))
}

/// `not_granted` 거절에 카드용 거절 기록(`merge_denial`)을 남길 때 더 있어야 하는 권한(TS `denyWithCard`·`obsoleteOtherHeads`).
pub const MERGE_CHECKS_CARD_PRIVILEGES: &[(&str, &str)] = &[
    ("merge_denial.id", "SELECT"),
    ("merge_denial.agent_id", "SELECT"),
    ("merge_denial.scope", "SELECT"),
    ("merge_denial.channel_id", "SELECT"),
    ("merge_denial.thread_root_id", "SELECT"),
    ("merge_denial.pr_number", "SELECT"),
    ("merge_denial.head_sha", "SELECT"),
    ("merge_denial.used_at", "SELECT"),
    ("merge_denial.obsoleted_at", "SELECT"),
    ("merge_denial.expires_at", "SELECT"),
    ("merge_denial.reason", "SELECT"),
    ("merge_denial.created_at", "SELECT"),
    ("merge_denial.lease_id", "UPDATE"),
    ("merge_denial.reason", "UPDATE"),
    ("merge_denial.obsoleted_at", "UPDATE"),
    ("merge_denial.agent_id", "INSERT"),
    ("merge_denial.scope", "INSERT"),
    ("merge_denial.pr_number", "INSERT"),
    ("merge_denial.head_sha", "INSERT"),
    ("merge_denial.channel_id", "INSERT"),
    ("merge_denial.thread_root_id", "INSERT"),
    ("merge_denial.lease_id", "INSERT"),
    ("merge_denial.expires_at", "INSERT"),
    ("merge_denial.reason", "INSERT"),
    // `cause_not_human`·사슬(TS `causeChainRoot`)의 위임 후속 깨움 확인.
    ("inbox.account_id", "SELECT"),
    ("inbox.message_id", "SELECT"),
    ("inbox.reason", "SELECT"),
];

/// TS `denyWithCard` 의 다시 쓰기(같은 head 의 안 쓴 카드 거절 기록 — 임대·사유만 지금 것으로).
const CARD_REUSE_SQL: &str = "update merge_denial set lease_id = $7::uuid, reason = $9 \
      where id = (select id from merge_denial \
                   where agent_id = $1::uuid and scope = $2 and channel_id = $3::uuid and thread_root_id = $4::uuid and pr_number = $5::bigint and head_sha = $6 \
                     and used_at is null and obsoleted_at is null and expires_at > $8::timestamptz \
                     and reason in ('not_granted', 'cause_not_human', 'no_mandate_line') \
                   order by created_at desc limit 1) \
      returning id::text";

/// TS `obsoleteOtherHeads`(ci = false).
const CARD_OBSOLETE_SQL: &str = "update merge_denial set obsoleted_at = $7::timestamptz \
      where agent_id = $1::uuid and scope = $2 and channel_id = $3::uuid and thread_root_id = $4::uuid and pr_number = $5::bigint and head_sha <> $6 \
        and used_at is null and obsoleted_at is null \
        and (reason = 'ci_not_green') = false";

const CARD_INSERT_SQL: &str = "insert into merge_denial (agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason) \
     values ($1::uuid, $2, $3::bigint, $4, $5::uuid, $6::uuid, $7::uuid, $8::timestamptz + interval '24 hours', $9) returning id::text";

/// TS `denyWithCard` 의 기록 부분(감사는 부른 쪽이 먼저 적는다). 하루 상한이 없으므로 언제나 기록 id 를 돌려준다.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn record_card_denial(
    w: &sqlx::PgPool,
    agent: &str,
    scope: &str,
    channel: &str,
    thread_root: &str,
    lease_id: &str,
    number: i64,
    head_sha: &str,
    code: &str,
    now: &str,
) -> sqlx::Result<String> {
    let reused: Option<String> = sqlx::query_scalar(CARD_REUSE_SQL)
        .bind(agent)
        .bind(scope)
        .bind(channel)
        .bind(thread_root)
        .bind(number)
        .bind(head_sha)
        .bind(lease_id)
        .bind(now)
        .bind(code)
        .fetch_optional(w)
        .await?;
    if let Some(id) = reused {
        return Ok(id);
    }
    sqlx::query(CARD_OBSOLETE_SQL)
        .bind(agent)
        .bind(scope)
        .bind(channel)
        .bind(thread_root)
        .bind(number)
        .bind(head_sha)
        .bind(now)
        .execute(w)
        .await?;
    let id: String = sqlx::query_scalar(CARD_INSERT_SQL)
        .bind(agent)
        .bind(scope)
        .bind(number)
        .bind(head_sha)
        .bind(channel)
        .bind(thread_root)
        .bind(lease_id)
        .bind(now)
        .bind(code)
        .fetch_one(w)
        .await?;
    Ok(id)
}

/// TS 라우트의 거절 응답 — `denialId` 는 있을 때만.
pub fn denial_body(code: &str, denial_id: Option<&str>) -> Value {
    let mut e = json!({ "code": code, "message": format!("merge not allowed: {code}") });
    if let Some(id) = denial_id {
        e["denialId"] = json!(id);
    }
    json!({ "error": e })
}

/// 흔한 허락 길(사슬 판정·위임 없음·1회 승인 없음·grant 있음·사람 턴 또는 `allow_agent_cause`)에 더 있어야 하는 권한.
pub const MERGE_CHECKS_ALLOW_PRIVILEGES: &[(&str, &str)] =
    &[("account_grant", "SELECT"), ("merge_approval", "SELECT")];

/// 1회 승인이 있는지만 본다(TS 는 같은 조건으로 소모한다). 있으면 승인 갈래(글 경로가 있으면 Rust, 없으면 TS).
const APPROVAL_EXISTS_SQL: &str = "select exists (select 1 from merge_approval \
     where agent_id = $1::uuid and scope = $2 and pr_number = $3 and head_sha = $4 \
       and channel_id = $5::uuid and thread_root_id = $6::uuid and used_at is null and expires_at > $7::timestamptz \
       and (not ci_override or $8::boolean))";

/// TS `shadowOrigin` 의 문장.
const SHADOW_ORIGIN_SQL: &str = "select m.kind, m.meta ? 'automation', a.kind, \
            m.mandate_id is not null, \
            exists (select 1 from message r where r.id = coalesce($2::uuid, m.thread_root_id, m.id) and r.mandate_id is not null) \
       from (select 1) one \
       left join message m on m.id = $1::uuid \
       left join account a on a.id = m.author_id";

/// TS `shadowOrigin` 의 `causeKind` 고르기.
pub fn shadow_cause_kind(
    msg_kind: Option<&str>,
    automation: Option<bool>,
    author_kind: Option<&str>,
) -> &'static str {
    match msg_kind {
        None | Some("") => "unknown",
        Some("wake") => "wake",
        Some("system") => "system",
        _ if automation == Some(true) => "automation",
        _ => match author_kind {
            Some("human") => "human",
            Some("agent") => "agent",
            _ => "unknown",
        },
    }
}

/// 사슬 판정이 grant 로 통과할 때 TS 가 남기는 `repo.merge.checked` detail(사슬 없이).
pub fn checked_detail(
    o: &Value,
    operator: &str,
    lease: &super::lease_read::LeaseRow,
    granted_by: &str,
    grant_scope: &str,
) -> Value {
    let by_human = lease.cause_by_human();
    json!({
        "number": o.get("number").cloned().unwrap_or(Value::Null),
        "headSha": o.get("headSha").cloned().unwrap_or(Value::Null),
        "operatorId": operator,
        "leaseId": lease.id,
        "grantedBy": granted_by,
        "grantScope": grant_scope,
        "causeByHuman": by_human,
        "viaAskAnswer": by_human && lease.cause_kind.as_deref() != Some("human"),
    })
}

/// 위임 스위치가 꺼졌고 임대에 위임장이 없을 때 TS `shadowMandate` 의 `mandate.shadow` detail(`findLine` 은 위임장 없이 null).
pub fn shadow_detail_no_mandate(
    chain_verdict: &str,
    agent: &str,
    scope: &str,
    lease_id: &str,
    origin: (&str, bool, bool),
) -> Value {
    shadow_detail(chain_verdict, None, None, agent, scope, lease_id, origin)
}

/// 위임 스위치가 꺼졌을 때 TS `shadowMandate` 의 `mandate.shadow` detail — `line` 은 `findLine` 의 결과.
pub fn shadow_detail(
    chain_verdict: &str,
    mandate_id: Option<&str>,
    line: Option<&super::mandate_line_match::FoundLine>,
    agent: &str,
    scope: &str,
    lease_id: &str,
    origin: (&str, bool, bool),
) -> Value {
    json!({
        "enforced": "chain",
        "chainVerdict": chain_verdict,
        "mandateVerdict": if line.is_some() { "allowed" } else { "denied" },
        "mandateId": mandate_id,
        "agentId": agent,
        "repo": scope,
        "leaseId": lease_id,
        "lineId": line.map(|l| l.id.as_str()),
        "lineVia": line.map(|l| l.via.as_str()),
        "causeKind": origin.0,
        "rootHasKey": origin.1,
        "causeHasKey": origin.2,
    })
}

/// 위임 스위치가 켜졌을 때 TS `shadowMandate` 의 `mandate.shadow` detail — `verdict` 는 나간 판정(`allowed` 또는 거절 코드),
/// `line` 은 판정이 쓴 줄(허락일 때만), `via_approval` 은 1회 승인으로 허락했을 때 그 id.
#[allow(clippy::too_many_arguments)]
pub fn shadow_detail_enforced(
    verdict: &str,
    via_approval: Option<&str>,
    mandate_id: Option<&str>,
    line: Option<&super::mandate_line_match::FoundLine>,
    agent: &str,
    scope: &str,
    lease_id: &str,
    origin: (&str, bool, bool),
) -> Value {
    let mut d = json!({
        "enforced": "mandate",
        "chainVerdict": Value::Null,
        "mandateVerdict": verdict,
    });
    if verdict == "allowed"
        && let Some(id) = via_approval
    {
        d["viaApproval"] = json!(id);
    }
    let rest = json!({
        "mandateId": mandate_id,
        "agentId": agent,
        "repo": scope,
        "leaseId": lease_id,
        "lineId": line.map(|l| l.id.as_str()),
        "lineVia": line.map(|l| l.via.as_str()),
        "causeKind": origin.0,
        "rootHasKey": origin.1,
        "causeHasKey": origin.2,
    });
    if let (Some(d), Some(r)) = (d.as_object_mut(), rest.as_object()) {
        d.extend(r.clone());
    }
    d
}

/// 어느 쪽(Rust/TS)이 이 임대의 판정을 답하나. 스위치가 켜졌으면 `enforce_ok`(위임·카드·소모 권한), 꺼졌으면 위임장이 있을 때만 `mandate_ok`.
/// 운영은 언제나 `Some(true)` 다(옛 스위치 `HARKROOM_MANDATE_ENFORCE` 는 걷었다). `None`·`Some(false)` 는 시험이 옛 갈래를 볼 때만 준다.
pub fn rust_answers(
    enforced: Option<bool>,
    has_mandate: bool,
    mandate_ok: bool,
    enforce_ok: bool,
) -> bool {
    match enforced {
        None => false,
        Some(true) => enforce_ok,
        Some(false) => !has_mandate || mandate_ok,
    }
}

/// TS `checkByMandate` 의 `repo.merge.checked` detail.
pub fn mandate_checked_detail(
    o: &Value,
    operator: &str,
    lease: &super::lease_read::LeaseRow,
    line: &super::mandate_line_match::ConsumedLine,
) -> Value {
    json!({
        "number": o.get("number").cloned().unwrap_or(Value::Null),
        "headSha": o.get("headSha").cloned().unwrap_or(Value::Null),
        "operatorId": operator,
        "leaseId": lease.id,
        "grantedBy": line.granted_by,
        "mandateId": lease.mandate_id,
        "lineId": line.id,
        "lineVia": line.via,
        "ghUser": line.gh_user(),
        "ciOverride": line.ci_override(),
        "causeByHuman": lease.cause_by_human(),
    })
}

/// TS 라우트가 `checkByMandate` 허락을 내보내는 몸.
pub fn mandate_allow_body(
    scope: &str,
    lease: &super::lease_read::LeaseRow,
    line: &super::mandate_line_match::ConsumedLine,
) -> Value {
    json!({
        "allowed": true,
        "repo": &scope["repo:".len().min(scope.len())..],
        "grantedBy": line.granted_by,
        "grantedAt": line.created_at,
        "causeByHuman": lease.cause_by_human(),
        "channelId": lease.channel_id,
        "threadRootId": lease.thread_root_id,
        "mandateLine": {
            "id": line.id,
            "via": line.via,
            "ghUser": line.gh_user(),
            "ciOverride": line.ci_override(),
        },
    })
}

fn now_ms_of(now: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(now)
        .map(|d| d.timestamp_millis())
        .unwrap_or_else(|_| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64)
        })
}

fn merge_action(o: &Value) -> super::mandate_line_match::MergeAction<'_> {
    super::mandate_line_match::MergeAction {
        repo: o.get("repo").and_then(Value::as_str).unwrap_or_default(),
        pr: o.get("number").and_then(Value::as_i64),
        head: o.get("headSha").and_then(Value::as_str),
        gh_user: o.get("ghUser").and_then(Value::as_str),
        ci_override: false,
    }
}

/// TS `checkByMandate`(위임 스위치 켜짐, 1회 승인 없음) — `consumeLine` 으로 줄을 쓰고, 없으면 `no_mandate_line` 카드.
#[allow(clippy::too_many_arguments)]
async fn check_by_mandate(
    pool: &sqlx::PgPool,
    post: Option<&super::msg_post::PostState>,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    scope: &str,
    number: i64,
    channel: &str,
    root: &str,
    now: &str,
) -> sqlx::Result<Response> {
    if super::merge_work_judge::on() {
        return check_by_work(
            pool, post, agent, operator, o, lease, scope, number, channel, root, now,
        )
        .await;
    }
    // G1 `on` — 임대에 위임장이 없을 때만 스레드 위임장으로 채운다(관문은 `resolve_for_merge`). 읽기가 실패하면 지금 길로 닫는다.
    // 까닭(`ledger_why`)은 감사 detail 의 `ledgerWhy` 로 남긴다 — 판정 갈래가 켜졌을 때만 있고, 읽기 실패는 `error` 다.
    let (ledger, ledger_why) = if super::ledger_mandate::judge_enabled() {
        match super::ledger_mandate::resolve_for_merge(
            pool,
            &lease.id,
            agent,
            lease.thread_root_id.as_deref(),
            lease.cause_message_id.as_deref(),
            lease.mandate_id.as_deref(),
        )
        .await
        {
            Ok((m, why)) => (m, Some(why)),
            Err(_) => (None, Some("error")),
        }
    } else {
        (None, None)
    };
    let line = super::mandate_line_match::consume_line(
        pool,
        ledger.as_deref().or(lease.mandate_id.as_deref()),
        agent,
        &lease.id,
        &merge_action(o),
        now_ms_of(now),
    )
    .await?;
    let Some(line) = line else {
        return not_granted_code(
            pool,
            post,
            agent,
            operator,
            o,
            lease,
            scope,
            number,
            channel,
            root,
            now,
            "no_mandate_line",
            ledger_why.map(|why| ("ledgerWhy", json!(why))),
        )
        .await;
    };
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.checked",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope),
            ip: None,
            detail: {
                let mut d = mandate_checked_detail(o, operator, lease, &line);
                if let Some(m) = &ledger {
                    d["mandateId"] = json!(m);
                    d["viaLedger"] = json!(true);
                }
                if let Some(why) = ledger_why {
                    d["ledgerWhy"] = json!(why);
                }
                d
            },
        },
    )
    .await;
    let found = super::mandate_line_match::FoundLine {
        id: line.id.clone(),
        via: line.via.clone(),
    };
    record_shadow(pool, "allowed", agent, scope, o, lease, Some(&found), None).await;
    Ok(super::grant_reads::ok_no_store(&mandate_allow_body(
        scope, lease, &line,
    )))
}

/// 일로 본 판정([`super::merge_work_judge`]) — 닫히면 그대로 `no_mandate_line` 이고 다른 판정으로 이어 보지 않는다.
#[allow(clippy::too_many_arguments)]
async fn check_by_work(
    pool: &sqlx::PgPool,
    post: Option<&super::msg_post::PostState>,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    scope: &str,
    number: i64,
    channel: &str,
    root: &str,
    now: &str,
) -> sqlx::Result<Response> {
    let cause = lease.cause_message_id.as_deref();
    let judged = super::merge_work_judge::judge(
        pool,
        agent,
        &lease.id,
        cause,
        &merge_action(o),
        now_ms_of(now),
    )
    .await;
    let mut work = judged.audit(cause);
    let Some(line) = judged.line else {
        // 맞는 줄이 없어서만 닫혔으면 시킨 일의 머지인지 이어서 본다(기본 꺼짐). 다른 까닭으로 닫힌 것은 열지 않는다.
        if judged.closed == Some(super::auth_work_shadow::Closed::NoLine.code())
            && let Some(owners) = super::merge_asked_judge::owners()
        {
            let s = |k: &str| o.get(k).and_then(Value::as_str);
            let b = |k: &str| o.get(k).and_then(Value::as_bool);
            let ask = super::merge_asked_judge::Ask {
                agent,
                lease: &lease.id,
                action: &merge_action(o),
                head_ref: s("headRef"),
                cross_repo: b("crossRepo"),
                private: b("private"),
                base_ref: s("baseRef"),
            };
            let asked = super::merge_asked_judge::judge(
                pool,
                &ask,
                owners,
                &super::review_verdict::Gates::from_env(),
                now_ms_of(now),
            )
            .await;
            work["asked"] = asked.audit();
            if asked.allowed() {
                return allow_asked(pool, agent, operator, o, lease, scope, &asked, work).await;
            }
        }
        return not_granted_code(
            pool,
            post,
            agent,
            operator,
            o,
            lease,
            scope,
            number,
            channel,
            root,
            now,
            "no_mandate_line",
            Some(("work", work)),
        )
        .await;
    };
    let mut detail = mandate_checked_detail(o, operator, lease, &line);
    detail["mandateId"] = json!(judged.seen.mandate);
    detail["work"] = work;
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.checked",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope),
            ip: None,
            detail,
        },
    )
    .await;
    let found = super::mandate_line_match::FoundLine {
        id: line.id.clone(),
        via: line.via.clone(),
    };
    record_shadow(pool, "allowed", agent, scope, o, lease, Some(&found), None).await;
    Ok(super::grant_reads::ok_no_store(&mandate_allow_body(
        scope, lease, &line,
    )))
}

/// 시킨 일로 본 허락([`super::merge_asked_judge`]) — 쓴 줄이 없으니 줄 칸은 비우고, 준 사람은 일을 시킨 사람이다.
#[allow(clippy::too_many_arguments)]
async fn allow_asked(
    pool: &sqlx::PgPool,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    scope: &str,
    asked: &super::merge_asked_judge::Asked,
    work: Value,
) -> sqlx::Result<Response> {
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.checked",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope),
            ip: None,
            detail: json!({
                "number": o.get("number").cloned().unwrap_or(Value::Null),
                "headSha": o.get("headSha").cloned().unwrap_or(Value::Null),
                "operatorId": operator,
                "leaseId": lease.id,
                "grantedBy": asked.requester,
                "mandateId": asked.mandate,
                "viaAsked": asked.via,
                "ghUser": o.get("ghUser").cloned().unwrap_or(Value::Null),
                "ciOverride": false,
                "causeByHuman": lease.cause_by_human(),
                "work": work,
            }),
        },
    )
    .await;
    record_shadow(pool, "allowed", agent, scope, o, lease, None, None).await;
    Ok(super::grant_reads::ok_no_store(&json!({
        "allowed": true,
        "repo": &scope["repo:".len().min(scope.len())..],
        "grantedBy": asked.requester,
        "causeByHuman": lease.cause_by_human(),
        "channelId": lease.channel_id,
        "threadRootId": lease.thread_root_id,
        "viaAsked": asked.via,
    })))
}

/// TS `shadowMandate` — 스위치가 꺼졌으면 임대의 위임장으로 `findLine` 을 돌리고, 켜졌으면 판정이 쓴 줄(`line`)을 그대로 적는다.
/// TS 는 그림자 전체를 try/catch 로 감싸므로 `findLine` 이 실패하면 감사 없이 지나간다. 판정은 바꾸지 않는다.
#[allow(clippy::too_many_arguments)]
async fn record_shadow(
    pool: &sqlx::PgPool,
    chain_verdict: &str,
    agent: &str,
    scope: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    used_line: Option<&super::mandate_line_match::FoundLine>,
    via_approval: Option<&str>,
) {
    // G1 그림자 — 뿌리 작업의 위임장으로 찾은 결과와 나란히 대조만 한다(요청 밖, 판정은 그대로).
    super::ledger_mandate::merge_shadow(|| {
        let a = merge_action(o);
        super::ledger_mandate::MergeFacts {
            agent: agent.to_string(),
            channel: lease.channel_id.clone(),
            thread: lease.thread_root_id.clone(),
            lease: lease.id.clone(),
            cause: lease.cause_message_id.clone(),
            lease_mandate: lease.mandate_id.clone(),
            allowed: chain_verdict == "allowed",
            used_line: used_line.is_some(),
            repo: a.repo.to_string(),
            pr: a.pr,
            head: a.head.map(str::to_string),
            gh_user: a.gh_user.map(str::to_string),
        }
    });
    // 일에 묶은 위임장으로 본 판정과도 견준다 — 같은 꼴(요청 밖, 읽기만, 판정은 그대로).
    let facts = || {
        let a = merge_action(o);
        super::auth_work_shadow::MergeFacts {
            agent: agent.to_string(),
            channel: lease.channel_id.clone(),
            thread: lease.thread_root_id.clone(),
            lease: lease.id.clone(),
            verdict: chain_verdict.to_string(),
            approval: via_approval.is_some(),
            used_line: used_line.map(|l| l.id.clone()),
            repo: a.repo.to_string(),
            pr: a.pr,
            head: a.head.map(str::to_string),
            gh_user: a.gh_user.map(str::to_string),
        }
    };
    super::auth_work_shadow::merge_shadow(facts);
    // 머지를 「시킨 일」로 본 판정과도 견준다 — 같은 꼴(요청 밖, 읽기만, 판정은 그대로).
    super::merge_asked_shadow::note(|| super::merge_asked_shadow::AskedFacts {
        merge: facts(),
        cause: lease.cause_message_id.clone(),
        head_ref: o.get("headRef").and_then(Value::as_str).map(str::to_string),
        cross_repo: o.get("crossRepo").and_then(Value::as_bool),
    });
    // 위임장 강제는 언제나 켬(옛 스위치 `HARKROOM_MANDATE_ENFORCE` 는 걷었다) — 강제 판정의 그림자 기록만 남긴다.
    let origin = shadow_origin(pool, lease)
        .await
        .unwrap_or(("unknown", false, false));
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "mandate.shadow",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope),
            ip: None,
            detail: shadow_detail_enforced(
                chain_verdict,
                via_approval,
                lease.mandate_id.as_deref(),
                used_line,
                agent,
                scope,
                &lease.id,
                origin,
            ),
        },
    )
    .await;
}

async fn shadow_origin(
    pool: &sqlx::PgPool,
    l: &super::lease_read::LeaseRow,
) -> sqlx::Result<(&'static str, bool, bool)> {
    type Row = (
        Option<String>,
        Option<bool>,
        Option<String>,
        Option<bool>,
        Option<bool>,
    );
    let r: Option<Row> = sqlx::query_as(SHADOW_ORIGIN_SQL)
        .bind(l.cause_message_id.as_deref())
        .bind(l.thread_root_id.as_deref())
        .fetch_optional(pool)
        .await?;
    Ok(match r {
        Some((mk, auto, ak, cause_key, root_key)) => (
            shadow_cause_kind(mk.as_deref(), auto, ak.as_deref()),
            root_key == Some(true),
            cause_key == Some(true),
        ),
        None => ("unknown", false, false),
    })
}

/// TS `deciders.ts::mayDecideSql` 을 그대로 편다(`channelVisibleSql` 포함).
pub fn may_decide_sql(agent: &str, actor: &str, channel: &str) -> String {
    format!(
        "exists ( \
    select 1 from agent_config dc join account da on da.id = dc.account_id join account dp on dp.id = {actor} \
     where dc.account_id = {agent} and dp.kind = 'human' and dp.disabled_at is null and dp.deleted_at is null \
       and (dc.owner_account_id = dp.id \
         or (dc.user_decide and da.disabled_at is null and da.deleted_at is null and dp.role <> 'guest' \
             and exists (select 1 from channel dch where dch.id = {channel} and ((dch.kind = 'standard' and dch.visibility = 'public') \
     or exists (select 1 from channel_member cm_vis \
                 where cm_vis.channel_id = dch.id and cm_vis.account_id = {actor}))) \
             and (dc.invoke_scope = 'community' \
               or (dc.invoke_scope = 'list' and exists (select 1 from agent_invoker di where di.agent_id = dc.account_id and di.account_id = dp.id)) \
               or (dc.invoke_scope = 'channel' and exists (select 1 from channel_member dm join channel dmc on dmc.id = dm.channel_id \
                     where dm.channel_id = {channel} and dm.account_id = dp.id and dmc.kind <> 'dm'))))))"
    )
}

/// TS `CAUSE_CHAIN_MAX_HOPS`.
pub const CAUSE_CHAIN_MAX_HOPS: i32 = 8;
/// TS `CAUSE_CHAIN_ROOT_MAX_AGE_MS`(7일).
pub const CAUSE_CHAIN_ROOT_MAX_AGE_MS: i64 = 7 * 86_400_000;

pub const CHAIN_FOLLOWUP_SQL: &str = "select 1 from inbox where account_id = $1::uuid and message_id = $2::uuid and reason = 'delegation_followup' limit 1";

/// [`CHAIN_FOLLOWUP_SQL`] 의 깨움 행 판(EC, [`super::wake_cause`]) — 표 이름이 다르고 닫힌(`canceled`) 깨움을 거른다.
pub fn chain_followup_wake_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| super::wake_cause::swap(CHAIN_FOLLOWUP_SQL, super::wake_cause::BARE_SWAPS))
}

/// 그 원인 글이 이 에이전트를 후속 보고로 깨웠나 — 깨움 행에서 읽는다.
pub async fn chain_followup(
    pool: &sqlx::PgPool,
    agent: &str,
    cause: Option<&str>,
) -> sqlx::Result<bool> {
    let hit: Option<i32> = sqlx::query_scalar(chain_followup_wake_sql())
        .bind(agent)
        .bind(cause)
        .fetch_optional(pool)
        .await?;
    Ok(hit.is_some())
}

/// TS `causeChainRoot` 의 재귀 문장($3 은 지금, 7일은 [`CAUSE_CHAIN_ROOT_MAX_AGE_MS`]).
pub fn cause_chain_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "with recursive \
       own as ( \
         select c.owner_account_id as id \
           from agent_config c join account o on o.id = c.owner_account_id \
          where c.account_id = $1::uuid and o.kind = 'human' and o.deleted_at is null and o.disabled_at is null \
       ), \
       walk (id, hop, path) as ( \
         select m.id, 0, array[m.id] from message m where m.id = $2::uuid \
         union all \
         select m.cause_message_id, w.hop + 1, w.path || m.cause_message_id \
           from walk w \
           join message m on m.id = w.id \
           join account a on a.id = m.author_id \
           join agent_config c on c.account_id = a.id \
          where w.hop < $4 \
            and m.cause_message_id is not null \
            and not (m.cause_message_id = any (w.path)) \
            and m.deleted_at is null \
            and a.kind = 'agent' \
            and c.owner_account_id = (select id from own) \
            and not (m.meta ? 'ask' and coalesce(m.meta->'ask'->>'answeredBy', '') <> '') \
       ) \
     select w.id::text, (select array_agg(x::text order by o) from unnest(w.path) with ordinality as u(x, o)) \
       from walk w \
       join message m on m.id = w.id \
       join account a on a.id = m.author_id \
      where m.deleted_at is null and m.created_at > $3::timestamptz - make_interval(secs => {}::double precision / 1000) \
        and ( \
          (a.kind = 'human' and m.kind = 'user' and not (m.meta ? 'automation') \
              and {}) \
          or (m.meta ? 'ask' and a.kind = 'agent' \
              and exists (select 1 from agent_config c2 where c2.account_id = a.id and c2.owner_account_id = (select id from own)) \
              and m.meta->'ask'->>'mirrorOf' is null and m.meta->'ask'->>'answeredVia' is null \
              and coalesce(m.meta->'ask'->>'answeredBy', '') <> '' \
              and {}) \
        ) \
      order by w.hop asc \
      limit 1",
            CAUSE_CHAIN_ROOT_MAX_AGE_MS,
            may_decide_sql("$1::uuid", "a.id", "m.channel_id"),
            may_decide_sql("$1::uuid", "nullif(m.meta->'ask'->>'answeredBy', '')::uuid", "m.channel_id"),
        )
    })
}

/// TS `causeChainRoot` — 뿌리 id 와 고리 id 목록, 없으면 `None`.
async fn cause_chain_root(
    pool: &sqlx::PgPool,
    agent: &str,
    cause: Option<&str>,
    now: &str,
) -> sqlx::Result<Option<(String, Vec<String>)>> {
    if chain_followup(pool, agent, cause).await? {
        return Ok(None);
    }
    let r: Option<(String, Vec<String>)> = sqlx::query_as(super::decide_stage::pick(
        agent,
        cause_chain_sql(),
        super::decide_stage::Use::Cause,
    ))
    .bind(agent)
    .bind(cause)
    .bind(now)
    .bind(CAUSE_CHAIN_MAX_HOPS)
    .fetch_optional(pool)
    .await?;
    Ok(r)
}

/// 흔한 허락 길. `None` 이면 아무것도 쓰지 않았다 — TS 로 넘긴다.
#[allow(clippy::too_many_arguments)]
async fn checks_allow(
    pool: &sqlx::PgPool,
    card: bool,
    mandate: bool,
    enforce: bool,
    approve: Option<&super::msg_post::PostState>,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    now: &str,
) -> sqlx::Result<Option<Response>> {
    let g = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
    // 위임장 강제는 언제나 켬(옛 스위치 `HARKROOM_MANDATE_ENFORCE` 는 걷었다).
    let switch = Some(true);
    let enforced = true;
    if !rust_answers(switch, lease.mandate_id.is_some(), mandate, enforce && card) {
        return Ok(None);
    }
    let (Some(scope), Some(number), Some(channel), Some(root)) = (
        super::merge_approval_peek::repo_scope(g("repo")),
        o.get("number").and_then(Value::as_i64),
        lease.channel_id.as_deref(),
        lease.thread_root_id.as_deref(),
    ) else {
        return Ok(None);
    };
    let by_human = lease.cause_by_human();
    let stage = super::decide_stage::gate(agent);
    let mut find = sqlx::query_scalar(super::decide_stage::approval_sql(
        stage,
        APPROVAL_EXISTS_SQL,
    ))
    .bind(agent)
    .bind(&scope)
    .bind(number)
    .bind(g("headSha"))
    .bind(channel)
    .bind(root)
    .bind(now)
    .bind(by_human);
    if stage == Gate::Open {
        find = find.bind(&lease.id);
    }
    let approval: bool = find.fetch_one(pool).await?;
    if approval {
        let Some(st) = approve else {
            return Ok(None);
        };
        let mut find = sqlx::query_as(super::decide_stage::approval_sql(stage, APPROVAL_PEEK_SQL))
            .bind(agent)
            .bind(&scope)
            .bind(number)
            .bind(g("headSha"))
            .bind(channel)
            .bind(root)
            .bind(now)
            .bind(by_human);
        if stage == Gate::Open {
            find = find.bind(&lease.id);
        }
        let row: Option<ApprovalRow> = find.fetch_optional(&st.write).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        return approval_allow(
            st, agent, operator, o, lease, &scope, number, channel, root, row, now,
        )
        .await;
    }
    if enforced {
        return check_by_mandate(
            pool, approve, agent, operator, o, lease, &scope, number, channel, root, now,
        )
        .await
        .map(Some);
    }
    static GRANT_SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let grant_sql: &'static str = GRANT_SQL.get_or_init(|| {
        format!(
            "select \"grantedBy\"::text, scope, \
             to_char(\"grantedAt\" at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \"allowAgentCause\" from ({}) g",
            super::channels::frag("repo_grant_for")
        )
    });
    let owner = scope["repo:".len()..]
        .split_once('/')
        .map_or("", |(o, _)| o);
    type GrantRow = (Option<String>, String, Option<String>, Option<bool>);
    let key = super::grant_key::gate(agent);
    let keyed = key == Gate::Open;
    let mut q = sqlx::query_as(super::grant_key::merge_read(agent, grant_sql, keyed))
        .bind(agent)
        .bind(vec![scope.clone(), format!("repo:{owner}/*")])
        .bind(&scope)
        .bind(channel)
        .bind("repo.merge");
    if keyed {
        q = q.bind(super::grant_key::merge_asker(pool, &lease.id, agent).await?);
    }
    let grant: Option<GrantRow> = if key == Gate::Waiting {
        None
    } else {
        q.fetch_optional(pool).await?
    };
    let no_grant = grant.is_none();
    let Some((Some(granted_by), grant_scope, granted_at, allow_agent)) = grant else {
        if card && no_grant {
            return not_granted(
                pool, approve, agent, operator, o, lease, &scope, number, channel, root, now,
            )
            .await
            .map(Some);
        }
        return Ok(None);
    };
    let mut chain: Option<(String, Vec<String>)> = None;
    if !by_human && allow_agent != Some(true) {
        // 사슬(`causeChainRoot`) — 카드 풀(merge_denial·inbox 읽기)이 없으면 TS 몫.
        if !card {
            return Ok(None);
        }
        chain = cause_chain_root(pool, agent, lease.cause_message_id.as_deref(), now).await?;
        if chain.is_none() {
            return not_granted_code(
                pool,
                approve,
                agent,
                operator,
                o,
                lease,
                &scope,
                number,
                channel,
                root,
                now,
                "cause_not_human",
                None,
            )
            .await
            .map(Some);
        }
    }
    let mut detail = checked_detail(o, operator, lease, &granted_by, &grant_scope);
    if let Some((root_id, path)) = &chain {
        detail["viaChain"] = json!({ "rootId": root_id, "path": path });
    }
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.checked",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(&scope),
            ip: None,
            detail,
        },
    )
    .await;
    // 그림자 — 실패해도 판정은 그대로 나간다(출처 조회가 실패하면 unknown).
    record_shadow(pool, "allowed", agent, &scope, o, lease, None, None).await;
    Ok(Some(super::grant_reads::ok_no_store(&json!({
        "allowed": true,
        "repo": &scope["repo:".len()..],
        "grantedBy": granted_by,
        "grantedAt": granted_at,
        "causeByHuman": by_human || chain.is_some(),
        "channelId": lease.channel_id,
        "threadRootId": lease.thread_root_id,
    }))))
}

/// 끝나거나 만료된 임대 + 맞는 저장소 — TS 는 `lease_invalid` 로 거절하고(감사 `leaseId` 는 null), 그림자는 임대의 위임장으로
/// `findLine` 을 돈다. 위임장이 없으면 `findLine` 은 null 이라 `mandateVerdict` 는 `denied`. 위임장이 있으면 부른 쪽이 TS 로 넘긴다.
async fn expired_denial(
    pool: &sqlx::PgPool,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
) -> sqlx::Result<Response> {
    let code = "lease_invalid";
    let repo = o.get("repo").and_then(Value::as_str).unwrap_or_default();
    let scope = super::merge_approval_peek::repo_scope(repo).unwrap_or_else(|| repo.to_string());
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.denied",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(&scope),
            ip: None,
            detail: denied_detail(code, o, operator, None),
        },
    )
    .await;
    // A1 측정 — 권한 거절 갈래. 기록만.
    super::measure::merge_denied(
        agent,
        code,
        lease.channel_id.as_deref(),
        lease.thread_root_id.as_deref(),
    );
    record_shadow(pool, code, agent, &scope, o, lease, None, None).await;
    let mut r = json_err(
        StatusCode::FORBIDDEN,
        code,
        &format!("merge not allowed: {code}"),
    );
    r.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(r)
}

/// TS `checkMergeByChain` 의 grant 없음 갈래 — `repo.merge.denied` 감사, 사람 턴이면 카드용 기록(`denialId`), 그리고 그림자.
/// 사람이 띄우지 않은 턴은 카드 없이 거절한다(C2).
#[allow(clippy::too_many_arguments)]
async fn not_granted(
    pool: &sqlx::PgPool,
    line: Option<&super::msg_post::PostState>,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    scope: &str,
    number: i64,
    channel: &str,
    root: &str,
    now: &str,
) -> sqlx::Result<Response> {
    not_granted_code(
        pool,
        line,
        agent,
        operator,
        o,
        lease,
        scope,
        number,
        channel,
        root,
        now,
        "not_granted",
        None,
    )
    .await
}

/// [`not_granted`] 과 `cause_not_human` 의 공통 몸통(TS `denyWithCard`/`deny`). `cause_not_human` 은 언제나 카드를 단다.
#[allow(clippy::too_many_arguments)]
async fn not_granted_code(
    pool: &sqlx::PgPool,
    line: Option<&super::msg_post::PostState>,
    agent: &str,
    operator: &str,
    o: &Value,
    lease: &super::lease_read::LeaseRow,
    scope: &str,
    number: i64,
    channel: &str,
    root: &str,
    now: &str,
    code: &'static str,
    why: Option<(&'static str, Value)>,
) -> sqlx::Result<Response> {
    let automation = why
        .as_ref()
        .is_some_and(|(k, v)| *k == "work" && needs_new_post(v));
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.denied",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope),
            ip: None,
            detail: {
                let mut d = denied_detail(code, o, operator, Some(&lease.id));
                // 판정이 닫힌 까닭 — `no_mandate_line` 에만 실린다(원장 관문은 `ledgerWhy`, 일로 본 판정은 `work`).
                if let Some((k, v)) = why {
                    d[k] = v;
                }
                d
            },
        },
    )
    .await;
    // `cause_not_human`·`no_mandate_line` 은 TS 가 언제나 `denyWithCard` 로 간다.
    let head = o.get("headSha").and_then(Value::as_str).unwrap_or_default();
    let denial_id = if code != "not_granted" || lease.cause_by_human() {
        Some(
            record_card_denial(
                pool, agent, scope, channel, root, &lease.id, number, head, code, now,
            )
            .await?,
        )
    } else {
        None
    };
    // A1 측정 — 권한 거절 갈래. 기록만.
    super::measure::merge_denied(agent, code, Some(channel), Some(root));
    record_shadow(pool, code, agent, scope, o, lease, None, None).await;
    // 판정 거절도 스레드에 ⛔ 줄로 보인다(소유자 결정 2026-12-04) — 카드를 세우든 못 세우든, 사람이 래퍼가 막혔다는 것을
    // 에이전트의 말이 아니라 서버 줄로 본다. 같은 스레드·PR·head·코드는 한 줄. 실패해도 거절 응답은 그대로.
    if let Some(st) = line {
        let repo = scope.strip_prefix("repo:").unwrap_or(scope);
        let _ = post_denied_line(
            st, agent, channel, root, repo, number, head, code, automation,
        )
        .await;
    }
    Ok((
        StatusCode::FORBIDDEN,
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            ),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        denial_body(code, denial_id.as_deref()).to_string(),
    )
        .into_response())
}

/// TS `checkMergeByChain` 의 첫 두 거절 중 **그림자 감사(`shadowMandate`)가 아무것도 남기지 않는** 갈래만 고른다.
/// - 임대가 없거나 에이전트·오퍼레이터가 다르다 → `lease_invalid`(그림자는 같은 조건에서 바로 돌아간다).
/// - 임대는 맞고 저장소 모양이 틀렸다 → 끝남·만료면 `lease_invalid`, 아니면 `bad_repo`(그림자는 `repoScope` 가 없으면 돌아간다).
///
/// `None` 이면 TS 몫이다: 끝나거나 만료된 임대 + 맞는 저장소(그림자가 `findLine` 을 돈다)와 그 뒤 모든 판정
/// (1회 승인 소모·위임 줄·사슬 판정·`merge_denial`·카드·`repo.merge.checked`).
pub fn early_denial(
    lease: Option<&super::lease_read::LeaseRow>,
    agent: &str,
    operator: &str,
    repo: &str,
) -> Option<&'static str> {
    let l = match lease {
        Some(l) if l.agent_id == agent && l.operator_id.as_deref() == Some(operator) => l,
        _ => return Some("lease_invalid"),
    };
    // 그림 버튼 누름으로 깬 턴(R5, principalVia = ui_action)은 머지하지 못한다 — 누름은 라벨의 뜻 밖 권한이 아니다(security 조건 2′, Q2 v1).
    // 카드(1회 승인·CI 무시)로도 풀지 않는다: denialId 없이 여기서 닫는다.
    if l.cause_ui_action && !l.expired && !l.ended {
        return Some("ui_action_not_authority");
    }
    if super::merge_approval_peek::repo_scope(repo).is_some() {
        return None;
    }
    Some(if l.expired || l.ended {
        "lease_invalid"
    } else {
        "bad_repo"
    })
}

/// TS `deny` 의 `repo.merge.denied` 감사 `detail` — `leaseId` 는 임대가 통과했을 때(`bad_repo`)만.
pub fn denied_detail(code: &str, o: &Value, operator: &str, lease_id: Option<&str>) -> Value {
    json!({
        "code": code,
        "number": o.get("number").cloned().unwrap_or(Value::Null),
        "headSha": o.get("headSha").cloned().unwrap_or(Value::Null),
        "operatorId": operator,
        "leaseId": lease_id,
    })
}

/// 이른 거절을 감사에 적고 응답한다. `None` 이면 TS 로 넘긴다(아무것도 쓰지 않았다).
#[allow(clippy::too_many_arguments)]
async fn checks_early(
    pool: &sqlx::PgPool,
    allow: bool,
    card: bool,
    mandate: bool,
    enforce: bool,
    switch: Option<bool>,
    approve: Option<&super::msg_post::PostState>,
    agent: &str,
    operator: &str,
    o: &Value,
) -> sqlx::Result<Option<Response>> {
    // 위임 스위치를 모르면(앞단에 env 가 없다) 이른 거절·감사까지 통째로 TS 몫이다 — 아무것도 읽거나 쓰지 않는다.
    if switch.is_none() {
        return Ok(None);
    }
    let g = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
    let now = super::merge_approval_peek::db_now(pool).await?;
    let lease = super::lease_read::read_lease(pool, g("leaseId"), g("token"), &now).await?;
    // R2 C3 — 정리 회차 임대로는 머지를 열지 않는다(카드로도 풀지 않는다: denialId 없이 닫는다).
    let bg_round = match lease.as_ref() {
        Some(l) if l.agent_id == agent && l.operator_id.as_deref() == Some(operator) => {
            super::lease_read::is_bg_round(pool, &l.id).await?
        }
        _ => false,
    };
    let early = if bg_round {
        Some("bg_round_not_allowed")
    } else {
        early_denial(lease.as_ref(), agent, operator, g("repo"))
    };
    let Some(code) = early else {
        return match lease.as_ref() {
            Some(l) if allow && !l.expired && !l.ended => {
                checks_allow(
                    pool, card, mandate, enforce, approve, agent, operator, o, l, &now,
                )
                .await
            }
            Some(l)
                if (l.expired || l.ended)
                    && rust_answers(switch, l.mandate_id.is_some(), mandate, enforce && card) =>
            {
                expired_denial(pool, agent, operator, o, l).await.map(Some)
            }
            _ => Ok(None),
        };
    };
    let lease_id = (code == "bad_repo")
        .then(|| lease.as_ref().map(|l| l.id.as_str()))
        .flatten();
    let scope = super::merge_approval_peek::repo_scope(g("repo"));
    crate::write::record_audit(
        pool,
        crate::write::AuditEntry {
            action: "repo.merge.denied",
            actor_id: Some(agent),
            actor_handle: None,
            target: Some(scope.as_deref().unwrap_or(g("repo"))),
            ip: None,
            detail: denied_detail(code, o, operator, lease_id),
        },
    )
    .await;
    // A1 측정 — 권한 거절 갈래. 기록만.
    super::measure::merge_denied(agent, code, None, None);
    let status = if code == "bad_repo" {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::FORBIDDEN
    };
    let mut r = json_err(status, code, &format!("merge not allowed: {code}"));
    r.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(Some(r))
}

/// 라우트 몸통(인증·모양 검사 뒤의 판정)을 **권한 풀이 다 있는 배선**과 같은 인자로 돈다 — 라우트는 이것을 부르지 않는다.
/// DB 시험이 판정 길(임대 읽기 → 1회 승인 → 위임 줄 → 감사·카드)을 끝까지 지나는 데만 쓴다. 1회 승인 소모(쓰기 풀)는 없다.
#[doc(hidden)]
pub async fn decide_with_all_pools(
    pool: &sqlx::PgPool,
    agent: &str,
    operator: &str,
    o: &Value,
) -> sqlx::Result<Option<Response>> {
    checks_early(
        pool,
        true,
        true,
        true,
        true,
        Some(true),
        None,
        agent,
        operator,
        o,
    )
    .await
}

pub async fn checks_route(
    State(st): State<Arc<ChecksState>>,
    RequireAccount(me, auth): RequireAccount,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let (bytes, parsed) = match super::ask::read_bytes(&parts.headers, body).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    if !shape_ok(parsed.as_ref()) {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    }
    if let (Some(pool), Some(op), Some(o)) = (
        st.deny.as_ref(),
        auth.operator.as_ref().map(|o| o.id.as_str()),
        parsed.as_ref(),
    ) {
        match checks_early(
            pool,
            st.allow.is_some(),
            st.card.is_some(),
            st.mandate,
            st.enforce,
            Some(true),
            st.approve.as_ref(),
            &me.id,
            op,
            o,
        )
        .await
        {
            Ok(Some(r)) => return r,
            Ok(None) => {}
            Err(e) => return crate::directory::internal(e),
        }
    }
    super::msg_post::to_ts(peer, parts, bytes).await
}

#[allow(clippy::too_many_arguments)]
pub fn routes(
    checks_deny: Option<sqlx::PgPool>,
    checks_allow: Option<sqlx::PgPool>,
    checks_card: Option<sqlx::PgPool>,
    checks_approve: Option<super::msg_post::PostState>,
    checks_mandate: bool,
    checks_enforce: bool,
    results_read: Option<sqlx::PgPool>,
    results_post: Option<super::msg_post::PostState>,
    results_watch: Option<sqlx::PgPool>,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<ChecksState>>::new()
        .post("/agent/merge-checks", checks_route)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth.clone(),
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors.clone(),
                crate::cors::layer,
            ))
        })
        .finish();
    let rt = Table::<Arc<ResultsState>>::new()
        .post("/agent/merge-results", results_route)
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
    let mut http = t.http;
    http.extend(rt.http);
    let mut sockets = t.sockets;
    sockets.extend(rt.sockets);
    crate::route_table::Routes {
        router: t
            .router
            .with_state(Arc::new(ChecksState {
                deny: checks_deny,
                allow: checks_allow,
                card: checks_card,
                approve: checks_approve,
                mandate: checks_mandate,
                enforce: checks_enforce,
            }))
            .merge(rt.router.with_state(Arc::new(ResultsState {
                read: results_read,
                post: results_post,
                watch: results_watch,
            }))),
        http,
        sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lease(agent: &str, op: &str) -> crate::core::lease_read::LeaseRow {
        crate::core::lease_read::LeaseRow {
            id: "L".into(),
            agent_id: agent.into(),
            operator_id: Some(op.into()),
            ..Default::default()
        }
    }

    fn consumed(limits: Value) -> crate::core::mandate_line_match::ConsumedLine {
        crate::core::mandate_line_match::ConsumedLine {
            id: "N".into(),
            via: "request".into(),
            granted_by: "O".into(),
            limits,
            created_at: Some("2026-01-02T03:04:05.006Z".into()),
        }
    }

    /// 스위치 인자가 `None` 이면(시험용 seam) 판정은 DB 를 건드리기 전에 TS 로 넘어간다 — 닿지 않는 풀을 줘도
    /// 오류가 아니라 `None`(→ TS)이다. 값이 있으면 임대를 읽으러 가서 이 풀에서는 오류가 난다.
    #[tokio::test]
    async fn unset_mandate_switch_leaves_merge_checks_to_ts() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(200))
            .connect_lazy("postgres://x@127.0.0.1:1/x")
            .unwrap();
        let o = serde_json::json!({ "leaseId": "l", "token": "t", "repo": "o/r", "number": 1, "headSha": "a" });
        let run = |switch| checks_early(&pool, true, true, true, true, switch, None, "a", "op", &o);
        assert!(matches!(run(None).await, Ok(None)));
        assert!(run(Some(false)).await.is_err());
        assert!(run(Some(true)).await.is_err());
    }

    #[test]
    fn rust_answers_like_gates() {
        // 스위치 꺼짐: 위임장 없으면 언제나, 있으면 그림자 권한이 있을 때만.
        assert!(rust_answers(Some(false), false, false, false));
        assert!(!rust_answers(Some(false), true, false, true));
        assert!(rust_answers(Some(false), true, true, false));
        // 스위치 켜짐: 위임장 유무와 상관없이 소모·카드 권한이 다 있어야.
        assert!(!rust_answers(Some(true), false, true, false));
        assert!(!rust_answers(Some(true), true, true, false));
        assert!(rust_answers(Some(true), false, false, true));
        // 스위치 모름(앞단에 env 없음): 권한이 다 있어도 TS 로 넘긴다.
        for (m, ok, e) in [
            (false, false, false),
            (false, true, true),
            (true, true, true),
        ] {
            assert!(!rust_answers(None, m, ok, e));
        }
    }

    #[test]
    fn shadow_detail_enforced_like_ts() {
        let l = crate::core::mandate_line_match::FoundLine {
            id: "N".into(),
            via: "standing".into(),
        };
        let d = shadow_detail_enforced(
            "allowed",
            None,
            Some("M"),
            Some(&l),
            "a",
            "repo:x/y",
            "L",
            ("human", true, false),
        );
        assert_eq!(d["enforced"], "mandate");
        assert_eq!(d["chainVerdict"], Value::Null);
        assert!(d.as_object().unwrap().contains_key("chainVerdict"));
        assert_eq!(d["mandateVerdict"], "allowed");
        assert!(d.get("viaApproval").is_none());
        assert_eq!(d["mandateId"], "M");
        assert_eq!(d["lineId"], "N");
        assert_eq!(d["lineVia"], "standing");
        assert_eq!(d["repo"], "repo:x/y");
        assert_eq!(d["leaseId"], "L");
        assert_eq!(d["causeKind"], "human");
        assert_eq!(d["rootHasKey"], true);
        assert_eq!(d["causeHasKey"], false);
        // 1회 승인으로 허락 — viaApproval, 줄은 null.
        let d = shadow_detail_enforced(
            "allowed",
            Some("A"),
            None,
            None,
            "a",
            "repo:x/y",
            "L",
            ("agent", false, false),
        );
        assert_eq!(d["viaApproval"], "A");
        assert_eq!(d["lineId"], Value::Null);
        assert_eq!(d["lineVia"], Value::Null);
        // 거절 — 판정 코드가 mandateVerdict, viaApproval 은 없다.
        let d = shadow_detail_enforced(
            "no_mandate_line",
            Some("A"),
            Some("M"),
            None,
            "a",
            "repo:x/y",
            "L",
            ("unknown", false, false),
        );
        assert_eq!(d["mandateVerdict"], "no_mandate_line");
        assert!(d.get("viaApproval").is_none());
        assert_eq!(d.as_object().unwrap().len(), 12);
    }

    #[test]
    fn consumed_line_limits_like_ts() {
        let l = consumed(json!({ "ghUser": "Bot", "ciOverride": true }));
        assert_eq!(l.gh_user(), json!("Bot"));
        assert!(l.ci_override());
        let l = consumed(json!({ "ghUser": null, "ciOverride": "true" }));
        assert_eq!(l.gh_user(), Value::Null);
        assert!(!l.ci_override());
        let l = consumed(Value::Null);
        assert_eq!(l.gh_user(), Value::Null);
        assert!(!l.ci_override());
    }

    #[test]
    fn mandate_checked_and_body_like_ts() {
        let mut ls = lease("a", "op");
        ls.mandate_id = Some("M".into());
        ls.channel_id = Some("C".into());
        ls.thread_root_id = Some("R".into());
        let line = consumed(json!({ "ghUser": "bot", "uses": 2 }));
        let o = json!({ "number": 7, "headSha": "h" });
        let d = mandate_checked_detail(&o, "op", &ls, &line);
        assert_eq!(
            d,
            json!({
                "number": 7, "headSha": "h", "operatorId": "op", "leaseId": "L", "grantedBy": "O",
                "mandateId": "M", "lineId": "N", "lineVia": "request", "ghUser": "bot", "ciOverride": false,
                "causeByHuman": ls.cause_by_human(),
            })
        );
        let b = mandate_allow_body("repo:x/y", &ls, &line);
        assert_eq!(
            b,
            json!({
                "allowed": true, "repo": "x/y", "grantedBy": "O", "grantedAt": "2026-01-02T03:04:05.006Z",
                "causeByHuman": ls.cause_by_human(), "channelId": "C", "threadRootId": "R",
                "mandateLine": { "id": "N", "via": "request", "ghUser": "bot", "ciOverride": false },
            })
        );
    }

    #[test]
    fn enforce_privileges_cover_consume() {
        use crate::core::mandate_line_match as m;
        assert!(
            m::MERGE_CHECKS_ENFORCE_PRIVILEGES.contains(&("mandate_line.used_count", "UPDATE"))
        );
        for c in [
            "id",
            "via",
            "granted_by",
            "limits",
            "created_at",
            "revoked_at",
            "used_count",
        ] {
            let col = format!("mandate_line.{c}");
            assert!(
                m::MERGE_CHECKS_MANDATE_PRIVILEGES.contains(&(col.as_str(), "SELECT")),
                "{col}"
            );
        }
        assert!(
            m::MERGE_CHECKS_MANDATE_PRIVILEGES.contains(&("account_grant.granted_at", "SELECT"))
        );
    }

    #[test]
    fn early_denial_like_ts() {
        // 임대 없음·남의 임대 → lease_invalid(그림자는 비어 있다).
        assert_eq!(early_denial(None, "a", "o", "o/r"), Some("lease_invalid"));
        assert_eq!(
            early_denial(Some(&lease("b", "o")), "a", "o", "o/r"),
            Some("lease_invalid")
        );
        assert_eq!(
            early_denial(Some(&lease("a", "x")), "a", "o", "bad"),
            Some("lease_invalid")
        );
        let mut no_op = lease("a", "o");
        no_op.operator_id = None;
        assert_eq!(
            early_denial(Some(&no_op), "a", "o", "o/r"),
            Some("lease_invalid")
        );
        // 맞는 임대 + 틀린 저장소 → bad_repo, 끝남·만료면 lease_invalid.
        assert_eq!(
            early_denial(Some(&lease("a", "o")), "a", "o", "nope"),
            Some("bad_repo")
        );
        let mut ex = lease("a", "o");
        ex.expired = true;
        assert_eq!(
            early_denial(Some(&ex), "a", "o", "nope"),
            Some("lease_invalid")
        );
        // 그림 버튼 누름으로 깬 턴은 저장소가 맞아도 ui_action_not_authority(R5 조건 2′).
        let mut ui = lease("a", "o");
        ui.cause_ui_action = true;
        assert_eq!(
            early_denial(Some(&ui), "a", "o", "o/r"),
            Some("ui_action_not_authority")
        );
        let mut en = lease("a", "o");
        en.ended = true;
        assert_eq!(
            early_denial(Some(&en), "a", "o", "nope"),
            Some("lease_invalid")
        );
        // 그림자가 findLine 을 도는 갈래와 판정 본문은 TS 몫.
        assert_eq!(early_denial(Some(&ex), "a", "o", "O/R"), None);
        assert_eq!(
            early_denial(Some(&lease("a", "o")), "a", "o", " Owner/Repo "),
            None
        );
    }

    #[test]
    fn approval_line_like_ts() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        let (b, m) = approval_line("o/r", 7, h, "ap", Some("me"), true, false, "u1", None);
        assert_eq!(
            b,
            "🔓 o/r#7 1회 승인으로 머지 시도 · head 012345678 · gh me · CI 판정은 GitHub 에 맡김"
        );
        assert_eq!(m["i18n"]["key"], "system.merge.approvalUsedRelaxed");
        assert_eq!(m["i18n"]["args"]["ghUser"], "me");
        assert_eq!(m["mergeApproval"]["approvedBy"], "u1");
        let (b, m) = approval_line("o/r", 7, h, "ap", None, false, false, "u1", None);
        assert_eq!(
            b,
            "🔓 o/r#7 1회 승인으로 머지 시도 · head 012345678 · gh (실행 기기가 고름)"
        );
        assert_eq!(m["i18n"]["key"], "system.merge.approvalUsedOperatorPick");
        assert!(m["i18n"]["args"].get("ghUser").is_none());
        let (b, m) = approval_line("o/r", 7, h, "ap", None, false, true, "u1", Some("kim"));
        assert_eq!(
            b,
            "🔓 o/r#7 CI 실패 무시 승인으로 머지 시도 · 승인: kim · head 012345678 · gh (실행 기기가 고름)"
        );
        assert_eq!(
            m["i18n"]["key"],
            "system.merge.approvalUsedCiOverrideOperatorPick"
        );
        assert_eq!(m["i18n"]["args"]["approverId"], "u1");
        let (b, m) = approval_line("o/r", 7, h, "ap", Some("me"), false, true, "u1", None);
        assert_eq!(
            b,
            "🔓 o/r#7 CI 실패 무시 승인으로 머지 시도 · head 012345678 · gh me"
        );
        assert!(m.get("i18n").is_none());
        for p in [
            ("merge_approval.used_at", "UPDATE"),
            ("merge_approval.used_lease_id", "UPDATE"),
        ] {
            assert!(MERGE_CHECKS_APPROVAL_PRIVILEGES.contains(&p));
        }
    }

    #[test]
    fn denied_detail_like_ts() {
        let o = json!({ "number": 7, "headSha": "a".repeat(40), "repo": "x" });
        assert_eq!(
            denied_detail("lease_invalid", &o, "op", None),
            json!({ "code": "lease_invalid", "number": 7, "headSha": "a".repeat(40), "operatorId": "op", "leaseId": null })
        );
        assert_eq!(
            denied_detail("bad_repo", &o, "op", Some("L"))["leaseId"],
            json!("L")
        );
    }

    #[test]
    fn deny_privileges_cover_lease_sql() {
        let f = crate::core::channels::frag("grant_read_lease");
        for t in [
            "secret_turn_lease",
            "message",
            "account",
            "agent_config",
            "channel",
            "channel_member",
            "agent_invoker",
        ] {
            assert!(f.contains(t), "{t}");
            assert!(MERGE_CHECKS_DENY_PRIVILEGES.contains(&(t, "SELECT")), "{t}");
        }
        assert!(MERGE_CHECKS_DENY_PRIVILEGES.contains(&("audit_log", "INSERT")));
    }

    #[test]
    fn shadow_origin_like_ts() {
        assert_eq!(shadow_cause_kind(None, None, None), "unknown");
        assert_eq!(
            shadow_cause_kind(Some("wake"), Some(true), Some("human")),
            "wake"
        );
        assert_eq!(shadow_cause_kind(Some("system"), None, None), "system");
        assert_eq!(
            shadow_cause_kind(Some("text"), Some(true), Some("human")),
            "automation"
        );
        assert_eq!(
            shadow_cause_kind(Some("text"), Some(false), Some("human")),
            "human"
        );
        assert_eq!(
            shadow_cause_kind(Some("text"), None, Some("agent")),
            "agent"
        );
        assert_eq!(shadow_cause_kind(Some("text"), None, None), "unknown");
    }

    #[test]
    fn allow_audits_like_ts() {
        let mut l = lease("a", "o");
        l.cause_kind = Some("human".into());
        let o = json!({ "number": 5, "headSha": "b".repeat(40) });
        assert_eq!(
            checked_detail(&o, "o", &l, "g", "repo:x/*"),
            json!({ "number": 5, "headSha": "b".repeat(40), "operatorId": "o", "leaseId": "L", "grantedBy": "g",
                    "grantScope": "repo:x/*", "causeByHuman": true, "viaAskAnswer": false })
        );
        // 자기 카드에 정할 수 있는 사람이 답한 턴 → viaAskAnswer.
        let mut ask = lease("a", "o");
        ask.cause_kind = Some("agent".into());
        ask.cause_ask_author_id = Some("a".into());
        ask.ask_answered_by = Some("h".into());
        ask.ask_answerer_kind = Some("human".into());
        ask.ask_answerer_owns_agent = Some(true);
        assert_eq!(
            checked_detail(&o, "o", &ask, "g", "repo:x/y")["viaAskAnswer"],
            json!(true)
        );
        let d = shadow_detail_no_mandate("allowed", "a", "repo:x/y", "L", ("human", false, true));
        assert_eq!(d["enforced"], "chain");
        assert_eq!(d["chainVerdict"], "allowed");
        assert_eq!(d["mandateVerdict"], "denied");
        assert_eq!(d["mandateId"], Value::Null);
        assert_eq!(d["lineId"], Value::Null);
        assert_eq!(d["causeHasKey"], true);
        assert_eq!(d["rootHasKey"], false);
        assert!(d.get("viaApproval").is_none());
    }

    #[test]
    fn shadow_detail_with_line_like_ts() {
        let l = crate::core::mandate_line_match::FoundLine {
            id: "G".into(),
            via: "standing".into(),
        };
        let d = shadow_detail(
            "not_granted",
            Some("M"),
            Some(&l),
            "a",
            "repo:x/y",
            "L",
            ("human", true, false),
        );
        assert_eq!(d["enforced"], "chain");
        assert_eq!(d["chainVerdict"], "not_granted");
        assert_eq!(d["mandateVerdict"], "allowed");
        assert_eq!(d["mandateId"], "M");
        assert_eq!(d["lineId"], "G");
        assert_eq!(d["lineVia"], "standing");
        let d = shadow_detail(
            "allowed",
            Some("M"),
            None,
            "a",
            "repo:x/y",
            "L",
            ("human", true, false),
        );
        assert_eq!(d["mandateVerdict"], "denied");
        assert_eq!(d["mandateId"], "M");
        assert_eq!(d["lineId"], Value::Null);
    }

    #[test]
    fn denied_line_shape() {
        let (body, meta) = denied_line("o/r", 7, "aaaaaaaaabbbb", "no_mandate_line", false);
        assert_eq!(
            body,
            "⛔ o/r#7 머지 거절 · head aaaaaaaaa · no_mandate_line (래퍼 판정)"
        );
        assert_eq!(meta["merge"]["result"], "denied");
        assert_eq!(meta["merge"]["headSha"], "aaaaaaaaabbbb");
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.merge.denied", "args": { "repo": "o/r", "number": 7, "head": "aaaaaaaaa", "code": "no_mandate_line" } })
        );
        assert!(DENIED_LINE_EXISTS_SQL.contains("meta->'merge'->>'result' = 'denied'"));
        assert!(DENIED_LINE_EXISTS_SQL.contains("meta->'merge'->>'code' = $6"));
    }

    #[test]
    fn denied_line_says_new_post_only_when_that_helps() {
        for (automation, closed, want) in [
            (true, json!("no_work"), true),
            (true, json!("no_mandate"), true),
            (true, json!("no_line"), false),
            (true, json!("canceled"), false),
            (true, json!("error"), false),
            (true, Value::Null, false),
            (false, json!("no_work"), false),
        ] {
            let work = json!({ "automation": automation, "closed": closed });
            assert_eq!(needs_new_post(&work), want, "{work}");
            let (body, meta) = denied_line("o/r", 7, "aaaaaaaaabbbb", "no_mandate_line", want);
            assert_eq!(body.contains("채널에 새 글로 시킨다"), want);
            let key = if want {
                "system.merge.deniedAutomation"
            } else {
                "system.merge.denied"
            };
            assert_eq!(meta["i18n"]["key"], key);
        }
    }

    #[test]
    fn not_granted_like_ts() {
        assert_eq!(
            denial_body("not_granted", Some("D")),
            json!({ "error": { "code": "not_granted", "message": "merge not allowed: not_granted", "denialId": "D" } })
        );
        assert_eq!(
            denial_body("not_granted", None),
            json!({ "error": { "code": "not_granted", "message": "merge not allowed: not_granted" } })
        );
        let d =
            shadow_detail_no_mandate("not_granted", "a", "repo:x/y", "L", ("agent", false, false));
        assert_eq!(d["chainVerdict"], "not_granted");
        assert_eq!(d["mandateVerdict"], "denied");
        for sql in [CARD_REUSE_SQL, CARD_OBSOLETE_SQL, CARD_INSERT_SQL] {
            assert!(sql.contains("merge_denial"));
        }
        assert!(MERGE_CHECKS_CARD_PRIVILEGES.contains(&("merge_denial.lease_id", "UPDATE")));
        assert!(MERGE_CHECKS_CARD_PRIVILEGES.contains(&("merge_denial.reason", "INSERT")));
    }

    #[test]
    fn cause_chain_sql_like_ts() {
        let q = cause_chain_sql();
        assert!(q.contains("m.created_at > $3::timestamptz - make_interval(secs => 604800000::double precision / 1000)"));
        assert_eq!(
            q.matches("select 1 from agent_config dc join account da")
                .count(),
            2
        );
        assert!(q.contains("dp.id = nullif(m.meta->'ask'->>'answeredBy', '')::uuid"));
        assert!(q.contains("where w.hop < $4"));
        assert_eq!(CAUSE_CHAIN_MAX_HOPS, 8);
        for c in ["account_id", "message_id", "reason"] {
            let col = format!("inbox.{c}");
            assert!(MERGE_CHECKS_CARD_PRIVILEGES.contains(&(col.as_str(), "SELECT")));
        }
    }

    #[test]
    fn shape_like_zod() {
        let ok = json!({ "leaseId": "00000000-0000-4000-8000-000000000000", "token": "t", "repo": "o/r", "number": 3, "headSha": "a".repeat(40), "ghUser": "bot-1", "x": 1 });
        assert!(shape_ok(Some(&ok)));
        assert!(!shape_ok(None));
        for (k, v) in [
            ("number", json!(0)),
            ("number", json!(1.5)),
            ("headSha", json!("A".repeat(40))),
            ("repo", json!("ab")),
            ("ghUser", json!("-bad")),
            ("ghUser", json!(null)),
        ] {
            let mut b = ok.clone();
            b[k] = v;
            assert!(!shape_ok(Some(&b)), "{k}");
        }
    }

    #[test]
    fn results_shape_like_zod() {
        let ok = json!({ "leaseId": "00000000-0000-4000-8000-000000000000", "token": "t", "repo": "o/r", "number": 3,
            "headSha": "a".repeat(40), "result": "merged", "mergeSha": null, "error": null,
            "ciRefusal": { "code": "checks_failed", "mergeState": null, "checks": ["ci"] },
            "ignoredChecks": ["x"], "noPrChecks": true, "ghUserUsed": null, "extra": 1 });
        assert!(results_shape_ok(Some(&ok)));
        assert!(!results_shape_ok(None));
        for (k, v) in [
            ("result", json!("done")),
            ("mergeSha", json!("B".repeat(40))),
            ("error", json!("e".repeat(1001))),
            ("ciRefusal", json!({ "code": "c" })),
            ("ignoredChecks", json!(null)),
            ("noPrChecks", json!(null)),
            ("ghUserUsed", json!(1)),
        ] {
            let mut b = ok.clone();
            b[k] = v;
            assert!(!results_shape_ok(Some(&b)), "{k}");
        }
    }

    #[test]
    fn failed_line_like_ts() {
        let h = "a".repeat(40);
        let (body, meta) = failed_line(
            "o/r",
            7,
            &h,
            None,
            Some("boom"),
            Some("g1"),
            false,
            false,
            None,
        );
        assert_eq!(body, "⛔ o/r#7 머지 실패 · head aaaaaaaaa (래퍼 보고)");
        assert_eq!(
            Value::Object(meta),
            json!({ "merge": { "repo": "o/r", "number": 7, "headSha": h, "mergeSha": null, "result": "failed",
                "grantedBy": "g1", "viaApproval": false, "error": "boom" },
                "i18n": { "key": "system.merge.failed", "args": { "repo": "o/r", "number": 7, "head": "aaaaaaaaa" } } })
        );
        let (_, meta) = failed_line(
            "o/r",
            7,
            &h,
            None,
            None,
            Some("a1"),
            true,
            true,
            Some("root"),
        );
        assert!(meta.get("i18n").is_none());
        assert_eq!(meta["merge"]["ciOverride"], json!(true));
        assert_eq!(meta["merge"]["chainRootId"], json!("root"));
    }

    #[test]
    fn reportable_only_plain_failed() {
        assert!(rust_reportable(&json!({ "result": "failed" })));
        assert!(rust_reportable(
            &json!({ "result": "failed", "ciRefusal": { "code": "not_mergeable", "mergeState": "DIRTY", "checks": [] } })
        ));
        assert!(rust_reportable(
            &json!({ "result": "failed", "ciRefusal": { "code": "ci_not_green", "checks": [] } })
        ));
        assert!(is_ci_refusal(Some(
            &json!({ "code": "not_mergeable", "mergeState": "UNSTABLE", "checks": [] })
        )));
        assert!(!is_ci_refusal(Some(
            &json!({ "code": "not_mergeable", "mergeState": "DIRTY" })
        )));
        assert!(rust_reportable(&json!({ "result": "merged" })));
        assert!(rust_reportable(&json!({ "result": "queued" })));
        assert!(rust_reportable(
            &json!({ "result": "queued", "ignoredChecks": ["x"] })
        ));
        assert!(!rust_reportable(&json!({ "result": "other" })));
    }

    #[test]
    fn sanitize_check_names_like_ts() {
        assert!(sanitize_check_names(None).is_empty());
        assert!(sanitize_check_names(Some(&json!("x"))).is_empty());
        let long = "a".repeat(100);
        let got = sanitize_check_names(Some(&json!([
            " ci\u{200b} ",
            3,
            "ci",
            "",
            "\u{0007}",
            "l\u{2028}int",
            long
        ])));
        assert_eq!(
            got,
            vec!["ci".to_owned(), "lint".to_owned(), "a".repeat(80)]
        );
        let many: Vec<String> = (0..30).map(|i| format!("c{i}")).collect();
        assert_eq!(sanitize_check_names(Some(&json!(many))).len(), 20);
    }

    #[test]
    fn queue_watch_skip_names_the_reason() {
        assert_eq!(queue_watch_skip(&Ok(Ok("w".into()))), None);
        assert_eq!(queue_watch_skip(&Ok(Err("forbidden"))), Some("forbidden"));
        assert_eq!(
            queue_watch_skip(&Err(sqlx::Error::RowNotFound)),
            Some("error")
        );
    }

    #[test]
    fn queued_watch_pool_hands_unknown_or_unwritable_to_ts() {
        // 스위치를 모르면 TS 로 — 감시를 걸지 말지 정할 수 없다.
        assert_eq!(queued_watch_pool(None, None).map(|p| p.is_some()), Err(()));
        // 꺼졌으면 감시 없이 Rust 가 줄·감사만 적는다(앞판과 같다).
        assert_eq!(
            queued_watch_pool(Some(false), None).map(|p| p.is_some()),
            Ok(false)
        );
        // 켜졌는데 감시 쓰기 풀이 없으면 TS 로(감시가 빠지면 안 된다).
        assert_eq!(
            queued_watch_pool(Some(true), None).map(|p| p.is_some()),
            Err(())
        );
    }

    #[test]
    fn queued_line_like_ts() {
        let h = "b".repeat(40);
        let (body, meta) = queued_line(
            "o/r",
            7,
            &h,
            None,
            None,
            Some(("g1", "kim")),
            Some("g1"),
            false,
            false,
            true,
            None,
            &[],
            false,
        );
        assert_eq!(
            body,
            "📥 o/r#7 머지 큐에 넣음 · head bbbbbbbbb · 권한: kim (래퍼 보고)"
        );
        assert_eq!(meta["merge"]["result"], json!("queued"));
        assert_eq!(meta["merge"]["noPrChecks"], json!(true));
        assert_eq!(meta["merge"]["mergeSha"], Value::Null);
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.merge.queuedGranted", "args": { "repo": "o/r", "number": 7, "head": "bbbbbbbbb", "granterId": "g1" } })
        );
        let (body, meta) = queued_line(
            "o/r",
            7,
            &h,
            None,
            None,
            None,
            None,
            false,
            false,
            false,
            None,
            &[],
            false,
        );
        assert_eq!(body, "📥 o/r#7 머지 큐에 넣음 · head bbbbbbbbb (래퍼 보고)");
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.merge.queued", "args": { "repo": "o/r", "number": 7, "head": "bbbbbbbbb" } })
        );
        let (body, meta) = queued_line(
            "o/r",
            7,
            &h,
            None,
            None,
            None,
            None,
            true,
            true,
            false,
            None,
            &[],
            false,
        );
        assert_eq!(
            body,
            "📥 o/r#7 머지 큐에 넣음 · head bbbbbbbbb · CI 실패 무시 승인 (래퍼 보고)"
        );
        assert!(meta.get("i18n").is_none());
    }

    #[test]
    fn merged_line_like_ts() {
        let h = "b".repeat(40);
        let m = "c".repeat(40);
        let (body, meta) = merged_line(
            "o/r",
            7,
            &h,
            Some(&m),
            None,
            Some(("g1", "kim")),
            Some("g1"),
            true,
            false,
            true,
            None,
            &[],
            false,
        );
        assert_eq!(body, "🔀 o/r#7 머지됨 · ccccccccc · 권한: kim (래퍼 보고)");
        assert_eq!(meta["merge"]["result"], json!("merged"));
        assert_eq!(meta["merge"]["noPrChecks"], json!(true));
        assert_eq!(meta["merge"]["viaApproval"], json!(true));
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.merge.mergedGranted", "args": { "repo": "o/r", "number": 7, "sha": "ccccccccc", "granterId": "g1" } })
        );
        let (body, meta) = merged_line(
            "o/r",
            7,
            &h,
            None,
            None,
            None,
            Some("g1"),
            false,
            false,
            false,
            None,
            &[],
            false,
        );
        assert_eq!(body, "🔀 o/r#7 머지됨 · bbbbbbbbb (래퍼 보고)");
        assert_eq!(meta["i18n"]["key"], json!("system.merge.merged"));
        assert!(meta["merge"].get("noPrChecks").is_none());
        let (body, meta) = merged_line(
            "o/r",
            7,
            &h,
            None,
            None,
            None,
            None,
            true,
            true,
            false,
            None,
            &[],
            false,
        );
        assert_eq!(
            body,
            "🔀 o/r#7 머지됨 · bbbbbbbbb · CI 실패 무시 승인 (래퍼 보고)"
        );
        assert!(meta.get("i18n").is_none());
        assert!(rust_reportable(
            &json!({ "result": "merged", "ignoredChecks": [] })
        ));
        assert!(rust_reportable(
            &json!({ "result": "merged", "ignoredChecks": ["x"] })
        ));
    }

    #[test]
    fn ignored_checks_like_ts() {
        let names = vec!["a`b".to_owned(), "@x<y>".to_owned()];
        assert_eq!(check_names_for_body(&names), "`a'b`, `＠x‹y›`");
        assert_eq!(check_names_text(&names), "a`b, ＠x‹y›");
        let approved = vec!["a`b".to_owned()];
        assert!(grew_after_approval(true, &names, &approved));
        assert!(!grew_after_approval(false, &names, &approved));
        assert!(!grew_after_approval(true, &approved, &approved));
        let h = "b".repeat(40);
        let ci = vec!["ci".to_owned()];
        // 무시만(CI 무시 승인 아님) + 권한 이름 → Ignoring 표지.
        let (body, meta) = merged_line(
            "o/r",
            7,
            &h,
            None,
            None,
            Some(("g1", "kim")),
            Some("g1"),
            false,
            false,
            false,
            None,
            &ci,
            false,
        );
        assert_eq!(
            body,
            "🔀 o/r#7 머지됨 · bbbbbbbbb · 권한: kim · 무시: `ci` (래퍼 보고)"
        );
        assert_eq!(meta["merge"]["ignoredChecks"], json!(["ci"]));
        assert!(meta["merge"].get("grewAfterApproval").is_none());
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.merge.mergedIgnoring", "args": { "repo": "o/r", "number": 7, "sha": "bbbbbbbbb", "granterId": "g1", "checks": "ci" } })
        );
        // CI 무시 승인 + 늘어남.
        let (body, meta) = queued_line(
            "o/r",
            7,
            &h,
            None,
            None,
            Some(("g1", "kim")),
            Some("g1"),
            true,
            true,
            false,
            None,
            &ci,
            true,
        );
        assert_eq!(
            body,
            "📥 o/r#7 머지 큐에 넣음 · head bbbbbbbbb · 권한: kim · CI 실패 무시 승인 · 무시: `ci` (승인 뒤 늘어남) (래퍼 보고)"
        );
        assert_eq!(meta["merge"]["grewAfterApproval"], json!(true));
        assert_eq!(meta["merge"]["result"], json!("queued"));
        assert_eq!(
            meta["i18n"],
            json!({ "key": "system.merge.queuedCiOverrideGrew", "args": { "repo": "o/r", "number": 7, "head": "bbbbbbbbb", "granterId": "g1", "checks": "ci" } })
        );
        let (_, meta) = merged_line(
            "o/r",
            7,
            &h,
            None,
            None,
            Some(("g1", "kim")),
            Some("g1"),
            true,
            true,
            false,
            None,
            &ci,
            false,
        );
        assert_eq!(meta["i18n"]["key"], json!("system.merge.mergedCiOverride"));
        // 권한 이름이 없으면 꼬리가 있어도 표지 없이 본문만.
        let (body, meta) = merged_line(
            "o/r", 7, &h, None, None, None, None, false, false, false, None, &ci, false,
        );
        assert_eq!(body, "🔀 o/r#7 머지됨 · bbbbbbbbb · 무시: `ci` (래퍼 보고)");
        assert!(meta.get("i18n").is_none());
    }

    #[test]
    fn gh_user_memo_sql_like_ts() {
        assert!(GH_CARD_SQL.contains("where a.id = $1::uuid and a.gh_user is null and r.status = 'approved_once' and m.id = r.card_message_id"));
        assert!(GH_MIRROR_SQL.contains(
            "and coalesce((meta->'permissionMirror'->>'neutral')::boolean, false) = false"
        ));
        assert!(!gh_user_ok("-bad"));
        assert!(gh_user_ok("bot-1"));
    }
}
