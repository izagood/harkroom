-- contract: 278 이 나간 판부터 서버의 모든 저장 문장이 `on conflict on constraint account_grant_pkey` 다 — 칸 이름으로 기본 키를 짚는 코드는 없다.
--
-- `account_grant` 의 기본 키에 시킨 사람·저장소·위치를 넣는다(칸은 278). 같은 규칙이라도 사람이나 위치가 다르면 다른 줄이다.
--
-- - 기본 키 이름과 앞 세 칸의 차례는 그대로다 — 저장 문장이 이름으로 짚고, 앞 세 칸으로 찾는 읽기가 같은 색인을 쓴다.
-- - `principal_id` 는 도구 허가와 머지 허가에, `repo`·`repo_path` 는 도구 허가에만 적을 수 있다(머지는 scope 에 이미 저장소가 있다).
--   나머지 허가는 늘 기본값이라 기본 키가 넓어져도 전처럼 한 줄이다. 머지 줄에 시킨 사람을 적는 코드는 뒤 판에서 온다.
-- - 색인 한 줄은 약 2,700 바이트까지라 위치와 저장소의 길이를 막는다. 넘는 위치에는 7일 허가를 주지 않는다.
--
-- 앞 조건: 278 이 든 판이 모든 파드에서 돌고 있어야 한다. 그보다 앞 판의 저장 문장(`on conflict (account_id, capability, scope)`)은 이 뒤로 실패한다.
-- 잠금: `account_grant` 에 ACCESS EXCLUSIVE 를 쥔 채 색인을 새로 만들고 제약을 확인한다. 줄 수에 비례한다.
-- GRANT: 표 단위 권한이면 더 줄 것이 없다. 칸 단위면 이 표를 읽는 역할에 repo·repo_path 의 select 가 있어야 한다.
-- 되돌리기: 서버는 278 이 든 판까지만 되돌린다. 기본 키는 그대로 둬도 된다.
alter table account_grant
  drop constraint account_grant_key_shape,
  drop constraint account_grant_pkey,
  add constraint account_grant_pkey primary key (account_id, capability, scope, principal_id, repo, repo_path),
  add constraint account_grant_key_shape check (
    (capability in ('tool.allow', 'repo.merge') or principal_id = '00000000-0000-0000-0000-000000000000')
    and (capability = 'tool.allow' or (repo = '' and repo_path = ''))
    and (case when repo = '' then repo_path = '' or left(repo_path, 1) = '/'
              else repo_path <> '' and left(repo_path, 1) <> '/' end)
    and octet_length(repo) <= 201 and octet_length(repo_path) <= 1024
  );
