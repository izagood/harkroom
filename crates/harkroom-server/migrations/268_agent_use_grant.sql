-- 사용 허용 표 — 소유자가 「누가 이 에이전트에게 어느 단계까지 일을 시킬 수 있나」를 적는 자리(스키마만).
--
-- 이 판은 표와 칸만 더한다. **읽거나 쓰는 서버 코드가 없다** — 지금 판정은 옛 자리(`agent_config.invoke_scope`·`agent_invoker`·
-- `agent_team.invoke_scope`·`agent_team_invoker`·`agent_owner_delegate`)를 그대로 읽는다. 새 표는 뒤 판의 이관 함수가 채우고,
-- 판정이 이 표로 옮겨 가는 것은 그 뒤 판이다. 옛 서버는 이 표와 칸을 모르므로 동작이 같다.
--
-- ## agent_use_grant — 허용 한 줄
-- - `subject_kind` · `subject_id`: 누구에게 주나.
--     `person`          사람 계정 하나(`account.id`)
--     `group`           사람 묶음(`handle_group.id`) — 나중에 묶음에 든 사람도 받는다. 에이전트 팀(`agent_team`)은 대상이 아니다
--     `channel_members` 부름이 일어난 채널의 멤버(`subject_id` 없음)
--     `anyone`          누구나(`subject_id` 없음)
--   `subject_id` 는 가리키는 표가 종류마다 달라 FK 를 걸지 않는다. 가리키던 것이 지워지면 그 줄은 아무에게도 맞지 않는다.
-- - `channel_id`: **부름이 일어난 채널이 여기일 때만 맞는 줄**이다. 비면 어느 채널에서나. 대상 종류와 무관하게 같은 뜻이다.
-- - `stage`: 1(조사) · 2(작업) · 3. 넓은 대상(`channel_members`·`anyone`)은 1 이고 켠 항목이 없어야 한다(아래 check).
-- - 켠 항목 — `secret_ids`(`secret.id`) · `api_connector_ids`(`api_connector.id`) · `mcp_servers`(`mcp_server.name`) · `memory`.
--   배열에는 FK 가 없다. 읽는 쪽 규칙: **쓸 수 있는 것 = 이 배열 ∩ 그 에이전트가 지금 가진 것.** 없는 id·이름은 그냥 안 맞는다.
--   「전부」를 뜻하는 값은 없다. `memory` 는 기억을 그 일에 싣는다는 뜻까지다.
-- - 거두기는 지우지 않고 `revoked_at`·`revoked_by` 를 찍는다. 다시 주면 새 줄이다. 단계·항목 고치기는 그 줄을 고치고 `updated_at`.
--   살아 있는 줄은 (에이전트, 대상, 채널)마다 하나다 — null 도 같은 값으로 친다. 만료된 줄은 여전히 살아 있는 줄이라
--   같은 자리에 다시 줄 때는 그 줄을 고쳐 쓴다.
--
-- ## invoke_scope_original — 옛 범위 기록
-- 이관이 옛 자리를 바꾸기 전의 값을 대상(에이전트·에이전트 팀)마다 한 줄로 남긴다. `original` 은 이관이 건드리는 칸 전부를 담은
-- 객체다. 이관은 `on conflict do nothing` 으로 적는다 — 두 번 불러도 첫 기록이 남아야 되돌릴 수 있다. FK 는 없다(기록이다).
--
-- ## secret_turn_lease 의 칸 셋
-- 그 임대가 허용 줄로 열렸을 때 발급 시점의 단계·항목·이긴 줄을 찍는다. `use_items` 는 열쇠 넷이 늘 다 있는 객체다:
-- `{"secrets":[…],"apis":[…],"memory":bool,"mcp":[…]}`(배열은 정렬). **셋 다 null 은 「안 찍힘」일 뿐이다** — 누가 시킨 일인지의
-- 근거로 읽지 않는다. `use_grant_id` 는 값만 두고 FK 를 걸지 않는다.
-- check 둘은 `not valid` 로 더한다(표를 훑지 않는다 — 새 줄·고친 줄에는 그대로 걸린다).
--
-- GRANT: 이 판은 필요 없다(쓰는 코드가 없다). 읽고 쓰는 판이 자기 권한을 적는다.
-- 되돌리기: drop table agent_use_grant; drop table invoke_scope_original;
--   alter table secret_turn_lease drop column use_stage, drop column use_items, drop column use_grant_id;
create table agent_use_grant (
  id uuid primary key default gen_random_uuid(),
  agent_id uuid not null references account(id) on delete cascade,
  subject_kind text not null
    check (subject_kind in ('person', 'group', 'channel_members', 'anyone')),
  subject_id uuid,
  channel_id uuid references channel(id) on delete cascade,
  stage smallint not null check (stage between 1 and 3),
  secret_ids uuid[] not null default '{}',
  api_connector_ids uuid[] not null default '{}',
  memory boolean not null default false,
  mcp_servers text[] not null default '{}',
  expires_at timestamptz,
  granted_by uuid references account(id) on delete set null,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  revoked_at timestamptz,
  revoked_by uuid references account(id) on delete set null,
  -- 대상 id 는 사람·묶음 줄에만 있다.
  constraint agent_use_grant_subject_shape
    check ((subject_id is null) = (subject_kind in ('channel_members', 'anyone'))),
  -- 넓은 대상은 1단계·항목 없음.
  constraint agent_use_grant_wide_is_bare check (
    subject_kind not in ('channel_members', 'anyone')
    or (stage = 1 and cardinality(secret_ids) = 0 and cardinality(api_connector_ids) = 0
        and cardinality(mcp_servers) = 0 and not memory)
  ),
  -- 배열은 한 줄짜리이고 빈 칸(null 원소)이 없다.
  constraint agent_use_grant_arrays_flat check (
    (cardinality(secret_ids) = 0 or array_ndims(secret_ids) = 1)
    and (cardinality(api_connector_ids) = 0 or array_ndims(api_connector_ids) = 1)
    and (cardinality(mcp_servers) = 0 or array_ndims(mcp_servers) = 1)
    and array_position(secret_ids, null) is null
    and array_position(api_connector_ids, null) is null
    and array_position(mcp_servers, null) is null
  ),
  constraint agent_use_grant_revoke_shape check (revoked_by is null or revoked_at is not null)
);
create unique index agent_use_grant_live_uniq
  on agent_use_grant (agent_id, subject_kind, subject_id, channel_id) nulls not distinct
  where revoked_at is null;
create index agent_use_grant_subject on agent_use_grant (subject_id)
  where subject_id is not null and revoked_at is null;
create index agent_use_grant_channel on agent_use_grant (channel_id) where channel_id is not null;
create index agent_use_grant_granted_by on agent_use_grant (granted_by) where granted_by is not null;
create index agent_use_grant_revoked_by on agent_use_grant (revoked_by) where revoked_by is not null;

create table invoke_scope_original (
  target_kind text not null check (target_kind in ('agent', 'team')),
  target_id uuid not null,
  original jsonb not null check (jsonb_typeof(original) = 'object'),
  recorded_at timestamptz not null default now(),
  restored_at timestamptz,
  primary key (target_kind, target_id)
);

alter table secret_turn_lease add column if not exists use_stage smallint;
alter table secret_turn_lease add column if not exists use_items jsonb;
alter table secret_turn_lease add column if not exists use_grant_id uuid;
alter table secret_turn_lease add constraint secret_turn_lease_use_stage_range
  check (use_stage between 1 and 3) not valid;
alter table secret_turn_lease add constraint secret_turn_lease_use_envelope_shape
  check ((use_stage is null) = (use_items is null) and (use_grant_id is null or use_stage is not null)) not valid;
