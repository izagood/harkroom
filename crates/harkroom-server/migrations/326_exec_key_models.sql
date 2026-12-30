-- 직접 정한 주소의 API 키가 주는 모델 이름 목록(`core/exec_key_models.rs`). 화면에서 고를 때만 쓴다 — 턴을 막거나 권한을 정하지 않는다.
--
-- - 목록은 오퍼레이터가 그 주소에서 받아 온다. 서버는 부르지 않는다.
-- - 자격 줄마다 한 줄. `asked_day`(KST)는 오퍼레이터에 청한 날이다 — 청할 때 먼저 적어, 겹친 턴이 함께 부르지 않고 답이 없어도
--   그날 다시 부르지 않는다.
-- - `ask_*` 는 아직 답을 받지 못한 청함: 어느 임대에, 어느 주소·키 판으로 청했나. 답은 이 칸과 맞을 때 한 번만 받는다.
--   `ask_lease_id` 에 FK 를 걸지 않는다(임대가 먼저 지워져도 된다).
-- - `base_url`: 그 목록을 준 주소. 키의 주소가 바뀌면 목록을 보이지 않는다.
-- - `failed_code`: 마지막으로 못 받은 까닭(정해진 글자만). 주소·키·응답 본문은 어디에도 적지 않는다.
--
-- 롤링 배포: 새 표 하나라 옛 서버는 모른 채 그대로 돈다. 잠금: `exec_credential` 에 FK 를 거는 짧은 잠금뿐이다.
-- GRANT(쓰기 역할) — 새 서버가 뜨기 전에: `select, insert, update` on exec_key_models. 없으면 목록 길만 꺼진다(기동 줄에 적는다).
-- 되돌리기: drop table exec_key_models;
create table if not exists exec_key_models (
  credential_id uuid primary key references exec_credential (id) on delete cascade,
  asked_day     date,
  ask_id        uuid,
  ask_lease_id  uuid,
  ask_base_url  text,
  ask_version   int,
  base_url      text,
  models        jsonb check (models is null or jsonb_typeof(models) = 'array'),
  fetched_at    timestamptz,
  failed_code   text check (failed_code is null or char_length(failed_code) between 1 and 32),
  failed_at     timestamptz
);
