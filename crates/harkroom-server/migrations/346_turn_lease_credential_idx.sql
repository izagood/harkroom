-- migrate: no-transaction
--
-- API 키 사용량 화면의 「토큰 기록이 없는 턴」은 한 키 연결로 돈 임대를 기간으로 센다. 지금 색인으로는 임대 표 전부를 훑는다.
-- 자격 줄을 지울 때 임대의 칸을 비우는 외래 키(`on delete set null`)도 이 색인을 쓴다.
-- 트랜잭션 밖에서 concurrently 로 만든다(246 과 같은 꼴). 앞서 실패해 INVALID 로 남은 것이 있으면 먼저 걷는다.
drop index concurrently if exists secret_turn_lease_credential_idx;
create index concurrently if not exists secret_turn_lease_credential_idx
  on secret_turn_lease (credential_id, created_at)
  where credential_id is not null;
