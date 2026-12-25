-- 7일 허가(`account_grant`)에 칸 셋 — 누가 시킨 일에 준 것인가, 어느 저장소의 어디에서 쓰는 것인가.
--
-- 이 판은 칸만 더한다(기본 키는 그대로). 기본 키에 이 칸들을 넣는 것은 **다음 릴리스**의 마이그레이션이다: 지금 도는 옛 서버의 저장
-- 문장이 `on conflict (account_id, capability, scope)` 라 기본 키를 먼저 바꾸면 그 문장이 실패한다(`docs/operations.md` 12절).
-- 이 판의 서버는 `on conflict on constraint account_grant_pkey` 로 적어 두 기본 키 모두에서 돈다 — 그래서 제약 이름을 바꾸지 않는다.
--
-- - `principal_id`: 그 일을 시킨 사람(`account.id`). 기본 키에 들어갈 칸이라 null 대신 고정 표지 값(0 으로만 된 uuid)이 「적히지 않음」이다.
--   표지 값을 담아야 해서 FK 는 없다. 스위치(`HARKROOM_GRANT_PRINCIPAL`)가 꺼져 있으면 읽지도 쓰지도 않는다.
-- - `repo` · `repo_path`: 저장소(`owner/name`)와 그 안의 위치. 저장소 뿌리는 `.` 이다. 저장소가 아니면 `repo` 는 '' 이고 `repo_path` 가
--   절대 경로다. 둘 다 '' 면 위치에 묶이지 않은 허가다. 묶는 대상은 파일을 실행하는 명령의 도구 허가뿐이고, 채우는 코드는 뒤 판에서 온다.
-- - 셋은 `tool.allow` 줄에만 적힌다(아래 check). 머지·API·사람 권한 줄은 늘 기본값이라 기본 키가 넓어져도 전처럼 한 줄이다.
-- - `permission_request.principal_account_id`: 그 요청을 낸 턴을 시킨 사람. 승인할 때 허가 줄로 옮긴다. null 은 「모름」이다.
--
-- 잠금: 두 표에 ACCESS EXCLUSIVE 를 잠깐 쥔다. 상수 기본값이라 줄을 다시 쓰지 않고, check 는 `not valid` 라 표를 훑지 않는다.
-- GRANT: 칸 단위로 준 역할이면 새 칸은 따로 줘야 한다(표 단위 GRANT 는 새 칸을 덮는다). 스위치를 켜거나 다음 판을 올리기 전에 쓰기 역할에
--   account_grant 의 새 칸 셋 select·insert, permission_request.principal_account_id 의 select·update 가 있어야 한다.
-- 되돌리기: alter table account_grant drop constraint account_grant_key_shape, drop column principal_id, drop column repo, drop column repo_path;
--   alter table permission_request drop column principal_account_id;
alter table account_grant
  add column principal_id uuid not null default '00000000-0000-0000-0000-000000000000',
  add column repo text not null default '',
  add column repo_path text not null default '',
  add constraint account_grant_key_shape check (
    (capability = 'tool.allow'
      or (principal_id = '00000000-0000-0000-0000-000000000000' and repo = '' and repo_path = ''))
    and (case when repo = '' then repo_path = '' or left(repo_path, 1) = '/'
              else repo_path <> '' and left(repo_path, 1) <> '/' end)
  ) not valid;
alter table permission_request add column principal_account_id uuid;
