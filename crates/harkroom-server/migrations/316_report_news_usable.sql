-- 소식 종류 「쓸 수 있게 됨」(`pr_usable`, `core/pr_usable.rs`) — 머지된 PR 이 나가는 곳 모두에 닿으면 그 PR 이 이어진 위임마다 한 줄 적는다.
-- 대상(`subject`)은 `pr_merged` 와 같은 `owner/name#번호` 다. 어디로도 나가지 않는 PR 은 머지가 끝이라 이 소식이 없다.
--
-- `report_news.told_message_id`(309)는 이제 **처음 요청한 스레드에 선 글**만 적는다. 적힌 글이 지워졌거나 그 스레드의 글이 아니면 새 글로 바꿔 적을 수 있다.
--
-- 롤링 배포: 종류 검사를 넓히기만 한다 — 옛 서버는 새 종류를 쓰지 않고, 이 종류를 읽는 곳도 새 서버뿐이다.
-- 잠금: `report_news` 에 짧은 ACCESS EXCLUSIVE(검사를 바꿔 달며 있는 줄을 훑는다, 줄이 적은 표).
-- GRANT(쓰기 역할): 새로 줄 것 없음 — `report_news` 넣기는 307 의 묶음에서 받았다.
-- 되돌리기: delete from report_news where kind = 'pr_usable'; (종류 검사는 넓은 채로 두어도 된다)
alter table report_news drop constraint report_news_kind_check;
alter table report_news add constraint report_news_kind_check check (kind in
  ('reported', 'failed', 'timeout', 'stopped', 'lead_stopped', 'lead_closed', 'expired', 'superseded',
   'pr_ci_failed', 'pr_merged', 'pr_closed', 'pr_usable'));
