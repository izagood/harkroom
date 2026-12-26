-- 사람이 멈춘 턴의 일에 취소가 적혔는지 감사 기록과 견준다(core/auth_work_shadow.rs 의 STOPS_SQL). 읽기만 한다.
-- $1 부터 $2 앞까지의 감사 줄 agent.turn.canceled 를 갈래마다 센다. 읽는 법은 docs/work-model.md 에 있다.
--
-- - repeat: 사람이 같은 세션을 다시 멈춘 줄. 첫 줄만 견준다.
-- - by_delegation: 에이전트가 멈췄거나 아래로 전한 멈춤. 취소는 위임의 결말로 읽으므로 여기서 견주지 않는다.
-- - terminal: 사람이 연 터미널. 턴의 일이 없다.
-- - unmarked:<까닭>: 못 적은 까닭이 측정에 남아 있다. 이것을 먼저 본다.
-- - marked: 그 턴의 일에 취소가 멈춘 때까지(뒤로 10분) 적혀 있다.
-- - missing: 멘션 턴인데 취소도 까닭도 없다.
-- - unknown_mode: 세션 종류를 적기 전 판의 줄이다.
with stops as (
  select a.id, a.at, a.target as agent, a.detail->>'threadRootId' as thread, a.detail->>'causeMessageId' as cause,
         a.detail->>'mode' as mode, coalesce(a.detail->>'via', '') as via,
         row_number() over (partition by a.target, coalesce(nullif(a.detail->>'sessionId', ''), a.id::text),
                                         coalesce(a.detail->>'via', '') in ('', 'requester') order by a.id) as nth
    from audit_log a
   where a.action = 'agent.turn.canceled' and a.at >= $1::timestamptz and a.at < $2::timestamptz
), judged as (
  select case
           when s.via not in ('', 'requester') then 'by_delegation'
           when s.nth > 1 then 'repeat'
           when s.mode is null then 'unknown_mode'
           when s.mode <> 'mention' then 'terminal'
           else coalesce((
             select 'unmarked:' || (e.detail->>'branch') from measure_event e
              where e.kind = 'auth_work.cancel_unmarked' and e.account_id::text = s.agent
                and coalesce(e.detail->>'via', 'turn_stop') = 'turn_stop'
                and e.created_at >= s.at - interval '1 minute' and e.created_at < s.at + interval '10 minutes'
                and coalesce(e.thread_root_id::text, '') = coalesce(s.thread, '')
                and coalesce(e.ref_id, '') = coalesce(s.cause, '')
              order by e.created_at limit 1), (
             select 'marked' from secret_turn_lease l join auth_work k on k.id = l.auth_work_id
              where l.agent_id::text = s.agent and l.thread_root_id::text = s.thread and l.cause_message_id::text = s.cause
                and l.created_at <= s.at and k.assignee_account_id = l.agent_id
                and k.canceled_at < s.at + interval '10 minutes' limit 1), 'missing')
         end as branch
    from stops s
)
select j.branch, count(*)::int8 as n from judged j group by j.branch order by j.branch
