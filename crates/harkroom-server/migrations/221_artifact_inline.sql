-- 글 안 뷰어(소유자 결정 2026-12-03 「뷰어 안 스크립트 없음, 간단한 것은 글 안에 바로 그리기」).
--
-- `artifact.publish` 에 `display: "inline"` 을 주면 그 버전은 글 안에 바로 그려진다. 버전마다 둔다 —
-- 같은 안을 고쳐 올리며 글 안 ↔ 시안을 바꿀 수 있고, 옛 글은 그때 꼴을 그대로 보인다.
--  - `display`: `inline` 이거나 null(지금까지의 시안 카드).
--  - `height`: 글 안 뷰어의 높이 힌트(px, 120~720). inline 일 때만 둔다. 비면 앱이 기본값(360)을 쓴다.
--
-- inline 버전은 미리보기 라우트가 **스크립트 없는 좁은 CSP** 로 연다(외부 요청 0). 무엇으로 열지는
-- 앱이 고르지 않고 이 칸이 정한다 — 글 안 뷰어로 올린 페이지는 [크게 보기]로 열어도 스크립트가 돌지 않는다.
--
-- **null 을 허용한다**(expand-only, docs/operations.md §12). 롤링 배포 중 옛 파드는 이 칸을 모르고 버전 행을
-- 쓴다 — 그 행은 지금처럼 시안 카드다.
alter table artifact_version
  add column display text check (display is null or display = 'inline'),
  add column height int check (height is null or (display = 'inline' and height between 120 and 720));
