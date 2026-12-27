-- 스위치 표(SW2 — 「시험 요청으로 재고 저절로 켬」 장치의 값 자리).
--
-- 서버 스위치의 값은 지금까지 env 하나였다(파드를 다시 띄워야 바뀐다). 이 표의 줄은 env 를 이긴다: 서버는 이 표를 프로세스 안
-- 사본으로 쥐고(기동 때 · 30초마다 · 아래 알림이 올 때 다시 읽는다) 스위치 등록부(`core/switches.rs`)의 읽기 함수가
-- 표 → env → 기본값 차례로 답한다. 표가 비어 있으면 동작은 env 만 읽던 때와 같다.
-- - 등록부에 없는 키의 줄, 그 스위치가 받는 값이 아닌 글자의 줄은 서버가 읽을 때 버린다(없는 줄과 같다).
-- - 되돌리기 = 줄 지우기(env·기본값으로 돌아간다).
-- - `scope` 는 지금 `all`(전체) 하나다. 시험 범위(시험 계정에게만)는 뒤 판이 칸과 값을 더한다 — 서버는 `all` 줄만 읽는다.
-- - 이 판의 서버는 이 표에 **쓰지 않는다**(쓰는 길은 뒤 판).
--
-- GRANT: 읽기 역할에 `select on switch_value`(읽기 역할이 pg_read_all_data 면 따로 줄 것이 없다). 없으면 기동 로그에
-- `switch table off — env only` 한 줄이 남고 스위치는 env 만으로 돈다. 쓰기 역할에는 이 판에서 줄 것이 없다.
create table switch_value (
  key text not null check (key ~ '^HARKROOM_[A-Z0-9_]{1,80}$'),
  scope text not null default 'all' check (scope = 'all'),
  value text not null check (length(value) between 1 and 64),
  updated_at timestamptz not null default now(),
  -- 누가 적었나(사람·에이전트 계정). 서버 판정기가 적으면 비어 있다. 계정이 지워져도 줄은 남는다.
  updated_by uuid references account(id) on delete set null,
  primary key (key, scope)
);
create index switch_value_updated_by on switch_value (updated_by) where updated_by is not null;

-- 줄이 들어가거나 바뀌거나 지워지면 키만 알린다. 듣는 쪽은 payload 를 믿지 않고 표를 다시 읽는다.
create function switch_value_notify() returns trigger
language plpgsql as $$
begin
  perform pg_notify('harkroom_switch', coalesce(new.key, old.key));
  return null;
end;
$$;
create trigger switch_value_notify
  after insert or update or delete on switch_value
  for each row execute function switch_value_notify();
