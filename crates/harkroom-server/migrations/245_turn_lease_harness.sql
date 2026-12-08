-- X5b — 그 턴이 돌 하네스(자격 설계 최종판 X5 줄, 나눔 harkroom://message/2c37f12f-a8be-4171-b9e8-72fa38301450).
-- 하네스 집합 고르기(`HARKROOM_CRED_TIER=on` ∧ 권한)가 임대 발급 tx 에서 (하네스, 자격)을 고르면 고른 하네스를 여기 적고
-- 임대 답(`lease.harness`)에 싣는다. 러너(X5c)가 이 하네스로 명령을 짓는다 — 칸이 비면 정의의 첫 하네스(지금 그대로).
--
-- - 스위치가 꺼져 있거나 그림자면 적지 않는다(늘 null).
-- - 이름 검증은 애플리케이션이 한다(`agent_harness` 와 같은 까닭). 칸 길이만 막는다 — 244 와 같은 1~32자.
-- - 쓰기 역할 GRANT(운영 반영 전에 넣는다 — 없으면 하네스 집합 고르기만 꺼지고 고르기는 첫 하네스 하나로 그대로다.
--   기동은 막지 않는다):
--     grant select (harness), update (harness) on secret_turn_lease to <쓰기 역할>;
--     grant select on operator_capability to <쓰기 역할>;   -- 174 의 능력 일꾼이 이미 쓰면 있다
--     grant select on agent_harness to <쓰기 역할>;         -- 244 GRANT 에 이미 있다
alter table secret_turn_lease
  add column if not exists harness text check (harness is null or char_length(harness) between 1 and 32);
