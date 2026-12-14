-- migrate: no-transaction
--
-- V9a C1 — 작업 나무 읽기의 비용 칸(`core/work.rs` 의 `COST_SQL`)은 한 스레드의 `turn.tokens` 측정 줄을 읽는다.
-- 지금 색인은 (kind, created_at) 뿐이라 그 물음이 `turn.tokens` 줄 전부를 훑는다. 스레드 꼬리표가 붙은 토큰 줄만 담는
-- 부분 색인을 더한다 — 다른 종류의 줄과 꼬리표 없는 줄은 들어가지 않아 쓰기 부담은 토큰 줄에만 붙는다.
-- 트랜잭션 밖에서 concurrently 로 만든다(246 과 같은 꼴). 앞서 실패해 INVALID 로 남은 것이 있으면 먼저 걷는다.
drop index concurrently if exists measure_event_turn_tokens_thread_idx;
create index concurrently if not exists measure_event_turn_tokens_thread_idx
  on measure_event (thread_root_id, created_at, id)
  where kind = 'turn.tokens' and thread_root_id is not null;
