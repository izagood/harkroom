-- 336 — 턴이 쓸 연결 고르기: 에이전트가 자기 다음 턴에 한 번 지정하는 연결과, 사람이 정하는 에이전트의 선호 종류.
--
-- - `turn_run_pick`: (에이전트, 스레드)마다 한 줄. 그 스레드의 다음 턴 하나에만 쓴다. `used_cause_id` 는 그 턴을 띄운 글이다 — 같은 부름을
--   다시 띄울 때(한도·연결 끊김 뒤 다시 시도)는 같은 지정을 따르고, 그 부름이 닫히면 지정도 끝난다. `set_cause_id` 는 지정을 적은 턴의
--   글이다 — 그 턴 자신은 따르지 않는다.
--   `credential_id` 는 연결이 지워지면 비운다(줄은 남긴다): 「꼭 이 연결로」가 말없이 다른 연결로 도는 일이 없게.
--   `set_by_owner` 는 에이전트의 주인이 시킨 턴이 적은 지정인가다. 아직 안 쓴 그런 지정은 주인이 시킨 턴만 바꾼다.
--   아직 안 쓴 지정은 `set_at` 에서 7일이 지나면 없는 것으로 본다.
--   모델·기기를 고르게 되면 이 표에 칸을 더한다.
-- - `agent_credential_pref`: 에이전트의 선호 연결 종류. 줄이 없으면 정하지 않은 것이다. 사람만 적는다.
--
-- 역할: 서버의 쓰기 역할에 두 표의 select·insert·update·delete 가 있어야 켜진다. 없으면 스위치(`HARKROOM_RUN_PICK`)를 켜도 돌지 않는다.
-- 롤링 배포: 옛 서버는 두 표를 읽지 않는다. 되돌리기: 스위치를 끈다.
create table turn_run_pick (
  agent_id       uuid not null references account(id) on delete cascade,
  thread_root_id uuid not null references message(id) on delete cascade,
  credential_id  uuid references exec_credential(id) on delete set null,
  required       boolean not null default false,
  set_cause_id   uuid,
  set_by_owner   boolean not null default false,
  used_cause_id  uuid,
  set_at         timestamptz not null default now(),
  primary key (agent_id, thread_root_id)
);
create index turn_run_pick_credential_idx on turn_run_pick (credential_id) where credential_id is not null;
create index turn_run_pick_root_idx on turn_run_pick (thread_root_id);

create table agent_credential_pref (
  agent_id uuid primary key references account(id) on delete cascade,
  kind     text not null check (kind in ('subscription', 'api_key')),
  set_by   uuid references account(id) on delete set null,
  set_at   timestamptz not null default now()
);
