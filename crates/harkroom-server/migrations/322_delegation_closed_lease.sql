-- 위임자가 `delegation.close` 로 닫은 의무에 닫은 턴의 임대를 적고, 같은 턴이 같은 일을 다시 맡겼으면 그 새 일을 찾는다.
--
-- - closed_lease_id: 닫은 턴의 임대. 원인 글이나 살아 있는 임대를 모르면 비운다. 옛 줄은 채우지 않는다. 참조 제약을 두지 않는다 —
--   임대 줄이 없으면 읽는 쪽이 비운다.
-- - reissued_work(일): 일의 의무를 닫은 턴이 닫은 뒤 같은 담당·스레드·계획 단계로 새 위임 하나를 걸었고, 그 사이 사람의 말이 없었을 때만
--   새 위임의 일. 하나라도 어긋나거나 못 읽으면 null 이고, 읽는 쪽(`wake_origin.rs` 의 `heirs!`)은 지금처럼 멈춘 것으로 본다.
--   시킨 사람과 소유자들은 읽는 쪽이 견준다.
-- - 함수는 부른 역할의 권한으로 읽는다(SECURITY INVOKER) — 읽을 권한이 없으면 null 이고, 이 갈래에 들지 않는 일의 판정은 그대로다.
--
-- GRANT: 서버 쓰기 역할에 `update (closed_lease_id) on team_delegation_item`. 없으면 닫기는 그대로 되고 칸만 빈다.
-- 잠금: team_delegation_item 에 ACCESS EXCLUSIVE 를 잠깐(null 칸 더하기).
-- 되돌리기: 서버를 앞 판으로 돌린 뒤 drop function reissued_work(uuid); alter table team_delegation_item drop column closed_lease_id;

alter table team_delegation_item add column closed_lease_id uuid null;

create function reissued_work(p_work uuid) returns uuid
language plpgsql stable strict set search_path = public, pg_temp as $$
declare
  k       record;  -- 닫힌 일과 그 위임
  l       record;  -- 닫은 턴의 임대
  n       record;  -- 새 위임
  birth   record;  -- 그 임대를 낳은 깨움
  l_end   timestamptz;
  v_first uuid;
  v_born  timestamptz;
  v_prev  timestamptz;
  v_roots uuid[];
  v_whole boolean;
  v_count int;
  -- 사람의 말로 선 깨움. `unrecorded` 는 모름이라 같이 센다.
  c_people constant text[] := array['human_post', 'human_reply', 'message_edit', 'ask_answered', 'ask_closed', 'ask_step',
                                    'ui_action', 'plan_start', 'unrecorded'];
begin
  select w.parent_id, w.assignee_account_id as delegate, d.lead_account_id as lead, d.thread_root_id as thread, d.plan_step_id as step,
         d.id as delegation, d.created_at as given_at, i.closed_at, i.closed_lease_id
    into k
    from auth_work w
    join team_delegation d on d.id = w.delegation_id
    join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = w.assignee_account_id
   where w.id = p_work and w.parent_id is not null and d.lead_account_id <> w.assignee_account_id
     and i.outcome = 'closed' and i.closed_reason = 'delegator_close' and i.closed_by_message_id is null
     and i.closed_lease_id is not null and i.closed_at is not null;
  if not found then return null; end if;

  -- 칸의 값만 믿지 않는다: 위임자의 임대이고, 부모 일의 턴이고, 닫은 때가 그 임대 안이다.
  select s.cause_message_id as cause, s.thread_root_id as thread, s.created_at, least(s.ended_at, s.expires_at) as ends_at
    into l
    from secret_turn_lease s
   where s.id = k.closed_lease_id and s.agent_id = k.lead and s.auth_work_id = k.parent_id;
  if not found or k.closed_at < l.created_at or k.closed_at > l.ends_at then return null; end if;
  l_end := l.ends_at;

  -- 그 턴이 닫은 것 하나, 닫은 뒤 새로 건 것 하나.
  select count(*) into v_count
    from team_delegation_item i join team_delegation d on d.id = i.delegation_id
   where d.lead_account_id = k.lead and d.thread_root_id = k.thread and d.plan_step_id is not distinct from k.step
     and i.delegate_account_id = k.delegate and i.closed_lease_id = k.closed_lease_id
     and i.closed_reason = 'delegator_close' and i.closed_by_message_id is null;
  if v_count <> 1 then return null; end if;
  select count(*) into v_count
    from team_delegation d join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = k.delegate
   where d.lead_account_id = k.lead and d.thread_root_id = k.thread and d.plan_step_id is not distinct from k.step
     and d.id <> k.delegation and d.created_at > k.closed_at and d.created_at <= l_end;
  if v_count <> 1 then return null; end if;
  select d.created_at as given_at, w.id as work
    into n
    from team_delegation d
    join team_delegation_item i on i.delegation_id = d.id and i.delegate_account_id = k.delegate
    join message m on m.id = d.message_id and m.author_id = k.lead and m.cause_message_id = l.cause
    join auth_work w on w.delegation_id = d.id and w.assignee_account_id = k.delegate and w.parent_id = k.parent_id
   where d.lead_account_id = k.lead and d.thread_root_id = k.thread and d.plan_step_id is not distinct from k.step
     and d.id <> k.delegation and d.created_at > k.closed_at and d.created_at <= l_end;
  if not found then return null; end if;

  -- 다시 받은 임대면 첫 임대까지 올라가고, 그 앞 임대 뒤에 선 깨움 가운데 가장 이른 것부터 본다(임대의 시각은 밀리초로 잘려 있다).
  with recursive up as (
    select s.id, s.reissue_of, s.created_at from secret_turn_lease s where s.id = k.closed_lease_id
    union
    select s.id, s.reissue_of, s.created_at from up
      join secret_turn_lease s on s.id = up.reissue_of and s.agent_id = k.lead and s.cause_message_id = l.cause)
  select up.id, up.created_at into v_first, v_born from up where up.reissue_of is null;
  if not found then return null; end if;
  select max(s.created_at) into v_prev from secret_turn_lease s
   where s.agent_id = k.lead and s.cause_message_id = l.cause and s.id <> v_first and s.created_at < v_born;
  select w.id, w.created_at as at, w.origin into birth from wake w
   where w.account_id = k.lead and w.message_id = l.cause and w.state <> 'canceled'
     and w.created_at < v_born + interval '1 millisecond'
     and (v_prev is null or w.created_at >= v_prev + interval '1 millisecond')
   order by w.created_at, w.id limit 1;
  if not found or birth.origin = 'unrecorded' then return null; end if;
  if birth.origin = any(c_people) and k.given_at < birth.at then return null; end if;

  -- 사람 때문에 선 깨움: 그 사이에 선 것과, 앞 위임 뒤에 서서 그때까지 안 닫힌 것. 스레드와 취소를 가리지 않는다.
  if exists (select 1 from wake w
              where w.account_id in (k.lead, k.delegate) and w.origin = any(c_people) and w.id <> birth.id
                and w.created_at <= n.given_at
                and (w.created_at >= birth.at
                     or (w.created_at >= k.given_at and (w.closed_at is null or w.closed_at >= birth.at)))) then
    return null;
  end if;

  -- 멈추기와 사람이 연 터미널.
  if exists (select 1 from audit_log a
              where a.at >= k.given_at and a.at <= n.given_at
                and ((a.action = 'agent.turn.canceled' and a.target in (k.lead::text, k.delegate::text))
                  or (a.action = 'agent.interactive.opened' and a.target = k.lead::text and a.at >= birth.at))) then
    return null;
  end if;

  -- 볼 스레드: 위임, 그 턴, 부모 일부터 뿌리까지. 뿌리에 닿지 못하면 모름이다.
  with recursive up as (
    select w.id, w.parent_id, w.thread_root_id from auth_work w where w.id = k.parent_id
    union
    select w.id, w.parent_id, w.thread_root_id from up join auth_work w on w.id = up.parent_id)
  select array_agg(distinct up.thread_root_id) || array[k.thread, l.thread], bool_or(up.parent_id is null)
    into v_roots, v_whole from up;
  if v_whole is not true then return null; end if;

  -- 사람의 글(지운 것 포함)·버튼, 그 뒤에 고친 글, 그 뒤에 답했거나 닫힌 카드. 고침과 카드는 마지막 때만 남아 끝 시각을 두지 않는다.
  -- 턴을 깨운 글 자신은 깨운 그 순간의 것만 뺀다.
  if exists (
    select 1
      from message m
      left join account a on a.id = m.author_id
      cross join lateral (values
        (case when a.kind is distinct from 'agent' and (m.kind <> 'system' or m.meta ?| array['uiAction', 'uiCheck'])
               and m.created_at <= n.given_at then m.created_at end),
        (case when a.kind is distinct from 'agent' and m.kind <> 'system' then m.edited_at end),
        (case when m.meta->>'kind' = 'ask' then nullif(m.meta->'ask'->>'answeredAt', '')::timestamptz end),
        (case when m.meta->>'kind' = 'ask' then nullif(m.meta->'ask'->>'closedAt', '')::timestamptz end)
      ) said(at)
     where (m.id = any(v_roots) or m.thread_root_id = any(v_roots))
       and said.at >= birth.at and not (m.id = l.cause and said.at = birth.at)) then
    return null;
  end if;
  return n.work;
exception when others then
  raise warning 'reissued_work: unknown (%)', sqlstate;
  return null;
end $$;
