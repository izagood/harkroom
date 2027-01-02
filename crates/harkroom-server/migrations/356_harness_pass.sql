-- 하네스 통과 기록(`core/harness_pass.rs`) — 어느 하네스의 어느 판이 어느 OS 에서 무엇을 통과했나.
--
-- - `harness_pass`: 한 줄이 (하네스, OS, 항목, 연결 판) 하나다. 끝나지 않은 줄은 그 넷마다 하나뿐이다.
--   - `min_version`: 이 판부터 통과(없으면 `tested` 의 판만). `blocked`: 먼저 보는 막은 판.
--   - `adapter`: 하크룸이 그 하네스를 잇는 코드의 판. `test_message_id`·`review_message_id`: 시험 결과와 검토 글.
--   - `test_sha256`·`review_sha256`: 카드를 세울 때의 두 글 본문.
--   - 거두거나 바꾸면 지우지 않고 `ended_at`·`end_reason` 을 적는다.
-- - `harness_pass_request`: 요청 줄과 1:1. 카드에 적힌 그대로의 기록이다. 적을 때는 이 줄만 쓴다.
-- - `permission_request.kind` 에 `harness` 를 더한다. 값만 넓힌다.
--
-- 롤링 배포: 옛 서버는 새 표를 읽지 않는다. 새 종류의 줄은 장치 env `HARKROOM_HARNESS_PASS`(기본 꺼짐)를 켜야 생긴다.
-- GRANT(쓰기 역할): `select, insert, update on harness_pass` · `select, insert on harness_pass_request`.
--   없으면 카드와 거두기가 거절되고 나머지는 전과 같다.
-- 되돌리기: `harness` 줄을 지운 뒤 drop table harness_pass, harness_pass_request; 제약을 353 의 것으로 되돌린다.
alter table permission_request drop constraint permission_request_kind_check;
alter table permission_request add constraint permission_request_kind_check
  check (kind in ('tool', 'merge', 'command', 'scope', 'secret', 'api', 'setting', 'switch', 'harness'));

create table harness_pass_request (
  request_id       uuid primary key references permission_request(id) on delete cascade,
  agent_id         uuid not null references account(id) on delete cascade,
  owner_id         uuid not null references account(id) on delete cascade,
  cause_message_id uuid,
  line             jsonb not null check (jsonb_typeof(line) = 'object'),
  before_digest    text not null,
  card_digest      text not null,
  created_at       timestamptz not null default now()
);
create index harness_pass_request_agent_idx on harness_pass_request (agent_id, created_at desc);
create index harness_pass_request_owner_idx on harness_pass_request (owner_id);

create table harness_pass (
  id                uuid primary key default gen_random_uuid(),
  harness           text not null check (harness ~ '^[a-z][a-z0-9-]{0,31}$'),
  os                text not null check (os in ('macos', 'linux')),
  item              text not null check (item in ('bridge', 'stage1', 'stage2')),
  adapter           integer not null check (adapter > 0),
  min_version       text,
  tested            text[] not null check (cardinality(tested) between 1 and 16),
  blocked           text[] not null default '{}' check (cardinality(blocked) <= 32),
  test_message_id   uuid not null,
  review_message_id uuid not null,
  test_sha256       text not null check (test_sha256 ~ '^[0-9a-f]{64}$'),
  review_sha256     text not null check (review_sha256 ~ '^[0-9a-f]{64}$'),
  request_id        uuid references permission_request(id) on delete set null,
  approved_by       uuid references account(id) on delete set null,
  created_at        timestamptz not null default now(),
  ended_at          timestamptz,
  ended_by          uuid references account(id) on delete set null,
  end_reason        text check (end_reason in ('revoked', 'replaced')),
  check ((ended_at is null) = (end_reason is null))
);
create unique index harness_pass_live_idx on harness_pass (harness, os, item, adapter) where ended_at is null;
create index harness_pass_created_idx on harness_pass (created_at desc);
create index harness_pass_request_idx on harness_pass (request_id) where request_id is not null;
create index harness_pass_approved_idx on harness_pass (approved_by) where approved_by is not null;
create index harness_pass_ended_idx on harness_pass (ended_by) where ended_by is not null;
