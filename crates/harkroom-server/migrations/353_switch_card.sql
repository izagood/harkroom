-- 사람 카드로 스위치를 바꾸는 길(`core/switch_card.rs`) — 장치 env `HARKROOM_SWITCH_CARD`(기본 꺼짐)가 켜졌을 때만 쓴다.
--
-- - `permission_request.kind` 에 `switch` 를 더한다. 값만 넓힌다.
-- - `switch_canary` — 예행 줄: 그 계정이 한 일에만 만료까지 그 값을 준다. 시험 범위 줄(`switch_value` 의 `account:`)과 다른 표라
--   시험 장치의 청소가 닿지 않는다. 만료된 줄은 읽을 때 없는 줄이다. 계정이 지워지면 함께 지워진다.
-- - `switch_request` — 요청 줄과 1:1. 카드에 적힌 그대로의 변경이다. 적용할 때는 이 줄만 쓴다.
--   - `op`: 바꿀 것(스위치·값·예행 계정·끝나는 시각). `before_digest`: 세울 때 본 관련 스위치 전부의 해시.
--   - `card_digest`: 세운 카드 글의 해시. `detail`: 기록에 남길 앞뒤 값.
--
-- 롤링 배포: 옛 서버는 새 표를 읽지 않는다. 새 종류의 줄은 장치를 켜야 생긴다. 잠금: 제약을 바꾸는 짧은 잠금.
-- GRANT(쓰기 역할): `select, insert, update, delete on switch_canary` · `select, insert on switch_request` ·
--   `select, insert, update, delete on switch_value` · `select on switch_trial`. 읽기 역할: `select on switch_canary`.
--   없으면 장치가 「준비 안 됨」으로 남고 스위치 읽기는 전과 같다.
-- 되돌리기: `switch` 줄을 지운 뒤 drop table switch_canary, switch_request; 제약을 328 의 것으로 되돌린다.
alter table permission_request drop constraint permission_request_kind_check;
alter table permission_request add constraint permission_request_kind_check
  check (kind in ('tool', 'merge', 'command', 'scope', 'secret', 'api', 'setting', 'switch'));

create table switch_request (
  request_id       uuid primary key references permission_request(id) on delete cascade,
  agent_id         uuid not null references account(id) on delete cascade,
  owner_id         uuid not null references account(id) on delete cascade,
  cause_message_id uuid,
  principal_id     uuid references account(id) on delete set null,
  op               jsonb not null check (jsonb_typeof(op) = 'object'),
  before_digest    text not null,
  card_digest      text not null,
  detail           jsonb not null,
  created_at       timestamptz not null default now()
);
create index switch_request_agent_idx on switch_request (agent_id, created_at desc);
create index switch_request_owner_idx on switch_request (owner_id);
create index switch_request_principal_idx on switch_request (principal_id) where principal_id is not null;

create table switch_canary (
  key        text not null check (key ~ '^HARKROOM_[A-Z0-9_]{1,80}$'),
  account_id uuid not null references account(id) on delete cascade,
  value      text not null check (length(value) between 1 and 64),
  expires_at timestamptz not null,
  request_id uuid references permission_request(id) on delete set null,
  created_at timestamptz not null default now(),
  primary key (key, account_id)
);
create index switch_canary_account_idx on switch_canary (account_id);
create index switch_canary_request_idx on switch_canary (request_id) where request_id is not null;
create trigger switch_canary_notify
  after insert or update or delete on switch_canary
  for each row execute function switch_value_notify();
