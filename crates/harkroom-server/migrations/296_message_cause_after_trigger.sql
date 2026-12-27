-- 원인 칸 지킴이(118 `message_cause_insert_only`)를 BEFORE 에서 AFTER 로 옮긴다. 막는 것은 그대로다.
--
-- 왜: 표에 BEFORE UPDATE 행 트리거가 하나라도 있으면 PostgreSQL 은 어떤 칸을 고치든 생성 칸(`message.search`)을 다시 계산한다
-- (트리거가 본문을 바꿨을 수 있어서다). 긴 글은 그때마다 검색 값이 새로 저장되고 검색 색인에도 다시 들어간다. AFTER 트리거는
-- 행을 바꿀 수 없으므로 그 일이 없다.
--
-- 지키는 것(118 과 같다): `cause_message_id` 를 다른 값으로 바꾸는 갱신은 오류로 그 문장 전체가 되돌아간다. 같은 값으로 쓰기와
-- 비우기(`on delete set null`)는 지나간다. 함수 `message_cause_insert_only()` 는 고치지 않는다(AFTER 에서는 돌려주는 값을 쓰지 않는다).
--
-- 한 문장으로 바꿔 끼운다 — 지킴이가 없는 틈이 없고, 잠금은 SHARE ROW EXCLUSIVE 라 읽기를 막지 않는다. 표를 훑지 않는다.
-- 서버 코드와 상관없다: 옛 판 서버도 이 트리거 위에서 그대로 돈다.
--
-- `message` 에 BEFORE UPDATE 행 트리거를 다시 만들지 않는다(`tests/message_no_rewrite.rs` 가 막는다).
--
-- 되돌리기(서버 판을 내릴 때 되돌릴 필요는 없다):
--   create or replace trigger message_cause_insert_only before update of cause_message_id on message
--     for each row execute function message_cause_insert_only();
create or replace trigger message_cause_insert_only after update of cause_message_id on message
  for each row execute function message_cause_insert_only();
