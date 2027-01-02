-- 355 — 턴이 돌 기기 고르기(`HARKROOM_DEVICE_PICK`, 기본 꺼짐). 두 표를 더한다.
--
-- - `agent_device_pref`: 에이전트의 주인이 정해 둔 기기. `thread_root_id` 가 비면 에이전트의 기본 기기, 있으면 그 스레드의 기기다.
--   `only_here` 는 「여기서만」 이다 — 목록 길이로 미루어 짐작하지 않는 별도 칸이고, 기기는 늘 하나다.
--   `set_by` 가 지금 주인이 아니면 그 줄은 쓰지 않는다(주인이 바뀌면 앞 주인의 설정은 따르지 않는다).
-- - `turn_device_pick`: 부름 하나(에이전트, 부른 글)가 갈 기기의 차례 있는 목록. 앞에서부터 켜져 있는 첫 기기로 간다.
--   `hold_lease_id` 는 기기를 옮기는 예약이 기다리는 임대다 — 그 임대가 정상으로 끝나야 예약이 울린다.
--
-- 기기 id 는 `coalesce(operator.first_operator_id, operator.id)`(339) — 다시 등록한 기기도 같은 기기다.
--
-- 롤링 배포: 새 표 둘뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다.
-- 쓰기 역할 GRANT: 두 표에 select, insert, update, delete. 없으면 스위치를 켜도 돌지 않고 기동 로그에 적힌다.
-- 되돌리기: drop table turn_device_pick; drop table agent_device_pref;
create table if not exists agent_device_pref (
  agent_id       uuid not null references account(id) on delete cascade,
  thread_root_id uuid references message(id) on delete cascade,
  device_id      uuid not null,
  only_here      boolean not null default false,
  set_by         uuid not null references account(id) on delete cascade,
  updated_at     timestamptz not null default now()
);
create unique index if not exists agent_device_pref_agent on agent_device_pref (agent_id) where thread_root_id is null;
create unique index if not exists agent_device_pref_thread on agent_device_pref (agent_id, thread_root_id) where thread_root_id is not null;

create table if not exists turn_device_pick (
  agent_id      uuid not null references account(id) on delete cascade,
  message_id    uuid not null references message(id) on delete cascade,
  devices       uuid[] not null check (cardinality(devices) between 1 and 16),
  owner_id      uuid not null references account(id) on delete cascade,
  picked_by     uuid not null references account(id) on delete cascade,
  hold_lease_id uuid,
  created_at    timestamptz not null default now(),
  primary key (agent_id, message_id)
);
create index if not exists turn_device_pick_hold on turn_device_pick (hold_lease_id) where hold_lease_id is not null;
