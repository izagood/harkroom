-- 권한용 일 장부(`core/wake_origin.rs`) — `auth_work_id` 칸(280)이 가리키는 행. **적기만** 한다: 이 표를 읽어 권한을 판정하는 곳은 없다.
--
-- 작업 판(`work`)과 따로 둔다. 거기의 부모·일은 「가장 새 열린 일」을 고른 근삿값이 섞여 있고, 행을 더하면 목적 루프·턴 끝 판정이 달라진다.
-- 280 의 머리글은 이 칸이 `work.id` 를 가리킨다고 적었지만, 값이 들어간 적이 없어 옮길 것도 없다.
--
-- - `auth_work`: 뿌리 일은 사람이 세션으로 쓴 글이 에이전트 하나를 깨울 때마다 하나 선다(깨움과 같은 트랜잭션).
--   `parent_id` 가 비면 뿌리이고 `root_id = id` 다. 하위 일은 이 판에서 만들지 않는다.
--   - `requester_account_id`: 뿌리를 시킨 사람. 하위 일이면 뿌리의 값과 같다.
--   - `assignee_owner_id`: **만들 때** 담당 에이전트의 소유자. 비면 「모름」이다 — 읽는 쪽은 닫는다.
-- - `auth_work_card`: 에이전트가 카드를 세운 턴의 일. 답한 사람이 그 뿌리를 시킨 사람일 때만 답으로 깬 턴이 이 일을 잇는다.
--   행이 없으면 「모름」이다(이 판 앞에 세운 카드 포함).
-- - FK 는 없다(280 과 같은 까닭): 글·계정이 지워져도 감사에 id 가 남고, 깨움 넣기가 FK 로 실패하지 않는다.
--   읽는 쪽은 가리키는 행이 없으면 닫는다. 글 본문은 담지 않는다.
--
-- 롤링 배포: 새 표 둘뿐이라 옛 서버는 모른 채 그대로 돈다. **280 을 모르는 서버와 이 판의 서버를 함께 돌리지 않는다** — 옛 서버가 깨움의
--   사유만 바꾸면 앞 일이 남는다. 280 이 든 릴리스를 먼저 올린 뒤 이 판을 올린다.
-- 잠금: 없음(새 표).
-- GRANT(쓰기 역할): `select, insert on auth_work`, `select, insert on auth_work_card`. 없으면 출처만 적고 일은 비운다.
-- 되돌리기: drop table auth_work_card; drop table auth_work; (남은 `auth_work_id` 값은 가리키는 행이 없어 「모름」이다)
create table auth_work (
  id                   uuid primary key default gen_random_uuid(),
  root_id              uuid not null,
  parent_id            uuid,
  requester_account_id uuid not null,
  source_message_id    uuid not null,
  channel_id           uuid not null,
  thread_root_id       uuid not null,
  assignee_account_id  uuid not null,
  assignee_owner_id    uuid,
  created_at           timestamptz not null default now(),
  constraint auth_work_root_shape check ((parent_id is null) = (root_id = id)),
  constraint auth_work_not_own_parent check (parent_id is null or parent_id <> id)
);
-- 한 글이 한 에이전트에게 세우는 뿌리는 하나다.
create unique index auth_work_root_source_idx on auth_work (source_message_id, assignee_account_id) where parent_id is null;

create table auth_work_card (
  message_id   uuid primary key,
  auth_work_id uuid not null,
  created_at   timestamptz not null default now()
);
