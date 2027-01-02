//! 소유자 확인 — 스위치 `HARKROOM_OWNER_ASK`([`super::switches::OWNER_ASK`], 기본 꺼짐).
//!
//! 켜면 소유자 아닌 사람이 시킨 턴이 소유자의 비밀을 이름으로 읽거나 외부 API 를 부를 때 바로 내주지 않는다. 원래 있던 검사를
//! 모두 지난 뒤 소유자의 승인을 찾고([`take`]), 없으면 소유자 앞 카드를 세우고 거절한다([`raise`]).
//!
//! - 승인 하나는 (에이전트 · 스레드 · 시킨 사람 · 요청 해시) 하나에만 맞고, 허락한 때부터 1시간 안에 한 번이다. 비밀은 처음 연
//!   임대가 그 시간 안에 다시 열 수 있다(값은 이미 그 턴에 있다).
//! - 카드 글·카드 데이터·알림에는 비밀 이름·연결 이름·주소를 싣지 않는다. 소유자의 앱이 [`detail_route`] 로 따로 읽는다.
//! - 허락은 소유자의 사람 세션이 [`approve_route`] 로만 한다. 화면에 보인 내용의 해시를 함께 보내야 하고, 지금 내용과 다르면
//!   거절한다. 버튼 답·묶음·거울·글 승인 길은 이 두 종류를 허락하지 못한다([`is_kind`]). 거절은 예전 길이 받되 소유자만 된다.
//! - 소유자의 일로 보는 것은 임대에 적힌 값과 옆 칸에 이은 값(`principal_shadow`)이 모두 소유자일 때다. 이은 값이 없는 임대는 원인이
//!   소유자가 쓴 글일 때만이다([`mine`]).
//! - 시킨 사람을 모르면 막는다. 소유자의 자동화가 정한 때에 열었거나 소유자가 직접 돌린 턴이고 그 스레드에 다른 사람이 시킨 자취가 없을 때만 예전 그대로 두고 센다([`render`]).
use super::ask::{AskState, ok_json};
use super::decide_approve as da;
use super::decide_core as dc;
use super::decide_routes::{answer_card_with, human_session};
use super::msg_post::{BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState};
use super::msg_read::{is_uuid, message_by_id};
use super::permission_card as pc;
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err};
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// 카드를 세웠거나 이미 기다리는 카드가 있다.
pub const REQUIRED: &str = "owner_approval_required";
/// 소유자가 같은 요청을 조금 전에 거절했다 — 새 카드를 세우지 않는다.
pub const DENIED: &str = "owner_denied";
/// 기다리는 카드가 너무 많다 — 새 카드를 세우지 않는다.
pub const TOO_MANY: &str = "too_many_owner_requests";
/// 시킨 사람을 모르거나 확인하지 못했다.
pub const ASKER_UNKNOWN: &str = "asker_unknown";
/// 소유자가 시키지 않은 턴의 쓰기 호출(GET 이 아닌 메서드).
pub const WRITE_CLOSED: &str = "owner_only_method";
/// 이 카드를 옛 길로 허락하려 했다.
pub const UPDATE_REQUIRED: &str = "app_update_required";
pub const UPDATE_REQUIRED_MESSAGE: &str = "이 앱에서는 내용을 볼 수 없어 허락하지 않았다. 앱을 업데이트한 뒤 다시 정한다. (Not allowed, because this app can’t show the details. Update the app, then decide again.)";

/// 한 스레드에서 한 사람이 시킨 일로 기다릴 수 있는 카드.
const OPEN_IN_THREAD: i64 = 3;
/// 한 에이전트에서 한 사람이 시킨 일로 기다릴 수 있는 카드 — 스레드를 새로 열어도 센다.
const OPEN_TOTAL: i64 = 10;

/// 전용 길로만 허락하는 카드 종류인가(이 모듈의 둘·설정 변경·스위치 변경·하네스 통과 기록) — 다른 결정 길은 이 종류를 허락하지 않는다.
pub fn is_kind(kind: &str) -> bool {
    matches!(
        kind,
        "secret"
            | "api"
            | super::setting_card::KIND
            | super::switch_card::KIND
            | super::harness_pass::KIND
    )
}

/// [`is_kind`] 의 종류를 SQL `in` 목록으로 적은 것 — 종류를 빼거나 고르는 SQL 은 모두 이것을 쓴다.
/// 둘이 어긋나면 `tests/switch_card.rs` 의 `the_sql_list_matches_is_kind` 가 실패한다.
#[macro_export]
macro_rules! owner_card_kinds {
    () => {
        "('secret', 'api', 'setting', 'switch', 'harness')"
    };
}

/// 글의 meta 가 이 종류의 카드인가.
pub fn is_card(meta: &Value) -> bool {
    meta.pointer("/permissionRequest/kind")
        .and_then(Value::as_str)
        .is_some_and(is_kind)
}

pub fn on(agent: &str) -> bool {
    super::switches::read_for(&super::switches::OWNER_ASK, Some(agent)) == "on"
}

/// 쓰기 역할에 새로 드는 칸.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("owner_use_approval", "SELECT"),
    ("owner_use_approval", "INSERT"),
    ("owner_use_approval.expires_at", "UPDATE"),
    ("owner_use_approval.used_at", "UPDATE"),
    ("owner_use_approval.used_lease_id", "UPDATE"),
    // 자동화 회차인가([`work_sql`]).
    ("automation_run.automation_id", "SELECT"),
    ("automation_run.message_id", "SELECT"),
    ("automation_run.trigger_kind", "SELECT"),
    ("automation_run.initiated_by", "SELECT"),
    ("automation.id", "SELECT"),
    ("automation.owner_id", "SELECT"),
    ("automation.channel_id", "SELECT"),
    ("automation.enabled", "SELECT"),
    ("automation.approved_at", "SELECT"),
    ("automation.deleted_at", "SELECT"),
    ("automation.mandate_session_at", "SELECT"),
];

/// 카드 내용을 읽는 역할에 드는 칸([`detail_route`]).
pub const READ_PRIVILEGES: &[(&str, &str)] = &[
    ("owner_use_approval", "SELECT"),
    ("permission_request", "SELECT"),
    ("message", "SELECT"),
    ("agent_config", "SELECT"),
    ("secret.id", "SELECT"),
    ("secret.name", "SELECT"),
    ("secret.owner_account_id", "SELECT"),
    ("secret_grant.secret_id", "SELECT"),
    ("secret_grant.agent_id", "SELECT"),
    ("secret_grant.channel_id", "SELECT"),
    ("secret_grant.suspended_at", "SELECT"),
    ("api_connector.id", "SELECT"),
    ("api_connector.name", "SELECT"),
    ("api_connector.owner_account_id", "SELECT"),
    ("account_grant.account_id", "SELECT"),
    ("account_grant.capability", "SELECT"),
    ("account_grant.scope", "SELECT"),
    ("account_grant.suspended_at", "SELECT"),
    ("account_grant.expires_at", "SELECT"),
];

/// 두 역할에 모자란 권한 — 있으면 켜도 카드를 세우거나 읽지 못한다. 기동 때 한 번 적는다.
pub async fn missing(write: &PgPool, read: &PgPool) -> sqlx::Result<Vec<String>> {
    let mut out = Vec::new();
    // 허락은 쓰기 역할이 내용을 다시 읽는다.
    for (role, pool, list) in [
        ("write", write, PRIVILEGES),
        ("write", write, READ_PRIVILEGES),
        // 카드를 세울 때 요청 줄을 적고, 카드 글에 시킨 사람을 옮겨 적는다.
        ("write", write, pc::REQUEST_WRITE_PRIVILEGES),
        ("write", write, super::msg_post::MCP_POST_EXTRA_PRIVILEGES),
        ("read", read, READ_PRIVILEGES),
    ] {
        for m in crate::write::missing_in(pool, list, &[]).await? {
            out.push(format!("{role}: {m}"));
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// 이 턴이 누구의 일인가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    /// 예전 그대로 — 꺼짐·소유자의 일.
    Open,
    /// 소유자의 자동화가 연 턴 — 예전 그대로 두고, 통과시킨 자리에서 [`passed_unknown`] 으로 센다.
    Unknown,
    Others(Asked),
    /// 시킨 사람을 모르거나 확인하지 못했거나, 물을 소유자가 없다.
    Blocked,
}

/// 소유자 아닌 사람이 시킨 턴.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub agent: String,
    pub principal: String,
    pub owner: String,
    pub lease: String,
    pub channel: String,
    pub thread: String,
    pub cause: Option<String>,
}

impl Work {
    /// 스레드에 남기는 줄에서 연결 이름과 경로를 뺄 것인가.
    pub fn hides(&self) -> bool {
        matches!(self, Work::Others(_) | Work::Blocked)
    }
}

/// 임대 하나와 원인 글. 카드 답과 그림 버튼·체크 목록 줄은 같은 칸으로 읽는다(누른 사람의 말이 아니다). 자동화 칸은 자동화 위임장과 같은
/// 조건의 회차([`super::turn_lease::automation_run_expr`])이고 그 자동화의 주인이 에이전트의 소유자일 때만 참이다. 끝 칸은 시킨 사람이 빈 임대에서만 읽는다 — 이 스레드에 소유자가 아닌 사람이 시킨 자취가 있는가.
fn work_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let others = super::assign_principal::others_expr(
            "l.agent_id",
            "l.thread_root_id",
            "c.owner_account_id",
        );
        let run = super::turn_lease::automation_run_expr("l.cause_message_id", "l.agent_id");
        format!(
            "select l.principal_account_id::text, c.owner_account_id::text, l.channel_id::text, \
                    l.thread_root_id::text, l.cause_message_id::text, \
                    l.shadow_principal_branch, l.shadow_principal_id::text, \
                    coalesce(m.meta ?| array['ask', 'permissionRequest', 'permissionMirror', 'askBundle', 'uiAction', 'uiCheck'], false), \
                    coalesce(m.author_id = c.owner_account_id, false), \
                    exists (select 1 from ({run}) r where r.\"delegatorId\" = r.\"ownerId\" and r.\"channelId\" = l.channel_id), \
                    (case when l.principal_account_id is not null then false else {others} \
                       or exists (select 1 from message t \
                            where (t.thread_root_id = l.thread_root_id or t.id = l.thread_root_id) \
                              and (coalesce(t.shadow_principal_id, t.principal_account_id) <> c.owner_account_id \
                                   or t.meta->'ask'->>'answeredBy' <> c.owner_account_id::text)) end) \
               from secret_turn_lease l left join agent_config c on c.account_id = l.agent_id \
               left join message m on m.id = l.cause_message_id \
              where l.id = $1::uuid and l.agent_id = $2::uuid"
        )
    })
}

type WorkRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    bool,
    bool,
    bool,
);

/// 소유자가 적힌 임대가 정말 소유자의 일인가(순수). `branch`·`traced` 는 옆 칸의 갈래와 이은 값이다.
fn mine(owner: &str, branch: Option<&str>, traced: Option<&str>, card: bool, wrote: bool) -> bool {
    match branch {
        Some(b) => traced == Some(owner) && !(card && b == "same"),
        None => wrote && !card,
    }
}

/// 임대 하나를 가른다. 임대는 부르는 쪽이 이미 확인했다. 읽지 못하면 오류다(통과로 읽지 않는다).
pub async fn work_of(pool: &PgPool, agent: &str, lease: &str) -> sqlx::Result<Work> {
    if !on(agent) {
        return Ok(Work::Open);
    }
    read_work(pool, agent, lease).await
}

/// [`work_of`] 의 몸통 — 스위치를 보지 않는다(시험이 직접 부른다).
pub async fn read_work(
    db: impl sqlx::PgExecutor<'_>,
    agent: &str,
    lease: &str,
) -> sqlx::Result<Work> {
    let row: WorkRow = sqlx::query_as(work_sql())
        .bind(lease)
        .bind(agent)
        .fetch_one(db)
        .await?;
    let (principal, owner, channel, thread, cause, branch, traced, card, wrote, automation, others) =
        row;
    let branch = branch.as_deref();
    let Some(principal) = principal else {
        let routine =
            wrote && automation && !card && !others && matches!(branch, None | Some("same"));
        return Ok(if routine {
            Work::Unknown
        } else {
            Work::Blocked
        });
    };
    if owner.as_deref() == Some(principal.as_str()) {
        return Ok(
            if mine(&principal, branch, traced.as_deref(), card, wrote) {
                Work::Open
            } else {
                Work::Blocked
            },
        );
    }
    let (Some(owner), Some(channel), Some(thread)) = (owner, channel, thread) else {
        return Ok(Work::Blocked);
    };
    Ok(Work::Others(Asked {
        agent: agent.to_owned(),
        principal,
        owner,
        lease: lease.to_owned(),
        channel,
        thread,
        cause,
    }))
}

/// 청하는 것 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub kind: &'static str,
    pub resource: String,
    /// 요청 전체의 해시 — 승인은 이것과 글자까지 같을 때만 맞는다.
    pub digest: String,
    /// 소유자에게 보일 것 — 질의 값은 가렸다.
    pub detail: Value,
}

fn digest(parts: &Value) -> String {
    super::merge_approval_peek::sha256_hex(&parts.to_string())
}

impl Want {
    pub fn secret(id: &str) -> Want {
        Want {
            kind: "secret",
            resource: id.to_owned(),
            digest: digest(&json!(["secret", id])),
            detail: json!({}),
        }
    }

    /// `url` 은 실제로 보낼 주소 전체(질의 포함)다.
    pub fn api(connector: &str, method: &str, url: &str) -> Want {
        let (head, query) = url
            .split_once('?')
            .map_or((url, None), |(h, q)| (h, Some(q)));
        Want {
            kind: "api",
            resource: connector.to_owned(),
            digest: digest(&json!(["api", connector, method, url])),
            detail: json!({ "method": method, "url": head, "query": masked(query) }),
        }
    }
}

/// 질의 → 칸 이름만. 이름이 값일 수 있거나(`=` 없음) 정한 글자가 아니면 `null`.
fn masked(query: Option<&str>) -> Vec<Option<String>> {
    let named = |p: &str| {
        let (k, _) = p.split_once('=')?;
        let ok = (1..=64).contains(&k.len())
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-[]".contains(&b));
        ok.then(|| k.to_owned())
    };
    query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .filter(|p| !p.is_empty())
        .map(named)
        .collect()
}

const TAKE_SQL: &str = "update owner_use_approval set used_at = coalesce(used_at, now()), \
            used_lease_id = coalesce(used_lease_id, $7::uuid) \
      where request_id = (select o.request_id from owner_use_approval o \
              join permission_request p on p.id = o.request_id and p.status = 'granted' and p.decided_by = o.owner_account_id \
             where o.agent_id = $1::uuid and o.thread_root_id = $2::uuid and o.principal_account_id = $3::uuid \
               and o.owner_account_id = $4::uuid and o.kind = $5 and o.digest = $6 and o.expires_at > now() \
               and (o.used_at is null or (o.kind = 'secret' and o.used_lease_id = $7::uuid)) \
             order by o.used_at nulls last, o.expires_at limit 1 for update of o) \
      returning request_id::text, used_at = now()";

/// 맞는 승인이 있으면 쓴다. 값을 여는 일과 같은 tx 에서 부른다 — 값을 못 열어 되돌리면 승인도 남는다.
pub async fn take(tx: &mut PgConnection, a: &Asked, w: &Want) -> sqlx::Result<bool> {
    let hit: Option<(String, bool)> = sqlx::query_as(TAKE_SQL)
        .bind(&a.agent)
        .bind(&a.thread)
        .bind(&a.principal)
        .bind(&a.owner)
        .bind(w.kind)
        .bind(&w.digest)
        .bind(&a.lease)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((request, first)) = hit else {
        return Ok(false);
    };
    if first {
        let card: Option<String> = sqlx::query_scalar(
            "select card_message_id::text from permission_request where id = $1::uuid",
        )
        .bind(&request)
        .fetch_one(&mut *tx)
        .await?;
        if let Some(card) = card {
            let used = super::msg_post::iso_ms(super::msg_post::now_ms());
            sqlx::query(da::APPROVE_UPDATE_CARD)
                .bind(&card)
                .bind(json!({ "usedAt": used }).to_string())
                .execute(&mut *tx)
                .await?;
            super::ask_sync::announce_updated(tx, &card).await?;
        }
    }
    Ok(true)
}

const STANDING_SQL: &str = "select \
       coalesce(bool_or(p.status = 'pending' and p.expires_at > now() and o.thread_root_id = $4::uuid and o.digest = $3), false), \
       coalesce(bool_or(p.status = 'denied' and p.decided_at > now() - interval '1 hour' and o.digest = $3), false), \
       count(*) filter (where p.status = 'pending' and p.expires_at > now() and o.thread_root_id = $4::uuid), \
       count(*) filter (where p.status = 'pending' and p.expires_at > now()) \
     from owner_use_approval o join permission_request p on p.id = o.request_id \
    where o.agent_id = $1::uuid and o.principal_account_id = $2::uuid";

/// 새 카드를 세우지 않을 까닭. `None` 이면 세운다.
async fn standing(
    conn: &mut PgConnection,
    a: &Asked,
    w: &Want,
) -> sqlx::Result<Option<&'static str>> {
    let (waiting, denied, here, total): (bool, bool, i64, i64) = sqlx::query_as(STANDING_SQL)
        .bind(&a.agent)
        .bind(&a.principal)
        .bind(&w.digest)
        .bind(&a.thread)
        .fetch_one(conn)
        .await?;
    Ok(if waiting {
        Some(REQUIRED)
    } else if denied {
        Some(DENIED)
    } else if here >= OPEN_IN_THREAD || total >= OPEN_TOTAL {
        Some(TOO_MANY)
    } else {
        None
    })
}

/// 카드·알림에 싣는 이름 — 부름으로 읽히거나 줄을 바꾸지 않게.
fn plain(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('@', "＠")
}

/// 주격 조사 — 받침 있는 한글이면 「이」.
fn subject(name: &str) -> &'static str {
    match name.chars().last() {
        Some(c @ '가'..='힣') if !(c as u32 - 0xAC00).is_multiple_of(28) => "이",
        _ => "가",
    }
}

const BODY_HEAD: &str = "권한 요청 · ";

/// 본문 — 누가 봐도 되는 말만. 알림은 첫 줄을 쓴다.
fn card_body(kind: &str, asker: &str, owner: &str) -> String {
    let (asker, owner) = (plain(asker), plain(owner));
    let what = if kind == "secret" {
        format!("{owner}의 비밀 하나를 읽으려 한다")
    } else {
        "외부 API를 부르려 한다".to_owned()
    };
    format!(
        "{BODY_HEAD}{asker}{} 시킨 일이 {what}\n소유자 {owner}만 카드에서 내용을 보고 정한다. 내용이 안 보이면 앱을 업데이트해야 한다.",
        subject(&asker)
    )
}

/// 거울 카드의 물음 — 원본을 못 보는 곳에도 서므로 이름과 종류를 싣지 않는다.
pub const MIRROR_PROMPT: &str = "소유자의 허락이 필요한 일이 있다";

/// 묶음 카드의 줄이 물음으로 쓰는 글 — 본문 첫 줄에서 머리말을 뺀 것.
fn card_prompt(body: &str) -> &str {
    let line = body.lines().next().unwrap_or_default();
    line.strip_prefix(BODY_HEAD).unwrap_or(line)
}

fn card_meta(a: &Asked, kind: &str, body: &str, now: &str, expires: &str) -> Map<String, Value> {
    let Value::Object(m) = json!({
        "kind": "ask",
        "ask": {
            "options": [
                { "id": "approve_once", "label": "이번 한 번 허락" },
                { "id": "deny", "label": "거절" },
            ],
            "to": { "kind": "human" },
            "prompt": card_prompt(body),
        },
        "permissionRequest": {
            "requestId": "", "agentId": a.agent, "ownerAccountId": a.owner, "askerAccountId": a.principal,
            "kind": kind, "target": "", "channelId": a.channel, "warnings": [], "reason": "",
            "requestedAt": now, "expiresAt": expires,
        },
    }) else {
        return Map::new();
    };
    m
}

/// 요청 줄 → 승인 줄 → 카드 잇기 → 감사 → 푸시를 카드 글과 같은 tx 에서.
#[derive(Debug)]
struct Hook<'a> {
    a: &'a Asked,
    w: &'a Want,
    now: &'a str,
    expires: &'a str,
    stopped: OnceLock<&'static str>,
}

impl BeforeCommit for Hook<'_> {
    fn run<'b>(
        &'b self,
        tx: &'b mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'b str,
        notified: &'b std::collections::HashSet<String>,
    ) -> BeforeCommitFuture<'b> {
        Box::pin(async move {
            let (a, w) = (self.a, self.w);
            // 같은 사람의 요청이 나란히 와도 상한과 「같은 요청 하나」를 지킨다.
            sqlx::query("select pg_advisory_xact_lock(hashtext('owner_ask'), hashtext($1))")
                .bind(format!("{}:{}", a.agent, a.principal))
                .execute(&mut **tx)
                .await?;
            if let Some(code) = standing(tx, a, w).await? {
                let _ = self.stopped.set(code);
                return Ok(Some(super::msg_post::Rejection {
                    status: 409,
                    code: code.into(),
                    message: code.into(),
                }));
            }
            let target = format!("{}:{}", w.kind, w.resource);
            let id: String = sqlx::query_scalar(pc::REQUEST_INSERT_SQL)
                .bind(&a.agent)
                .bind(w.kind)
                .bind(&target)
                .bind("")
                .bind(Vec::<String>::new())
                .bind(&a.channel)
                .bind(&a.thread)
                .bind(self.now)
                .bind(self.expires)
                .bind(None::<&str>)
                .bind(None::<&str>)
                .fetch_one(&mut **tx)
                .await?;
            sqlx::query(
                "insert into owner_use_approval (request_id, agent_id, owner_account_id, principal_account_id, \
                   thread_root_id, kind, resource_id, digest, detail) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6, $7::uuid, $8, $9::jsonb)",
            )
            .bind(&id)
            .bind(&a.agent)
            .bind(&a.owner)
            .bind(&a.principal)
            .bind(&a.thread)
            .bind(w.kind)
            .bind(&w.resource)
            .bind(&w.digest)
            .bind(w.detail.to_string())
            .execute(&mut **tx)
            .await?;
            sqlx::query(da::APPROVE_UPDATE_CARD)
                .bind(message_id)
                .bind(json!({ "requestId": id }).to_string())
                .execute(&mut **tx)
                .await?;
            sqlx::query(pc::LINK_CARD_SQL)
                .bind(&id)
                .bind(message_id)
                .execute(&mut **tx)
                .await?;
            sqlx::query(pc::REQUEST_AUDIT_SQL)
                .bind(&a.agent)
                .bind(&a.agent)
                .bind(pc::request_audit_detail(
                    &id,
                    w.kind,
                    &target,
                    &[],
                    &a.channel,
                    &a.thread,
                ))
                .execute(&mut **tx)
                .await?;
            if !notified.contains(&a.owner) {
                sqlx::query(pc::enqueue_ask_push_sql())
                    .bind(&a.owner)
                    .bind(message_id)
                    .execute(&mut **tx)
                    .await?;
            }
            Ok(None)
        })
    }
}

/// 승인이 없을 때 — 카드를 세우고(또는 세우지 않고) 에이전트에게 줄 거절 코드를 돌려준다.
pub async fn raise(st: Option<&PostState>, a: &Asked, w: &Want) -> sqlx::Result<&'static str> {
    REFUSED.fetch_add(1, Relaxed);
    let Some(st) = st else { return Ok(REQUIRED) };
    let pool = &st.write;
    if let Some(code) = standing(&mut *pool.acquire().await?, a, w).await? {
        return Ok(code);
    }
    let name = |id: String| async move {
        sqlx::query_scalar::<_, String>(
            "select coalesce(nullif(display_name, ''), handle) from account where id = $1::uuid",
        )
        .bind(id)
        .fetch_one(pool)
        .await
    };
    let (asker, owner) = (
        name(a.principal.clone()).await?,
        name(a.owner.clone()).await?,
    );
    let at = super::msg_post::now_ms();
    let (now, expires) = (
        super::msg_post::iso_ms(at),
        super::msg_post::iso_ms(at + pc::PERMISSION_REQUEST_TTL_MS),
    );
    let audience = super::audience::audience_for(pool, &a.channel)
        .await?
        .to_json();
    let is_dm = super::msg_post::channel_is_dm(pool, &a.channel).await?;
    let body = card_body(w.kind, &asker, &owner);
    let meta = card_meta(a, w.kind, &body, &now, &expires);
    let input = PostBody {
        body,
        attachment_ids: Vec::new(),
        thread_root: Some(a.thread.clone()),
        also_in_channel: false,
    };
    let hook = Hook {
        a,
        w,
        now: &now,
        expires: &expires,
        stopped: OnceLock::new(),
    };
    let origin = Origin {
        // 원인을 이어야 이 카드의 답으로 깬 턴이 처음 시킨 사람을 잃지 않는다.
        chain_cause: a.cause.as_deref(),
        meta,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&hook),
        ..Origin::default()
    };
    let out = super::msg_post::post_in_tx(
        st, &a.channel, &a.agent, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    if !matches!(out, Outcome::Posted { .. }) && hook.stopped.get().is_none() {
        eprintln!("core: owner approval card was not posted");
    }
    Ok(hook.stopped.get().copied().unwrap_or(REQUIRED))
}

// ───────────────────────── 소유자의 길 ─────────────────────────

const ROW_SQL: &str = "select p.id::text, p.agent_id::text, p.channel_id::text, p.status, \
            o.kind, o.resource_id::text, o.digest, o.detail::text, o.owner_account_id::text \
       from permission_request p join owner_use_approval o on o.request_id = p.id \
       join message m on m.id = p.card_message_id and m.deleted_at is null \
      where p.card_message_id = $1::uuid";
struct Row {
    request: String,
    agent_id: String,
    channel_id: String,
    status: String,
    kind: String,
    resource_id: String,
    digest: String,
    detail: String,
    owner_account_id: String,
}

async fn read_row(conn: &mut PgConnection, card: &str) -> sqlx::Result<Option<Row>> {
    use sqlx::Row as _;
    sqlx::query(ROW_SQL)
        .bind(card)
        .fetch_optional(conn)
        .await?
        .map(|r| {
            Ok(Row {
                request: r.try_get(0)?,
                agent_id: r.try_get(1)?,
                channel_id: r.try_get(2)?,
                status: r.try_get(3)?,
                kind: r.try_get(4)?,
                resource_id: r.try_get(5)?,
                digest: r.try_get(6)?,
                detail: r.try_get(7)?,
                owner_account_id: r.try_get(8)?,
            })
        })
        .transpose()
}

/// 지금도 이 사람의 것인가 — 에이전트와 비밀·연결의 소유자가 모두 `$3` 이어야 한다. `$5` 면 권한이 살아 있는지도 본다.
const SECRET_NAME_SQL: &str = "select s.name from secret s join agent_config c on c.account_id = $2::uuid \
      where s.id = $1::uuid and s.owner_account_id = $3::uuid and c.owner_account_id = $3::uuid \
        and (not $5 or exists (select 1 from secret_grant g where g.secret_id = s.id and g.agent_id = $2::uuid \
              and g.suspended_at is null and (g.channel_id is null or g.channel_id = $4::uuid)))";
const API_NAME_SQL: &str = "select k.name from api_connector k join agent_config c on c.account_id = $2::uuid \
      where k.id = $1::uuid and k.owner_account_id = $3::uuid and c.owner_account_id = $3::uuid and $4::uuid is not null \
        and (not $5 or exists (select 1 from account_grant g where g.account_id = $2::uuid and g.capability = 'api.call' \
              and g.scope = 'connector:' || k.id::text and g.suspended_at is null \
              and (g.expires_at is null or g.expires_at > now())))";

/// 소유자에게 보일 내용. `None` 이면 소유자나 권한이 바뀌었다.
async fn view(conn: &mut PgConnection, r: &Row, actor: &str) -> sqlx::Result<Option<Value>> {
    if r.owner_account_id != actor {
        return Ok(None);
    }
    let sql = if r.kind == "secret" {
        SECRET_NAME_SQL
    } else {
        API_NAME_SQL
    };
    let name: Option<String> = sqlx::query_scalar(sql)
        .bind(&r.resource_id)
        .bind(&r.agent_id)
        .bind(actor)
        .bind(&r.channel_id)
        .bind(r.status == "pending")
        .fetch_optional(conn)
        .await?;
    let Some(name) = name else { return Ok(None) };
    let detail: Value =
        serde_json::from_str(&r.detail).map_err(|e| sqlx::Error::Decode(e.into()))?;
    let mut v = json!({ "requestId": r.request, "kind": r.kind, "name": name });
    if r.kind == "api" {
        for k in ["method", "url", "query"] {
            v[k] = detail[k].clone();
        }
    }
    // 화면에 보인 것과 허락하는 것이 같은지 견주는 값.
    v["digest"] = json!(digest(&json!([r.digest, v])));
    Ok(Some(v))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    no_store(json_err(status, code, message))
}

const OWNER_ONLY: &str = "only the owner, signed in to the app, can do this";
const CHANGED: &str = "the owner or access changed";
const NOT_FOUND: &str = "no such approval card";

/// `GET /owner-approvals/{messageId}` — 카드의 내용. 소유자의 사람 세션에만 답한다.
pub async fn detail_route(
    State(st): State<Arc<AskState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(card): Path<String>,
) -> Response {
    if !human_session(&me, &auth) {
        return refuse(StatusCode::FORBIDDEN, "forbidden", OWNER_ONLY);
    }
    match detail(&st.read, &me, &card).await {
        Ok(Ok(v)) => no_store(ok_json(v.to_string())),
        Ok(Err(r)) => r,
        Err(e) => internal(e),
    }
}

#[allow(clippy::result_large_err)]
async fn detail(pool: &PgPool, me: &Account, card: &str) -> sqlx::Result<Result<Value, Response>> {
    if !is_uuid(card) {
        return Ok(Err(refuse(StatusCode::NOT_FOUND, "not_found", NOT_FOUND)));
    }
    let mut conn = pool.acquire().await?;
    let row = read_row(&mut conn, card).await?;
    // 소유자가 아니면 카드가 있는지도 알리지 않는다.
    let Some(row) = row else {
        return Ok(Err(refuse(StatusCode::FORBIDDEN, "forbidden", OWNER_ONLY)));
    };
    Ok(view(&mut conn, &row, &me.id)
        .await?
        .ok_or_else(|| refuse(StatusCode::FORBIDDEN, "forbidden", OWNER_ONLY)))
}

/// 허락의 결말.
#[derive(Debug, PartialEq, Eq)]
pub enum Approved {
    Yes,
    No(u16, &'static str, String),
}

/// 허락 한 번. `shown` 은 앱이 [`detail_route`] 로 받아 보인 내용의 해시다.
pub async fn approve(
    pool: &PgPool,
    actor: &str,
    card: &str,
    shown: &str,
) -> sqlx::Result<Approved> {
    let no = |s: u16, c: &'static str, m: &str| Ok(Approved::No(s, c, m.to_owned()));
    let mut tx = pool.begin().await?;
    let Some(first) = read_row(&mut tx, card).await? else {
        return no(403, "forbidden", OWNER_ONLY);
    };
    let v = dc::may_decide_for_locked(
        &mut tx,
        &first.agent_id,
        actor,
        Some(&first.channel_id),
        super::decide_stage::Need::card(super::decide_stage::STANDING, None),
    )
    .await?;
    if v.ok != Some(true) || first.owner_account_id != actor {
        return no(403, "forbidden", OWNER_ONLY);
    }
    let Some(locked) = dc::lock_request(&mut tx, &first.request).await? else {
        return no(403, "forbidden", OWNER_ONLY);
    };
    if let Some(t) = super::card_state::terminal_refusal(&locked.status) {
        return Ok(Approved::No(t.status, t.code, t.message.to_string()));
    }
    if locked.expired {
        tx.rollback().await?;
        if da::decide_expire_core_on() {
            crate::loops::permission_expire::expire_permission_requests(pool, Some(&first.request))
                .await?;
        }
        return no(
            409,
            "request_expired",
            super::card_state::REQUEST_EXPIRED_MESSAGE,
        );
    }
    let Some(now_shown) = view(&mut tx, &first, actor).await? else {
        return no(409, "owner_changed", CHANGED);
    };
    if now_shown["digest"].as_str() != Some(shown) {
        return no(
            409,
            "content_changed",
            "the details changed; read them again",
        );
    }
    let (now, now_iso, until, until_iso): (String, String, String, String) =
        sqlx::query_as(da::TIMES)
            .bind(da::COMMAND_GRANT_TTL)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "update owner_use_approval set expires_at = $2::timestamptz where request_id = $1::uuid",
    )
    .bind(&first.request)
    .bind(&until)
    .execute(&mut *tx)
    .await?;
    sqlx::query(da::APPROVE_UPDATE_REQUEST)
        .bind(&first.request)
        .bind(actor)
        .bind(&now)
        .bind(Some(until.as_str()))
        .bind(Some("once"))
        .execute(&mut *tx)
        .await?;
    sqlx::query(da::APPROVE_UPDATE_CARD)
        .bind(card)
        .bind(
            json!({
                "status": "granted", "decidedAt": now_iso, "decidedBy": actor,
                "grantExpiresAt": until_iso, "decidedByOwner": true,
            })
            .to_string(),
        )
        .execute(&mut *tx)
        .await?;
    sqlx::query(da::APPROVE_AUDIT)
        .bind(actor)
        .bind(&first.agent_id)
        .bind(
            crate::direct::audit_detail(json!({
                "requestId": first.request, "kind": first.kind, "channelId": first.channel_id,
                "asOwner": true, "grantExpiresAt": until_iso, "grantMode": "once",
                "target": format!("{}:{}", first.kind, first.resource_id),
            }))
            .to_string(),
        )
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Approved::Yes)
}

/// `POST /owner-approvals/{messageId}/approve` `{ "digest": "…" }` — 이번 한 번 허락.
pub async fn approve_route(
    State(st): State<Arc<AskState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(card): Path<String>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !human_session(&me, &auth) || !is_uuid(&card) {
        return refuse(StatusCode::FORBIDDEN, "forbidden", OWNER_ONLY);
    }
    let Some(shown) = parsed
        .as_ref()
        .and_then(|v| v.get("digest"))
        .and_then(Value::as_str)
    else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", "digest is required");
    };
    let Some(pool) = st.approve.as_ref() else {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "approval is not available on this server",
        );
    };
    match approve(pool, &me.id, &card, shown).await {
        Ok(Approved::Yes) => {}
        Ok(Approved::No(s, code, message)) => {
            return refuse(
                StatusCode::from_u16(s).unwrap_or(StatusCode::CONFLICT),
                code,
                &message,
            );
        }
        Err(e) => return internal(e),
    }
    // 결정은 커밋됐다 — 카드에 답을 적어 에이전트를 깨운다.
    if let Err(e) = answer_card_with(&st, &card, &me.id, "approve_once").await {
        return internal(e);
    }
    match message_by_id(&st.read, &card).await {
        Ok(Some(row)) => ok_json(row),
        Ok(None) => ok_json("null".to_owned()),
        Err(e) => internal(e),
    }
}

pub fn passed_unknown() {
    UNKNOWN.fetch_add(1, Relaxed);
}

static UNKNOWN: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// `/metrics` — 시킨 사람을 몰라 그대로 통과한 수와 소유자 확인으로 돌린 수. 계정·이름은 싣지 않는다.
pub fn render(out: &mut String) {
    for (name, help, n) in [
        (
            "harkroom_owner_ask_unknown_total",
            "secret and API uses passed because the asker of the turn is unknown",
            &UNKNOWN,
        ),
        (
            "harkroom_owner_ask_refused_total",
            "secret and API uses sent to the owner for approval",
            &REFUSED,
        ),
    ] {
        let _ = writeln!(
            out,
            "# HELP {name} {help}\n# TYPE {name} counter\n{name} {}",
            n.load(Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_never_reach_the_detail() {
        let w = Want::api(
            "c",
            "GET",
            "https://api.example.com/v1/x?filter[status]=open&이름=값&abc123&a%20b=1&=z&&ok=",
        );
        assert_eq!(w.detail["url"], json!("https://api.example.com/v1/x"));
        assert_eq!(
            w.detail["query"],
            json!(["filter[status]", null, null, null, null, "ok"])
        );
        let long = format!(
            "https://e.example/?{}=1&{}=1",
            "a".repeat(64),
            "a".repeat(65)
        );
        assert_eq!(
            Want::api("c", "GET", &long).detail["query"],
            json!(["a".repeat(64), null])
        );
        assert_eq!(
            Want::api("c", "GET", "https://e.example/x").detail["query"],
            json!([])
        );
    }

    #[test]
    fn digest_covers_the_whole_request() {
        let d = |c, m, u| Want::api(c, m, u).digest;
        let base = d("c", "GET", "https://e.example/x?a=1");
        assert_ne!(base, d("c", "GET", "https://e.example/x?a=2"));
        assert_ne!(base, d("d", "GET", "https://e.example/x?a=1"));
        assert_ne!(base, d("c", "HEAD", "https://e.example/x?a=1"));
        assert_ne!(Want::secret("a").digest, Want::secret("b").digest);
    }

    #[test]
    fn body_has_no_mention_and_picks_the_particle() {
        assert_eq!(
            card_body("secret", "민호", "다온").lines().next(),
            Some("권한 요청 · 민호가 시킨 일이 다온의 비밀 하나를 읽으려 한다")
        );
        assert_eq!(
            card_prompt(&card_body("api", "지훈", "o")),
            "지훈이 시킨 일이 외부 API를 부르려 한다"
        );
        let b = card_body("api", "지훈\n@all", "o");
        assert!(!b.contains('@'));
        assert_eq!(b.lines().count(), 2);
        assert_eq!(subject("지훈"), "이");
        assert_eq!(subject("Minho"), "가");
    }

    #[test]
    fn the_owners_work_needs_both_values() {
        let o = Some("o");
        assert!(mine("o", Some("same"), o, false, false));
        assert!(mine("o", Some("ask"), o, true, false));
        assert!(!mine("o", Some("same"), o, true, true));
        for branch in super::super::principal_shadow::BRANCHES {
            assert!(!mine("o", Some(branch), Some("x"), false, true));
            assert!(!mine("o", Some(branch), None, false, true));
        }
        assert!(mine("o", None, None, false, true));
        assert!(!mine("o", None, None, false, false));
        assert!(!mine("o", None, None, true, true));
    }

    #[test]
    fn default_is_off() {
        assert_eq!(super::super::switches::OWNER_ASK.default, "off");
    }
}
