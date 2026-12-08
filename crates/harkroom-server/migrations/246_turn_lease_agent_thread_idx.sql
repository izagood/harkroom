-- migrate: no-transaction
--
-- P2(s47) — 자격 줄을 「바뀔 때만」 남기려고 임대 발급 때 같은 (에이전트, 스레드)의 바로 앞 임대를 읽는다
-- (`cred_route::PREV_SQL`). 그 물음의 색인이다. 지금 색인은 (agent_id, cause_message_id) 뿐이라 에이전트의 임대 전부를 훑는다.
-- 트랜잭션 밖에서 concurrently 로 만든다(123 과 같은 꼴). 앞서 실패해 INVALID 로 남은 것이 있으면 먼저 걷는다.
drop index concurrently if exists secret_turn_lease_agent_thread_idx;
create index concurrently if not exists secret_turn_lease_agent_thread_idx
  on secret_turn_lease (agent_id, thread_root_id, created_at desc);
