-- 허가 요청에 저장소와 위치 — 파일의 코드를 실행하는 명령의 7일 허가를 어디에 묶을지(`core/grant_place.rs`). 승인할 때 `account_grant` 의
-- 같은 이름 칸(278)으로 옮긴다.
--
-- - `repo`: 소문자 `owner/name`. 저장소가 아니면 ''. `repo_path`: 저장소 안의 위치(뿌리는 `.`), 저장소가 아니면 절대 경로.
-- - 둘 다 null 이면 「묶을 위치가 없거나 재지 못함」이다. 위치가 있어야 하는 명령이면 null 로는 7일 승인을 저장하지 않는다.
-- - 값은 오퍼레이터가 잰 것만 적는다. 이 판에서는 적는 길이 꺼져 있다.
--
-- 롤링 배포: null 을 받는 칸 둘이라 옛 서버의 저장 문장이 그대로 돈다.
-- 잠금: `permission_request` 에 ACCESS EXCLUSIVE 를 잠깐. 줄을 다시 쓰지 않고, check 는 `not valid` 라 훑지 않는다.
-- GRANT: 켜기 전에 쓰기 역할에 두 칸의 select·update, 읽기 역할에 select, 쓰기 역할에 `account_grant` 의 repo·repo_path insert.
--   표 단위 권한이면 더 줄 것이 없다.
-- 되돌리기: alter table permission_request drop constraint permission_request_place_shape, drop column repo, drop column repo_path;
alter table permission_request
  add column repo text,
  add column repo_path text,
  add constraint permission_request_place_shape check (
    (repo is null) = (repo_path is null)
    and (repo is null or (
      repo_path <> ''
      and (repo = '') = (left(repo_path, 1) = '/')
      and octet_length(repo) <= 201 and octet_length(repo_path) <= 1024
    ))
  ) not valid;
