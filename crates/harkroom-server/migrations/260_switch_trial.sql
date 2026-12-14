-- 스위치 시험(SW3 — 「시험 요청으로 재고 저절로 켬」 장치의 시험 행과 시험 범위).
--
-- 스위치 표(259)는 전체 범위(`all`) 줄만 받았다. 이 판은 **시험 범위** 줄을 더한다: `account:<계정 id>` 줄은 그 계정이 한 일에만
-- 그 값을 준다(`core/switches.rs` 의 `read_for`). 시험이 열려 있는 동안만 있고, 시험이 닫히면 서버가 지운다.
-- - 옛 서버(259 판)는 `all` 줄만 읽으므로 시험 범위 줄이 있어도 동작이 같다.
-- - 시험 행(`switch_trial`)은 시험 하나다: 어느 스위치를 어느 값으로, 어느 시험 계정에게, 누가 어느 스레드에서 열었고 언제까지인가.
--   판정은 서버 루프가 한다 — 시험 계정이 시험이 열린 뒤 남긴 측정 줄을 세어 통과면 전체 줄을 쓰고(등급이 「저절로」일 때만),
--   아니면 시험 범위 줄만 걷는다. 에이전트는 표에 직접 쓰는 길이 없다.
-- - 한 스위치에 열린 시험은 하나다.
--
-- GRANT(쓰기 역할): `select, insert, update, delete on switch_value` · `select, insert, update on switch_trial`.
-- 읽기 역할: `select on switch_trial`(pg_read_all_data 면 따로 줄 것이 없다). 없으면 시험 장치만 꺼지고(기동 로그
-- `switch trial off`) 스위치 읽기는 그대로다.
alter table switch_value drop constraint switch_value_scope_check;
alter table switch_value add constraint switch_value_scope_check check (
  scope = 'all'
  or scope ~ '^account:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
);

create table switch_trial (
  id uuid primary key default gen_random_uuid(),
  key text not null check (key ~ '^HARKROOM_[A-Z0-9_]{1,80}$'),
  -- 시험하는 값(등록부가 받는 값 가운데 하나 — 서버가 열 때 본다).
  target text not null check (length(target) between 1 and 64),
  -- 시험 계정. 계정이 지워지면 시험도 지워진다(시험 범위 줄은 판정 루프가 걷는다).
  account_id uuid not null references account(id) on delete cascade,
  opened_by uuid references account(id) on delete set null,
  channel_id uuid not null references channel(id) on delete cascade,
  thread_root_id uuid not null,
  opened_at timestamptz not null default now(),
  deadline_at timestamptz not null,
  -- open: 판정 전 · passed: 통과해 전체 줄을 씀 · needs_card: 통과했지만 등급이 카드라 쓰지 않음 · failed: 기한까지 미달 ·
  -- withdrawn: 판정 전에 걷음(등록부에서 빠진 키 등).
  status text not null default 'open'
    check (status in ('open', 'passed', 'needs_card', 'failed', 'withdrawn')),
  closed_at timestamptz,
  -- 판정 근거(조건마다 필요 값·잰 값). 글·핸들은 싣지 않는다.
  result jsonb,
  check (deadline_at > opened_at),
  check ((status = 'open') = (closed_at is null))
);
create unique index switch_trial_one_open on switch_trial (key) where status = 'open';
create index switch_trial_key_opened on switch_trial (key, opened_at desc);
create index switch_trial_account on switch_trial (account_id);
create index switch_trial_opened_by on switch_trial (opened_by) where opened_by is not null;
create index switch_trial_channel on switch_trial (channel_id);
