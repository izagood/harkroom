-- 서버가 처음 요청한 스레드에 대신 쓰는 글(`core/report_post.rs`) — 끝 글(스위치 `HARKROOM_END_NOTE`)과 조용할 때 한 줄(`HARKROOM_QUIET_LINE`).
--
-- - `report_post`: 글 하나에 한 줄(스위치 `shadow` 면 썼을 글 하나에 한 줄). `delegation_id` 는 그 일의 맨 처음 위임이다.
--   - `stage`: `merged` 머지됨 · `usable` 쓸 수 있게 됨 · `merged_usable` 머지와 함께 쓸 수 있음 · `result` PR 없는 일의 결과 · `quiet` 조용할 때 한 줄.
--   - `outcome`: `posted` 서버가 썼다 · `counted` 세기만 했다(스위치 `shadow`). 넘긴 에이전트가 알려서 쓰지 않은 것은 적지 않는다 —
--     그 글이 지워지면 다시 써야 한다.
--   - `untagged`: 소식이 난 뒤 넘긴 에이전트가 그 스레드에 글을 썼지만 소식 번호가 없었다 — 같은 소식이 두 번 섰을 수 있는 건수다.
-- - `report_post_news`: 그 글이 다룬 소식. 소식마다 한 줄뿐이라 같은 소식으로 두 번 쓰지 않는다.
-- 글 본문·이름은 담지 않는다. 위임이나 소식이 지워지면 줄도 지워진다.
--
-- 롤링 배포: 새 표 둘이라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant select, insert on report_post, report_post_news to <쓰기 역할>;
--   없으면 두 글만 서지 않는다. 나머지 권한은 막힘 기록(310)·막힘 카드(313)·글 올리기 묶음에서 받았다.
-- 되돌리기: drop table report_post_news; drop table report_post;
create table report_post (
  id            uuid primary key default gen_random_uuid(),
  delegation_id uuid not null references team_delegation(id) on delete cascade,
  stage         text not null check (stage in ('merged', 'usable', 'merged_usable', 'result', 'quiet')),
  outcome       text not null check (outcome in ('posted', 'counted')),
  message_id    uuid unique,
  untagged      boolean not null default false,
  created_at    timestamptz not null default now(),
  check ((outcome = 'posted') = (message_id is not null))
);
create index report_post_delegation_idx on report_post (delegation_id, created_at);

create table report_post_news (
  news_id uuid primary key references report_news(id) on delete cascade,
  post_id uuid not null references report_post(id) on delete cascade
);
create index report_post_news_post_idx on report_post_news (post_id);
