-- 345 — API 키별·모델별 토큰 사용량(소유자 결정 2026-12-31).
--
-- - `key_usage`: (키 연결, 키 주인, 날, 모델)마다 합계 한 줄. 날은 그 턴이 **시작한** 한국 날짜다. 모델 이름을 모르면 빈 글자다.
-- - `key_usage_day`: (키 연결, 키 주인, 날)마다 턴 수. `turns` 는 토큰을 쓴 턴, `reported` 는 토큰 기록이 온 턴(0 도 센다)이다.
--   한 턴이 모델 둘을 쓰면 모델 줄 둘에 다 세이므로 키 전체의 턴 수는 모델 줄의 합이 아니라 이 표에 있다.
-- - `key_usage_seen`: 같은 보고·같은 턴을 두 번 세지 않게 하는 표지. 3일만 둔다.
-- - `key_usage_cursor`: `measure_event` 를 어디까지 접어 넣었는지. 한 줄뿐이다. 90일 전에서 시작하므로 지난 값도 같은 길로 채워진다.
--   큰 읽기는 이 파일이 아니라 `loops::key_usage` 가 기간을 나눠 한다.
-- - 키 연결에 외래 키를 걸지 않는다 — 키를 지워도 그 기록은 90일 동안 주인에게 「지운 키」로 남는다. 대신 주인을 줄마다 적어 둔다.
--   키 연결 이름은 적지 않는다(읽을 때 연결에서 가져온다). 키 값도 해시도 없다.
-- - 계정 삭제는 줄을 지우지 않고 표시만 하므로 트리거가 같은 트랜잭션에서 지운다. `security definer` 라 새 GRANT 가 늦어도 계정 삭제가
--   막히지 않는다.
--
-- 쓰기 역할 GRANT(없으면 이 기능만 꺼진다):
--   grant select, insert, update, delete on key_usage, key_usage_day to <쓰기 역할>;
--   grant select, insert, delete on key_usage_seen to <쓰기 역할>;
--   grant select, update on key_usage_cursor to <쓰기 역할>;
--   grant select (id, kind, account_id, detail, created_at) on measure_event to <쓰기 역할>;   -- 표 단위 SELECT 가 이미 있으면 없어도 된다
-- 되돌리기: 서버만 앞 판으로 돌리면 된다. 앞 판은 이 표들을 읽지도 지우지도 않으니 오래 둘 것이면 `truncate key_usage, key_usage_day, key_usage_seen`.

create table if not exists key_usage (
  credential_id    uuid not null,
  owner_account_id uuid not null references account(id) on delete cascade,
  day              date not null,
  model            text not null default '' check (char_length(model) <= 120),
  input            bigint not null default 0 check (input >= 0),
  output           bigint not null default 0 check (output >= 0),
  cache_read       bigint not null default 0 check (cache_read >= 0),
  cache_write      bigint not null default 0 check (cache_write >= 0),
  turns            integer not null default 0 check (turns >= 0),
  last_used_at     timestamptz not null,
  primary key (owner_account_id, credential_id, day, model)
);
create index if not exists key_usage_day_idx on key_usage (day);

create table if not exists key_usage_day (
  credential_id    uuid not null,
  owner_account_id uuid not null references account(id) on delete cascade,
  day              date not null,
  turns            integer not null default 0 check (turns >= 0),
  reported         integer not null default 0 check (reported >= 0),
  primary key (owner_account_id, credential_id, day)
);
create index if not exists key_usage_day_day_idx on key_usage_day (day);

create table if not exists key_usage_seen (
  agent_id uuid not null,
  ref      uuid not null,
  part     text not null check (char_length(part) <= 130),
  seen_at  timestamptz not null default now(),
  primary key (agent_id, ref, part)
);
create index if not exists key_usage_seen_at_idx on key_usage_seen (seen_at);

create table if not exists key_usage_cursor (
  only_one boolean primary key default true check (only_one),
  upto     timestamptz not null
);
insert into key_usage_cursor (upto) values (now() - interval '90 days') on conflict do nothing;

create or replace function key_usage_forget_account() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  delete from key_usage where owner_account_id = new.id;
  delete from key_usage_day where owner_account_id = new.id;
  return null;
end $$;

drop trigger if exists key_usage_forget_account on account;
create trigger key_usage_forget_account
  after update of deleted_at on account
  for each row when (new.deleted_at is not null)
  execute function key_usage_forget_account();
