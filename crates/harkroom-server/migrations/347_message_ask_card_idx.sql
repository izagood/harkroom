-- migrate: no-transaction
--
-- 한 스레드에서 한 에이전트가 세운 카드(`meta ? 'ask'`)만 담는 부분 색인. 옛 뿌리 작업을 훑는 문장(`core::turn_end_judge` 의
-- `SWEEP_SQL`)이 열린 뿌리마다 「열린 카드가 있나」를 보는데, 짚을 색인이 스레드 것뿐이라 그 스레드의 글을 전부 읽고 `meta` 를 풀어 걸렀다.
-- 같은 조각(`open_ask!`)을 쓰는 턴 끝 판정도 이 색인을 쓴다.
--
-- 술어는 그 조각의 `deleted_at is null` · `meta ? 'ask'` 와 글자까지 같아야 플래너가 고른다(`tests/turn_end_judge.rs` 가 본다).
-- 답한·닫힌 카드도 든다 — 그 조건은 문장이 거른다. 권한은 새로 필요한 것이 없다. 앞 판으로 되돌려도 남겨 두면 된다(쓰지 않을 뿐이다).
--
-- 트랜잭션 밖에서 concurrently 로 만든다(271 과 같은 꼴 — 만드는 동안 `message` 쓰기를 막지 않는다). 앞서 실패해 INVALID 로 남은 것이
-- 있으면 먼저 걷는다.
drop index concurrently if exists message_ask_card_idx;
create index concurrently if not exists message_ask_card_idx
  on message (thread_root_id, author_id)
  where deleted_at is null and meta ? 'ask';
