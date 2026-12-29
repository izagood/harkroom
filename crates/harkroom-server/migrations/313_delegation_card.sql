-- 맡긴 일이 30분 막혔을 때 서버가 세우는 카드(`core/stuck_card.rs`) — 스위치 `HARKROOM_STUCK_CARD`(기본 꺼짐).
--
-- - 한 줄이 카드 한 장이다. 열린 줄(`ended_at` 빈 것)은 막힌 자리마다 하나, 위임마다 하나다 — 두 유일 색인이 겹쳐 서는 것을 막는다.
-- - `message_id` 는 카드 글이다. 자리를 먼저 잡고 글을 올리므로 잠깐 비어 있을 수 있다.
-- - `recipient_id`: 카드를 받는 사람. 답도 이 사람만 한다.
-- - `answer`: `wait` 더 기다리기 · `detour` 돌아가는 방법 · `stop` 멈추기 · `text` 직접 쓴 답 · `closed` 답 없이 닫음.
-- - `ask_again_at`: 이때도 막혀 있으면 다시 묻는다. 비어 있으면 같은 막힘으로는 다시 묻지 않는다.
-- - `ended_how`: `answered` 답했거나 사람이 닫음 · `cleared` 답하기 전에 풀림 · `over` 일이나 PR 이 끝남 · `gone` 카드 글이 지워짐.
-- - `stopped_at`: `stop` 답을 서버가 다 처리한 때.
-- 글 본문·이름은 담지 않는다. 위임이나 막힌 자리가 지워지면 줄도 지워진다.
--
-- 롤링 배포: 새 표 하나라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant select, insert, update, delete on delegation_card to <쓰기 역할>;
--   없으면 카드만 서지 않는다. 막힘 기록(310)은 그대로 된다.
-- 되돌리기: drop table delegation_card;
create table delegation_card (
  id            uuid primary key default gen_random_uuid(),
  delegation_id uuid not null references team_delegation(id) on delete cascade,
  block_id      uuid not null references delegation_block(id) on delete cascade,
  place         text not null,
  recipient_id  uuid not null,
  message_id    uuid unique,
  raised_at     timestamptz not null default now(),
  answer        text check (answer in ('wait', 'detour', 'stop', 'text', 'closed')),
  answered_at   timestamptz,
  ask_again_at  timestamptz,
  ended_at      timestamptz,
  ended_how     text check (ended_how in ('answered', 'cleared', 'over', 'gone')),
  stopped_at    timestamptz,
  check ((ended_at is null) = (ended_how is null))
);
create unique index delegation_card_open_place on delegation_card (place) where ended_at is null;
create unique index delegation_card_open_delegation on delegation_card (delegation_id) where ended_at is null;
create index delegation_card_delegation_idx on delegation_card (delegation_id);
create index delegation_card_block_idx on delegation_card (block_id);
