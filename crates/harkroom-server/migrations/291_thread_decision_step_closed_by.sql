-- 결정 장부 줄의 단계를 누구의 일에서 끝냈는지 적는다(스위치 `HARKROOM_TURN_PRINCIPAL=on` 일 때만 쓴다).
--
-- 더하기만 한다. 비어 있으면 소유자의 일이거나 이 칸이 생기기 전·스위치가 꺼진 때 끝난 것이다 — 읽기가 예전과 같다.
-- 쓰기 역할 권한은 있던 `thread_decision` 의 표 단위 UPDATE 가 덮는다.
-- 되돌리기(필요할 때만): alter table thread_decision drop column if exists step_closed_by;
alter table thread_decision add column if not exists step_closed_by text null;
