-- 위임이 건드릴 경로(`team_delegation.paths`) — `agent.call` 의 `paths` 인자를 정규화해 적는다(F1e-1).
--
-- 같은 스레드에서 경로가 겹치는 일의 순서를 볼 정본이다. 작업 행(`work.paths`, 177)은 커밋 뒤 따로 적히는 사본이라 늦거나
-- 빠질 수 있어 판정의 근거로 읽지 않는다. 이 마이그레이션은 칸만 더한다 — 경로를 안 적은 위임(있던 행 전부)은 빈 배열이고
-- 지금과 같다. 색인은 두지 않는다(읽는 쪽은 스레드로 좁힌 열린 위임 몇 줄만 본다).
--
-- 권한: 쓰기 역할은 `team_delegation` INSERT(이미 있음)로 적고, 읽는 쪽은 표 단위 SELECT 로 읽는다 — 더할 GRANT 없음.
-- 되돌리기: alter table team_delegation drop column paths;
alter table team_delegation add column if not exists paths text[] not null default '{}';
