-- 시킨 사람(principal) 잇기 — 에이전트 글에도 「계산했다」는 표지를 둔다(265 의 다음, `core/principal_shadow.rs`).
--
-- - `message.shadow_principal_branch` — 그 글을 쓴 턴의 임대가 새 값을 계산한 갈래. null 이면 계산하지 않은 글이다(이 판 전의 글·사람 글).
--   값이 있고 `shadow_principal_id` 가 비었으면 「계산했는데 모름」이다 — 읽는 쪽은 옛 칸으로 떨어지지 않고 비워 둔다.
--
-- 기본값 없는 칸 하나를 더할 뿐이라 표를 다시 쓰지 않는다. 인덱스 없음 — 글 하나를 id 로 읽을 때만 본다.
-- GRANT(쓰기 역할): `select, update (shadow_principal_branch) on message`. 없으면 그림자와 두 스위치가 모두 꺼진 채다.
alter table message add column if not exists shadow_principal_branch text;
