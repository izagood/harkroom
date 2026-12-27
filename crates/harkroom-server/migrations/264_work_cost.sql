-- V9a — 작업별 비용을 **쓰는 때** 합산한다(`core/work_cost.rs`).
--
-- 지금까지 작업 나무 읽기의 비용 칸은 읽을 때마다 `work_event`(턴 끝 판정)와 `measure_event`(토큰 줄)를 훑어 합을 냈다.
-- 두 표는 줄이 많고 한 스레드의 줄이 여러 쪽에 흩어져 있어, 캐시에 없을 때 읽기가 문장 시한을 넘겼다. 이 판은 합을 미리 적어 둘
-- 작은 표 둘을 더한다 — 읽기는 `work_cost` 만 읽는다.
--
-- - `work_cost_turn` — 턴 임대 하나에 한 줄(장부). 두 쪽이 따로 온다: 턴 끝 판정(임대 → 작업)과 토큰 줄(임대 → 토큰 수·스레드).
--   어느 쪽이 먼저 와도 되고, 각 쪽은 **먼저 온 것 하나만** 적힌다. 두 쪽이 다 차고 작업의 스레드와 토큰 줄의 스레드가 같으면
--   합계에 한 번 더하고 `counted` 를 세운다 — 같은 줄이 다시 와도 두 번 더해지지 않는다.
-- - `work_cost` — 작업 하나에 한 줄(합계). 읽기 길이 스레드로 찾는다.
-- - 이 마이그레이션은 **빈 표만 만든다**(큰 표를 읽거나 고치지 않는다). 옛 줄은 서버가 기동한 뒤 배경에서 채운다
--   (`work_cost::catch_up` — 쓰기 역할에 아래 권한이 있을 때). 같은 문장이 기동 때마다 빠진 줄을 따라잡는다.
-- - 작업이 지워지면 두 표의 줄도 같이 지워진다.
--
-- GRANT(쓰기 역할): `select, insert, update on work_cost_turn` · `select, insert, update on work_cost`.
-- 읽기 역할: `select on work_cost`(pg_read_all_data 면 따로 줄 것이 없다). 없으면 비용 적기·비용 칸만 꺼지고
-- (기동 로그 `work cost write off`·`work cost off`) 나머지는 그대로다.
create table if not exists work_cost_turn (
  lease text primary key check (length(lease) between 1 and 64),
  -- 턴 끝 판정 쪽. 비어 있으면 아직 안 왔다.
  work_id uuid references work(id) on delete cascade,
  judged_event_id bigint,
  -- 토큰 줄 쪽. `tokens_at` 이 비어 있으면 아직 안 왔다. 스레드는 서버가 임대에서 읽어 붙인 값이다.
  thread_root_id uuid,
  input bigint not null default 0,
  output bigint not null default 0,
  cache_read bigint not null default 0,
  cache_write bigint not null default 0,
  duration_ms bigint not null default 0,
  tokens_at timestamptz,
  counted boolean not null default false
);

create index if not exists work_cost_turn_work_idx on work_cost_turn (work_id) where work_id is not null;
create index if not exists work_cost_turn_open_idx on work_cost_turn (lease) where not counted;

create table if not exists work_cost (
  work_id uuid primary key references work(id) on delete cascade,
  thread_root_id uuid not null,
  turns bigint not null default 0,
  input bigint not null default 0,
  output bigint not null default 0,
  cache_read bigint not null default 0,
  cache_write bigint not null default 0,
  duration_ms bigint not null default 0,
  updated_at timestamptz not null default now()
);

create index if not exists work_cost_thread_idx on work_cost (thread_root_id);
