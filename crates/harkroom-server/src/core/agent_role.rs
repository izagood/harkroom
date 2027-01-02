//! 에이전트의 역할(`agent_role`, 342) — 사람이 맡긴 범위를 적고, 고치고, 거두고, 읽는다. 지금 도는 판정은 이 표를 읽지 않는다. 읽는 함수는
//! [`super::may_ask`] 하나이고 아직 부르는 곳이 없다.
//!
//! - 맡기고 고치는 것은 그 에이전트의 **소유자**가 로그인한 앱에서만 한다(게스트 제외). 거두기는 관리자도 한다. 에이전트와 API 토큰은
//!   이 길에 닿지 못하고, MCP 도구와 설정 변경 도구에는 역할 항목이 없다.
//! - 고치면 새 판이 생기고 옛 판은 닫힌 채 남는다. 화면이 본 판(`seen`)이 지금 판과 다르면 409 `role_changed`.
//! - 「누가 넘긴 일을 받나」를 고르지 않았으면 아무에게서도 받지 않는다([`Accept::read`]). 역할이 없어도 같다.
//! - 소유자가 바뀌거나 에이전트를 지우면 그 트랜잭션에서 닫는다([`close_on_new_owner`]·[`close_on_delete`]).
//! - 살아 있는 역할에 쓰인 사람 묶음은 로그인한 사람만 고친다([`group_in_use`], `writes_groups.rs`).
//! - 초안(`draft`)은 읽기의 답에만 있다. 사람이 저장하기 전에는 어디에도 적히지 않는다.
//!
//! 잠금 순서: 사용 허용([`super::use_grant_revoke::lock`]) → 에이전트([`super::grant_keep::lock`]) → 표의 줄.
use super::setting_delegate::DelegateState;
use super::shared_instructions::{audit_in, human_session};
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use crate::write::{AuditEntry, Body, read_body};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;

pub const PRIVILEGES: &[(&str, &str)] = &[
    ("agent_role", "SELECT"),
    ("agent_role", "INSERT"),
    ("agent_role.closed_at", "UPDATE"),
    ("agent_role.closed_by", "UPDATE"),
    ("agent_role.close_reason", "UPDATE"),
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("handle_group", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("account_grant", "SELECT"),
    ("api_connector", "SELECT"),
    ("secret_turn_lease", "SELECT"),
    ("pr_watch", "SELECT"),
    ("pr_watch_subscriber", "SELECT"),
    ("audit_log.action", "INSERT"),
    ("audit_log.actor_id", "INSERT"),
    ("audit_log.actor_handle", "INSERT"),
    ("audit_log.target", "INSERT"),
    ("audit_log.ip", "INSERT"),
    ("audit_log.detail", "INSERT"),
];

const DUTY_MAX: usize = 4000;
const LIST_MAX: usize = 100;

/// 역할로 스스로 시작한 에이전트가 넘긴 일을 누구에게서 받나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accept {
    Nobody,
    SameOwner,
    TeamMembers,
    Listed,
}

impl Accept {
    /// 적힌 값을 읽는다. 고르지 않음(null)과 모르는 값은 [`Accept::Nobody`] 다.
    pub fn read(stored: Option<&str>) -> Self {
        match stored {
            Some("same_owner") => Self::SameOwner,
            Some("team_members") => Self::TeamMembers,
            Some("listed") => Self::Listed,
            _ => Self::Nobody,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Nobody => "none",
            Self::SameOwner => "same_owner",
            Self::TeamMembers => "team_members",
            Self::Listed => "listed",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Wanted {
    /// 화면이 본 판. 역할이 없던 화면이면 `None`.
    seen: Option<i32>,
    duty: String,
    group: Option<String>,
    channels: Vec<String>,
    repos: Vec<String>,
    connectors: Vec<String>,
    starts: Vec<String>,
    /// `None` 은 「고르지 않음」 — 그대로 적는다.
    accept: Option<Accept>,
    accept_agents: Vec<String>,
}

fn strings(
    o: &Map<String, Value>,
    key: &'static str,
    ok: fn(&str) -> bool,
) -> Result<Vec<String>, &'static str> {
    let list = o.get(key).and_then(Value::as_array).ok_or(key)?;
    if list.len() > LIST_MAX {
        return Err(key);
    }
    let mut out = list
        .iter()
        .map(|v| v.as_str().filter(|s| ok(s)).map(str::to_owned).ok_or(key))
        .collect::<Result<Vec<_>, _>>()?;
    out.sort();
    out.dedup();
    Ok(out)
}

/// `owner/name` 하나. `*` 는 받지 않는다 — 「전부」를 뜻하는 값은 없다.
fn is_repo(s: &str) -> bool {
    let part = |p: &str, max: usize| {
        (1..=max).contains(&p.len())
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            && !p.bytes().all(|b| b == b'.')
    };
    s.split_once('/').is_some_and(|(owner, name)| {
        part(owner, 100) && part(name, 100) && owner.as_bytes()[0].is_ascii_alphanumeric()
    })
}

fn parse(body: &Body) -> Result<Wanted, &'static str> {
    let Body::Json(Value::Object(o)) = body else {
        return Err("expected object");
    };
    let seen = match o.get("seen") {
        Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or("seen")?,
        ),
        // 빠진 것을 「역할이 없었다」로 읽지 않는다.
        None => return Err("seen"),
    };
    let duty = o
        .get("duty")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= DUTY_MAX && !s.contains('\0'))
        .ok_or("duty")?;
    let group = match (o.get("kind").and_then(Value::as_str), o.get("groupId")) {
        (Some("personal"), None | Some(Value::Null)) => None,
        (Some("team"), Some(Value::String(g))) if is_zod_uuid(g) => Some(g.clone()),
        (Some("personal" | "team"), _) => return Err("groupId"),
        _ => return Err("kind"),
    };
    let accept = match o.get("acceptFrom") {
        Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let a = Accept::read(Some(s));
            if a.as_str() != s || (a == Accept::TeamMembers && group.is_none()) {
                return Err("acceptFrom");
            }
            Some(a)
        }
        _ => return Err("acceptFrom"),
    };
    let accept_agents = strings(o, "acceptAgentIds", is_zod_uuid)?;
    if accept_agents.is_empty() == (accept == Some(Accept::Listed)) {
        return Err("acceptAgentIds");
    }
    Ok(Wanted {
        seen,
        duty: duty.to_owned(),
        group,
        channels: strings(o, "channelIds", is_zod_uuid)?,
        repos: strings(o, "repos", is_repo)?,
        connectors: strings(o, "connectorIds", is_zod_uuid)?,
        starts: strings(o, "starts", |s| matches!(s, "schedule" | "automation"))?,
        accept,
        accept_agents,
    })
}

fn admin(me: &Account) -> bool {
    me.role == "owner" || me.role == "admin"
}

fn needs_human() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "human_session_required",
        "only a signed-in human can read or change an agent's role",
    )
}

fn not_an_agent() -> Response {
    json_err(StatusCode::NOT_FOUND, "not_found", "no such agent")
}

fn forbidden() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "forbidden",
        "only the agent's owner can give it a role",
    )
}

fn bad(what: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "bad_request", what)
}

fn gone(what: &str) -> Response {
    json_err(
        StatusCode::BAD_REQUEST,
        "not_available",
        &format!("{what}: something chosen is no longer available"),
    )
}

/// 살아 있는 에이전트 `$1` 의 소유자와 지시문.
const AGENT_SQL: &str = "select c.owner_account_id::text, c.instructions from account a \
       join agent_config c on c.account_id = a.id \
      where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null";
/// 맡기는 사람 — 역할은 요청의 것이 아니라 지금 것을 본다.
const GIVER_SQL: &str = "select exists (select 1 from account where id = $1::uuid and kind = 'human' \
       and role <> 'guest' and deleted_at is null and disabled_at is null)";

/// 맡긴 역할이 멈춘 까닭 — `r`(agent_role)·`c`(그 에이전트의 agent_config)·`g`(맡긴 사람)를 읽는다. 멈추지 않았으면 null.
/// 화면([`ROLE_SQL`])과 「시켜도 되는 사람」([`super::may_ask`])이 같은 글을 쓴다.
macro_rules! role_stopped {
    () => {
        "case \
            when g.id is null or g.deleted_at is not null or g.disabled_at is not null then 'granter_gone' \
            when g.role = 'guest' then 'granter_guest' \
            when c.owner_account_id is distinct from r.granted_by then 'owner_changed' \
            when r.kind = 'team' and not exists (select 1 from handle_group h where h.id = r.group_id) then 'group_gone' \
         end"
    };
}
pub(crate) use role_stopped;

/// 살아 있는 역할 하나. `stopped` 가 비지 않으면 멈춘 역할이다 — 닫히지는 않았다.
const ROLE_SQL: &str = concat!(
    "select r.version, r.accept_from, jsonb_build_object( \
         'version', r.version, 'grantedBy', r.granted_by, \
         'grantedAt', to_char(r.granted_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
         'kind', r.kind, 'groupId', r.group_id, 'duty', r.duty, 'channelIds', to_jsonb(r.channel_ids), \
         'repos', to_jsonb(r.repos), 'connectorIds', to_jsonb(r.connector_ids), 'starts', to_jsonb(r.starts), \
         'acceptFrom', r.accept_from, 'acceptAgentIds', to_jsonb(r.accept_agent_ids), \
         'instructionsChanged', r.instructions_md5 is distinct from md5(coalesce(c.instructions, '')), \
         'stopped', ",
    role_stopped!(),
    ") \
       from agent_role r left join agent_config c on c.account_id = r.agent_id \
       left join account g on g.id = r.granted_by \
      where r.agent_id = $1::uuid and r.closed_at is null"
);

/// 이 에이전트가 허락받은 API 연결. 이름은 그 연결을 볼 수 있는 사람(연결의 주인과 관리자 — 연결 목록과 같은 규칙)에게만 준다.
const CONNECTORS_SQL: &str = "select x.id::text, x.name, x.owner_account_id = $2::uuid or $3 from api_connector x \
      where exists (select 1 from account_grant g where g.account_id = $1::uuid and g.capability = 'api.call' \
        and g.scope = 'connector:' || x.id::text and g.suspended_at is null and (g.expires_at is null or g.expires_at > now())) \
      order by x.name, x.id";
/// 역할에 적힌 연결 가운데 이 사람이 볼 수 없는 것.
const CONNECTORS_HIDDEN_SQL: &str = "select id::text from api_connector \
      where id = any($1::text[]::uuid[]) and owner_account_id <> $2::uuid and not $3";

/// 살아 있는 역할이 없을 때 — 마지막 역할이 언제 누구 손에 닫혔나.
const LAST_SQL: &str = "select jsonb_build_object('closedBy', closed_by, 'reason', close_reason, \
         'closedAt', to_char(closed_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) \
       from agent_role where agent_id = $1::uuid and closed_at is not null order by version desc limit 1";

/// 최근 30일에 턴이 돈 보통 채널, 많이 돈 순.
const RECENT_CHANNELS_SQL: &str = "select c.id::text from secret_turn_lease l join channel c on c.id = l.channel_id \
      where l.agent_id = $1::uuid and l.created_at > now() - interval '30 days' and c.kind = 'standard' \
      group by c.id order by count(*) desc, c.id limit 20";
/// 머지를 허락받은 저장소와 최근 30일에 PR 을 지켜본 저장소.
const RECENT_REPOS_SQL: &str = "select distinct x.repo, x.channel from ( \
         select substr(scope, 6) as repo, null::text as channel from account_grant \
           where account_id = $1::uuid and capability = 'repo.merge' and left(scope, 5) = 'repo:' \
         union all select w.repo, s.channel_id::text from pr_watch_subscriber s join pr_watch w on w.id = s.watch_id \
           where s.account_id = $1::uuid and s.created_at > now() - interval '30 days') x order by 1, 2 limit 200";

const LIVE_VERSION_SQL: &str =
    "select version from agent_role where agent_id = $1::uuid and closed_at is null";
const CLOSE_SQL: &str = "update agent_role set closed_at = now(), closed_by = $2::uuid, close_reason = $3 \
      where agent_id = $1::uuid and closed_at is null returning version";
const INSERT_SQL: &str = "insert into agent_role (agent_id, version, granted_by, kind, group_id, duty, channel_ids, repos, \
         connector_ids, starts, accept_from, accept_agent_ids, instructions_md5) \
      select $1::uuid, coalesce(max(version), 0) + 1, $2::uuid, case when $3::uuid is null then 'personal' else 'team' end, \
         $3::uuid, $4, $5::text[]::uuid[], $6::text[], $7::text[]::uuid[], $8::text[], $9, $10::text[]::uuid[], md5($11) \
        from agent_role where agent_id = $1::uuid returning version";

const GROUP_SQL: &str = "select exists (select 1 from handle_group where id = $1::uuid)";
const CHANNELS_SQL: &str = "select count(*) = cardinality($1::text[]) from channel \
      where id = any($1::text[]::uuid[]) and kind = 'standard'";
const AGENTS_SQL: &str = "select count(*) = cardinality($2::text[]) from account \
      where id = any($2::text[]::uuid[]) and id <> $1::uuid and kind = 'agent' and deleted_at is null";

const GROUP_IN_USE_SQL: &str =
    "select exists (select 1 from agent_role where group_id = $1::uuid and closed_at is null)";

/// 살아 있는 역할(멈춘 것 포함)이 이 사람 묶음을 팀으로 쓰나. 묶음을 고치는 쪽은 [`super::use_grant_revoke::lock`] 을 잡은 뒤 부른다 —
/// 그 사이 이 묶음으로 역할을 맡기는 쪽과 줄을 선다.
pub async fn group_in_use(conn: &mut PgConnection, group: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(GROUP_IN_USE_SQL)
        .bind(group)
        .fetch_one(conn)
        .await
}

/// 최근 기록과 지시문으로 만든 초안. 「접속할 곳」과 「누가 넘긴 일을 받나」는 넣지 않는다 — 사람이 하나씩 고른다.
async fn draft(
    conn: &mut PgConnection,
    agent: &str,
    me: &str,
    instructions: Option<&str>,
) -> sqlx::Result<Value> {
    let recent: Vec<String> = sqlx::query_scalar(RECENT_CHANNELS_SQL)
        .bind(agent)
        .fetch_all(&mut *conn)
        .await?;
    let (channels, hidden) = seen_by(&mut *conn, recent, me).await?;
    let found: Vec<(String, Option<String>)> = sqlx::query_as(RECENT_REPOS_SQL)
        .bind(agent)
        .fetch_all(&mut *conn)
        .await?;
    // 저장소는 허락받은 것이거나, 이 사람이 볼 수 있는 채널에서 다룬 것만.
    let mut repos: Vec<String> = Vec::new();
    for (repo, channel) in found {
        let shown = match &channel {
            None => true,
            Some(c) => super::decide_core::channel_visible_conn(&mut *conn, c, me).await?,
        };
        if shown && is_repo(&repo) && !repos.contains(&repo) {
            repos.push(repo);
        }
    }
    let duty = first_paragraph(instructions.unwrap_or_default());
    Ok(json!({ "duty": duty, "channelIds": channels, "hiddenChannels": hidden, "repos": repos }))
}

/// 이 에이전트가 허락받은 연결 가운데 이 사람이 볼 수 있는 것과, 볼 수 없는 것의 수.
async fn connectors(
    conn: &mut PgConnection,
    agent: &str,
    me: &Account,
) -> sqlx::Result<(Vec<(String, String)>, usize)> {
    let all: Vec<(String, String, bool)> = sqlx::query_as(CONNECTORS_SQL)
        .bind(agent)
        .bind(&me.id)
        .bind(admin(me))
        .fetch_all(conn)
        .await?;
    let (seen, hidden): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| c.2);
    Ok((
        seen.into_iter().map(|(id, name, _)| (id, name)).collect(),
        hidden.len(),
    ))
}

/// 이 사람이 볼 수 있는 채널과, 볼 수 없는 채널의 수.
async fn seen_by(
    conn: &mut PgConnection,
    channels: Vec<String>,
    me: &str,
) -> sqlx::Result<(Vec<String>, usize)> {
    let mut seen = Vec::new();
    let mut hidden = 0;
    for c in channels {
        if super::decide_core::channel_visible_conn(&mut *conn, &c, me).await? {
            seen.push(c);
        } else {
            hidden += 1;
        }
    }
    Ok((seen, hidden))
}

/// 지시문의 첫 문단. 자르지 않는다 — 적을 수 있는 길이를 넘으면 초안으로 쓰지 않는다.
fn first_paragraph(s: &str) -> String {
    let p = s
        .trim()
        .lines()
        .map(str::trim_end)
        .take_while(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if p.chars().count() > DUTY_MAX {
        return String::new();
    }
    p
}

async fn view(pool: &PgPool, agent: &str, me: &Account) -> sqlx::Result<Result<Value, Response>> {
    let mut conn = pool.acquire().await?;
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(AGENT_SQL)
        .bind(agent)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((owner, instructions)) = row else {
        return Ok(Err(not_an_agent()));
    };
    let mine = owner.as_deref() == Some(me.id.as_str());
    if !mine && !admin(me) {
        return Ok(Err(forbidden()));
    }
    let row: Option<(i32, Option<String>, Value)> = sqlx::query_as(ROLE_SQL)
        .bind(agent)
        .fetch_optional(&mut *conn)
        .await?;
    let role = match row {
        None => None,
        Some((_, stored, mut v)) => {
            v["accepts"] = json!(Accept::read(stored.as_deref()).as_str());
            let ids = serde_json::from_value(v["channelIds"].take()).unwrap_or_default();
            let (channels, hidden) = seen_by(&mut conn, ids, &me.id).await?;
            v["channelIds"] = json!(channels);
            v["hiddenChannels"] = json!(hidden);
            let mut ids: Vec<String> =
                serde_json::from_value(v["connectorIds"].take()).unwrap_or_default();
            let hidden: Vec<String> = sqlx::query_scalar(CONNECTORS_HIDDEN_SQL)
                .bind(&ids)
                .bind(&me.id)
                .bind(admin(me))
                .fetch_all(&mut *conn)
                .await?;
            ids.retain(|c| !hidden.contains(c));
            v["connectorIds"] = json!(ids);
            v["hiddenConnectors"] = json!(hidden.len());
            Some(v)
        }
    };
    let last: Option<Value> = match role {
        Some(_) => None,
        None => {
            sqlx::query_scalar(LAST_SQL)
                .bind(agent)
                .fetch_optional(&mut *conn)
                .await?
        }
    };
    let can_edit = mine && me.role != "guest";
    let (connectors, hidden_connectors) = connectors(&mut conn, agent, me).await?;
    let connectors: Vec<Value> = connectors
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name }))
        .collect();
    let draft = if can_edit && role.is_none() {
        draft(&mut conn, agent, &me.id, instructions.as_deref()).await?
    } else {
        Value::Null
    };
    Ok(Ok(json!({
        "role": role,
        "last": last,
        // 이 서버의 판정이 역할을 근거로 쓰나. 아직 아니다.
        "usedForDecisions": false,
        "canEdit": can_edit,
        "canRevoke": mine || admin(me),
        "connectors": connectors,
        "hiddenConnectors": hidden_connectors,
        "draft": draft,
    })))
}

/// 고른 것이 지금도 있고, 맡기는 사람이 고를 수 있는 것인지. `Some` 이면 거절이다.
async fn unavailable(
    conn: &mut PgConnection,
    agent: &str,
    me: &Account,
    w: &Wanted,
) -> sqlx::Result<Option<&'static str>> {
    if let Some(g) = &w.group
        && !sqlx::query_scalar::<_, bool>(GROUP_SQL)
            .bind(g)
            .fetch_one(&mut *conn)
            .await?
    {
        return Ok(Some("groupId"));
    }
    if !sqlx::query_scalar::<_, bool>(CHANNELS_SQL)
        .bind(&w.channels)
        .fetch_one(&mut *conn)
        .await?
    {
        return Ok(Some("channelIds"));
    }
    for c in &w.channels {
        if !super::decide_core::channel_visible_conn(&mut *conn, c, &me.id).await? {
            return Ok(Some("channelIds"));
        }
    }
    let (connectors, _) = connectors(&mut *conn, agent, me).await?;
    if !w
        .connectors
        .iter()
        .all(|c| connectors.iter().any(|(id, _)| id.eq_ignore_ascii_case(c)))
    {
        return Ok(Some("connectorIds"));
    }
    if !sqlx::query_scalar::<_, bool>(AGENTS_SQL)
        .bind(agent)
        .bind(&w.accept_agents)
        .fetch_one(&mut *conn)
        .await?
    {
        return Ok(Some("acceptAgentIds"));
    }
    Ok(None)
}

async fn put_tx(
    pool: &PgPool,
    agent: &str,
    me: &Account,
    ip: Option<&str>,
    w: &Wanted,
) -> sqlx::Result<Result<(), Response>> {
    let mut tx = pool.begin().await?;
    super::use_grant_revoke::lock(&mut tx).await?;
    super::grant_keep::lock(&mut tx, agent).await?;
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(AGENT_SQL)
        .bind(agent)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((owner, instructions)) = row else {
        return Ok(Err(not_an_agent()));
    };
    let may_give: bool = sqlx::query_scalar(GIVER_SQL)
        .bind(&me.id)
        .fetch_one(&mut *tx)
        .await?;
    if owner.as_deref() != Some(me.id.as_str()) || !may_give {
        return Ok(Err(forbidden()));
    }
    let now: Option<i32> = sqlx::query_scalar(LIVE_VERSION_SQL)
        .bind(agent)
        .fetch_optional(&mut *tx)
        .await?;
    if now != w.seen {
        return Ok(Err(json_err(
            StatusCode::CONFLICT,
            "role_changed",
            "the role changed since this screen was opened",
        )));
    }
    if let Some(key) = unavailable(&mut tx, agent, me, w).await? {
        return Ok(Err(gone(key)));
    }
    sqlx::query(CLOSE_SQL)
        .bind(agent)
        .bind(&me.id)
        .bind("replaced")
        .execute(&mut *tx)
        .await?;
    let version: i32 = sqlx::query_scalar(INSERT_SQL)
        .bind(agent)
        .bind(&me.id)
        .bind(&w.group)
        .bind(&w.duty)
        .bind(&w.channels)
        .bind(&w.repos)
        .bind(&w.connectors)
        .bind(&w.starts)
        .bind(w.accept.map(Accept::as_str))
        .bind(&w.accept_agents)
        .bind(instructions.unwrap_or_default())
        .fetch_one(&mut *tx)
        .await?;
    let detail = json!({ "version": version });
    audit(&mut tx, (me, ip), "agent_role.given", agent, detail).await?;
    tx.commit().await?;
    Ok(Ok(()))
}

async fn audit(
    conn: &mut PgConnection,
    (me, ip): (&Account, Option<&str>),
    action: &str,
    agent: &str,
    detail: Value,
) -> sqlx::Result<()> {
    let entry = AuditEntry {
        action,
        actor_id: Some(&me.id),
        actor_handle: Some(&me.handle),
        target: Some(agent),
        ip,
        detail,
    };
    audit_in(conn, entry).await
}

/// 살아 있는 역할을 닫는다 — 닫은 판. 닫을 것이 없으면 이 표의 쓰기 권한이 없어도 된다.
async fn close(
    conn: &mut PgConnection,
    agent: &str,
    by: Option<&str>,
    reason: &str,
) -> sqlx::Result<Option<i32>> {
    let live: Option<i32> = sqlx::query_scalar(LIVE_VERSION_SQL)
        .bind(agent)
        .fetch_optional(&mut *conn)
        .await?;
    if live.is_none() {
        return Ok(None);
    }
    sqlx::query_scalar(CLOSE_SQL)
        .bind(agent)
        .bind(by)
        .bind(reason)
        .fetch_optional(conn)
        .await
}

/// 소유자를 바꾸는 트랜잭션 안에서, [`super::grant_keep::lock`] 을 쥐고 부른다. 소유자가 돌아와도 되살아나지 않고 새로 맡겨야 한다.
pub(super) async fn close_on_new_owner(
    conn: &mut PgConnection,
    who: super::shared_instructions_apply::Actor<'_>,
    agent: &str,
) -> sqlx::Result<()> {
    let Some(version) = close(&mut *conn, agent, Some(&who.me.id), "owner_changed").await? else {
        return Ok(());
    };
    let detail = json!({ "version": version, "reason": "owner_changed" });
    audit(conn, (who.me, who.ip), "agent_role.revoked", agent, detail).await
}

/// 에이전트를 지우는 트랜잭션 안에서 부른다. 지운 것은 부른 쪽이 감사에 남긴다.
pub(super) async fn close_on_delete(
    conn: &mut PgConnection,
    agent: &str,
    by: Option<&str>,
) -> sqlx::Result<()> {
    close(conn, agent, by, "agent_deleted").await.map(|_| ())
}

async fn revoke_tx(
    pool: &PgPool,
    agent: &str,
    me: &Account,
    ip: Option<&str>,
) -> sqlx::Result<Result<(), Response>> {
    let mut tx = pool.begin().await?;
    super::grant_keep::lock(&mut tx, agent).await?;
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(AGENT_SQL)
        .bind(agent)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((owner, _)) = row else {
        return Ok(Err(not_an_agent()));
    };
    if owner.as_deref() != Some(me.id.as_str()) && !admin(me) {
        return Ok(Err(forbidden()));
    }
    let Some(version) = close(&mut tx, agent, Some(&me.id), "revoked").await? else {
        return Ok(Err(json_err(
            StatusCode::NOT_FOUND,
            "not_found",
            "this agent has no role",
        )));
    };
    let detail = json!({ "version": version });
    audit(&mut tx, (me, ip), "agent_role.revoked", agent, detail).await?;
    tx.commit().await?;
    Ok(Ok(()))
}

async fn answer(pool: &PgPool, agent: &str, me: &Account) -> Response {
    match view(pool, agent, me).await {
        Ok(Ok(v)) => json_ok(v.to_string()),
        Ok(Err(r)) => r,
        Err(e) => internal(e),
    }
}

async fn read(
    State(st): State<Arc<DelegateState>>,
    Path(agent): Path<String>,
    RequireAccount(me, auth): RequireAccount,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !is_zod_uuid(&agent) {
        return not_an_agent();
    }
    answer(&st.write, &agent, &me).await
}

async fn put(
    State(st): State<Arc<DelegateState>>,
    Path(agent): Path<String>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !is_zod_uuid(&agent) {
        return not_an_agent();
    }
    let (parts, body) = req.into_parts();
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let want = match parse(&body) {
        Ok(w) => w,
        Err(key) => return bad(key),
    };
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    match put_tx(&st.write, &agent, &me, ip.as_deref(), &want).await {
        Ok(Ok(())) => answer(&st.write, &agent, &me).await,
        Ok(Err(r)) => r,
        Err(e) => internal(e),
    }
}

async fn revoke(
    State(st): State<Arc<DelegateState>>,
    Path(agent): Path<String>,
    RequireAccount(me, auth): RequireAccount,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !is_zod_uuid(&agent) {
        return not_an_agent();
    }
    let (parts, _) = req.into_parts();
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    match revoke_tx(&st.write, &agent, &me, ip.as_deref()).await {
        Ok(Ok(())) => answer(&st.write, &agent, &me).await,
        Ok(Err(r)) => r,
        Err(e) => internal(e),
    }
}

pub fn routes(
    st: DelegateState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<DelegateState>>::new()
        .get("/agent-roles/{id}", read)
        .put("/agent-roles/{id}", put)
        .delete("/agent-roles/{id}", revoke)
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

    const G: &str = "00000000-0000-4000-8000-000000000001";

    fn body(patch: Value) -> Body {
        let mut b = json!({
            "seen": null, "duty": " keep the build green ", "kind": "personal", "groupId": null, "channelIds": [], "repos": [],
            "connectorIds": [], "starts": [], "acceptFrom": null, "acceptAgentIds": [],
        });
        for (k, v) in patch.as_object().unwrap() {
            b[k] = v.clone();
        }
        Body::Json(b)
    }

    #[test]
    fn not_choosing_who_can_hand_over_work_means_nobody() {
        let w = parse(&body(json!({}))).unwrap();
        assert_eq!((w.accept, w.duty.as_str()), (None, "keep the build green"));
        for stored in [None, Some("none"), Some("anyone"), Some("")] {
            assert_eq!(Accept::read(stored), Accept::Nobody, "{stored:?}");
        }
        let mut b = json!({});
        if let Body::Json(v) = body(json!({})) {
            b = v;
        }
        b.as_object_mut().unwrap().remove("acceptFrom");
        assert_eq!(
            parse(&Body::Json(b)),
            Err("acceptFrom"),
            "a client that does not know the field must not pass silently"
        );
    }

    #[test]
    fn shapes_that_do_not_fit_are_refused() {
        for (patch, key) in [
            (json!({ "acceptFrom": "team_members" }), "acceptFrom"),
            (json!({ "acceptFrom": "anyone" }), "acceptFrom"),
            (json!({ "acceptFrom": "listed" }), "acceptAgentIds"),
            (
                json!({ "acceptFrom": "none", "acceptAgentIds": [G] }),
                "acceptAgentIds",
            ),
            (json!({ "kind": "team" }), "groupId"),
            (json!({ "groupId": G }), "groupId"),
            (json!({ "kind": "x" }), "kind"),
            (json!({ "duty": "  " }), "duty"),
            (json!({ "repos": ["owner/*"] }), "repos"),
            (json!({ "repos": ["owner"] }), "repos"),
            (json!({ "repos": ["owner/.."] }), "repos"),
            (json!({ "starts": ["delegation"] }), "starts"),
            (json!({ "channelIds": ["*"] }), "channelIds"),
            (json!({ "seen": "1" }), "seen"),
        ] {
            assert_eq!(parse(&body(patch.clone())), Err(key), "{patch}");
        }
        let team = json!({ "kind": "team", "groupId": G, "acceptFrom": "team_members", "repos": ["a/b", "a/b"] });
        let w = parse(&body(team)).unwrap();
        assert_eq!((w.accept, w.repos.len()), (Some(Accept::TeamMembers), 1));
    }

    #[test]
    fn the_duty_draft_is_the_first_paragraph() {
        assert_eq!(
            first_paragraph("\n\nline 1\nline 2 \n\nmore"),
            "line 1\nline 2"
        );
        assert_eq!(first_paragraph(&"가".repeat(700)).chars().count(), 700);
        assert_eq!(first_paragraph(&"가".repeat(DUTY_MAX + 1)), "");
    }
}
