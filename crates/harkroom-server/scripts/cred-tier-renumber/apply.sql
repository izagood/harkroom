-- P3(s46) D7 — 단계 다시 매기기 **적용**. 마이그레이션이 아니다 — dry-run.sql 표를 소유자가 확인한 뒤 사람이 한 번 돌린다.
-- 정렬 키는 dry-run.sql 과 같다. 기본 줄은 에이전트당 하나라(부분 유일 색인) 먼저 내리고 다시 세운다.
-- 바뀐 에이전트마다 감사 한 줄(전/후 단계)을 남긴다. 다시 돌려도 결과가 같다(이미 1..n 이면 바뀌는 줄 없음).
begin;
select pg_advisory_xact_lock(hashtextextended('exec-allow:renumber', 0));
create temporary table p3_renumber on commit drop as
select a.agent_id, a.credential_id, a.tier as old_tier, a.position as old_position, a.is_default as old_default,
       dense_rank() over (partition by a.agent_id order by a.tier)::smallint as new_tier,
       (row_number() over (partition by a.agent_id
                           order by a.tier, a.position, a.is_default desc, a.added_at, a.credential_id) - 1)::integer as new_position
  from agent_exec_credential a;
insert into audit_log (actor_id, action, target, detail)
select null, 'exec.credential.tiers_renumber', r.agent_id::text,
       jsonb_build_object('lines', jsonb_agg(jsonb_build_object(
         'credentialId', r.credential_id, 'tier', jsonb_build_array(r.old_tier, r.new_tier),
         'position', jsonb_build_array(r.old_position, r.new_position)) order by r.new_position))
  from p3_renumber r
 group by r.agent_id
having bool_or(r.old_tier <> r.new_tier or r.old_position <> r.new_position
               or r.old_default <> (r.new_position = 0));
update agent_exec_credential a set is_default = false
  from p3_renumber r
 where a.agent_id = r.agent_id and a.credential_id = r.credential_id and a.is_default and r.new_position <> 0;
update agent_exec_credential a
   set tier = r.new_tier, position = r.new_position, is_default = (r.new_position = 0)
  from p3_renumber r
 where a.agent_id = r.agent_id and a.credential_id = r.credential_id
   and (a.tier <> r.new_tier or a.position <> r.new_position or a.is_default <> (r.new_position = 0));
commit;
