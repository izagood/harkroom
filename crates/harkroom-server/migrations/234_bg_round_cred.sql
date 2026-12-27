-- 정리 회차 자격(R2, security s22 판정 C1·C4 — 2026-12-05).
--
-- 회차 글은 에이전트마다 숨은 시스템 채널(`channel.system_for`)에 선다. 그 채널에는 lane grant 가 없으므로, 실행 자격 길
-- (exec-combo/credential)만 **회차 임대일 때** 채널 거르개를 푼다(코드: agent_secret_reveal::judge_grants_in). 그 「회차 임대인가」를
-- 이 함수 하나가 **서버의 임대 행만으로** 판정한다 — 헤더·러너가 준 값이나 「채널이 system 인가」로는 판정하지 않는다(C1).
--   임대.cause_message_id = 회차.message_id · 회차.account_id = 임대.agent_id · 회차가 열려 있음(queued·running)
--   · 그 글이 system_for = 임대.agent_id 인 채널의 kind system 뿌리 글 · 임대.channel_id = 그 채널
--
-- C4: 시스템 채널의 뿌리 글은 `bg_round_open` 만 쓴다 — 멤버(에이전트·소유자)의 message.post 는 트리거가 거절한다.
-- (답글은 막지 않는다 — 회차 보고가 답글이다. 소유자 답글로 뜬 턴은 원인 글이 회차 글이 아니라 위 판정에서 빠진다.)
--
-- 역할: SECURITY DEFINER(search_path 고정, 197 판례). 쓰기 역할에 새 GRANT 가 없다. `bg_round_lease` 는 임대 id 하나에
-- 참/거짓만 돌려주는 읽기라 PUBLIC 에 둔다(233 `bg_round_job` 과 같은 판단).

create function bg_round_lease(p_lease uuid) returns boolean
language sql stable security definer set search_path = public, pg_temp as $$
  select exists (
    select 1
      from secret_turn_lease l
      join bg_job j on j.message_id = l.cause_message_id and j.account_id = l.agent_id
      join message m on m.id = j.message_id
      join channel c on c.id = m.channel_id
     where l.id = p_lease
       and j.status in ('queued', 'running')
       and m.kind = 'system' and m.thread_root_id is null
       and c.system_for = l.agent_id
       and l.channel_id = c.id
  )
$$;

create function bg_round_root_guard() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if new.thread_root_id is null
     and exists (select 1 from channel where id = new.channel_id and system_for is not null)
     and coalesce(current_setting('harkroom.bg_round_open', true), '') <> 'on' then
    raise exception 'system channel root posts are server-only' using errcode = '42501';
  end if;
  return new;
end $$;
create trigger bg_round_root_guard before insert on message
  for each row when (new.thread_root_id is null)
  execute function bg_round_root_guard();

create or replace function bg_round_open(p_job uuid) returns uuid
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
  -- C4 — 시스템 채널 뿌리 글은 이 함수만 쓴다(아래 트리거가 이 표지 없이는 거절한다). tx 끝에 풀린다.
  perform set_config('harkroom.bg_round_open', 'on', true);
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
  perform set_config('harkroom.bg_round_open', '', true);
  return msg;
end $$;

revoke execute on function bg_round_root_guard() from public;
revoke execute on function bg_round_open(uuid) from public;
