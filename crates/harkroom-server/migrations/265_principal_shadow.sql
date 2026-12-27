-- 턴을 시킨 사람(principal) 잇기 — 그림자 칸. 판정에는 쓰지 않는다(`core/principal_shadow.rs`).
--
-- 지금 임대의 principal 은 원인 글에서 한 번 정해진다. 카드 답·예약·후속 보고·목적 다시 알림으로 깬 턴에서 이 값을 「그 일을
-- 처음 시킨 사람」으로 이어 갈 때 지금 값과 얼마나 달라지는지 먼저 센다. 이 판은 새 값을 **옆 칸에 적기만** 한다 —
-- 지금 칸(`principal_account_id`)과 그것을 읽는 문장은 그대로다.
--
-- - `secret_turn_lease.shadow_principal_id` — 발급 때 계산한 새 값(없으면 null).
-- - `secret_turn_lease.shadow_principal_branch` — 어느 갈래로 계산했나(`same`·`ask`·`wake`·`loop`·`followup`). null 이면 계산하지 않은
--   임대다(이 판 전의 임대, 또는 권한이 없어 꺼진 서버). 다른 수는 이 칸이 찬 줄에서만 센다.
-- - `message.shadow_principal_id` — 에이전트 글에 그 턴 임대의 새 값을 옮겨 적는다(아래 턴의 새 값이 이것을 잇는다).
--
-- 세 칸 모두 기본값·FK·인덱스 없는 nullable 칸이라 표를 다시 쓰지 않는다(카탈로그만 고친다).
--
-- GRANT(쓰기 역할): `select, update (shadow_principal_id, shadow_principal_branch) on secret_turn_lease` ·
-- `select, update (shadow_principal_id) on message` · 읽는 표 `select on account, message, wake, work, secret_turn_lease`.
-- 없으면 적기만 꺼지고(기동 로그 `principal shadow off`) 나머지는 그대로다.
alter table secret_turn_lease add column if not exists shadow_principal_id uuid;
alter table secret_turn_lease add column if not exists shadow_principal_branch text;
alter table message add column if not exists shadow_principal_id uuid;
