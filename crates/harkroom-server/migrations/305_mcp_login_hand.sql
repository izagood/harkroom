-- 서버가 맡는 MCP 로그인의 토큰 주기(`core/mcp_login_hand.rs`). 스위치 `HARKROOM_MCP_LOGIN` 이 켜졌을 때만 쓴다.
--
-- - `mcp_login_use`: 이 사람이 이 도구를 「서버 로그인」으로 쓰기로 했다. 연결이 끊겨도 남는다 — 기기 로그인으로 저절로 돌아가지 않는다.
-- - `agent_mcp_server.enabled_by`: 그 도구를 직접 켠 사람(책임자의 로그인 세션일 때만 적는다). 비어 있으면 서버 토큰을 주지 않는다.
-- - `agent_mcp_server.halted_at`: 책임자가 아닌 쪽이 정의를 바꿔 멈춘 때. 책임자가 껐다가 다시 켜야 풀린다.
-- - `mcp_login_revoke.client_secret_sealed`: 취소 요청에 실을 client secret. 끝나면 봉투와 함께 비운다.
--
-- 롤링 배포: 새 표 하나와 null 칸이라 옛 서버와 함께 돈다. 채우기 없음(앞에서 켠 도구는 책임자가 다시 켜야 한다).
-- 잠금: `agent_mcp_server`·`mcp_login_revoke` 에 ACCESS EXCLUSIVE 를 잠깐(목록만 고친다).
-- GRANT: 켜기 전에 쓰기 역할에 `core/mcp_login_routes.rs` 의 `privileges()`.
-- 되돌리기: drop table mcp_login_use; alter table agent_mcp_server drop column enabled_by, drop column halted_at;
--   alter table mcp_login_revoke drop column client_secret_sealed;
create table mcp_login_use (
  owner_account_id uuid not null,
  provider         text not null check (provider in ('slack', 'jira')),
  since            timestamptz not null default now(),
  primary key (owner_account_id, provider)
);

alter table agent_mcp_server
  add column enabled_by uuid null,
  add column halted_at  timestamptz null;

alter table mcp_login_revoke
  add column client_secret_sealed text null;
