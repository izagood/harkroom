-- 같은 원인의 실패가 되풀이되는지 세는 기록(`core/failure_repeat.rs`) — 스위치 `HARKROOM_FAILURE_REPEAT`(기본 꺼짐). **적기만** 한다: 이 표를 읽어
-- 깨우거나 글을 쓰거나 허락하는 곳은 없다.
--
-- - `failure_hit`: 센 실패 글 하나에 한 줄. 글 id 가 열쇠라 같은 글을 다시 훑어도 한 번만 센다. 자동화가 지켜보는 채널의 글만 적는다.
-- - `failure_incident`: 자동화와 원인마다 한 줄. 기준을 넘은 때 열리고, 24시간 다시 나지 않으면 `closed_at` 이 찬다. 닫힌 뒤 다시 기준을 넘으면
--   같은 줄의 `round`(회차)가 하나 오르고 다시 열린다.
--   - `reached_at`: 그 회차가 기준을 넘은 실패의 시각. `hits` 는 그 회차의 횟수(같은 스레드에서 같은 1분에 난 것은 1번).
--   - `calls`: 되풀이되면 에이전트를 부를 원인인가. 거짓이면 세기만 한다.
--   - `thread_root_id`: 부른 글의 스레드. 부르는 코드가 채운다 — 이 판에서는 늘 비어 있다.
-- - 원인은 정해 둔 이름(`harkroom_proto::failure_cause`)이다. 실패 글의 문장·계정·채널 이름은 담지 않는다. 글 쪽 FK 는 없다 — 큰 표를 잠그지 않게.
--   `failure_hit` 는 30일이 지나면 훑기가 지운다.
--
-- 롤링 배포: 새 표 둘이라 옛 서버는 모른 채 그대로 돈다. 잠금: `automation` 에 FK 를 거는 짧은 잠금뿐이고 채우기는 없다.
-- GRANT(쓰기 역할):
--   grant select, insert, delete on failure_hit to <쓰기 역할>;
--   grant select, insert, update on failure_incident to <쓰기 역할>;
--   grant select (id, owner_id, trigger, enabled, approved_at, deleted_at) on automation to <쓰기 역할>;
--   없으면 이 기록만 꺼진다.
-- 되돌리기: drop table failure_incident; drop table failure_hit;
create table failure_hit (
  message_id     uuid primary key,
  channel_id     uuid not null,
  thread_root_id uuid not null,
  cause          text not null check (char_length(cause) between 1 and 80),
  calls          boolean not null,
  at             timestamptz not null
);
create index failure_hit_channel_idx on failure_hit (channel_id, at);

create table failure_incident (
  automation_id  uuid not null references automation(id) on delete cascade,
  cause          text not null check (char_length(cause) between 1 and 80),
  calls          boolean not null,
  round          integer not null default 1 check (round > 0),
  first_at       timestamptz not null,
  last_at        timestamptz not null,
  reached_at     timestamptz not null,
  hits           integer not null check (hits > 0),
  thread_root_id uuid,
  closed_at      timestamptz,
  primary key (automation_id, cause)
);
