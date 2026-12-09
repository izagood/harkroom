-- 보고처 칸(`team_delegation.report_to_root_id`, 231) 부분 색인 — 스레드 상태 판정(`thread_status_facts` 의
-- `open_report_delegation`)이 「이 스레드를 보고처로 둔 위임」을 판정할 때마다 찾는다. 231 은 위임 id 로만 읽어서 색인을 두지 않았다.
-- 보고처가 있는 위임만 담는다(대부분의 위임은 같은 스레드라 null).
--
-- 권한: 바꾸지 않는다(색인만). 읽는 쪽은 `team_delegation`·`team_delegation_item` 표 단위 SELECT 로 읽는다.
-- 되돌리기: drop index if exists team_delegation_report_to_idx;
create index if not exists team_delegation_report_to_idx on team_delegation (report_to_root_id)
  where report_to_root_id is not null;
