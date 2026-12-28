//! 턴 임대에 권한용 일([`super::wake_origin`])이 비었거나 그 일의 담당이 다른 에이전트일 때, 그 턴을 깨운 출처와 까닭을 측정
//! ([`KIND_LEASE_WORK_GAP`])에 남긴다. **기록만 한다** — 임대·일·허락 판정은 이 값을 읽지 않는다.
//!
//! - [`note`] 는 임대가 커밋된 **뒤에** 부르고 기다리지 않는다. 읽기·쓰기는 요청 밖의 다른 연결에서 돌고, 실패는 로그 한 줄(오류 종류만)로 삼킨다.
//! - 일이 있고 담당도 맞는 임대는 줄을 남기지 않는다.
//! - id 와 까닭 코드만 싣는다 — 글·이름은 읽지도 싣지도 않는다.
//! - 까닭은 임대를 낸 직후의 행으로 정한다. 깨움이 선 때와 그 사이에 바뀐 것(위임이 닫힘 등)은 가르지 못한다.
use super::measure::Event;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;

/// 일이 비었거나 담당이 다른 임대 한 건 — `account_id` 는 턴의 에이전트, `ref_id` 는 임대 id. `detail`:
///
/// - `gap`: `blank`(일이 빔) · `other_assignee`(일의 담당이 다른 에이전트).
/// - `branch`: 까닭 코드. `side`: 까닭의 묶음([`side`]).
/// - `origins`: 깨운 출처들(쉼표로 이은 `wake.origin`).
/// - `work`: 임대에 적힌 일(담당이 다를 때).
/// - `from`: 그 깨움을 낳은 턴의 임대. `branch` 가 `from_blank` 면 이것을 `ref_id` 로 따라 올라가 처음 빈 자리를 찾는다.
pub const KIND_LEASE_WORK_GAP: &str = "auth_work.lease_gap";

/// 임대 `$1` 의 (`gap`, `branch`, `origins`, 일, 앞 임대). 일이 있고 담당이 맞으면 줄이 없다.
///
/// `src` 는 일을 실어 온 글이다: 넘긴 일의 결말·소식이면 그 위임을 건 글, 아니면 원인 글. `up` 은 그 글을 쓴 턴의 임대다.
pub const GAP_SQL: &str = "with l as materialized (\
       select l.id, l.agent_id, l.cause_message_id, l.auth_work_id, k.assignee_account_id as assignee \
         from secret_turn_lease l left join auth_work k on k.id = l.auth_work_id \
        where l.id = $1::uuid and (l.auth_work_id is null or k.assignee_account_id is distinct from l.agent_id)), \
     w as materialized (\
       select w.origin, w.auth_work_id, w.delegation_id from l \
         join wake w on w.account_id = l.agent_id and w.message_id = l.cause_message_id and w.state <> 'canceled'), \
     o as (select coalesce(array_agg(distinct w.origin), '{}') as has, count(*) as n, count(w.auth_work_id) as known, \
                  count(distinct w.auth_work_id) as works from w), \
     call as materialized (\
       select d.id, d.message_id, \
              exists (select 1 from auth_work k where k.delegation_id = d.id) as worked, \
              exists (select 1 from team_delegation_item i where i.delegation_id = d.id \
                         and i.closed_reason = 'superseded') as replaced, \
              exists (select 1 from team_delegation_item i left join message c on c.id = i.closed_by_message_id \
                       where i.delegation_id = d.id \
                         and (i.outcome in ('canceled', 'timeout') \
                           or (i.outcome is not null and c.author_id is distinct from i.delegate_account_id))) as stopped, \
              exists (select 1 from team_delegation_item i where i.delegation_id = d.id \
                         and i.outcome is not null and i.outcome <> 'reported') as closed \
         from l join message m on m.id = l.cause_message_id cross join o \
         join team_delegation d on d.lead_account_id = l.agent_id and d.thread_root_id = coalesce(m.thread_root_id, m.id) \
        where o.has && array['delegation_done', 'delegation_update'] \
          and (d.id in (select w.delegation_id from w) or d.message_id = m.id \
            or exists (select 1 from team_delegation_item i where i.delegation_id = d.id and i.delegate_account_id = m.author_id)) \
        order by d.id in (select w.delegation_id from w where w.delegation_id is not null) desc, \
                 d.message_id = m.id desc, d.created_at desc limit 1), \
     src as (\
       select s.author_id, s.cause_message_id, s.created_at, a.kind from l \
         join message s on s.id = coalesce((select c.message_id from call c), l.cause_message_id) \
         join account a on a.id = s.author_id), \
     up as (\
       select p.id, p.auth_work_id, k.assignee_account_id = p.agent_id as own from src \
         join secret_turn_lease p on p.agent_id = src.author_id and p.cause_message_id = src.cause_message_id \
          and p.created_at <= src.created_at + interval '1 millisecond' \
         left join auth_work k on k.id = p.auth_work_id \
        order by p.created_at desc limit 1), \
     handed as (\
       select case when not exists (select 1 from up) then 'no_turn' \
                   when (select u.auth_work_id is null from up u) then 'from_blank' \
                   when (select u.own is not true from up u) then 'from_called' \
                   else 'unlinked' end as why) \
     select case when l.auth_work_id is null then 'blank' else 'other_assignee' end, \
            case \
              when l.auth_work_id is not null then case \
                when o.has <> array['agent_call'] then 'other_work' \
                when exists (with recursive a as (\
                       select k.id, k.parent_id, k.assignee_account_id from auth_work k where k.id = l.auth_work_id \
                       union select p.id, p.parent_id, p.assignee_account_id from a join auth_work p on p.id = a.parent_id) \
                     select 1 from a where a.assignee_account_id = l.agent_id) then 'called_above' \
                when exists (select 1 from message m \
                       join team_delegation d on d.lead_account_id = m.author_id and d.thread_root_id = coalesce(m.thread_root_id, m.id) \
                        and d.close_on = 'report' \
                       join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = l.agent_id and i.outcome is null \
                      where m.id = l.cause_message_id) then 'called_below' \
                else 'called_only' end \
              when o.n = 0 then 'no_wake' \
              when o.has @> array['unrecorded'] then 'unrecorded' \
              when o.known > 0 and (o.known < o.n or o.works > 1) then 'mixed' \
              when o.known > 0 then 'unread' \
              when o.has @> array['automation'] then 'automation' \
              when o.has && array['human_post', 'human_reply', 'message_edit'] then 'person_unrooted' \
              when o.has @> array['ask_answered'] and exists (select 1 from auth_work_card c where c.message_id = l.cause_message_id) \
                then 'card_other_person' \
              when o.has && array['delegation_done', 'delegation_update'] then case \
                when not exists (select 1 from call) then 'call_unknown' \
                when (select not c.worked from call c) then handed.why \
                when (select c.replaced from call c) then 'call_replaced' \
                when (select c.stopped from call c) then 'call_stopped' \
                when o.has @> array['delegation_update'] and (select c.closed from call c) then 'late_news' \
                else 'unlinked' end \
              when o.has && array['ask_answered', 'agent_call', 'delegation', 'scheduled'] then handed.why \
              when cardinality(o.has) = 1 then o.has[1] \
              else 'other' end, \
            array_to_string(o.has, ','), l.auth_work_id::text, (select u.id::text from up u) \
       from l cross join o cross join handed";

/// 까닭의 묶음.
///
/// - `meant`: 다른 사람의 답·자동화·멈추거나 닫힌 위임처럼 **일부러** 잇지 않는다.
/// - `path`: 그 출처는 일을 잇지 않는 길이다.
/// - `passed`: 앞 턴의 일이 이미 비어 있었다. 처음 자리는 `from` 을 따라가 찾는다.
/// - `cut`: 앞 턴이나 다른 깨움에는 일이 있었는데 이 턴에 제 일로 오지 않았다.
/// - `unknown`: 행만으로는 가를 수 없다.
pub fn side(branch: &str) -> &'static str {
    match branch {
        "automation" | "card_other_person" | "call_stopped" | "call_replaced" | "late_news"
        | "called_only" => "meant",
        "ask_closed" | "ask_step" | "ui_action" | "scheduled_post" | "plan_start"
        | "system_line" => "path",
        "from_blank" => "passed",
        "from_called" | "mixed" | "called_above" | "called_below" => "cut",
        _ => "unknown",
    }
}

static POOL: OnceLock<PgPool> = OnceLock::new();

/// 기록을 켠다(프로세스에 한 번) — 읽는 표의 권한은 [`super::auth_work_shadow::SHADOW_PRIVILEGES`] 와
/// [`super::wake_origin::AUTH_WORK_PRIVILEGES`] 안에 있다(`main.rs` 가 확인한다).
pub fn enable(pool: PgPool) {
    let _ = POOL.set(pool);
}

type Row = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 임대 하나를 읽어 남길 줄을 만든다. 남길 것이 없으면 `None`.
pub async fn look(
    pool: &PgPool,
    agent: &str,
    channel: &str,
    thread: &str,
    lease: &str,
) -> sqlx::Result<Option<Event>> {
    let row: Option<Row> = sqlx::query_as(GAP_SQL)
        .bind(lease)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(gap, branch, origins, work, from)| Event {
        kind: KIND_LEASE_WORK_GAP,
        account_id: Some(agent.to_owned()),
        channel_id: Some(channel.to_owned()),
        thread_root_id: Some(thread.to_owned()),
        ref_id: Some(lease.to_owned()),
        value: Some(1),
        detail: Some(json!({
            "gap": gap, "side": side(&branch), "branch": branch, "origins": origins, "work": work, "from": from,
        })),
    }))
}

/// 방금 커밋된 임대를 본다 — 기다리지 않는다. 꺼져 있거나 일 잇기가 꺼져 있거나 런타임 밖이면 아무것도 하지 않는다.
pub fn note(agent: &str, channel: &str, thread: &str, lease: &str) {
    if !super::wake_origin::ready() {
        return;
    }
    let Some(pool) = POOL.get() else { return };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let [agent, channel, thread, lease] = [agent, channel, thread, lease].map(str::to_owned);
    rt.spawn(async move {
        match look(pool, &agent, &channel, &thread, &lease).await {
            Ok(Some(e)) => super::measure::record(e),
            Ok(None) => {}
            Err(e) => eprintln!(
                "auth work: lease gap not recorded ({})",
                crate::db_trace::kind(&e)
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statement_only_reads() {
        let s = GAP_SQL.to_lowercase();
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

    #[test]
    fn every_origin_without_a_link_has_a_side() {
        for b in [
            "ask_closed",
            "ask_step",
            "ui_action",
            "scheduled_post",
            "plan_start",
        ] {
            assert_eq!(side(b), "path");
        }
        assert_eq!(side("from_blank"), "passed");
        assert_eq!(side("pr_watch"), "unknown");
    }
}
