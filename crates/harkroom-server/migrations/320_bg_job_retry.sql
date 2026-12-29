-- 기억 정리 회차가 기기·로그인·한도 문제로 실패하면 그날 한 번만 더 넣는다.
--
-- contract: 옛 코드가 쓰는 것을 빼는 것은 유일 제약 (account_id, kind, day) 하나다. 롤링 사이 옛 파드의 넣기
-- (`on conflict (account_id, kind, day)`)는 42P10 으로 실패하고 로그만 남는다 — 넣기는 10분(매일 정리)·1시간(증류·구조 정리)마다
-- 다시 돌아 새 파드가 그날 것을 넣는다. 이 마이그레이션 뒤에 서버를 옛 판으로 되돌리면 새 회차가 서지 않는다(아래 되돌리기).
--
-- - 재시도는 **새 줄(새 id)** 이다. 러너가 아는 것은 회차 id 뿐이라, 같은 줄을 다시 대기로 돌리면 늦게 끝난 첫 시도의
--   `bg.complete`·기억 쓰기가 두 번째 시도의 것으로 받아들여진다. 새 줄이면 첫 id 는 끝난 채라 둘 다 거절된다.
-- - retry_of: 어느 실패를 다시 하는가. 유일 색인이라 실패 하나에 재시도 하나, 재시도의 실패는 다시 넣지 않는다.
-- - retry_at: 그 전에는 아무도 못 집는다. 죽은 첫 시도가 쥔 정리 임대(`memory.lease`, 회차는 길어야 15분)가 풀리기 전에 집으면
--   재시도가 「다른 턴이 정리 중」으로 아무것도 안 하고 끝난다.
-- - claimed_by: 회차를 집은 기기(operator.id). 집는 트랜잭션의 설정값을 트리거가 적는다 — 쓰기 역할에 칸 GRANT 가 늘지 않는다.
-- - avoid_operator·avoid_until: 실패한 기기는 이때까지 못 집는다. 다른 기기는 retry_at 뒤 바로 집는다. 기기가 하나뿐이면 이때 뒤에 집는다.
--   한도는 5시간(가장 짧은 구독 한도 창), 그 밖은 1시간.
-- - 회차 글로 도는 회차(message_id 있음, 233)는 넣지 않는다 — 회차 글을 새로 세워야 하고, 그 길은 아직 생산자가 쓰지 않는다.
--
-- GRANT: 없다(함수는 SECURITY DEFINER, 233 과 같은 판단).
-- 잠금: bg_job 에 ACCESS EXCLUSIVE 를 잠깐(null 칸 더하기·색인). 에이전트마다 하루 몇 줄인 작은 표다.
-- 되돌리기: drop trigger bg_job_retry on bg_job; drop trigger bg_job_claimed_by on bg_job; drop function bg_job_retry_on_fail();
--   drop function bg_job_note_claimer(); delete from bg_job where retry_of is not null; drop index bg_job_first_uniq;
--   alter table bg_job drop column retry_of, drop column retry_at, drop column claimed_by, drop column avoid_operator, drop column avoid_until,
--   add constraint bg_job_account_id_kind_day_key unique (account_id, kind, day);

alter table bg_job
  add column retry_of       uuid null references bg_job(id) on delete cascade,
  add column retry_at       timestamptz null,
  add column claimed_by     uuid null,
  add column avoid_operator uuid null,
  add column avoid_until    timestamptz null;

alter table bg_job drop constraint bg_job_account_id_kind_day_key;
create unique index bg_job_first_uniq on bg_job (account_id, kind, day) where retry_of is null;
create unique index bg_job_retry_uniq on bg_job (retry_of) where retry_of is not null;

create function bg_job_note_claimer() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  new.claimed_by := nullif(current_setting('harkroom.bg_claim_operator', true), '')::uuid;
  return new;
end $$;
create trigger bg_job_claimed_by before update of status on bg_job
  for each row when (old.status = 'queued' and new.status = 'running')
  execute function bg_job_note_claimer();

-- 다시 하면 달라질 수 있는 실패만. 코드는 러너 `bg_tick.rs` 의 고정 낱말과 sweep 의 `timeout` 이다. 모르는 코드는 다시 하지 않는다.
create function bg_job_retry_on_fail() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if new.error in ('timeout', 'stopped', 'runner', 'quota')
     or new.error ~ '^exit [^ ]+ \((limit|login|overloaded|network)\)$' then
    insert into bg_job (account_id, kind, day, input, not_before, retry_of, retry_at, avoid_operator, avoid_until)
    values (new.account_id, new.kind, new.day, new.input, new.not_before, new.id, now() + interval '15 minutes', new.claimed_by,
            now() + case when new.error = 'quota' or new.error like '%(limit)' then interval '5 hours' else interval '1 hour' end)
    on conflict do nothing;
  end if;
  return null;
end $$;
create trigger bg_job_retry after update of status on bg_job
  for each row when (old.status = 'running' and new.status in ('failed', 'skipped')
                     and new.retry_of is null and new.message_id is null)
  execute function bg_job_retry_on_fail();

revoke execute on function bg_job_note_claimer() from public;
revoke execute on function bg_job_retry_on_fail() from public;
