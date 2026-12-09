-- P2a D1 — 스레드 메모·감시 예약을 (스레드, 작업) 단위로 나눈다(쪼개기 스위치 `HARKROOM_WORK_ROUTE_SPLIT=on` 일 때만 쓴다).
--
-- 옛 바이너리와 맞게 **더하기만** 한다:
-- - 작업 메모는 `thread_note`(128)의 기본 키를 바꾸지 않고 새 표에 둔다. 옛 바이너리의 `on conflict (account_id, thread_root_id)`
--   가 그대로 맞으므로, 판올림 뒤 바이너리만 되돌려도 thread.note 쓰기가 깨지지 않는다.
-- - `agent_wake.work_key` 는 기본값 '' 인 열 더하기다(메타데이터만 바뀐다). 옛 바이너리는 이 칸을 안 쓰므로 '' 로 들어간다.
-- 작업 메모가 없으면 읽기는 스레드 메모로 떨어진다(이어짐 보존). 작업이 지워지면 그 작업 메모도 같이 지운다.
--
-- 쓰기 역할 GRANT(없으면 작업 메모만 꺼지고 스레드 메모로 돈다 — 기동 때 권한을 보고 작업 범위를 끈다):
--   grant select, insert, update, delete on thread_work_note to <쓰기 역할>;
-- agent_wake 는 표 단위 SELECT·INSERT 가 새 칸도 덮는다.
-- 되돌리기(필요할 때만 — 옛 바이너리는 이 표·열을 몰라도 돈다):
--   drop table if exists thread_work_note; alter table agent_wake drop column if exists work_key;
create table if not exists thread_work_note (
  account_id uuid not null references account(id) on delete cascade,
  thread_root_id uuid not null references message(id) on delete cascade,
  work_id uuid not null references work(id) on delete cascade,
  body text not null check (char_length(body) between 1 and 4000),
  flag_reason text null,
  updated_at timestamptz not null default now(),
  archived_at timestamptz null,
  archived_by_run uuid null references bg_job(id) on delete set null,
  primary key (account_id, thread_root_id, work_id)
);
-- message·work·bg_job 를 가리키는 외래키는 앞자리 색인이 있어야 한다(123).
create index if not exists thread_work_note_thread on thread_work_note (thread_root_id);
create index if not exists thread_work_note_work on thread_work_note (work_id);
create index if not exists thread_work_note_archived_by_run on thread_work_note (archived_by_run) where archived_by_run is not null;

alter table agent_wake add column if not exists work_key text not null default '';
