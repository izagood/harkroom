//! 일이 적히지 않은 머지 권한 카드를 사람이 직접 허락했을 때, 카드를 세운 턴이 원래 하던 일을 찾는다. **읽기만** 한다 — 깨움에 적는 것은
//! [`super::wake_origin::card_answer`] 이고, 카드의 일 장부(`auth_work_card`)에는 아무것도 적지 않는다.
//!
//! 카드를 세운 턴에서 일이 빈 턴을 한 칸씩 거슬러 올라가([`STEP_SQL`]) 처음 나오는 일을 찾고, 그 일과 **같은 묶음**
//! ([`super::wake_origin::BUNDLE_SQL`] — 시킨 사람·처음 시킨 스레드·소유자들)에서 이 에이전트가 이 스레드에서 맡았던 가장 최근 일을 고른다.
//! 새 일을 세우지 않는다. 하나라도 어긋나거나 못 읽으면 비운다:
//!
//! - 카드의 원본에서 한 1회 허락이고, 허락한 사람이 그 일을 시킨 사람이다.
//! - 이 스레드에서 이 에이전트를 다른 사람이 깨운 적이 없고, 자동화가 끼지 않았다.
//! - 찾은 일과 고른 일이 모두 살아 있고, 그 묶음의 첫 일이 선 뒤 이 스레드와 처음 시킨 스레드에서 사람이 멈춘 기록이 없다.
//! - 지나온 턴이 모두 그 묶음의 소유자들의 에이전트이고, 그 턴을 사람이 멈춘 기록이 없다([`PATH_SQL`]).
//!
//! 견줌은 모두 허락한 때의 행으로 한다. 이었든 비웠든 측정([`KIND_CARD_RESUMED`])에 남긴다.
use super::wake_origin::{BUNDLE_SQL, canceled, others_woke, owners, person_stop, read};
use sqlx::PgConnection;
use std::sync::atomic::{AtomicBool, Ordering};

/// [`super::wake_origin::AUTH_WORK_PRIVILEGES`] 에 더해 드는 권한. 없으면 일이 안 적힌 카드의 답은 지금까지처럼 비운다.
pub const RESUME_PRIVILEGES: &[(&str, &str)] = &[
    ("permission_request", "SELECT"),
    ("pr_watch_work", "SELECT"),
    ("wake.origin", "SELECT"),
    ("wake.delegation_id", "SELECT"),
    ("auth_work.canceled_at", "SELECT"),
    ("account.disabled_at", "SELECT"),
    ("account.last_off_at", "SELECT"),
    ("audit_log.action", "SELECT"),
    ("audit_log.target", "SELECT"),
    ("audit_log.at", "SELECT"),
    ("audit_log.detail", "SELECT"),
];

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 [`RESUME_PRIVILEGES`] 가 다 있으면 켠다.
pub fn enable() {
    READY.store(true, Ordering::Relaxed);
}

/// 거슬러 올라가는 칸 수의 상한.
const MAX_STEPS: u32 = 64;

/// 이은 것과 비운 것 — `account_id` 는 카드를 세운 에이전트, `ref_id` 는 카드, `value` 는 이었으면 1·비웠으면 0. `detail`:
/// `why`(비운 까닭, 이었으면 없음) · `steps`(올라간 칸 수) · `work`(이은 일) · `found`(올라가서 찾은 일).
pub const KIND_CARD_RESUMED: &str = "auth_work.card_resumed";

/// 카드 `$m` 이 일이 적히지 않은 머지 권한 카드이고, `$who` 가 그 원본에서 이번 한 번을 허락했나.
macro_rules! allowed_once {
    ($m:literal, $who:literal) => {
        concat!(
            "(",
            $m,
            ".meta ? 'permissionRequest' and ",
            $m,
            ".meta->'permissionRequest'->>'decidedVia' is null and ",
            $m,
            ".meta->'ask'->>'answeredBy' = ",
            $who,
            " and ",
            $m,
            ".meta->'ask'->>'answeredVia' is null and ",
            $m,
            ".meta->'ask'->>'mirrorOf' is null \
              and exists (select 1 from permission_request q where q.card_message_id = ",
            $m,
            ".id and q.agent_id = ",
            $m,
            ".author_id and q.kind = 'merge' and q.status = 'approved_once' and q.decided_by::text = ",
            $who,
            ") and not exists (select 1 from auth_work_card ac where ac.message_id = ",
            $m,
            ".id))"
        )
    };
}

/// 글 `$m` 을 쓴 턴의 임대 — 그 원인 글로 받은 것이 여럿이면 적힌 일이 모두 같을 때만 가장 새것이고, 아니면 null.
macro_rules! writer {
    ($m:literal) => {
        concat!(
            "(select case when count(distinct coalesce(p.auth_work_id::text, '-')) = 1 \
                     then (array_agg(p.id::text order by p.created_at desc, p.id desc))[1] end \
                from secret_turn_lease p where p.agent_id = ",
            $m,
            ".author_id and p.cause_message_id = ",
            $m,
            ".cause_message_id and p.created_at <= ",
            $m,
            ".created_at + interval '1 millisecond')"
        )
    };
}

/// 카드 `$1`(세운 에이전트 `$2`, 허락한 사람 `$3`)이 이 길의 것이면 `<스레드>:<세운 턴의 임대>` — 임대를 모르면 뒤가 빈다. 아니면 줄이 없다.
pub const CARD_SQL: &str = concat!(
    "select coalesce(m.thread_root_id, m.id)::text || ':' || coalesce(",
    writer!("m"),
    ", '') from message m \
       join account h on h.id::text = $3 and h.kind = 'human' and h.disabled_at is null and h.deleted_at is null \
      where m.id = $1::uuid and m.author_id = $2::uuid and m.deleted_at is null and ",
    allowed_once!("m", "$3")
);

/// 임대 `$1` 에서 한 칸 — 일이 적혀 있으면 `work:<일>`, 비었으면 그 턴을 깨운 턴의 임대 `up:<임대>`, 더 갈 수 없으면 `end:<까닭>`.
/// `$2` 는 허락한 사람이다.
///
/// 깨움의 출처가 하나일 때만 올라간다. 부름·위임·예약은 그 글을 쓴 턴, 위임의 끝과 소식은 그 위임을 건 턴(담당 자신의 글로 끝나지 않았으면
/// 멈춘다), 일이 안 적힌 머지 카드의 허락은 카드를 세운 턴, PR 감시는 건 때 그
/// 에이전트가 **모든 스레드에서** 돌던 하나뿐인 턴이다.
pub const STEP_SQL: &str = concat!(
    "with l as materialized (\
       select l.id, l.agent_id, l.thread_root_id, l.cause_message_id, l.auth_work_id, l.created_at \
         from secret_turn_lease l where l.id = $1::uuid), \
     w as materialized (\
       select w.origin, w.auth_work_id, w.delegation_id from l \
         join wake w on w.account_id = l.agent_id and w.message_id = l.cause_message_id and w.state <> 'canceled'), \
     o as materialized (\
       select x.has, x.n, x.known, x.n > 0 and x.has <@ array['delegation_done', 'delegation_update'] as of_call \
         from (select coalesce(array_agg(distinct w.origin), '{}') as has, count(*) as n, count(w.auth_work_id) as known from w) x), \
     call as materialized (\
       select d.message_id, \
              exists (select 1 from team_delegation_item i left join message c on c.id = i.closed_by_message_id \
                       where i.delegation_id = d.id \
                         and (i.outcome in ('canceled', 'timeout') \
                           or (i.outcome is not null and c.author_id is distinct from i.delegate_account_id))) as stopped \
         from l cross join o join team_delegation d on d.lead_account_id = l.agent_id \
        where o.of_call and case when exists (select 1 from w where w.delegation_id is not null) \
                then d.id in (select w.delegation_id from w) \
                else d.message_id = l.cause_message_id \
                  or d.id in (select i.delegation_id from team_delegation_item i where i.closed_by_message_id = l.cause_message_id) end), \
     s as materialized (\
       select m.id, m.author_id, m.cause_message_id, m.created_at, m.meta, a.kind from l cross join o \
         join message m on m.id = case when o.of_call then (select c.message_id from call c limit 1) else l.cause_message_id end \
         join account a on a.id = m.author_id), \
     armed as (\
       select t.id from l cross join s \
         join pr_watch_work p on p.watch_id::text = s.meta->'prWatch'->>'watchId' and p.account_id = l.agent_id \
          and p.thread_root_id = l.thread_root_id and p.lane = '' and p.armed_at <= l.created_at \
         join secret_turn_lease t on t.agent_id = l.agent_id and t.id <> l.id \
          and t.created_at <= p.armed_at and t.expires_at > p.armed_at and coalesce(t.ended_at, 'infinity') >= p.armed_at), \
     armer as (\
       select case when count(*) = 1 and bool_and(k.id is null or k.assignee_account_id <> t.agent_id) then min(t.id::text) end as id \
         from armed a join secret_turn_lease t on t.id = a.id left join auth_work k on k.id = t.auth_work_id) \
     select case \
              when l.created_at <= now() - interval '7 days' then 'end:old' \
              when l.auth_work_id is not null then 'work:' || l.auth_work_id::text \
              when o.n = 0 then 'end:no_wake' \
              when o.known > 0 or not (o.of_call or cardinality(o.has) = 1) then 'end:mixed' \
              when o.has = array['pr_watch'] then coalesce('up:' || (select a.id from armer a), 'end:watch_unknown') \
              when o.of_call and (select count(*) from call) <> 1 then 'end:call_unknown' \
              when o.of_call and (select c.stopped from call c) then 'end:call_stopped' \
              when o.has = array['ask_answered'] and not coalesce((select ",
    allowed_once!("s", "$2"),
    " from s), false) then 'end:answer' \
              when o.of_call or o.has && array['agent_call', 'delegation', 'scheduled', 'ask_answered'] \
                then coalesce('up:' || (select ",
    writer!("s"),
    " from s where s.kind = 'agent'), 'end:no_turn') \
              else 'end:' || o.has[1] end \
       from l cross join o"
);

/// 카드 `$1` 앞에 그 카드를 세운 에이전트가 그 스레드에서 받은 턴들의 자기 일 가운데 묶음이 `$2` 인 것 — `<가장 최근 턴의 일>:<가장 먼저 선 일>`.
pub const PICK_SQL: &str = concat!(
    "with had as materialized (\
       select k.id, k.created_at, max(l.created_at) as at from message m \
         join secret_turn_lease l on l.agent_id = m.author_id and l.thread_root_id = coalesce(m.thread_root_id, m.id) \
          and l.created_at <= m.created_at \
         join auth_work k on k.id = l.auth_work_id and k.assignee_account_id = l.agent_id \
        where m.id = $1::uuid group by k.id), \
     same as (\
       select k.id, h.created_at, h.at from had h join auth_work k on k.id = h.id \
         join auth_work r on r.id = k.root_id and r.parent_id is null \
        where k.requester_account_id::text || ':' || r.thread_root_id::text || ':' || ",
    owners!("k.id"),
    " = $2) \
     select (array_agg(s.id::text order by s.at desc, s.id))[1] || ':' || (array_agg(s.id::text order by s.created_at, s.id))[1] \
       from same s"
);

/// 스레드 `$2` 에서 에이전트 `$1` 을 사람 `$3` 말고 다른 사람이 깨웠거나(`others`) 자동화가 끼었나(`automation`). 둘 다 아니면 `none`.
pub const MIXED_SQL: &str = concat!(
    "select case when ",
    others_woke!("$3::uuid"),
    " then 'others' \
       when exists (select 1 from message t where t.id = $2::uuid and t.meta ? 'automation') \
         or exists (select 1 from message t join wake w on w.message_id = t.id and w.account_id = $1::uuid \
               where (t.id = $2::uuid or t.thread_root_id = $2::uuid) and (w.origin = 'automation' or t.meta ? 'automation')) \
         then 'automation' \
       else 'none' end"
);

/// 일 `$2` 가 선 뒤에 스레드 `$1` 에서 사람이 턴을 멈춘 감사 줄이 있나 — 채널은 일이 아니라 **그 스레드의 것**과 견준다. 채널·스레드가 안 적힌
/// 줄도 센다. 스레드나 일이 없으면 줄이 없다(모름).
pub const THREAD_STOPPED_SQL: &str = concat!(
    "select (exists (select 1 from audit_log a where ",
    person_stop!(),
    " and a.at >= k.created_at \
         and coalesce(a.detail->>'channelId', h.channel_id::text) = h.channel_id::text \
         and coalesce(a.detail->>'threadRootId', $1) = $1))::text \
       from message h join auth_work k on k.id = $2::uuid where h.id = $1::uuid"
);

/// 지나온 임대들 `$1`(쉼표로 이은 id — 카드를 세운 턴과 일을 찾은 턴도 든다)이 소유자들 `$2`(쉼표로 이은 id) 안의 에이전트 것이고 멈춘 적이 없으면
/// `ok`. 소유자가 다르거나 모르면 `path_owner`, 그 원인 글로 처음 받은 임대가 선 뒤 그 스레드에서 그 에이전트를 사람이 멈춘 감사 줄이 있거나 스레드를
/// 모르면 `path_stopped` 다. 채널·스레드가 안 적힌 줄도 센다.
pub const PATH_SQL: &str = concat!(
    "select case \
              when count(*) <> cardinality(string_to_array($1, ',')) then 'path_unknown' \
              when not bool_and(coalesce(x.owner = any(string_to_array($2, ',')), false)) then 'path_owner' \
              when bool_or(x.channel is null or x.stopped) then 'path_stopped' \
              else 'ok' end \
       from (select g.owner_account_id::text as owner, h.channel_id as channel, \
                    exists (select 1 from audit_log a where ",
    person_stop!(),
    " and a.target = l.agent_id::text \
                        and a.at >= least(l.created_at, (select min(p.created_at) from secret_turn_lease p \
                              where p.agent_id = l.agent_id and p.cause_message_id = l.cause_message_id)) \
                        and coalesce(a.detail->>'channelId', h.channel_id::text) = h.channel_id::text \
                        and coalesce(a.detail->>'threadRootId', h.id::text) = h.id::text) as stopped \
               from secret_turn_lease l \
               left join agent_config g on g.account_id = l.agent_id \
               left join message h on h.id = l.thread_root_id \
              where l.id = any(string_to_array($1, ',')::uuid[])) x"
);

/// 찾은 것 — 까닭이 없으면 `work` 가 이을 일이다.
#[derive(Debug, Default)]
struct Look {
    work: Option<String>,
    found: Option<String>,
    steps: u32,
}

/// 카드 `card` 의 허락으로 `asker` 가 깰 때 이을 일. 이 길의 카드가 아니면 아무것도 남기지 않고 비운다.
pub async fn resumed(
    conn: &mut PgConnection,
    card: &str,
    asker: &str,
    actor: &str,
) -> Option<String> {
    if !READY.load(Ordering::Relaxed) {
        return None;
    }
    let at = read(conn, "card resume", CARD_SQL, &[card, asker, actor]).await?;
    let (thread, lease) = at.split_once(':')?;
    let mut look = Look::default();
    let why = search(conn, card, asker, actor, thread, lease, &mut look)
        .await
        .err();
    if why.is_some() {
        look.work = None;
    }
    super::measure::record(super::measure::Event {
        kind: KIND_CARD_RESUMED,
        account_id: Some(asker.to_owned()),
        channel_id: None,
        thread_root_id: Some(thread.to_owned()),
        ref_id: Some(card.to_owned()),
        value: Some(i64::from(why.is_none())),
        detail: Some(serde_json::json!({
            "why": why, "steps": look.steps, "work": look.work, "found": look.found,
        })),
    });
    look.work
}

/// 이을 일을 `look.work` 에 적는다. 하나라도 어긋나거나 못 읽으면 까닭을 돌려준다.
async fn search(
    conn: &mut PgConnection,
    card: &str,
    asker: &str,
    actor: &str,
    thread: &str,
    lease: &str,
    look: &mut Look,
) -> Result<(), String> {
    let mixed = read(conn, "card mixed", MIXED_SQL, &[asker, thread, actor]).await;
    match mixed.as_deref() {
        Some("none") => {}
        Some(m) => return Err(m.to_owned()),
        None => return Err("unread".into()),
    }
    if lease.is_empty() {
        return Err("no_turn".into());
    }
    let (found, path) = climb(conn, lease, actor, look).await?;
    look.found = Some(found.clone());
    let bundle = read(conn, "card bundle", BUNDLE_SQL, &[&found])
        .await
        .ok_or("bundle_unknown")?;
    let mut parts = bundle.split(':');
    if parts.next() != Some(actor) {
        return Err("other_person".into());
    }
    let root = parts.next().ok_or("bundle_unknown")?.to_owned();
    let owned_by = parts.next().ok_or("bundle_unknown")?.to_owned();
    if canceled(conn, &found).await != Some(false) {
        return Err("found_stopped".into());
    }
    let pick = read(conn, "card pick", PICK_SQL, &[card, &bundle])
        .await
        .ok_or("no_own_work")?;
    let (work, first) = pick.split_once(':').ok_or("unread")?;
    if canceled(conn, work).await != Some(false) {
        return Err("work_stopped".into());
    }
    for t in [thread, root.as_str()] {
        let v = read(conn, "card stops", THREAD_STOPPED_SQL, &[t, first]).await;
        if v.as_deref() != Some("false") {
            return Err("person_stopped".into());
        }
    }
    match read(conn, "card path", PATH_SQL, &[&path.join(","), &owned_by])
        .await
        .as_deref()
    {
        Some("ok") => {}
        Some(why) => return Err(why.to_owned()),
        None => return Err("unread".into()),
    }
    look.work = Some(work.to_owned());
    Ok(())
}

/// 임대 `lease` 에서 거슬러 올라가 처음 나오는 일([`STEP_SQL`])과, 지나온 임대들(`lease` 와 일을 찾은 임대도 든다).
async fn climb(
    conn: &mut PgConnection,
    lease: &str,
    actor: &str,
    look: &mut Look,
) -> Result<(String, Vec<String>), String> {
    let mut at = lease.to_owned();
    let mut path = Vec::new();
    while look.steps < MAX_STEPS {
        if path.contains(&at) {
            return Err("cycle".into());
        }
        path.push(at.clone());
        let step = read(conn, "card step", STEP_SQL, &[&at, actor])
            .await
            .ok_or("unread")?;
        match step.split_once(':') {
            Some(("work", w)) => return Ok((w.to_owned(), path)),
            Some(("up", l)) => at = l.to_owned(),
            Some((_, why)) => return Err(why.to_owned()),
            None => return Err("unread".into()),
        }
        look.steps += 1;
    }
    Err("too_far".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statements_only_read() {
        for s in [
            CARD_SQL,
            STEP_SQL,
            PICK_SQL,
            MIXED_SQL,
            THREAD_STOPPED_SQL,
            PATH_SQL,
        ] {
            let s = s.to_lowercase();
            for w in [
                "insert into",
                "update ",
                "delete from",
                "for update",
                "body",
            ] {
                assert!(!s.contains(w), "{w}");
            }
        }
    }
}
