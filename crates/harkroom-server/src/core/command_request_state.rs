//! `POST /agent/command-requests/state` — 오퍼레이터의 codex `PermissionRequest` hook 이 자기가 세운 「정확한 명령」 카드
//! (`permission.request` kind=command)의 답을 기다릴 때 묻는 길. 카드·grant 자체는 기존 길(mig 112, 「이번 한 번」·거절)을 그대로 쓴다.
//!
//! 약속:
//! - 오퍼레이터를 거친 에이전트만(사람·에이전트 PAT 는 403). 임대(`leaseId`+`token`)가 그 에이전트·그 오퍼레이터 것이고 살아 있어야 한다.
//! - 요청은 **그 임대의 채널·스레드**에서 **그 에이전트**가 세운 kind=command 요청만 보인다. 남의 요청·다른 스레드는 `unknown`.
//! - **그 턴만**(mig 252): 처음 묻는 임대가 요청을 차지한다(`origin_lease_id`, 비어 있을 때만). 다른 임대가 물으면 `unknown`.
//!   승인은 그 칸을 grant 의 `lease_id` 로 옮기고, 다른 임대의 `match`·grant 목록에는 안 보인다.
//!   예외는 기기를 넘겨받은 임대 하나다([`super::lease_handed`]): 기다리는 카드는 `permission.request` 가 파일 지문을 대조한 뒤
//!   새 임대로 옮겨 묶고, 이미 허락된 1회 승인은 `match` 가 쓴다. 이 길은 앞 임대의 줄을 바로 열지 않는다.
//! - 허락이면 그 자리에서 grant 를 **소모**한다(1회짜리 `used_at`) — hook 의 allow 가 그 한 번이다. 이미 소모됐으면 `used`.
//! - 소모는 오퍼레이터가 **지금** 잰 명령·파일(`command`·`files`)이 승인 줄과 같을 때만 한다. 다르거나 보내지 않았으면 쓰지 않고
//!   `changed` 로 답한다(두 칸을 모르는 옛 오퍼레이터는 이 낱말을 `unknown` 으로 읽어 막는다).
//! - 소모는 준 사람이 **지금도** 정할 수 있을 때만 한다(`match` 와 같은 판정). 아니면 쓰지 않고 `used` 로 답한다.
//! - 명령 판정 스위치([`super::switches::JUDGE`])가 `on` 이면 찾기([`find_sql`]) → 판정([`super::command_match::verdict`]) → 쓰기
//!   ([`consume_one_sql`])다. 판정이 닫으면 승인을 쓰지 않고 `unknown` 으로 답한다.
//! - 답은 상태 낱말 하나(`pending`·`granted`·`used`·`changed`·`denied`·`expired`·`unknown`)뿐이다. 카드 본문·결정한 사람은 싣지 않는다.
//! - 답할 시한(`expires_at`)이 지난 pending 은 `expired` 로 읽는다(쓸기가 아직 안 돈 줄).
use super::command_match::{
    FORBIDDEN, FOUND_COLUMNS, FileDigest, Found, LeaseRow, canonical_digests, db_now, lease_sql,
    parse_files, sha256_hex, str_len_ok, verdict,
};
use super::decide_stage::{Use, pick};
use super::grant_reads::{ok_no_store, through_operator};
use super::judge::Lease;
use super::msg_read::is_uuid;
use crate::auth::{Account, Auth, RequireAccount};
use crate::directory::{internal, json_err};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::sync::Arc;

pub const STATE_PATH: &str = "/agent/command-requests/state";
const BAD: &str = "leaseId, token and requestId are required";

/// 쓰기 풀에 있어야 하는 권한(요청 차지·상태 읽기·grant 소모). 하나라도 없으면 라우트를 붙이지 않는다(fail-closed).
/// 임대 읽기는 읽기 풀(`command_match` 와 같은 문장)이다.
pub const STATE_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request.id", "SELECT"),
    ("permission_request.agent_id", "SELECT"),
    ("permission_request.kind", "SELECT"),
    ("permission_request.channel_id", "SELECT"),
    ("permission_request.thread_root_id", "SELECT"),
    ("permission_request.status", "SELECT"),
    ("permission_request.expires_at", "SELECT"),
    ("permission_request.origin_lease_id", "SELECT"),
    ("permission_request.origin_lease_id", "UPDATE"),
    ("command_grant.id", "SELECT"),
    ("command_grant.created_at", "SELECT"),
    ("command_grant.use_count", "SELECT"),
    ("command_grant.request_id", "SELECT"),
    ("command_grant.lease_id", "SELECT"),
    ("command_grant.single_use", "SELECT"),
    ("command_grant.expires_at", "SELECT"),
    ("command_grant.command", "SELECT"),
    ("command_grant.file_digests", "SELECT"),
    ("command_grant.used_at", "SELECT"),
    ("command_grant.agent_id", "SELECT"),
    ("command_grant.channel_id", "SELECT"),
    ("command_grant.granted_by", "SELECT"),
    ("command_grant.used_at", "UPDATE"),
    ("command_grant.use_count", "UPDATE"),
];

/// 비어 있으면 이 임대가 차지한다(그 에이전트·채널·스레드의 kind=command 만). 이미 차 있으면 바꾸지 않는다.
pub const CLAIM_SQL: &str = "update permission_request set origin_lease_id = $5::uuid \
     where id = $1::uuid and agent_id = $2::uuid and kind = 'command' \
       and channel_id = $3::uuid and thread_root_id = $4::uuid and origin_lease_id is null";

/// 그 임대가 차지한 요청 하나. `$6` 는 db 시각(ISO).
pub const STATE_SQL: &str = "select status, expires_at <= $6::timestamptz from permission_request \
     where id = $1::uuid and agent_id = $2::uuid and kind = 'command' \
       and channel_id = $3::uuid and thread_root_id = $4::uuid and origin_lease_id = $5::uuid";

/// 준 사람이 지금도 정할 수 있나 — `grant_match_command` 와 같은 판정.
fn giver() -> String {
    super::merge_checks::may_decide_sql(
        "command_grant.agent_id",
        "command_grant.granted_by",
        "command_grant.channel_id",
    )
}

/// 그 요청·그 임대의 살아 있는 grant 를 한 번 쓴다(1회짜리는 `used_at` 이 차면 끝). 명령(`$4`)과 지금 잰 파일(`$5`)이 승인 줄과
/// 같고 준 사람이 지금도 정할 수 있을 때만이다. 줄이 돌아오면 이번이 그 한 번이다.
pub fn consume_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "update command_grant set use_count = use_count + 1, used_at = coalesce(used_at, $3::timestamptz) \
             where id = (select id from command_grant where request_id = $1::uuid and lease_id = $2::uuid \
                           and expires_at > $3::timestamptz and (not single_use or used_at is null) \
                           and command = $4 and file_digests = $5::jsonb and {} \
                         order by created_at limit 1 for update skip locked) \
               and (not single_use or used_at is null) returning id::text",
            giver()
        )
    })
}

/// [`consume_sql`] 이 쓸 수 있는 승인들을 읽기만 한다 — 조건은 그 문장에서 그대로 가져온다.
pub fn find_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let (_, s) = consume_sql()
            .split_once("where id = (")
            .expect("승인 문장의 앞머리");
        let (s, _) = s.split_once("limit 1").expect("승인 문장의 끝");
        super::approval_line::swap(s, "select id from command_grant", FOUND_COLUMNS)
    })
}

/// [`consume_sql`] 을 그 줄(`$6`) 하나로 좁힌 것.
pub fn consume_one_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        super::approval_line::swap(
            consume_sql(),
            "where request_id = $1::uuid",
            "where id = $6::uuid and request_id = $1::uuid",
        )
    })
}

/// 그 요청·그 임대에 아직 쓸 수 있는 grant 가 남아 있나 — [`consume_sql`] 이 0줄일 때 `changed` 와 `used` 를 가른다.
/// 준 사람이 더는 정할 수 없으면 남아 있지 않은 것이다.
pub fn unused_sql() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select exists (select 1 from command_grant where request_id = $1::uuid and lease_id = $2::uuid \
             and expires_at > $3::timestamptz and (not single_use or used_at is null) and {})",
            giver()
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateBody {
    pub lease_id: String,
    pub token: String,
    pub request_id: String,
    /// 오퍼레이터가 지금 잰 것. 둘 중 하나라도 없으면 허락된 승인을 쓰지 않는다.
    pub measured: Option<(String, Vec<FileDigest>)>,
}

pub fn parse_body(body: Option<&Value>) -> Option<StateBody> {
    let empty = Map::new();
    let o = match body {
        None => &empty,
        Some(v) => v.as_object()?,
    };
    let lease_id = o.get("leaseId")?.as_str()?;
    let request_id = o.get("requestId")?.as_str()?;
    if !is_uuid(lease_id) || !is_uuid(request_id) {
        return None;
    }
    let token = str_len_ok(o.get("token")?, 1, 200)?;
    let command = match o.get("command") {
        None => None,
        Some(v) => Some(str_len_ok(v, 1, 2000)?.to_owned()),
    };
    let files = match o.get("files") {
        None => None,
        Some(v) => Some(parse_files(v)?),
    };
    Some(StateBody {
        lease_id: lease_id.to_owned(),
        token: token.to_owned(),
        request_id: request_id.to_owned(),
        measured: command.zip(files),
    })
}

/// DB 상태 → hook 이 읽는 낱말. `approved_once`·`granted` = 허락, `denied` = 거절, pending 이 시한을 넘었거나
/// 닫힌 꼴(`expired`·`obsolete`·`superseded`)이면 `expired`. 모르는 값은 `expired`(닫힌 쪽).
pub fn state_word(status: &str, past_due: bool) -> &'static str {
    match status {
        "pending" if past_due => "expired",
        "pending" => "pending",
        "granted" | "approved_once" => "granted",
        "denied" => "denied",
        _ => "expired",
    }
}

/// 라우트 상태: 읽기 풀(임대 읽기)과 [`STATE_PRIVILEGES`] 를 확인한 쓰기 풀.
pub struct StateState {
    pub read: PgPool,
    pub write: PgPool,
}

async fn run(st: &StateState, me: &Account, auth: &Auth, b: &StateBody) -> sqlx::Result<Value> {
    let pool = &st.read;
    let operator = auth
        .operator
        .as_ref()
        .map(|o| o.id.as_str())
        .unwrap_or_default();
    let now = db_now(pool).await?;
    let lease: Option<LeaseRow> = sqlx::query_as(lease_sql())
        .bind(&b.lease_id)
        .bind(sha256_hex(&b.token))
        .bind(&now)
        .fetch_optional(pool)
        .await?;
    let ok = matches!(&lease, Some((a, o, _, _, expired, ended))
        if *a == me.id && o.as_deref() == Some(operator) && !expired && !ended);
    let (Some((_, _, Some(channel), Some(thread), _, _)), true) = (&lease, ok) else {
        return Ok(json!({ "state": "unknown", "reason": "lease_invalid" }));
    };
    let mut tx = st.write.begin().await?;
    sqlx::query(CLAIM_SQL)
        .bind(&b.request_id)
        .bind(&me.id)
        .bind(channel)
        .bind(thread)
        .bind(&b.lease_id)
        .execute(&mut *tx)
        .await?;
    let row: Option<(String, bool)> = sqlx::query_as(STATE_SQL)
        .bind(&b.request_id)
        .bind(&me.id)
        .bind(channel)
        .bind(thread)
        .bind(&b.lease_id)
        .bind(&now)
        .fetch_optional(&mut *tx)
        .await?;
    let word = match row {
        Some((status, past_due)) => state_word(&status, past_due),
        None => "unknown",
    };
    let word = if word == "granted" {
        // 쓸 수 있는 승인이 있는데 판정이 닫았다.
        let mut closed = false;
        let used: Option<String> = match &b.measured {
            Some((command, files)) if super::approval_line::on(&me.id) => {
                let digests = canonical_digests(files).to_string();
                let mut found: Vec<Found> =
                    sqlx::query_as(pick(&me.id, find_sql(), Use::CommandHeld))
                        .bind(&b.request_id)
                        .bind(&b.lease_id)
                        .bind(&now)
                        .bind(command)
                        .bind(&digests)
                        .fetch_all(&mut *tx)
                        .await?;
                let lease = Lease {
                    agent: &me.id,
                    channel: Some(channel),
                    thread: Some(thread),
                    live: true,
                };
                let mut used = None;
                while let Some((id, _)) = verdict(&lease, command, !files.is_empty(), &found) {
                    let id = id.to_owned();
                    used = sqlx::query_scalar(pick(&me.id, consume_one_sql(), Use::CommandHeld))
                        .bind(&b.request_id)
                        .bind(&b.lease_id)
                        .bind(&now)
                        .bind(command)
                        .bind(&digests)
                        .bind(&id)
                        .fetch_optional(&mut *tx)
                        .await?;
                    if used.is_some() {
                        break;
                    }
                    found.retain(|f| f.0 != id);
                }
                closed = used.is_none() && !found.is_empty();
                used
            }
            Some((command, files)) => {
                sqlx::query_scalar(pick(&me.id, consume_sql(), Use::CommandHeld))
                    .bind(&b.request_id)
                    .bind(&b.lease_id)
                    .bind(&now)
                    .bind(command)
                    .bind(canonical_digests(files).to_string())
                    .fetch_optional(&mut *tx)
                    .await?
            }
            None => None,
        };
        if used.is_some() {
            "granted"
        } else if closed {
            "unknown"
        } else if sqlx::query_scalar(pick(&me.id, unused_sql(), Use::CommandHeld))
            .bind(&b.request_id)
            .bind(&b.lease_id)
            .bind(&now)
            .fetch_one(&mut *tx)
            .await?
        {
            "changed"
        } else {
            "used"
        }
    } else {
        word
    };
    tx.commit().await?;
    Ok(json!({ "state": word }))
}

/// `POST /agent/command-requests/state`.
pub async fn state_route(
    State(st): State<Arc<StateState>>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !through_operator(&me, &auth) {
        return json_err(StatusCode::FORBIDDEN, "forbidden", FORBIDDEN);
    }
    let Some(b) = parse_body(parsed.as_ref()) else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    match run(&st, &me, &auth, &b).await {
        Ok(v) => ok_no_store(&v),
        Err(e) => internal(e),
    }
}

pub fn routes(
    st: StateState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<StateState>>::new()
        .post(STATE_PATH, state_route)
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

#[cfg(test)]
mod tests {
    use super::*;

    const L: &str = "00000000-0000-4000-8000-000000000001";
    const R: &str = "00000000-0000-4000-8000-000000000002";

    #[test]
    fn body_needs_uuids_and_token() {
        let ok = json!({ "leaseId": L, "token": "t", "requestId": R, "x": 1 });
        assert_eq!(parse_body(Some(&ok)).unwrap().request_id, R);
        for bad in [
            json!({ "leaseId": L, "token": "t" }),
            json!({ "leaseId": "x", "token": "t", "requestId": R }),
            json!({ "leaseId": L, "token": "t", "requestId": "x" }),
            json!({ "leaseId": L, "token": "", "requestId": R }),
            json!({ "leaseId": L, "token": "t".repeat(201), "requestId": R }),
            json!({ "leaseId": L, "token": "t", "requestId": R, "command": 1 }),
            json!({ "leaseId": L, "token": "t", "requestId": R, "files": [{ "path": "/a", "sha256": "x" }] }),
            json!([1]),
        ] {
            assert!(parse_body(Some(&bad)).is_none(), "{bad}");
        }
        assert!(parse_body(None).is_none());
        // 명령과 파일이 둘 다 있어야 잰 것으로 친다(파일이 없는 명령은 빈 목록을 보낸다).
        let with = |extra: Value| {
            let mut v = ok.clone();
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            parse_body(Some(&v)).unwrap().measured
        };
        assert_eq!(with(json!({})), None);
        assert_eq!(with(json!({ "command": "c" })), None);
        assert_eq!(with(json!({ "files": [] })), None);
        assert_eq!(
            with(json!({ "command": "c", "files": [] })),
            Some(("c".into(), vec![]))
        );
    }

    #[test]
    fn state_words_close_on_unknown() {
        assert_eq!(state_word("pending", false), "pending");
        assert_eq!(state_word("pending", true), "expired");
        assert_eq!(state_word("approved_once", false), "granted");
        assert_eq!(state_word("granted", true), "granted");
        assert_eq!(state_word("denied", false), "denied");
        for s in ["expired", "obsolete", "superseded", "weird"] {
            assert_eq!(state_word(s, false), "expired", "{s}");
        }
    }

    #[test]
    fn sql_scopes_to_agent_kind_and_thread() {
        for sql in [STATE_SQL, CLAIM_SQL] {
            for k in [
                "agent_id = $2",
                "kind = 'command'",
                "channel_id = $3",
                "thread_root_id = $4",
            ] {
                assert!(sql.contains(k), "{k}");
            }
        }
    }

    #[test]
    fn one_turn_owns_the_request() {
        // 차지는 빈 칸에만, 읽기는 그 임대가 차지한 줄만, 소모는 그 임대의 grant 만.
        assert!(CLAIM_SQL.contains("origin_lease_id is null"));
        assert!(STATE_SQL.contains("origin_lease_id = $5"));
        assert!(consume_sql().contains("lease_id = $2"));
        assert!(consume_sql().contains("used_at is null"));
        // 나눈 두 문장도 같은 조건이다.
        assert!(!find_sql().contains("update"));
        for kept in [
            "lease_id = $2",
            "used_at is null",
            "command = $4",
            "file_digests = $5",
        ] {
            assert!(find_sql().contains(kept), "{kept}");
        }
        assert_eq!(
            consume_one_sql().replacen("id = $6::uuid and ", "", 1),
            consume_sql()
        );
    }
}
