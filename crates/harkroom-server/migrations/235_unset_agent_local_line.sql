-- AG2 — 실행 자격을 **한 번도 설정하지 않은** 에이전트를 「기기 로그인」(로컬) 1번 줄 + 「설정함」 표지로 옮긴다.
--
-- - 지금까지 그런 에이전트는 허용 목록이 비어 있고 표지도 없어 「미설정 = 로컬로 돈다」로 읽혔다. 이 마이그레이션은 같은 뜻을
--   목록에 적는다: 로컬 줄 하나(맨 앞 `position 0`, 기본 `is_default`) + 표지. 넣은 사람은 그 에이전트의 소유자다(없으면 비움).
-- - **동작은 그대로다.** 새 스레드는 기본 줄 = 로컬로 풀리고, 로컬에 고정된 스레드는 그 줄이 목록에 있어 그대로 허용된다.
--   다른 줄에 고정돼 있던 스레드는 전에도 목록에 없어 막혔고 지금도 막힌다.
-- - 옮기는 것은 **표지도 없고 허용 줄도 없는** 에이전트뿐이다. 설정한 적이 있는 에이전트(표지 있음 — 목록이 비었어도)는
--   건드리지 않는다: 「설정했는데 비었음」은 막힘이어야 한다.
-- - 로컬 줄(205 가 심은 한 줄)이 없는 DB 에서는 아무것도 하지 않는다 — 줄 없이 표지만 서면 막힘이 된다.
-- - 표·칸을 바꾸지 않는다(줄만 넣는다). 다시 돌려도 같다 — 한 번 옮긴 에이전트는 표지가 있어 대상에서 빠진다.
-- - 앞선 서버 판이 판올림 도중 만든 에이전트는 미설정으로 남을 수 있다 — 그 갈래(미설정 = 로컬)는 코드에 그대로 있다.
-- - 쓰기 역할 GRANT: 새로 줄 것 없음.
with unset as (
  select a.id as agent_id, g.owner_account_id
    from account a
    left join agent_config g on g.account_id = a.id
   where a.kind = 'agent'
     and not exists (select 1 from agent_exec_credential_set s where s.agent_id = a.id)
     and not exists (select 1 from agent_exec_credential p where p.agent_id = a.id)
), put as (
  insert into agent_exec_credential (agent_id, credential_id, is_default, added_by, position)
  select u.agent_id, c.id, true, u.owner_account_id, 0
    from unset u, exec_credential c
   where c.kind = 'local'
  on conflict do nothing
  returning agent_id
)
insert into agent_exec_credential_set (agent_id, set_by)
select u.agent_id, u.owner_account_id
  from unset u
 where exists (select 1 from put p where p.agent_id = u.agent_id)
on conflict (agent_id) do nothing;
