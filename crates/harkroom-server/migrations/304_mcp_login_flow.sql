-- 서버가 맡는 MCP 로그인의 진행 중 로그인·갱신 차례·취소 목록(`core/mcp_login_flow.rs`·`mcp_login_refresh.rs`·`mcp_login_revoke.rs`).
-- 스위치 `HARKROOM_MCP_LOGIN` 이 `on` 일 때만 쓴다.
--
-- - `mcp_login_pending`: 브라우저로 보낸 로그인 하나. state 는 해시만, verifier 는 봉투만 담는다. 10분, 한 번.
-- - `mcp_login` 의 갱신 칸: 한 번에 하나만 갱신하게 줄에 차례를 적는다. 요청은 트랜잭션 밖에서 보낸다.
-- - `mcp_login_revoke`: 공급자에 취소를 부탁할 토큰. 연결·계정·기기 줄이 없어져도 이어 가도록 봉투를 옮겨 담고 FK 는 없다.
--   끝나거나 만료되면 봉투를 비운다.
--
-- 롤링 배포: 새 표 둘과 null·기본값 있는 칸이라 옛 서버와 함께 돈다. 채우기 없음.
-- 잠금: `mcp_login` 에 ACCESS EXCLUSIVE 를 잠깐(303 의 새 표라 줄이 없다).
-- GRANT: 켜기 전에 쓰기 역할에 `core/mcp_login_routes.rs` 의 `privileges()`.
-- 되돌리기: drop table mcp_login_revoke, mcp_login_pending; alter table mcp_login drop column refresh_claim, drop column refresh_claim_until,
--   drop column refresh_retried, drop column refresh_not_before;
alter table mcp_login
  -- 지금 갱신하는 쪽의 표. 시한이 지나도 표가 남아 있으면 보내다 끊긴 것이다.
  add column refresh_claim       uuid null,
  add column refresh_claim_until timestamptz null,
  -- 끊긴 갱신을 같은 갱신용 토큰으로 다시 보냈는가. 보내기 전에 적는다 — 서버가 되풀이해 죽어도 한 번뿐이다.
  add column refresh_retried     boolean not null default false,
  add column refresh_not_before  timestamptz null;

create table mcp_login_pending (
  state_hash           text primary key,
  account_id           uuid not null,
  -- 시작한 로그인 세션의 해시 — 같은 세션만 끝낼 수 있다.
  session_hash         text not null,
  provider             text not null check (provider in ('slack', 'jira')),
  login_id             uuid not null,
  verifier_sealed      text not null check (verifier_sealed like 'm1.%'),
  client_id            text not null,
  client_secret_sealed text null check (client_secret_sealed like 'm1.%'),
  redirect_uri         text not null,
  created_at           timestamptz not null default now(),
  expires_at           timestamptz not null
);
create index mcp_login_pending_expires_idx on mcp_login_pending (expires_at);

create table mcp_login_revoke (
  id                   uuid primary key default gen_random_uuid(),
  login_id             uuid not null,
  token_no             bigint not null,
  what                 text not null check (what in ('access', 'refresh')),
  owner_account_id     uuid not null,
  provider             text not null check (provider in ('slack', 'jira')),
  client_id            text not null,
  sealed               text null check (sealed like 'm1.%'),
  -- device: 기기 회수·교체 · disconnect: 연결 끊기 · account: 계정 삭제 · late: 끊긴 뒤에 도착한 갱신 결과.
  reason               text not null check (reason in ('device', 'disconnect', 'account', 'late')),
  operator_id          uuid null,
  -- wait: 취소할 것 · done: 공급자가 받음 · refused: 받아 주지 않음(갱신용만) · expired: 취소하지 못하고 만료됨.
  state                text not null default 'wait' check (state in ('wait', 'done', 'refused', 'expired')),
  tries                int not null default 0,
  next_try_at          timestamptz not null default now(),
  created_at           timestamptz not null default now(),
  -- 호출용 토큰의 만료. 갱신용도 같은 연결의 호출용 만료를 넘겨 남기지 않는다.
  expires_at           timestamptz not null,
  ended_at             timestamptz null,
  constraint mcp_login_revoke_ended_shape check ((state = 'wait') = (sealed is not null) and (state = 'wait') = (ended_at is null))
);
-- 같은 토큰을 기기 둘에서 거두면 줄은 둘이다(화면이 기기마다 보인다).
create unique index mcp_login_revoke_uniq on mcp_login_revoke
  (login_id, what, token_no, coalesce(operator_id, '00000000-0000-0000-0000-000000000000'::uuid));
create index mcp_login_revoke_due_idx on mcp_login_revoke (next_try_at) where state = 'wait';
create index mcp_login_revoke_operator_idx on mcp_login_revoke (operator_id) where operator_id is not null;
