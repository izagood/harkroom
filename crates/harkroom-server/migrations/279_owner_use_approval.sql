-- 소유자 확인 — 소유자 아닌 사람이 시킨 턴이 소유자의 비밀을 읽거나 외부 API 를 부를 때 소유자에게 묻는 카드(`core/owner_ask.rs`).
--
-- - `permission_request.kind` 에 `secret`·`api` 를 더한다. 값만 넓힌다.
-- - `owner_use_approval` — 그 요청 하나의 범위와 승인. 요청 줄과 1:1 이다. `expires_at` 은 소유자가 허락한 때 찬다(그때부터 1시간).
--   `digest` 는 요청 전체(비밀 id, 또는 연결·메서드·주소 전체)의 해시이고, `detail` 에는 질의 값을 가린 것만 둔다.
--
-- GRANT(쓰기 역할): `select, insert on owner_use_approval`, `update (expires_at, used_at, used_lease_id) on owner_use_approval`.
-- 없으면 스위치 `HARKROOM_OWNER_ASK` 를 켰을 때 해당 요청이 오류로 닫힌다. 꺼져 있으면 쓰지 않는다.
alter table permission_request drop constraint permission_request_kind_check;
alter table permission_request add constraint permission_request_kind_check
  check (kind in ('tool', 'merge', 'command', 'scope', 'secret', 'api'));

create table if not exists owner_use_approval (
  request_id           uuid primary key references permission_request(id) on delete cascade,
  agent_id             uuid not null references account(id) on delete cascade,
  owner_account_id     uuid not null references account(id) on delete cascade,
  principal_account_id uuid not null references account(id) on delete cascade,
  thread_root_id       uuid not null,
  kind                 text not null check (kind in ('secret', 'api')),
  resource_id          uuid not null,
  digest               text not null,
  detail               jsonb not null default '{}',
  created_at           timestamptz not null default now(),
  expires_at           timestamptz,
  used_at              timestamptz,
  used_lease_id        uuid
);
create index if not exists owner_use_approval_lookup_idx
  on owner_use_approval (agent_id, principal_account_id, digest);
create index if not exists owner_use_approval_owner_idx on owner_use_approval (owner_account_id);
create index if not exists owner_use_approval_principal_idx on owner_use_approval (principal_account_id);
