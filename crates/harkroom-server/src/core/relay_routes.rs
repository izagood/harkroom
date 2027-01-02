//! 릴레이 라우트(TS `routes/agentRelayRoutes.ts` 의 세션 부분, S5.3 C6c-3). 아직 마운트하지 않는다 — 한 스위치(⑤)에서 붙인다.
//!
//!   GET  /agent-sessions                내가 볼 수 있는 진행 중 세션(`?scope=visible` 은 채널 가시성으로 넓힌다)
//!   POST /agent-sessions/{id}/attach     소유자 본인만 → 1회용 attach 티켓(보기·입력)
//!   POST /agent-sessions/{id}/cancel     소유자·admin·그 턴을 시킨 본인 → 러너에 중단을 넘긴다(202)
//!   POST /agent-sessions/interactive     소유자 본인만 → 러너가 인터랙티브 PTY 를 연다 → 티켓
//!   GET  /agent-attach?ticket=…          뷰어 WS. Origin(4403)을 티켓 소모보다 먼저 본다
//!
//! 인가는 `check_owner_or_admin` 의 판정을 문마다 [`Door`] 로 거른다 — 터미널(열기·붙기)은 소유자 본인만, 멈추기는
//! 소유자·admin, 그리고 그 턴을 시킨 본인([`super::cancel_requester`] — 정리도 그 사람이 시킨 것만). 감사에는 사건·세션 id 만 남기고 PTY 바이트·
//! 입력 바이트는 남기지 않는다(입력은 detach 행의 `inputBytes` 합 하나). 뷰어 소켓은 `/ws` 와 같은 자격증명 재검증(4401)과
//! ping/pong 을 받는다. `/agent-wakes` 는 `agent_wakes_read.rs`(S5.4), `/threads/{id}/report-wakes` 도 `agent_wakes_read.rs`.
use super::relay::{CancelOutcome, INTERACTIVE_OPEN_TIMEOUT, InteractiveOutcome, Session};
use super::relay_link::RelayLink;
use super::tickets::TicketStore;
use super::ws::{Timing, WorkerGuard, futures_split, origin_allowed, valid_credentials};
use crate::auth::{Account, Auth};
use crate::directory::{json_err, json_ok};
use crate::write::{AuditEntry, Body, read_body, record_audit};
use crate::writes_settings::ip_of;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

/// 뷰어가 보내는 프레임(입력·resize·키 응답) 상한. TS 는 `ws` 기본(100MiB)이라 상한이 사실상 없다 — 붙여 넣기 한 번이 넘을 일이 없는 1MiB 로 막는다.
pub const MAX_VIEWER_FRAME: usize = 1024 * 1024;

/// 중단 뒤 그 스레드의 위임 의무·예약을 닫는 손잡이(TS `settleCanceledTurn`). 던지지 않는다.
/// (스레드, 에이전트, 작업, 시킨 본인) — 마지막 칸이 있으면 그 사람이 시킨 것만 닫는다.
pub type SettleCancel = Arc<
    dyn Fn(String, String, String, Option<String>) -> Pin<Box<dyn Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

/// attach 티켓이 운반하는 것 — 인가 결정만(쓰기 차례는 허브가 산다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachClaim {
    pub account_id: String,
    pub credential_hash: String,
    pub session_id: String,
    /// 그 세션의 에이전트 — 붙은 뒤에도 소유자를 다시 대조한다.
    pub agent_id: String,
}

/// 붙어 있는 뷰어 소켓 하나.
struct Sock {
    credential_hash: String,
    account_id: String,
    agent_id: String,
    kill: mpsc::UnboundedSender<&'static str>,
}

pub struct RelayCore {
    /// 읽기 풀(소유자·가시성 조회).
    pub pool: PgPool,
    /// 쓰기 풀(감사).
    pub write: PgPool,
    pub trust: Arc<crate::trust_proxy::TrustProxy>,
    pub link: RelayLink,
    pub tickets: TicketStore<AttachClaim>,
    pub allowed_origins: Option<Vec<String>>,
    pub timing: Timing,
    pub interactive_timeout: Duration,
    /// 내려간 풀 러너를 띄워 기다리는 시한([`super::terminal_boot`]).
    pub boot_timeout: Duration,
    pub settle: SettleCancel,
    sockets: Mutex<HashMap<u64, Sock>>,
    workers: Arc<AtomicUsize>,
}

impl RelayCore {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: PgPool,
        write: PgPool,
        trust: Arc<crate::trust_proxy::TrustProxy>,
        link: RelayLink,
        allowed_origins: Option<Vec<String>>,
        timing: Timing,
        settle: SettleCancel,
    ) -> Arc<Self> {
        let core = Arc::new(Self {
            pool,
            write,
            trust,
            link,
            tickets: TicketStore::new(Duration::from_secs(30)),
            allowed_origins,
            timing,
            interactive_timeout: INTERACTIVE_OPEN_TIMEOUT,
            boot_timeout: super::terminal_boot::BOOT_TIMEOUT,
            settle,
            sockets: Mutex::new(HashMap::new()),
            workers: Arc::new(AtomicUsize::new(0)),
        });
        spawn_sweep(core.clone());
        core
    }

    fn lock_sockets(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Sock>> {
        self.sockets.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 지금 소유자가 아닌 계정의 뷰어. `owners` 에 없는 에이전트는 소유자 없음으로 친다.
fn not_owner(socks: &HashMap<u64, Sock>, owners: &HashMap<String, Option<String>>) -> Vec<u64> {
    socks
        .iter()
        .filter(|(_, s)| {
            owners.get(&s.agent_id).and_then(Option::as_deref) != Some(s.account_id.as_str())
        })
        .map(|(id, _)| *id)
        .collect()
}

async fn owners_of(
    pool: &PgPool,
    agents: &[String],
) -> Result<HashMap<String, Option<String>>, sqlx::Error> {
    let ids: Vec<&String> = agents
        .iter()
        .filter(|a| crate::lists::is_zod_uuid(a))
        .collect();
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "select account_id::text, owner_account_id::text from agent_config where account_id = any($1::uuid[])",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

const OWNER_CHANGED: &str = "not the owner";

/// `/ws` 와 같은 재검증 — 무효가 된 자격증명의 뷰어는 4401 로, 그 에이전트의 소유자가 아니게 된 뷰어는 4403 으로 닫는다.
/// 조회가 실패하면 그 조회로는 아무것도 닫지 않는다.
fn spawn_sweep(core: Arc<RelayCore>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(core.timing.revalidate);
        tick.tick().await;
        loop {
            tick.tick().await;
            let hashes: Vec<String> = {
                let s = core.lock_sockets();
                s.values()
                    .map(|k| k.credential_hash.clone())
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect()
            };
            if hashes.is_empty() {
                continue;
            }
            if let Ok(valid) = valid_credentials(&core.pool, &hashes).await {
                let valid: HashSet<String> = valid.into_iter().collect();
                core.lock_sockets().retain(|_, k| {
                    valid.contains(&k.credential_hash) || {
                        let _ = k.kill.send("credential no longer valid");
                        false
                    }
                });
            }
            let agents: Vec<String> = {
                let s = core.lock_sockets();
                s.values()
                    .map(|k| k.agent_id.clone())
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect()
            };
            if agents.is_empty() {
                continue;
            }
            let Ok(owners) = owners_of(&core.pool, &agents).await else {
                continue;
            };
            let mut s = core.lock_sockets();
            for id in not_owner(&s, &owners) {
                if let Some(k) = s.remove(&id) {
                    let _ = k.kill.send(OWNER_CHANGED);
                }
            }
        }
    });
}

/// TS `checkOwnerOrAdmin` 의 판정 결과.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Owner,
    Admin,
    Refused(StatusCode, &'static str, &'static str),
}

/// 순수 판정 — `row` 는 `account left join agent_config` 의 결과(없음 = 계정 없음, Some(None) = 소유자 없음).
pub fn owner_verdict(me: &Account, row: Option<Option<String>>) -> Verdict {
    match row {
        None if me.is_admin => Verdict::Admin,
        None => Verdict::Refused(StatusCode::NOT_FOUND, "not_found", "no such agent"),
        Some(Some(o)) if o == me.id => Verdict::Owner,
        Some(_) if me.is_admin => Verdict::Admin,
        Some(None) => Verdict::Refused(
            StatusCode::FORBIDDEN,
            "forbidden",
            "owner required — this agent has no owner",
        ),
        Some(Some(_)) => Verdict::Refused(
            StatusCode::FORBIDDEN,
            "forbidden",
            "owner or admin required",
        ),
    }
}

/// 문이 요구하는 관계. 터미널을 열거나 도는 턴에 붙는 문은 소유자 본인만, 멈추는 문은 admin 도 지난다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    OwnerOnly,
    OwnerOrAdmin,
}

/// 판정을 문에 대어 본다 — `OwnerOnly` 문은 admin 판정도 거절한다.
pub fn admit(door: Door, v: Verdict) -> Result<(), (StatusCode, &'static str, &'static str)> {
    match (door, v) {
        (_, Verdict::Refused(st, code, msg)) => Err((st, code, msg)),
        (Door::OwnerOnly, Verdict::Admin) => {
            Err((StatusCode::FORBIDDEN, "forbidden", "owner required"))
        }
        (_, Verdict::Owner | Verdict::Admin) => Ok(()),
    }
}

/// TS `checkOwnerOrAdmin` — admin 이어도 조회를 건너뛰지 않는다(소유자 판정이 먼저).
pub async fn check_owner_or_admin(
    pool: &PgPool,
    me: &Account,
    agent: &str,
) -> Result<Verdict, sqlx::Error> {
    if !crate::lists::is_zod_uuid(agent) {
        return Ok(owner_verdict(me, None));
    }
    let row: Option<Option<String>> = sqlx::query_scalar(
        "select c.owner_account_id::text from account a left join agent_config c on c.account_id = a.id where a.id = $1::uuid",
    )
    .bind(agent)
    .fetch_optional(pool)
    .await?;
    Ok(owner_verdict(me, row))
}

pub(crate) async fn owned_agent_ids(pool: &PgPool, me: &str) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "select account_id::text from agent_config where owner_account_id = $1::uuid",
    )
    .bind(me)
    .fetch_all(pool)
    .await
}

/// 이 채널들 가운데 이 사람이 볼 수 있는 것. 메시지와 같은 술어(TS 골든 `channelVisibleSql`). uuid 가 아닌 값은 보이지 않는 것으로 친다.
async fn visible_channel_ids(
    pool: &PgPool,
    me: &str,
    ids: &[String],
) -> Result<HashSet<String>, sqlx::Error> {
    let ids: Vec<String> = ids
        .iter()
        .filter(|i| crate::lists::is_zod_uuid(i))
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    static SQL: OnceLock<String> = OnceLock::new();
    let sql = SQL.get_or_init(|| {
        let v: Value =
            serde_json::from_str(include_str!("../../golden/sql_fragments.json")).expect("golden");
        format!(
            "select c.id::text from channel c where c.id = any($2::uuid[]) and {}",
            v["channel_visible_c_p1uuid"].as_str().expect("c_p1")
        )
    });
    let rows: Vec<String> = sqlx::query_scalar(sql.as_str())
        .bind(me)
        .bind(&ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().collect())
}

pub(crate) fn wants_visible(raw: Option<&str>) -> bool {
    // TS `query.scope === 'visible'` — 같은 키가 둘이면 배열이라 아니다.
    let v: Vec<String> = crate::directory::form_pairs(raw.unwrap_or(""))
        .into_iter()
        .filter(|(k, _)| k == "scope")
        .map(|(_, v)| v)
        .collect();
    v.len() == 1 && v[0] == "visible"
}

/// `?scope=visible` 의 한 줄(TS `AgentActivityView`). 남의 에이전트 세션 id 는 싣지 않는다(attach·cancel 손잡이).
/// `requested` 는 남의 에이전트에게 내가 시킨 턴일 때만 있고 값은 「지금 멈출 수 있는가」다 — 멈출 수 있을 때만 세션 id 가 실린다.
/// `owned` 는 소유자 관계만 뜻한다. 누를 때 문이 다시 판정한다.
pub fn activity_view(s: &Session, owned: bool, requested: Option<bool>) -> Value {
    let mut o = Map::new();
    for k in [
        "agentAccountId",
        "channelId",
        "threadRootId",
        "harness",
        "startedAt",
    ] {
        o.insert(k.into(), s.get(k).cloned().unwrap_or(Value::Null));
    }
    if let Some(m) = s
        .get("mode")
        .filter(|m| !m.is_null() && m.as_str() != Some(""))
    {
        o.insert("mode".into(), m.clone());
    }
    o.insert("owned".into(), Value::Bool(owned));
    if let Some(stop) = requested.filter(|_| !owned) {
        o.insert("requested".into(), Value::Bool(true));
        o.insert("canStop".into(), Value::Bool(stop));
    }
    if owned || requested == Some(true) {
        o.insert(
            "sessionId".into(),
            s.get("sessionId").cloned().unwrap_or(Value::Null),
        );
    }
    Value::Object(o)
}

fn internal() -> Response {
    json_err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "internal error",
    )
}

fn str_of<'a>(s: &'a Session, k: &str) -> Option<&'a str> {
    s.get(k).and_then(Value::as_str)
}

/// GET `/agent-sessions`.
pub async fn list(State(core): State<Arc<RelayCore>>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    let Some(me) = parts
        .extensions
        .get::<Auth>()
        .and_then(|a| a.account.clone())
    else {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    };
    let hub = core.link.relay();
    if wants_visible(parts.uri.query()) {
        let all = hub.list_sessions(None);
        let (owned, visible) = if me.is_admin {
            (None, None)
        } else {
            let chans: Vec<String> = all
                .iter()
                .filter_map(|s| str_of(s, "channelId").map(str::to_owned))
                .collect();
            match (
                owned_agent_ids(&core.pool, &me.id).await,
                visible_channel_ids(&core.pool, &me.id, &chans).await,
            ) {
                (Ok(o), Ok(v)) => (Some(o.into_iter().collect::<HashSet<_>>()), Some(v)),
                _ => return internal(),
            }
        };
        let shown: Vec<(&Session, bool)> = all
            .iter()
            .filter(|s| {
                visible
                    .as_ref()
                    .is_none_or(|v| str_of(s, "channelId").is_some_and(|c| v.contains(c)))
            })
            .map(|s| {
                let mine = owned
                    .as_ref()
                    .is_none_or(|o| str_of(s, "agentAccountId").is_some_and(|a| o.contains(a)));
                (s, mine)
            })
            .collect();
        let foreign: Vec<&Session> = shown.iter().filter(|(_, m)| !m).map(|(s, _)| *s).collect();
        // 못 읽으면 표지 없이 준다 — 목록 자체는 임대와 상관없이 선다.
        let asked = super::cancel_requester::requested(&core.pool, &me.id, &foreign, &all)
            .await
            .unwrap_or_default();
        let sessions: Vec<Value> = shown
            .into_iter()
            .map(|(s, mine)| {
                let r = str_of(s, "sessionId").and_then(|i| asked.get(i).copied());
                activity_view(s, mine, r)
            })
            .collect();
        return json_ok(json!({ "sessions": sessions }).to_string());
    }
    let sessions = if me.is_admin {
        hub.list_sessions(None)
    } else {
        match owned_agent_ids(&core.pool, &me.id).await {
            Ok(ids) => hub.list_sessions(Some(&ids)),
            Err(_) => return internal(),
        }
    };
    json_ok(json!({ "sessions": sessions }).to_string())
}

/// 문마다의 요구 — 붙기(보기·입력)와 터미널 열기는 소유자 본인만, 멈추기는 admin 도 된다.
const ATTACH_DOOR: Door = Door::OwnerOnly;
const INTERACTIVE_DOOR: Door = Door::OwnerOnly;
const CANCEL_DOOR: Door = Door::OwnerOrAdmin;

fn not_found_session() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such session")
}

/// 세션 id 로 오는 문(attach·cancel)의 앞부분 — 등록이 끝나기를 기다리고, 세션을 찾고, 인가한다.
#[allow(clippy::result_large_err)]
async fn gate(core: &RelayCore, me: &Account, sid: &str, door: Door) -> Result<Session, Response> {
    core.link.all_settled().await;
    let Some(session) = core.link.relay().get_session(sid) else {
        return Err(not_found_session());
    };
    let agent = str_of(&session, "agentAccountId").unwrap_or("").to_owned();
    match check_owner_or_admin(&core.pool, me, &agent).await {
        Ok(v) => match admit(door, v) {
            Ok(()) => Ok(session),
            Err((st, code, msg)) => Err(json_err(st, code, msg)),
        },
        Err(_) => Err(internal()),
    }
}

/// 멈추기의 문 — 소유자·admin 이 아니면 그 턴을 시킨 본인인지 본다. 참이면 시킨 본인으로 지난 것이라 정리도 그 사람 것만이다.
#[allow(clippy::result_large_err)]
async fn cancel_gate(
    core: &RelayCore,
    me: &Account,
    sid: &str,
) -> Result<(Session, bool), Response> {
    let refused = match gate(core, me, sid, CANCEL_DOOR).await {
        Ok(s) => return Ok((s, false)),
        Err(r) if r.status() == StatusCode::FORBIDDEN => r,
        Err(r) => return Err(r),
    };
    let hub = core.link.relay();
    let Some(session) = hub.get_session(sid) else {
        return Err(not_found_session());
    };
    let agent = str_of(&session, "agentAccountId").unwrap_or("").to_owned();
    let peers = hub.list_sessions(Some(&[agent]));
    match super::cancel_requester::is_requester(&core.pool, &me.id, &session, &peers).await {
        Ok(true) => Ok((session, true)),
        Ok(false) => Err(refused),
        Err(_) => Err(internal()),
    }
}

#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다(write.rs 와 같은 수용).
fn me_and_hash(parts: &axum::http::request::Parts) -> Result<(Account, String), Response> {
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    match (auth.account, auth.credential_hash) {
        (Some(a), Some(h)) => Ok((a, h)),
        _ => Err(json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        )),
    }
}

async fn audit(
    core: &RelayCore,
    parts: &axum::http::request::Parts,
    me: &Account,
    action: &str,
    target: &str,
    detail: Value,
) {
    let ip = ip_of(parts, &core.trust);
    record_audit(
        &core.write,
        AuditEntry {
            action,
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(target),
            ip: ip.as_deref(),
            detail,
        },
    )
    .await;
}

/// POST `/agent-sessions/{id}/attach`.
pub async fn attach(
    State(core): State<Arc<RelayCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let (me, hash) = match me_and_hash(&parts) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let session = match gate(&core, &me, &id, ATTACH_DOOR).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let sid = str_of(&session, "sessionId").unwrap_or("").to_owned();
    let agent = str_of(&session, "agentAccountId").unwrap_or("").to_owned();
    let channel = session.get("channelId").cloned().unwrap_or(Value::Null);
    audit(
        &core,
        &parts,
        &me,
        "agent.attached",
        &agent,
        json!({ "sessionId": sid, "channelId": channel }),
    )
    .await;
    let ticket = core.tickets.issue(AttachClaim {
        account_id: me.id,
        credential_hash: hash,
        session_id: sid,
        agent_id: agent,
    });
    json_ok(json!({ "ticket": ticket, "session": session }).to_string())
}

/// POST `/agent-sessions/{id}/cancel` — 202 는 「넘겼다」이지 「끝났다」가 아니다.
pub async fn cancel(
    State(core): State<Arc<RelayCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let Some(me) = parts
        .extensions
        .get::<Auth>()
        .and_then(|a| a.account.clone())
    else {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    };
    let (session, requester) = match cancel_gate(&core, &me, &id).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let sid = str_of(&session, "sessionId").unwrap_or("").to_owned();
    let agent = str_of(&session, "agentAccountId").unwrap_or("").to_owned();
    match core.link.relay().cancel_session(&sid, &me.handle) {
        CancelOutcome::Ok => {}
        CancelOutcome::NotFound => return not_found_session(),
        CancelOutcome::NoRunner => {
            return json_err(
                StatusCode::CONFLICT,
                "no_runner",
                "that agent has no runner attached — nothing can be signalled",
            );
        }
        CancelOutcome::RunnerOutdated => {
            return json_err(
                StatusCode::CONFLICT,
                "runner_outdated",
                "that runner is too old to stop a turn — update it",
            );
        }
    }
    let channel = session.get("channelId").cloned().unwrap_or(Value::Null);
    audit(
        &core,
        &parts,
        &me,
        "agent.turn.canceled",
        &agent,
        // 정리·아래로 전하기보다 먼저 적는다 — 턴 끝 판정은 임대가 끝난 직후에 이 줄을 읽는다.
        // 스레드까지 적는다 — 턴 끝 판정이 같은 채널의 다른 스레드 턴과 가른다.
        {
            let mut d = json!({
                "sessionId": sid, "channelId": channel,
                "threadRootId": session.get("threadRootId").cloned().unwrap_or(Value::Null),
                // 취소가 적혔는지 뒤에 견줄 때 쓴다(`auth_work_shadow::STOPS_SQL`).
                "mode": str_of(&session, "mode").unwrap_or(""),
                "causeMessageId": session.get("causeMessageId").cloned().unwrap_or(Value::Null),
            });
            if requester {
                d["via"] = Value::from(super::cancel_requester::VIA);
            }
            d
        },
    )
    .await;
    // 멈춘 턴의 일을 취소로 적는다 — 멘션 턴만이다(사람이 연 터미널은 턴의 임대가 없다). 못 적으면 까닭이 측정에 남는다.
    // 여기서는 만들기만 한다. 아래 갈래들이 정리 앞에서 기다린다.
    let mark = async {
        if str_of(&session, "mode") == Some("mention") {
            super::wake_origin::cancel_turn(
                &core.write,
                &agent,
                str_of(&session, "channelId").unwrap_or(""),
                str_of(&session, "threadRootId").unwrap_or(""),
                str_of(&session, "causeMessageId").unwrap_or(""),
                &me.id,
                if requester {
                    super::wake_origin::StopVia::Requester
                } else {
                    super::wake_origin::StopVia::Person
                },
            )
            .await;
        }
    };
    if let Some(thread) = str_of(&session, "threadRootId") {
        // P2a D1 — 러너가 세션에 작업을 실었으면(C) 그 작업 범위로만 정리한다. 없으면 '' = 옛 동작.
        let work = str_of(&session, "workId").unwrap_or("").to_owned();
        // 신호 E — 켜져 있으면 닫히기 전에 넘긴 미결 위임을 읽어 두고, 정리 뒤 그 담당의 턴까지 멈춤을 전한다.
        // 세션에 작업이 없으면 서버가 살아 있는 턴 임대로 찾는다 — 정리 **전**이어야 임대와 작업이 열려 있다.
        let ch = str_of(&session, "channelId").unwrap_or("");
        let led = super::cancel_down::led_open(&core.write, &agent, ch, thread, &work).await;
        // 소유자·admin 이 멘션 턴을 멈췄으면 그 턴의 일을 시킨 사람 — 정리 앞에 읽어 둔다. 정리의 범위와 감사 줄에는 쓰지 않는다.
        let mention = str_of(&session, "mode") == Some("mention");
        let asker = if mention && !requester {
            let cause = str_of(&session, "causeMessageId").unwrap_or("");
            super::wake_origin::stopped_asker(&core.write, &agent, ch, thread, cause).await
        } else {
            None
        };
        // 넘긴 위임을 읽은 뒤에 적는다.
        mark.await;
        // 시킨 본인의 멈춤이면 정리도 아래로 전하기도 그 사람이 시킨 것만이다.
        let only = requester.then(|| me.id.clone());
        (core.settle)(thread.to_owned(), agent.clone(), work, only).await;
        // 서버가 그 사람의 일로 건 예약과 PR 감시도 닫는다 — 시킨 본인의 멈춤은 정리가 이미 했다. 시킨 사람을 모르면 남긴다.
        if let Some(who) = &asker {
            super::requester_wakes::close(
                &core.write,
                super::requester_wakes::Scope {
                    agent: &agent,
                    thread,
                    who,
                    delegation: None,
                },
            )
            .await;
        }
        let ip = ip_of(&parts, &core.trust);
        super::cancel_down::run(
            core.link.relay(),
            &core.write,
            super::cancel_down::By {
                id: &me.id,
                handle: &me.handle,
                ip: ip.as_deref(),
                requester,
                mention,
            },
            &agent,
            thread,
            led,
        )
        .await;
    } else {
        mark.await;
    }
    let mut r = json_ok(json!({ "ok": true }).to_string());
    *r.status_mut() = StatusCode::ACCEPTED;
    r
}

/// 그 에이전트가 돌 수 있는 기기 — 꺼 둔 에이전트는 없다. 도는 기기를 줄에서 정하면 그 셈이고, 아니면 배정된 기기다.
async fn boot_devices(pool: &PgPool, agent: &str) -> Result<Vec<String>, sqlx::Error> {
    if let Some(rows) = super::run_device::devices_now(&[agent.to_owned()]).await? {
        return Ok(rows.into_iter().map(|(_, d)| d).collect());
    }
    sqlx::query_scalar(
        "select s.operator_id::text from agent_assignment s \
           join account a on a.id = s.agent_id and a.disabled_at is null \
          where s.agent_id = $1::uuid",
    )
    .bind(agent)
    .fetch_all(pool)
    .await
}

fn no_runner() -> Response {
    json_err(
        StatusCode::NOT_FOUND,
        "no_runner",
        "러너가 접속해 있지 않다 — 이 에이전트의 러너를 먼저 띄워라",
    )
}

/// 러너가 없으면 띄운다([`super::terminal_boot`]). 열기로 넘어가도 되면 `None`, 아니면 그 답. **권한을 본 뒤에만 부른다.**
async fn boot_runner(
    core: &RelayCore,
    me: &Account,
    agent: &str,
    channel: &str,
    thread: &str,
) -> Option<Response> {
    use super::terminal_boot::{Boot, ensure};
    if core.link.relay().interactive_known(agent) {
        return None;
    }
    // 프레임에 싣는 id 는 모양이 맞는 것만. 아니면 예전처럼 「러너 없음」이다.
    if ![agent, channel, thread]
        .iter()
        .all(|s| super::wake_deliver::is_uuid_shaped(s))
    {
        return Some(no_runner());
    }
    let devices = match boot_devices(&core.pool, agent).await {
        Ok(d) => d,
        Err(_) => return Some(internal()),
    };
    let boot = ensure(
        core.link.relay(),
        core.link.operators(),
        agent,
        channel,
        thread,
        &devices,
        core.boot_timeout,
    )
    .await;
    match boot {
        Boot::Ready => {}
        Boot::NoDevice | Boot::Refused => return Some(no_runner()),
        Boot::Full | Boot::Timeout => {
            return Some(json_err(
                StatusCode::GATEWAY_TIMEOUT,
                "runner_timeout",
                "러너가 제때 응답하지 않았다 — 러너 로그를 확인해라",
            ));
        }
    }
    // 기다리는 사이 소유자가 바뀌었을 수 있다 — 여는 때의 권한으로 다시 본다.
    not_allowed_now(core, me, agent).await
}

/// 지금도 이 에이전트의 터미널을 열 수 있는 사람인가. 아니면 그 답.
async fn not_allowed_now(core: &RelayCore, me: &Account, agent: &str) -> Option<Response> {
    match check_owner_or_admin(&core.pool, me, agent).await {
        Ok(v) => admit(INTERACTIVE_DOOR, v)
            .err()
            .map(|(st, code, msg)| json_err(st, code, msg)),
        Err(_) => Some(internal()),
    }
}

/// POST `/agent-sessions/interactive`.
pub async fn interactive(State(core): State<Arc<RelayCore>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let (me, hash) = match me_and_hash(&parts) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let field = |k: &str| match &body {
        Body::Json(Value::Object(o)) => o.get(k).and_then(Value::as_str).map(str::to_owned),
        _ => None,
    };
    let (Some(agent), Some(channel), Some(thread)) = (
        field("agentAccountId"),
        field("channelId"),
        field("threadRootId"),
    ) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "agentAccountId, channelId, threadRootId 가 모두 필요하다",
        );
    };
    match check_owner_or_admin(&core.pool, &me, &agent).await {
        Ok(v) => {
            if let Err((st, code, msg)) = admit(INTERACTIVE_DOOR, v) {
                return json_err(st, code, msg);
            }
        }
        Err(_) => return internal(),
    }
    core.link.settled(&agent).await;
    let mut again = false;
    let out = loop {
        if let Some(r) = boot_runner(&core, &me, &agent, &channel, &thread).await {
            return r;
        }
        let out = core
            .link
            .relay()
            .open_interactive(
                &agent,
                &channel,
                &thread,
                &me.handle,
                None,
                core.interactive_timeout,
            )
            .await;
        // 러너가 막 물러났으면 서버는 아직 붙어 있는 줄 알고 그 러너에 열기를 보낸다. 그 러너가 답 없이 떨어졌을 때만 한 번 더
        // 연다(없으면 띄운다). 러너의 거절·시한 초과는 되풀이하지 않는다.
        if again || !matches!(out, InteractiveOutcome::NoRunner) {
            break out;
        }
        again = true;
        if let Some(r) = not_allowed_now(&core, &me, &agent).await {
            return r;
        }
    };
    let (sid, created) = match out {
        InteractiveOutcome::Opened {
            session_id,
            created,
        } => (session_id, created),
        InteractiveOutcome::NoRunner => return no_runner(),
        InteractiveOutcome::RunnerOutdated => {
            return json_err(
                StatusCode::CONFLICT,
                "runner_outdated",
                "러너가 인터랙티브 열기를 지원하지 않는 버전이다 — 러너를 업데이트해라",
            );
        }
        InteractiveOutcome::RunnerRejected(m) => {
            let m = m.unwrap_or_else(|| "러너가 인터랙티브 열기를 거절했다".into());
            return json_err(StatusCode::CONFLICT, "interactive_rejected", &m);
        }
        InteractiveOutcome::RunnerTimeout => {
            return json_err(
                StatusCode::GATEWAY_TIMEOUT,
                "runner_timeout",
                "러너가 제때 응답하지 않았다 — 러너 로그를 확인해라",
            );
        }
    };
    let Some(session) = core.link.relay().get_session(&sid) else {
        return json_err(
            StatusCode::GATEWAY_TIMEOUT,
            "runner_timeout",
            "러너가 세션을 등록하지 않았다 — 러너 로그를 확인해라",
        );
    };
    audit(
        &core,
        &parts,
        &me,
        "agent.interactive.opened",
        &agent,
        json!({ "sessionId": sid, "channelId": channel, "threadRootId": thread, "created": created }),
    )
    .await;
    let ticket = core.tickets.issue(AttachClaim {
        account_id: me.id,
        credential_hash: hash,
        session_id: sid,
        agent_id: agent,
    });
    json_ok(json!({ "ticket": ticket, "session": session }).to_string())
}

/// GET `/agent-attach?ticket=…[&mode=control]`.
pub async fn upgrade(
    State(core): State<Arc<RelayCore>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    ws: WebSocketUpgrade,
) -> Response {
    let origin = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let pairs = crate::directory::form_pairs(raw.as_deref().unwrap_or(""));
    let one = |key: &str| {
        let v: Vec<&String> = pairs
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v)
            .collect();
        (v.len() == 1).then(|| v[0].clone())
    };
    let ticket = one("ticket");
    let control = one("mode").as_deref() == Some("control");
    ws.max_message_size(MAX_VIEWER_FRAME)
        .max_frame_size(MAX_VIEWER_FRAME)
        .on_upgrade(crate::direct::carry_socket(move |socket| {
            run(core, socket, origin, ticket, control)
        }))
}

async fn close(mut socket: WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: Utf8Bytes::from_static(reason),
        })))
        .await;
}

fn next_id() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

async fn run(
    core: Arc<RelayCore>,
    socket: WebSocket,
    origin: Option<String>,
    ticket: Option<String>,
    control: bool,
) {
    // Origin 을 티켓 소모보다 먼저 — 거절할 연결이 1회용 티켓을 태우지 않게.
    if !origin_allowed(core.allowed_origins.as_deref(), origin.as_deref()) {
        return close(socket, 4403, "origin not allowed").await;
    }
    let Some(claim) = ticket.as_deref().and_then(|t| core.tickets.consume(t)) else {
        return close(socket, 4401, "unauthorized").await;
    };
    // 폰의 직접 연결은 자기 세션의 티켓만 쓴다. 4401 이 아니다 — 앱이 로그아웃으로 읽지 않게.
    if !crate::direct::carries(&claim.credential_hash) {
        return close(socket, 4403, "direct_session_mismatch").await;
    }
    let id = next_id();
    let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<&'static str>();
    core.lock_sockets().insert(
        id,
        Sock {
            credential_hash: claim.credential_hash.clone(),
            account_id: claim.account_id.clone(),
            agent_id: claim.agent_id.clone(),
            kill: kill_tx,
        },
    );
    let (vtx, mut vrx) = mpsc::unbounded_channel::<String>();
    let viewer = core
        .link
        .relay()
        .add_viewer(&claim.session_id, vtx, control);
    let (mut sink, mut stream, worker) = futures_split(
        socket,
        core.timing.send_timeout,
        WorkerGuard::new(&core.workers),
    );
    let mut ping = tokio::time::interval(core.timing.heartbeat);
    ping.tick().await;
    let mut answered = true;
    loop {
        tokio::select! {
            why = kill_rx.recv() => {
                match why {
                    Some(OWNER_CHANGED) => sink.close(4403, OWNER_CHANGED),
                    _ => sink.close(4401, "credential no longer valid"),
                }
                break;
            }
            f = vrx.recv() => match f {
                Some(t) => { if !sink.push(Message::Text(t.into())) { sink.close(1013, "lagged"); break; } }
                None => break,
            },
            _ = ping.tick() => {
                if !answered { break; }
                answered = false;
                if !sink.push(Message::Ping(Default::default())) { break; }
            },
            m = stream.recv() => match m {
                Some(Ok(Message::Pong(_))) => answered = true,
                Some(Ok(Message::Text(t))) => { viewer.handle_message(t.as_str()); }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let input_bytes = viewer.input_bytes();
    viewer.close();
    core.lock_sockets().remove(&id);
    // detach 도 남긴다 — 개입 사실은 입력 바이트 합 하나로만(내용 없음, base64 길이 산술).
    record_audit(
        &core.write,
        AuditEntry {
            action: "agent.detached",
            actor_id: Some(&claim.account_id),
            actor_handle: None,
            target: None,
            ip: None,
            detail: json!({ "sessionId": claim.session_id, "inputBytes": input_bytes }),
        },
    )
    .await;
    drop(sink);
    let mut worker = worker;
    if tokio::time::timeout(core.timing.send_timeout, &mut worker)
        .await
        .is_err()
    {
        worker.abort();
    }
}

/// 라우트 묶음. 아직 `main.rs` 에 붙이지 않는다(⑤ 한 스위치).
pub fn routes(
    core: Arc<RelayCore>,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let auth_layer = || axum::middleware::from_fn_with_state(auth.clone(), crate::auth::layer);
    let rest = Table::<Arc<RelayCore>>::new()
        .get("/agent-sessions", list)
        .post("/agent-sessions/interactive", interactive)
        .post("/agent-sessions/{id}/attach", attach)
        .post("/agent-sessions/{id}/cancel", cancel)
        .map(|r| {
            r.route_layer(auth_layer())
                .layer(axum::middleware::from_fn_with_state(
                    cors,
                    crate::cors::layer,
                ))
        });
    let t = Table::<Arc<RelayCore>>::new()
        .socket("/agent-attach", upgrade)
        .merge(rest)
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(core),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewers_of_a_changed_owner_are_dropped() {
        let sock = |account: &str, agent: &str| Sock {
            credential_hash: String::new(),
            account_id: account.into(),
            agent_id: agent.into(),
            kill: mpsc::unbounded_channel().0,
        };
        let socks: HashMap<u64, Sock> = [
            (1, sock("old", "a1")),
            (2, sock("new", "a1")),
            (3, sock("u", "ownerless")),
            (4, sock("u", "gone")),
            (5, sock("u", "a2")),
        ]
        .into();
        let owners: HashMap<String, Option<String>> = [
            ("a1".to_owned(), Some("new".to_owned())),
            ("ownerless".to_owned(), None),
            ("a2".to_owned(), Some("u".to_owned())),
        ]
        .into();
        let mut dropped = not_owner(&socks, &owners);
        dropped.sort_unstable();
        assert_eq!(dropped, [1, 3, 4]);
    }

    fn acct(id: &str, admin: bool) -> Account {
        Account {
            id: id.into(),
            handle: "h".into(),
            display_name: String::new(),
            kind: "human".into(),
            is_admin: admin,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    #[test]
    fn owner_verdict_matches_ts() {
        let me = acct("me", false);
        let adm = acct("me", true);
        assert_eq!(owner_verdict(&me, Some(Some("me".into()))), Verdict::Owner);
        assert_eq!(
            owner_verdict(&adm, Some(Some("me".into()))),
            Verdict::Owner,
            "소유자 판정이 admin 보다 먼저"
        );
        assert_eq!(owner_verdict(&adm, Some(Some("x".into()))), Verdict::Admin);
        assert_eq!(
            owner_verdict(&adm, None),
            Verdict::Admin,
            "없는 대상: admin 은 통과(라우트가 404)"
        );
        assert!(matches!(
            owner_verdict(&me, None),
            Verdict::Refused(StatusCode::NOT_FOUND, "not_found", _)
        ));
        assert!(
            matches!(owner_verdict(&me, Some(None)), Verdict::Refused(StatusCode::FORBIDDEN, _, m) if m.contains("no owner"))
        );
        assert!(matches!(
            owner_verdict(&me, Some(Some("x".into()))),
            Verdict::Refused(StatusCode::FORBIDDEN, "forbidden", _)
        ));
    }

    #[test]
    fn terminal_doors_are_owner_only_and_cancel_keeps_admin() {
        let refused = || Verdict::Refused(StatusCode::FORBIDDEN, "forbidden", "x");
        for door in [ATTACH_DOOR, INTERACTIVE_DOOR] {
            assert_eq!(admit(door, Verdict::Owner), Ok(()), "소유자는 된다");
            assert_eq!(
                admit(door, Verdict::Admin),
                Err((StatusCode::FORBIDDEN, "forbidden", "owner required")),
                "소유자가 아닌 admin 은 터미널을 열거나 붙지 못한다"
            );
            assert!(admit(door, refused()).is_err());
        }
        assert_eq!(admit(CANCEL_DOOR, Verdict::Owner), Ok(()));
        assert_eq!(
            admit(CANCEL_DOOR, Verdict::Admin),
            Ok(()),
            "admin 의 멈추기는 그대로 된다"
        );
        assert!(admit(CANCEL_DOOR, refused()).is_err());
        // 소유자이면서 admin 인 계정은 소유자 판정이 먼저라 터미널 문도 지난다.
        let adm = acct("me", true);
        assert_eq!(
            admit(ATTACH_DOOR, owner_verdict(&adm, Some(Some("me".into())))),
            Ok(())
        );
        assert!(admit(ATTACH_DOOR, owner_verdict(&adm, Some(Some("x".into())))).is_err());
        assert!(admit(INTERACTIVE_DOOR, owner_verdict(&adm, Some(None))).is_err());
    }

    #[test]
    fn visible_scope_hides_foreign_session_id() {
        let mut s = Session::new();
        for (k, v) in [
            ("sessionId", "s1"),
            ("agentAccountId", "a"),
            ("channelId", "c"),
            ("harness", "claude"),
            ("startedAt", "t"),
        ] {
            s.insert(k.into(), json!(v));
        }
        s.insert("threadRootId".into(), Value::Null);
        let theirs = activity_view(&s, false, None);
        assert!(
            theirs.get("sessionId").is_none(),
            "남의 세션 id 는 attach·cancel 손잡이라 싣지 않는다"
        );
        assert_eq!(theirs["owned"], json!(false));
        let mine = activity_view(&s, true, None);
        assert_eq!(mine["sessionId"], json!("s1"));
        assert!(mine.get("mode").is_none());
        assert!(mine.get("requested").is_none());
        // 내가 시킨 남의 에이전트 턴 — 멈출 수 있을 때만 id 가 실리고, 소유자 칸은 그대로 거짓이다.
        let can = activity_view(&s, false, Some(true));
        assert_eq!(
            (
                &can["owned"],
                &can["requested"],
                &can["canStop"],
                &can["sessionId"]
            ),
            (&json!(false), &json!(true), &json!(true), &json!("s1"))
        );
        let cannot = activity_view(&s, false, Some(false));
        assert_eq!(cannot["canStop"], json!(false));
        assert!(cannot.get("sessionId").is_none());
    }

    #[test]
    fn scope_param_is_exact() {
        assert!(wants_visible(Some("scope=visible")));
        assert!(
            !wants_visible(Some("scope=visible&scope=visible")),
            "배열이면 아니다(TS 와 같음)"
        );
        assert!(!wants_visible(Some("scope=all")));
        assert!(!wants_visible(None));
    }
}
