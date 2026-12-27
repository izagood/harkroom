-- 서버 env 로만 정하던 워크스페이스 값을 DB 로 옮긴다(소유자 결정 2026-12-07, env 정리 ⑤-a). 화면(설정 칸)은 따로 온다.
--
-- 값이 null 이면 지금처럼 env 를 읽고, env 도 없으면 코드 기본값이다(DB → env → 기본). 그래서 이 마이그를 깔아도 운영
-- 동작은 바뀌지 않는다 — 관리자가 값을 적은 뒤에 매니페스트의 env 를 지운다.
--
-- workspace_profile(행 하나, 077) — 워크스페이스 전체 값:
-- - review_gates: 게이트별 검토자(`security=<uuid>,<uuid>;designer=<uuid>`, env HARKROOM_REVIEW_GATES 와 같은 꼴).
--   꼴 판정은 `review_verdict::Gates::parse` 가 정본이다 — 한 군데라도 틀리면 빈 목록으로 읽는다(반쯤 읽은 설정으로 열지 않는다).
-- - merge_scope_owners: 범위 카드를 받는 저장소 owner(`a,b`, env HARKROOM_MERGE_SCOPE_OWNERS). 꼴은 `merge_scope::Owners::parse`.
-- - key_daily_token_cap: 실행용 키 하루 가중 토큰 상한의 기본값(env HARKROOM_KEY_DAILY_TOKEN_CAP).
-- - root_turn_cap: 뿌리 작업 하나의 턴 수 상한(env HARKROOM_ROOT_TURN_CAP).
-- - background_daily_max: 백그라운드 회차 하루 합(env HARKROOM_BACKGROUND_DAILY_MAX). 0 은 끔. **null 은 기본(50)이다** —
--   env 의 빈 문자열(=0, 끔)과 다르다. 칸을 비웠다고 백그라운드가 꺼지면 안 된다.
--
-- agent_config — 에이전트별 값(null = 워크스페이스 env·기본):
-- - turn_cap: 동시 턴 상한(env HARKROOM_AGENT_TURN_CAP). 0 은 상한 없음.
-- - self_piece_cap: 자기 조각 수 상한(env HARKROOM_SELF_PIECE_CAP). 0 은 상한 없음.
--
-- 범위는 화면 검증과 같다. 새 칸의 GRANT(읽기 SELECT·쓰기 UPDATE)는 배포 쪽 권한 목록에 더한다 — 없으면 읽는 쪽은 env 로
-- 머문다(권한 확인이 실패하면 DB 칸을 읽지 않는다).
alter table workspace_profile
  add column if not exists review_gates text,
  add column if not exists merge_scope_owners text,
  add column if not exists key_daily_token_cap bigint,
  add column if not exists root_turn_cap integer,
  add column if not exists background_daily_max integer;

alter table workspace_profile
  add constraint workspace_profile_review_gates_len check (review_gates is null or length(review_gates) <= 8192),
  add constraint workspace_profile_merge_scope_owners_len check (merge_scope_owners is null or length(merge_scope_owners) <= 4096),
  add constraint workspace_profile_key_daily_token_cap_range check (key_daily_token_cap is null or key_daily_token_cap between 1 and 1000000000000000),
  add constraint workspace_profile_root_turn_cap_range check (root_turn_cap is null or root_turn_cap between 1 and 10000),
  add constraint workspace_profile_background_daily_max_range check (background_daily_max is null or background_daily_max between 0 and 1000);

alter table agent_config
  add column if not exists turn_cap integer,
  add column if not exists self_piece_cap integer;

alter table agent_config
  add constraint agent_config_turn_cap_range check (turn_cap is null or turn_cap between 0 and 256),
  add constraint agent_config_self_piece_cap_range check (self_piece_cap is null or self_piece_cap between 0 and 256);
