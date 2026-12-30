-- 한도 표지(`exec_credential_limit`)에 갈래 하나를 더한다: `unreachable` = 「그 기기에서 이 키 줄의 모델 서버에 닿지 못했다」.
--
-- - 기기마다 선다(기기 필수 검사는 그대로 — `key_cap` 만 기기 없이 설 수 있다). 다른 기기의 같은 키는 막지 않는다.
-- - 짧게 선다(서버가 정한다, `core/cred_limit.rs`). 기기가 다시 닿으면 저절로 풀린다.
--
-- 롤링 배포: 검사를 넓히기만 한다. 옛 서버는 이 표지를 키의 한도로 읽어 잠깐 다음 단계로 넘긴다(권한은 넓어지지 않는다).
-- 잠금: ACCESS EXCLUSIVE 를 잠깐 — 살아 있는 표지만 있는 작은 표다. GRANT 는 더 필요 없다.
-- 되돌리기: delete from exec_credential_limit where reason = 'unreachable'; 뒤 검사를 앞 목록으로 되돌린다.
alter table exec_credential_limit drop constraint if exists exec_credential_limit_reason_check;
alter table exec_credential_limit
  add constraint exec_credential_limit_reason_check check (reason in ('quota', 'key_cap', 'auth', 'unreachable'));
