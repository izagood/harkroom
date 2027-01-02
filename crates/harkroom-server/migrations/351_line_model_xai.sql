-- 351 — 공식 공급자 주소에 xAI(`https://api.x.ai`)를 더한다(335 의 넣기 트리거 함수만 바꾼다).
--
-- 더하지 않으면 xAI 키 줄이 「직접 정한 주소」로 읽혀 모델을 고르기 전까지 건너뛰어진다.
-- 주소는 서버의 공급자 표(`exec_key_enter::PROVIDERS`)와 같아야 한다 — 서버 시험이 견준다.
-- 역할: 새 표·칸·권한이 없다. 롤링 배포: 옛 서버는 그 주소의 줄을 만들지 않는다. 되돌리기: 서버만 앞 판으로 돌리면 된다.

create or replace function agent_exec_credential_model_fill() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
declare
  k_model text;
  k_url text;
begin
  if new.model is not null then
    return new;
  end if;
  select nullif(k.model, ''), k.base_url into k_model, k_url
    from exec_credential c join exec_key_link k on k.id = c.key_link_id
   where c.id = new.credential_id and c.kind = 'key';
  if found then
    new.model := k_model;
    new.needs_model := k_model is null
      and k_url not in ('https://api.anthropic.com', 'https://api.openai.com', 'https://api.x.ai');
  end if;
  return new;
end $$;
revoke execute on function agent_exec_credential_model_fill() from public;
