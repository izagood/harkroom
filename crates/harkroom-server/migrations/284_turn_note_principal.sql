-- 턴 맥락을 시킨 사람별로 가른다(스위치 `HARKROOM_TURN_PRINCIPAL=on` 일 때만 쓴다).
--
-- 옛 바이너리와 맞게 더하기만 한다. 있는 표의 기본 키·칸은 바꾸지 않는다.
-- - thread_turn_note: 소유자가 아닌 사람이 시킨 턴과 시킨 사람을 모르는 턴의 메모. 열쇠는 (에이전트, 스레드, 시킨 사람, 작업).
--   work_key 는 작업 범위가 꺼진 턴이면 빈 글자다.
-- - thread_note·thread_work_note.owner_side_at: 소유자가 시킨 턴이 쓴 판의 updated_at. 둘이 같을 때만 표지가 살아 있다 —
--   옛 바이너리나 스위치가 꺼진 턴이 덮으면 저절로 무효가 된다.
-- - thread_decision.asker_side: 시킨 사람을 모르는 턴이 올린 줄이면 'unknown', 아니면 비어 있다.
--
-- 쓰기 역할 GRANT(없으면 그 두 턴의 메모 쓰기·읽기만 `unavailable` 로 닫힌다):
--   grant select, insert, update, delete on thread_turn_note to <쓰기 역할>;
-- 새 칸은 표 단위 권한이 덮는다.
-- 되돌리기(필요할 때만): drop table if exists thread_turn_note;
--   alter table thread_note drop column if exists owner_side_at; alter table thread_work_note drop column if exists owner_side_at;
--   alter table thread_decision drop column if exists asker_side;
create table if not exists thread_turn_note (
  account_id uuid not null references account(id) on delete cascade,
  thread_root_id uuid not null references message(id) on delete cascade,
  principal_key text not null check (char_length(principal_key) between 1 and 400),
  work_key text not null default '',
  body text not null check (char_length(body) between 1 and 4000),
  flag_reason text null,
  updated_at timestamptz not null default now(),
  primary key (account_id, thread_root_id, principal_key, work_key)
);
create index if not exists thread_turn_note_thread on thread_turn_note (thread_root_id);

alter table thread_note add column if not exists owner_side_at timestamptz null;
alter table thread_work_note add column if not exists owner_side_at timestamptz null;
alter table thread_decision add column if not exists asker_side text null;
