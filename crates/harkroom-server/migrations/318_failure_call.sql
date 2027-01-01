-- 되풀이된 실패로 에이전트를 부른 장부(`core/failure_call.rs`) — 스위치 `HARKROOM_FAILURE_REPEAT` 가 `on` 일 때만 쓴다(기본 꺼짐).
--
-- - `failure_call`: 부름 하나에 한 줄. (자동화, 원인, 회차)가 열쇠라 같은 회차를 두 번 부르지 않는다. 전체 상한(10분에 한 번, 24시간에 6번)도
--   이 표로 센다. 자동화를 지워도 줄이 남아야 상한이 풀리지 않으므로 FK 를 두지 않는다. 하루 6줄까지라 지우지 않는다.
--   - `run_id`: 그 부름의 자동화 회차(`automation_run.id`).
--   - `alerted_at`: 부른 턴이 뜨지 못했다고 주인에게 알린 때. 뒤 판의 코드가 채운다 — 이 판에서는 늘 비어 있다.
-- - `failure_incident.held_at`: 하루 상한 때문에 이 회차를 부르지 못했다고 주인에게 알린 때. `noted_at`: 열린 문제의 횟수 한 줄을 남긴 때.
--   둘 다 회차가 오르면 빈다.
-- - 실패 글의 문장·계정·채널 이름은 담지 않는다.
--
-- 롤링 배포: 새 표 하나와 null 을 받는 칸 둘. 옛 서버는 모른 채 그대로 돌고, 부르지 않는다.
-- 잠금: `failure_incident` 에 ACCESS EXCLUSIVE 를 잠깐(칸 더하기 — 행을 다시 쓰지 않는다). 채우기는 없다.
-- GRANT(쓰기 역할): 315 의 것에 더해
--   grant select, insert, update on failure_call to <쓰기 역할>;
--   없으면 `on` 이어도 세기만 한다.
-- 되돌리기: drop table failure_call; alter table failure_incident drop column held_at, drop column noted_at;
create table failure_call (
  automation_id uuid not null,
  cause         text not null check (char_length(cause) between 1 and 80),
  round         integer not null check (round > 0),
  run_id        uuid,
  at            timestamptz not null default clock_timestamp(),
  alerted_at    timestamptz,
  primary key (automation_id, cause, round)
);
create index failure_call_at_idx on failure_call (at);

alter table failure_incident
  add column held_at  timestamptz,
  add column noted_at timestamptz;
