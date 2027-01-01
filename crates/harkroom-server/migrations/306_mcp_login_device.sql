-- 서버 로그인으로 옮긴 도구의 옛 로그인을 기기가 지웠다는 기록(`core/mcp_login_hand.rs`). 스위치 `HARKROOM_MCP_LOGIN` 이 켜졌을 때만 쓴다.
--
-- 줄이 없으면 그 기기에 아직 남아 있거나 답을 못 들은 것이다(꺼짐·옛 판). `accepted` 는 공급자가 취소 요청을 받았는가 — 비면 지울 것이 없었다.
--
-- 롤링 배포: 새 표 하나라 옛 서버와 함께 돈다. 채우기 없음.
-- 잠금: `operator` 에 SHARE ROW EXCLUSIVE 를 잠깐(FK).
-- GRANT: 켜기 전에 쓰기 역할에 `core/mcp_login_routes.rs` 의 `privileges()`.
-- 되돌리기: drop table mcp_login_device;
create table mcp_login_device (
  operator_id uuid not null references operator(id) on delete cascade,
  provider    text not null check (provider in ('slack', 'jira')),
  accepted    boolean null,
  cleared_at  timestamptz not null default now(),
  primary key (operator_id, provider)
);
