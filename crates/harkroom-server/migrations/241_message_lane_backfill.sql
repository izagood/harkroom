-- CL-9 N2 — 옛 글 이관. 칸(`lane`)이 빈 글을 N1(`core/chat_lane.rs`)과 **같은 4줄 규칙**으로 한 번에 가르고,
-- 작업 로그 칸 에이전트 글에 일(`work_id`, 240)을 붙이고, 사람 칸 답글 수(239)를 다시 센다. 설계 D6(옛 글은 되채우지 않음)을 뒤집는다.
--
-- 규칙(위에서부터 처음 맞는 줄 — `chat_lane::decide` 와 같은 차례):
--   2. 진행·대기 줄 → work · 실패 → human · 카드: 사람 앞(묶음 카드·서버 권한 카드 포함) human, 에이전트 앞 work · 위임 글 → work
--      · 시스템 줄 → work, 사람이 누를 것이 달린 줄(`ACTIONABLE_SYSTEM_KEYS`)만 human
--   1. 사람이 쓴 보통 글 → human
--   3. 에이전트 보통 글·보고: 본문 `<@id>` 가 사람 계정 → human · 원인 글(`cause_message_id`)이 사람 글이거나 사람이 답한 카드 → human
--      · 쓴 이가 **그 글을 쓴 때** 이 스레드에서 열린 위임의 담당 → work · 그 밖(창구) → human
--   4. 판정할 재료가 없으면 human(숨기지 않는 쪽).
-- N1 과 다른 점은 하나다: 「열린 위임 담당」을 지금이 아니라 **글을 쓴 때**로 본다 — `team_delegation(_item)` 의 만든 때·닫은 때로
-- 구간을 잡는다(작업 원장 `work` 는 옛 글 대부분보다 늦게 생겨서 쓰지 않는다). 닫는 보고는 닫힘보다 먼저 쓰이므로 열린 쪽(work)이다.
-- 재료는 모두 **그 글의 스레드 안**이다: 위임은 `d.thread_root_id = 글의 스레드`, 일은 `w.thread_root_id = 글의 스레드` 로만 잇는다.
-- 원인 글·부른 계정은 계정 종류(사람인가)만 읽는다.
--
-- 옛 찍기 다시 판정: N1(INSERT 안에서 칸을 정함) 앞의 찍기(CL-2′, 넣은 뒤 UPDATE)가 `work` 로 찍은 글도 같은 규칙으로 다시 본다 —
--   「사람 할 일이 작업 로그로 간」 글이 여기 있다. 대상은 칸이 `work` 이고 (N1 머지 시각 2026-12-07 09:43:42Z 앞에 쓴 글이거나
--   옛 찍기만 남기는 `meta.laneOrigin.lane` 이 있는 글)이다. 머지와 운영 반영 사이에 옛 서버가 찍은 에이전트 글은 이 표지로 잡힌다
--   (N1 은 `laneOrigin` 에 `messageId` 만 싣는다). N1 뒤 INSERT 안에서 정해진 칸은 건드리지 않는다. 다시 판정해 칸이 그대로면
--   고치지도 적지도 않고, `human` 으로 옮긴 글은 일(`work_id`)도 비운다(작업 로그 칸 글만 일에 붙는다).
--
-- 한 번 더 부를 수 있다: 칸이 빈 글과 위 대상만 고치고 칸이 그대로인 글은 건너뛰므로 되풀이해도 같은 결과다(N3 의 NOT NULL 앞에서 다시 부를 수 있다).
-- 판정은 `message_lane_backfill_plan()` 하나에 있고 이관과 dry-run(읽기만)이 같은 함수를 쓴다. 판정이 돌려주는 줄은 모두 칸이 바뀌는 글이다.
--
-- 되돌리기: 고친 글을 `message_lane_backfill` 표에 적는다(글 id·넣은 칸·원래 칸·붙이거나 비운 일·원래 일). 이 표로 원래 값으로 돌린다 —
--   update message m set lane = b.prior_lane from message_lane_backfill b where b.message_id = m.id and b.lane is not null and m.lane = b.lane;
--   update message m set work_id = b.prior_work_id from message_lane_backfill b
--    where b.message_id = m.id and b.work_touched and m.work_id is not distinct from b.work_id;
--   그 뒤 사람 칸 답글 수는 239 의 칸 트리거가 따라 고친다. N3(NOT NULL) 뒤에는 칸을 null 로 되돌릴 수 없다(옛 찍기 글은 원래 값이 `work` 라 돌릴 수 있다).
--
-- 역할: 두 함수와 기록 표는 마이그레이션 역할만 쓴다(글 쓰기 역할에 권한을 주지 않는다).
-- 시간: 운영 최대 테넌트(글 약 10만)에서 한 트랜잭션이다. 칸이 바뀌는 줄마다 239 의 칸 트리거가 그 스레드의 `thread_stat` 한 줄을 고친다 —
--   이관 tx 가 도는 동안 같은 스레드에 새 글이 들어오면 그 글은 이관이 끝날 때까지 기다린다.

create table message_lane_backfill (
  message_id uuid primary key references message(id) on delete cascade,
  -- 이관이 넣은 칸. 칸을 고치지 않은 글(이미 칸이 있던 작업 로그 글에 일만 붙인 것)은 null.
  lane text check (lane is null or lane in ('human', 'work')),
  -- 원래 칸: 칸이 빈 글은 null, 옛 찍기 다시 판정 글은 'work'.
  prior_lane text check (prior_lane is null or prior_lane in ('human', 'work')),
  -- 칸을 정한 규칙 이름(dry-run 의 줄 이름과 같다).
  rule text,
  -- 이관이 붙이거나(작업 로그 칸) 비운(human 으로 옮긴 옛 찍기 글, null) 일. `work_touched` 일 때만 뜻이 있다.
  work_id uuid,
  -- 원래 일(이관 앞 `message.work_id`).
  prior_work_id uuid,
  -- 이관이 이 글의 `work_id` 를 썼는가(되돌리기는 이 줄만 `prior_work_id` 로 돌린다).
  work_touched boolean not null default false,
  at timestamptz not null default now()
);
revoke all on message_lane_backfill from public;

-- 칸이 바뀔 글마다 넣을 칸·규칙 이름·원래 칸(칸이 빈 글은 null, 옛 찍기 다시 판정은 'work'). 읽기만 한다.
create function message_lane_backfill_plan()
returns table (message_id uuid, lane text, rule text, prior_lane text)
language sql stable set search_path = public, pg_temp as $$
-- plan:begin
with m as (
  select m.id, m.kind, coalesce(m.meta, '{}'::jsonb) as meta, m.body, m.thread_root_id, m.created_at, m.author_id,
         m.cause_message_id, coalesce(a.kind = 'human', false) as author_human, m.lane as prior_lane
    from message m
    left join account a on a.id = m.author_id
   where m.lane is null
      or (m.lane = 'work'
          and (m.created_at < timestamptz '2026-12-07 09:43:42+00'
               or (jsonb_typeof(m.meta->'laneOrigin') = 'object' and m.meta->'laneOrigin' ? 'lane')))
), c as (
  select m.*,
         -- 사람 앞 카드: 묶음 카드·서버 권한 카드(`HUMAN_CARD_KEYS`), 또는 받는 쪽이 사람이거나 적히지 않은 `ask`.
         (m.meta->>'kind' = 'askBundle'
          or exists (select 1 from unnest(array['askBundle', 'permissionRequest', 'permissionMirror', 'mergeDenial', 'blocked']) k
                      where jsonb_typeof(m.meta->k) is distinct from 'null' and m.meta ? k)) as human_card,
         (jsonb_typeof(m.meta->'ask') is distinct from 'null' and m.meta ? 'ask') as has_ask,
         (case when jsonb_typeof(m.meta->'ask'->'to'->'kind') = 'string'
               then m.meta->'ask'->'to'->>'kind' = 'human' else true end) as ask_to_human,
         exists (select 1 from unnest(array['secretNotice', 'planStall', 'skillSlug', 'chatApproval', 'permissionUserDecision', 'operatorOutdated']) k
                  where jsonb_typeof(m.meta->k) is distinct from 'null' and m.meta ? k) as actionable
    from m
), k as (
  select c.*,
         case
           when c.kind in ('progress', 'wake') then 'work:progress'
           when c.human_card then 'human:card'
           when c.has_ask then case when c.ask_to_human then 'human:card' else 'work:agent_card' end
           when jsonb_typeof(c.meta->'kind') = 'string' and c.meta->>'kind' = 'failure' then 'human:failure'
           when jsonb_typeof(c.meta->'kind') = 'string' and c.meta->>'kind' = 'delegation' then 'work:delegation'
           when c.kind = 'system' then case when c.actionable then 'human:actionable_system' else 'work:system' end
           when c.author_human then 'human:person'
         end as by_kind
    from c
)
select k.id,
       split_part(r.rule, ':', 1),
       r.rule,
       k.prior_lane
  from k
  cross join lateral (
    select coalesce(k.by_kind,
      case
        when exists (select 1 from regexp_matches(coalesce(k.body, ''), '<@([0-9a-f-]{36})>', 'g') as t(g)
                       join account x on x.id::text = t.g[1] and x.kind = 'human') then 'human:mentions_person'
        when exists (select 1 from message w join account wa on wa.id = w.author_id
                      where w.id = k.cause_message_id
                        and (wa.kind = 'human'
                             or exists (select 1 from account b where b.kind = 'human'
                                         and b.id::text = w.meta->'ask'->>'answeredBy'))) then 'human:woken_by_person'
        when k.thread_root_id is not null and exists (
               select 1 from team_delegation d
                 join team_delegation_item i on i.delegation_id = d.id
                where d.thread_root_id = k.thread_root_id
                  and i.delegate_account_id = k.author_id
                  and d.created_at <= k.created_at
                  and (i.closed_at >= k.created_at or (i.closed_at is null and i.outcome is null))) then 'work:open_delegate'
        else 'human:front'
      end) as rule
  ) r
 where k.prior_lane is distinct from split_part(r.rule, ':', 1)
-- plan:end
$$;
revoke execute on function message_lane_backfill_plan() from public;

-- 칸이 빈 글을 고치고, 작업 로그 칸 에이전트 글에 일을 붙이고, 바뀐 스레드의 사람 칸 답글 수를 다시 센다. 고친 칸 수를 돌려준다.
create function message_lane_backfill() returns integer
language plpgsql set search_path = public, pg_temp as $$
declare
  n integer;
begin
  -- 원래 값은 UPDATE 앞 판(`o`)에서 읽는다. 옛 찍기 글은 판정 뒤 칸이 그대로(`m.lane is not distinct from p.prior_lane`)일 때만 고친다.
  -- human 으로 옮긴 옛 찍기 글은 일도 비운다(work_touched).
  with p as (select * from message_lane_backfill_plan()),
       o as (select m.id, m.work_id from message m join p on p.message_id = m.id),
       u as (update message m
                set lane = p.lane,
                    work_id = case when p.prior_lane is not null and p.lane = 'human' then null else m.work_id end
               from p
              where m.id = p.message_id and m.lane is not distinct from p.prior_lane
             returning m.id, p.lane, p.rule, p.prior_lane, (p.prior_lane is not null and p.lane = 'human') as cleared)
  insert into message_lane_backfill (message_id, lane, rule, prior_lane, work_id, prior_work_id, work_touched)
  select u.id, u.lane, u.rule, u.prior_lane, null, o.work_id, u.cleared from u join o on o.id = u.id
  on conflict (message_id) do update set lane = excluded.lane, rule = excluded.rule, prior_lane = excluded.prior_lane,
    work_id = excluded.work_id, prior_work_id = excluded.prior_work_id, work_touched = excluded.work_touched, at = excluded.at;
  get diagnostics n = row_count;

  -- 일 붙이기(`core/message_work.rs` 와 같은 차례): 위임 글은 그 위임의 첫 하위 작업(담당 순), 그 밖 작업 로그 칸 에이전트 글은
  -- 그 글을 쓴 때 열려 있던 쓴 이의 그 스레드 작업 — 위임으로 받은 하위 작업이 먼저, 그다음 가장 새것. 못 찾으면 비워 둔다.
  with g as (
    select m.id,
           coalesce(
             (select w.id from team_delegation d join work w on w.delegation_id = d.id
               where d.message_id = m.id and d.thread_root_id = m.thread_root_id and w.thread_root_id = m.thread_root_id
               order by w.assignee_account_id limit 1),
             (select w.id from work w
               where w.thread_root_id = m.thread_root_id and w.assignee_account_id = m.author_id
                 and w.created_at <= m.created_at and (w.closed_at is null or w.closed_at >= m.created_at)
               order by (w.delegation_id is not null) desc, w.created_at desc, w.id desc limit 1)) as work_id
      from message m
      join account a on a.id = m.author_id and a.kind = 'agent'
     where m.lane = 'work' and m.work_id is null and m.thread_root_id is not null
  ),
       u as (update message m set work_id = g.work_id from g
              where m.id = g.id and g.work_id is not null and m.work_id is null
             returning m.id, g.work_id)
  -- 원래 일은 null(위 조건 `m.work_id is null`)이다.
  insert into message_lane_backfill (message_id, work_id, prior_work_id, work_touched)
  select u.id, u.work_id, null, true from u
  on conflict (message_id) do update set work_id = excluded.work_id, prior_work_id = null, work_touched = true, at = excluded.at;

  -- 답글 수: 칸 트리거(239)가 줄마다 고쳤지만, 이번에 바뀐 스레드는 한 번 더 통째로 센다(239 의 백필과 같은 식).
  update thread_stat s
     set human_reply_count = c.n
    from (select thread_root_id,
                 count(*) filter (where kind not in ('progress', 'wake') and coalesce(lane, 'human') <> 'work')::int as n
            from message
           where thread_root_id in (select m.thread_root_id from message_lane_backfill b join message m on m.id = b.message_id
                                     where b.at = now() and m.thread_root_id is not null)
             and deleted_at is null
           group by thread_root_id) c
   where s.root_id = c.thread_root_id;

  return n;
end $$;
revoke execute on function message_lane_backfill() from public;

select message_lane_backfill();
