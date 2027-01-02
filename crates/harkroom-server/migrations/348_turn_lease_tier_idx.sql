-- migrate: no-transaction
--
-- 단계 고르기(`core/cred_tier.rs`)가 임대 표에서 보는 두 가지의 부분 색인. 고르기는 스레드를 잡을 때마다 쓰기 연결에서 돈다.
--
-- - `secret_turn_lease_limit_noted_idx`: 「로그인 없음」을 이 에이전트가 방금 알렸나(`limit_noted_at` 이 있는 임대). 알린 임대는 드문데
--   짚을 색인이 (에이전트, 스레드)뿐이라 표지마다 그 에이전트의 임대를 전부 읽고 걸렀다.
-- - `secret_turn_lease_live_cred_idx`: 그 자격으로 이 기기에서 도는 임대 수. 346 은 끝난 임대도 담아 그 자격의 지난 임대를 다 읽는다 —
--   여기에는 안 끝난 임대만 든다.
--
-- 술어는 그 문장의 조건이 함의해야 플래너가 고른다(`tests/cred_tier.rs` 가 본다). 답은 바뀌지 않는다. 권한은 새로 필요한 것이 없다.
-- 앞 판으로 되돌려도 남겨 두면 된다 — 앞 판의 같은 문장도 이 색인을 쓴다.
--
-- 트랜잭션 밖에서 concurrently 로 만든다(246 과 같은 꼴). 앞서 실패해 INVALID 로 남은 것이 있으면 먼저 걷는다.
drop index concurrently if exists secret_turn_lease_limit_noted_idx;
create index concurrently if not exists secret_turn_lease_limit_noted_idx
  on secret_turn_lease (agent_id, credential_id, operator_id, limit_noted_at)
  where limit_noted_at is not null;
drop index concurrently if exists secret_turn_lease_live_cred_idx;
create index concurrently if not exists secret_turn_lease_live_cred_idx
  on secret_turn_lease (credential_id, operator_id, expires_at)
  where ended_at is null;
