-- 모델 중계가 센 사용량 — 오퍼레이터가 알린 누적값을 서버가 (임대, 비밀, KST 날짜)마다 한 줄로 받는다.
--
-- - 줄은 서버가 만든다: 소유자가 시키지 않은 턴(스위치 `HARKROOM_RELAY_OTHERS`)에 키 값을 내줄 때 0 인 줄 하나. 그 줄을 못 만들면
--   키를 내주지 않는다. 보고는 이 표에 줄이 있는 (임대, 비밀)만 받는다.
-- - 칸은 그날 쓴 양이다. 오퍼레이터는 임대 처음부터의 누적값을 보내고, 서버가 앞날까지의 합을 뺀 만큼을 오늘 줄에 적는다.
--   같은 값을 다시 보내거나 순서가 바뀌어도 큰 값만 남는다.
-- - `reported_at`: 요청이 하나라도 든 보고를 처음 받은 때. 비어 있으면 내주기만 하고 아직 보고가 없다 — 하루 합은 그 임대를
--   러너가 알린 토큰 줄로 센다. 보고가 있으면 러너 줄 대신 이 값을 센다.
-- - `credential_id`: 하루 상한을 견주는 자격 줄. `secret_id` 와 함께 FK 를 걸지 않는다(자격·비밀이 지워져도 쓴 기록은 남는다).
--
-- 롤링 배포: 새 표 하나라 옛 서버는 모른 채 그대로 돈다.
-- 잠금: 새 표를 만들 때 `secret_turn_lease` 에 FK 를 거는 짧은 잠금뿐이다.
-- GRANT(쓰기 역할): `select, insert, update` on model_relay_usage.
--   없으면 하루 합은 전처럼 러너 줄만 세고(기동 줄에 적는다), 소유자가 시키지 않은 턴에는 키를 내주지 않는다. 그 밖은 그대로다.
-- 되돌리기: drop table model_relay_usage;
create table if not exists model_relay_usage (
  lease_id      uuid not null references secret_turn_lease (id) on delete cascade,
  secret_id     uuid not null,
  day           date not null,
  credential_id uuid not null,
  requests      bigint not null default 0 check (requests >= 0),
  estimated     bigint not null default 0 check (estimated >= 0),
  input         bigint not null default 0 check (input >= 0),
  output        bigint not null default 0 check (output >= 0),
  cache_read    bigint not null default 0 check (cache_read >= 0),
  cache_write   bigint not null default 0 check (cache_write >= 0),
  reported_at   timestamptz,
  primary key (lease_id, secret_id, day)
);
create index if not exists model_relay_usage_credential_day_idx on model_relay_usage (credential_id, day);
