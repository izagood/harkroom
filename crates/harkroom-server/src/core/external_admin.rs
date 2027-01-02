//! 외부 실행 에이전트 관리 — 만들기·봇 토큰·웹훅 주소와 키·채널 허용·켜고 끄기·연결 확인.
//!
//! - 로그인한 사람(owner·admin)만. 에이전트·오퍼레이터·토큰으로 온 요청은 403 이다. 만든 사람이 소유자다.
//! - 남의 봇에는 끄기·토큰 폐기·채널 거두기만 된다.
//! - 봇을 바꾸는 일은 모두 봇 줄을 먼저 `for update` 로 잠근다. 허용과 봇 초대는 같은 트랜잭션이다.
//! - 토큰 원문은 만든 응답에 한 번만 나간다. 웹훅 주소와 키는 봉인해 넣고 호스트만 보여 준다. 응답·감사·로그에 비밀은 없다.
//! - 전체 스위치가 꺼져 있으면 모두 404 다(화면이 이것으로 숨는다).
use super::agent_create::check_body;
use super::channel_members::{tell_added, tell_dropped};
use super::external_agent::{BOT_PATH, can, lock_bot, new_token, on};
use super::external_live::{QUEUED, new_event_id};
use super::external_seal::WebhookBox;
use super::external_write::lock_channel;
use super::msg_post::PostState;
use super::msg_read::{is_uuid, visible_sql};
use crate::auth::{Account, Auth, Via, hash_token};
use crate::directory::{internal, json_err};
use crate::trust_proxy::TrustProxy;
use crate::write::{AuditEntry, Body, record_audit};
use crate::writes_settings::{body_then, ip_of};
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;

pub const ADMIN_PRIVILEGES: &[(&str, &str)] = &[
    ("account", "SELECT"),
    ("account.handle", "INSERT"),
    ("account.display_name", "INSERT"),
    ("account.kind", "INSERT"),
    ("agent_config", "SELECT"),
    ("agent_config", "INSERT"),
    ("handle_group", "SELECT"),
    ("agent_team", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("channel_member", "INSERT"),
    ("channel_member", "DELETE"),
    ("message", "SELECT"),
    ("external_agent", "SELECT"),
    ("external_agent", "INSERT"),
    ("external_agent.state", "UPDATE"),
    ("external_agent.paused_reason", "UPDATE"),
    ("external_agent.webhook_url_sealed", "UPDATE"),
    ("external_agent.webhook_key_sealed", "UPDATE"),
    ("external_agent.webhook_host", "UPDATE"),
    ("external_agent.webhook_version", "UPDATE"),
    ("external_agent.consecutive_failures", "UPDATE"),
    ("external_agent.updated_at", "UPDATE"),
    ("external_agent_token", "SELECT"),
    ("external_agent_token", "INSERT"),
    ("external_agent_token.revoked_at", "UPDATE"),
    ("external_agent_channel", "SELECT"),
    ("external_agent_channel", "INSERT"),
    ("external_agent_channel.ended_at", "UPDATE"),
    ("external_delivery", "SELECT"),
    ("external_delivery", "INSERT"),
    ("audit_log", "INSERT"),
    ("event_outbox", "INSERT"),
];

const MAX_TOKENS: i64 = 2;
const MAX_URL: usize = 2048;
const MAX_KEY: usize = 4096;

pub struct AdminState {
    pub post: PostState,
    pub seal: Arc<WebhookBox>,
    pub trust: Arc<TrustProxy>,
    /// 서버의 공개 주소(`HARKROOM_PUBLIC_URL`) — 봇 입구 주소를 이것으로 만든다.
    pub public_url: Option<String>,
}

type Refused = Box<Response>;
type Res<T> = Result<T, Refused>;

fn no(status: StatusCode, code: &str, msg: &str) -> Refused {
    Box::new(json_err(status, code, msg))
}

fn db(e: sqlx::Error) -> Refused {
    Box::new(internal(e))
}

fn invalid(what: &str) -> Refused {
    no(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &format!("{what}: invalid"),
    )
}

fn missing() -> Refused {
    no(StatusCode::NOT_FOUND, "not_found", "no such external agent")
}

fn created(v: &Value) -> Response {
    reply(StatusCode::CREATED, v)
}

fn reply(status: StatusCode, v: &Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        v.to_string(),
    )
        .into_response()
}

fn done(r: Res<Response>) -> Response {
    r.unwrap_or_else(|e| *e)
}

/// 요청을 읽고 부른 사람을 본다.
struct Call {
    me: Account,
    body: Body,
    ip: Option<String>,
}

async fn open(st: &AdminState, req: Request) -> Res<Call> {
    if !on() {
        return Err(no(StatusCode::NOT_FOUND, "not_found", "no such route"));
    }
    let (body, crate::auth::RequireAccount(me, _), parts) =
        body_then::<crate::auth::RequireAccount>(req)
            .await
            .map_err(Box::new)?;
    let session = parts
        .extensions
        .get::<Auth>()
        .is_some_and(|a| a.via == Some(Via::Session));
    if !session || me.kind != "human" || !matches!(me.role.as_str(), "owner" | "admin") {
        return Err(no(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a signed-in owner or admin can manage external agents",
        ));
    }
    let ip = ip_of(&parts, &st.trust);
    Ok(Call { me, body, ip })
}

fn fields(b: &Body) -> Res<&Map<String, Value>> {
    match b {
        Body::Json(Value::Object(m)) => Ok(m),
        _ => Err(invalid("body")),
    }
}

fn text<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    m.get(k).and_then(Value::as_str)
}

impl AdminState {
    fn pool(&self) -> &PgPool {
        &self.post.write
    }

    async fn audit(&self, c: &Call, action: &str, agent: &str, detail: Value) {
        record_audit(
            self.pool(),
            AuditEntry {
                action,
                actor_id: Some(&c.me.id),
                actor_handle: Some(&c.me.handle),
                target: Some(agent),
                ip: c.ip.as_deref(),
                detail,
            },
        )
        .await;
    }

    /// 살아 있는 외부 봇의 소유자. `mine` 이면 소유자 본인이어야 한다.
    async fn check(&self, c: &Call, id: &str, mine: bool) -> Res<()> {
        if !is_uuid(id) {
            return Err(missing());
        }
        let owner: Option<Option<String>> = sqlx::query_scalar(
            "select c.owner_account_id::text from external_agent e join agent_config c on c.account_id = e.account_id \
               join account a on a.id = e.account_id where e.account_id = $1::uuid and a.deleted_at is null",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await
        .map_err(db)?;
        let owner = owner.ok_or_else(missing)?;
        if mine && owner.as_deref() != Some(c.me.id.as_str()) {
            return Err(no(
                StatusCode::FORBIDDEN,
                "not_owner",
                "only the owner of this external agent can do this",
            ));
        }
        Ok(())
    }

    async fn view(&self, me: &str, id: &str) -> Res<Value> {
        self.views(me, Some(id)).await?.pop().ok_or_else(missing)
    }

    async fn views(&self, me: &str, id: Option<&str>) -> Res<Vec<Value>> {
        let rows: Vec<String> = sqlx::query_scalar(VIEW_SQL)
            .bind(id)
            .bind(me)
            .fetch_all(self.pool())
            .await
            .map_err(db)?;
        let url = self
            .public_url
            .as_deref()
            .map(|u| format!("{}{}", u.trim_end_matches('/'), BOT_PATH));
        rows.iter()
            .map(|r| {
                let mut v: Value =
                    serde_json::from_str(r).map_err(|e| db(sqlx::Error::Decode(e.into())))?;
                v["botUrl"] = json!(url);
                Ok(v)
            })
            .collect()
    }

    async fn shown(&self, c: &Call, id: &str) -> Res<Response> {
        Ok(reply(StatusCode::OK, &self.view(&c.me.id, id).await?))
    }
}

/// 비밀 칸(봉인문·토큰 해시)은 고르지 않는다.
const VIEW_SQL: &str = "select json_build_object( \
    'id', a.id, 'handle', a.handle, 'displayName', a.display_name, 'ownerAccountId', c.owner_account_id, \
    'state', e.state, 'pausedReason', e.paused_reason, 'webhookHost', e.webhook_host, \
    'canManage', coalesce(c.owner_account_id = $2::uuid, false), \
    'tokens', coalesce((select json_agg(json_build_object('id', t.id, 'createdAt', t.created_at, 'expiresAt', t.expires_at, \
                                          'lastUsedAt', t.last_used_at) order by t.created_at) \
                 from external_agent_token t where t.agent_id = a.id and t.revoked_at is null and t.expires_at > now()), '[]'::json), \
    'channel', (select json_build_object('channelId', x.channel_id, 'name', h.name, 'allowedAt', x.allowed_at) \
                 from external_agent_channel x join channel h on h.id = x.channel_id where x.agent_id = a.id and x.ended_at is null), \
    'lastSuccessAt', (select max(d.answered_at) from external_delivery d where d.agent_id = a.id), \
    'lastFailureAt', f.created_at, 'lastFailureReason', f.reason, \
    'test', (select json_build_object('eventId', d.event_id, 'status', d.status, 'reason', d.reason, 'createdAt', d.created_at, \
                                      'answeredAt', d.answered_at) \
               from external_delivery d where d.agent_id = a.id and d.kind = 'test' order by d.created_at desc limit 1))::text \
  from external_agent e join account a on a.id = e.account_id and a.deleted_at is null \
  join agent_config c on c.account_id = a.id \
  left join lateral (select d.created_at, coalesce(d.reason, d.status) as reason from external_delivery d \
                      where d.agent_id = a.id and d.status in ('failed', 'no_answer') order by d.created_at desc limit 1) f on true \
 where $1::uuid is null or a.id = $1::uuid order by a.handle";

type St = State<Arc<AdminState>>;

async fn list(State(st): St, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            let agents = st.views(&c.me.id, None).await?;
            Ok(reply(StatusCode::OK, &json!({ "agents": agents })))
        }
        .await,
    )
}

async fn get(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, false).await?;
            st.shown(&c, &id).await
        }
        .await,
    )
}

/// 계정·설정·봇 줄을 한 트랜잭션에서 만든다 — 중간 모양(외부 실행으로 정해지기 전의 계정)이 남지 않는다.
async fn create_bot(
    pool: &PgPool,
    handle: &str,
    display: &str,
    owner: &str,
) -> sqlx::Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let taken: bool = sqlx::query_scalar(
        "select exists (select 1 from account where lower(handle) = lower($1)) \
             or exists (select 1 from handle_group where lower(handle) = lower($1)) \
             or exists (select 1 from agent_team where lower(name) = lower($1))",
    )
    .bind(handle)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Ok(None);
    }
    let id: String = match sqlx::query_scalar(
        "insert into account (handle, display_name, kind) values ($1, $2, 'agent') returning id::text",
    )
    .bind(handle)
    .bind(display)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505") => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    sqlx::query(
        "insert into agent_config (account_id, owner_account_id, execution, invoke_scope, credential_scope, trust_siblings) \
         values ($1::uuid, $2::uuid, 'external', 'owner', 'none', false)",
    )
    .bind(&id)
    .bind(owner)
    .execute(&mut *tx)
    .await?;
    sqlx::query("insert into external_agent (account_id, created_by) values ($1::uuid, $2::uuid)")
        .bind(&id)
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(id))
}

async fn create(State(st): St, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            let m = fields(&c.body)?;
            // 이름 규칙은 보통 에이전트와 같다. 그 밖의 칸은 받지 않는다.
            let only: Map<String, Value> = m
                .iter()
                .filter(|(k, _)| matches!(k.as_str(), "handle" | "displayName"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if check_body(&only).is_err() {
                return Err(invalid("handle or displayName"));
            }
            let (handle, display) = (
                text(m, "handle").unwrap_or_default(),
                text(m, "displayName").unwrap_or_default(),
            );
            let id = create_bot(st.pool(), handle, display, &c.me.id)
                .await
                .map_err(db)?
                .ok_or_else(|| {
                    no(
                        StatusCode::CONFLICT,
                        "handle_taken",
                        "this handle is already taken",
                    )
                })?;
            st.audit(
                &c,
                "external_agent.created",
                &id,
                json!({ "handle": handle }),
            )
            .await;
            Ok(created(&st.view(&c.me.id, &id).await?))
        }
        .await,
    )
}

/// https 이고 이름·비밀번호가 없는 주소. 사설 주소인지는 보낼 때마다 다시 본다.
fn webhook_host(url: &str) -> Option<String> {
    if url.len() > MAX_URL {
        return None;
    }
    let u = url::Url::parse(url).ok()?;
    (u.scheme() == "https" && u.username().is_empty() && u.password().is_none())
        .then(|| u.host_str().map(str::to_owned))?
        .filter(|h| !h.is_empty())
}

async fn put_webhook(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, true).await?;
            let m = fields(&c.body)?;
            let url = text(m, "url").map(str::trim).unwrap_or_default();
            let key = text(m, "key").map(str::trim).unwrap_or_default();
            let host = webhook_host(url).ok_or_else(|| invalid("url"))?;
            if key.is_empty() || key.len() > MAX_KEY || key.chars().any(|x| !x.is_ascii_graphic()) {
                return Err(invalid("key"));
            }
            let mut tx = st.pool().begin().await.map_err(db)?;
            lock_bot(&mut tx, &id, true)
                .await
                .map_err(db)?
                .ok_or_else(missing)?;
            let next: i32 = sqlx::query_scalar(
                "select webhook_version + 1 from external_agent where account_id = $1::uuid",
            )
            .bind(&id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
            let s = st.seal.seal(&id, next, url, key);
            sqlx::query(
                "update external_agent set webhook_url_sealed = $2, webhook_key_sealed = $3, webhook_host = $4, webhook_version = $5, \
                        consecutive_failures = 0, updated_at = now() where account_id = $1::uuid",
            )
            .bind(&id)
            .bind(&s.url)
            .bind(&s.key)
            .bind(&host)
            .bind(next)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            tx.commit().await.map_err(db)?;
            st.audit(&c, "external_agent.webhook_changed", &id, json!({ "host": host }))
                .await;
            st.shown(&c, &id).await
        }
        .await,
    )
}

async fn make_token(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, true).await?;
            let mut tx = st.pool().begin().await.map_err(db)?;
            lock_bot(&mut tx, &id, true)
                .await
                .map_err(db)?
                .ok_or_else(missing)?;
            let live: i64 = sqlx::query_scalar(
                "select count(*) from external_agent_token where agent_id = $1::uuid and revoked_at is null and expires_at > now()",
            )
            .bind(&id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
            if live >= MAX_TOKENS {
                return Err(no(
                    StatusCode::CONFLICT,
                    "too_many_tokens",
                    "revoke an existing token first",
                ));
            }
            let raw = new_token();
            let (tid, expires): (String, String) = sqlx::query_as(
                "insert into external_agent_token (agent_id, token_hash, created_by, expires_at) \
                 values ($1::uuid, $2, $3::uuid, now() + interval '90 days') returning id::text, to_json(expires_at)#>>'{}'",
            )
            .bind(&id)
            .bind(hash_token(&raw))
            .bind(&c.me.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
            tx.commit().await.map_err(db)?;
            st.audit(&c, "external_agent.token_created", &id, json!({ "tokenId": tid }))
                .await;
            Ok(created(
                &json!({ "id": tid, "token": raw.as_str(), "expiresAt": expires }),
            ))
        }
        .await,
    )
}

async fn drop_token(
    State(st): St,
    Path((id, token)): Path<(String, String)>,
    req: Request,
) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, false).await?;
            if !is_uuid(&token) {
                return Err(missing());
            }
            let n = sqlx::query(
                "update external_agent_token set revoked_at = now() where id = $1::uuid and agent_id = $2::uuid and revoked_at is null",
            )
            .bind(&token)
            .bind(&id)
            .execute(st.pool())
            .await
            .map_err(db)?
            .rows_affected();
            if n == 1 {
                st.audit(&c, "external_agent.token_revoked", &id, json!({ "tokenId": token }))
                    .await;
            }
            st.shown(&c, &id).await
        }
        .await,
    )
}

enum Allowed {
    New,
    Same,
    Busy,
}

/// 허용과 초대를 한 번에. 글쓰기와 같은 채널 잠금 아래에서 시작 위치를 정한다 — 겹친 앞 글이 뒤로 새지 않는다.
async fn allow(c: &mut PgConnection, bot: &str, channel: &str, by: &str) -> sqlx::Result<Allowed> {
    lock_bot(c, bot, true).await?;
    let now: Option<String> = sqlx::query_scalar(
        "select channel_id::text from external_agent_channel where agent_id = $1::uuid and ended_at is null",
    )
    .bind(bot)
    .fetch_optional(&mut *c)
    .await?;
    match now {
        Some(x) if x == channel => return Ok(Allowed::Same),
        Some(_) => return Ok(Allowed::Busy),
        None => {}
    }
    lock_channel(c, channel).await?;
    sqlx::query(
        "insert into external_agent_channel (agent_id, channel_id, from_seq, allowed_by) \
         select $1::uuid, $2::uuid, coalesce(max(seq), 0), $3::uuid from message where channel_id = $2::uuid",
    )
    .bind(bot)
    .bind(channel)
    .bind(by)
    .execute(&mut *c)
    .await?;
    sqlx::query("insert into channel_member (channel_id, account_id) values ($1::uuid, $2::uuid) on conflict do nothing")
        .bind(channel)
        .bind(bot)
        .execute(&mut *c)
        .await?;
    Ok(Allowed::New)
}

async fn put_channel(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, true).await?;
            let m = fields(&c.body)?;
            let channel = text(m, "channelId")
                .filter(|s| is_uuid(s))
                .ok_or_else(|| invalid("channelId"))?;
            let hidden = || no(StatusCode::NOT_FOUND, "not_found", "no such channel");
            let seen: Option<bool> = sqlx::query_scalar(visible_sql())
                .bind(&c.me.id)
                .bind(channel)
                .fetch_optional(st.pool())
                .await
                .map_err(db)?;
            if seen != Some(true) {
                return Err(hidden());
            }
            let (name, kind, system, archived): (String, String, bool, bool) = sqlx::query_as(
                "select name, kind, system_for is not null, archived_at is not null from channel where id = $1::uuid",
            )
            .bind(channel)
            .fetch_one(st.pool())
            .await
            .map_err(db)?;
            if kind != "standard" || system || archived {
                return Err(no(
                    StatusCode::BAD_REQUEST,
                    "channel_not_supported",
                    "only a regular channel that is not archived can be allowed",
                ));
            }
            if text(m, "confirmName").map(|s| s.trim().trim_start_matches('#')) != Some(&name) {
                return Err(no(
                    StatusCode::BAD_REQUEST,
                    "name_mismatch",
                    "type the channel name to confirm",
                ));
            }
            let mut tx = st.pool().begin().await.map_err(db)?;
            let got = allow(&mut tx, &id, channel, &c.me.id).await.map_err(db)?;
            match got {
                Allowed::Busy => {
                    return Err(no(
                        StatusCode::CONFLICT,
                        "channel_in_use",
                        "remove the current channel first",
                    ));
                }
                Allowed::Same => {}
                Allowed::New => {
                    tx.commit().await.map_err(db)?;
                    st.audit(&c, "external_agent.channel_allowed", &id, json!({ "channelId": channel }))
                        .await;
                    tell_added(&st.post, &c.me, channel, &id).await.map_err(db)?;
                }
            }
            st.shown(&c, &id).await
        }
        .await,
    )
}

/// 허용을 끝내고 채널에서 뺀다. 끝낸 채널 id.
pub(crate) async fn end_allow(c: &mut PgConnection, bot: &str) -> sqlx::Result<Vec<String>> {
    lock_bot(c, bot, true).await?;
    let ended: Vec<String> = sqlx::query_scalar(
        "update external_agent_channel set ended_at = now() where agent_id = $1::uuid and ended_at is null returning channel_id::text",
    )
    .bind(bot)
    .fetch_all(&mut *c)
    .await?;
    sqlx::query(
        "delete from channel_member where account_id = $1::uuid and channel_id::text = any($2)",
    )
    .bind(bot)
    .bind(&ended)
    .execute(&mut *c)
    .await?;
    Ok(ended)
}

async fn drop_channel(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, false).await?;
            let mut tx = st.pool().begin().await.map_err(db)?;
            let ended = end_allow(&mut tx, &id).await.map_err(db)?;
            tx.commit().await.map_err(db)?;
            for channel in &ended {
                st.audit(
                    &c,
                    "external_agent.channel_removed",
                    &id,
                    json!({ "channelId": channel }),
                )
                .await;
                tell_dropped(&st.post, &c.me, channel, &id)
                    .await
                    .map_err(db)?;
            }
            st.shown(&c, &id).await
        }
        .await,
    )
}

async fn turn_on(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, true).await?;
            let mut tx = st.pool().begin().await.map_err(db)?;
            lock_bot(&mut tx, &id, true)
                .await
                .map_err(db)?
                .ok_or_else(missing)?;
            let n = sqlx::query(
                "update external_agent e set state = 'on', paused_reason = null, consecutive_failures = 0, updated_at = now() \
                  where e.account_id = $1::uuid and e.webhook_url_sealed is not null \
                    and exists (select 1 from external_agent_token t where t.agent_id = e.account_id and t.revoked_at is null and t.expires_at > now()) \
                    and exists (select 1 from external_agent_channel x where x.agent_id = e.account_id and x.ended_at is null)",
            )
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(db)?
            .rows_affected();
            if n == 0 {
                return Err(no(
                    StatusCode::CONFLICT,
                    "not_ready",
                    "a token, a webhook and a channel are needed first",
                ));
            }
            tx.commit().await.map_err(db)?;
            st.audit(&c, "external_agent.on", &id, json!({})).await;
            st.shown(&c, &id).await
        }
        .await,
    )
}

async fn turn_off(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, false).await?;
            sqlx::query(
                "update external_agent set state = 'off', paused_reason = null, updated_at = now() where account_id = $1::uuid",
            )
            .bind(&id)
            .execute(st.pool())
            .await
            .map_err(db)?;
            st.audit(&c, "external_agent.off", &id, json!({})).await;
            st.shown(&c, &id).await
        }
        .await,
    )
}

/// 연결 확인 — 실제 글을 가리키지 않는 가짜 이벤트 하나. 봇이 꺼져 있거나 멈춰 있어도 된다.
async fn test(State(st): St, Path(id): Path<String>, req: Request) -> Response {
    done(
        async {
            let c = open(&st, req).await?;
            st.check(&c, &id, true).await?;
            let mut tx = st.pool().begin().await.map_err(db)?;
            lock_bot(&mut tx, &id, true)
                .await
                .map_err(db)?
                .ok_or_else(missing)?;
            let (ready, recent): (bool, i64) = sqlx::query_as(
                "select e.webhook_url_sealed is not null \
                        and exists (select 1 from external_agent_token t where t.agent_id = e.account_id and t.revoked_at is null and t.expires_at > now()), \
                        (select count(*) from external_delivery d where d.agent_id = e.account_id and d.created_at > now() - interval '1 hour') \
                   from external_agent e where e.account_id = $1::uuid",
            )
            .bind(&id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
            if !ready {
                return Err(no(
                    StatusCode::CONFLICT,
                    "not_ready",
                    "a token and a webhook are needed first",
                ));
            }
            if recent >= super::external_live::BOT_PER_HOUR {
                return Err(no(
                    StatusCode::TOO_MANY_REQUESTS,
                    "rate_limited",
                    "too many events in the last hour",
                ));
            }
            let event = new_event_id();
            sqlx::query(
                "insert into external_delivery (event_id, agent_id, kind, caller_id) values ($1, $2::uuid, 'test', $3::uuid)",
            )
            .bind(&event)
            .bind(&id)
            .bind(&c.me.id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            tx.commit().await.map_err(db)?;
            QUEUED.notify_one();
            st.audit(&c, "external_agent.tested", &id, json!({ "eventId": event }))
                .await;
            Ok(reply(StatusCode::ACCEPTED, &json!({ "eventId": event })))
        }
        .await,
    )
}

/// 봇을 지울 때 계정 줄보다 **먼저** 부른다 — 봇·허용 줄을 잠그고 끄고, 토큰·웹훅 값·허용을 거둔다. 외부 봇이 아니면 아무것도 하지 않는다.
pub(crate) async fn close_on_delete(c: &mut PgConnection, id: &str) -> sqlx::Result<()> {
    if !super::external_agent::is_external(&mut *c, id).await? {
        return Ok(());
    }
    end_allow(c, id).await?;
    sqlx::query(
        "update external_agent_token set revoked_at = now() where agent_id = $1::uuid and revoked_at is null",
    )
    .bind(id)
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "update external_agent set state = 'off', paused_reason = null, webhook_url_sealed = null, webhook_key_sealed = null, \
                webhook_host = null, updated_at = now() where account_id = $1::uuid",
    )
    .bind(id)
    .execute(&mut *c)
    .await?;
    Ok(())
}

/// 기동 한 번. 권한이 모자라거나 비밀 보관소의 키를 못 쓰면 관리 길을 달지 않는다.
pub async fn load(
    read: &PgPool,
    write: Option<&PgPool>,
    trust: &Arc<TrustProxy>,
) -> Option<Arc<AdminState>> {
    let pool = write?;
    let seal = match WebhookBox::from_env(pool).await {
        Ok(Some(b)) => Arc::new(b),
        Ok(None) => {
            eprintln!("front: external agents settings off — secret store has no usable key");
            return None;
        }
        Err(e) => {
            eprintln!("front: external agents settings off — {e}");
            return None;
        }
    };
    if !can(pool, "settings", &[ADMIN_PRIVILEGES]).await {
        return None;
    }
    Some(Arc::new(AdminState {
        post: PostState {
            read: read.clone(),
            write: pool.clone(),
            implicit_ok: false,
        },
        seal,
        trust: trust.clone(),
        public_url: std::env::var("HARKROOM_PUBLIC_URL")
            .ok()
            .filter(|u| !u.is_empty()),
    }))
}

pub fn routes(
    st: Arc<AdminState>,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    let t = crate::route_table::Table::<Arc<AdminState>>::new()
        .get("/external-agents", list)
        .post("/external-agents", create)
        .get("/external-agents/{id}", get)
        .put("/external-agents/{id}/webhook", put_webhook)
        .post("/external-agents/{id}/tokens", make_token)
        .delete("/external-agents/{id}/tokens/{tokenId}", drop_token)
        .put("/external-agents/{id}/channel", put_channel)
        .delete("/external-agents/{id}/channel", drop_channel)
        .post("/external-agents/{id}/on", turn_on)
        .post("/external-agents/{id}/off", turn_off)
        .post("/external-agents/{id}/test", test)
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
        router: t.router.with_state(st),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_urls() {
        assert_eq!(
            webhook_host("https://hook.example.com/a?b=1").as_deref(),
            Some("hook.example.com")
        );
        for bad in [
            "http://hook.example.com/",
            "https://u:p@hook.example.com/",
            "ftp://hook.example.com/",
            "hook.example.com",
            "",
        ] {
            assert_eq!(webhook_host(bad), None, "{bad}");
        }
    }
}
