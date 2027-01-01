-- migrate: no-transaction
--
-- 물음·실패 글의 나이 부분 색인. 「내 차례」(`GET /inbox/today/open`, `inbox_today.rs` 의 `open_ctes`)는 앱이 30초마다 부르는데, 최근 여드레
-- 인박스의 글을 전부 하나씩 읽은 뒤 이 두 kind 만 남겼다. 이제 이 색인에서 나이로 출발한다.
--
-- 술어는 그 문장의 `deleted_at is null` · `(meta->>'kind') in ('ask', 'failure')` 와 같아야 플래너가 고른다(`tests/inbox_today_open.rs` 가
-- 본다). 219(`message_open_ask_created_idx`)는 열린 선택 카드만 담아 실패 글을 못 찾는다. 권한은 새로 필요한 것이 없다. 앞 판으로 되돌려도
-- 남겨 두면 된다(쓰지 않을 뿐이다).
--
-- 트랜잭션 밖에서 concurrently 로 만든다(271 과 같은 꼴 — 만드는 동안 `message` 쓰기를 막지 않는다). 앞서 실패해 INVALID 로 남은 것이
-- 있으면 먼저 걷는다.
drop index concurrently if exists message_ask_failure_created_idx;
create index concurrently if not exists message_ask_failure_created_idx
  on message (created_at)
  where deleted_at is null and (meta->>'kind') in ('ask', 'failure');
