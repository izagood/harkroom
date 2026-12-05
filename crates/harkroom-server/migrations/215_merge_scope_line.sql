-- MG3 — 범위 줄: 자동 진행을 켠 스레드에서 소유자가 카드 한 장으로 미리 허락하는 「이 범위 안 머지」.
-- 새 표가 아니라 스레드 위임장의 줄(`mandate_line`) 하나이고, 어디서 왔는지는 `via = 'scope'` 로 남긴다.
-- 이 판에서는 줄을 적고 회수하기만 한다 — 머지 판정은 `via = 'scope'` 줄을 후보에서 뺀다(켬 갈래는 뒤 PR).
-- 제약 값만 넓히므로 옛 파드에 무해하다(expand).
alter table mandate_line drop constraint mandate_line_via_check;
alter table mandate_line add constraint mandate_line_via_check
  check (via in ('button', 'chat', 'mirror', 'bundle', 'standing', 'system', 'scope'));
-- 회수는 스레드로 찾는다(자동 진행이 꺼질 때 같은 tx 에서) — 살아 있는 범위 줄만 담는 부분 색인.
create index if not exists mandate_line_scope_live_idx on mandate_line ((limits->>'thread'))
  where via = 'scope' and revoked_at is null;
-- 범위 카드를 청하는 요청 줄(`permission.request` kind `scope`). 값만 넓힌다.
alter table permission_request drop constraint permission_request_kind_check;
alter table permission_request add constraint permission_request_kind_check
  check (kind in ('tool', 'merge', 'command', 'scope'));
