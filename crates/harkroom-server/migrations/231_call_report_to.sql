-- 부름의 보고처(`team_delegation.report_to_channel_id`·`report_to_root_id`) — `agent.call` 이 결과를 돌려줄 다른 스레드(P1).
--
-- 부른 쪽이 `reportTo` 인자로 주거나, 서버가 부를 때 한 단계만 보고 정한다(`core/call_report_to.rs`):
--   원인이 다른 스레드의 사람 글 → 그 스레드 · 원인이 내가 넘긴 일의 결말 → 그 부름의 보고처를 물려받기 ·
--   원인이 예약 줄 → 그 줄의 `meta.wake.reportTo` · 같은 스레드 → 없음.
-- 이 마이그레이션은 칸만 더한다 — 있던 행과 보고처 없는 부름은 둘 다 null 이고 지금과 같다. 색인은 두지 않는다(읽는 쪽은 위임 id 로 찾는다).
--
-- 권한: 쓰기 역할은 `team_delegation` INSERT(표 단위, 이미 있음)로 적고, 읽는 쪽은 표 단위 SELECT 로 읽는다 — 더할 GRANT 없음.
--   기동 때 칸 INSERT 권한이 확인되지 않으면 서버는 보고처를 적지 않는다(자동 결정은 조용히 건너뛰고, `reportTo` 인자를 준 부름은 거절).
-- 되돌리기: alter table team_delegation drop column report_to_channel_id, drop column report_to_root_id;
alter table team_delegation
  add column if not exists report_to_channel_id uuid,
  add column if not exists report_to_root_id uuid;
