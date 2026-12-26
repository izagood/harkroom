-- 시킨 사람(principal) 잇기 — PR 감시 구독에 감시를 건 턴의 값을 적어 둔다(265·276 의 다음, `core/principal_shadow.rs`).
--
-- 감시 줄은 서버가 나중에 쓰므로 그때는 건 턴의 임대가 없다. 걸 때 적어 두고 줄을 쓸 때 그 글로 옮긴다.
-- - `shadow_principal_id` — 감시를 건 턴의 새 값. 서로 다른 사람의 턴이 같은 구독을 다시 걸었으면 비운다.
-- - `shadow_principal_branch` — 계산했다는 표지. null 이면 계산하지 않은 구독이다(이 판 전의 줄).
--
-- 기본값 없는 칸 둘을 더할 뿐이라 표를 다시 쓰지 않는다. 인덱스 없음 — 구독 하나를 열쇠로 읽을 때만 본다.
-- GRANT(쓰기 역할): `select, update (shadow_principal_id, shadow_principal_branch) on pr_watch_subscriber`. 없으면 감시 줄에만 적지 않는다.
alter table pr_watch_subscriber add column if not exists shadow_principal_id uuid;
alter table pr_watch_subscriber add column if not exists shadow_principal_branch text;
