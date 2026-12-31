-- 340 — 내 기기들의 AI 구독 사용량을 한곳에서 본다(소유자 결정 2026-12-31).
--
-- - `provider_usage`: (풀, 기기, 그 기기의 계정 자리)마다 **마지막 값 하나**. 이력이 아니다. 7일이 지나면 지운다(`loops::provider_usage`).
--   7일은 받은 때가 아니라 **읽은 때**(`read_at`)부터 센다. 한 번도 못 읽은 계정은 처음 받은 때(`first_seen_at`)부터다.
-- - `label`(팀 이름이나 메일)은 이 표와 본인에게 주는 응답에만 있다. 로그·감사·이벤트에 싣지 않는다. 백업에서는 이 표의 내용을 빼기를 권한다
--   (`pg_dump --exclude-table-data=provider_usage`). 다시 재면 생기는 값이다.
-- - `same_key`: 「같은 구독인가」만 견주는 값. 기기가 보낸 값을 서버 키와 주인 id 로 한 번 더 섞은 것이다. 받은 값은 저장하지 않는다.
-- - `ignore_read_until`: 같은 자리에 다른 계정이 로그인했을 때, 앞 계정에서 읽은 값을 새 계정 값으로 다시 받지 않게 하는 경계.
-- - 「그 기기에 그 풀이 있음」 줄(`credential_presence`)에 묶여 있어 풀을 지우거나 기기에서 빼면 같이 지워진다.
-- - `operator.usage_upload`: 기기마다의 「사용량 올리기」. 기본 켬. 끄면 서버도 받지 않는다.
--
-- 지우기는 트리거가 한다 — 기기 폐기(기기 삭제·다시 등록하며 교체·계정 삭제)와 끄기가 모두 `operator` 줄을 고치므로, 길마다 지우는
-- 문장을 두지 않아도 같은 트랜잭션에서 지워진다. 롤링 배포 중의 옛 서버가 폐기해도 같다. `security definer` 라 새 GRANT 가 늦어도
-- 기기 폐기가 막히지 않는다.
--
-- 쓰기 역할 GRANT(없으면 이 기능만 꺼진다):
--   grant select, insert, update, delete on provider_usage to <쓰기 역할>;
-- 되돌리기: 서버만 앞 판으로 돌리면 된다. 남은 줄은 앞 판이 읽지도 지우지도 않으니 `truncate provider_usage` 를 권한다.

alter table operator add column if not exists usage_upload boolean not null default true;

create table if not exists provider_usage (
  credential_id     uuid not null,
  operator_id       uuid not null,
  account_ref       text not null check (account_ref ~ '^[A-Za-z0-9._-]{1,64}$'),
  label             text check (char_length(label) between 1 and 120),
  same_key          text check (same_key ~ '^[0-9a-f]{64}$'),
  limits            jsonb not null default '{}'::jsonb check (jsonb_typeof(limits) = 'object'),
  failure           text check (char_length(failure) <= 32),
  read_at           timestamptz,
  ignore_read_until timestamptz,
  first_seen_at     timestamptz not null default now(),
  reported_at       timestamptz not null default now(),
  primary key (credential_id, operator_id, account_ref),
  foreign key (credential_id, operator_id)
    references credential_presence (credential_id, operator_id) on delete cascade
);
create index if not exists provider_usage_operator_idx on provider_usage (operator_id);

create or replace function provider_usage_forget_device() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if new.revoked_at is not null
     or not new.usage_upload
     or new.owner_account_id is distinct from old.owner_account_id then
    delete from provider_usage where operator_id = new.id;
  end if;
  return null;
end $$;

drop trigger if exists provider_usage_forget_device on operator;
create trigger provider_usage_forget_device
  after update of revoked_at, usage_upload, owner_account_id on operator
  for each row execute function provider_usage_forget_device();
