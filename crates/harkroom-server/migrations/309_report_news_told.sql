-- 소식을 알린 글(`core/report_fields.rs`) — 위임자의 완료 보고가 `news` 칸에 적은 소식(`report_news`, 307)에 그 글을 적는다. **적기만** 한다:
-- 이 칸을 읽어 깨우거나 글을 쓰는 곳은 없다.
--
-- - `told_message_id`·`told_at`: 처음 알린 글과 때. 둘은 같이 차거나 같이 비고, 한번 적히면 바뀌지 않는다. 비어 있으면 아직 알렸다고 적은 글이 없다.
-- - 그 글이 처음 요청한 스레드에 섰는지는 여기서 보지 않는다 — 읽는 쪽이 글의 스레드로 본다.
-- - 글에 FK 는 없다(`report_news.message_id` 와 같다).
--
-- 롤링 배포: 빈 칸 둘이라 옛 서버는 모른 채 그대로 돈다. 있던 소식은 채우지 않는다.
-- 잠금: `report_news` 에 짧은 ACCESS EXCLUSIVE(빈 칸 둘과 그 검사, 줄이 적은 표).
-- GRANT(쓰기 역할):
--   grant update (told_message_id, told_at) on report_news to <쓰기 역할>;
--   없으면 완료 보고의 새 칸 셋이 모두 꺼지고 보고는 그대로 된다.
-- 되돌리기: alter table report_news drop column told_message_id, drop column told_at;
alter table report_news
  add column told_message_id uuid,
  add column told_at         timestamptz,
  add constraint report_news_told_whole check (num_nulls(told_message_id, told_at) in (0, 2));
