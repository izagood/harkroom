-- 외부 실행 에이전트(359)가 들어가면 안 되는 표 — 기기 배정·자격·팀·명단·비밀·권한·토큰. 라우트가 빠뜨린 길까지 여기서 막는다.
-- 트리거 만들기는 표마다 짧은 잠금만 잡고 줄을 훑지 않는다. 보통 에이전트의 쓰기에는 고유 키 조회 한 번이 더해진다.
create function refuse_external_agent() returns trigger
language plpgsql set search_path = pg_catalog, public, pg_temp as $$
begin
  if public.is_external_agent((to_jsonb(new) ->> tg_argv[0])::uuid) then
    raise exception 'external_agent_unsupported' using errcode = '23514';
  end if;
  return new;
end;
$$;
create trigger no_external before insert or update on agent_assignment
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on agent_operator_allow
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on agent_exec_credential
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on agent_team_member
  for each row execute function refuse_external_agent('agent_account_id');
create trigger no_external before insert or update on agent_invoker
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on agent_use_grant
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on agent_owner_delegate
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external_delegate before insert or update on agent_owner_delegate
  for each row execute function refuse_external_agent('delegate_id');
create trigger no_external before insert or update on agent_mcp_server
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on agent_role
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on secret_grant
  for each row execute function refuse_external_agent('agent_id');
create trigger no_external before insert or update on account_grant
  for each row execute function refuse_external_agent('account_id');
-- 이미 있던 토큰을 거두는 수정은 막지 않는다.
create trigger no_external before insert on pat
  for each row execute function refuse_external_agent('account_id');
