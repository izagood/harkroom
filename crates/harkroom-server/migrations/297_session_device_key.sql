-- 폰의 기기 키 — 앱이 서버와 직접 이어질 때 쓰는 공개키(Ed25519)와, 그 키를 가졌는지 확인하는 1회용 값.
--
-- - 폰에는 `operator` 행이 없어 **로그인 세션에 묶는다**(`session` on delete cascade, `push_device` 와 같다). 로그아웃·비밀번호 변경·
--   재설정·계정 삭제가 모두 세션 행을 지우므로 키도 함께 끝난다.
-- - `session_device_key`: 한 세션에 하나, 한 공개키는 한 세션에만. **로그인을 대신하지 않는다.** 유효한지는 읽을 때 본다: 세션이 만료되지
--   않았고 계정이 살아 있고 지금도 owner·admin 일 때만. 감사와 화면은 세션 해시가 아니라 `id` 를 쓴다.
-- - `session_device_challenge`: 서명할 값의 해시. 세션당 하나, 한 번 쓰면 지운다.
--
-- 롤링 배포: 새 표 둘뿐이라 옛 서버는 모른 채 그대로 돈다.
-- 잠금: 새 표를 만들 때 `session` 에 FK 를 거는 짧은 잠금뿐이다(훑을 행이 없다).
-- GRANT(쓰기 역할): `select, insert, update, delete` on session_device_key, session_device_challenge.
--   없으면 폰 기기 키 라우트만 503 `device_key_unavailable` 로 답하고 나머지는 그대로 돈다.
-- 되돌리기: drop table session_device_challenge; drop table session_device_key;
create table session_device_key (
  id                 uuid primary key default gen_random_uuid(),
  session_token_hash text not null unique references session (token_hash) on delete cascade,
  public_key         text not null unique check (public_key ~ '^[0-9a-f]{64}$'),
  registered_at      timestamptz not null default now()
);

create table session_device_challenge (
  session_token_hash text primary key references session (token_hash) on delete cascade,
  nonce_hash         text not null,
  expires_at         timestamptz not null
);
