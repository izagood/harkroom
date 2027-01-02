-- 키마다 고친 claude 명령(권한 모드·추가 인자). 이 마이그레이션만으로는 동작이 바뀌지 않는다.
--
-- - `exec_key_link.command`: `{"permissionMode": "auto"|null, "args": ["--이름=값", …]}`. null 이면 고치지 않은 키다(있던 키는 전부 null).
--   규칙은 `harkroom-proto::exec_key_command` 가 정본이고 서버·오퍼레이터·러너가 각각 다시 본다. 비밀은 넣지 않는다.
-- - 새 GRANT 는 없다 — 칸을 더할 뿐이고 표 권한(185)이 그대로 덮는다.
-- - 롤링 배포: 옛 서버는 이 칸을 읽지도 쓰지도 않고 기본 명령으로 돈다.
alter table exec_key_link
  add column if not exists command jsonb;

alter table exec_key_link
  drop constraint if exists exec_key_link_command_object;
alter table exec_key_link
  add constraint exec_key_link_command_object check (command is null or jsonb_typeof(command) = 'object');
