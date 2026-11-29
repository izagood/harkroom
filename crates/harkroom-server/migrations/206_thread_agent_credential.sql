-- 스레드×에이전트 실행 자격 고정(CR2). 「이 스레드에서 이 에이전트는 이 자격 줄로 돈다」.
--
-- - 첫 턴에 서버가 해석한 자격(스레드 지정 → 에이전트 기본 → 한 번도 설정 안 했으면 로컬)을 여기 적어 **고정**한다.
--   그 뒤 에이전트의 기본값이 바뀌어도 이미 돈 스레드는 따라가지 않는다 — 스레드 도중에 내용이 다른 연결로 가지 않게.
-- - `credential_id` 는 자격 줄이 지워지면 null 이 된다(set null). 줄을 지우지 않는 까닭: 지우면 다음 턴이 그때의 기본값으로
--   다시 해석돼 조용히 다른 연결로 넘어간다. null 인 줄은 「쓸 수 없음」으로 막힌다(사람이 다시 골라야 풀린다).
-- - `set_by_kind`: `turn`(첫 턴에 서버가 적음) · `agent`(에이전트가 부르면서 처음 고름) · `human`(사람이 고르거나 바꿈).
--   바꾸는 것은 사람만 한다 — 이 표를 고치는(update) 문장은 사람 세션 길에만 있다.
-- - 스레드(뿌리 글)·에이전트가 지워지면 같이 지운다.
-- - 쓰기 역할 GRANT: `thread_agent_credential` select·insert·update. 읽는 것은 CR1(205)의 세 표와
--   `operator`(id·revoked_at)·`exec_key_link`·`agent_config`·`message` 의 이미 있는 권한이다.
--   없으면 Rust 는 새 해석을 켜지 않고 지금까지의 조합 길(203)만 돈다.
create table if not exists thread_agent_credential (
  thread_root_id uuid not null references message(id) on delete cascade,
  agent_id       uuid not null references account(id) on delete cascade,
  credential_id  uuid references exec_credential(id) on delete set null,
  set_by         uuid references account(id) on delete set null,
  set_by_kind    text not null default 'turn' check (set_by_kind in ('turn', 'agent', 'human')),
  set_at         timestamptz not null default now(),
  primary key (thread_root_id, agent_id)
);
create index if not exists thread_agent_credential_cred_idx
  on thread_agent_credential (credential_id) where credential_id is not null;
create index if not exists thread_agent_credential_agent_idx on thread_agent_credential (agent_id);
