-- 기대: 통과 — 새 작은 표(그 표의 인덱스·FK 는 비어 있어 괜찮다), not valid FK, 새 칼럼 FK,
-- 함수는 정의만(부르지 않는다), 작은 표에서 몇 줄을 큰 표로 옮겨 적기.
create table item_note (
  id uuid primary key,
  message_id uuid references message(id) on delete cascade,
  body text not null
);
create index item_note_message_idx on item_note (message_id);
alter table item_note alter column body set not null;

alter table message add column note_id uuid references item_note(id) on delete set null;
alter table message add constraint message_note_fk foreign key (note_id) references item_note(id) not valid;

create or replace function item_note_touch() returns trigger
language plpgsql as $$
begin
  update thread_stat set reply_count = reply_count where thread_root_id = new.message_id;
  return new;
end
$$;

insert into audit_log (actor_id, action, target, detail)
select null, 'item_note.seed', n.id::text, '{}'::jsonb from item_note n;
