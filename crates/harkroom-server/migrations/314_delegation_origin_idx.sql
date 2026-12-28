-- migrate: no-transaction
--
-- 한 스레드에서 시작한 위임(`team_delegation.origin_root_id`, 307)을 찾는 색인. 진행 읽기(`core/thread_progress.rs`)가 스레드를 보는 동안
-- 되풀이해 묻는데, 이 칸에 색인이 없어 물을 때마다 위임 표를 처음부터 훑었다. 처음 스레드를 모르는 줄은 싣지 않는다.
--
-- 롤링 배포: 색인 하나라 옛 서버는 모른 채 그대로 돈다. 트랜잭션 밖에서 concurrently 로 만들어 위임 쓰기를 막지 않는다(261 과 같은 꼴).
-- 앞서 실패해 INVALID 로 남은 것이 있으면 먼저 걷는다. 새 GRANT 는 없다.
-- 되돌리기: drop index concurrently team_delegation_origin_root_idx;
drop index concurrently if exists team_delegation_origin_root_idx;
create index concurrently if not exists team_delegation_origin_root_idx
  on team_delegation (origin_root_id, created_at)
  where origin_root_id is not null;
