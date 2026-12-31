-- 맡긴 일이 막혔나·오래 걸리나·기다리나(`core/delegation_stuck.rs`) — 스위치 `HARKROOM_DELEGATION_STUCK`(기본 꺼짐). **적기만** 한다: 이 표를 읽어
-- 깨우거나 카드를 세우거나 허락하는 곳은 없다.
--
-- - `delegation_block`: 막힌 자리 하나. 자리(`place`)는 PR 의 단계(`pr:<owner>/<name>#<번호>:<단계>`)이거나 담당(`agent:<계정>@<스레드>`)이다.
--   - 열린 줄은 자리마다 하나다. 그 단계가 성공하거나 일이 끝날 때만 `cleared_at` 이 찬다 — 다시 돌림·새 커밋·「도는 중」은 닫지 않는다.
--   - 풀린 지 30분 안에 같은 자리가 또 막히면 같은 줄이 이어진다. `blocked_since` 는 풀려 있던 시간만큼 뒤로 밀리므로
--     「막힌 시간」은 언제나 `coalesce(cleared_at, now()) - blocked_since` 다. 처음 막힌 때는 `first_at` 에 남는다.
--   - `cleared_how`: `passed` 그 단계가 됨 · `moving` 담당이 다시 움직이거나 기다릴 것이 생김 · `over` 일이나 PR 이 끝남.
-- - `delegation_state`: 위임의 상태가 바뀔 때마다 한 줄. 위임마다 열린 줄(`until_at` 빈 것)은 하나다.
--   - `state`: `blocked` 막힘 · `working` 일하는 중 · `long` 막히지 않았는데 30분 넘게 이어짐 · `waiting` 기다릴 것이 정해져 있음.
--   - `run_since`: `working`·`long` 이 끊기지 않고 이어진 처음 때. 그 밖의 상태에서는 그 줄이 선 때다.
-- - `pr_look`: PR 마다 마지막으로 본 체크·충돌·큐 값. 큐에서 빠진 것을 앞 값과 견주어 안다.
-- 글 본문·체크 이름·계정 이름은 담지 않는다. 위임 행이 지워지면 앞 두 표의 줄도 지워진다.
--
-- 롤링 배포: 새 표 셋이라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant select, insert, update on delegation_block, delegation_state, pr_look to <쓰기 역할>;
--   grant select on review_verdict to <쓰기 역할>;
--   없으면 이 기록만 꺼진다. 나머지 읽기(307·308 의 표 등)는 앞 묶음에서 받았다.
-- 되돌리기: drop table delegation_block; drop table delegation_state; drop table pr_look;
create table delegation_block (
  id            uuid primary key default gen_random_uuid(),
  delegation_id uuid not null references team_delegation(id) on delete cascade,
  place         text not null,
  stage         text not null check (stage in ('checks', 'conflict', 'queue', 'review', 'merge', 'agent')),
  -- 담당이 멈춘 까닭: `silent` 말없이 멈춤 · `failed` 못 했다고 알림 · `quota` 사용 한도. PR 의 자리에서는 비운다.
  why           text check (why in ('silent', 'failed', 'quota')),
  first_at      timestamptz not null default now(),
  blocked_since timestamptz not null default now(),
  cleared_at    timestamptz,
  cleared_how   text check (cleared_how in ('passed', 'moving', 'over')),
  check ((cleared_at is null) = (cleared_how is null))
);
create unique index delegation_block_open on delegation_block (place) where cleared_at is null;
create index delegation_block_place_idx on delegation_block (place, cleared_at desc);
create index delegation_block_delegation_idx on delegation_block (delegation_id);

create table delegation_state (
  id            uuid primary key default gen_random_uuid(),
  delegation_id uuid not null references team_delegation(id) on delete cascade,
  state         text not null check (state in ('blocked', 'working', 'long', 'waiting')),
  why           text not null,
  since         timestamptz not null default now(),
  run_since     timestamptz not null default now(),
  until_at      timestamptz
);
create unique index delegation_state_open on delegation_state (delegation_id) where until_at is null;
create index delegation_state_delegation_idx on delegation_state (delegation_id, since);

create table pr_look (
  scope       text not null,
  number      integer not null check (number > 0),
  checks      text not null check (checks in ('unknown', 'running', 'failed', 'passed')),
  merge_state text,
  in_queue    boolean,
  seen_at     timestamptz not null default now(),
  primary key (scope, number)
);
