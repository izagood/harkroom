-- 실행 자격 줄마다 「회사 / 개인」 표시(`core/account_side.rs`). 구독 풀·API 키·기기 로그인은 모두 `exec_credential` 한 줄이라 칸 하나로 셋을 다 적는다.
--
-- - 비어 있으면 「표시 없음」이다. 있던 줄은 모두 비워 둔다 — 이름으로 짐작해 채우지 않는다. 새로 서는 줄도 비어 있다.
-- - 표시는 그 줄의 주인이 로그인한 앱에서만 바꾼다. 이 판에서 이 칸은 턴의 자격 고르기에 쓰이지 않는다.
-- - 기기를 가리지 않는 로컬 줄(`operator_id` 없는 `local`)에는 적지 못한다 — 도는 기기마다 다른 계정이라 한쪽이라고 말할 수 없다.
-- - 키 연결이 다른 비밀이나 다른 주소를 가리키게 바뀌면 트리거가 그 줄의 표시를 지운다 — 다른 계정일 수 있다. 같은 비밀의 값만 새로
--   넣는 것(키 바꾸기)에는 남는다. 함수가 SECURITY DEFINER 인 까닭: 키 연결을 고치는 역할에 이 칸의 GRANT 가 없어도 지워져야 한다.
--
-- 롤링 배포: null 칸 하나와 제약이라 옛 서버는 모른 채 그대로 돈다. 잠금: `exec_credential`·`exec_key_link` 에 짧은 ACCESS EXCLUSIVE(작은 표).
-- GRANT(쓰기 역할): grant update (account_side) on exec_credential to <쓰기 역할>;
--   없으면 표시를 바꾸는 길만 붙지 않는다(읽기는 표 SELECT 로 된다). 나머지는 그대로 돈다.
-- 되돌리기: drop trigger exec_key_link_side_reset on exec_key_link; drop function exec_key_link_side_reset();
--   alter table exec_credential drop column account_side;
alter table exec_credential
  add column account_side text,
  add constraint exec_credential_account_side_check check (
    account_side is null
    or (account_side in ('company', 'personal') and (kind <> 'local' or operator_id is not null))
  );

create function exec_key_link_side_reset() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  update exec_credential set account_side = null
   where key_link_id = new.id and account_side is not null;
  return null;
end $$;
revoke execute on function exec_key_link_side_reset() from public;

create trigger exec_key_link_side_reset after update of secret_id, base_url on exec_key_link
  for each row
  when (old.secret_id is distinct from new.secret_id or old.base_url is distinct from new.base_url)
  execute function exec_key_link_side_reset();
