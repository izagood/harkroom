-- 「키 넣기 한 동작」(K1)의 표지 한 칸. 이 마이그레이션만으로는 동작이 바뀌지 않는다.
--
-- `secret.exec_entered` — 실행 줄에서 「키 넣기」로 만든 비밀이다(true). 그 비밀은 키 줄 하나와 수명을 같이한다:
--   키 줄 → 키 연결(`exec_key_link.secret_id`) → 이 비밀. 어느 에이전트의 줄인지는 그 사슬로 읽는다(칸을 따로 두지 않는다).
--   - 있던 비밀은 전부 false 다 — 따로 만든 키 연결·비밀(옛 줄)은 지금 동작 그대로다.
--   - 칸은 처음부터 기본값을 갖는다: 이 칸을 모르는 앞선 서버 판이 판올림 도중 넣은 비밀도 false 로 선다.
--   - 이 칸을 쓰는 곳은 `core/exec_key_enter.rs` 하나다(INSERT). 읽는 길(비밀 목록·줄 빼기·이름으로 꺼내기 막기)은 뒤 판에서 붙는다.
--
-- 다시 돌려도 같다(`if not exists`).
-- 쓰기 역할 GRANT: `secret.exec_entered` INSERT·SELECT. 없으면 Rust 는 키 넣기 길만 붙이지 않는다(나머지는 그대로 돈다).
alter table secret
  add column if not exists exec_entered boolean not null default false;
