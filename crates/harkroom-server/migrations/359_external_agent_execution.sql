-- 실행 방식 — 에이전트를 오퍼레이터가 돌리나(`operator`, 지금까지 전부) 바깥 서비스가 돌리나(`external`).
-- 외부 실행 에이전트는 소유자만 부르고 자격·형제 신뢰를 갖지 않는다. 그 모양을 표의 제약으로 강제한다.
-- agent_config 는 에이전트마다 한 줄인 작은 표라 제약을 바로 검증한다. 다른 표의 잠금은 이 파일에서 잡지 않는다.
alter table agent_config
  add column execution text not null default 'operator'
    constraint agent_config_execution_check check (execution in ('operator', 'external'));
alter table agent_config
  add constraint agent_config_external_closed check (
    execution = 'operator'
    or (invoke_scope = 'owner' and credential_scope = 'none' and not trust_siblings)
  );

-- 판정하는 쪽이 표의 읽기 권한 없이도 물을 수 있게 정의자 권한으로 둔다(참·거짓 하나만 준다).
create function is_external_agent(p_account uuid) returns boolean
language sql stable security definer set search_path = pg_catalog, public, pg_temp as $$
  select exists (select 1 from public.agent_config c where c.account_id = p_account and c.execution = 'external');
$$;

-- 실행 방식은 만들 때 한 번 정한다. 외부 실행이면 소유자도 못 바꾼다.
create function external_agent_fixed() returns trigger
language plpgsql set search_path = pg_catalog, public, pg_temp as $$
begin
  if new.execution is distinct from old.execution
     or (old.execution = 'external' and new.owner_account_id is distinct from old.owner_account_id) then
    raise exception 'external_agent_fixed' using errcode = '23514';
  end if;
  return new;
end;
$$;
create trigger external_agent_fixed before update on agent_config
  for each row execute function external_agent_fixed();
