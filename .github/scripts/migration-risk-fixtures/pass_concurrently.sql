-- migrate: no-transaction
-- 기대: 통과 — 큰 표 인덱스는 concurrently, FK 는 따로 validate(쓰기를 막지 않는다).
create index concurrently if not exists message_example_idx on message (created_at);
alter table message validate constraint message_note_fk;
