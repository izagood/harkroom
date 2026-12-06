-- 커스텀 키 줄의 모델·추가 env(소유자 결정 2026-12-07). 직접 주소로 넣은 키 연결에만 채운다 — 공급자 표 줄은 비워 둔다.
--
-- - `model`: 그 키로 도는 턴의 모델 이름(claude-code 는 ANTHROPIC_MODEL 류 env 로 간다). 없으면 null.
-- - `env`: 그 턴에 더 붙일 설정 env `{이름: 값}`. 이름·값 규칙은 `harkroom-proto::exec_key_env` 가 정본이고 서버·오퍼레이터·
--   러너가 각각 다시 본다. 비밀은 여기 넣지 않는다(토큰 칸, 봉인된 비밀).
-- - 새 GRANT 는 없다 — 칸을 더할 뿐이고 표 권한(185)이 그대로 덮는다.
alter table exec_key_link
  add column if not exists model text,
  add column if not exists env jsonb not null default '{}'::jsonb;

alter table exec_key_link
  drop constraint if exists exec_key_link_env_object;
alter table exec_key_link
  add constraint exec_key_link_env_object check (jsonb_typeof(env) = 'object');
