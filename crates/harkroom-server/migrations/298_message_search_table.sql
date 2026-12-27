-- 검색용 사본을 글 저장에서 떼어 낸다 — 검색 표·대기줄·트리거·복사 진행 표. 검색은 아직 `message` 의 색인을 읽는다(이 파일은 더하기만 한다).
--
-- 왜: `message` 의 검색 색인(GIN 둘)은 글을 저장하는 트랜잭션이 고친다. 밀린 색인 정리를 글 하나가 떠안으면 그 채널의 글 쓰기가
-- 함께 멈춘다. 글 저장은 대기줄에 번호 한 줄만 적고, 색인은 뒤쪽 작업(`loops::message_search`, 기본 꺼짐)이 한 건씩 고친다.
--
-- 대기줄에 글 번호 유일 제약을 두지 않는다 — 있으면 색인 중인 글의 편집이 그 트랜잭션이 끝날 때까지 기다린다.
-- 두 표에 `message` 외래 키를 두지 않는다 — 넣는 쪽이 글 줄에 KEY SHARE 잠금을 쥐는데, 글 편집은 그 줄을 `for update` 로 잡으므로
-- 색인하는 동안 편집이 기다린다. 대신 글 줄이 지워지면(채널 지우기) 아래 트리거가 사본을 함께 지운다.
--
-- 트리거는 AFTER 다(`message` 에 BEFORE UPDATE 행 트리거를 두지 않는다, 296). 서버 판과 상관없이 돈다 — 배포 중의 옛 판과 SQL 함수가
-- 쓴 글도 대기줄에 들어간다. 함수는 SECURITY DEFINER(search_path 고정)다: 쓰기 역할에 새 표 GRANT 가 없어도 글 저장이 막히지 않는다.
--
-- 큰 색인 둘은 여기서 만들지 않는다 — 옛 글을 복사한 뒤 손으로 만든다(`docs/operations.md` 14절).
--
-- 되돌리기(서버 판을 내릴 때는 필요 없다):
--   drop trigger message_search_on_insert on message; drop trigger message_search_on_update on message;
--   drop trigger message_search_on_delete on message; drop function message_search_enqueue();
--   drop table message_search_queue, message_search, message_search_copy;

create table message_search (
  message_id uuid primary key,
  body text not null,
  -- `message.search` 의 사본 — 다시 계산하지 않아 두 표의 값이 언제나 같은 식에서 나온다.
  search tsvector not null
) with (
  -- GIN 색인의 VACUUM 은 색인 전체를 읽는다. 느린 디스크에서 다른 요청을 밀어내지 않게 이 표만 천천히 돈다.
  autovacuum_vacuum_cost_limit = 20,
  autovacuum_vacuum_cost_delay = 100
);

create table message_search_queue (
  id bigint generated always as identity primary key,
  message_id uuid not null,
  enqueued_at timestamptz not null default now(),
  attempts int not null default 0,
  retry_at timestamptz not null default now(),
  -- 차 있으면 건너뛴 줄이다(여러 번 실패). 줄은 남는다 — 그 글을 다시 고치면 새 줄이 서고, 성공하면 함께 지워진다.
  failed_at timestamptz,
  last_error text
);
create index message_search_queue_message_idx on message_search_queue (message_id);

-- 옛 글 복사가 어디까지 갔는지(한 줄). `message_channel_seq` 색인 차례(채널, seq)로 간다 — `seq` 만으로 된 색인이 없어, seq 차례로 가면
-- 묶음마다 `message` 를 통째로 훑는다. 지나온 채널에 새로 쓰인 글은 트리거가 대기줄에 넣는다.
create table message_search_copy (
  id boolean primary key default true check (id),
  last_channel_id uuid not null default '00000000-0000-0000-0000-000000000000',
  last_seq bigint not null default 0,
  scanned bigint not null default 0,
  copied bigint not null default 0,
  started_at timestamptz not null default now(),
  finished_at timestamptz
);

create function message_search_enqueue() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if tg_op = 'DELETE' then
    -- 작업이 막 읽은 글이 지워졌을 수 있다 — 줄도 남겨 작업이 한 번 더 확인하게 한다.
    delete from message_search where message_id = old.id;
    insert into message_search_queue (message_id) values (old.id);
  else
    insert into message_search_queue (message_id) values (new.id);
  end if;
  return null;
end $$;
revoke execute on function message_search_enqueue() from public;

-- 진행 줄(progress)·대기 줄(wake)은 검색 대상이 아니라 처음부터 담지 않는다.
create trigger message_search_on_insert after insert on message
  for each row when (new.kind not in ('progress', 'wake') and new.deleted_at is null)
  execute function message_search_enqueue();
create trigger message_search_on_update after update of body, deleted_at, kind on message
  for each row
  when (old.body is distinct from new.body
     or old.deleted_at is distinct from new.deleted_at
     or old.kind is distinct from new.kind)
  execute function message_search_enqueue();
create trigger message_search_on_delete after delete on message
  for each row when (old.kind not in ('progress', 'wake'))
  execute function message_search_enqueue();
