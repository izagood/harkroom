//! 시킨 일의 머지 — 일로 본 판정([`super::merge_work_judge`])이 **맞는 머지 줄이 없어서만** 닫혔을 때 이어서 본다. 기본은 꺼짐이고,
//! 켜도 [`OWNERS_ENV`] 에 적힌 소유자가 자기 에이전트에게 시킨 일에만 듣는다.
//!
//! 줄 말고는 모두 그대로 본다: 살아 있는 일·시킨 사람·소유자·위임장([`reach`]), 7일 쉼, 위임장 잠금. 그 위에 아래 가운데 하나가 있어야 한다.
//! - `pushed`: 같은 사람이 같은 뿌리 스레드에서 시킨, 살아 있는 일의 턴이 이 저장소·브랜치에 바로 이 head 를 올렸다. GitHub 이 말한 올린
//!   시각이 그 턴의 임대가 선 뒤이고, 그보다 먼저 이 head 를 적은 다른 묶음이 없다.
//! - `named`: 시킨 사람이 그 스레드에서 일을 시킨 글에 이 PR 의 머지를 콕 집어 적었다([`super::merge_named`]). 하루 안의, 고치지 않은
//!   글만이고, 이 브랜치에 다른 묶음이 올린 것이 없어야 한다.
//!
//! 근거에서 빼는 것: 계획 단계 카드의 답으로 깬 턴과 거기서 이어진 턴(둘 다), 목적 다시 알림·알리는 부름으로 이은 일(`named`).
//! 시킨 사람이 하지 말라고 했으면([`last_word`]) 올린 것도 시킨 글도 근거가 아니다. 막는 말은 일이 오간 스레드들의 그 사람 글과 그
//! 사람이 선택 카드에 답한 것 전부에서 읽고, 시킨 말은 일을 시킨 글에서만 읽는다. 머지 줄이나 머지 허락을 거뒀거나 머지 카드를 거절한 뒤도
//! 닫는다([`LINES_SQL`]·[`TAKEN_SQL`]·[`DENIED_SQL`]).
//! 공개 저장소는 이 head 의 security OK 기록이 있어야 한다. 비공개인지 모르면 공개로 본다.
//!
//! 못 읽거나 모르면 닫는다 — 닫히면 지금처럼 카드다. 에이전트가 쓴 글은 근거로 읽지 않는다.
use super::auth_work_shadow::{LEASE_SQL, Reach, Seen, has, reach, recorded};
use super::mandate_line_match::MergeAction;
use super::mandate_line_write::LOCK_MANDATE_SHARE;
use super::merge_approval_peek::repo_scope;
use super::merge_named::{Pr, Said, declines, gives_work, said, takes_back};
use super::msg_read::is_uuid;
use super::review_verdict::{Gates, Now, Standing, latest, standing};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::OnceLock;

/// 켤 소유자 계정 id 목록(`<uuid>,<uuid>`). 없거나 한 칸이라도 꼴이 틀리면 꺼짐이다.
pub const OWNERS_ENV: &str = "HARKROOM_MERGE_ASKED_OWNERS";

/// 공개 저장소에서 보는 검토 게이트.
const GATE: &str = "security";

/// [`super::merge_work_judge`] 가 쓰는 권한에 더해 드는 것 — 모두 읽기다.
pub const ASKED_JUDGE_PRIVILEGES: &[(&str, &str)] = &[
    ("work_push", "SELECT"),
    ("review_verdict", "SELECT"),
    ("mandate_line", "SELECT"),
    ("permission_request", "SELECT"),
    ("merge_denial", "SELECT"),
    ("merge_grant_revoked", "SELECT"),
    ("account_grant.account_id", "SELECT"),
    ("account_grant.capability", "SELECT"),
    ("account_grant.scope", "SELECT"),
    ("account_grant.granted_at", "SELECT"),
    ("account_grant.granted_by", "SELECT"),
];

static OWNERS: OnceLock<Vec<String>> = OnceLock::new();

/// 목록 읽기 — 꼴이 틀리면 통째로 빈 목록이다.
pub fn parse_owners(v: Option<&str>) -> Vec<String> {
    let ids: Vec<String> = v
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    if ids.iter().all(|i| is_uuid(i)) {
        ids
    } else {
        vec![]
    }
}

/// 켠다(프로세스에 한 번).
pub fn enable(owners: Vec<String>) {
    let _ = OWNERS.set(owners);
}

/// 켜져 있으면 그 소유자들.
pub fn owners() -> Option<&'static [String]> {
    OWNERS.get().map(Vec::as_slice).filter(|o| !o.is_empty())
}

/// 머지할 것. PR 의 사실은 오퍼레이터가 GitHub 에서 읽은 값이고, 못 읽었으면 비어 있다.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    pub agent: &'a str,
    pub lease: &'a str,
    pub action: &'a MergeAction<'a>,
    pub head_ref: Option<&'a str>,
    pub cross_repo: Option<bool>,
    pub private: Option<bool>,
    pub base_ref: Option<&'a str>,
}

/// 판정 하나.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    /// 닫은 까닭. 비면 허락이다.
    pub closed: Option<&'static str>,
    /// 허락의 근거 — `pushed` · `named`.
    pub via: Option<&'static str>,
    pub requester: Option<String>,
    pub mandate: Option<String>,
    /// 근거가 된 push 를 적은 임대.
    pub push_lease: Option<String>,
    /// 공개 저장소에서 쓴 검토 기록.
    pub verdict: Option<String>,
}

impl Asked {
    pub fn allowed(&self) -> bool {
        self.closed.is_none() && self.via.is_some()
    }

    /// 머지 감사의 `asked` 칸 — id 와 갈래만.
    pub fn audit(&self) -> Value {
        json!({
            "closed": self.closed,
            "via": self.via,
            "pushLeaseId": self.push_lease,
            "verdictId": self.verdict,
        })
    }
}

/// 일 `$1` 로 도는 임대 `$2` 의 턴이, 출처 `$3` 으로 깬 턴이거나 그런 턴에서 이어졌나. 이어진 것을 따로 적는 칸이 없어 좁게 본다:
/// 같은 일에서 그런 턴이 먼저 돌았으면 이어진 것으로 본다(사람 글이나 그 일을 맡긴 글로 바로 깬 턴은 빼고). 위쪽 일은 그런 턴이 돈 뒤에
/// 아래 일이 생겼을 때만이다.
const FOLLOWS_SQL: &str = "with recursive up as (\
       select k.id, k.parent_id, k.assignee_account_id, k.created_at, null::timestamptz as below from auth_work k where k.id = $1::uuid \
       union all \
       select p.id, p.parent_id, p.assignee_account_id, p.created_at, up.created_at from up join auth_work p on p.id = up.parent_id), \
     me as (\
       select l.id, l.created_at, \
              coalesce((select bool_and(w.origin in ('human_post', 'human_reply', 'message_edit', 'delegation')) from wake w \
                         where w.account_id = l.agent_id and w.message_id = l.cause_message_id), false) as direct \
         from secret_turn_lease l where l.id = $2::uuid) \
     select coalesce((select true from up cross join me \
         join secret_turn_lease s on s.agent_id = up.assignee_account_id and s.auth_work_id = up.id \
         join wake o on o.account_id = s.agent_id and o.message_id = s.cause_message_id and o.origin = any($3::text[]) \
        where case when up.below is null then s.id = me.id or (s.created_at <= me.created_at and not me.direct) \
                   else s.created_at <= up.below end \
        limit 1), not exists (select 1 from me))";

/// 뿌리 `$1` 의 스레드에서, 같은 사람이 처음 시킨 뒤에 끝난 위임장이 있나.
const ENDED_SQL: &str = "select exists (select 1 from auth_work r \
       join mandate e on e.root_message_id = r.thread_root_id and e.automation_id is null \
      where r.id = $1::uuid and e.ended_at >= (select min(k.created_at) from auth_work k \
            where k.parent_id is null and k.thread_root_id = r.thread_root_id and k.requester_account_id = r.requester_account_id))";

/// 위임장 `$1` 의 `$2`(저장소)·`$3`(그 주인 전부) 머지 줄에서: 거둔 때가 살아 있는 줄을 만든 때보다 늦은가, 살아 있는 줄이 다른 gh 계정
/// (`$4` 가 아닌)을 정했나.
const LINES_SQL: &str = "select \
       coalesce(max(l.revoked_at) >= coalesce(max(l.created_at) filter (where l.revoked_at is null), '-infinity'), false), \
       coalesce(bool_or(l.revoked_at is null and l.limits->>'ghUser' is not null \
                    and lower(l.limits->>'ghUser') is distinct from lower($4)), false) \
       from mandate_line l where l.mandate_id = $1::uuid and l.cap = 'merge' and lower(l.scope) in ($2, $3)";

/// 에이전트 `$1` 의 `$2`(저장소)·`$3`(그 주인 전부) 머지 허락을 거둔 때가, 시킨 사람 `$5` 가 그 뒤에 다시 준 허락이나 위임장 `$4` 의 살아 있는
/// 줄보다 늦은가. 다른 사람이 준 것은 풀지 못한다.
const TAKEN_SQL: &str = "select coalesce(max(v.revoked_at) >= greatest(\
       (select max(g.granted_at) from account_grant g where g.account_id = $1::uuid and g.capability = 'repo.merge' and lower(g.scope) in ($2, $3) \
           and g.granted_by = $5::uuid), \
       (select max(l.created_at) from mandate_line l where l.mandate_id = $4::uuid and l.cap = 'merge' and lower(l.scope) in ($2, $3) \
           and l.revoked_at is null and l.granted_by = $5::uuid), \
       '-infinity'::timestamptz), false) \
       from merge_grant_revoked v where v.agent_id = $1::uuid and v.scope in ($2, $3)";

/// `$1` 저장소의 머지 카드가 `$4`(그 뒤에 시킨 말의 때, 마이크로초 — 없으면 비움)보다 나중에 거절됐나. PR 을 적은 카드는 `$2` 번 것만, 적지
/// 않은 카드는 위임장 `$3` 의 뿌리 스레드에 선 것만 본다. 거절한 뒤에 같은 것을 허락했으면 그 거절은 지나갔다.
const DENIED_SQL: &str = "select exists (select 1 from permission_request q left join merge_denial d on d.id = q.denial_id \
      where q.kind = 'merge' and q.status = 'denied' and lower(q.target) = $1 \
        and case when q.denial_id is not null then d.pr_number = $2 \
                 else q.mandate_id = $3::uuid or q.thread_root_id = (select m.root_message_id from mandate m where m.id = $3::uuid) end \
        and ($4::bigint is null or q.decided_at >= 'epoch'::timestamptz + $4::bigint * interval '1 microsecond') \
        and not exists (select 1 from permission_request g left join merge_denial e on e.id = g.denial_id \
               where g.kind = 'merge' and g.status = 'granted' and lower(g.target) = $1 and g.decided_at > q.decided_at \
                 and (g.denial_id is null or e.pr_number = $2)))";

/// 뿌리 `$1` 의 묶음이 `$2` 저장소의 `$3` 브랜치에 head `$4` 를 올린 줄 — (일, 임대, 먼저 적은 다른 묶음이 있나). GitHub 의 시각이
/// 그 임대보다 이르거나 없으면 뺀다.
const PUSHES_SQL: &str = "select w.work_id::text, w.lease_id::text, \
            exists (select 1 from work_push o where o.scope = w.scope and o.branch = w.branch and o.head_sha = w.head_sha \
                       and o.pushed_at <= w.pushed_at \
                       and not coalesce(o.requester_account_id = r.requester_account_id and o.root_thread_id = r.thread_root_id, false)) \
       from auth_work r \
       join work_push w on w.scope = $2 and w.branch = $3 and w.head_sha = $4 \
                       and w.requester_account_id = r.requester_account_id and w.root_thread_id = r.thread_root_id \
       join secret_turn_lease l on l.id = w.lease_id and l.agent_id = w.agent_account_id and w.remote_at >= l.created_at \
      where r.id = $1::uuid order by w.pushed_at desc limit 20";

/// 그 브랜치에 다른 묶음이 올린 것이 있나(head 는 가리지 않는다).
const SHARED_SQL: &str = "select exists (select 1 from auth_work r \
       join work_push w on w.scope = $2 and w.branch = $3 \
        and not coalesce(w.requester_account_id = r.requester_account_id and w.root_thread_id = r.thread_root_id, false) \
      where r.id = $1::uuid)";

/// 뿌리 `$1` 을 시킨 사람이 쓴 글들, 새것부터 — (글, 시킨 말로 셀 수 있나, 하루 안인가, 때, 카드의 물음). 같은 스레드에서 그 사람이 시킨 일들이 오간
/// 스레드 전부와 임대 `$2` 의 스레드를 본다. 시킨 말은 일을 시킨 글에서만 세고, 고치거나, 멈췄거나, 서버가 본문을 쓴 「시작」 글은 빼고 센다.
/// 머지를 말하지 않은 글은 시킨 것을 무르는 말이 될 수 있는 것(하루 안이거나 짧은 글)만 읽는다.
/// 그 사람이 답한 선택 카드는 고른 선택지의 이름과 직접 쓴 답이 글이고, 시킨 말로는 세지 않는다. 권한 카드는 [`DENIED_SQL`] 이 본다.
const POSTS_SQL: &str = "with r as (\
       select k.id, k.requester_account_id as who, k.source_message_id, k.created_at, k.canceled_at from auth_work o \
         join auth_work k on k.parent_id is null and k.requester_account_id = o.requester_account_id and k.thread_root_id = o.thread_root_id \
        where o.id = $1::uuid), \
     t as (select k.thread_root_id as id from r join auth_work k on k.root_id = r.id \
           union select l.thread_root_id from secret_turn_lease l where l.id = $2::uuid), \
     p as (select m.id from t join message m on m.id = t.id union select m.id from t join message m on m.thread_root_id = t.id) \
     select body, clear, fresh, at, question from (\
     select m.body, coalesce(a.clear, false) as clear, coalesce(a.fresh, false) as fresh, \
            (extract(epoch from greatest(m.created_at, m.edited_at)) * 1000000)::bigint as at, null::text as question, m.seq \
       from p join message m on m.id = p.id \
       left join lateral (\
            select bool_and((m.edited_at is null or m.edited_at = r.created_at) and r.canceled_at is null) \
                     and not exists (select 1 from wake s where s.message_id = m.id and s.origin = 'plan_start') as clear, \
                   bool_and(r.created_at > now() - interval '24 hours') as fresh \
              from r where r.source_message_id = m.id) a on true \
      where m.author_id = (select who from r limit 1) and m.kind = 'user' and m.deleted_at is null \
        and (m.body ~* '머지|병합|합치|합쳐|합칠|merg' or m.created_at > now() - interval '24 hours' or length(m.body) <= 80) \
     union all \
     select concat_ws(E'\\n', (select string_agg(o->>'label', E'\\n') from jsonb_array_elements(\
                 case jsonb_typeof(c.ask->'options') when 'array' then c.ask->'options' else '[]' end) o \
                where o->>'id' = c.ask->>'answeredWith'), c.ask->>'answeredText'), \
            false, false, (extract(epoch from (c.ask->>'answeredAt')::timestamptz) * 1000000)::bigint, c.body, c.seq \
       from (select m.body, m.seq, m.meta::jsonb->'ask' as ask from p join message m on m.id = p.id \
              where m.meta->>'kind' = 'ask' and m.deleted_at is null \
                and m.meta->'permissionRequest' is null and m.meta->'permissionMirror' is null) c \
      where c.ask->>'answeredBy' = (select who::text from r limit 1) and c.ask->>'answeredAt' is not null) x \
      order by at desc, seq desc";

/// 이 저장소·브랜치·head 를 `$4` 가 올렸나.
const PUSHED_BY_SQL: &str = "select exists (select 1 from work_push w \
      where w.scope = $1 and w.branch = $2 and w.head_sha = $3 and w.agent_account_id = $4::uuid)";

async fn follows(
    conn: &mut PgConnection,
    work: &str,
    lease: &str,
    origins: &[&str],
) -> sqlx::Result<bool> {
    let origins: Vec<String> = origins.iter().map(|o| (*o).to_owned()).collect();
    sqlx::query_scalar(FOLLOWS_SQL)
        .bind(work)
        .bind(lease)
        .bind(origins)
        .fetch_one(conn)
        .await
}

/// 이 묶음의 살아 있는 일이 이 head 를 올린 임대. 없으면 까닭.
async fn pushed(
    conn: &mut PgConnection,
    root: &str,
    scope: &str,
    branch: &str,
    head: &str,
) -> sqlx::Result<Result<String, &'static str>> {
    let rows: Vec<(String, String, bool)> = sqlx::query_as(PUSHES_SQL)
        .bind(root)
        .bind(scope)
        .bind(branch)
        .bind(head)
        .fetch_all(&mut *conn)
        .await?;
    let mut why = "not_ours";
    for (work, lease, elsewhere) in rows {
        why = if elsewhere {
            "pushed_elsewhere"
        } else if super::wake_origin::canceled(conn, &work).await != Some(false) {
            "push_canceled"
        } else if follows(conn, &work, &lease, &["ask_step"]).await? {
            "push_step_answer"
        } else {
            return Ok(Ok(lease));
        };
    }
    Ok(Err(why))
}

/// (글, 시킨 말로 셀 수 있나, 하루 안인가, 때, 카드의 물음).
type Post = (String, bool, bool, i64, Option<String>);

/// 이 PR 의 머지를 두고 한 마지막 말과, 분명히 시킨 말의 때. 막는 말은 그보다 나중에 분명히 시켜야만 풀린다 — 물음처럼 모르는 말은 풀지도
/// 막지도 않지만, 그 앞의 시킨 말을 근거로 쓰지는 못하게 한다. 통째로 무르는 말(「그만」)은 머지를 말하지 않았어도 막는 말이고, 그 뒤에 새로
/// 일을 시키면 풀린다 — 다만 그 앞에서 시킨 머지는 무른 것이라 세지 않는다.
fn last_word(posts: &[Post], pr: &Pr) -> (Option<Said>, Option<i64>) {
    let (mut doubt, mut tasked, mut withdrawn) = (false, false, false);
    for (body, clear, fresh, at, question) in posts {
        let word = said(body, pr);
        if word == Some(Said::Ban) || question.as_deref().is_some_and(|q| declines(q, body, pr)) {
            return (Some(Said::Ban), None);
        }
        let back = takes_back(body);
        if back == Some(Said::Ban) {
            if !tasked {
                return (Some(Said::Ban), None);
            }
            withdrawn = true;
        } else if word == Some(Said::Order) && *clear && !withdrawn {
            let word = if *fresh && !doubt {
                Said::Order
            } else {
                Said::Doubt
            };
            return (Some(word), Some(*at));
        }
        doubt |= word.is_some() || back.is_some();
        tasked |= *clear && gives_work(body);
    }
    (doubt.then_some(Said::Doubt), None)
}

async fn decide(
    pool: &PgPool,
    f: &Ask<'_>,
    owners: &[String],
    gates: &Gates,
    now_ms: i64,
    a: &mut Asked,
) -> sqlx::Result<Result<(), &'static str>> {
    let (Some(scope), Some(number), Some(head)) =
        (repo_scope(f.action.repo), f.action.pr, f.action.head)
    else {
        return Ok(Err("bad_request"));
    };
    let branch = match (f.head_ref, f.cross_repo) {
        (Some(b), Some(false)) => b,
        (_, Some(true)) => return Ok(Err("fork")),
        _ => return Ok(Err("source_unknown")),
    };
    let mut tx = pool.begin().await?;
    let mut seen = Seen::default();
    type Row = (Option<String>, Option<String>, Option<bool>, Option<bool>);
    let row: Option<Row> = sqlx::query_as(LEASE_SQL)
        .bind(f.lease)
        .bind(f.agent)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((Some(work), origins, _, _)) = row else {
        return Ok(Err("no_work"));
    };
    if !recorded(&origins) {
        return Ok(Err("unrecorded"));
    }
    let first = match reach(&mut tx, &work, f.agent, &mut seen).await? {
        Ok(r) => r,
        Err(c) => return Ok(Err(c.code())),
    };
    let Reach {
        root,
        requester,
        owner: Some(owner),
        mandate: Some(mandate),
    } = first.clone()
    else {
        return Ok(Err("no_mandate"));
    };
    if owner != requester || !owners.contains(&owner) {
        return Ok(Err("other_owner"));
    }
    sqlx::query(LOCK_MANDATE_SHARE)
        .bind(&mandate)
        .execute(&mut *tx)
        .await?;
    // 잠근 뒤 다시 본다 — 그 사이에 끝났거나 멈췄으면 닫는다.
    match reach(&mut tx, &work, f.agent, &mut seen).await? {
        Ok(r) if r == first => {}
        Ok(_) => return Ok(Err("broken")),
        Err(c) => return Ok(Err(c.code())),
    }
    if !super::mandate_line_match::still_valid(&mut tx, &mandate, now_ms).await? {
        return Ok(Err("mandate_idle"));
    }
    let owner_scope = format!("{}/*", scope.split('/').next().unwrap_or_default());
    let (revoked, other_user): (bool, bool) = sqlx::query_as(LINES_SQL)
        .bind(&mandate)
        .bind(&scope)
        .bind(&owner_scope)
        .bind(f.action.gh_user)
        .fetch_one(&mut *tx)
        .await?;
    if revoked {
        return Ok(Err("line_revoked"));
    }
    let taken: bool = sqlx::query_scalar(TAKEN_SQL)
        .bind(f.agent)
        .bind(&scope)
        .bind(&owner_scope)
        .bind(&mandate)
        .bind(&requester)
        .fetch_one(&mut *tx)
        .await?;
    if taken {
        return Ok(Err("grant_revoked"));
    }
    if other_user {
        return Ok(Err("gh_user"));
    }
    if follows(&mut tx, &work, f.lease, &["ask_step"]).await? {
        return Ok(Err("step_answer"));
    }
    if follows(&mut tx, &work, f.lease, &["objective_loop"]).await? {
        let ended: bool = sqlx::query_scalar(ENDED_SQL)
            .bind(&root)
            .fetch_one(&mut *tx)
            .await?;
        if ended {
            return Ok(Err("goal_ended"));
        }
    }
    let posts: Vec<Post> = sqlx::query_as(POSTS_SQL)
        .bind(&root)
        .bind(f.lease)
        .fetch_all(&mut *tx)
        .await?;
    let Some(pr) = Pr::new(f.action.repo, number) else {
        return Ok(Err("bad_request"));
    };
    let (word, ordered_at) = last_word(&posts, &pr);
    if word == Some(Said::Ban) {
        return Ok(Err("told_not"));
    }
    let denied: bool = sqlx::query_scalar(DENIED_SQL)
        .bind(&scope)
        .bind(number)
        .bind(&mandate)
        .bind(ordered_at)
        .fetch_one(&mut *tx)
        .await?;
    if denied {
        return Ok(Err("card_denied"));
    }
    a.via = match pushed(&mut tx, &root, &scope, branch, head).await? {
        Ok(lease) => {
            a.push_lease = Some(lease);
            Some("pushed")
        }
        Err(why) if word != Some(Said::Order) => return Ok(Err(why)),
        Err(_) => {
            let shared: bool = sqlx::query_scalar(SHARED_SQL)
                .bind(&root)
                .bind(&scope)
                .bind(branch)
                .fetch_one(&mut *tx)
                .await?;
            if shared {
                return Ok(Err("branch_shared"));
            }
            // 알리는 부름은 불린 쪽 자신의 일로 이었을 때만 그 일의 임대가 선다 — 그래서 출처만 본다.
            if has(&origins, "agent_call")
                || follows(&mut tx, &work, f.lease, &["objective_loop", "agent_call"]).await?
            {
                return Ok(Err("resumed"));
            }
            Some("named")
        }
    };
    tx.commit().await?;
    if f.private != Some(true) {
        let last = latest(pool, &scope["repo:".len()..], number, GATE).await?;
        // 그 사이 검토자에서 빠진 계정의 기록은 세지 않는다.
        let last = last.filter(|l| gates.allows(GATE, &l.reviewer_id));
        // 그 head 를 올린 에이전트의 기록도 세지 않는다.
        if let Some(l) = &last {
            let own: bool = sqlx::query_scalar(PUSHED_BY_SQL)
                .bind(&scope)
                .bind(branch)
                .bind(head)
                .bind(&l.reviewer_id)
                .fetch_one(pool)
                .await?;
            if own {
                return Ok(Err("no_review"));
            }
        }
        let now = Now {
            head,
            diff_id: "",
            base_ref: f.base_ref.unwrap_or_default(),
            merger: f.agent,
            author: None,
        };
        match standing(last.as_ref(), now) {
            Standing::Pass { id, .. } => a.verdict = Some(id),
            Standing::Missing(_) => return Ok(Err("no_review")),
        }
    }
    a.requester = Some(requester);
    a.mandate = Some(mandate);
    Ok(Ok(()))
}

/// 판정한다. 읽기만 하고, 실패도 닫힌 판정(`error`)으로 돌려준다.
pub async fn judge(
    pool: &PgPool,
    f: &Ask<'_>,
    owners: &[String],
    gates: &Gates,
    now_ms: i64,
) -> Asked {
    let mut a = Asked::default();
    match decide(pool, f, owners, gates, now_ms, &mut a).await {
        Ok(Ok(())) => {}
        Ok(Err(why)) => a.closed = Some(why),
        Err(e) => {
            eprintln!("merge asked: not judged ({})", crate::db_trace::kind(&e));
            a.closed = Some("error");
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_are_read_whole_or_not_at_all() {
        let (a, b) = (
            "11111111-2222-4333-8444-555555555555",
            "AAAAAAAA-2222-4333-8444-555555555555",
        );
        assert_eq!(
            parse_owners(Some(&format!(" {a}, {b}"))),
            [a.to_owned(), b.to_lowercase()]
        );
        for bad in [None, Some(""), Some("on"), Some("*")] {
            assert!(parse_owners(bad).is_empty(), "{bad:?}");
        }
        assert!(parse_owners(Some(&format!("{a},"))).is_empty());
        assert!(parse_owners(Some(&format!("{a},x"))).is_empty());
    }

    #[test]
    fn the_latest_word_decides() {
        let p = |v: &[(&str, bool, bool)]| {
            let v: Vec<_> = v
                .iter()
                .map(|(b, c, f)| ((*b).to_owned(), *c, *f, 1, None))
                .collect();
            last_word(&v, &Pr::new("o/r", 7).unwrap()).0
        };
        let order = ("o/r#7 머지해", true, true);
        let (old, unclear) = ((order.0, true, false), (order.0, false, true));
        let ban = ("머지 마", false, false);
        let asked = ("o/r#7 머지됐어?", true, true);
        let (thanks, stop) = (("고마워", true, true), ("아니다 하지 마", false, false));
        let work = ("@bot 진행해", true, true);
        for (posts, want) in [
            (vec![order, ban], Some(Said::Order)),
            (vec![ban, order], Some(Said::Ban)),
            (vec![asked, ban], Some(Said::Ban)),
            (vec![unclear, ban], Some(Said::Ban)),
            (vec![old, ban], Some(Said::Doubt)),
            (vec![asked, order, ban], Some(Said::Doubt)),
            (vec![thanks, order], Some(Said::Order)),
            (vec![unclear, order], Some(Said::Doubt)),
            (vec![stop, order], Some(Said::Ban)),
            (vec![stop, thanks], Some(Said::Ban)),
            (vec![thanks, stop], Some(Said::Ban)),
            (vec![asked, stop], Some(Said::Ban)),
            (vec![unclear, stop], Some(Said::Ban)),
            (vec![work, stop], Some(Said::Doubt)),
            (vec![work, stop, order], Some(Said::Doubt)),
            (vec![work, stop, order, ban], Some(Said::Ban)),
            (vec![order, stop, ban], Some(Said::Order)),
            (vec![thanks], None),
        ] {
            assert_eq!(p(&posts), want, "{posts:?}");
        }
    }
}
