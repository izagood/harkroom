//! 사용 허용(`agent_use_grant`, 268) 쓰기 — 허용 한 줄을 주거나 고쳐 쓰는 **유일한 자리**([`put`]).
//!
//! - 정리([`super::use_grant_revoke`])와 같은 잠금을 먼저 잡고, 잠근 **뒤에** 소유자·계정·대상·에이전트가 지금 가진 항목을 다시 읽어
//!   확인한 다음 쓴다. 앞에서 화면이나 라우트가 확인했더라도 여기서 다시 본다.
//! - 살아 있는 줄은 (에이전트, 대상, 채널)마다 하나다. 있으면 단계·항목·만료·준 사람을 **모두 새 값으로** 덮는다(만료된 줄도 같다).
//! - 켜짐: 기동 때 [`missing`] 이 비었을 때만([`enable`]). 정리 권한이 모자라면 쓰기도 켜지 않는다. 꺼져 있으면 [`Refused::Off`].
//! - 아직 부르는 라우트가 없다.
use super::use_grant_revoke::{USE_GRANT_REVOKE_PRIVILEGES, lock};
use sqlx::{PgPool, Postgres, Transaction};
use std::sync::atomic::{AtomicBool, Ordering};

/// [`USE_GRANT_REVOKE_PRIVILEGES`] 에 더해 있어야 하는 것. `account_grant` 의 UPDATE 는 거둘 부여를 잠그는 데 쓴다(값은 안 고친다).
pub const USE_GRANT_WRITE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_use_grant", "INSERT"),
    ("agent_use_grant.stage", "UPDATE"),
    ("agent_use_grant.memory", "UPDATE"),
    ("agent_use_grant.expires_at", "UPDATE"),
    ("agent_use_grant.granted_by", "UPDATE"),
    ("account_grant.suspended_at", "UPDATE"),
    ("account", "SELECT"),
    ("agent_config", "SELECT"),
    ("handle_group", "SELECT"),
    ("channel", "SELECT"),
    ("secret_grant", "SELECT"),
    ("account_grant", "SELECT"),
    ("agent_mcp_server", "SELECT"),
];

const HAS_ITEMS_FN_SQL: &str = "select case when to_regprocedure('agent_use_items(uuid,jsonb)') is null then false \
     else has_function_privilege(to_regprocedure('agent_use_items(uuid,jsonb)'), 'EXECUTE') end";

/// 모자란 권한·함수. 비어 있어야 [`enable`] 을 부른다.
pub async fn missing(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    let mut out = crate::write::missing_in(pool, USE_GRANT_REVOKE_PRIVILEGES, &[]).await?;
    out.extend(crate::write::missing_in(pool, USE_GRANT_WRITE_PRIVILEGES, &[]).await?);
    if !sqlx::query_scalar::<_, bool>(HAS_ITEMS_FN_SQL)
        .fetch_one(pool)
        .await?
    {
        out.push("agent_use_items".to_owned());
    }
    Ok(out)
}

static ON: AtomicBool = AtomicBool::new(false);

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// 누구에게.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject<'a> {
    Person(&'a str),
    Group(&'a str),
    /// 부름이 일어난 채널의 멤버.
    ChannelMembers,
    Anyone,
}

impl<'a> Subject<'a> {
    fn parts(self) -> (&'static str, Option<&'a str>) {
        match self {
            Subject::Person(id) => ("person", Some(id)),
            Subject::Group(id) => ("group", Some(id)),
            Subject::ChannelMembers => ("channel_members", None),
            Subject::Anyone => ("anyone", None),
        }
    }

    fn wide(self) -> bool {
        matches!(self, Subject::ChannelMembers | Subject::Anyone)
    }
}

/// 줄 하나의 내용 전부. id 는 모두 UUID 글자여야 한다(아니면 DB 오류).
#[derive(Debug, Clone, Copy)]
pub struct Put<'a> {
    pub agent: &'a str,
    /// 주는 사람 — 지금 그 에이전트의 소유자여야 한다.
    pub by: &'a str,
    pub subject: Subject<'a>,
    /// 이 채널에서 부를 때만. `None` 이면 어느 채널에서나.
    pub channel: Option<&'a str>,
    pub stage: i16,
    pub secrets: &'a [String],
    pub connectors: &'a [String],
    pub mcp_servers: &'a [String],
    pub memory: bool,
    /// 시간대가 붙은 ISO. `None` 이면 만료 없음.
    pub expires_at: Option<&'a str>,
}

/// 쓰지 않은 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// 권한이 모자라 쓰기가 꺼져 있다.
    Off,
    /// 단계가 1~3 이 아니거나, 넓은 대상에 1단계·항목 없음이 아닌 것을 줬다.
    BadShape,
    /// 에이전트가 없거나 지워졌거나 꺼졌다.
    NoAgent,
    /// 주는 사람이 지금 소유자가 아니거나 살아 있는 사람 계정이 아니다.
    NotOwner,
    /// 대상(사람·묶음)이나 채널이 없다.
    NoTarget,
    /// 만료가 이미 지났다.
    Expired,
    /// 에이전트가 지금 갖고 있지 않은 항목이 있다.
    NotHeld,
}

const AGENT_SQL: &str = "select c.owner_account_id::text from account a left join agent_config c on c.account_id = a.id \
     where a.id = $1::uuid and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null";
const LIVE_PERSON_SQL: &str = "select exists (select 1 from account \
     where id = $1::uuid and kind = 'human' and deleted_at is null and disabled_at is null)";
const GROUP_SQL: &str = "select exists (select 1 from handle_group where id = $1::uuid)";
const CHANNEL_SQL: &str = "select exists (select 1 from channel where id = $1::uuid)";
const FUTURE_SQL: &str = "select $1::text::timestamptz > now()";
/// 청한 항목이 모두 지금 가진 것인가 — 읽는 쪽과 같은 함수(275 `agent_use_items`)로 좁혀 수를 견준다.
const HELD_SQL: &str = "with want as ( \
       select array(select distinct x from unnest($2::text[]::uuid[]) x) as s, \
              array(select distinct x from unnest($3::text[]::uuid[]) x) as a, \
              array(select distinct x from unnest($4::text[]) x) as m), \
     held as ( \
       select w.*, agent_use_items($1::uuid, jsonb_build_object( \
         'secrets', to_jsonb(w.s), 'apis', to_jsonb(w.a), 'memory', false, 'mcp', to_jsonb(w.m))) as h from want w) \
     select jsonb_array_length(h->'secrets') = cardinality(s) and jsonb_array_length(h->'apis') = cardinality(a) \
        and jsonb_array_length(h->'mcp') = cardinality(m) from held";
const UPSERT_SQL: &str = "insert into agent_use_grant \
       (agent_id, subject_kind, subject_id, channel_id, stage, secret_ids, api_connector_ids, mcp_servers, memory, expires_at, granted_by) \
     values ($1::uuid, $2, $3::uuid, $4::uuid, $5, \
             array(select distinct x from unnest($6::text[]::uuid[]) x order by x), \
             array(select distinct x from unnest($7::text[]::uuid[]) x order by x), \
             array(select distinct x from unnest($8::text[]) x order by x), $9, $10::text::timestamptz, $11::uuid) \
     on conflict (agent_id, subject_kind, subject_id, channel_id) where revoked_at is null \
     do update set stage = excluded.stage, secret_ids = excluded.secret_ids, \
       api_connector_ids = excluded.api_connector_ids, mcp_servers = excluded.mcp_servers, \
       memory = excluded.memory, expires_at = excluded.expires_at, granted_by = excluded.granted_by, updated_at = now() \
     returning id::text";

/// 단계와 대상의 꼴(순수) — DB 의 check 와 같은 규칙을 먼저 본다.
fn well_formed(p: &Put<'_>) -> bool {
    let bare =
        p.secrets.is_empty() && p.connectors.is_empty() && p.mcp_servers.is_empty() && !p.memory;
    (1..=3).contains(&p.stage) && (!p.subject.wide() || (p.stage == 1 && bare))
}

async fn yes(
    tx: &mut Transaction<'_, Postgres>,
    sql: &'static str,
    arg: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(sql).bind(arg).fetch_one(&mut **tx).await
}

/// 허용 한 줄을 쓴다 — 쓴 줄의 id. **트랜잭션의 첫 일로** 부른다(다른 줄을 고친 뒤에 부르면 잠금 순서가 엇갈린다).
/// 거절이면 아무것도 쓰지 않는다. 커밋은 부른 쪽이 한다.
pub async fn put(
    tx: &mut Transaction<'_, Postgres>,
    p: &Put<'_>,
) -> sqlx::Result<Result<String, Refused>> {
    if !enabled() {
        return Ok(Err(Refused::Off));
    }
    if !well_formed(p) {
        return Ok(Err(Refused::BadShape));
    }
    lock(&mut *tx).await?;
    let owner: Option<Option<String>> = sqlx::query_scalar(AGENT_SQL)
        .bind(p.agent)
        .fetch_optional(&mut **tx)
        .await?;
    let Some(owner) = owner else {
        return Ok(Err(Refused::NoAgent));
    };
    if !owner.is_some_and(|o| o.eq_ignore_ascii_case(p.by))
        || !yes(tx, LIVE_PERSON_SQL, p.by).await?
    {
        return Ok(Err(Refused::NotOwner));
    }
    let target = match p.subject {
        Subject::Person(id) => yes(tx, LIVE_PERSON_SQL, id).await?,
        Subject::Group(id) => yes(tx, GROUP_SQL, id).await?,
        Subject::ChannelMembers | Subject::Anyone => true,
    };
    if !target {
        return Ok(Err(Refused::NoTarget));
    }
    if let Some(c) = p.channel
        && !yes(tx, CHANNEL_SQL, c).await?
    {
        return Ok(Err(Refused::NoTarget));
    }
    if let Some(at) = p.expires_at
        && !yes(tx, FUTURE_SQL, at).await?
    {
        return Ok(Err(Refused::Expired));
    }
    let held: bool = sqlx::query_scalar(HELD_SQL)
        .bind(p.agent)
        .bind(p.secrets)
        .bind(p.connectors)
        .bind(p.mcp_servers)
        .fetch_one(&mut **tx)
        .await?;
    if !held {
        return Ok(Err(Refused::NotHeld));
    }
    let (kind, subject) = p.subject.parts();
    let id: String = sqlx::query_scalar(UPSERT_SQL)
        .bind(p.agent)
        .bind(kind)
        .bind(subject)
        .bind(p.channel)
        .bind(p.stage)
        .bind(p.secrets)
        .bind(p.connectors)
        .bind(p.mcp_servers)
        .bind(p.memory)
        .bind(p.expires_at)
        .bind(p.by)
        .fetch_one(&mut **tx)
        .await?;
    Ok(Ok(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base<'a>(subject: Subject<'a>, stage: i16) -> Put<'a> {
        Put {
            agent: "a",
            by: "o",
            subject,
            channel: None,
            stage,
            secrets: &[],
            connectors: &[],
            mcp_servers: &[],
            memory: false,
            expires_at: None,
        }
    }

    #[test]
    fn wide_subjects_are_stage_one_and_bare() {
        for s in [Subject::Anyone, Subject::ChannelMembers] {
            assert!(well_formed(&base(s, 1)));
            assert!(!well_formed(&base(s, 2)));
            let mut p = base(s, 1);
            p.memory = true;
            assert!(!well_formed(&p));
            let one = ["x".to_owned()];
            let mut p = base(s, 1);
            p.mcp_servers = &one;
            assert!(!well_formed(&p));
        }
    }

    #[test]
    fn stage_is_one_to_three() {
        for (n, ok) in [(0, false), (1, true), (3, true), (4, false)] {
            assert_eq!(well_formed(&base(Subject::Person("p"), n)), ok, "{n}");
        }
    }

    /// 고쳐 쓸 때 옛 값이 남는 칸이 없다.
    #[test]
    fn rewrite_covers_every_value_column() {
        for c in [
            "stage",
            "secret_ids",
            "api_connector_ids",
            "mcp_servers",
            "memory",
            "expires_at",
            "granted_by",
        ] {
            assert!(UPSERT_SQL.contains(&format!("{c} = excluded.{c}")), "{c}");
        }
    }
}
