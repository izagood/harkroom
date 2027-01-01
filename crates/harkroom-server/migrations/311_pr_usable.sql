-- 머지된 PR 이 나가는 곳에 닿았나(`core/pr_usable.rs`) — 스위치 `HARKROOM_PR_USABLE`(기본 꺼짐). **적기만** 한다: 이 표를 읽어 깨우거나 글을 쓰거나
-- 허락하는 곳은 없다.
--
-- - PR 하나에 한 줄이다. 위임과는 잇지 않는다 — 어느 위임의 PR 인지는 `delegation_pr`(308)을 읽는 쪽이 가린다.
-- - `server_state`·`release_state`: 도는 서버·공개된 최신 릴리스에 머지 커밋이 들어 있나. `unknown` 모름(아직 못 봤거나 마지막 확인이 실패) ·
--   `waiting` 봤는데 아직 없음 · `usable` 들어 있음 · 빈 값 그리로 나가지 않는 PR. `targets_known` 이 거짓이면 어디로 나가는지도 모른다.
-- - `server_commit`·`release_tag`: 들어 있는 것을 확인한 서버 커밋과 릴리스 태그.
-- - `usable_at`: 나가는 곳 모두에 닿은 것을 본 때. 어디로도 나가지 않는 PR 은 비어 있다. 스위치 뒤에 꺼진 채 머지한 기능이 켜졌다는 뜻은 아니다.
-- 바뀐 파일 이름·제목·릴리스 글은 담지 않는다.
--
-- 롤링 배포: 새 표 하나라 옛 서버는 모른 채 그대로 돈다. 있던 표는 잠그지 않는다.
-- GRANT(쓰기 역할):
--   grant select, insert, update on pr_usable to <쓰기 역할>;
--   없으면 이 기록만 꺼진다. 나머지 읽기(308 의 표 등)는 앞 묶음에서 받았다.
-- 되돌리기: drop table pr_usable;
create table pr_usable (
  id            uuid primary key default gen_random_uuid(),
  -- `repo:<owner>/<name>` 소문자 — `delegation_pr.scope` 와 같은 꼴.
  scope         text not null,
  number        integer not null check (number > 0),
  merge_sha     text check (merge_sha ~ '^[0-9a-f]{40}$'),
  targets_known boolean not null default false,
  server_state  text check (server_state in ('unknown', 'waiting', 'usable')),
  release_state text check (release_state in ('unknown', 'waiting', 'usable')),
  server_commit text,
  release_tag   text,
  created_at    timestamptz not null default now(),
  polled_at     timestamptz,
  usable_at     timestamptz,
  constraint pr_usable_once unique (scope, number)
);
