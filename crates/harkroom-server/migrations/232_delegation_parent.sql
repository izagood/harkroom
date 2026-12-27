-- 부름의 부모 위임(`team_delegation.parent_delegation_id`) — 이 부름이 어느 의무를 하다가 선 것인지(F1c-pw2).
--
-- 경로 대기 판정(`core/path_wait.rs`)은 윗줄(나를 넘긴 쪽이 맡은 의무)을 「먼저 선 의무」로 세지 않는다. 지금은 윗줄을 계정으로
-- 거슬러 올라, 넘긴 계정이 같은 스레드에서 맡은 관계없는 의무까지 빠진다. 이 칸은 윗줄을 위임 사슬로 따라갈 근거다.
-- 서버가 부를 때 이 턴을 깨운 글 한 단계만 보고 정한다(`core/call_parent.rs`):
--   원인이 내가 담당인 열린 위임 글 → 그 위임 · 원인이 내가 넘긴 일의 결말 → 그 부름의 부모를 물려받기 · 그 밖 → null.
-- 이 마이그레이션은 칸만 더한다 — 있던 행과 부모를 모르는 부름은 null 이고 판정은 지금처럼 계정으로 오른다. 색인은 두지 않는다
-- (읽는 쪽은 스레드로 좁힌 열린 위임 몇 줄에서 id 로 오른다).
--
-- 권한: 쓰기 역할은 `team_delegation` INSERT(표 단위, 이미 있음)로 적고, 읽는 쪽은 표 단위 SELECT 로 읽는다 — 더할 GRANT 없음.
-- 되돌리기: alter table team_delegation drop column parent_delegation_id;
alter table team_delegation
  add column if not exists parent_delegation_id uuid references team_delegation(id) on delete set null;
