-- P3(s46) D7 — 단계 다시 매기기 **전/후 표** (읽기만 한다, 아무것도 바꾸지 않는다).
-- 에이전트마다 (단계, 자리, 기본, 넣은 때, id) 순으로 세우고, 같은 단계를 한 그룹으로 1..n 다시 매긴다.
-- 자리(position)도 그 순서로 0.. 다시 적고 맨 앞 줄이 기본이 된다(X7 단계 쓰기와 같다).
-- `first_changed` 가 참인 에이전트는 **맨 앞 줄(지금 기본)이 바뀐다** — CRED_TIER 가 꺼진 테넌트에서 고르는 줄이 바뀌는 에이전트다.
-- 적용은 apply.sql (소유자 확인 뒤).
with r as (
  select a.agent_id, a.credential_id, a.tier as old_tier, a.position as old_position, a.is_default as old_default,
         dense_rank() over (partition by a.agent_id order by a.tier) as new_tier,
         (row_number() over (partition by a.agent_id
                             order by a.tier, a.position, a.is_default desc, a.added_at, a.credential_id) - 1)::integer as new_position,
         (row_number() over (partition by a.agent_id
                             order by a.position, a.is_default desc, a.added_at, a.credential_id) - 1)::integer as old_rank
    from agent_exec_credential a
), f as (
  select agent_id,
         max(credential_id::text) filter (where old_rank = 0) as old_first,
         max(credential_id::text) filter (where new_position = 0) as new_first
    from r group by agent_id
)
select ac.handle as agent, r.agent_id::text as agent_id, r.credential_id::text as credential_id, c.kind,
       r.old_tier, r.old_position, r.old_default,
       r.new_tier::integer as new_tier, r.new_position, (r.new_position = 0) as new_default,
       (r.old_tier <> r.new_tier or r.old_rank <> r.new_position) as changed,
       (f.old_first is distinct from f.new_first) as first_changed
  from r
  join f on f.agent_id = r.agent_id
  join account ac on ac.id = r.agent_id
  join exec_credential c on c.id = r.credential_id
 order by ac.handle, r.new_position
