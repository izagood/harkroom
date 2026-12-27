-- 글의 칸(lane) 표지 — 채팅(사람 칸)과 작업 로그를 가르는 첫 단(소유자 결정 2026-12-04).
--
-- 스레드 글의 다수는 에이전트끼리 주고받는 작업 경과(위임·보고·진행·예약 줄)다. 지금은 클라이언트가 글 목록을
-- 보고 접을 것을 추측한다. 이 칸은 서버가 글을 쓰는 순간에 그 글이 어느 칸인지 적어 둘 자리다.
--  - `human`: 사람이 읽을 글(사람 글·사람에게 온 카드·실패·사람이 연 턴의 답).
--  - `work`: 작업 로그(위임 글·에이전트 사이 보고·진행·예약 줄·시스템 줄).
--  - null: 표지 없는 글 — 이 칸이 생기기 전 글과, 표지를 찍지 않는 판이 쓴 글. 읽는 쪽은 지금 규칙 그대로 다룬다.
--
-- **이 마이그레이션은 칸만 더한다.** 표지를 찍는 코드·읽는 코드는 뒤따르는 변경이고 스위치 뒤에 둔다 —
-- 이 판에서는 아무도 이 칸을 쓰거나 읽지 않는다. 옛 글은 되채우지 않는다.
--
-- **null 을 허용하고 기본값이 없다**(expand-only, docs/operations.md §12). 롤링 배포 중 옛 파드는 이 칸을 모르고
-- 글을 쓴다 — 그 글은 null 로 남는다. 기본값 없는 null 칸 추가는 표를 다시 쓰지 않는다(카탈로그만 고친다).
-- check 는 `not valid` 로 더한 뒤 따로 검증한다(모든 행이 null 이라 통과한다).
--
-- **잠금**: 실행기는 이 파일을 트랜잭션 하나로 돌린다. 첫 `alter table` 이 잡은 ACCESS EXCLUSIVE 잠금이
-- commit 까지 풀리지 않으므로, 검증이 표를 한 번 훑는 동안에도 message 의 읽기·쓰기가 기다린다.
-- `lock_timeout` 은 잠금을 얻을 때만 걸리고 훑는 시간에는 걸리지 않는다. 훑기는 행마다 null 하나를 보는
-- 값싼 일이지만 message 는 가장 큰 표다 — 판올림할 때 이 잠깐의 멈춤을 알고 올린다.
alter table message add column lane text;
alter table message
  add constraint message_lane_check check (lane is null or lane in ('human', 'work')) not valid;
alter table message validate constraint message_lane_check;
