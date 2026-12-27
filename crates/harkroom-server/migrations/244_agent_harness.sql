-- X5a — 에이전트 하네스 **집합**(설계 최종판 harkroom://message/2974cf31-a1ec-4d62-8600-86c05c3a9fe2 의 X5 줄,
-- 나눔 harkroom://message/2c37f12f-a8be-4171-b9e8-72fa38301450). 지금은 에이전트마다 하네스가 하나(`agent_config.harness`)다.
-- 이 판은 표·옮기기·설정 읽기/쓰기만 한다 — **고르기·잡기·러너는 아직 이 표를 읽지 않는다**(X5b·X5c). 동작은 그대로다.
--
-- 1) `agent_harness(agent_id, harness, position)` — 자리 1 이 첫 하네스, 2·3 … 이 더 돌릴 수 있는 하네스.
--    - 자리 1 은 언제나 `agent_config.harness` 다. 그 칸을 바꾸는 길은 지금처럼 에이전트 PATCH 하나뿐이다
--      (정의 변경 감사·grant 정지가 거기 있다). 새 설정 쓰기(`PUT /accounts/agents/{id}/harnesses`)는 자리 2 부터만 고친다.
--    - 트리거가 `agent_config` 의 넣기·harness 바꾸기마다 자리 1 을 맞춘다 — 이 칸을 모르는 옛 판·옛 길(에이전트 만들기·PATCH)도
--      표가 어긋나지 않는다. 새 첫 하네스가 자리 2 이후에 있었으면 그 줄을 자리 1 로 올린다(같은 하네스가 두 자리에 서지 않는다).
--    - 함수는 SECURITY DEFINER(search_path 고정) — 쓰기 역할에 이 표 GRANT 가 아직 없어도 **에이전트 만들기·PATCH 가 깨지지 않는다**.
--    - 하네스 이름 검증은 애플리케이션이 한다(004 의 harness 와 같은 까닭). 칸 길이만 막는다.
-- 2) 옮기기: 지금 있는 에이전트마다 `agent_config.harness` 를 자리 1 줄로 넣는다. 다시 돌려도 같다(이미 있으면 그대로).
--
-- 쓰기 역할 GRANT(없으면 새 설정 읽기/쓰기 줄만 서지 않는다 — 나머지는 그대로):
--   grant select, insert, delete on agent_harness to <쓰기 역할>;

create table if not exists agent_harness (
  agent_id   uuid not null references account(id) on delete cascade,
  harness    text not null check (char_length(harness) between 1 and 32),
  position   integer not null check (position between 1 and 16),
  created_at timestamptz not null default now(),
  primary key (agent_id, harness),
  unique (agent_id, position)
);

create or replace function agent_harness_primary_sync() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if tg_op = 'UPDATE' and new.harness is not distinct from old.harness then
    return null;
  end if;
  delete from agent_harness
   where agent_id = new.account_id and (position = 1 or harness = new.harness);
  insert into agent_harness (agent_id, harness, position) values (new.account_id, new.harness, 1);
  return null;
end $$;
revoke execute on function agent_harness_primary_sync() from public;

drop trigger if exists agent_harness_primary_sync on agent_config;
create trigger agent_harness_primary_sync after insert or update of harness on agent_config
  for each row execute function agent_harness_primary_sync();

insert into agent_harness (agent_id, harness, position)
select c.account_id, c.harness, 1
  from agent_config c
 where not exists (select 1 from agent_harness h where h.agent_id = c.account_id and h.position = 1)
   and not exists (select 1 from agent_harness h where h.agent_id = c.account_id and h.harness = c.harness)
on conflict do nothing;
