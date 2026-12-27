-- A2UI 카탈로그 v10 입력 — Button `context` 가 묶은 입력 값을 누를 때 `values` 로 받는다(`POST /messages/{id}/ui-action`).
-- 서버가 저장된 `ui` 의 입력 모양으로 다시 잰 값만 적는다(키 → 글자·수·참거짓·null). context 없는 누름은 null.
alter table message_ui_action add column if not exists values jsonb;
