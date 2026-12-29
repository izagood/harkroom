//! 처음 요청한 스레드에서 보는 진행 — 다른 스레드에서 도는 턴과, 도는 턴이 없어도 무엇을 기다리나. 스위치 `HARKROOM_THREAD_PROGRESS`(기본 꺼짐).
//!
//! `GET /threads/{rootId}/progress` → `{ turns, waits, elsewhere }`:
//! - `turns`: 이 스레드에서 시작해 **다른 스레드**에서 도는 턴 `{ agentAccountId, startedAt, doing, channelId, threadRootId }`. `doing` 은 그 턴이
//!   올린 마지막 진행 글의 첫 줄이다. 이 스레드의 턴은 [`super::thread_turns`] 가 말하므로 여기 싣지 않는다.
//! - `waits`: `{ kind, since, blocked, channelId, threadRootId, … }`. `blocked` 는 막힌 자리(`{ stage, why, since }`)나 null 이다.
//!   - `agent`: 맡았는데 지금 도는 턴이 없는 담당. `agentAccountId`·`title`(작업 스레드 제목).
//!   - `checks`·`queue`·`merge`: 열린 PR 이 CI·머지 큐·머지를 기다린다. `repo`·`number`·`checks`·`seenAt`(오퍼레이터가 그 값을 본 때).
//!   - `deploy`·`release`: 머지된 PR 이 이 서버의 배포·새 릴리스를 기다린다. `repo`·`number`·`known`(거짓이면 닿았는지 아직 모른다).
//! - `elsewhere`: 이 스레드에서 시작한 일 가운데 보는 사람이 못 보는 채널에서 안 끝난 것이 있나. **참·거짓뿐이다** — 이름·하는 일·채널·개수·무엇을 기다리는지는 싣지 않는다.
//!
//! `GET /channels/{channelId}/progress` → `{ threads: { 스레드 머리 id: "stuck" | "working" | "waiting" } }`: 그 채널의 스레드마다 위 답을 상태 하나로
//! 줄인 것(목록용). 남은 일이 없는 스레드는 싣지 않는다. 같은 조각([`parts`])에서 읽어 두 답이 어긋나지 않는다. 못 보는 채널의 일은 막혔든 돌든
//! `waiting` 이다 — `elsewhere` 가 말하는 것보다 더 알리지 않는다.
//!
//! 재료는 기록 넷이다: 처음 요청한 스레드(307) · PR 의 주인 위임([`super::delegation_stuck::ORIGIN_PRS_SQL`]) · 막힌 자리(310) · 나간 곳(311).
//! 그 기록이 꺼져 있으면 그 줄이 없을 뿐이다. 30일이 넘은 위임은 보지 않는다.
//!
//! 규율:
//! - `origin_*` 는 줄을 **고르는** 데만 쓴다. 보여도 되는지는 물을 때마다 보는 사람과 **작업 채널**로 다시 판정한다.
//! - PR 의 주인은 어느 스레드의 줄인지 고를 때만 쓴다. 이어진 위임 가운데 하나라도 못 보는 채널의 것이면 그 PR 은 싣지 않는다 — 주인을 잘못
//!   골라도 다른 채널의 PR 이 새지 않게. 그렇게 뺀 것은 `elsewhere` 로 세지 않는다 — 그 칸은 주인의 작업 채널만 본다. 「검토에서 막힘」은 막음 판정의 head 가 지금 head 일 때만 싣는다.
//! - `checks` 의 `passed` 와 `merge` 는 표시일 뿐이다. 머지해도 되는지는 머지할 때 따로 확인한다.
//! - 지워진 글·계정의 것은 싣지 않고 `elsewhere` 로도 세지 않는다. PR 은 맡은 담당이 하나라도 살아 있어야 싣는다.
//! - 읽기만 한다. 깨움·허락·머지는 이 답을 보지 않는다. 바뀌었다는 신호는 없다 — 보는 쪽이 다시 묻는다.
//! - 꺼져 있으면 길이 없는 서버와 같은 404 다.
use super::agent_wakes_read::{plain_err, report_head_sql};
use super::channels::frag;
use super::delegation_stuck::{LIVE_DELEGATE_SQL, ORIGIN_PRS_SQL};
use crate::auth::RequireAccount;
use crate::directory::{internal, json_ok};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};

/// 읽기 풀에 있어야 하는 권한. 없으면 `main.rs` 가 이 길만 띄우지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("agent_session_live", "SELECT"),
    ("relay_hub", "SELECT"),
    ("message", "SELECT"),
    ("channel", "SELECT"),
    ("channel_member", "SELECT"),
    ("account.id", "SELECT"),
    ("account.deleted_at", "SELECT"),
    ("thread_title", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("report_duty", "SELECT"),
    ("work_push", "SELECT"),
    ("delegation_pr", "SELECT"),
    ("delegation_block", "SELECT"),
    ("pr_look", "SELECT"),
    ("review_verdict", "SELECT"),
    ("pr_usable", "SELECT"),
];

/// 목록마다 싣는 줄 수의 상한.
const MAX: i64 = 50;

/// 채널 하나에서 상태를 읽는 스레드 수의 상한 — 최근에 일을 넘긴 것부터.
const THREADS_MAX: i64 = 200;

pub fn on() -> bool {
    super::switches::read(&super::switches::THREAD_PROGRESS) == "on"
}

/// 두 답이 함께 쓰는 조각 — `$1` 스레드 머리들(uuid[]), `$2` 그 채널, `$3` 보는 사람, `$4` 허브 TTL 초. `turn`·`wait` 의 줄마다 어느 스레드에서
/// 시작한 일인지(`root`)와 보는 사람이 그 작업 채널을 보는지(`seen`)를 단다.
fn parts() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let origin_prs = ORIGIN_PRS_SQL.replace("= $1::uuid", "= any($1::uuid[])");
        let visible = frag("channel_visible_c_p1uuid").replace("$1::uuid", "$3::uuid");
        let blocked = |from: &str| {
            format!(
                "(select json_build_object('stage', b.stage, 'why', b.why, 'since', {}) from delegation_block b \
                   where b.cleared_at is null and {from} order by b.blocked_since, b.stage limit 1)",
                crate::iso!("b.blocked_since")
            )
        };
        let agent_block = blocked(
            "b.stage = 'agent' and b.delegation_id = j.id and b.place like 'agent:' || i.delegate_account_id || '@%'",
        );
        let pr_block = blocked(
            "b.stage <> 'agent' and b.place = 'pr:' || substr(j.scope, 6) || '#' || j.number || ':' || b.stage \
               and (b.stage <> 'review' or exists (select 1 from (select distinct on (v.gate) v.verdict, v.head_sha from review_verdict v \
                      where v.repo = substr(j.scope, 6) and v.pr_number = j.number order by v.gate, v.created_at desc) g \
                     where g.verdict = 'block' and g.head_sha = j.head_sha))",
        );
        format!(
            // 이 스레드에서 시작한 일 — 작업 스레드의 머리 글이 살아 있는 것만. `seen` 은 보는 사람이 그 채널을 보나.
            "with job as (select d.id, d.origin_root_id as root, d.lead_account_id, d.channel_id, d.thread_root_id, d.created_at, {visible} as seen \
                 from team_delegation d join channel c on c.id = d.channel_id \
                 join message r on r.id = d.thread_root_id and r.channel_id = d.channel_id and r.deleted_at is null \
                where d.origin_root_id = any($1::uuid[]) and d.origin_channel_id = $2::uuid and d.created_at > now() - interval '30 days'), \
             live as (select l.agent_account_id, l.thread_root_id, l.channel_id, l.started_at, l.session_id \
                 from agent_session_live l join relay_hub h on h.hub_epoch = l.hub_epoch \
                 join account a on a.id = l.agent_account_id and a.deleted_at is null \
                where h.seen_at > now() - make_interval(secs => $4)), \
             pr as (select j.id, j.root, j.channel_id, j.thread_root_id, o.scope, o.number, p.state, p.head_sha, p.changed_at, p.ended_at, \
                      j.seen, not exists (select 1 from delegation_pr q join team_delegation t on t.id = q.delegation_id \
                          join channel c on c.id = t.channel_id where q.scope = o.scope and q.number = o.number and not {visible}) as clear, \
                      coalesce(k.checks, p.checks) as checks, \
                      coalesce(k.in_queue, false) as in_queue, coalesce(k.seen_at, p.changed_at) as seen_at \
                 from ({origin_prs}) o join job j on j.id = o.id \
                 join delegation_pr p on p.delegation_id = o.id and p.scope = o.scope and p.number = o.number \
                 left join pr_look k on k.scope = o.scope and k.number = o.number \
                where {LIVE_DELEGATE_SQL}), \
             turn as (select distinct on (j.root, l.session_id) l.*, j.root, j.seen from job j join live l \
                   on l.thread_root_id = j.thread_root_id and l.channel_id = j.channel_id \
                where j.thread_root_id <> j.root \
                  and (exists (select 1 from team_delegation_item i where i.delegation_id = j.id and i.outcome is null) \
                    or exists (select 1 from pr where pr.id = j.id and pr.state = 'open')) \
                  and (l.agent_account_id = j.lead_account_id or exists (select 1 from team_delegation_item i \
                         where i.delegation_id = j.id and i.delegate_account_id = l.agent_account_id)) \
                order by j.root, l.session_id), \
             wait as ( \
               select j.root, j.seen, true as clear, i.created_at as at, json_build_object('kind', 'agent', 'agentAccountId', i.delegate_account_id, \
                      'title', (select coalesce(t.manual_title, t.agent_title) from thread_title t where t.thread_root_id = j.thread_root_id), \
                      'since', {item_at}, 'blocked', {agent_block}, 'channelId', j.channel_id, 'threadRootId', j.thread_root_id) as row \
                 from job j join (select x.*, d.created_at from team_delegation_item x join team_delegation d on d.id = x.delegation_id) i \
                        on i.delegation_id = j.id \
                 join account a on a.id = i.delegate_account_id and a.deleted_at is null \
                where (i.outcome is null or (i.outcome in ('failed', 'timeout') and exists (select 1 from delegation_block b \
                         where b.delegation_id = j.id and b.stage = 'agent' and b.cleared_at is null \
                           and b.place like 'agent:' || i.delegate_account_id || '@%'))) \
                  and not exists (select 1 from live l where l.thread_root_id = j.thread_root_id and l.agent_account_id = i.delegate_account_id) \
               union all \
               select j.root, j.seen, j.clear, j.changed_at, json_build_object('kind', case when j.in_queue then 'queue' when j.checks = 'passed' then 'merge' else 'checks' end, \
                      'repo', substr(j.scope, 6), 'number', j.number, 'checks', j.checks, 'since', {changed_at}, 'seenAt', {seen_at}, \
                      'blocked', {pr_block}, 'channelId', j.channel_id, 'threadRootId', j.thread_root_id) \
                 from pr j where j.state = 'open' \
               union all \
               select j.root, j.seen, j.clear, j.ended_at, json_build_object('kind', w.kind, 'repo', substr(j.scope, 6), 'number', j.number, \
                      'known', w.state = 'waiting', 'since', {ended_at}, 'blocked', null, 'channelId', j.channel_id, 'threadRootId', j.thread_root_id) \
                 from pr j join pr_usable u on u.scope = j.scope and u.number = j.number \
                 cross join lateral (values ('deploy', u.server_state), ('release', u.release_state)) w(kind, state) \
                where j.state = 'merged' and w.state in ('waiting', 'unknown')) ",
            item_at = crate::iso!("i.created_at"),
            changed_at = crate::iso!("j.changed_at"),
            seen_at = crate::iso!("j.seen_at"),
            ended_at = crate::iso!("j.ended_at"),
        )
    })
}

/// 스레드 하나의 답 — `$1` 에 그 머리 하나만 준다.
fn progress_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "{} select json_build_object( \
               'turns', (select coalesce(json_agg(json_build_object('agentAccountId', x.agent_account_id, 'startedAt', {started_at}, \
                      'doing', (select nullif(left(split_part(m.body, E'\\n', 1), 200), '') from message m \
                          where m.thread_root_id = x.thread_root_id and m.author_id = x.agent_account_id and m.kind = 'progress' \
                            and m.deleted_at is null and m.created_at >= x.started_at order by m.seq desc limit 1), \
                      'channelId', x.channel_id, 'threadRootId', x.thread_root_id) order by x.started_at nulls last, x.session_id), '[]') \
                    from (select * from turn where seen order by started_at nulls last, session_id limit {MAX}) x), \
               'waits', (select coalesce(json_agg(x.row order by x.at, x.row::text), '[]') \
                    from (select * from wait where seen and clear order by at, row::text limit {MAX}) x), \
               'elsewhere', exists (select 1 from turn where not seen) or exists (select 1 from wait where not seen))::text",
            parts(),
            started_at = crate::iso!("x.started_at"),
        )
    })
}

/// 스레드마다 상태 하나 — 막힘 → 일하는 중 → 기다림. 앱의 머리 칩(데스크톱 `elsewhereState`)과 같은 차례다. 보이지만 싣지 않는 PR(`clear` 거짓)은
/// 여기서도 세지 않는다.
fn states_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "{} select json_build_object('threads', coalesce(json_object_agg(s.root, s.state), '{{}}'))::text from ( \
               select x.root, case when bool_or(x.stuck) then 'stuck' when bool_or(x.working) then 'working' else 'waiting' end as state from ( \
                 select root, false as stuck, seen as working from turn \
                 union all \
                 select root, seen and row->>'blocked' is not null, false from wait where clear or not seen) x group by x.root) s",
            parts(),
        )
    })
}

/// 채널에서 일을 넘긴 스레드 — `$1` 채널. 머리 글이 살아 있는 것만.
const ROOTS_SQL: &str = "select coalesce(array_agg(x.root::text), '{}') from ( \
       select d.origin_root_id as root from team_delegation d \
         join message h on h.id = d.origin_root_id and h.channel_id = d.origin_channel_id and h.thread_root_id is null and h.deleted_at is null \
        where d.origin_channel_id = $1::uuid and d.created_at > now() - interval '30 days' \
        group by d.origin_root_id order by max(d.created_at) desc limit $2) x";

fn channel_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        format!(
            "select {} from channel c where c.id = $1::uuid",
            frag("channel_visible_c_p1uuid").replace("$1::uuid", "$2::uuid")
        )
    })
}

/// `GET /channels/{channelId}/progress` — id 꼴이 아니거나 없는 채널은 404, 못 보는 채널은 403.
pub async fn channel_progress(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _auth): RequireAccount,
    Path(channel): Path<String>,
) -> Response {
    if !on() || !crate::core::msg_read::is_uuid(&channel) {
        return plain_err(StatusCode::NOT_FOUND, "not_found");
    }
    match sqlx::query_scalar::<_, bool>(channel_sql())
        .bind(&channel)
        .bind(&me.id)
        .fetch_optional(&*pool)
        .await
    {
        Ok(Some(true)) => {}
        Ok(Some(false)) => return plain_err(StatusCode::FORBIDDEN, "forbidden"),
        Ok(None) => return plain_err(StatusCode::NOT_FOUND, "not_found"),
        Err(e) => return internal(e),
    }
    let roots: Vec<String> = match sqlx::query_scalar(ROOTS_SQL)
        .bind(&channel)
        .bind(THREADS_MAX)
        .fetch_one(&*pool)
        .await
    {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    if roots.is_empty() {
        return json_ok(r#"{"threads":{}}"#.into());
    }
    match sqlx::query_scalar::<_, String>(states_sql())
        .bind(&roots)
        .bind(&channel)
        .bind(&me.id)
        .bind(super::relay_live::RELAY_HUB_TTL_SEC as f64)
        .fetch_one(&*pool)
        .await
    {
        Ok(t) => json_ok(t),
        Err(e) => internal(e),
    }
}

/// `GET /threads/{rootId}/progress` — 스레드 자체의 판정은 `turns` 와 같다: id 꼴이 아니면 404 → 머리 없음 404 → 안 보임 403.
pub async fn thread_progress(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _auth): RequireAccount,
    Path(root): Path<String>,
) -> Response {
    if !on() || !crate::core::msg_read::is_uuid(&root) {
        return plain_err(StatusCode::NOT_FOUND, "not_found");
    }
    let head: Option<(String, bool)> = match sqlx::query_as(report_head_sql())
        .bind(&root)
        .bind(&me.id)
        .fetch_optional(&*pool)
        .await
    {
        Ok(h) => h,
        Err(e) => return internal(e),
    };
    let Some((channel, visible)) = head else {
        return plain_err(StatusCode::NOT_FOUND, "not_found");
    };
    if !visible {
        return plain_err(StatusCode::FORBIDDEN, "forbidden");
    }
    match sqlx::query_scalar::<_, String>(progress_sql())
        .bind(vec![root])
        .bind(&channel)
        .bind(&me.id)
        .bind(super::relay_live::RELAY_HUB_TTL_SEC as f64)
        .fetch_one(&*pool)
        .await
    {
        Ok(t) => json_ok(t),
        Err(e) => internal(e),
    }
}

pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/threads/{rootId}/progress", thread_progress)
        .get("/channels/{channelId}/progress", channel_progress)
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
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 여러 스레드를 한 번에 읽게 바꾼 자리가 원본 조각에 그대로 있나 — 원본이 바뀌면 여기서 걸린다.
    #[test]
    fn origin_prs_take_many_roots() {
        assert_eq!(ORIGIN_PRS_SQL.matches("= $1::uuid").count(), 1);
        assert!(!parts().contains("$1::uuid)") && parts().contains("any($1::uuid[])"));
    }
}
