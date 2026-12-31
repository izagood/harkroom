-- 멈춘 일 기록(`core/stalled_work.rs`) — 스위치 `HARKROOM_STALLED_WORK`(기본 꺼짐). **적기만** 한다: 이 표를 읽어 깨우거나 카드를 세우거나
-- 화면에 보이는 곳은 없다.
--
-- - `stalled_span`: 멈춤 하나. 안 끝난 일(작업 `work:<id>` 이나 계획 단계 `step:<스레드>:<단계>`)마다 열린 줄(`cleared_at` 빈 것)은 하나다.
--   - `why`: 까닭(코드의 이름). `child` 는 아래 일이 멈춰서 멈춘 것이라 사람에게 보일 줄을 셀 때 뺀다.
--   - `since`: 마지막 움직임 때로 어림한 멈춤의 시작. `first_at`: 훑기가 처음 본 때. `until_at`: 사용 한도가 풀리는 때.
--   - `person_id`: 알린다면 받을 사람. 못 찾았으면 빈다. `card`: 멈춘 동안 그 스레드에 서버가 세운 멈춤 카드가 있었나.
--   - `cleared_how`: `moving` 다시 움직임 · `waiting` 기다릴 것이 생김 · `quiet` 답만 하고 끝난 일로 바뀜 · `over` 일이 끝남.
-- - `stalled_sweep`: 훑기마다 한 줄. 든 시간과 판정별 수. `cut` 은 시간 상한에 걸려 판정하지 못한 훑기다. `missed` 는 상한 밖이라 보지 않은 일의 수다.
-- 글 본문·제목·계정 이름은 담지 않는다. 90일이 지난 줄은 훑기가 지운다. 스레드나 작업이 지워지면 `stalled_span` 의 줄도 지워진다.
--
-- 롤링 배포: 새 표 둘이라 옛 서버는 모른 채 그대로 돈다. 잠금: FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할). 없으면 이 기록만 꺼진다:
--   grant select, insert, update, delete on stalled_span, stalled_sweep to <쓰기 역할>;
-- 되돌리기: drop table stalled_span; drop table stalled_sweep;
create table stalled_span (
  id             uuid primary key default gen_random_uuid(),
  subject        text not null,
  work_id        uuid references work(id) on delete cascade,
  step_id        text,
  thread_root_id uuid not null references message(id) on delete cascade,
  assignee_id    uuid references account(id) on delete set null,
  person_id      uuid references account(id) on delete set null,
  why            text not null,
  since          timestamptz not null,
  first_at       timestamptz not null default now(),
  until_at       timestamptz,
  card           boolean not null default false,
  cleared_at     timestamptz,
  cleared_how    text check (cleared_how in ('moving', 'waiting', 'quiet', 'over')),
  check ((work_id is null) <> (step_id is null)),
  check ((cleared_at is null) = (cleared_how is null))
);
create unique index stalled_span_open on stalled_span (subject) where cleared_at is null;
create index stalled_span_first_idx on stalled_span (first_at);
create index stalled_span_thread_idx on stalled_span (thread_root_id);
create index stalled_span_work_idx on stalled_span (work_id) where work_id is not null;
create index stalled_span_assignee_idx on stalled_span (assignee_id) where assignee_id is not null;
create index stalled_span_person_idx on stalled_span (person_id) where person_id is not null;

create table stalled_sweep (
  id     bigint generated always as identity primary key,
  at     timestamptz not null default now(),
  ms     integer not null check (ms >= 0),
  cut    boolean not null default false,
  missed integer not null default 0,
  -- 판정과 까닭마다의 수: `{"waiting.card": 3, "unknown.no_turn": 1}` 꼴.
  counts jsonb not null default '{}'::jsonb
);
create index stalled_sweep_at_idx on stalled_sweep (at);
