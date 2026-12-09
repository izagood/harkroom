-- H1 — 줄마다 하네스(H0 「에이전트 하나 · 하네스 여럿」 최종 시안 D1·D3, harkroom://message/34c873f7-2385-40ce-9ba3-a65ed17247e2).
-- 허용 줄 하나 = (자격, 하네스) 후보 하나. 이 판은 칸·옮기기·채우기·집합 맞춤만 한다 — **고르기·줄 상태·허용 판정은 아직
-- 이 칸을 읽지 않는다**(H2). 동작은 그대로다.
--
-- 1) `agent_exec_credential.harness` — 그 줄로 돌 하네스.
--    - 풀 줄 = 풀의 하네스(`pool_harness`).
--    - 키·로컬 줄 = 에이전트의 기본 하네스(`agent_config.harness`)가 그 줄이 허용하는 하네스(`harnesses`, 비면 제한 없음)에
--      있으면 그것, 없으면 그 줄의 첫 하네스.
--    - 이 칸을 모르는 옛 판·옛 길(넣기·로컬 심기·만들 때 심기·기기 더하기)도 비워 두면 BEFORE 트리거가 같은 규칙으로 채운다.
-- 2) 집합 저절로 맞춤(D3) — 줄의 하네스가 `agent_harness` 에 없으면 그 에이전트 집합 맨 뒤 자리에 넣고, X5b·security ① 처럼
--    비밀 부여를 정지한다(까닭 `definition_changed`). 넣기 앞에 새 하네스인지는 `agent_exec_line_new_harness` 로 앱이 보고
--    감사(`secret.grant.suspended`·`agent.harnesses.auto`)를 남긴다. 빼기는 집합을 건드리지 않는다.
-- 3) 함수는 모두 SECURITY DEFINER(search_path 고정) — 쓰기 역할에 `agent_harness`·`secret_grant` 권한이 없어도 넣기가 깨지지 않는다.
--
-- 다시 돌려도 같다 — 옮기기는 칸이 빈 줄만 채운다.
-- 쓰기 역할 GRANT(없으면 앱이 새 하네스 감사만 남기지 못한다 — 넣기·정지는 그대로):
--   grant execute on function agent_exec_line_new_harness(uuid, uuid) to <쓰기 역할>;

alter table agent_exec_credential
  add column if not exists harness text check (harness is null or char_length(harness) between 1 and 32);

create or replace function agent_exec_line_harness(p_agent uuid, p_cred uuid) returns text
language sql stable security definer set search_path = public, pg_temp as $$
  select case
           when c.kind = 'pool' then c.pool_harness
           when cardinality(c.harnesses) = 0 or g.harness = any(c.harnesses) then g.harness
           else c.harnesses[1]
         end
    from exec_credential c
    left join agent_config g on g.account_id = p_agent
   where c.id = p_cred
$$;
revoke execute on function agent_exec_line_harness(uuid, uuid) from public;

-- 넣으려는 줄의 하네스가 그 에이전트 집합에 아직 없으면 그 이름, 있으면 null. 집합이 비면 기본 하네스 하나로 본다(244 `list` 와 같음).
create or replace function agent_exec_line_new_harness(p_agent uuid, p_cred uuid) returns text
language sql stable security definer set search_path = public, pg_temp as $$
  select h
    from (select coalesce(
                   (select a.harness from agent_exec_credential a
                     where a.agent_id = p_agent and a.credential_id = p_cred),
                   agent_exec_line_harness(p_agent, p_cred)) as h) t
   where h is not null
     and not exists (select 1 from agent_harness x where x.agent_id = p_agent and x.harness = t.h)
     and not (not exists (select 1 from agent_harness x where x.agent_id = p_agent)
              and exists (select 1 from agent_config g where g.account_id = p_agent and g.harness = t.h))
$$;
revoke execute on function agent_exec_line_new_harness(uuid, uuid) from public;

create or replace function agent_exec_credential_harness_fill() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if new.harness is null then
    new.harness := agent_exec_line_harness(new.agent_id, new.credential_id);
  end if;
  return new;
end $$;
revoke execute on function agent_exec_credential_harness_fill() from public;

drop trigger if exists agent_exec_credential_harness_fill on agent_exec_credential;
create trigger agent_exec_credential_harness_fill before insert or update of harness on agent_exec_credential
  for each row execute function agent_exec_credential_harness_fill();

-- 옮기기 — 칸이 빈 줄만. 집합 맞춤 트리거를 세우기 **앞에** 돈다: 옮기기로 집합·부여가 바뀌지 않는다(배포만으로 부여가
-- 정지되지 않게). 옛 키 줄이 기본 하네스 밖만 허용해 다른 하네스로 채워진 줄은 집합에 없다 — 그 줄은 지금도 `allowed` 거짓이고,
-- 판정을 줄 하네스로 옮기는 H2 가 집합 밖 줄을 어떻게 볼지 정한다.
update agent_exec_credential a
   set harness = agent_exec_line_harness(a.agent_id, a.credential_id)
 where a.harness is null;

create or replace function agent_exec_credential_harness_sync() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
declare
  nxt integer;
begin
  if new.harness is null then
    return null;
  end if;
  if tg_op = 'UPDATE' and new.harness is not distinct from old.harness then
    return null;
  end if;
  if exists (select 1 from agent_harness x where x.agent_id = new.agent_id and x.harness = new.harness) then
    return null;
  end if;
  -- 집합이 비어 있으면 기본 하네스가 자리 1 이다(244 트리거가 보통 세워 둔다).
  if not exists (select 1 from agent_harness x where x.agent_id = new.agent_id) then
    insert into agent_harness (agent_id, harness, position)
    select g.account_id, g.harness, 1 from agent_config g where g.account_id = new.agent_id
    on conflict do nothing;
    if exists (select 1 from agent_harness x where x.agent_id = new.agent_id and x.harness = new.harness) then
      return null;
    end if;
  end if;
  select coalesce(max(position), 0) + 1 into nxt from agent_harness where agent_id = new.agent_id;
  if nxt > 16 then
    return null;
  end if;
  insert into agent_harness (agent_id, harness, position) values (new.agent_id, new.harness, nxt)
  on conflict do nothing;
  -- X5b·security ① — 하네스를 더하면 정의 변경이다(샌드박스·설정 읽기가 다르다). 같은 tx 에서 비밀 부여를 정지한다.
  update secret_grant set suspended_at = now(), suspend_reason = 'definition_changed'
   where agent_id = new.agent_id and suspended_at is null;
  return null;
end $$;
revoke execute on function agent_exec_credential_harness_sync() from public;

drop trigger if exists agent_exec_credential_harness_sync on agent_exec_credential;
create trigger agent_exec_credential_harness_sync after insert or update of harness on agent_exec_credential
  for each row execute function agent_exec_credential_harness_sync();

