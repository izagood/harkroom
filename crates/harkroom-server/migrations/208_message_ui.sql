-- 메시지 `ui` 칸 — A2UI v1.0 선언형 그림 답(harkroom 카탈로그 v1). 글(`body`)은 그대로 남고, `ui` 는 그 위에 얹는 그림이다.
-- 그림을 못 그리는 화면은 `body` 만 보인다(그래서 `body` 는 여전히 필수다).
--
-- - 값은 서버가 `core::a2ui_check::check_ui`(바이트 상한 → 스키마 → 구조)로 받은 것만 들어간다. 검증은 쓰는 쪽에서 하고,
--   DB 는 모양을 다시 보지 않는다(카탈로그가 바뀌면 검사기가 바뀐다 — 제약을 두 곳에 두지 않는다).
-- - 없으면 null. 기존 행은 모두 null 이라 채우기(backfill)가 없다.
alter table message add column if not exists ui jsonb;
