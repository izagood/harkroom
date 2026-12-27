-- migrate: no-transaction
--
-- 스레드의 멈춤 카드(`meta.loopStall`). 계획 진행 루프가 60초마다 최근 계획 50장의 스레드에서 이 카드를 찾는데
-- (`loops::plan_dispose::STALL_CARDS_SQL`), 짚을 색인이 스레드 것뿐이라 그 스레드들의 **글을 전부** 읽고 `meta` 를 풀어
-- 걸렀다. 카드는 드물고 글은 쌓이기만 하므로 읽는 양이 끝없이 는다.
--
-- 술어는 그 문장의 `meta ? 'loopStall'` 과 글자까지 같아야 플래너가 이 색인을 고른다(`tests/plan_dispose.rs` 가 본다).
-- 답한·닫힌 카드도 싣는다 — 그 조건은 문장이 거른다.
--
-- 트랜잭션 밖 이유는 120 과 같다(만드는 동안 `message` 쓰기를 막지 않는다). 만들 때 `message` 를 두 번 훑는다.
drop index concurrently if exists message_loop_stall_idx;
create index concurrently if not exists message_loop_stall_idx on message (thread_root_id) where meta ? 'loopStall';
