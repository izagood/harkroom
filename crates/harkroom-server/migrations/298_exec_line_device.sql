-- API 키 줄을 **쓸 기기**를 적는다. 구독 풀은 기기 보고(`credential_presence`)로, 기기 로그인 줄은 `exec_credential.operator_id` 로
-- 어느 기기의 것인지 알지만, 키 줄에는 그 칸이 없었다. 처음 값은 사람이 키를 넣은 컴퓨터다.
--
-- - 이 판은 **적기만 한다.** 자격 고르기·비밀 꺼내기는 이 표를 읽지 않고, `secret_grant` 도 바꾸지 않는다.
-- - 줄이 없는 키 줄 = 기기를 모른다(이 판 앞에 넣었거나 기기를 싣지 않는 앱이 넣은 것). 「모든 기기」나 「기기 없음」으로 읽지 않는다.
-- - 에이전트마다 따로 적는다 — 같은 키를 두 에이전트에게 주었어도 쓸 기기는 다를 수 있다.
-- - 목록에서 줄을 빼거나 기기 줄이 지워지면 같이 지워진다(cascade). 기기 폐기는 줄을 지우지 않는다 — 읽는 쪽이 `revoked_at` 을 본다.
--
-- 롤링 배포: 새 표 하나뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다.
-- 쓰기 역할 GRANT: select, insert. 없으면 이 기록만 꺼지고 키 넣기는 그대로 돈다.
-- 되돌리기: drop table agent_exec_credential_device;
create table if not exists agent_exec_credential_device (
  agent_id      uuid not null,
  credential_id uuid not null,
  operator_id   uuid not null references operator(id) on delete cascade,
  added_by      uuid references account(id) on delete set null,
  added_at      timestamptz not null default now(),
  primary key (agent_id, credential_id, operator_id),
  foreign key (agent_id, credential_id)
    references agent_exec_credential (agent_id, credential_id) on delete cascade
);
create index if not exists agent_exec_credential_device_operator_idx
  on agent_exec_credential_device (operator_id);
