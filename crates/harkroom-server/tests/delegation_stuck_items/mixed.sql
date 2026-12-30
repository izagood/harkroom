-- 막힘 훑기가 읽는 표를 고루 섞어 채운다: 스레드 60 · 에이전트 6 · 위임 600(담당 하나나 둘). 씨가 고정이라 늘 같은 줄이 선다.
set session_replication_role = replica;
select setseed(0.42);
insert into account (handle, display_name, kind) select 'mix' || g, 'x', 'agent' from generate_series(1, 6) g;
create temp table a as select id, row_number() over (order by handle)::int n from account where handle like 'mix%';
create temp table ch as select id from channel limit 1;
create temp table t as select gen_random_uuid() id, g n from generate_series(1, 60) g;
insert into message (id, channel_id, author_id, body, kind, meta) select t.id, ch.id, a.id, 'x', 'user', '{}' from t, ch, a where a.n = 1;
-- 답글: 열린 카드 · 답한 카드 · 닫힌 카드 · 막힘 카드 · 보고 · 보통 글. 일부는 지운 글이다.
create temp table g as
  select n, 1 + floor(random() * 60)::int tn, 1 + floor(random() * 6)::int an, floor(random() * 24)::int k, random() < 0.1 gone, random() * 40 age
    from generate_series(1, 1500) n;
insert into message (channel_id, thread_root_id, author_id, body, kind, meta, created_at, deleted_at)
select ch.id, t.id, a.id, 'x', 'user',
       case g.k when 0 then '{"kind":"ask","ask":{"to":{"kind":"human"}}}' when 1 then '{"ask":{"answeredWith":"x"}}' when 2 then '{"ask":{"closedAt":"x"}}'
                when 3 then '{"stuckCard":{},"ask":{}}' when 4 then '{"kind":"report"}' when 5 then '{"ask":{"answeredWith":null}}' else '{}' end::jsonb,
       now() - g.age * interval '1 day', case when g.gone then now() end
  from g join t on t.n = g.tn join a on a.n = g.an, ch;
-- 위임: 30일 앞뒤에 걸치고, 일부는 앞 위임의 하위다.
create temp table d as
  select gen_random_uuid() id, n, 1 + floor(random() * 60)::int tn, 1 + floor(random() * 6)::int lead, 1 + floor(random() * 6)::int w1,
         1 + floor(random() * 6)::int w2, random() * 33 age, random() < 0.7 duty, random() < 0.3 sub from generate_series(1, 600) n;
insert into team_delegation (id, message_id, lead_account_id, channel_id, thread_root_id, created_at, parent_delegation_id)
select d.id, t.id, a.id, ch.id, t.id, now() - d.age * interval '1 day', case when d.sub then p.id end
  from d join t on t.n = d.tn join a on a.n = d.lead left join d p on p.n = d.n / 2, ch;
insert into report_duty (delegation_id) select id from d where duty;
insert into team_delegation_item (delegation_id, delegate_account_id, outcome, closed_reason, closed_by_message_id, closed_at)
select x.id, a.id, o, case when o = 'closed' then case when r < 0.5 then 'delegator_close' else 'superseded' end end,
       case when r < 0.8 and o = 'closed' then x.root end, case when o is not null then now() - x.age * interval '1 day' + interval '1 hour' end
  from (select d.id, d.age, w, t.id root, random() r, (array[null, null, 'failed', 'timeout', 'closed', 'canceled', 'reported', 'done'])[1 + floor(random() * 8)::int] o
          from d join t on t.n = d.tn cross join lateral (select distinct w from unnest(array[d.w1, d.w2]) w) ws) x join a on a.n = x.w;
-- 턴 · 깨움 · 예약은 담당 옆에 드물게 선다.
create temp table i as select i.delegate_account_id who, d.thread_root_id root, d.channel_id, random() r, random() s
  from team_delegation_item i join team_delegation d on d.id = i.delegation_id;
insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, ended_at)
select gen_random_uuid()::text, who, gen_random_uuid(), gen_random_uuid(), channel_id, root, now() + (s - 0.3) * interval '1 day', case when s > 0.8 then now() end
  from i where r < 0.1;
create temp table w as select gen_random_uuid() id, * from i where r between 0.1 and 0.4;
insert into message (id, channel_id, thread_root_id, author_id, body, kind, meta)
select id, channel_id, root, who, 'x', 'wake', case when s < 0.3 then '{"wake":{"quotaWait":"q"}}' when s < 0.5 then '{"wake":{"loop":{}}}' else '{"wake":{}}' end::jsonb from w;
insert into agent_wake (account_id, channel_id, message_id, wake_at, fired_at, canceled_at)
select who, channel_id, id, now(), case when s > 0.9 then now() end, case when s between 0.8 and 0.9 then now() end from w where r < 0.25;
insert into wake (account_id, message_id, reason, state, origin, created_at)
select who, id, 'mention', (array['pending', 'delivered', 'done'])[1 + floor(s * 3)::int], 'human_post', now() - s * interval '8 minutes' from w where r >= 0.25;
-- PR: 번호 하나를 위임 둘쯤이 나눠 갖고, 브랜치가 어긋나거나 push 기록이 없는 것도 있다.
insert into delegation_pr (delegation_id, scope, number, branch, agent_account_id, state, head_sha, ended_at)
select d.id, 'repo:o/r', 1 + d.n / 2, 'b' || (d.n % 7 / 6), a.id, s, md5((d.n / 2)::text) || '00000000', case when s <> 'open' then now() end
  from (select *, case when random() < 0.7 then 'open' else 'merged' end s from d) d join a on a.n = d.w1 where d.n % 3 > 0;
insert into work_push (lease_id, agent_account_id, scope, branch, head_sha)
select gen_random_uuid(), p.agent_account_id, p.scope, case when random() < 0.1 then 'other' else p.branch end, p.head_sha from delegation_pr p where random() < 0.6;
set session_replication_role = origin;
