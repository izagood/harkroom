-- 승인을 기다리는 설정 변경(`core/setting_card.rs`) — 스위치 `HARKROOM_SETTING_CHANGE`(기본 꺼짐)가 켜졌을 때만 쓴다.
--
-- - `permission_request.kind` 에 `setting` 을 더한다. 값만 넓힌다.
-- - `setting_request` — 요청 줄과 1:1. 한 카드가 한 번의 부름(`changes` 전부)이다.
--   - `delegate_id`·`granted_by`: 카드를 세울 때 쓴 지정과 지정한 사람. 그 지정을 거두면 카드도 닫힌다. 승인은 이 사람만 한다.
--   - `changes`: 도구가 받은 변경 그대로. 새 값에 저장된 비밀이 보이면 카드를 세우지 않으므로 여기에도 들지 않는다.
--   - `digest`: 바꾸기 전 값·바꿀 값·카드로 간 까닭의 해시. 승인할 때 다시 계산해 다르면 적용하지 않는다.
--   - `detail`: 카드에 보일 것 — 변경 기록과 같은 판정으로 가린 값만.
--
-- 롤링 배포: 옛 서버는 새 표를 모르고, 새 종류의 줄은 스위치를 켜야 생긴다. 잠금: 제약을 바꾸는 짧은 잠금.
-- GRANT(쓰기 역할): grant select, insert on setting_request to <쓰기 역할>;
--   없으면 카드를 세우지 않고 승인이 필요한 변경은 전처럼 거절된다.
-- 되돌리기: `setting` 줄을 지운 뒤 drop table setting_request; 제약을 279 의 것으로 되돌린다.
alter table permission_request drop constraint permission_request_kind_check;
alter table permission_request add constraint permission_request_kind_check
  check (kind in ('tool', 'merge', 'command', 'scope', 'secret', 'api', 'setting'));

create table setting_request (
  request_id       uuid primary key references permission_request(id) on delete cascade,
  agent_id         uuid not null references account(id) on delete cascade,
  delegate_id      uuid not null references setting_delegate(id) on delete cascade,
  granted_by       uuid not null references account(id) on delete cascade,
  channel_id       uuid not null,
  thread_root_id   uuid not null,
  cause_message_id uuid not null,
  changes          jsonb not null check (jsonb_typeof(changes) = 'array'),
  digest           text not null,
  detail           jsonb not null,
  created_at       timestamptz not null default now()
);
create index setting_request_delegate_idx on setting_request (delegate_id);
create index setting_request_agent_idx on setting_request (agent_id, digest);
create index setting_request_granted_by_idx on setting_request (granted_by);
