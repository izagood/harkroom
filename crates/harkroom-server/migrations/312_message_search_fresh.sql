-- 새로 만드는 DB 는 처음부터 검색 표(`message_search`, 298)로 찾고, `message` 의 옛 검색 색인 둘을 갖지 않는다.
--
-- 왜: `message_search_idx`·`message_body_trgm_idx`(GIN)는 글을 저장하는 트랜잭션이 고친다. 밀린 색인 정리를 글 하나가 떠안으면 그
-- 채널의 글 쓰기가 멈춘다. 이미 쓰는 DB 는 사람이 옛 글을 복사하고 검색을 바꾼 뒤 손으로 지운다(`docs/operations.md` 14절).
--
-- 무엇으로 가르나: **글이 한 줄도 없는가.** 마이그레이션은 서버의 환경 변수(`HARKROOM_MESSAGE_SEARCH_READ`)를 모르고, 글이 있는 DB 의
-- 색인을 지우면 옛 검색으로 도는 서버가 색인을 잃는다. 글이 있으면 아래 칸(기본값 false) 하나만 더하고 끝난다 — `message` 에는
-- 읽기 잠금만 잡는다. 글이 없으면 복사할 것도 없어, 그 자리에서 「복사 끝」이 참이다.
--
-- `read_by_default`: 참이면 서버가 스위치 없이도 검색 표로 찾고 뒤쪽 작업을 켠다. 스위치에 값을 넣으면 그 값이 이긴다.
--
-- pg_trgm 이 없는 DB 는 새 표의 색인을 만들 수 없어 옛 모습에 남는다(044 와 같은 까닭).
--
-- 되돌리기: `docs/operations.md` 14-6 의 「되돌리기」(옛 색인부터 다시 만든다).

alter table message_search_copy add column read_by_default boolean not null default false;

do $$
begin
  if exists (select 1 from message)
     or not exists (select 1 from pg_extension where extname = 'pg_trgm') then
    return;
  end if;
  -- 옛 판 서버가 이 순간 첫 글을 쓰고 있을 수 있다 — 잠근 뒤 다시 본다(잠금을 5초 안에 못 얻으면 실행기가 다시 시도한다).
  lock table message in access exclusive mode;
  if exists (select 1 from message) then
    return;
  end if;

  -- 만들다 멈춘 색인이 있을 수 있어 지우고 만든다.
  drop index if exists message_search_body_trgm_idx;
  drop index if exists message_search_tsv_idx;
  create index message_search_body_trgm_idx on message_search using gin (lower(body) gin_trgm_ops) with (fastupdate = off);
  create index message_search_tsv_idx on message_search using gin (search) with (fastupdate = off);

  insert into message_search_copy (finished_at, read_by_default) values (now(), true)
    on conflict (id) do update set finished_at = coalesce(message_search_copy.finished_at, now()), read_by_default = true;

  drop index if exists message_body_trgm_idx;
  drop index if exists message_search_idx;
end $$;
