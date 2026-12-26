-- 기기 키 — 오퍼레이터가 서버와 직접 이어질 때 쓰는 공개키(Ed25519)와, 그 키를 가졌는지 확인하는 1회용 값.
--
-- - `operator_device_key`: 한 오퍼레이터에 하나, 한 공개키는 한 오퍼레이터에만. **로그인을 대신하지 않는다** — 직접 연결을 받아 줄
--   기기를 거르는 데만 쓰고, 요청의 인증은 지금처럼 세션·오퍼레이터 토큰이 한다.
--   유효한지는 읽을 때 본다: 오퍼레이터가 폐기되지 않았고(`operator.revoked_at`) 소유자가 지금도 owner·admin 일 때만.
--   그래서 오퍼레이터 폐기·계정 삭제·역할 내림에 이 표를 따로 고치지 않는다.
-- - `operator_device_challenge`: 등록할 때 서명할 값의 해시. 오퍼레이터당 하나, 한 번 쓰면 지운다. 메모리가 아니라 표에 두는 까닭은
--   서버가 여럿이면 값을 준 서버와 서명을 받는 서버가 다를 수 있어서다.
--
-- 롤링 배포: 새 표 둘뿐이라 옛 서버는 모른 채 그대로 돈다.
-- 잠금: 새 표를 만들 때 `operator` 에 FK 를 거는 짧은 잠금뿐이다(훑을 행이 없다).
-- GRANT(쓰기 역할): `select, insert, update, delete` on operator_device_key, operator_device_challenge.
--   없으면 기기 키 라우트만 503 `device_key_unavailable` 로 답하고 나머지는 그대로 돈다.
-- 되돌리기: drop table operator_device_challenge; drop table operator_device_key;
create table operator_device_key (
  operator_id   uuid primary key references operator (id) on delete cascade,
  public_key    text not null unique check (public_key ~ '^[0-9a-f]{64}$'),
  registered_at timestamptz not null default now()
);

create table operator_device_challenge (
  operator_id uuid primary key references operator (id) on delete cascade,
  nonce_hash  text not null,
  expires_at  timestamptz not null
);
