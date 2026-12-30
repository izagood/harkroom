//! 설정 변경의 승인 카드 — 판정이 「카드」인 부름([`super::setting_apply`])을 지정한 사람에게 묻고, 승인하면 적용한다. 표는 `setting_request`(328).
//!
//! - 카드 한 장이 부름 하나다. 세울 때 저장점 안에서 돌려 보고 되돌려([`Mode::Preview`]) 앞뒤 값과 해시를 얻는다.
//! - **승인은 지정한 사람의 로그인 세션이 [`approve_route`] 로만 한다.** 이 종류는 버튼 답·묶음·거울·글 승인 길이 허락하지 못한다
//!   ([`super::owner_ask::is_kind`]). 에이전트의 답은 어느 길로도 승인이 아니다. 거절은 예전 길이 받는다.
//! - 승인하면 한 트랜잭션에서: 지정이 살아 있나 → 요청 줄 잠금(기다리는 중일 때만) → 지금 값으로 다시 판정하며 적용 → 해시가 카드의 것과
//!   같나 → 기록·스레드 줄·카드 상태. 하나라도 다르면 모두 되돌리고 카드를 닫는다. 그래서 두 번 눌러도 한 번만 적용된다.
//! - 카드 글과 카드 데이터에는 값을 싣지 않는다. 지정한 사람의 앱만 [`detail_route`] 로 가린 값을 읽는다.
//! - 새 값이나 대상 이름을 가려야 하면 카드를 세우지 않는다 — 승인하는 사람이 볼 수 없는 것을 묻지 않는다.
//! - 해시는 가리지 않은 값으로 만든다. 요청 줄에만 두고, 허락 요청의 `target` 과 감사에는 적지 않는다(짧은 값을 맞혀 볼 수 있다).
//! - 지정을 거두면 [`close_of_delegate`] 가 같은 트랜잭션에서 그 지정의 카드를 닫는다.
//! - 다른 설정(풀·자동화·스킬)은 [`Ask`] 에 더하면 이 카드 길을 그대로 탄다.
use super::ask::{AskState, ok_json};
use super::ask_sync::announce_updated;
use super::attachment_store::LocalStorage;
use super::card_state::{CardClose, close_card_copy, terminal_refusal};
use super::decide_approve as da;
use super::decide_core as dc;
use super::decide_routes::{answer_card_with, human_session};
use super::leak_guard::LeakGuard;
use super::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, Rejection,
    channel_is_dm, iso_ms, now_ms, post_in_tx,
};
use super::msg_read::message_by_id;
use super::permission_card as pc;
use super::setting_apply::{
    Ask, Caller, Done, Job, Mode, Refused, Stop, after, lock_all, no, parse,
};
use super::setting_change::Veil;
use super::setting_judge::{Basis, CardWhy, DenyWhy, place, still};
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// `permission_request.kind`.
pub const KIND: &str = "setting";

/// 카드 길이 다른 모듈의 권한에 더해 쓰는 것.
pub const PRIVILEGES: &[(&str, &str)] =
    &[("setting_request", "SELECT"), ("setting_request", "INSERT")];

/// 한 스레드에서, 그리고 통틀어 한 에이전트가 기다리게 할 수 있는 카드.
const OPEN_IN_THREAD: i64 = 3;
const OPEN_TOTAL: i64 = 10;

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 표와 권한이 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

pub(super) fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

// ───────────────────────── 지우면 사라지는 것 ─────────────────────────

/// 하나를 센다. 세지 못하면 0 이 아니라 `null` 이다 — 저장점이라 실패해도 부른 트랜잭션은 산다.
async fn count(conn: &mut PgConnection, sql: &'static str, agent: &str) -> sqlx::Result<Value> {
    let mut sp = conn.begin().await?;
    let n: sqlx::Result<i64> = sqlx::query_scalar(sql)
        .bind(agent)
        .fetch_one(&mut *sp)
        .await;
    sp.rollback().await?;
    Ok(n.map_or(Value::Null, |n| json!(n)))
}

/// 이 에이전트를 부르는 자동화. 본문의 부름만 본다 — 팀·집합으로 부르는 것은 세지 않는다.
async fn callers(conn: &mut PgConnection, agent: &str) -> sqlx::Result<Vec<(String, String)>> {
    let handle: Option<String> =
        sqlx::query_scalar("select lower(handle) from account where id = $1::uuid")
            .bind(agent)
            .fetch_optional(&mut *conn)
            .await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "select owner_id::text, name, body from automation where deleted_at is null order by created_at, id",
    )
    .fetch_all(conn)
    .await?;
    let calls = |body: &str| {
        use super::mention_parse::{mentioned_handles, mentioned_ids};
        mentioned_ids(body)
            .iter()
            .any(|i| i.eq_ignore_ascii_case(agent))
            || handle
                .as_ref()
                .is_some_and(|h| mentioned_handles(body).contains(h))
    };
    Ok(rows
        .into_iter()
        .filter(|r| calls(&r.2))
        .map(|r| (r.0, r.1))
        .collect())
}

/// 에이전트를 지우면 함께 사라지거나 멈추는 것. 남의 자동화는 이름 없이 수만 준다.
pub(super) async fn losses(
    conn: &mut PgConnection,
    veil: &Veil,
    agent: &str,
    reader: &str,
) -> sqlx::Result<Value> {
    let mut out = Map::new();
    for (key, sql) in [
        (
            "memories",
            "select count(*) from agent_memory where account_id = $1::uuid",
        ),
        (
            "tokens",
            "select count(*) from pat where account_id = $1::uuid and revoked_at is null",
        ),
        (
            "secretGrants",
            "select count(*) from secret_grant where agent_id = $1::uuid and suspended_at is null",
        ),
        (
            "reservations",
            "select count(*) from agent_wake where account_id = $1::uuid and fired_at is null and canceled_at is null",
        ),
    ] {
        out.insert(key.into(), count(conn, sql, agent).await?);
    }
    let mut sp = conn.begin().await?;
    let found = callers(&mut sp, agent).await;
    sp.rollback().await?;
    let automations = found.map_or(Value::Null, |rows| {
        let (mine, others): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.0 == reader);
        let names: Vec<String> = mine
            .into_iter()
            .map(|r| match veil.hides(&json!(r.1)) {
                true => "•••".into(),
                false => r.1,
            })
            .collect();
        json!({ "names": names, "others": others.len() })
    });
    out.insert("automations".into(), automations);
    Ok(Value::Object(out))
}

// ───────────────────────── 카드 세우기 ─────────────────────────

const CARD_BODY: &str = "권한 요청 · 하크룸 설정 변경을 승인받으려 한다";

fn card_meta(basis: &Basis, now: &str, expires: &str) -> Map<String, Value> {
    let Value::Object(m) = json!({
        "kind": "ask",
        "ask": {
            "options": [
                { "id": "approve_once", "label": "승인" },
                { "id": "deny", "label": "거절" },
            ],
            "to": { "kind": "human" },
            "prompt": "하크룸 설정 변경을 승인받으려 한다",
        },
        "permissionRequest": {
            "requestId": "", "agentId": basis.agent, "ownerAccountId": basis.granted_by,
            "kind": KIND, "target": "", "channelId": basis.channel, "warnings": [], "reason": "",
            "requestedAt": now, "expiresAt": expires,
        },
    }) else {
        return Map::new();
    };
    m
}

/// 같은 스레드에 기다리는 같은 카드 · 한 시간 안에 거절된 같은 변경 · 이 스레드에서 기다리는 수 · 통틀어 기다리는 수.
const STANDING_SQL: &str = "select \
       (array_agg(p.card_message_id::text) filter (where p.status = 'pending' and p.expires_at > now() \
          and s.thread_root_id = $3::uuid and s.digest = $2 and s.delegate_id = $4::uuid))[1], \
       coalesce(bool_or(p.status = 'denied' and p.decided_at > now() - interval '1 hour' and s.digest = $2), false), \
       count(*) filter (where p.status = 'pending' and p.expires_at > now() and s.thread_root_id = $3::uuid), \
       count(*) filter (where p.status = 'pending' and p.expires_at > now()) \
     from setting_request s join permission_request p on p.id = s.request_id where s.agent_id = $1::uuid";

const INSERT_SQL: &str = "insert into setting_request \
        (request_id, agent_id, delegate_id, granted_by, channel_id, thread_root_id, cause_message_id, changes, digest, detail) \
     values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, $7::uuid, $8, $9, $10)";

struct Raise {
    who: Caller,
    asks: Vec<Ask>,
    guard: Option<Arc<LeakGuard>>,
    at: (String, String),
    now: String,
    expires: String,
    out: Mutex<Option<Refused>>,
}

impl std::fmt::Debug for Raise {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Raise").finish_non_exhaustive()
    }
}

impl Raise {
    async fn work(
        &self,
        conn: &mut PgConnection,
        message: &str,
        notified: &HashSet<String>,
    ) -> Result<(), Stop> {
        lock_all(conn, &self.asks).await?;
        if place(conn, &self.who.turn()).await?.as_ref() != Some(&self.at) {
            return Err(no(DenyWhy::NoTurn.code()));
        }
        // 같은 에이전트의 부름이 나란히 와도 상한과 「같은 카드 하나」를 지킨다.
        sqlx::query("select pg_advisory_xact_lock(hashtext('setting_card'), hashtext($1))")
            .bind(&self.who.me.id)
            .execute(&mut *conn)
            .await?;
        let mut sp = conn.begin().await?;
        let ran = Job::run(
            &mut sp,
            &self.who,
            self.guard.as_deref(),
            Mode::Preview,
            &self.asks,
        )
        .await;
        sp.rollback().await?;
        let job = ran?;
        let Some(basis) = &job.basis else {
            return Err(no("internal"));
        };
        if job.whys.is_empty() {
            // 처음 판정과 지금 사이에 카드감이 아니게 됐다 — 다시 부르면 바로 적용된다.
            return Err(no("try_again"));
        }
        if job.hidden {
            return Err(no("secret_in_value"));
        }
        let digest = job.digest();
        let (same, denied, here, total): (Option<String>, bool, i64, i64) =
            sqlx::query_as(STANDING_SQL)
                .bind(&basis.agent)
                .bind(&digest)
                .bind(&basis.thread)
                .bind(&basis.delegate)
                .fetch_one(&mut *conn)
                .await?;
        if same.is_some() {
            return Err(Stop::No(Refused {
                card: same,
                ..Refused::new("needs_approval")
            }));
        }
        if denied {
            return Err(no("denied"));
        }
        if here >= OPEN_IN_THREAD || total >= OPEN_TOTAL {
            return Err(no("too_many_cards"));
        }
        let target = format!("{KIND}:{}", job.done.batch);
        let id: String = sqlx::query_scalar(pc::REQUEST_INSERT_SQL)
            .bind(&basis.agent)
            .bind(KIND)
            .bind(&target)
            .bind("")
            .bind(Vec::<String>::new())
            .bind(&basis.channel)
            .bind(&basis.thread)
            .bind(&self.now)
            .bind(&self.expires)
            .bind(None::<&str>)
            .bind(None::<&str>)
            .fetch_one(&mut *conn)
            .await?;
        let whys: Vec<&str> = job.whys.iter().map(|w| CardWhy::code(*w)).collect();
        let detail = json!({ "why": whys, "changes": job.shown, "losses": job.done.losses, "pausedSecretGrants": job.done.paused });
        let changes: Vec<Value> = self.asks.iter().map(Ask::to_json).collect();
        sqlx::query(INSERT_SQL)
            .bind(&id)
            .bind(&basis.agent)
            .bind(&basis.delegate)
            .bind(&basis.granted_by)
            .bind(&basis.channel)
            .bind(&basis.thread)
            .bind(&basis.cause)
            .bind(json!(changes))
            .bind(&digest)
            .bind(detail)
            .execute(&mut *conn)
            .await?;
        sqlx::query(da::APPROVE_UPDATE_CARD)
            .bind(message)
            .bind(json!({ "requestId": id }).to_string())
            .execute(&mut *conn)
            .await?;
        sqlx::query(pc::LINK_CARD_SQL)
            .bind(&id)
            .bind(message)
            .execute(&mut *conn)
            .await?;
        sqlx::query(pc::REQUEST_AUDIT_SQL)
            .bind(&basis.agent)
            .bind(&basis.agent)
            .bind(pc::request_audit_detail(
                &id,
                KIND,
                &target,
                &[],
                &basis.channel,
                &basis.thread,
            ))
            .execute(&mut *conn)
            .await?;
        if !notified.contains(&basis.granted_by) {
            sqlx::query(pc::enqueue_ask_push_sql())
                .bind(&basis.granted_by)
                .bind(message)
                .execute(conn)
                .await?;
        }
        Ok(())
    }
}

/// 거절이면 글까지 되돌리게 한다. DB 오류는 그대로 올린다.
fn rejected(s: Stop) -> sqlx::Result<(Refused, Rejection)> {
    match s {
        Stop::Db(e) => Err(e),
        Stop::No(r) => {
            let rejection = Rejection {
                status: 409,
                code: r.code.into(),
                message: String::new(),
            };
            Ok((r, rejection))
        }
    }
}

impl BeforeCommit for Raise {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        notified: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let Err(s) = self.work(tx, message_id, notified).await else {
                return Ok(None);
            };
            let (r, rejection) = rejected(s)?;
            *self.out.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
            Ok(Some(rejection))
        })
    }
}

/// 카드를 세운다. `first` 는 바로 적용하려다 받은 `needs_approval` 이고, 돌려주는 것은 에이전트에게 줄 답이다(세웠으면 `card` 가 찬다).
pub(super) async fn raise(
    st: &PostState,
    guard: Option<Arc<LeakGuard>>,
    who: Caller,
    asks: Vec<Ask>,
    first: Refused,
) -> sqlx::Result<Refused> {
    let mut conn = st.write.acquire().await?;
    let at = place(&mut conn, &who.turn()).await?;
    let basis = match super::setting_judge::ground(&mut conn, &who.turn()).await? {
        Ok(b) => b,
        Err(d) => return Ok(Refused::new(d.code())),
    };
    drop(conn);
    let Some(at) = at else {
        return Ok(Refused::new(DenyWhy::NoTurn.code()));
    };
    let audience = super::audience::audience_for(&st.write, &at.0)
        .await?
        .to_json();
    let is_dm = channel_is_dm(&st.write, &at.0).await?;
    let ms = now_ms();
    let (now, expires) = (iso_ms(ms), iso_ms(ms + pc::PERMISSION_REQUEST_TTL_MS));
    let input = PostBody {
        body: format!(
            "{CARD_BODY}\n내용은 이 에이전트에게 설정 변경을 맡긴 사람만 카드에서 본다. 내용이 안 보이면 앱을 업데이트해야 한다."
        ),
        attachment_ids: Vec::new(),
        thread_root: Some(at.1.clone()),
        also_in_channel: false,
    };
    let (me, cause) = (who.me.id.clone(), who.cause.clone());
    let meta = card_meta(&basis, &now, &expires);
    let hook = Raise {
        who,
        asks,
        guard,
        at: at.clone(),
        now,
        expires,
        out: Mutex::new(None),
    };
    let origin = Origin {
        // 원인을 이어야 이 카드의 답으로 깬 턴이 처음 시킨 사람을 잃지 않는다.
        chain_cause: Some(&cause),
        meta,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&hook),
        ..Origin::default()
    };
    let out = post_in_tx(
        st, &at.0, &me, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let stopped = hook.out.lock().unwrap_or_else(|p| p.into_inner()).take();
    Ok(match (out, stopped) {
        (Outcome::Posted { row, .. }, None) => {
            let row: Value =
                serde_json::from_str(&row).map_err(|e| sqlx::Error::Decode(e.into()))?;
            Refused {
                card: row["id"].as_str().map(str::to_owned),
                ..first
            }
        }
        (_, Some(r)) if r.code == "needs_approval" => Refused {
            card: r.card,
            ..first
        },
        (_, Some(r)) => r,
        _ => Refused::new("thread_unavailable"),
    })
}

// ───────────────────────── 정하는 사람의 길 ─────────────────────────

const ROW_SQL: &str = "select s.request_id::text, s.agent_id::text, s.delegate_id::text, s.granted_by::text, \
            s.channel_id::text, s.thread_root_id::text, s.cause_message_id::text, s.changes, s.digest, s.detail \
       from permission_request p join setting_request s on s.request_id = p.id \
       join message m on m.id = p.card_message_id and m.deleted_at is null \
      where p.card_message_id = $1::uuid";

struct Row {
    request: String,
    basis: Basis,
    changes: Value,
    digest: String,
    detail: Value,
}

/// 이 사람이 정하는 카드. 남의 카드와 없는 카드를 가르지 않는다.
async fn mine(pool: &PgPool, card: &str, actor: &str) -> sqlx::Result<Option<Row>> {
    use sqlx::Row as _;
    if !is_zod_uuid(card) {
        return Ok(None);
    }
    let Some(r) = sqlx::query(ROW_SQL).bind(card).fetch_optional(pool).await? else {
        return Ok(None);
    };
    let row = Row {
        request: r.try_get(0)?,
        basis: Basis {
            agent: r.try_get(1)?,
            delegate: r.try_get(2)?,
            granted_by: r.try_get(3)?,
            channel: r.try_get(4)?,
            thread: r.try_get(5)?,
            cause: r.try_get(6)?,
        },
        changes: r.try_get(7)?,
        digest: r.try_get(8)?,
        detail: r.try_get(9)?,
    };
    Ok((row.basis.granted_by == actor).then_some(row))
}

pub struct CardState {
    pub ask: AskState,
    pub post: PostState,
    pub storage: LocalStorage,
    pub guard: Option<Arc<LeakGuard>>,
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    no_store(json_err(status, code, message))
}

fn not_yours() -> Response {
    refuse(
        StatusCode::FORBIDDEN,
        "forbidden",
        "only the person who let this agent change settings, signed in to the app, can do this",
    )
}

/// 지정한 사람이 지금도 그 에이전트의 소유자인가.
async fn still_owner(pool: &PgPool, basis: &Basis) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "select exists (select 1 from agent_config where account_id = $1::uuid and owner_account_id = $2::uuid)",
    )
    .bind(&basis.agent)
    .bind(&basis.granted_by)
    .fetch_one(pool)
    .await
}

/// `GET /setting-approvals/{messageId}` — 카드의 내용(가린 값). 지정한 사람의 로그인 세션에만, 아직 그 에이전트의 소유자일 때만 답한다.
async fn detail_route(
    State(st): State<Arc<CardState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(card): Path<String>,
) -> Response {
    if !human_session(&me, &auth) {
        return not_yours();
    }
    match mine(&st.post.write, &card, &me.id).await {
        Err(e) => internal(e),
        Ok(None) => not_yours(),
        Ok(Some(r)) => {
            match still_owner(&st.post.write, &r.basis).await {
                Ok(true) => {}
                Ok(false) => return not_yours(),
                Err(e) => return internal(e),
            }
            let mut v = r.detail;
            v["requestId"] = json!(r.request);
            v["digest"] = json!(r.digest);
            no_store(ok_json(v.to_string()))
        }
    }
}

struct Approve {
    who: Caller,
    actor: String,
    card: String,
    row: Row,
    asks: Vec<Ask>,
    guard: Option<Arc<LeakGuard>>,
    out: Mutex<Option<Result<Done, Refused>>>,
}

impl std::fmt::Debug for Approve {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Approve").finish_non_exhaustive()
    }
}

impl Approve {
    async fn work(&self, conn: &mut PgConnection, message: &str) -> Result<Done, Stop> {
        let basis = &self.row.basis;
        lock_all(conn, &self.asks).await?;
        // 거두기는 지정 줄 → 요청 줄 순서로 잠근다. 여기도 같은 순서다.
        let live = still(conn, basis).await?;
        let Some(locked) = dc::lock_request(conn, &self.row.request).await? else {
            return Err(no("card_gone"));
        };
        if locked.status != "pending" {
            return Err(no(
                terminal_refusal(&locked.status).map_or("already_decided", |t| t.code)
            ));
        }
        if locked.expired {
            return Err(no("request_expired"));
        }
        if !live {
            return Err(no(DenyWhy::NotDelegate.code()));
        }
        let job = Job::run(
            conn,
            &self.who,
            self.guard.as_deref(),
            Mode::Approved(basis.clone()),
            &self.asks,
        )
        .await?;
        if job.digest() != self.row.digest {
            return Err(no(CHANGED));
        }
        let (now, now_iso, _, _): (String, String, String, String) = sqlx::query_as(da::TIMES)
            .bind(da::COMMAND_GRANT_TTL)
            .fetch_one(&mut *conn)
            .await?;
        sqlx::query(da::APPROVE_UPDATE_REQUEST)
            .bind(&self.row.request)
            .bind(&self.actor)
            .bind(&now)
            .bind(None::<&str>)
            .bind(None::<&str>)
            .execute(&mut *conn)
            .await?;
        sqlx::query(da::APPROVE_UPDATE_CARD)
            .bind(&self.card)
            .bind(
                json!({ "status": "granted", "decidedAt": now_iso, "decidedBy": self.actor, "decidedByOwner": true })
                    .to_string(),
            )
            .execute(&mut *conn)
            .await?;
        sqlx::query(da::APPROVE_AUDIT)
            .bind(&self.actor)
            .bind(&basis.agent)
            .bind(
                crate::direct::audit_detail(json!({
                    "requestId": self.row.request, "kind": KIND, "channelId": basis.channel,
                    "batchId": job.done.batch, "asOwner": true,
                }))
                .to_string(),
            )
            .execute(&mut *conn)
            .await?;
        job.write_line(conn, message).await?;
        Ok(job.done)
    }
}

impl BeforeCommit for Approve {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _: &'a HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let (out, rejection) = match self.work(tx, message_id).await {
                Ok(d) => (Ok(d), None),
                Err(s) => {
                    let (r, rejection) = rejected(s)?;
                    (Err(r), Some(rejection))
                }
            };
            *self.out.lock().unwrap_or_else(|p| p.into_inner()) = Some(out);
            Ok(rejection)
        })
    }
}

/// 카드를 세운 뒤 값·대상·권한이 바뀌었다.
const CHANGED: &str = "settings_changed";

async fn agent_account(pool: &PgPool, id: &str) -> sqlx::Result<Option<Account>> {
    let row: Option<(String, String, bool, String)> = sqlx::query_as(
        "select handle, display_name, is_admin, role from account where id = $1::uuid and deleted_at is null",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(handle, display_name, is_admin, role)| Account {
        id: id.to_owned(),
        handle,
        display_name,
        kind: "agent".into(),
        is_admin,
        role,
        status: String::new(),
        status_text: None,
        avatar_attachment_id: None,
    }))
}

/// 승인한 변경을 적용한다. 카드에 답을 적는 일까지 한다 — 요청이 끊겨도 끝까지 간다.
async fn approve(
    st: Arc<CardState>,
    human: Account,
    card: String,
    row: Row,
) -> sqlx::Result<Result<(), Refused>> {
    let pool = &st.post.write;
    let basis = row.basis.clone();
    let request = row.request.clone();
    let asks = parse(&json!({ "changes": row.changes }));
    let agent = agent_account(pool, &basis.agent).await?;
    let (Ok(asks), Some(agent)) = (asks, agent) else {
        close(pool, &request, "changed", &human.id).await?;
        return Ok(Err(Refused::new(CHANGED)));
    };
    let hook = Approve {
        who: Caller {
            me: agent.clone(),
            operator: String::new(),
            cause: basis.cause.clone(),
        },
        actor: human.id.clone(),
        card: card.clone(),
        row,
        asks,
        guard: st.guard.clone(),
        out: Mutex::new(None),
    };
    let input = PostBody {
        body: "설정을 바꿨습니다".into(),
        attachment_ids: Vec::new(),
        thread_root: Some(basis.thread.clone()),
        also_in_channel: false,
    };
    let audience = super::audience::audience_for(pool, &basis.channel)
        .await?
        .to_json();
    let is_dm = channel_is_dm(pool, &basis.channel).await?;
    let origin = Origin {
        system: true,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&hook),
        ..Origin::default()
    };
    let out = post_in_tx(
        &st.post,
        &basis.channel,
        &agent.id,
        true,
        &input,
        None,
        &audience,
        is_dm,
        &origin,
    )
    .await?;
    let posted = matches!(out, Outcome::Posted { .. });
    let got = hook.out.lock().unwrap_or_else(|p| p.into_inner()).take();
    let mut done = match (posted, got) {
        (true, Some(Ok(done))) => done,
        (false, Some(Err(r))) => {
            return Ok(Err(match r.code {
                // 스위치를 다시 켜면 이어서 정할 수 있고, 끝난 카드는 이미 닫혔다.
                "setting_change_off" | "already_decided" | "request_expired" | "superseded"
                | "pr_closed" | "card_gone" => r,
                "not_delegate" => {
                    close(pool, &request, "revoked", &human.id).await?;
                    r
                }
                _ => {
                    close(pool, &request, "changed", &human.id).await?;
                    Refused::new(CHANGED)
                }
            }));
        }
        _ => return Ok(Err(Refused::new("thread_unavailable"))),
    };
    let removed = done.removed.take();
    after(&st.post, &agent, &done).await;
    if let Some((id, removed)) = removed {
        super::agent_delete::after_delete(pool, &st.storage, &id, &human.handle, &removed).await;
    }
    // 적용은 커밋됐다 — 카드에 답을 적어 에이전트를 깨운다.
    if let Err(e) = answer_card_with(&st.ask, &card, &human.id, "approve_once").await {
        eprintln!(
            "core: setting approval applied but the card answer failed ({})",
            crate::db_trace::kind(&e)
        );
    }
    Ok(Ok(()))
}

/// `POST /setting-approvals/{messageId}/approve` `{ "digest": "…" }` — 화면에 보인 변경을 승인한다.
async fn approve_route(
    State(st): State<Arc<CardState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(card): Path<String>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let parsed = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v,
        Err(r) => return r,
    };
    if !human_session(&me, &auth) {
        return not_yours();
    }
    let row = match mine(&st.post.write, &card, &me.id).await {
        Ok(Some(r)) => r,
        Ok(None) => return not_yours(),
        Err(e) => return internal(e),
    };
    let shown = parsed
        .as_ref()
        .and_then(|v| v.get("digest"))
        .and_then(Value::as_str);
    if shown != Some(row.digest.as_str()) {
        return refuse(
            StatusCode::CONFLICT,
            "content_changed",
            "send the digest of the details that were shown",
        );
    }
    let job = approve(st.clone(), me, card.clone(), row);
    match super::agent_disable::detached(job).await {
        Some(Ok(Ok(()))) => match message_by_id(&st.post.write, &card).await {
            Ok(row) => no_store(ok_json(row.unwrap_or_else(|| "null".to_owned()))),
            Err(e) => internal(e),
        },
        Some(Ok(Err(r))) => refuse(StatusCode::CONFLICT, r.code, "nothing was applied"),
        Some(Err(e)) => internal(e),
        None => internal(sqlx::Error::WorkerCrashed),
    }
}

// ───────────────────────── 닫기 ─────────────────────────

const CLOSE_SQL: &str = "update permission_request set status = 'obsolete', decided_at = now() \
      where id = $1::uuid and status = 'pending' returning card_message_id::text";

pub(super) async fn close_in(
    conn: &mut PgConnection,
    request: &str,
    reason: &str,
    actor: &str,
) -> sqlx::Result<()> {
    let card: Option<Option<String>> = sqlx::query_scalar(CLOSE_SQL)
        .bind(request)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(Some(card)) = card {
        let close = CardClose::Obsolete { reason, actor };
        close_card_copy(conn, &card, close, &iso_ms(now_ms()), true).await?;
        announce_updated(conn, &card).await?;
    }
    Ok(())
}

async fn close(pool: &PgPool, request: &str, reason: &str, actor: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    close_in(&mut tx, request, reason, actor).await?;
    tx.commit().await
}

/// 지정이 끝났다 — 그 지정으로 기다리던 카드를 모두 닫는다. 지정 줄을 닫은 트랜잭션에서 부른다.
pub(super) async fn close_of_delegate(
    conn: &mut PgConnection,
    delegate: &str,
    actor: &str,
) -> sqlx::Result<()> {
    if !ready() {
        return Ok(());
    }
    let open: Vec<String> = sqlx::query_scalar(
        "select p.id::text from setting_request s join permission_request p on p.id = s.request_id \
          where s.delegate_id = $1::uuid and p.status = 'pending' order by p.id",
    )
    .bind(delegate)
    .fetch_all(&mut *conn)
    .await?;
    for request in open {
        close_in(conn, &request, "revoked", actor).await?;
    }
    Ok(())
}

pub fn routes(
    st: CardState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<CardState>>::new()
        .get("/setting-approvals/{messageId}", detail_route)
        .post("/setting-approvals/{messageId}/approve", approve_route)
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
