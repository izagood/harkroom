//! 사용 허용(`agent_use_grant`, 268) 정리 — 계정·소유자·MCP 서버·비밀·API 연결이 바뀔 때 **부른 쪽 트랜잭션 안에서** 맞춘다.
//!
//! - 거두기: `revoked_at`·`revoked_by`·`updated_at` 을 찍는다(행은 지우지 않는다). 이미 거둔 줄은 건드리지 않는다.
//! - 항목 빼기: 살아 있는 줄의 배열에서 그 id·이름만 뺀다. 줄은 남는다.
//! - 정지(`suspended_at`)·만료만으로는 항목을 빼지 않는다. 부여를 거둘 때 「다른 부여가 남았나」에는 정지된 비밀 부여를 세지 않는다.
//! - 잠금: 여기의 모든 정리와 허용 쓰기([`super::use_grant_write`])는 같은 잠금 하나([`lock`])로 줄 선다. 부르는 쪽은 다른 줄을
//!   고치거나 다른 잠금을 잡기 **전에**, 트랜잭션의 첫 문장으로 [`lock`] 을 부른다(순서가 엇갈리면 서로 기다린다). 정리 함수도
//!   스스로 다시 잡는다 — 같은 트랜잭션에서 여러 번 잡아도 된다.
//! - 권한: 쓰기 역할에 [`USE_GRANT_REVOKE_PRIVILEGES`] 가 있어야 한다. 다른 라우트의 권한 목록에는 넣지 않는다 — 고칠 줄이
//!   있는지 먼저 읽고(읽기는 `pg_read_all_data`) 있을 때만 쓴다. 그래서 고칠 줄이 없으면 권한이 없어도 부른 쪽 일은 그대로
//!   되고, 고칠 줄이 있는데 권한이 없으면 오류로 끝나 부른 쪽 트랜잭션이 통째로 되돌아간다. 빠진 권한은 기동 때 기록한다.
use sqlx::PgConnection;

/// `grant select, update (secret_ids, api_connector_ids, mcp_servers, updated_at, revoked_at, revoked_by) on agent_use_grant`.
pub const USE_GRANT_REVOKE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_use_grant", "SELECT"),
    ("agent_use_grant.secret_ids", "UPDATE"),
    ("agent_use_grant.api_connector_ids", "UPDATE"),
    ("agent_use_grant.mcp_servers", "UPDATE"),
    ("agent_use_grant.updated_at", "UPDATE"),
    ("agent_use_grant.revoked_at", "UPDATE"),
    ("agent_use_grant.revoked_by", "UPDATE"),
];

/// 고칠 줄이 있나(읽기) · 고치기. 둘은 같은 조건을 쓴다.
struct Clean {
    probe: &'static str,
    update: &'static str,
}

macro_rules! clean {
    ($set:literal, $cond:literal) => {
        Clean {
            probe: concat!(
                "select exists (select 1 from agent_use_grant g where g.revoked_at is null and ",
                $cond,
                ")"
            ),
            update: concat!(
                "update agent_use_grant g set updated_at = now(), ",
                $set,
                " where g.revoked_at is null and ",
                $cond
            ),
        }
    };
}

/// `$1`·`$2` 는 조건, `$3` 은 거둔 사람. 조건이 하나뿐인 문장도 자리를 맞추려고 `$2` 를 받는다.
macro_rules! revoke {
    ($cond:literal) => {
        clean!("revoked_at = now(), revoked_by = $3::uuid", $cond)
    };
}

const AGENT: Clean = revoke!("g.agent_id = $1::uuid and $2::text is null");
const PERSON: Clean =
    revoke!("g.subject_kind = 'person' and g.subject_id = $1::uuid and $2::text is null");
const NEW_OWNER: Clean = revoke!(
    "g.agent_id = $1::uuid and exists (select 1 from agent_config c \
      where c.account_id = g.agent_id and c.owner_account_id is distinct from $2::uuid)"
);

const MCP_EVERYWHERE: Clean = clean!(
    "mcp_servers = array_remove(g.mcp_servers, $1::text)",
    "$1::text = any(g.mcp_servers)"
);
const MCP_OF_AGENT: Clean = clean!(
    "mcp_servers = array_remove(g.mcp_servers, $1::text)",
    "$1::text = any(g.mcp_servers) and g.agent_id = $2::uuid"
);

const SECRET: Clean = clean!(
    "secret_ids = array_remove(g.secret_ids, $1::uuid)",
    "$1::uuid = any(g.secret_ids)"
);
const SECRETS_OF_OWNER: Clean = clean!(
    "secret_ids = array(select x from unnest(g.secret_ids) with ordinality u(x, n) \
       where not exists (select 1 from secret s where s.id = x and s.owner_account_id = $1::uuid) order by n)",
    "exists (select 1 from secret s where s.id = any(g.secret_ids) and s.owner_account_id = $1::uuid)"
);
const SECRET_OF_AGENT: Clean = clean!(
    "secret_ids = array_remove(g.secret_ids, $1::uuid)",
    "$1::uuid = any(g.secret_ids) and g.agent_id = $2::uuid"
);
/// 그 부여 말고 같은 (비밀, 에이전트)의 정지되지 않은 부여가 없을 때만.
const SECRET_GRANT: Clean = clean!(
    "secret_ids = array_remove(g.secret_ids, $2::uuid)",
    "$2::uuid = any(g.secret_ids) \
     and g.agent_id = (select d.agent_id from secret_grant d where d.id = $1::uuid and d.secret_id = $2::uuid) \
     and not exists (select 1 from secret_grant o \
       where o.secret_id = $2::uuid and o.agent_id = g.agent_id and o.id <> $1::uuid and o.suspended_at is null)"
);
/// 그 채널의 부여 말고 같은 (비밀, 에이전트)의 정지되지 않은 부여가 없는 것만.
const SECRET_GRANTS_OF_CHANNEL: Clean = clean!(
    "secret_ids = array(select x from unnest(g.secret_ids) with ordinality u(x, n) \
       where not exists (select 1 from secret_grant d \
           where d.secret_id = x and d.agent_id = g.agent_id and d.channel_id = $1::uuid) \
         or exists (select 1 from secret_grant o \
           where o.secret_id = x and o.agent_id = g.agent_id and o.channel_id is distinct from $1::uuid \
             and o.suspended_at is null) order by n)",
    "exists (select 1 from secret_grant d \
       where d.secret_id = any(g.secret_ids) and d.agent_id = g.agent_id and d.channel_id = $1::uuid \
         and not exists (select 1 from secret_grant o \
           where o.secret_id = d.secret_id and o.agent_id = d.agent_id and o.channel_id is distinct from $1::uuid \
             and o.suspended_at is null))"
);

const CONNECTOR: Clean = clean!(
    "api_connector_ids = array_remove(g.api_connector_ids, $1::uuid)",
    "$1::uuid = any(g.api_connector_ids)"
);
const CONNECTORS_OF_OWNER: Clean = clean!(
    "api_connector_ids = array(select x from unnest(g.api_connector_ids) with ordinality u(x, n) \
       where not exists (select 1 from api_connector a where a.id = x and a.owner_account_id = $1::uuid) order by n)",
    "exists (select 1 from api_connector a where a.id = any(g.api_connector_ids) and a.owner_account_id = $1::uuid)"
);
/// 그 부여와 거기서 다시 준 부여(FK cascade 로 같이 지워진다)를 가진 에이전트들. (에이전트, 능력, scope)는 PK 라 남는 줄이 없다.
const API_GRANT: Clean = clean!(
    "api_connector_ids = array(with recursive down as ( \
         select id, account_id, scope from account_grant where id = $1::uuid and capability = 'api.call' \
         union select c.id, c.account_id, c.scope from account_grant c join down on c.parent_grant_id = down.id \
           where c.capability = 'api.call') \
       select x from unnest(g.api_connector_ids) with ordinality u(x, n) \
       where not exists (select 1 from down where down.account_id = g.agent_id and down.scope = 'connector:' || x::text) order by n)",
    "exists (with recursive down as ( \
         select id, account_id, scope from account_grant where id = $1::uuid and capability = 'api.call' \
         union select c.id, c.account_id, c.scope from account_grant c join down on c.parent_grant_id = down.id \
           where c.capability = 'api.call') \
       select 1 from down join unnest(g.api_connector_ids) x on down.scope = 'connector:' || x::text \
       where down.account_id = g.agent_id)"
);

/// 거둘 부여가 가리키는 연결이 살아 있는 허용 줄에 있나 — 없으면 고칠 것도 잠글 것도 없다.
const API_GRANT_IN_USE_SQL: &str = "select exists (select 1 from account_grant d \
     join agent_use_grant g on g.revoked_at is null and d.scope = any(select 'connector:' || x::text from unnest(g.api_connector_ids) x) \
    where d.id = $1::uuid and d.capability = 'api.call')";
/// 거둘 부여 줄, 그리고 그 아래로 다시 준 줄을 한 단씩 잠근다 — 잠근 줄 아래에는 새 줄이 붙지 못한다(FK 가 부모 줄을 잡는다).
/// `for update` 라 `account_grant` 의 UPDATE 가 한 칸이라도 있어야 한다(부여를 주는 길이 이미 가진 권한이다).
const API_GRANT_LOCK_SQL: &str = "select id::text from account_grant \
     where id = $1::uuid and capability = 'api.call' for update";
const API_GRANT_CHILDREN_LOCK_SQL: &str = "select id::text from account_grant \
     where parent_grant_id = any($1::uuid[]) and capability = 'api.call' order by id for update";

/// 허용 쓰기와 모든 정리가 함께 쓰는 잠금(tx 끝까지). 2초를 기다려도 못 잡으면 55P03 으로 실패한다 — 라우트는 503 `busy` 로 답한다
/// ([`crate::directory::internal`]). 기다림 상한은 이 잠금에만 걸고 같은 왕복에서 바로 기본값으로 돌린다.
pub const LOCK_SQL: &str = "set local lock_timeout = '2s'; \
     select pg_advisory_xact_lock(hashtextextended('use-grant', 0)); \
     set local lock_timeout to default";

/// [`LOCK_SQL`] 을 잡는다 — 트랜잭션의 첫 문장으로 부른다.
pub async fn lock(conn: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::raw_sql(LOCK_SQL).execute(conn).await.map(|_| ())
}

async fn run(conn: &mut PgConnection, c: &Clean, binds: &[Option<&str>]) -> sqlx::Result<()> {
    // 잠근 뒤에 읽는다 — 먼저 줄 선 쓰기가 커밋한 줄이 보여야 한다.
    lock(&mut *conn).await?;
    // 거두기의 `$3`(거둔 사람)은 조건에 없다 — 읽기에는 조건 자리만 넘긴다.
    let mut q = sqlx::query_scalar::<_, bool>(c.probe);
    for b in binds.iter().take(2) {
        q = q.bind(*b);
    }
    if !q.fetch_one(&mut *conn).await? {
        return Ok(());
    }
    let mut q = sqlx::query(c.update);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(conn).await.map(|_| ())
}

/// 그 에이전트의 살아 있는 줄을 모두 거둔다.
pub async fn revoke_agent(
    conn: &mut PgConnection,
    agent: &str,
    by: Option<&str>,
) -> sqlx::Result<()> {
    run(conn, &AGENT, &[Some(agent), None, by]).await
}

/// 그 사람이 대상(`person`)인 살아 있는 줄을 모두 거둔다.
pub async fn revoke_person(
    conn: &mut PgConnection,
    person: &str,
    by: Option<&str>,
) -> sqlx::Result<()> {
    run(conn, &PERSON, &[Some(person), None, by]).await
}

/// 소유자를 쓴 **뒤** 부른다 — 지금 소유자가 `before` 와 다르면 그 에이전트의 살아 있는 줄을 모두 거둔다.
pub async fn revoke_on_new_owner(
    conn: &mut PgConnection,
    agent: &str,
    before: Option<&str>,
    by: Option<&str>,
) -> sqlx::Result<()> {
    run(conn, &NEW_OWNER, &[Some(agent), before, by]).await
}

/// 레지스트리에서 지운 MCP 이름을 모든 줄에서 뺀다.
pub async fn drop_mcp_server(conn: &mut PgConnection, name: &str) -> sqlx::Result<()> {
    run(conn, &MCP_EVERYWHERE, &[Some(name)]).await
}

/// 에이전트에서 뗀 MCP 이름들을 그 에이전트의 줄에서 뺀다.
pub async fn detach_mcp_servers(
    conn: &mut PgConnection,
    agent: &str,
    names: &[String],
) -> sqlx::Result<()> {
    for n in names {
        run(conn, &MCP_OF_AGENT, &[Some(n), Some(agent)]).await?;
    }
    Ok(())
}

/// 지우는 비밀을 모든 줄에서 뺀다.
pub async fn drop_secret(conn: &mut PgConnection, secret: &str) -> sqlx::Result<()> {
    run(conn, &SECRET, &[Some(secret)]).await
}

/// 그 에이전트가 받은 그 비밀의 부여를 모두 거둘 때 부른다 — 그 에이전트의 줄에서만 뺀다.
pub async fn drop_secret_of_agent(
    conn: &mut PgConnection,
    secret: &str,
    agent: &str,
) -> sqlx::Result<()> {
    run(conn, &SECRET_OF_AGENT, &[Some(secret), Some(agent)]).await
}

/// 그 사람의 비밀·API 연결을 모든 줄에서 뺀다 — 비밀·연결을 지우기 **전에** 부른다.
pub async fn drop_owned_items(conn: &mut PgConnection, owner: &str) -> sqlx::Result<()> {
    run(conn, &SECRETS_OF_OWNER, &[Some(owner)]).await?;
    run(conn, &CONNECTORS_OF_OWNER, &[Some(owner)]).await
}

/// 비밀 부여 하나를 지우기 **전에** 부른다 — 그 에이전트에게 그 비밀의 다른 부여가 없으면 항목을 뺀다.
pub async fn drop_secret_grant(
    conn: &mut PgConnection,
    grant: &str,
    secret: &str,
) -> sqlx::Result<()> {
    run(conn, &SECRET_GRANT, &[Some(grant), Some(secret)]).await
}

/// 채널을 지우기 **전에** 부른다(그 채널의 비밀 부여는 FK cascade 로 지워진다) — 다른 부여가 없는 비밀만 뺀다.
pub async fn drop_channel_secret_grants(
    conn: &mut PgConnection,
    channel: &str,
) -> sqlx::Result<()> {
    run(conn, &SECRET_GRANTS_OF_CHANNEL, &[Some(channel)]).await
}

/// 지우는 API 연결을 모든 줄에서 뺀다.
pub async fn drop_connector(conn: &mut PgConnection, connector: &str) -> sqlx::Result<()> {
    run(conn, &CONNECTOR, &[Some(connector)]).await
}

/// `account_grant` 한 줄을 지우기 **전에** 부른다 — `api.call` 이면 그 줄과 아래로 준 줄의 에이전트에서 그 연결을 뺀다.
/// 그 줄들을 먼저 잠근다.
pub async fn drop_api_grant(conn: &mut PgConnection, grant: &str) -> sqlx::Result<()> {
    lock(&mut *conn).await?;
    let in_use: bool = sqlx::query_scalar(API_GRANT_IN_USE_SQL)
        .bind(grant)
        .fetch_one(&mut *conn)
        .await?;
    if !in_use {
        return Ok(());
    }
    let mut level: Vec<String> = sqlx::query_scalar(API_GRANT_LOCK_SQL)
        .bind(grant)
        .fetch_all(&mut *conn)
        .await?;
    let mut seen: std::collections::HashSet<String> = level.iter().cloned().collect();
    while !level.is_empty() {
        level = sqlx::query_scalar(API_GRANT_CHILDREN_LOCK_SQL)
            .bind(&level)
            .fetch_all(&mut *conn)
            .await?;
        level.retain(|id| seen.insert(id.clone()));
    }
    run(conn, &API_GRANT, &[Some(grant)]).await
}

/// [`drop_api_grant`] 와 같다 — 줄을 (에이전트, scope)로 고른다. `api.call` 이 아닌 능력이면 아무것도 안 한다.
pub async fn drop_api_grant_of(
    conn: &mut PgConnection,
    agent: &str,
    capability: &str,
    scope: &str,
) -> sqlx::Result<()> {
    if capability != "api.call" {
        return Ok(());
    }
    lock(&mut *conn).await?;
    let id: Option<String> = sqlx::query_scalar(
        "select id::text from account_grant where account_id = $1::uuid and capability = $2 and scope = $3",
    )
    .bind(agent)
    .bind(capability)
    .bind(scope)
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => drop_api_grant(conn, &id).await,
        None => Ok(()),
    }
}
