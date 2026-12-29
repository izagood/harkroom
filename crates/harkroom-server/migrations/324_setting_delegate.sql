-- 사람이 지정한 에이전트가 하크룸 설정을 바꾸는 기능의 바탕(`core/setting_delegate.rs`·`core/setting_change.rs`) — 스위치
-- `HARKROOM_SETTING_CHANGE`(기본 꺼짐). 이 판에는 바꾸는 도구가 없다: 지정, 판정, 기록의 자리만 만든다.
--
-- - `setting_delegate`: 설정을 바꿔도 되는 에이전트. 한 에이전트에 살아 있는 줄(`revoked_at` 빈 것)은 하나다. 에이전트 수에는 제한이 없다.
--   - `granted_by`: 지정한 사람. 판정은 이 사람이 **지금도** 그 에이전트의 소유자이고 살아 있을 때만 이 줄을 쓴다. 바꿀 수 있는 것도 이
--     사람이 지금 할 수 있는 일까지다. 그래서 대상 범위 칸을 따로 두지 않는다.
--   - `account_grant` 에 섞지 않는다 — 다른 권한을 주는 길로 이 줄이 생기지 않게.
-- - `setting_change`: 적용한 변경 한 건. 설정을 바꾸는 트랜잭션에서 함께 넣는다. 고치거나 지우지 않는다.
--   - `fields`: 칸 이름 → `{"before": …, "after": …}`. 되돌릴 때 칸마다 지금 값과 견준다. 비밀로 보이는 값이 든 칸은 값 없이
--     `{"withheld": true}` 만 남고, 그 칸은 되돌릴 수 없다.
--   - `how`: `direct` 바로 적용 · `approved` 카드로 승인(`decided_by` 가 승인한 사람) · `reverted` 사람이 되돌림(`reverts` 가 되돌린 줄).
--   - `batch_id`: 한 번의 부름으로 함께 바꾼 줄들의 묶음. 하나만 바꿔도 있다. 스레드 줄은 묶음마다 하나다.
--   - `target_id` 는 에이전트·자동화의 id 나 스킬의 slug 다. FK 는 없다: 대상이 지워져도 기록은 남는다.
--
-- 롤링 배포: 새 표 둘이라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant select, insert, update (revoked_at, revoked_by) on setting_delegate to <쓰기 역할>;
--   grant select, insert on setting_change to <쓰기 역할>;
--   없으면 지정하는 길이 붙지 않고 모든 변경이 거절된다. 나머지는 그대로 돈다.
-- 되돌리기: drop table setting_change; drop table setting_delegate;
create table setting_delegate (
  id         uuid primary key default gen_random_uuid(),
  agent_id   uuid not null references account(id) on delete cascade,
  granted_by uuid not null references account(id) on delete cascade,
  granted_at timestamptz not null default now(),
  revoked_at timestamptz,
  revoked_by uuid,
  check ((revoked_at is null) = (revoked_by is null))
);
create unique index setting_delegate_live on setting_delegate (agent_id) where revoked_at is null;
create index setting_delegate_granted_by_idx on setting_delegate (granted_by);

create table setting_change (
  id               uuid primary key default gen_random_uuid(),
  batch_id         uuid not null,
  created_at       timestamptz not null default now(),
  how              text not null check (how in ('direct', 'approved', 'reverted')),
  agent_id         uuid,
  delegate_id      uuid,
  granted_by       uuid,
  decided_by       uuid,
  reverts          uuid references setting_change(id),
  action           text not null,
  target_kind      text not null check (target_kind in ('agent', 'automation', 'skill')),
  target_id        text not null,
  fields           jsonb not null check (jsonb_typeof(fields) = 'object' and fields <> '{}'::jsonb),
  channel_id       uuid,
  thread_root_id   uuid,
  cause_message_id uuid,
  check (how = 'reverted' or (agent_id is not null and delegate_id is not null and granted_by is not null)),
  check ((how = 'direct') = (decided_by is null)),
  check ((how = 'reverted') = (reverts is not null))
);
create index setting_change_recent_idx on setting_change (created_at desc, id);
create index setting_change_target_idx on setting_change (target_kind, target_id, created_at desc);
create index setting_change_batch_idx on setting_change (batch_id);
create index setting_change_reverts_idx on setting_change (reverts) where reverts is not null;
