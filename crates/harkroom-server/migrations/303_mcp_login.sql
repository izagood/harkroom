-- 서버가 맡는 MCP 로그인(`core/mcp_login_store.rs`) — 연결, 호출용 토큰, 어느 기기의 어느 임대에 줬는지. 이 판에서는 쓰는 길이 없다.
--
-- - `mcp_login`: 사람 하나·공급자 하나에 살아 있는 연결은 하나다. 갱신용 토큰·client secret 은 암호문만 담는다(`secrets/keyring.rs` 의 m1 봉투).
-- - `mcp_login_token`: 호출용 토큰. 갱신해도 앞 토큰은 만료까지 남긴다. 번호(`no`)는 연결 안에서 1부터 오른다.
-- - `mcp_login_handed`: 토큰을 준 기록. 기기 id 와 토큰 번호를 직접 적고 토큰이 만료될 때까지 남긴다. 값이나 그 일부는 적지 않는다.
-- - FK 는 없다(281·300 과 같은 꼴): 임대·글·채널·기기·계정이 지워져도 이 줄들은 남고, 지우는 것은 만료 정리뿐이다.
--
-- 롤링 배포: 새 표 셋이라 옛 서버는 모른다. 잠금·채우기 없음.
-- GRANT: 켜기 전에 쓰기 역할에 `core/mcp_login_store.rs` 의 `MCP_LOGIN_STORE_PRIVILEGES`.
-- 되돌리기: drop table mcp_login_handed, mcp_login_token, mcp_login;
create table mcp_login (
  id                   uuid primary key default gen_random_uuid(),
  owner_account_id     uuid not null,
  provider             text not null check (provider in ('slack', 'jira')),
  -- ok: 씀 · relogin: 공급자가 갱신을 거절해 다시 로그인해야 함 · ended: 끊음.
  state                text not null default 'ok' check (state in ('ok', 'relogin', 'ended')),
  client_id            text not null,
  client_secret_sealed text null check (client_secret_sealed like 'm1.%'),
  refresh_sealed       text null check (refresh_sealed like 'm1.%'),
  -- 갱신용 토큰을 받은 때의 토큰 번호 — 갱신 답에 새 갱신용이 없으면 앞 것을 그대로 쓰므로 `token_no` 와 다를 수 있다.
  refresh_no           bigint null,
  refresh_expires_at   timestamptz null,
  token_no             bigint not null check (token_no > 0),
  created_at           timestamptz not null default now(),
  refreshed_at         timestamptz not null default now(),
  ended_at             timestamptz null,
  constraint mcp_login_refresh_shape check ((refresh_sealed is null) = (refresh_no is null)),
  constraint mcp_login_ended_shape check ((state = 'ended') = (ended_at is not null))
);
create unique index mcp_login_live_uniq on mcp_login (owner_account_id, provider) where ended_at is null;

create table mcp_login_token (
  login_id         uuid not null,
  no               bigint not null check (no > 0),
  -- 봉투가 주인·공급자까지 묶으므로 연결 줄이 없어져도 이 줄만으로 열 수 있게 함께 적는다.
  owner_account_id uuid not null,
  provider         text not null check (provider in ('slack', 'jira')),
  sealed           text not null check (sealed like 'm1.%'),
  issued_at        timestamptz not null default now(),
  expires_at       timestamptz not null,
  -- 공급자가 수명을 알려 줬는가. 아니면 `expires_at` 은 넉넉히 잡은 값이다.
  expires_known    boolean not null,
  primary key (login_id, no)
);
create index mcp_login_token_expires_idx on mcp_login_token (expires_at);

create table mcp_login_handed (
  login_id    uuid not null,
  token_no    bigint not null,
  operator_id uuid not null,
  lease_id    uuid not null,
  agent_id    uuid not null,
  handed_at   timestamptz not null default now(),
  -- 준 토큰의 만료 — 이 시각이 지나야 지운다.
  expires_at  timestamptz not null,
  primary key (login_id, token_no, lease_id)
);
create index mcp_login_handed_operator_idx on mcp_login_handed (operator_id, expires_at);
create index mcp_login_handed_expires_idx on mcp_login_handed (expires_at);
