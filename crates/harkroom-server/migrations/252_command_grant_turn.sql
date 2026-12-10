-- 「정확한 명령」 승인을 **그 턴(임대) 하나**에 묶는다 — codex `PermissionRequest` hook 이 세운 카드의 [이번 한 번]은
-- 그 명령·그 턴에서만 열린다(소유자 결정 2026-12-10). hook 이 30분에 포기한 뒤 늦게 허락돼도 같은 스레드의 다음 턴은 못 쓴다.
--
-- - `permission_request.origin_lease_id`: hook 이 상태 읽기(`POST /agent/command-requests/state`)로 처음 물을 때 그 임대로 채운다
--   (비어 있을 때만 — 한 번 묶이면 다른 임대는 그 요청을 못 읽는다). 모델이 MCP 로 직접 세운 카드는 늘 null — 옛 동작(스레드 범위) 그대로.
-- - `command_grant.lease_id`: 승인(`INSERT_COMMAND_GRANT`)이 요청의 `origin_lease_id` 를 옮긴다. 차 있으면 그 임대만 쓴다
--   (`/agent/command-grants/match`·`/agent/command-grants`·이미 있는 grant 판정이 다른 임대에는 안 보이게 거른다).
-- - 외래 키를 두지 않는다 — 임대 줄이 쓸려도 grant 는 기한(1시간)으로 닫힌다.
--
-- 권한(운영 반영 전에 넣는다 — 없으면 해당 라우트·kind=command 가 fail-closed 로 꺼진다):
--   grant select (origin_lease_id) on permission_request to <읽기 역할>;
--   grant select (lease_id) on command_grant to <읽기 역할>;
--   grant select (origin_lease_id), update (origin_lease_id) on permission_request to <쓰기 역할>;
--   grant select (id, created_at, use_count, request_id, lease_id, single_use, expires_at, used_at) on command_grant to <쓰기 역할>;
--     -- 상태 읽기의 1회 소모(CONSUME_SQL 이 읽는 칸 전부. used_at·use_count UPDATE 는 112 그대로)
-- 되돌리기: alter table command_grant drop column lease_id; alter table permission_request drop column origin_lease_id;
alter table permission_request add column if not exists origin_lease_id uuid;
alter table command_grant add column if not exists lease_id uuid;
create index if not exists command_grant_request_idx on command_grant (request_id) where lease_id is not null;
