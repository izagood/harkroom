-- 위임 사슬(`core/wake_origin.rs`) — 하위 일을 낳은 위임을 `auth_work`(281)에 적는다. **적기만** 한다: 읽어 권한을 판정하는 곳은 없다.
--
-- - 하위 일은 `agent.call` 의 의무가 담당 하나에게 설 때마다 하나 선다(위임 글·깨움과 같은 트랜잭션).
--   - `parent_id`: 위임을 건 **턴의 임대에 적힌 일**. 하나로 정해지지 않거나 그 일의 담당이 넘긴 에이전트가 아니면 하위 일을 세우지 않는다.
--   - `root_id`·`requester_account_id`: 뿌리의 값. `assignee_owner_id`: 만들 때 담당의 소유자.
--   - `channel_id`·`thread_root_id`: 위임 글이 선 곳 — 부모의 것을 베끼지 않는다(다른 채널로 넘긴 일).
-- - `delegation_id`: 그 위임(`team_delegation.id`). 담당의 보고로 위임자가 깰 때 이 줄의 `parent_id` 로 돌아간다. 뿌리 일은 비어 있다.
--   FK 는 없다(280·281 과 같은 까닭).
--
-- 롤링 배포: 281 의 서버는 뿌리 일만 넣고 이 칸을 모른다 — 빈 값이라 아래 check 를 지난다.
-- 잠금: 빈 칸 하나와 check 하나, 부분 인덱스 하나. 281 이 갓 만든 표라 훑을 행이 적다.
-- GRANT: 새 표가 없다. 281 의 `select, insert on auth_work` 가 이 칸도 덮는다.
-- 되돌리기: 하위 일 줄이 남아도 281 의 서버는 그대로 돈다. alter table auth_work drop column delegation_id;
alter table auth_work
  add column delegation_id uuid,
  add constraint auth_work_child_has_delegation check ((parent_id is null) = (delegation_id is null));
-- 한 위임이 한 담당에게 세우는 하위 일은 하나다.
create unique index auth_work_delegation_idx on auth_work (delegation_id, assignee_account_id) where delegation_id is not null;
