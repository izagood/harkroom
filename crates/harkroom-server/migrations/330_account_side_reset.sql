-- 「회사 / 개인」 표시(325)가 틀린 채 남는 두 길에서 표시를 지운다. 지워진 줄은 「표시 없음」이고, 주인이 다시 적는다.
--
-- - 풀은 (주인, 하네스, 풀 이름)으로 한 줄이라, 다른 기기가 같은 이름의 풀을 올리면 그 줄에 합쳐진다. 표시를 적을 때 보지 못한 계정일 수 있으므로
--   풀에 기기가 **새로** 붙으면 지운다. 이미 붙은 기기가 수를 다시 보고하는 것(`on conflict do update`)은 UPDATE 라 남는다.
-- - 키 줄의 비밀에 **비밀 주인이 아닌** 계정이 새 판을 넣으면(에이전트가 만든 비밀의 회전 등) 지운다. 주인이 값을 바꾸는 것에는 남는다.
-- - 줄을 먼저 잠근 뒤 지운다: 표시를 적는 중이거나 표시로 판정하는 중(`account_side::crosses`)인 트랜잭션이 있으면 끝나기를 기다린다.
-- - SECURITY DEFINER 인 까닭은 325 와 같다: 기기 보고와 비밀을 쓰는 역할에 이 칸의 GRANT 가 없어도 지워져야 한다.
--
-- 롤링 배포: 트리거 둘뿐이라 옛 서버는 그대로 돈다. 잠금: `credential_presence`·`secret_version` 에 짧은 SHARE ROW EXCLUSIVE. 새 GRANT 없음.
-- 되돌리기: drop trigger credential_presence_side_reset on credential_presence; drop trigger secret_version_side_reset on secret_version;
--   drop function credential_presence_side_reset(); drop function secret_version_side_reset();
create function credential_presence_side_reset() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  perform 1 from exec_credential where id = new.credential_id and kind = 'pool' for no key update;
  update exec_credential set account_side = null
   where id = new.credential_id and kind = 'pool' and account_side is not null;
  return null;
end $$;
revoke execute on function credential_presence_side_reset() from public;

create trigger credential_presence_side_reset after insert on credential_presence
  for each row execute function credential_presence_side_reset();

create function secret_version_side_reset() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if exists (select 1 from secret s where s.id = new.secret_id and s.owner_account_id = new.created_by) then
    return null;
  end if;
  perform 1 from exec_credential c join exec_key_link k on k.id = c.key_link_id
   where k.secret_id = new.secret_id order by c.id for no key update of c;
  update exec_credential c set account_side = null from exec_key_link k
   where k.id = c.key_link_id and k.secret_id = new.secret_id and c.account_side is not null;
  return null;
end $$;
revoke execute on function secret_version_side_reset() from public;

create trigger secret_version_side_reset after insert on secret_version
  for each row execute function secret_version_side_reset();
