-- push 기록(299)에 GitHub 이 말한 올린 시각을 더하고, 브랜치로 찾는 색인을 둔다.
--
-- - `remote_at`: 오퍼레이터가 GitHub 의 브랜치 활동에서 읽은, 그 head 가 그 브랜치에 올라간 시각. 못 읽었거나 옛 오퍼레이터면 비운다.
-- - `work_push_once` 에 그 칸을 넣는다: 시각 없이 적힌 보고 뒤에 시각이 실린 보고가 오면 한 줄 더 적는다(고쳐 쓰지 않는다).
--   이름을 그대로 두어 옛 서버의 `on conflict on constraint work_push_once` 도 돈다.
--
-- 롤링 배포: 옛 서버는 새 칸을 모른 채 그대로 적는다(비운다).
-- 잠금: 이 표만 짧게(ACCESS EXCLUSIVE). push 마다 한 줄인 작은 표라 색인 둘을 그 자리에서 짓는다.
-- GRANT: 없음(표 단위 select, insert 가 이미 있다).
-- 되돌리기: alter table work_push drop constraint work_push_once; 시각만 다른 겹친 줄을 지운 뒤
--   alter table work_push add constraint work_push_once unique (lease_id, scope, branch, head_sha), drop column remote_at;
--   drop index work_push_branch_idx;
alter table work_push add column if not exists remote_at timestamptz;
alter table work_push drop constraint if exists work_push_once;
alter table work_push add constraint work_push_once
  unique nulls not distinct (lease_id, scope, branch, head_sha, remote_at);
create index if not exists work_push_branch_idx on work_push (scope, branch);
