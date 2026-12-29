-- API 키 줄을 **사람이 고른 기기에서만** 쓴다. 고른 기기는 `agent_exec_credential_device`(migration 298)에 적혀 있고, 이 판부터
-- 자격 고르기와 키 꺼내기가 그 표를 읽는다. 좁히기만 한다 — 부여(`secret_grant`)·기기 판정은 그대로 따로 지나야 한다.
--
-- - `devices_open` = 이 판 앞부터 있던 키 줄인데 쓸 기기를 아직 안 골랐다. 고를 때까지 전처럼 돈다. 기기를 고르면 거짓이 되고
--   다시 참이 되지 않는다(코드에 참으로 쓰는 길이 없다). 새 줄은 거짓이라 기기를 고르기 전에는 어느 기기에서도 쓰지 않는다.
-- - 산 기기가 적힌 키 줄은 바로 그 기기로 좁혀진다. 적힌 기기가 모두 폐기된 줄은 안 고른 줄로 본다(이 판을 올릴 때 한 번만).
-- - 키가 아닌 줄(구독 풀·기기 로그인)은 이 칸을 읽지 않는다.
--
-- 역할: 읽기 함수 둘은 SECURITY DEFINER(search_path 고정, 234 와 같은 판단)라 쓰기 역할에 새 GRANT 없이 돈다. 기기 목록 바꾸기만
-- `delete on agent_exec_credential_device` 가 더 필요하다. 없으면 그 길만 안 붙는다.
-- 롤링 배포: 옛 서버는 새 칸을 모른 채 그대로 돈다. 그 사이 옛 서버가 넣은 키 줄은 기기를 고른 뒤 쓰인다.
-- 되돌리기: drop function exec_key_secret_blocked(uuid, uuid, uuid); drop function exec_key_devices(uuid, uuid);
--           alter table agent_exec_credential drop column devices_open;
alter table agent_exec_credential add column if not exists devices_open boolean not null default false;

update agent_exec_credential x set devices_open = true
  from exec_credential c
 where c.id = x.credential_id and c.kind = 'key'
   and not exists (select 1 from agent_exec_credential_device d join operator o on o.id = d.operator_id
                    where d.agent_id = x.agent_id and d.credential_id = x.credential_id and o.revoked_at is null);

-- 그 키 줄을 쓸 기기. null = 아직 안 고른 옛 줄(전처럼) · 빈 배열 = 쓸 기기가 없다(줄이 없을 때도 같다).
-- 폐기된 기기와 지금 에이전트 주인의 것이 아닌 기기는 뺀다.
create or replace function exec_key_devices(p_agent uuid, p_credential uuid) returns uuid[]
language sql stable security definer set search_path = public, pg_temp as $$
  select case when exists (select 1 from agent_exec_credential x
                            where x.agent_id = p_agent and x.credential_id = p_credential and x.devices_open)
              then null
              else array(select d.operator_id
                           from agent_exec_credential_device d
                           join operator o on o.id = d.operator_id and o.revoked_at is null
                           join agent_config g on g.account_id = d.agent_id and g.owner_account_id = o.owner_account_id
                          where d.agent_id = p_agent and d.credential_id = p_credential
                          order by d.operator_id) end
$$;

-- 그 비밀이 이 에이전트의 키 줄에 이어져 있는데, 그 줄 가운데 이 기기에서 쓸 수 있는 것이 하나도 없나.
create or replace function exec_key_secret_blocked(p_agent uuid, p_secret uuid, p_operator uuid) returns boolean
language sql stable security definer set search_path = public, pg_temp as $$
  select coalesce(bool_and(not coalesce(p_operator = any (exec_key_devices(x.agent_id, x.credential_id)), true)), false)
    from agent_exec_credential x
    join exec_credential c on c.id = x.credential_id and c.kind = 'key'
    join exec_key_link k on k.id = c.key_link_id
   where x.agent_id = p_agent and k.secret_id = p_secret
$$;
