-- 「한곳에서 넣은 키」의 표지 한 칸. 이 마이그레이션만으로는 동작이 바뀌지 않는다.
--
-- `exec_key_link.kept` — 에이전트를 고르지 않고 넣은 키의 연결이다(true). 마지막 에이전트 목록에서 빠져도 키(줄·연결·비밀)가
--   남는다. 지우기는 키 주인이 `DELETE /exec/keys/{credentialId}` 로 한다.
--   - 있던 연결은 전부 false 다 — 에이전트마다 넣은 키(230)는 지금처럼 마지막 목록에서 빠질 때 같이 지워진다.
--   - 칸을 모르는 앞선 서버 판이 넣은 연결도 기본값 false 로 선다.
--
-- 새 GRANT 는 없다 — 쓰기 역할은 `exec_key_link` 표 전체의 SELECT·INSERT 를 이미 가진다(185).
-- 다시 돌려도 같다(`if not exists`). 상수 기본값이라 표를 다시 쓰지 않는다.
alter table exec_key_link
  add column if not exists kept boolean not null default false;
