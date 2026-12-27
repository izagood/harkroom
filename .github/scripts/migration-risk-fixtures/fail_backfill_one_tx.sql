-- 한 트랜잭션 이관 꼴: 기록 표가 큰 표를 FK 로 가리키고, 같은 파일이 정의한 함수로 큰 표를 통째로 고친다.
-- 기대: R1(함수 부르기) + R2(같은 tx 의 큰 표 FK).
create table item_backfill_log (
  message_id uuid primary key references message(id) on delete cascade,
  prior text
);

create or replace function item_backfill() returns bigint
language plpgsql as $$
declare
  n bigint;
begin
  insert into item_backfill_log (message_id, prior)
  select id, lane from message where lane is null;
  update message set lane = 'human' where lane is null;
  get diagnostics n = row_count;
  update thread_stat s set reply_count = s.reply_count;
  return n;
end
$$;

select item_backfill();
