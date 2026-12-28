-- push 와 시킨 일을 잇는 기록(`core/work_push.rs`) — 오퍼레이터의 push 래퍼가 브랜치를 올린 뒤 한 줄 적는다. **적기만** 한다.
--
-- - 묶는 열쇠는 `(requester_account_id, root_thread_id)` 다: 같은 사람이 같은 뿌리 스레드에서 시킨 일이면 뿌리 일(`root_work_id`)이
--   달라도 같은 묶음이다.
-- - 일을 모르는 턴(자동화 등)의 push 도 적고 `root_work_id`·`requester_account_id`·`root_thread_id` 를 함께 비운다. 셋은 같이 차거나 같이 빈다.
-- - 일·시킨 사람·스레드는 서버가 턴 임대에서 읽는다. 오퍼레이터가 보내는 것은 저장소·브랜치·head 뿐이다.
-- - FK 는 없다(281 과 같은 까닭). 커밋 메시지·명령·파일 이름은 담지 않는다.
--
-- 롤링 배포: 새 표 하나뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다.
-- 잠금: 없음(새 표).
-- GRANT(쓰기 역할): `select, insert on work_push`. 없으면 이 기록만 꺼지고 push 는 그대로 된다.
-- 되돌리기: drop table work_push;
create table work_push (
  id                   uuid primary key default gen_random_uuid(),
  lease_id             uuid not null,
  agent_account_id     uuid not null,
  work_id              uuid,
  root_work_id         uuid,
  requester_account_id uuid,
  root_thread_id       uuid,
  -- `repo:<owner>/<name>` 소문자 — 머지 판정의 범위와 같은 꼴.
  scope                text not null,
  branch               text not null,
  head_sha             text not null check (head_sha ~ '^[0-9a-f]{40}$'),
  pushed_at            timestamptz not null default now(),
  constraint work_push_whole check (num_nulls(work_id, root_work_id, requester_account_id, root_thread_id) in (0, 4)),
  constraint work_push_once unique (lease_id, scope, branch, head_sha)
);
create index work_push_head_idx on work_push (scope, head_sha);
