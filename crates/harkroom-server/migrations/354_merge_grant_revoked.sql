-- 354 — 거둔 머지 허락의 때(`merge_grant_revoked`).
--
-- - 머지 허락(`account_grant` 의 `repo.merge`)은 거두면 줄이 지워져 흔적이 없다. 지우는 길이 여럿이라(설정 화면, `permission.revoke`, 소유자의 거절)
--   트리거가 같은 트랜잭션에서 적는다. 시킨 일의 머지 판정(`core/merge_asked_judge.rs`)이 거둔 뒤를 닫는 데만 읽는다.
-- - `security definer` 라 새 GRANT 가 늦어도 거두기가 막히지 않는다. (에이전트, 저장소)마다 마지막 때 한 줄이다.
-- - 이 파일이 돌기 전에 거둔 것은 적히지 않는다.
--
-- 쓰기 역할 GRANT(없으면 시킨 일의 머지 판정만 켜지지 않는다): grant select on merge_grant_revoked to <쓰기 역할>;
-- 롤링 배포: 옛 서버는 이 표를 모르고, 옛 서버가 거둔 것도 적힌다.
-- 되돌리기: drop trigger merge_grant_revoked on account_grant; drop function merge_grant_revoked_note(); drop table merge_grant_revoked;
create table if not exists merge_grant_revoked (
  agent_id   uuid not null,
  scope      text not null,
  revoked_at timestamptz not null,
  primary key (agent_id, scope)
);

create or replace function merge_grant_revoked_note() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  insert into merge_grant_revoked (agent_id, scope, revoked_at)
  values (old.account_id, lower(old.scope), clock_timestamp())
  on conflict (agent_id, scope) do update set revoked_at = greatest(merge_grant_revoked.revoked_at, excluded.revoked_at);
  return null;
end $$;

drop trigger if exists merge_grant_revoked on account_grant;
create trigger merge_grant_revoked after delete on account_grant
  for each row when (old.capability = 'repo.merge') execute function merge_grant_revoked_note();
