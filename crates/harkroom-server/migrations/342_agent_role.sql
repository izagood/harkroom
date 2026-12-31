-- 에이전트의 역할(`core/agent_role.rs`) — 사람이 「이 범위의 일은 시키지 않아도 해도 된다」고 맡긴 것을 적는 표.
--
-- **이 판은 적기만 한다.** 권한 판정은 이 표를 읽지 않는다.
--
-- - 한 줄이 역할의 한 판(version)이다. 고치면 옛 줄을 닫고(`replaced`) 새 줄을 넣는다. 내용 칸은 고치지 않고, 옛 판은 남는다.
--   살아 있는 줄(`closed_at` 빈 것)은 에이전트마다 하나다.
-- - `granted_by`: 맡긴 사람 — 그때의 소유자. 그 사람이 게스트가 되거나 떠나거나 소유자가 아니게 되면 살아 있는 줄이어도 멈춘 역할로 읽는다.
-- - `kind`·`group_id`: 개인 비서(`personal`) 또는 팀 동료(`team`)와 그 팀인 사람 묶음(`handle_group`). 묶음에 FK 를 걸지 않는다: 묶음이
--   지워져도 기록은 남고, 그 역할은 멈춘 것으로 읽는다. 살아 있는 역할에 쓰인 묶음은 로그인한 사람만 고친다(`writes_groups.rs`).
-- - `duty`: 맡은 일(글). 사람과 에이전트가 읽는다 — 판정에 쓰지 않는다.
-- - 범위: `channel_ids` · `repos`(`owner/name`) · `connector_ids`(`api_connector.id`) · `starts`(스스로 시작해도 되는 때 — 예약·자동화). 빈 배열은 「없음」이다.
--   「전부」를 뜻하는 값은 없다. 배열에는 FK 가 없다 — 없어진 id 는 그냥 안 맞는다.
-- - `accept_from`: 역할로 스스로 시작한 에이전트가 넘긴 일을 누구에게서 받나. **null 은 「아직 고르지 않음」이고 아무에게서도 받지 않는다**
--   (직접 고른 `none` 과 같게 읽고, 화면만 둘을 가른다). 넘긴 일로 시작해도 되는지는 따로 적지 않는다 — 이 칸이 곧 그 답이다.
--   `team_members` 는 그 묶음의 사람이 역할을 맡긴 에이전트, `listed` 는 `accept_agent_ids` 만.
-- - `instructions_md5`: 맡길 때의 지시문. 그 뒤 바뀌었는지 화면에 알리는 데만 쓴다.
--
-- 롤링 배포: 새 표 하나라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant select, insert, update (closed_at, closed_by, close_reason) on agent_role to <쓰기 역할>;
--   없으면 역할을 읽고 적는 길이 붙지 않는다. 나머지는 그대로 돈다.
-- 되돌리기: drop table agent_role;
create table agent_role (
  id               uuid primary key default gen_random_uuid(),
  agent_id         uuid not null references account(id) on delete cascade,
  version          integer not null check (version > 0),
  granted_by       uuid references account(id) on delete set null,
  granted_at       timestamptz not null default now(),
  kind             text not null check (kind in ('personal', 'team')),
  group_id         uuid,
  duty             text not null check (duty <> ''),
  channel_ids      uuid[] not null default '{}',
  repos            text[] not null default '{}',
  connector_ids    uuid[] not null default '{}',
  starts           text[] not null default '{}' check (starts <@ array['schedule', 'automation']),
  accept_from      text check (accept_from in ('none', 'same_owner', 'team_members', 'listed')),
  accept_agent_ids uuid[] not null default '{}',
  instructions_md5 text,
  closed_at        timestamptz,
  closed_by        uuid references account(id) on delete set null,
  close_reason     text check (close_reason in ('replaced', 'revoked', 'owner_changed', 'agent_deleted')),
  unique (agent_id, version),
  check ((kind = 'team') = (group_id is not null)),
  check (kind = 'team' or accept_from is distinct from 'team_members'),
  check ((cardinality(accept_agent_ids) > 0) = (accept_from is not distinct from 'listed')),
  check ((closed_at is null) = (close_reason is null)),
  check (closed_by is null or closed_at is not null)
);
create unique index agent_role_live on agent_role (agent_id) where closed_at is null;
create index agent_role_group on agent_role (group_id) where group_id is not null and closed_at is null;
create index agent_role_granted_by on agent_role (granted_by) where granted_by is not null;
create index agent_role_closed_by on agent_role (closed_by) where closed_by is not null;
