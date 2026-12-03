-- 글 안 뷰어 폭(소유자 결정 2026-12-03 「높이·폭 둘 다 정할 수 있게」).
--
-- `artifact.publish` 의 `display: "inline"` 에 `width`(px) 힌트를 더한다. 221 의 `height` 와 같은 꼴이다.
--  - `width`: 글 안 뷰어의 폭 힌트(px, 160~1600). inline 일 때만 둔다. 비면 앱이 글 칸 폭을 가득 쓴다.
--    글 칸보다 넓으면 앱이 글 칸 폭으로 줄인다 — 1600 은 저장 값의 울타리일 뿐 실제 상한은 글 칸 폭이다.
--
-- **null 을 허용한다**(expand-only, docs/operations.md §12). 롤링 배포 중 옛 파드는 이 칸을 모르고 버전 행을
-- 쓴다 — 그 행은 지금처럼 칸 폭 가득이다.
alter table artifact_version
  add column width int check (width is null or (display = 'inline' and width between 160 and 1600));
