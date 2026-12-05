-- 정리(bg) 회차를 보통 턴으로 돌리는 서버 틀(R1, 소유자 결정 2026-12-05 — D1 숨은 시스템 채널 · D3 서버가 닫음 · D4 매일 새 스레드).
--
-- 지금까지 회차는 러너가 `bg.claim` 으로 집고 `bg.complete` 로 닫았다. 그 길은 claude 하네스·lane 아닌 러너만 탄다.
-- 이제 회차마다 에이전트의 **시스템 채널**에 뿌리 글을 세우고 inbox(reason 'bg_round')를 넣는다 — 러너는 멘션 턴과
-- 같은 길(턴 임대·하네스 7개)로 돈다. 이 마이그는 틀만 깐다: 생산자는 아직 `bg_round_open` 을 부르지 않는다(R4).
--
-- - channel.system_for: 이 채널의 주인 에이전트(에이전트당 하나). 사람 화면은 이 칸이 있는 채널을 숨긴다(R6).
-- - bg_job.message_id: 회차 글(스레드 뿌리). cause 헤더가 이 글이면 서버가 그 요청을 회차로 다룬다(허용 목록·쓰기 상한·run_id).
-- - 상태는 트리거가 옮긴다(하네스와 무관):
--     임대 발급(cause = 회차 글)        → running(claimed_at)
--     회차 스레드에 그 에이전트의 report → done(summary = 그 글 앞 500자)
--     보고 없이 임대 끝남               → failed('no_result')
--     어떤 끝이든                        → 회차 글의 inbox 행 읽음(늦게 켠 러너가 지난 회차를 돌지 않게)
--   15분 넘김(timeout)·24시간 만료(expired)는 지금 sweep(`loops::bg`) 그대로다 — 그 갱신도 위 끝 트리거를 탄다.
--
-- 역할: 함수·트리거 함수는 SECURITY DEFINER(search_path 고정, 197 판례). 쓰기·읽기 역할에 새 GRANT 를 주지 않아도
-- 임대 발급·글 쓰기·sweep 이 회차 상태를 옮긴다. 회차 찾기(`bg_round_job`)도 함수라 bg_job 칸 GRANT 가 늘지 않는다.
-- 회차 글 세우기(`bg_round_open`)는 PUBLIC 에서 거둔다 — 생산자를 켜는 R4 에서 그 역할에 EXECUTE 를 준다.

alter table channel add column system_for uuid null references account(id) on delete cascade;
create unique index channel_system_for_uniq on channel (system_for) where system_for is not null;

alter table bg_job add column message_id uuid null references message(id) on delete set null;
create unique index bg_job_message_uniq on bg_job (message_id) where message_id is not null;

alter table inbox drop constraint inbox_reason_check;
alter table inbox add constraint inbox_reason_check
  check (reason in ('mention', 'thread_reply', 'dm', 'wake', 'ask_answered', 'ask_closed',
                    'team_mention', 'team_delegated', 'delegation_done', 'delegation_followup',
                    'delegation_update', 'ui_action', 'bg_round'));

-- 회차 글을 세운다: 시스템 채널(없으면 만든다, 멤버 = 에이전트·소유자) → 뿌리 글(kind system, lane work) → inbox.
-- meta.bgRound 에 회차 id·종류·날·입력을 싣는다 — 러너가 bg.claim 없이 이 글만 보고 지금 bg 프롬프트를 짓는다(R3).
-- 이미 글이 있으면 그 글 id 를 돌려준다(멱등). queued 가 아닌 회차는 세우지 않는다(null).
create function bg_round_open(p_job uuid) returns uuid
language plpgsql security definer set search_path = public, pg_temp as $$
declare
  j bg_job%rowtype;
  ch uuid;
  owner uuid;
  msg uuid;
begin
  select * into j from bg_job where id = p_job for update;
  if not found or j.status <> 'queued' then
    return null;
  end if;
  if j.message_id is not null then
    return j.message_id;
  end if;
  perform pg_advisory_xact_lock(hashtext('bg_round_channel:' || j.account_id::text));
  select id into ch from channel where system_for = j.account_id;
  if ch is null then
    insert into channel (name, kind, visibility, system_for, created_by)
    values (null, 'standard', 'private', j.account_id, j.account_id)
    returning id into ch;
  end if;
  insert into channel_member (channel_id, account_id) values (ch, j.account_id) on conflict do nothing;
  select owner_account_id into owner from agent_config where account_id = j.account_id;
  if owner is not null then
    insert into channel_member (channel_id, account_id) values (ch, owner) on conflict do nothing;
  end if;
  insert into message (channel_id, author_id, body, kind, lane, meta)
  values (ch, j.account_id,
          '기억 정리 회차 ' || to_char(j.day, 'YYYY-MM-DD') || ' (' || j.kind || ')',
          'system', 'work',
          jsonb_build_object('bgRound', jsonb_build_object('jobId', j.id, 'kind', j.kind, 'day', j.day, 'input', j.input)))
  returning id into msg;
  update bg_job set message_id = msg where id = j.id;
  insert into inbox (account_id, message_id, reason) values (j.account_id, msg, 'bg_round');
  return msg;
end $$;

-- cause 글 → 그 에이전트의 회차 id(없으면 null). route 가 오퍼레이터를 거친 요청마다 부른다.
create function bg_round_job(p_agent uuid, p_message uuid) returns uuid
language sql stable security definer set search_path = public, pg_temp as $$
  select id from bg_job where message_id = p_message and account_id = p_agent
$$;

-- 임대 발급 → running.
create function bg_round_on_lease_issue() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  update bg_job set status = 'running', claimed_at = now()
   where message_id = new.cause_message_id and account_id = new.agent_id and status = 'queued';
  return null;
end $$;
create trigger bg_round_lease_issue after insert on secret_turn_lease
  for each row execute function bg_round_on_lease_issue();

-- 보고 없이 임대 끝남 → failed('no_result'). 보고가 먼저 왔으면 이미 done 이라 건드리지 않는다.
create function bg_round_on_lease_end() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if old.ended_at is null and new.ended_at is not null then
    update bg_job set status = 'failed', error = 'no_result', finished_at = now(),
                      duration_ms = least(extract(epoch from (now() - claimed_at)) * 1000, 2147483647)::int
     where message_id = new.cause_message_id and account_id = new.agent_id and status in ('queued', 'running');
  end if;
  return null;
end $$;
create trigger bg_round_lease_end after update of ended_at on secret_turn_lease
  for each row execute function bg_round_on_lease_end();

-- 회차 스레드에 그 에이전트의 report → done.
create function bg_round_on_report() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if new.thread_root_id is not null and new.meta->>'kind' = 'report' then
    update bg_job set status = 'done', summary = left(new.body, 500), finished_at = now(),
                      duration_ms = least(extract(epoch from (now() - coalesce(claimed_at, now()))) * 1000, 2147483647)::int
     where message_id = new.thread_root_id and account_id = new.author_id and status in ('queued', 'running');
  end if;
  return null;
end $$;
create trigger bg_round_report after insert on message
  for each row when (new.thread_root_id is not null and new.meta->>'kind' = 'report')
  execute function bg_round_on_report();

-- 어떤 끝이든 회차 글의 inbox 행을 읽음으로.
create function bg_round_on_close() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  update inbox set read_at = now()
   where message_id = new.message_id and account_id = new.account_id and read_at is null;
  return null;
end $$;
create trigger bg_round_close after update of status on bg_job
  for each row when (new.message_id is not null and new.status in ('done', 'failed', 'skipped')
                     and old.status is distinct from new.status)
  execute function bg_round_on_close();

-- 197 판례: 트리거 함수는 직접 부를 일이 없다. `bg_round_open` 은 생산자(R4)만 부른다 — 그때 그 역할에 EXECUTE 를 준다.
-- `bg_round_job` 은 읽기 전용 찾기라 route 의 읽기 풀이 GRANT 없이 부를 수 있게 둔다.
revoke execute on function bg_round_open(uuid) from public;
revoke execute on function bg_round_on_lease_issue() from public;
revoke execute on function bg_round_on_lease_end() from public;
revoke execute on function bg_round_on_report() from public;
revoke execute on function bg_round_on_close() from public;
