-- 기억을 직접 읽은 사건(`memory.get`) — 계정·기억·시각. `agent_memory.read_count` 는 누적 수뿐이라 「정리 전 7일 vs 뒤 7일」처럼
-- 시기를 나눠 견줄 수 없다. 191 `memory_recall_event`(실린 사건)와 같은 꼴이다.
--
-- - 본문·인자는 적지 않는다. slug 와 시각뿐이다.
-- - 기억이 지워지면 사건도 같이 지워진다(FK cascade). 이름이 바뀌면 따라간다. 계정의 90일 지난 사건은 다음에 적을 때 지운다.
-- - 쓰기 역할 GRANT: `memory_read_event` select·insert·delete. 없으면 사건만 안 적히고 읽기·read_count 는 그대로 돈다.
--   (시퀀스 없음 — 키 칸을 두지 않았다.)
create table if not exists memory_read_event (
  account_id uuid not null,
  slug text not null,
  created_at timestamptz not null default now(),
  foreign key (account_id, slug) references agent_memory (account_id, slug)
    on update cascade on delete cascade
);
create index if not exists memory_read_event_slug_idx on memory_read_event (account_id, slug);
create index if not exists memory_read_event_created_idx on memory_read_event (account_id, created_at);
