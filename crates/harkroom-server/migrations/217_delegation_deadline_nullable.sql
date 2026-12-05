-- 위임 기한 칸 닫기 1단계(N9f). `team_delegation.deadline_at` 은 D3 에서 기한 스윕이 읽기를 멈춘 뒤로 아무 판단에도 쓰이지 않았다
-- (남은 쓰임은 위임 행을 만들 때 적기·담당 글마다 뒤로 밀기·inbox 의 `delegatedBy.deadlineAt`·하위 작업 `due_at` 베끼기뿐).
-- 이 판의 서버는 이 칸을 더 읽거나 밀지 않는다. 다만 롤링·되돌리기 중 옛 판의 inbox 조회가 이 칸을 not null 로 읽으므로
-- 행을 넣을 때는 아무 값(지금+1일)을 계속 적는다. 여기서는 다음 단계(적기 중단)가 옛 판 없이 행을 넣을 수 있도록 not null 만 미리 푼다.
--
-- - 칸 자체(와 `team_delegation_due_idx`)는 **남긴다**. 롤링 배포 중 옛 판 서버는 아직 이 칸을 적고 밀므로, 지우면 옛 판의
--   위임 쓰기가 깨진다. 칸 DROP 은 이 판이 모든 테넌트에 올라간 뒤 따로 하는 2단계 마이그레이션이다.
-- - 쓰기 역할 GRANT: 새로 필요한 것 없음. 이 판은 `team_delegation.deadline_at` 의 UPDATE 를 더 쓰지 않는다 — 회수는 운영(homelab)
--   몫이고, 칸 단위 권한이라 2단계 DROP 때 함께 사라진다.
alter table team_delegation alter column deadline_at drop not null;
