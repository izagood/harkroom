-- 외부 봇을 채널에 넣는 일이 허용 거두기와 겹치지 않게 한다 — 허용을 거두는 쪽은 봇 줄을 먼저 잠그므로(for update), 넣는 쪽도
-- 봇 줄을 잠근 뒤에 허용을 읽는다. 거두기가 먼저 끝났으면 그 결과를 본다. 보통 계정의 초대는 잠금이 늘지 않는다.
create or replace function external_member_needs_allow() returns trigger
language plpgsql security definer set search_path = pg_catalog, public, pg_temp as $$
begin
  if public.is_external_agent(new.account_id) then
    perform 1 from public.external_agent e where e.account_id = new.account_id for share;
    if not exists (
         select 1 from public.external_agent_channel x
          where x.agent_id = new.account_id and x.channel_id = new.channel_id and x.ended_at is null) then
      raise exception 'external_agent_channel_not_allowed' using errcode = '23514';
    end if;
  end if;
  return new;
end;
$$;

-- 정의자 권한으로 도는 트리거 함수는 아무나 자기 표에 붙일 수 없게 한다. 이미 걸린 트리거는 실행 권한을 다시 보지 않는다.
-- is_external_agent 는 거두지 않는다 — 에이전트 인증이 읽기·쓰기 역할로 부른다.
revoke execute on function external_member_needs_allow() from public;
revoke execute on function external_member_left() from public;
