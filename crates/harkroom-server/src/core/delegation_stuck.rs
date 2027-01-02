//! 맡긴 일이 막혔나·오래 걸리나·기다리나(마이그레이션 310) — 스위치 `HARKROOM_DELEGATION_STUCK`(기본 꺼짐). **적기만** 한다. 이 기록을 읽어 사람에게
//! 묻는 것은 [`super::stuck_card`] 하나이고, 깨움·허락은 이 기록을 읽지 않는다.
//!
//! - 시계는 턴이나 커밋이 아니라 **막힌 자리**에 단다: PR 의 단계(체크·충돌·큐·검토·머지)이거나 담당이다. 자리는 실패를 처음 본 때 열리고
//!   그 단계가 **성공했을 때만** 닫힌다. 다시 돌림·새 커밋·「도는 중」은 닫지 않는다. 30분 안에 같은 자리가 또 막히면 이어서 잰다([`OPEN_SQL`]).
//! - 적는 길 둘: PR 상태가 들어올 때([`seen`]·[`merged`], [`super::pr_link`] 가 부른다)와 1분마다 도는 훑기([`sweep`]). 훑기는 담당의 멈춤과
//!   검토·머지 거절을 가리고 위임마다 상태 한 줄을 남긴다([`decide`]).
//! - 보고 의무(`report_duty`, 스위치 `HARKROOM_REPORT_LEDGER`)가 있는 위임만 본다. PR 의 자리는 `HARKROOM_PR_LINK` 도 켜져 있어야 생긴다.
//! - PR 은 이어진 위임 가운데 **브랜치까지 맞는** 가장 새 위임 하나의 것이다([`owner_sql!`]). 같은 커밋이 다른 브랜치에도 올라가 있으면 어느 쪽의
//!   PR 인지 몰라 새 자리를 열지 않는다. 이은 줄들의 브랜치가 서로 다른데 지금 head 가 push 기록에 없을 때도 같다.
//! - 담당의 자리는 위임마다 하나다. 앞 위임이 끝난 뒤 같은 스레드에서 같은 담당에게 다시 넘긴 일은 그 시계를 잇는다([`agent_place`]).
//! - 못 했다고 끝난 일은 이어받은 기록이 있으면 놓는다([`FAILED_SQL`]): 같은 담당의 다음 위임·보고, 같은 계획 단계를 다시 넘김, 그 위임을 낳은
//!   맡긴 쪽의 일이 실패 뒤에 끝남(보고나 끝 선언). 보통 글·다른 일의 보고·글로만 적은 「내가 이어서 한다」는 근거가 아니다.
//! - 위임이 걸린 계획 단계를 넘긴 뒤에 보류했거나(다시 볼 때까지) 끝냈으면 그 담당은 멈춘 것이 아니다([`aside`]).
//! - 사람 앞 카드가 열려 있으면 기다림이고 새 자리를 열지 않는다. 이미 열린 자리의 시계는 그대로 간다.
//! - 목적 루프가 스스로 건 예약(`meta.wake.loop`)과 한도 대기(`quotaWait`)는 기다릴 근거로 보지 않는다 — 둘 다 담당이 멈춘 것이다.
//! - 배포와 앱 릴리스는 보지 않는다. 실패는 로그 한 줄(오류 종류만)로 삼킨다.
use super::plan_dispose::{epoch, filled, review_due_at};
use super::pr_watch_status::{Status, mergeable};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 기록이 쓰는 권한(쓰기 풀). 하나라도 없으면 `main.rs` 가 켜지 않는다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("delegation_block", "SELECT"),
    ("delegation_block", "INSERT"),
    ("delegation_block", "UPDATE"),
    ("delegation_state", "SELECT"),
    ("delegation_state", "INSERT"),
    ("delegation_state", "UPDATE"),
    ("pr_look", "SELECT"),
    ("pr_look", "INSERT"),
    ("pr_look", "UPDATE"),
    ("report_duty", "SELECT"),
    ("delegation_pr", "SELECT"),
    ("work_push", "SELECT"),
    ("team_delegation", "SELECT"),
    ("team_delegation_item", "SELECT"),
    ("message", "SELECT"),
    ("wake", "SELECT"),
    ("agent_wake", "SELECT"),
    ("device_wait", "SELECT"),
    ("secret_turn_lease.agent_id", "SELECT"),
    ("secret_turn_lease.thread_root_id", "SELECT"),
    ("secret_turn_lease.ended_at", "SELECT"),
    ("secret_turn_lease.expires_at", "SELECT"),
    ("merge_denial", "SELECT"),
    ("review_verdict", "SELECT"),
    ("work", "SELECT"),
    ("thread_plan", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 지금 적는가 — 권한이 있고 스위치가 `on` 일 때만.
pub fn on() -> bool {
    READY.load(Ordering::Relaxed)
        && super::switches::read(&super::switches::DELEGATION_STUCK) == "on"
}

/// 글 `q` 가 사람 앞에 열린 카드인가(권한 카드도 든다). 막혀서 서버가 세운 카드([`super::stuck_card`])는 뺀다 — 그 카드는 막힘을 알릴 뿐이라
/// 막힌 상태와 시계를 바꾸지 않는다.
macro_rules! ask_open {
    () => {
        "q.deleted_at is null and q.meta ? 'ask' and not (q.meta ? 'stuckCard') \
            and q.meta->'ask'->>'answeredWith' is null and q.meta->'ask'->>'closedAt' is null"
    };
}

/// 카드 `q` 를 위임 `d` 의 담당이나 넘긴 쪽이 세웠나.
macro_rules! asked_here {
    () => {
        "(q.author_id = d.lead_account_id or exists (select 1 from team_delegation_item qi \
                   where qi.delegation_id = d.id and qi.delegate_account_id = q.author_id))"
    };
}

/// 위임 `d` 에서 담당이나 넘긴 쪽이 사람 앞에 세운 열린 카드가 있나.
macro_rules! open_card {
    () => {
        concat!(
            "exists (select 1 from message q where q.thread_root_id = d.thread_root_id and ",
            ask_open!(),
            " and ",
            asked_here!(),
            ")"
        )
    };
}

/// 접힌 의무인가(`i`) — 멈췄거나, 담당의 결과를 받은 것이 아닌 채 닫혔다.
macro_rules! dropped {
    () => {
        "(i.outcome = 'canceled' or (i.outcome = 'closed' and not (i.closed_reason is not distinct from 'delegator_close' \
            and i.closed_by_message_id is not null))) is true"
    };
}

/// PR 의 주인 위임 — 이은 위임 `p` 가운데 보고 의무가 있고, 접히지 않았고, 같은 커밋이 다른 브랜치에 없는 가장 새 것.
/// 이은 줄들의 브랜치가 서로 다르면 지금 head 가 push 기록에 있어야 한다 — 없으면 어느 브랜치의 PR 인지 모른다.
macro_rules! owner_sql {
    ($where:literal) => {
        concat!(
            "select distinct on (p.scope, p.number) p.scope, p.number, p.head_sha, p.linked_at, d.id, d.thread_root_id, d.lead_account_id \
               from delegation_pr p join team_delegation d on d.id = p.delegation_id \
               join report_duty r on r.delegation_id = d.id \
              where ",
            $where,
            " and exists (select 1 from team_delegation_item i where i.delegation_id = d.id and not ",
            dropped!(),
            ") and not exists (select 1 from work_push w where w.scope = p.scope and w.head_sha = p.head_sha and w.branch <> p.branch) \
              and (exists (select 1 from work_push w where w.scope = p.scope and w.head_sha = p.head_sha) \
                or not exists (select 1 from delegation_pr o where o.scope = p.scope and o.number = p.number and o.branch <> p.branch)) \
              order by p.scope, p.number, d.created_at desc, d.id"
        )
    };
}

/// 두 주 안에 머지된 PR 들의 주인 위임.
pub(crate) const MERGED_OWNER_SQL: &str =
    owner_sql!("p.state = 'merged' and p.ended_at > now() - interval '14 days'");

/// 일 하나(`tree` — 부르는 쪽의 with 절)에 이어진, 닫히지 않은 PR 들의 주인 위임.
pub(crate) const JOB_OWNER_SQL: &str = owner_sql!(
    "p.state <> 'closed' and exists (select 1 from delegation_pr q join tree t on t.id = q.delegation_id \
        where q.scope = p.scope and q.number = p.number)"
);

/// [`JOB_OWNER_SQL`] 과 같되 머지하지 않고 닫힌 PR 들.
pub(crate) const JOB_CLOSED_SQL: &str = owner_sql!(
    "p.state = 'closed' and exists (select 1 from delegation_pr q join tree t on t.id = q.delegation_id \
        where q.scope = p.scope and q.number = p.number)"
);

/// 자리를 연다 — `$1` 위임, `$2` 자리, `$3` 단계, `$4` 까닭. 이미 열려 있으면 시계는 그대로 두고 위임과 까닭만 맞춘다. 풀린 지 30분
/// 안이면 앞 줄을 잇는다(풀려 있던 시간은 빼고 잰다). 담당의 자리는 이 위임보다 먼저 끝난 같은 스레드·같은 담당의 위임 것도 잇는다.
const OPEN_SQL: &str = "with again as ( \
       update delegation_block b set cleared_at = null, cleared_how = null, delegation_id = $1::uuid, place = $2, why = $4, \
              blocked_since = b.blocked_since + (now() - b.cleared_at) \
        where b.id = (select x.id from delegation_block x where x.cleared_at > now() - interval '30 minutes' and (x.place = $2 \
                         or ($3 = 'agent' and x.stage = 'agent' and exists (select 1 from team_delegation n \
                               join team_delegation o on o.thread_root_id = n.thread_root_id and o.id = x.delegation_id \
                               join team_delegation_item i on i.delegation_id = o.id and i.closed_at <= n.created_at \
                              where n.id = $1::uuid and x.place = 'agent:' || i.delegate_account_id || '@' || o.id \
                                and $2 = 'agent:' || i.delegate_account_id || '@' || n.id))) \
                       order by x.cleared_at desc limit 1) \
          and not exists (select 1 from delegation_block o where o.place = $2 and o.cleared_at is null) \
       returning b.id) \
     insert into delegation_block (delegation_id, place, stage, why) \
     select $1::uuid, $2, $3, $4 where not exists (select 1 from again) \
     on conflict (place) where cleared_at is null do update set delegation_id = excluded.delegation_id, why = excluded.why \
        where (delegation_block.delegation_id, delegation_block.why) is distinct from (excluded.delegation_id, excluded.why)";

/// 자리를 닫는다 — `$1` 자리, `$2` 풀린 길.
const CLEAR_SQL: &str = "update delegation_block set cleared_at = now(), cleared_how = $2 where place = $1 and cleared_at is null";

/// 앞에 본 큐 값을 돌려주며 지금 값을 적는다. 충돌 값은 모르면(계산 중) 앞 값을 둔다.
const LOOK_SQL: &str = "with was as (select in_queue from pr_look where scope = $1 and number = $2) \
     insert into pr_look (scope, number, checks, merge_state, in_queue) values ($1, $2, $3, $4, $5) \
     on conflict (scope, number) do update set checks = excluded.checks, seen_at = now(), \
        merge_state = coalesce(excluded.merge_state, pr_look.merge_state), in_queue = coalesce(excluded.in_queue, pr_look.in_queue) \
     returning (select in_queue from was)";

/// 새 자리를 열 수 있는 PR 의 주인 위임. 사람 앞 카드가 열려 있으면 없다.
const OPENER_SQL: &str = concat!(
    "select d.id::text from (",
    owner_sql!("p.scope = $1 and p.number = $2 and p.state = 'open'"),
    ") d where not ",
    open_card!()
);

/// 볼 만한 위임의 담당마다 한 줄. 살아 있는 의무 · 못 했다고 끝난 의무 · 열린 PR 의 주인 위임의 의무.
/// 돌려주는 칸: 위임, 스레드, 담당, 결말 전인가, 못 했다고 끝났나, 열린 PR 의 주인인가, 턴이 도나, 곧 깨나(5분 안의 깨움), 한도 대기, 예약, 하위 위임.
/// `own` 은 `materialized` 여야 한다 — 펼쳐지면 그 비용이 의무 수만큼 곱해져, 통계가 있는 표에서 수백 건이면 `jit_above_cost` 를 넘는다.
/// 스레드·담당마다 따로 찾지 않고 지금 살아 있는 것(턴·깨움·예약·하위 위임)을 한 번씩 모아 맞춘다 — 줄 수를 많게 어림해도 예상 비용이 작다.
const ITEMS_SQL: &str = concat!(
    "with own as materialized (",
    owner_sql!("p.state = 'open'"),
    "), seen as materialized ( \
       select * from (select d.id, d.thread_root_id, i.delegate_account_id as who, i.outcome is null as open, \
              (i.outcome in ('failed', 'timeout')) is true as lapsed, exists (select 1 from own where own.id = d.id) as owned \
         from report_duty r join team_delegation d on d.id = r.delegation_id \
         join team_delegation_item i on i.delegation_id = d.id \
        where d.created_at > now() - interval '30 days' and not ",
    dropped!(),
    ") x where x.open or x.lapsed or x.owned \
     ), live as materialized ( \
       select distinct l.agent_id as who, l.thread_root_id as root from secret_turn_lease l where l.ended_at is null and l.expires_at > now() \
     ), fresh as materialized ( \
       select distinct w.account_id as who, coalesce(m.thread_root_id, m.id) as root from wake w join message m on m.id = w.message_id \
        where w.state in ('pending', 'delivered') and w.created_at > now() - interval '5 minutes' \
     ), later as materialized ( \
       select a.account_id as who, coalesce(m.thread_root_id, m.id) as root, bool_or(m.meta->'wake' ? 'quotaWait') as quota, \
              bool_or(not (m.meta->'wake' ? 'quotaWait') and not (m.meta->'wake' ? 'loop')) as booked \
         from (select account_id, message_id from agent_wake where fired_at is null and canceled_at is null \
               union all select agent_id, line_id from device_wait where fired_at is null and ended_at is null) a \
         join message m on m.id = a.message_id group by 1, 2 \
     ), child as materialized ( \
       select distinct c.id, c.lead_account_id as who, c.thread_root_id as root, c.parent_delegation_id as parent \
         from team_delegation c join team_delegation_item ci on ci.delegation_id = c.id and ci.outcome is null \
     ) select d.id::text, d.thread_root_id::text, d.who::text, d.open, d.lapsed, d.owned, \
          exists (select 1 from live l where l.who = d.who and l.root = d.thread_root_id), \
          exists (select 1 from fresh f where f.who = d.who and f.root = d.thread_root_id), \
          coalesce(k.quota, false), coalesce(k.booked, false), \
          exists (select 1 from child c where c.who = d.who and c.id <> d.id and (c.root = d.thread_root_id or c.parent = d.id)) \
       from seen d left join later k on k.who = d.who and k.root = d.thread_root_id \
      order by d.id, d.who"
);

/// 못 했다고 끝난 의무(`$1` 위임, `$2` 담당 — 나란한 배열) 가운데 아무도 이어받지 않은 것. 이어받았다고 보는 기록:
/// 같은 담당의 뒤이은 위임·보고 · 실패한 뒤 누구에게든 같은 계획 단계로 다시 넘긴 위임 · 이 위임을 낳은 맡긴 쪽의 일(하위 작업의 부모)이
/// 실패한 뒤 `done` 으로 닫힘. 그 일은 맡긴 쪽이 보고하거나 끝을 선언했고 아래에 안 끝난 일이 없을 때만 닫힌다([`super::turn_end_judge`]).
const FAILED_SQL: &str = "select d.id::text, i.delegate_account_id::text from unnest($1::uuid[], $2::uuid[]) as x(id, who) \
       join team_delegation d on d.id = x.id join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = x.who \
      where not exists (select 1 from team_delegation n join team_delegation_item ni on ni.delegation_id = n.id \
               where n.thread_root_id = d.thread_root_id and ni.delegate_account_id = i.delegate_account_id and n.created_at > d.created_at) \
        and not exists (select 1 from message m where m.thread_root_id = d.thread_root_id and m.author_id = i.delegate_account_id \
               and m.deleted_at is null and m.meta->>'kind' = 'report' and m.created_at > i.closed_at) \
        and not exists (select 1 from team_delegation n where n.thread_root_id = d.thread_root_id \
               and n.plan_step_id = d.plan_step_id and n.created_at > i.closed_at) \
        and not exists (select 1 from work w join work p on p.id = w.parent_id \
               where w.delegation_id = d.id and w.assignee_account_id = i.delegate_account_id \
                 and p.assignee_account_id = d.lead_account_id and p.state = 'done' and p.closed_at > i.closed_at)";

/// `$1` 위임들이 걸린 계획 단계와, 그 위임에서 마지막으로 바뀐 때(넘긴 때, 못 했다고 끝났으면 그때 — epoch 초).
const STEPS_SQL: &str = "select d.id::text, extract(epoch from greatest(d.created_at, (select max(i.closed_at) from team_delegation_item i \
            where i.delegation_id = d.id and i.outcome in ('failed', 'timeout'))))::int8, s.step::text \
       from team_delegation d join thread_plan p on p.root_id = d.thread_root_id \
       cross join lateral (select e as step from jsonb_array_elements(p.doc->'steps') e where e->>'id' = d.plan_step_id limit 1) s \
      where d.id = any($1::uuid[]) and d.plan_step_id is not null";

/// `$1` 스레드들에 선 `$2` 위임 가운데 사람 앞 카드가 열려 있는 것. 글은 스레드마다 한 번만 읽는다 — `lateral` 안의 `distinct` 는 계획이
/// 글 표를 통째로 읽는 조인으로 바뀌지 않게 한다.
const CARDS_SQL: &str = concat!(
    "with asks as materialized ( \
       select t.root, c.author_id from unnest($1::uuid[]) as t(root) cross join lateral ( \
          select distinct q.author_id from message q where q.thread_root_id = t.root and ",
    ask_open!(),
    ") c) select d.id::text from team_delegation d where d.id = any($2::uuid[]) \
        and exists (select 1 from asks q where q.root = d.thread_root_id and ",
    asked_here!(),
    ")"
);

/// 글을 찾아 읽는 문장([`FAILED_SQL`]·[`CARDS_SQL`]) 하나에 싣는 의무·스레드 수. 예상 비용이 이 수에 비례한다 — 다 실으면 위임이 늘 때
/// `jit_above_cost`(기본 100,000)를 넘어, DB 가 실행보다 JIT 컴파일에 훨씬 오래 쓴다.
const BATCH: usize = 50;

/// 열린 PR 마다 주인 위임과 지금 값 — 체크, 큐, 지금 head 에 막음 판정이 있나, 아직 안 풀린 머지 거절이 있나.
const PRS_SQL: &str = concat!(
    "select d.id::text, d.scope, d.number, coalesce(k.checks, 'unknown'), coalesce(k.in_queue, false), \
          exists (select 1 from (select distinct on (v.gate) v.verdict, v.head_sha from review_verdict v \
                    where v.repo = substr(d.scope, 6) and v.pr_number = d.number order by v.gate, v.created_at desc) g \
                   where g.verdict = 'block' and g.head_sha = d.head_sha), \
          exists (select 1 from merge_denial m where m.scope = d.scope and m.pr_number = d.number and m.created_at >= d.linked_at \
                    and m.used_at is null) \
       from (",
    owner_sql!("p.state = 'open'"),
    ") d left join pr_look k on k.scope = d.scope and k.number = d.number order by 1, 2, 3"
);

/// `$1` 스레드에서 시작한 일에 이어진 PR(열린 것과 머지된 지 30일 안의 것)마다 주인 위임 하나 — 진행 읽기([`super::thread_progress`])가 쓴다.
/// 주인의 처음 스레드가 `$1` 인지는 쓰는 쪽이 본다.
pub(crate) const ORIGIN_PRS_SQL: &str = owner_sql!(
    "(p.state = 'open' or (p.state = 'merged' and p.ended_at > now() - interval '30 days')) \
       and exists (select 1 from delegation_pr q join team_delegation t on t.id = q.delegation_id \
              where q.scope = p.scope and q.number = p.number and t.origin_root_id = $1::uuid)"
);

/// [`ORIGIN_PRS_SQL`] 의 줄 `o` 를 맡은 담당 가운데 접히지 않았고 계정이 살아 있는 것이 있나.
pub(crate) const LIVE_DELEGATE_SQL: &str = concat!(
    "exists (select 1 from team_delegation_item i join account a on a.id = i.delegate_account_id and a.deleted_at is null \
        where i.delegation_id = o.id and not ",
    dropped!(),
    ")"
);

/// 끝난 PR 의 자리를 닫는다 — 끝을 본 요청이 실패했을 때를 줍는다. 끝난 위임의 담당 자리는 [`sweep`] 이 닫는다.
const PR_OVER_SQL: &str = "update delegation_block b set cleared_at = now(), cleared_how = 'over' \
      where b.cleared_at is null and b.stage <> 'agent' \
        and not exists (select 1 from delegation_pr p where p.state = 'open' \
               and 'pr:' || substr(p.scope, 6) || '#' || p.number || ':' || b.stage = b.place)";

const STATE_NOW_SQL: &str = "select s.state, s.why, s.run_since <= now() - interval '30 minutes' from delegation_state s \
      where s.delegation_id = $1::uuid and s.until_at is null";

const STATE_END_SQL: &str = "update delegation_state set until_at = now() where delegation_id = $1::uuid and until_at is null";

/// 새 상태를 적는다 — `$2`·`$3` 상태와 까닭, `$4` 방금 닫은 줄의 이어진 때를 물려받나.
const STATE_NEXT_SQL: &str = "insert into delegation_state (delegation_id, state, why, run_since) \
     select $1::uuid, $2, $3, coalesce((select s.run_since from delegation_state s \
        where $4 and s.delegation_id = $1::uuid and s.until_at = now() order by s.since desc limit 1), now())";

/// PR 의 단계 자리 이름.
fn place_of(scope: &str, number: i32, stage: &str) -> String {
    let repo = scope.strip_prefix("repo:").unwrap_or(scope);
    format!("pr:{repo}#{number}:{stage}")
}

/// 체크의 지금 값. GitHub 이 머지할 수 있다고 하면 통과다.
fn checks_now(s: &Status) -> &'static str {
    if s.merge_state.as_deref().is_some_and(mergeable) {
        "passed"
    } else {
        super::pr_watch_status::checks_state(s)
    }
}

/// 담당의 자리 이름 — 위임마다 다르다. 한 스레드에서 같은 담당에게 넘긴 일이 둘이어도 서로의 시계를 건드리지 않는다.
fn agent_place(who: &str, delegation: &str) -> String {
    format!("agent:{who}@{delegation}")
}

fn skipped(what: &str, e: &sqlx::Error) {
    eprintln!(
        "delegation stuck: {what} skipped ({})",
        crate::db_trace::kind(e)
    );
}

async fn open(
    pool: &PgPool,
    delegation: &str,
    place: &str,
    stage: &str,
    why: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(OPEN_SQL)
        .bind(delegation)
        .bind(place)
        .bind(stage)
        .bind(why)
        .execute(pool)
        .await
        .map(|_| ())
}

async fn clear(pool: &PgPool, place: &str, how: &str) -> sqlx::Result<()> {
    sqlx::query(CLEAR_SQL)
        .bind(place)
        .bind(how)
        .execute(pool)
        .await
        .map(|_| ())
}

const PR_STAGES: [&str; 5] = ["checks", "conflict", "queue", "review", "merge"];

async fn seen_in(pool: &PgPool, scope: &str, number: i32, s: &Status) -> sqlx::Result<()> {
    if s.state != "OPEN" {
        return ended(pool, scope, number, s.state == "MERGED").await;
    }
    let checks = checks_now(s);
    let was_queued: Option<bool> = sqlx::query_scalar(LOOK_SQL)
        .bind(scope)
        .bind(number)
        .bind(checks)
        .bind(s.merge_state.as_deref())
        .bind(s.in_queue)
        .fetch_one(pool)
        .await?;
    // (단계, 막혔나, 됐나) — 둘 다 아니면 시계를 건드리지 않는다.
    let queued = s.in_queue == Some(true);
    let found = [
        ("checks", checks == "failed", checks == "passed"),
        (
            "conflict",
            s.merge_state.as_deref() == Some("DIRTY"),
            s.merge_state.as_deref().is_some_and(|m| m != "DIRTY"),
        ),
        (
            "queue",
            was_queued == Some(true) && s.in_queue == Some(false),
            queued,
        ),
        ("merge", false, queued),
    ];
    let mut opener: Option<Option<String>> = None;
    for (stage, stuck, fine) in found {
        let place = place_of(scope, number, stage);
        if fine {
            clear(pool, &place, "passed").await?;
        } else if stuck {
            if opener.is_none() {
                opener = Some(
                    sqlx::query_scalar(OPENER_SQL)
                        .bind(scope)
                        .bind(number)
                        .fetch_optional(pool)
                        .await?,
                );
            }
            if let Some(Some(d)) = &opener {
                open(pool, d, &place, stage, None).await?;
            }
        }
    }
    Ok(())
}

async fn ended(pool: &PgPool, scope: &str, number: i32, merged: bool) -> sqlx::Result<()> {
    for stage in PR_STAGES {
        let how = if merged { "passed" } else { "over" };
        clear(pool, &place_of(scope, number, stage), how).await?;
    }
    Ok(())
}

/// 오퍼레이터가 읽은 PR 상태로 단계의 자리를 열고 닫는다. `scope` 는 `repo:owner/name` 소문자.
pub(crate) async fn seen(pool: &PgPool, scope: &str, number: i32, s: &Status) {
    if !on() {
        return;
    }
    if let Err(e) = seen_in(pool, scope, number, s).await {
        skipped("status", &e);
    }
}

/// 머지됐다는 보고 — 그 PR 의 자리를 모두 닫는다.
pub(crate) async fn merged(pool: &PgPool, scope: &str, number: i32) {
    if !on() {
        return;
    }
    if let Err(e) = ended(pool, scope, number, true).await {
        skipped("merge", &e);
    }
}

/// 담당 하나의 사실.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Item {
    who: String,
    /// 의무가 아직 안 끝났다.
    open: bool,
    /// 못 했다고 끝났고 뒤이은 위임도 보고도 없다.
    failed: bool,
    live: bool,
    /// 막 깨웠다 — 턴이 곧 뜬다.
    fresh: bool,
    quota: bool,
    booked: bool,
    child: bool,
    card: bool,
    /// 걸린 계획 단계를 보류했거나 끝냈다.
    aside: bool,
}

impl Item {
    fn moving(&self) -> bool {
        self.live || self.fresh
    }
}

/// 이 위임이 주인인 열린 PR 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pr {
    scope: String,
    number: i32,
    checks: String,
    in_queue: bool,
    /// 지금 head 에 검토의 막음이 있다.
    review_block: bool,
    denied: bool,
}

/// 담당이 멈췄는가 — 할 일이 남았는데 도는 턴도 기다릴 것도 없다.
fn stopped(i: &Item, prs: &[Pr]) -> Option<&'static str> {
    if !(i.open || i.failed) || i.moving() || i.card || i.child || i.booked || i.aside {
        return None;
    }
    if i.quota {
        return Some("quota");
    }
    if i.failed {
        return Some("failed");
    }
    let carried = prs.iter().any(|p| p.checks == "running" || p.in_queue);
    (!carried).then_some("silent")
}

/// 검토의 막음을 고칠 사람이 없는가. 고치는 중이거나 곧 할 것이면 일이다.
fn unfixed(items: &[Item], p: &Pr) -> bool {
    p.review_block && !items.iter().any(|i| i.moving() || i.booked || i.child)
}

/// 위임 하나의 상태와 까닭(순수). `block` 은 열린 자리 가운데 가장 오래된 것의 단계다.
fn decide(items: &[Item], prs: &[Pr], block: Option<&str>) -> (&'static str, String) {
    let any = |f: fn(&Item) -> bool| items.iter().any(f);
    let to = |s: &'static str, why: &str| (s, why.to_owned());
    if any(|i| i.card) {
        return to("waiting", "card");
    }
    if let Some(stage) = block {
        return to("blocked", stage);
    }
    if any(Item::moving) {
        return to("working", "turn");
    }
    if prs.iter().any(|p| p.checks == "running") {
        return to("working", "ci");
    }
    if any(|i| i.child) {
        return to("waiting", "delegate");
    }
    if prs.iter().any(|p| p.in_queue) {
        return to("waiting", "queue");
    }
    if any(|i| i.booked) {
        return to("waiting", "booked");
    }
    if any(|i| i.aside) {
        return to("waiting", "held");
    }
    to("waiting", if prs.is_empty() { "other" } else { "merge" })
}

/// [`ITEMS_SQL`] 의 한 줄.
type SeenRow = (
    String,
    String,
    String,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
);

/// 보는 위임의 담당 하나: 위임, 담당, 결말 전인가, 못 했나, 턴이 도나, 곧 깨나, 한도 대기, 예약, 하위 위임, 카드.
pub type ItemRow = (
    String,
    String,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
);

#[derive(Default)]
struct Job {
    items: Vec<Item>,
    prs: Vec<Pr>,
}

/// 훑기의 읽기 트랜잭션. 여러 문장이 한 시점의 표를 본다 — 읽는 사이에 답한 카드나 끝난 의무가 줄마다 다르게 보이지 않는다.
pub const LOAD_BEGIN: &str = "begin isolation level repeatable read read only";

/// 보는 위임의 담당들을 위임·담당 차례로 읽는다. [`LOAD_BEGIN`] 으로 연 트랜잭션에서 부른다.
pub async fn items(tx: &mut PgConnection) -> sqlx::Result<Vec<ItemRow>> {
    let rows: Vec<SeenRow> = sqlx::query_as(ITEMS_SQL).fetch_all(&mut *tx).await?;
    let lapsed: Vec<&SeenRow> = rows.iter().filter(|r| r.4).collect();
    let mut failed: HashSet<(String, String)> = HashSet::new();
    for part in lapsed.chunks(BATCH) {
        let ids: Vec<&str> = part.iter().map(|r| r.0.as_str()).collect();
        let whos: Vec<&str> = part.iter().map(|r| r.2.as_str()).collect();
        let found: Vec<(String, String)> = sqlx::query_as(FAILED_SQL)
            .bind(ids)
            .bind(whos)
            .fetch_all(&mut *tx)
            .await?;
        failed.extend(found);
    }
    let mut kept: Vec<(SeenRow, bool)> = Vec::new();
    for r in rows {
        let bad = r.4 && failed.contains(&(r.0.clone(), r.2.clone()));
        if r.3 || r.5 || bad {
            kept.push((r, bad));
        }
    }
    let mut threads: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (r, _) in &kept {
        threads.entry(&r.1).or_default().insert(&r.0);
    }
    let threads: Vec<_> = threads.into_iter().collect();
    let mut carded: HashSet<String> = HashSet::new();
    for part in threads.chunks(BATCH) {
        let roots: Vec<&str> = part.iter().map(|t| t.0).collect();
        let ids: Vec<&str> = part.iter().flat_map(|t| t.1.iter().copied()).collect();
        let found: Vec<String> = sqlx::query_scalar(CARDS_SQL)
            .bind(roots)
            .bind(ids)
            .fetch_all(&mut *tx)
            .await?;
        carded.extend(found);
    }
    Ok(kept
        .into_iter()
        .map(
            |((d, _, who, open, _, _, live, fresh, quota, booked, child), failed)| {
                let card = carded.contains(&d);
                (
                    d, who, open, failed, live, fresh, quota, booked, child, card,
                )
            },
        )
        .collect())
}

/// 계획 단계 `step` 을 `since`(넘긴 때나 실패한 때) 뒤에 보류했거나 끝냈나(순수). 보류는 다시 볼 때가 지나면 근거가 아니다. 그 앞에 적힌
/// 보류·끝은 이번 위임을 두고 한 말이 아니라 세지 않는다.
fn set_aside(step: &serde_json::Value, since: i64, now: i64) -> bool {
    let after = |v: &serde_json::Value| epoch(v).is_some_and(|t| t >= since);
    if step["state"] == "done" {
        return after(&step["result"]["at"]);
    }
    filled(&step["hold"]) && after(&step["heldAt"]) && review_due_at(step).is_some_and(|t| now < t)
}

/// `ids` 가운데 걸린 계획 단계를 보류했거나 끝낸 위임.
async fn aside(tx: &mut PgConnection, ids: &[&str]) -> sqlx::Result<HashSet<String>> {
    let now: i64 = sqlx::query_scalar("select extract(epoch from now())::int8")
        .fetch_one(&mut *tx)
        .await?;
    let mut out = HashSet::new();
    for part in ids.chunks(BATCH) {
        let rows: Vec<(String, i64, String)> = sqlx::query_as(STEPS_SQL)
            .bind(part)
            .fetch_all(&mut *tx)
            .await?;
        out.extend(rows.into_iter().filter_map(|(d, since, step)| {
            let step = serde_json::from_str(&step).ok()?;
            set_aside(&step, since, now).then_some(d)
        }));
    }
    Ok(out)
}

async fn load(pool: &PgPool) -> sqlx::Result<BTreeMap<String, Job>> {
    let mut jobs: BTreeMap<String, Job> = BTreeMap::new();
    let mut tx = pool.begin_with(LOAD_BEGIN).await?;
    let rows = items(&mut tx).await?;
    let ids: BTreeSet<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    let aside = aside(&mut tx, &ids.into_iter().collect::<Vec<_>>()).await?;
    for (d, who, open, failed, live, fresh, quota, booked, child, card) in rows {
        let aside = aside.contains(&d);
        jobs.entry(d).or_default().items.push(Item {
            who,
            open,
            failed,
            live,
            fresh,
            quota,
            booked,
            child,
            card,
            aside,
        });
    }
    let rows: Vec<(String, String, i32, String, bool, bool, bool)> =
        sqlx::query_as(PRS_SQL).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    for (d, scope, number, checks, in_queue, review_block, denied) in rows {
        // 30일이 넘은 위임의 PR 은 담당 줄이 없다 — 새로 보지 않는다.
        if let Some(j) = jobs.get_mut(&d) {
            j.prs.push(Pr {
                scope,
                number,
                checks,
                in_queue,
                review_block,
                denied,
            });
        }
    }
    Ok(jobs)
}

async fn judge(pool: &PgPool, d: &str, j: &Job) -> sqlx::Result<()> {
    let card = j.items.iter().any(|i| i.card);
    for i in &j.items {
        let place = agent_place(&i.who, d);
        match stopped(i, &j.prs) {
            Some(why) => open(pool, d, &place, "agent", Some(why)).await?,
            None if !i.card && (i.open || i.failed) => clear(pool, &place, "moving").await?,
            None => {}
        }
    }
    for p in &j.prs {
        let review = place_of(&p.scope, p.number, "review");
        if !unfixed(&j.items, p) {
            let how = if p.review_block { "moving" } else { "passed" };
            clear(pool, &review, how).await?;
        } else if !card {
            open(pool, d, &review, "review", None).await?;
        }
        if p.denied && !card && !p.in_queue {
            open(
                pool,
                d,
                &place_of(&p.scope, p.number, "merge"),
                "merge",
                None,
            )
            .await?;
        }
    }
    let block: Option<String> = sqlx::query_scalar(
        "select stage from delegation_block where delegation_id = $1::uuid and cleared_at is null \
          order by blocked_since, stage limit 1",
    )
    .bind(d)
    .fetch_optional(pool)
    .await?;
    let (mut state, why) = decide(&j.items, &j.prs, block.as_deref());
    let now: Option<(String, String, bool)> = sqlx::query_as(STATE_NOW_SQL)
        .bind(d)
        .fetch_optional(pool)
        .await?;
    let running = now
        .as_ref()
        .is_some_and(|(s, _, _)| s == "working" || s == "long");
    let keeps = state == "working" && running;
    if keeps && now.as_ref().is_some_and(|(_, _, half_hour)| *half_hour) {
        state = "long";
    }
    if now.is_some_and(|(s, w, _)| s == state && w == why) {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    sqlx::query(STATE_END_SQL).bind(d).execute(&mut *tx).await?;
    sqlx::query(STATE_NEXT_SQL)
        .bind(d)
        .bind(state)
        .bind(&why)
        .bind(keeps)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// 방금 읽은 사실 — 카드를 세우거나 닫기 직전에 다시 본다([`super::stuck_card`]).
pub(super) struct Now(BTreeMap<String, Job>);

/// 막힌 자리의 지금.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Held {
    /// 담당이나 넘긴 쪽이 세운 사람 앞 카드가 열려 있다.
    pub card: bool,
    /// 담당이 사용 한도에 걸려 있다.
    pub quota: bool,
}

impl Now {
    pub(super) async fn read(pool: &PgPool) -> sqlx::Result<Now> {
        load(pool).await.map(Now)
    }

    /// 위임 `d` 의 자리 `place` 가 지금도 막혀 있나. PR 의 자리는 이 위임이 지금도 그 PR 의 주인일 때만이고, 검토의 자리는 막음 판정의 head 가
    /// 지금 head 와 같을 때만이다([`PRS_SQL`]).
    pub(super) fn held(&self, d: &str, place: &str) -> Option<Held> {
        let j = self.0.get(d)?;
        let agent = |i: &&Item| agent_place(&i.who, d) == place;
        let blocked = match j.items.iter().find(agent) {
            Some(i) => {
                let own = Item {
                    card: false,
                    ..i.clone()
                };
                stopped(&own, &j.prs).is_some()
            }
            None => j.prs.iter().any(|p| {
                PR_STAGES
                    .iter()
                    .find(|s| place_of(&p.scope, p.number, s) == place)
                    .is_some_and(|stage| match *stage {
                        "checks" => p.checks != "passed",
                        "review" => unfixed(&j.items, p),
                        "conflict" => true,
                        _ => !p.in_queue,
                    })
            }),
        };
        blocked.then(|| Held {
            card: j.items.iter().any(|i| i.card),
            quota: j.items.iter().any(|i| i.quota),
        })
    }
}

/// 보는 위임을 한 번 훑는다. 꺼져 있으면 아무 문장도 돌지 않는다. 위임 하나의 실패는 그 위임만 건너뛴다.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<()> {
    if !on() {
        return Ok(());
    }
    let jobs = load(pool).await?;
    sqlx::query(PR_OVER_SQL).execute(pool).await?;
    // 더 볼 일이 없는 담당의 자리를 먼저 닫는다 — 뒤이은 위임이 그 시계를 잇는다.
    let held: Vec<String> = jobs
        .iter()
        .flat_map(|(d, j)| j.items.iter().map(move |i| (d, i)))
        .filter(|(_, i)| i.open || i.failed || i.card)
        .map(|(d, i)| agent_place(&i.who, d))
        .collect();
    sqlx::query(
        "update delegation_block set cleared_at = now(), cleared_how = 'over' \
          where cleared_at is null and stage = 'agent' and not (place = any($1))",
    )
    .bind(&held)
    .execute(pool)
    .await?;
    for (d, j) in &jobs {
        if let Err(e) = judge(pool, d, j).await {
            skipped("judge", &e);
        }
    }
    // 더 볼 일이 없는 위임의 상태 줄을 닫는다.
    let seen: Vec<&String> = jobs.keys().collect();
    sqlx::query(
        "update delegation_state set until_at = now() where until_at is null and not (delegation_id = any($1::uuid[]))",
    )
    .bind(&seen)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::pr_watch_status::Check;
    use super::*;

    fn status(merge: Option<&str>, checks: &[(&str, &str)]) -> Status {
        Status {
            state: "OPEN".into(),
            merge_state: merge.map(str::to_owned),
            checks: checks
                .iter()
                .map(|(n, c)| Check {
                    name: (*n).into(),
                    conclusion: (*c).into(),
                })
                .collect(),
            ..Status::default()
        }
    }

    #[test]
    fn a_run_replaced_by_a_newer_one_is_not_a_failure() {
        let replaced = [("a", "CANCELLED"), ("a", "SUCCESS"), ("b", "SUCCESS")];
        assert_eq!(checks_now(&status(None, &replaced)), "passed");
        let again = [("a", "CANCELLED"), ("a", "IN_PROGRESS")];
        assert_eq!(checks_now(&status(None, &again)), "running");
        assert_eq!(checks_now(&status(None, &[("a", "CANCELLED")])), "failed");
        let optional = [("a", "SUCCESS"), ("b", "FAILURE")];
        assert_eq!(checks_now(&status(Some("BLOCKED"), &optional)), "failed");
        assert_eq!(checks_now(&status(Some("UNSTABLE"), &optional)), "passed");
        assert_eq!(checks_now(&status(None, &[])), "unknown");
    }

    fn item() -> Item {
        Item {
            open: true,
            ..Item::default()
        }
    }

    fn pr(checks: &str) -> Pr {
        Pr {
            checks: checks.into(),
            ..Pr::default()
        }
    }

    #[test]
    fn an_agent_is_stopped_only_when_nothing_carries_the_work() {
        assert_eq!(stopped(&item(), &[]), Some("silent"));
        assert_eq!(stopped(&item(), &[pr("running")]), None);
        assert_eq!(stopped(&item(), &[pr("passed")]), Some("silent"));
        for f in [
            |i: &mut Item| i.live = true,
            |i: &mut Item| i.fresh = true,
            |i: &mut Item| i.booked = true,
            |i: &mut Item| i.child = true,
            |i: &mut Item| i.card = true,
            |i: &mut Item| i.aside = true,
            |i: &mut Item| i.open = false,
        ] {
            let mut i = item();
            f(&mut i);
            assert_eq!(stopped(&i, &[]), None, "{i:?}");
        }
        let quota = Item {
            quota: true,
            ..item()
        };
        assert_eq!(stopped(&quota, &[pr("running")]), Some("quota"));
        let failed = Item {
            failed: true,
            ..Item::default()
        };
        assert_eq!(stopped(&failed, &[]), Some("failed"));
    }

    #[test]
    fn a_step_is_set_aside_only_by_what_came_after_the_handoff() {
        let (since, now) = (1_798_800_000, 1_798_810_000);
        let iso = |t: i64| super::super::msg_post::iso_ms(t * 1000);
        let held = |at: i64, due: i64| serde_json::json!({ "id": "s1", "state": "active", "hold": "h", "heldAt": iso(at), "reviewAt": iso(due) });
        assert!(set_aside(&held(since + 1, now + 1), since, now));
        assert!(
            !set_aside(&held(since + 1, now), since, now),
            "다시 볼 때가 지남"
        );
        assert!(
            !set_aside(&held(since - 1, now + 1), since, now),
            "넘기기 전의 보류"
        );
        let done = |at: i64| serde_json::json!({ "state": "done", "result": { "kind": "done", "at": iso(at) } });
        assert!(set_aside(&done(since + 1), since, now));
        assert!(!set_aside(&done(since - 1), since, now));
        for s in [
            serde_json::json!({ "state": "done" }),
            serde_json::json!({ "state": "active" }),
            serde_json::json!({ "state": "blocked", "blockedReason": "r", "heldAt": iso(since + 1) }),
        ] {
            assert!(!set_aside(&s, since, now), "{s}");
        }
    }

    #[test]
    fn a_review_block_is_work_while_someone_fixes_it() {
        let p = Pr {
            review_block: true,
            ..pr("passed")
        };
        assert!(unfixed(&[Item::default()], &p));
        let fixing = Item {
            live: true,
            ..Item::default()
        };
        assert!(!unfixed(&[fixing], &p));
        assert!(!unfixed(&[Item::default()], &pr("passed")));
    }

    #[test]
    fn a_card_comes_before_a_block_and_a_block_before_work() {
        let live = Item {
            live: true,
            ..item()
        };
        let card = Item {
            card: true,
            ..live.clone()
        };
        let d = |i: &Item, p: &[Pr], b| {
            let (s, w) = decide(std::slice::from_ref(i), p, b);
            format!("{s}.{w}")
        };
        assert_eq!(d(&card, &[], Some("checks")), "waiting.card");
        assert_eq!(d(&live, &[], Some("checks")), "blocked.checks");
        assert_eq!(d(&live, &[], None), "working.turn");
        let done = Item::default();
        assert_eq!(d(&done, &[pr("running")], None), "working.ci");
        assert_eq!(d(&done, &[pr("passed")], None), "waiting.merge");
        let queued = Pr {
            in_queue: true,
            ..pr("passed")
        };
        assert_eq!(d(&done, &[queued], None), "waiting.queue");
        let child = Item {
            child: true,
            ..item()
        };
        assert_eq!(d(&child, &[], None), "waiting.delegate");
        let booked = Item {
            booked: true,
            ..item()
        };
        assert_eq!(d(&booked, &[], None), "waiting.booked");
    }
}
