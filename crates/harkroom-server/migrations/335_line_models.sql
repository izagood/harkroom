-- 335 — 모델을 키가 아니라 **연결 줄**(에이전트 × 연결)과 **스레드 × 연결**에 적는다.
--
-- 지금은 모델이 키(`exec_key_link.model`)에 있어, 키 하나를 여러 에이전트가 쓰면 모델도 같이 묶인다. 이 판부터 서버가 도는 모델은
-- 「이 스레드에서 이 연결용으로 고른 모델 → 연결 줄의 모델 → (줄이 비면) 연결을 모르는 스레드 모델 → 에이전트 모델」 순이다.
--
-- - `agent_exec_credential.model`·`effort`: 그 연결로 돌 때의 모델. 비면 지금처럼 정한다.
-- - `agent_exec_credential.model_set_by`: 그 모델을 고른 사람. 옮겨 온 값은 고른 사람을 몰라 비운다.
-- - `agent_exec_credential.needs_model`: 직접 정한 주소의 키를 **새로** 준 줄인데 아직 모델이 없다 — 고르기 전에는 이 연결을 건너뛴다.
-- - `thread_agent_model.credential_id`: 어느 연결용으로 고른 모델인가. 비면 연결을 모르는 옛 지정이다(연결 줄의 모델이 먼저다).
--
-- 옮기기: 키에 적힌 모델을 그 키를 쓰는 줄마다 그대로 적는다. 그래서 도는 모델이 바뀌지 않는다 — 전에도 키 모델이 스레드 모델보다
-- 먼저였고, 옛 스레드 지정은 연결을 모르는 채로 남아 지금도 줄 모델 뒤다. 키에 모델이 없던 줄은 비워 둔다(전처럼 스레드·에이전트 모델).
--
-- 역할: 새 표가 없다. 새 칸은 표 단위 권한을 따른다. 넣기 트리거는 `security definer` 라 넣는 역할에 새 권한이 들지 않는다.
-- 롤링 배포: 옛 서버는 새 칸을 읽지 않고 `exec_key_link.model` 로 돈다. 그 칸은 지우지 않는다.
-- 되돌리기: 서버만 앞 판으로 돌리면 된다(옛 칸이 그대로다). 이 판에서 새로 고른 줄·스레드 모델은 앞 판이 읽지 않는다.

alter table agent_exec_credential
  add column if not exists model text,
  add column if not exists effort text,
  add column if not exists model_set_by uuid references account(id) on delete set null,
  add column if not exists needs_model boolean not null default false;

alter table thread_agent_model
  add column if not exists credential_id uuid references exec_credential(id) on delete cascade;
create index if not exists thread_agent_model_credential_idx
  on thread_agent_model (credential_id) where credential_id is not null;

update agent_exec_credential x
   set model = k.model
  from exec_credential c join exec_key_link k on k.id = c.key_link_id
 where c.id = x.credential_id and c.kind = 'key' and k.model <> '' and x.model is null;

-- 새로 드는 키 줄 — 키에 적힌 모델로 미리 채우고, 그것도 없는데 직접 정한 주소면 모델을 골라야 한다고 적는다.
-- 줄을 넣는 자리가 여럿(키 넣기·주기·풀 차례·DB 함수·옛 서버)이라 여기 한 곳에서 채운다. 있던 줄은 건드리지 않는다.
-- 주소 둘은 서버의 공급자 표(`exec_key_enter::PROVIDERS`)와 같아야 한다 — 서버 시험이 견준다.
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
      and k_url not in ('https://api.anthropic.com', 'https://api.openai.com');
  end if;
  return new;
end $$;
revoke execute on function agent_exec_credential_model_fill() from public;

drop trigger if exists agent_exec_credential_model_fill on agent_exec_credential;
create trigger agent_exec_credential_model_fill before insert on agent_exec_credential
  for each row execute function agent_exec_credential_model_fill();
