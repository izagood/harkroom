-- 끝 글을 쓰기 전에 넘긴 에이전트를 먼저 깨운 기록(`core/report_post.rs`, 스위치 `HARKROOM_END_NOTE` 가 `on` 일 때만).
--
-- - `report_nudge`: 그 소식으로 깨웠다(기다리는 깨움이 이미 있어 새로 깨우지 않은 것도 적는다). 소식마다 한 줄뿐이라 같은 소식으로 두 번 깨우지 않는다.
-- 글 본문·이름은 담지 않는다. 소식이 지워지면 줄도 지워진다.
--
-- 롤링 배포: 새 표 하나라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant select, insert on report_nudge to <쓰기 역할>;
--   없으면 끝 글과 조용할 때 한 줄(317)이 서지 않는다.
--   317 의 안내에 더해, 턴 임대를 읽는 권한도 있어야 한다. 310 의 GRANT 안내에는 그 줄이 없으니 운영 DB 에서 확인하고, 없으면 준다:
--   grant select (agent_id, thread_root_id, ended_at, expires_at) on secret_turn_lease to <쓰기 역할>;
-- 되돌리기: drop table report_nudge;
create table report_nudge (
  news_id    uuid primary key references report_news(id) on delete cascade,
  created_at timestamptz not null default now()
);
