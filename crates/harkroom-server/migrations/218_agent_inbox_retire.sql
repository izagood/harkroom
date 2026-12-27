-- 옛 에이전트 inbox 줄 정리(E3-5). 216·E3-4 뒤로 에이전트 깨움의 정본은 `wake` 행이고, 서버는 에이전트 inbox 줄을 더 쓰지도
-- 읽지도 않는다(거울 루프 `wake.mirror` 도 지웠다). 남은 에이전트 inbox 줄을 마지막으로 한 번 깨움 행에 맞춘 뒤 지운다.
-- 사람 계정 줄은 건드리지 않는다.
--
-- 1. 아직 깨움 행이 없는 에이전트 줄을 베낀다(지운 거울의 MIRROR_SQL 과 같은 꼴, 창 없이 전부). 읽은 줄은 바로 `done`.
--    `wire_id` 는 그 inbox 줄 id(같은 수열) — 러너가 쥔 번호가 그대로 산다.
-- 2. 열린 깨움인데 짝 inbox 줄이 읽혔으면 닫고(CLOSE_SQL), 칸 넷이 다르면 맞춘다(FILL_SQL).
-- 3. 에이전트 inbox 줄을 지우고 깨움 행의 `inbox_id` 고리를 푼다. inbox 를 참조하는 FK 는 `push_job.inbox_id`(cascade) 하나뿐이고,
--    push_job 은 사람 줄에만 선다 — 에이전트 줄을 지워도 다른 표는 건드리지 않는다.
--
-- 되돌리기 없음: 이 판 뒤로 에이전트 깨움을 inbox 로 내리는 길(되채움)은 없다. 쓰기 역할 GRANT 는 새로 필요 없다(마이그 역할이 한다).
insert into wake (account_id, message_id, channel_id, thread_root_id, reason, inbox_id, created_at,
                  wire_id, team_id, via_edit, stale_notified_at, state, closed_at)
select i.account_id, i.message_id, m.channel_id, coalesce(m.thread_root_id, m.id), i.reason, i.id, i.created_at,
       i.id, i.team_id, i.via_edit, i.stale_notified_at,
       case when i.read_at is null then 'pending' else 'done' end, i.read_at
  from inbox i
  join account a on a.id = i.account_id and a.kind = 'agent'
  join message m on m.id = i.message_id
 where not exists (select 1 from wake w where w.inbox_id = i.id)
   and not exists (select 1 from wake w where w.wire_id = i.id)
on conflict do nothing;

update wake w set state = 'done', closed_at = i.read_at
  from inbox i
 where i.id = w.inbox_id and i.read_at is not null and w.state in ('pending', 'delivered');

update wake w
   set wire_id = coalesce(w.wire_id, i.id), team_id = i.team_id, via_edit = i.via_edit, stale_notified_at = i.stale_notified_at
  from inbox i
 where i.id = w.inbox_id and w.state in ('pending', 'delivered')
   and (w.wire_id is null or w.team_id is distinct from i.team_id or w.via_edit <> i.via_edit
        or w.stale_notified_at is distinct from i.stale_notified_at);

with d as (
  delete from inbox i using account a
   where a.id = i.account_id and a.kind = 'agent'
  returning i.id)
update wake w set inbox_id = null from d where w.inbox_id = d.id;
