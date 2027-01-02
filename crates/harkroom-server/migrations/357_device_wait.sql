-- 357 — 고른 기기가 꺼져 있는 부름을 기다리게 둔다(`core/device_wait.rs`, 스위치 `HARKROOM_DEVICE_PICK`, 기본 꺼짐).
--
-- - `device_wait`: 기다리는 부름 하나에 한 줄. 예약(`agent_wake`)과 다른 표라 시각·사람의 답글·완료 보고가 건드리지 않는다.
--   - `call_id` 처음 부른 글, `line_id` 대기 줄(깨움은 이 글로 선다), `auth_work_id` 불린 에이전트가 맡은 일, `root_work_id` 그 뿌리,
--     `requester_id` 시킨 사람, `delegation_id` 이 부름이 건 위임.
--   - `ask_at` 사람에게 물을 때. `asked` 면 답을 받을 때까지 시작하지 않는다. `card_id` 는 지금 열린 물음이다.
--   - 끝: `fired_at`(깨웠다) 또는 `ended_at`·`ended_how`(시작하지 않기로 했다).
-- - `wake.origin` 에 `device_wait` 를 더한다. 값만 넓힌다.
--
-- 롤링 배포: 옛 서버는 새 표를 읽지 않고 새 출처를 쓰지 않는다. 채우기는 없다. 잠금: 제약을 바꾸는 짧은 잠금(`not valid`).
-- 쓰기 역할 GRANT: `select, insert, update on device_wait`. 없으면 기다림 없이 전처럼 거절하고 기동 로그에 적힌다.
-- 되돌리기: `device_wait` 출처의 깨움을 지운 뒤 drop table device_wait; 제약을 280 의 목록으로 되돌린다.
create table if not exists device_wait (
  id             uuid primary key default gen_random_uuid(),
  agent_id       uuid not null references account(id) on delete cascade,
  channel_id     uuid not null references channel(id) on delete cascade,
  thread_root_id uuid not null,
  call_id        uuid not null references message(id) on delete cascade,
  line_id        uuid not null references message(id) on delete cascade,
  auth_work_id   uuid,
  root_work_id   uuid,
  requester_id   uuid,
  delegation_id  uuid,
  created_at     timestamptz not null default now(),
  ask_at         timestamptz not null default now() + interval '7 days',
  asked          boolean not null default false,
  card_id        uuid references message(id) on delete set null,
  fired_at       timestamptz,
  ended_at       timestamptz,
  ended_how      text,
  unique (agent_id, call_id),
  unique (line_id)
);
create index if not exists device_wait_open on device_wait (agent_id, thread_root_id) where fired_at is null and ended_at is null;
create index if not exists device_wait_card on device_wait (card_id) where card_id is not null;
create index if not exists device_wait_fired on device_wait (fired_at) where fired_at is not null and ended_at is null;

alter table wake drop constraint wake_origin_known;
alter table wake add constraint wake_origin_known check (origin in (
    'unrecorded',
    'human_post', 'human_reply', 'message_edit', 'ask_answered', 'ask_closed', 'ask_step', 'ui_action',
    'agent_call', 'system_line', 'automation', 'plan_auto', 'plan_start', 'scheduled_post',
    'delegation', 'delegation_done', 'delegation_update',
    'scheduled', 'quota_wait', 'objective_loop', 'switch_trial',
    'pr_watch', 'pr_watch_lead', 'device_wait'
  )) not valid;
