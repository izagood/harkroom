//! 일에 묶은 위임장으로 본 머지 판정의 읽기와, 임대의 위임장으로 본 판정과의 견줌(**기록만**). 머지 판정 자체는
//! [`super::merge_work_judge`] 이고 여기의 [`reach`] 를 쓴다. 그 판정이 켜지면 견줌은 돌지 않는다.
//!
//! - 지금 판정은 턴 임대에 실린 위임장으로 줄을 찾는다. 새 판정은 임대에 적힌 권한용 일([`super::wake_origin`])의 **뿌리**에서 출발해,
//!   그 뿌리가 선 스레드의 살아 있는 위임장을 판정할 때 찾는다. 두 결과를 나란히 적어 견준다([`KIND_AUTH_WORK_MERGE`]).
//! - 새 판정은 모르면 닫는다. 닫는 차례와 이름은 [`Closed`] 이고, 다 지나면 지금과 같은 줄 찾기([`super::mandate_line_match`])가
//!   저장소·기한·횟수·에이전트를 본다. 다른 스레드로 넘긴 일도 뿌리 위임장의 줄을 그대로 쓴다(소유자 결정 2026-12-25).
//! - 취소는 [`super::wake_origin::canceled`] 하나로 읽는다 — 취소의 뜻을 넓힐 때 여기는 고치지 않는다.
//! - 판정을 가르지 않는 사실은 따로 적는다([`Seen`]): 일괄·거울 답, 턴이 선 뒤 온 다른 사람 글, 담당의 소식으로 깬 턴, 취소된 일보다
//!   먼저 건 감시, 일이 빈 까닭. 넓힐지·막을지는 이 건수를 보고 정한다.
//! - 1회 승인으로 지난 머지는 두 길을 견주지 않는다(`approval`) — 그 길은 일과 무관하게 남는다.
//! - 판정 밖에서 돈다: [`merge_shadow`] 는 다른 연결에서 읽기만 하고, 실패는 `error` 한 줄과 로그(오류 종류만)로 삼킨다.
//! - 기록에는 id 와 갈래만 싣는다 — 이름·저장소·글은 싣지 않는다.
//! - 못 적은 멈춤을 감사와 견주는 문장은 [`STOPS_SQL`] 이다(읽는 법은 `docs/work-model.md`).
use super::mandate_line_match::{self, MergeAction};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::OnceLock;

/// 기록에 드는 권한 — 전부 읽기다. 줄 찾기는 [`mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES`], 일은
/// [`super::wake_origin::AUTH_WORK_PRIVILEGES`] 를 따로 본다(`main.rs`). 하나라도 없으면 기록하지 않는다.
pub const SHADOW_PRIVILEGES: &[(&str, &str)] = &[
    ("wake", "SELECT"),
    ("message", "SELECT"),
    ("account", "SELECT"),
    ("auth_work", "SELECT"),
    ("auth_work_card", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("pr_watch_subscriber.watch_id", "SELECT"),
    ("pr_watch_subscriber.account_id", "SELECT"),
    ("pr_watch_subscriber.thread_root_id", "SELECT"),
    ("pr_watch_subscriber.created_at", "SELECT"),
    ("secret_turn_lease.principal_account_id", "SELECT"),
    ("mandate.root_message_id", "SELECT"),
    ("mandate.end_reason", "SELECT"),
    // 이 판보다 앞서 생긴 일을 가르는 때([`FLOOR_SQL`]).
    ("schema_migration_run.name", "SELECT"),
    ("schema_migration_run.outcome", "SELECT"),
    ("schema_migration_run.ended_at", "SELECT"),
];

/// 머지 판정 하나의 견줌 — `value` 는 두 판정이 같으면 1·다르면 0(견주지 못했으면 없음), `ref_id` 는 임대 id, `detail` 은 [`detail`].
pub const KIND_AUTH_WORK_MERGE: &str = "auth_work.merge_shadow";

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기록을 켠다(프로세스에 한 번). 두 번째 부름은 무시한다.
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

/// 새 판정이 닫은 까닭. 위에서부터 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// 임대에 일이 없다 — 까닭은 [`Seen::blank`].
    NoWork,
    /// 턴의 깨움이 없거나, 출처가 안 적힌 깨움이 섞였다.
    Unrecorded,
    /// 일이나 조상이 없거나, 뿌리까지 닿지 못하거나, 사슬의 뿌리·시킨 사람이 서로 다르다.
    Broken,
    /// 취소를 읽는 범위를 맞춘 판(287)이 돌기 전에 생긴 일이 사슬에 있다.
    TooOld,
    /// 만들 때의 소유자를 모르는 일이 사슬에 있다.
    OwnerUnknown,
    /// 이 턴의 에이전트가 그 일의 담당이 아니다.
    NotAssignee,
    Canceled,
    /// 취소됐는지 읽지 못했다.
    CancelUnknown,
    /// 시킨 사람이 살아 있는 사람 계정이 아니다.
    RequesterGone,
    /// 뿌리의 스레드에 살아 있는 위임장이 없다.
    NoMandate,
    /// 그 스레드의 위임장이 끝나기 전에 만든 뿌리다 — 뒤에 선 위임장을 얻지 않는다.
    EndedBefore,
    /// 위임장을 맡긴 사람이 뿌리를 시킨 사람이 아니다.
    OtherDelegator,
    /// 사슬의 담당 가운데 만들 때나 지금의 소유자가 위임장 주인이 아닌 에이전트가 있다.
    OtherOwner,
    /// 이 머지를 덮는 줄이 없다.
    NoLine,
}

impl Closed {
    pub const fn code(self) -> &'static str {
        match self {
            Closed::NoWork => "no_work",
            Closed::Unrecorded => "unrecorded",
            Closed::Broken => "broken",
            Closed::TooOld => "too_old",
            Closed::OwnerUnknown => "owner_unknown",
            Closed::NotAssignee => "not_assignee",
            Closed::Canceled => "canceled",
            Closed::CancelUnknown => "cancel_unknown",
            Closed::RequesterGone => "requester_gone",
            Closed::NoMandate => "no_mandate",
            Closed::EndedBefore => "ended_before",
            Closed::OtherDelegator => "other_delegator",
            Closed::OtherOwner => "other_owner",
            Closed::NoLine => "no_line",
        }
    }
}

/// 이보다 앞서 생긴 일은 판정에 쓰지 않는다 — 287 이 이 DB 에 적용되고 10분 뒤. 적용은 새 판이 뜨는 처음에 끝나고 그 뒤에도 옛 판이
/// 잠시 함께 돌며 일을 만들므로, 옛 판이 다 끝날 틈을 둔다. 줄이 없으면 null(닫는다). 287 보다 앞선 판으로 되돌렸다가 다시 올리면
/// 이 때는 움직이지 않는다 — 그 사이에 생긴 일을 가르려면 이 값을 고쳐야 한다.
pub const FLOOR_SQL: &str = "select (max(r.ended_at) + interval '10 minutes')::text from schema_migration_run r \
      where r.name = '287_auth_work_cancel_reach.sql' and r.outcome = 'applied'";

/// 임대 `$1`(에이전트 `$2` 의 것) — 일, 그 턴을 깨운 출처들, 원인이 답을 받은 카드면 일괄·글 답(`answeredVia`)인가와 거울인가.
pub const LEASE_SQL: &str = "select l.auth_work_id::text, \
            (select string_agg(distinct w.origin, ',' order by w.origin) from wake w \
              where w.account_id = l.agent_id and w.message_id = l.cause_message_id and w.state <> 'canceled'), \
            coalesce(m.meta->'ask'->>'answeredVia', '') <> '', \
            coalesce(m.meta->'ask'->>'mirrorOf', '') <> '' \
       from secret_turn_lease l left join message m on m.id = l.cause_message_id \
      where l.id = $1::uuid and l.agent_id = $2::uuid";

/// 일 `$1` 의 사슬. `$2` 는 [`FLOOR_SQL`] 의 값.
pub const CHAIN_SQL: &str = "with recursive up as (\
       select k.id, k.root_id, k.parent_id, k.requester_account_id, k.assignee_account_id, k.assignee_owner_id, \
              k.thread_root_id, k.created_at from auth_work k where k.id = $1::uuid \
       union \
       select p.id, p.root_id, p.parent_id, p.requester_account_id, p.assignee_account_id, p.assignee_owner_id, \
              p.thread_root_id, p.created_at from up join auth_work p on p.id = up.parent_id) \
     select max(up.id::text) filter (where up.parent_id is null and up.id = up.root_id) as root, \
            count(distinct up.root_id) = 1 and count(distinct up.requester_account_id) = 1 as whole, \
            max(up.requester_account_id::text) as requester, \
            max(up.assignee_account_id::text) filter (where up.id = $1::uuid) as assignee, \
            max(up.thread_root_id::text) filter (where up.parent_id is null) as root_thread, \
            max(up.thread_root_id::text) filter (where up.id = $1::uuid) as thread, \
            coalesce(bool_and(up.created_at > $2::timestamptz), false) as fresh, \
            count(*) = count(up.assignee_owner_id) as owned, \
            array_agg(distinct coalesce(up.assignee_owner_id::text, '')) as then_owners, \
            array_agg(distinct coalesce(g.owner_account_id::text, '')) as now_owners, \
            coalesce(bool_or(h.id is not null), false) as requester_live, \
            count(*)::int8 as depth \
       from up left join agent_config g on g.account_id = up.assignee_account_id \
       left join account h on h.id = up.requester_account_id and h.kind = 'human' and h.disabled_at is null and h.deleted_at is null \
     having count(*) > 0";

/// 뿌리 일 `$1` 의 스레드에서 선, 살아 있는 위임장(주인·맡긴 사람)과, 그 뿌리보다 늦게 끝난 위임장이 있으면 마지막으로 끝난 까닭.
/// 7일 쉼·줄의 유효성은 줄 찾기가 본다. 자동화 위임장은 치지 않는다.
pub const MANDATE_SQL: &str = "select m.id::text, m.owner_account_id::text, coalesce(m.delegator_account_id, m.owner_account_id)::text, \
            (select coalesce(e.end_reason, 'unknown') from mandate e \
              where e.root_message_id = r.thread_root_id and e.automation_id is null and e.ended_at >= r.created_at \
              order by e.ended_at desc limit 1) \
       from auth_work r \
       left join mandate m on m.root_message_id = r.thread_root_id and m.automation_id is null and m.ended_at is null \
      where r.id = $1::uuid";

/// 임대 `$1` 의 턴이 선 뒤 그 스레드에 `$2`(시킨 사람 — 빈 글자면 임대의 사람) 아닌 사람의 글이 왔나. 같은 원인으로 다시 받은 임대가
/// 있으면 처음 것부터 센다. 에이전트 이름으로 나간 자동화 글은 그 자동화의 주인이 쓴 것으로 센다. 시킨 사람을 모르면 null.
pub const OTHERS_SQL: &str = "with t as (\
       select l.thread_root_id, coalesce(nullif($2, '')::uuid, l.principal_account_id) as asked, \
              (select min(f.created_at) from secret_turn_lease f \
                where f.agent_id = l.agent_id and f.cause_message_id = l.cause_message_id and f.thread_root_id = l.thread_root_id) as since \
         from secret_turn_lease l where l.id = $1::uuid) \
     select case when t.asked is not null then exists (\
              select 1 from message m join account a on a.id = m.author_id \
               where m.thread_root_id = t.thread_root_id and m.kind = 'user' and m.deleted_at is null \
                 and ((a.kind = 'human' and m.author_id <> t.asked) \
                   or (a.kind = 'agent' and m.meta ? 'automation' \
                     and m.meta->'automation'->>'ownerId' is distinct from t.asked::text)) \
                 and m.created_at > t.since) end \
       from t";

/// 취소된 일 `$1` 의 감시로 깬 턴(임대 `$2`)인데, 그 감시 구독이 그 일보다 먼저 걸렸나 — 앞선 일의 감시까지 막힌 경우다.
pub const OLDER_WATCH_SQL: &str = "select exists (\
       select 1 from secret_turn_lease l join message m on m.id = l.cause_message_id \
         join pr_watch_subscriber s on s.account_id = l.agent_id and s.thread_root_id = l.thread_root_id \
          and s.watch_id::text = m.meta->'prWatch'->>'watchId' \
         join auth_work k on k.id = $1::uuid and s.created_at < k.created_at \
        where l.id = $2::uuid)";

/// 임대 `$1` 의 일이 빈 까닭 — 의도한 빈칸을 이름으로 가른다.
pub const BLANK_SQL: &str = "select case \
         when o.has @> array['quota_wait'] then 'quota_wait' \
         when o.has @> array['ask_answered'] then case \
           when exists (select 1 from auth_work_card c where c.message_id = m.id) then 'card_other_person' \
           when exists (select 1 from secret_turn_lease p join auth_work k on k.id = p.auth_work_id \
                 where p.agent_id = m.author_id and p.cause_message_id = m.cause_message_id \
                   and k.assignee_account_id <> p.agent_id) then 'card_by_called' \
           else 'card_unknown' end \
         when o.has && array['delegation_done', 'delegation_update'] then case \
           when exists (select 1 from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
                 where d.lead_account_id = l.agent_id and d.thread_root_id = coalesce(m.thread_root_id, m.id) \
                   and i.delegate_account_id = m.author_id and i.outcome in ('closed', 'failed', 'timeout')) then 'late_report' \
           when exists (select 1 from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
                 where d.lead_account_id = l.agent_id and d.thread_root_id = coalesce(m.thread_root_id, m.id) \
                   and i.delegate_account_id = m.author_id and i.outcome = 'canceled') then 'canceled_report' \
           else 'delegation_unknown' end \
         else 'other' end \
       from secret_turn_lease l left join message m on m.id = l.cause_message_id \
       cross join lateral (select coalesce(array_agg(w.origin), '{}') as has from wake w \
              where w.account_id = l.agent_id and w.message_id = l.cause_message_id and w.state <> 'canceled') o \
      where l.id = $1::uuid";

/// 사람이 멈춘 턴마다 취소가 적혔는지 견준다(`$1`~`$2` 사이의 감사 줄).
pub const STOPS_SQL: &str = include_str!("../../scripts/auth-work-stops.sql");

/// 견줌 한 건에서 읽은 사실.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub work: Option<String>,
    pub root: Option<String>,
    /// 뿌리를 시킨 사람.
    pub requester: Option<String>,
    /// 사슬의 일 수(뿌리면 1).
    pub depth: Option<i64>,
    /// 뿌리와 다른 스레드에서 도는 일인가.
    pub other_thread: Option<bool>,
    /// 턴을 깨운 출처들(쉼표로 이은 것).
    pub origins: Option<String>,
    /// 일이 비었으면 그 까닭([`BLANK_SQL`]).
    pub blank: Option<String>,
    /// 원인이 일괄·글로 받은 카드 답인가 / 거울 카드인가 — 지금 판정은 둘 다 사람의 부름으로 치지 않는다.
    pub indirect_answer: bool,
    pub mirror_answer: bool,
    /// 턴이 선 뒤 다른 사람의 글이 왔나. 시킨 사람을 모르면 없음.
    pub others_spoke: Option<bool>,
    /// 취소로 닫았는데 그 감시는 취소된 일보다 먼저 걸렸나.
    pub older_watch: Option<bool>,
    pub mandate: Option<String>,
    /// 앞선 위임장이 끝난 까닭([`Closed::EndedBefore`] 일 때).
    pub end_reason: Option<String>,
    pub line: Option<String>,
    /// 줄에 에이전트가 적혀 있나.
    pub line_named: Option<bool>,
}

/// 머지 판정 하나에서 들고 나가는 사실(소유 값).
#[derive(Debug, Clone)]
pub struct MergeFacts {
    pub agent: String,
    pub channel: Option<String>,
    pub thread: Option<String>,
    pub lease: String,
    /// 지금 판정 — `allowed` 또는 거절 코드.
    pub verdict: String,
    /// 1회 승인으로 지났나.
    pub approval: bool,
    /// 지금 판정이 방금 쓴 줄 — 새 판정은 쓰기 전의 횟수로 본다.
    pub used_line: Option<String>,
    pub repo: String,
    pub pr: Option<i64>,
    pub head: Option<String>,
    pub gh_user: Option<String>,
}

type LeaseFacts = (Option<String>, Option<String>, Option<bool>, Option<bool>);

struct Chain {
    root: Option<String>,
    whole: bool,
    requester: Option<String>,
    assignee: Option<String>,
    root_thread: Option<String>,
    thread: Option<String>,
    fresh: bool,
    owned: bool,
    then_owners: Vec<String>,
    now_owners: Vec<String>,
    requester_live: bool,
    depth: i64,
}

impl Chain {
    fn of(r: &sqlx::postgres::PgRow) -> sqlx::Result<Chain> {
        use sqlx::Row;
        Ok(Chain {
            root: r.try_get("root")?,
            whole: r.try_get("whole")?,
            requester: r.try_get("requester")?,
            assignee: r.try_get("assignee")?,
            root_thread: r.try_get("root_thread")?,
            thread: r.try_get("thread")?,
            fresh: r.try_get("fresh")?,
            owned: r.try_get("owned")?,
            then_owners: r.try_get("then_owners")?,
            now_owners: r.try_get("now_owners")?,
            requester_live: r.try_get("requester_live")?,
            depth: r.try_get("depth")?,
        })
    }
}

type MandateFacts = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 새 판정 — 닫은 까닭(허락이면 `None`)과 읽은 사실. 읽기만 한다.
pub async fn judge(pool: &PgPool, f: &MergeFacts) -> sqlx::Result<(Option<Closed>, Seen)> {
    let mut seen = Seen::default();
    let closed = decide(pool, f, &mut seen).await?;
    seen.others_spoke = sqlx::query_scalar::<_, Option<bool>>(OTHERS_SQL)
        .bind(&f.lease)
        .bind(seen.requester.as_deref().unwrap_or(""))
        .fetch_optional(pool)
        .await?
        .flatten();
    if closed == Some(Closed::NoWork) {
        seen.blank = sqlx::query_scalar(BLANK_SQL)
            .bind(&f.lease)
            .fetch_optional(pool)
            .await?;
    }
    if closed == Some(Closed::Canceled) && has(&seen.origins, "pr_watch") {
        seen.older_watch = sqlx::query_scalar(OLDER_WATCH_SQL)
            .bind(seen.work.as_deref())
            .bind(&f.lease)
            .fetch_optional(pool)
            .await?;
    }
    Ok((closed, seen))
}

/// 깨움의 출처들이 모두 적혀 있나 — 깨움이 없거나 `unrecorded` 가 섞였으면 아니다.
pub(crate) fn recorded(origins: &Option<String>) -> bool {
    origins.is_some() && !has(origins, "unrecorded")
}

/// 원인 글 `$2` 가 에이전트 `$1` 을 깨운 출처들. [`LEASE_SQL`] 의 둘째 칸과 같은 값이다.
pub(crate) const ORIGINS_SQL: &str = "select string_agg(distinct w.origin, ',' order by w.origin) from wake w \
      where w.account_id = $1::uuid and w.message_id = $2::uuid and w.state <> 'canceled'";

/// `cause` 로 깬 `agent` 의 턴을 판정이 출처 때문에 닫지 않나([`Closed::Unrecorded`]) — 권한 카드가 같은 물음을 한다.
pub async fn origin_recorded(
    conn: &mut sqlx::PgConnection,
    agent: &str,
    cause: Option<&str>,
) -> sqlx::Result<bool> {
    let origins: Option<String> = sqlx::query_scalar(ORIGINS_SQL)
        .bind(agent)
        .bind(cause)
        .fetch_one(conn)
        .await?;
    Ok(recorded(&origins))
}

pub(crate) fn has(origins: &Option<String>, one: &str) -> bool {
    origins
        .as_deref()
        .is_some_and(|o| o.split(',').any(|x| x == one))
}

/// 일 하나가 지금 닿는 곳 — 뿌리와, 그 뿌리의 스레드에 살아 있는 위임장.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    pub root: String,
    /// 뿌리를 시킨, 살아 있는 사람.
    pub requester: String,
    /// 사슬의 담당 모두의, 만들 때와 지금의 소유자. 하나로 모이지 않으면 비운다(위임장이 있으면 늘 그 주인이다).
    pub owner: Option<String>,
    /// 줄의 유효성(7일 쉼 등)은 보지 않는다. 없으면 비운다.
    pub mandate: Option<String>,
}

/// 일 하나의 뿌리와, 그 뿌리를 시킨 살아 있는 사람.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rooted {
    pub root: String,
    pub requester: String,
    /// 사슬의 담당들의, 만들 때와 지금의 소유자. 모르면 빈 글자가 섞인다.
    pub owners: Vec<String>,
}

/// 일 `work` 을 맡은 `agent` 의 뿌리 — 사슬이 끊겼거나, 담당이 아니거나, 멈췄거나, 시킨 사람이 없으면 그 까닭. 위임장은 보지 않는다.
/// [`reach`] 와 설정 변경 판정([`super::setting_judge`])이 같이 쓴다. 읽기만 한다.
pub async fn rooted(
    conn: &mut sqlx::PgConnection,
    work: &str,
    agent: &str,
    seen: &mut Seen,
) -> sqlx::Result<Result<Rooted, Closed>> {
    let floor: Option<String> = sqlx::query_scalar(FLOOR_SQL).fetch_one(&mut *conn).await?;
    let chain = sqlx::query(CHAIN_SQL)
        .bind(work)
        .bind(floor)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(c) = chain.as_ref().map(Chain::of).transpose()? else {
        return Ok(Err(Closed::Broken));
    };
    seen.depth = Some(c.depth);
    let (Some(root), true) = (c.root, c.whole) else {
        return Ok(Err(Closed::Broken));
    };
    seen.root = Some(root.clone());
    seen.requester = c.requester.clone();
    seen.other_thread = Some(c.root_thread != c.thread);
    if !c.fresh {
        return Ok(Err(Closed::TooOld));
    }
    if !c.owned {
        return Ok(Err(Closed::OwnerUnknown));
    }
    if c.assignee.as_deref() != Some(agent) {
        return Ok(Err(Closed::NotAssignee));
    }
    match super::wake_origin::canceled(conn, work).await {
        Some(false) => {}
        Some(true) => return Ok(Err(Closed::Canceled)),
        None => return Ok(Err(Closed::CancelUnknown)),
    }
    let (Some(requester), true) = (c.requester, c.requester_live) else {
        return Ok(Err(Closed::RequesterGone));
    };
    let owners = c.then_owners.into_iter().chain(c.now_owners).collect();
    Ok(Ok(Rooted {
        root,
        requester,
        owners,
    }))
}

/// 일 `work` 을 맡은 `agent` 가 어느 위임장에 닿나 — 닫히면 그 까닭. 머지 판정([`judge`])과 권한 카드([`super::card_work`])가
/// 같은 함수를 쓴다: 카드가 「더할 수 있다」고 하면 판정도 그 위임장을 찾는다. 읽기만 한다.
pub async fn reach(
    conn: &mut sqlx::PgConnection,
    work: &str,
    agent: &str,
    seen: &mut Seen,
) -> sqlx::Result<Result<Reach, Closed>> {
    let Rooted {
        root,
        requester,
        owners,
    } = match rooted(conn, work, agent, seen).await? {
        Ok(r) => r,
        Err(closed) => return Ok(Err(closed)),
    };
    let m: Option<MandateFacts> = sqlx::query_as(MANDATE_SQL)
        .bind(&root)
        .fetch_optional(&mut *conn)
        .await?;
    let (mandate, owner, delegator, ended) = m.unwrap_or_default();
    seen.mandate = mandate.clone();
    if ended.is_some() {
        seen.end_reason = ended;
        return Ok(Err(Closed::EndedBefore));
    }
    let mut owners = owners.iter();
    let (Some(mandate), Some(owner)) = (mandate, owner) else {
        let first = owners.next().filter(|o| !o.is_empty()).cloned();
        let owner = first.filter(|o| owners.all(|x| x == o));
        return Ok(Ok(Reach {
            root,
            requester,
            owner,
            mandate: None,
        }));
    };
    if delegator.as_deref() != Some(requester.as_str()) {
        return Ok(Err(Closed::OtherDelegator));
    }
    if owners.any(|o| *o != owner) {
        return Ok(Err(Closed::OtherOwner));
    }
    Ok(Ok(Reach {
        root,
        requester,
        owner: Some(owner),
        mandate: Some(mandate),
    }))
}

async fn decide(pool: &PgPool, f: &MergeFacts, seen: &mut Seen) -> sqlx::Result<Option<Closed>> {
    let lease: Option<LeaseFacts> = sqlx::query_as(LEASE_SQL)
        .bind(&f.lease)
        .bind(&f.agent)
        .fetch_optional(pool)
        .await?;
    let Some((work, origins, indirect, mirror)) = lease else {
        return Ok(Some(Closed::NoWork));
    };
    seen.origins = origins;
    seen.indirect_answer = indirect == Some(true);
    seen.mirror_answer = mirror == Some(true);
    let Some(work) = work else {
        return Ok(Some(Closed::NoWork));
    };
    seen.work = Some(work.clone());
    if !recorded(&seen.origins) {
        return Ok(Some(Closed::Unrecorded));
    }
    let reached = {
        let mut conn = pool.acquire().await?;
        reach(&mut conn, &work, &f.agent, seen).await?
    };
    let mandate = match reached {
        Err(closed) => return Ok(Some(closed)),
        Ok(Reach { mandate: None, .. }) => return Ok(Some(Closed::NoMandate)),
        Ok(Reach {
            mandate: Some(m), ..
        }) => m,
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let action = MergeAction {
        repo: &f.repo,
        pr: f.pr,
        head: f.head.as_deref(),
        gh_user: f.gh_user.as_deref(),
        ci_override: false,
    };
    let line = mandate_line_match::find_line_before(
        pool,
        &mandate,
        &f.agent,
        &f.lease,
        &action,
        now_ms,
        f.used_line.as_deref(),
    )
    .await?;
    let Some((line, named)) = line else {
        return Ok(Some(Closed::NoLine));
    };
    seen.line = Some(line.id);
    seen.line_named = Some(named);
    Ok(None)
}

/// 두 판정의 견줌 — (갈래, 같은가). `new_only` 는 새 판정만 허락, `old_only` 는 지금 판정만 허락이다.
pub fn branch(
    allowed: bool,
    approval: bool,
    closed: Option<Closed>,
) -> (&'static str, Option<bool>) {
    match (allowed, closed) {
        _ if approval => ("approval", None),
        (true, None) => ("both_allow", Some(true)),
        (false, Some(_)) => ("both_deny", Some(true)),
        (false, None) => ("new_only", Some(false)),
        (true, Some(_)) => ("old_only", Some(false)),
    }
}

/// 기록 한 줄의 `detail`.
pub fn detail(branch: &str, verdict: &str, closed: Option<Closed>, seen: &Seen, ms: u64) -> Value {
    json!({
        "branch": branch,
        "verdict": verdict,
        "closed": closed.map(Closed::code),
        "blank": seen.blank,
        "work": seen.work,
        "root": seen.root,
        "requester": seen.requester,
        "depth": seen.depth,
        "otherThread": seen.other_thread,
        "origins": seen.origins,
        "news": has(&seen.origins, "delegation_update"),
        "indirectAnswer": seen.indirect_answer,
        "mirrorAnswer": seen.mirror_answer,
        "othersSpoke": seen.others_spoke,
        "olderWatch": seen.older_watch,
        "mandate": seen.mandate,
        "endReason": seen.end_reason,
        "line": seen.line,
        "lineNamed": seen.line_named,
        "ms": ms,
    })
}

/// 견주고 기록할 한 줄을 만든다. 실패는 `error` 갈래다.
pub async fn compare(pool: &PgPool, f: MergeFacts) -> super::measure::Event {
    let started = std::time::Instant::now();
    let ((branch, agree), closed, seen) = match judge(pool, &f).await {
        Ok((closed, seen)) => (
            branch(f.verdict == "allowed", f.approval, closed),
            closed,
            seen,
        ),
        Err(e) => {
            eprintln!(
                "auth work: merge shadow skipped ({})",
                crate::db_trace::kind(&e)
            );
            (("error", None), None, Seen::default())
        }
    };
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    super::measure::Event {
        kind: KIND_AUTH_WORK_MERGE,
        value: agree.map(i64::from),
        detail: Some(detail(branch, &f.verdict, closed, &seen, ms)),
        account_id: Some(f.agent),
        channel_id: f.channel,
        thread_root_id: f.thread,
        ref_id: Some(f.lease),
    }
}

/// 머지 판정이 난 자리에서 부른다 — 기다리지 않는다. 꺼져 있거나 런타임 밖이면 아무것도 하지 않는다. 끝난·만료 임대의 거절은
/// 어느 길로도 허락되지 않으므로 견주지 않는다.
pub fn merge_shadow(f: impl FnOnce() -> MergeFacts) {
    if super::merge_work_judge::on() {
        return;
    }
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let f = f();
    if f.verdict == "lease_invalid" {
        return;
    }
    rt.spawn(async move { super::measure::record(compare(pool, f).await) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_name_who_would_allow() {
        assert_eq!(branch(true, false, None), ("both_allow", Some(true)));
        assert_eq!(branch(false, false, None), ("new_only", Some(false)));
        assert_eq!(
            branch(true, false, Some(Closed::NoLine)),
            ("old_only", Some(false))
        );
        assert_eq!(
            branch(false, false, Some(Closed::Canceled)),
            ("both_deny", Some(true))
        );
        assert_eq!(branch(true, true, None), ("approval", None));
    }

    #[test]
    fn origins_match_whole_names() {
        let o = Some("pr_watch_lead,scheduled".to_owned());
        assert!(!has(&o, "pr_watch"));
        assert!(has(&o, "scheduled"));
        assert!(!has(&None, "scheduled"));
    }

    #[test]
    fn the_floor_names_a_real_migration() {
        let name = FLOOR_SQL.split('\'').find(|s| s.ends_with(".sql")).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        assert!(dir.join(name).is_file(), "{name}");
    }

    #[test]
    fn every_statement_only_reads() {
        for sql in [
            FLOOR_SQL,
            LEASE_SQL,
            CHAIN_SQL,
            MANDATE_SQL,
            OTHERS_SQL,
            OLDER_WATCH_SQL,
            BLANK_SQL,
            STOPS_SQL,
        ] {
            let s = sql.to_lowercase();
            for w in ["insert into", "update ", "delete from", "for update"] {
                assert!(!s.contains(w), "{w}: {sql}");
            }
        }
        assert!(SHADOW_PRIVILEGES.iter().all(|(_, p)| *p == "SELECT"));
    }
}
