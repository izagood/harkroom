-- 마이그레이션 실행기의 시도 기록(`src/migrate.rs` 의 `RUN_TABLE_DDL` 과 같은 문장).
--
-- 실행기는 파일을 돌리기 전에 이 표에 `running` 줄을 쓰고(트랜잭션 밖, 바로 커밋), 끝나면 결과로 고친다:
-- `applied` · `failed` · `lock_timeout`(55P03, 다시 시도함) · `canceled`(57014 — statement_timeout 또는 pg_cancel_backend) ·
-- `terminated`(연결이 끊겨 `running` 으로 남은 줄을 다음 실행이 찾아 고친 것).
-- 직전 시도가 `canceled`·`terminated` 인 파일은 실행기가 스스로 다시 돌리지 않고 exit 3 으로 멈춘다 —
-- 사람이 원인을 본 뒤 `HARKROOM_MIGRATE_RETRY=<파일 이름>` 으로 다시 돌린다.
--
-- 실행기는 이 파일보다 먼저 같은 문장(`if not exists`)으로 표를 만든다 — 이 파일을 돌리는 시도부터 기록해야 해서다.
-- 그래서 이 파일은 이미 만든 표 위에서는 아무것도 하지 않는다. 새 빈 표 하나뿐이라 기존 표의 잠금은 잡지 않는다.
create table if not exists schema_migration_run (
  id bigserial primary key,
  name text not null,
  started_at timestamptz not null default clock_timestamp(),
  ended_at timestamptz,
  outcome text not null default 'running'
    check (outcome in ('running', 'applied', 'failed', 'lock_timeout', 'canceled', 'terminated')),
  sqlstate text,
  error text,
  pid integer not null default pg_backend_pid()
);
create index if not exists schema_migration_run_name_idx on schema_migration_run (name, id desc);
