-- 위임 이어짐 W1 — 깨움 행(`wake.delegation_id`)과 턴 임대(`secret_turn_lease.delegation_id`)에 그 깨움·턴을 낳은 위임 id.
--
-- 지금은 담당·위임자를 깨울 때 위임 id 를 버리고, 닫기·update·늦은 보고·보고처·부모를 「가장 최근 위임」으로 다시 맞힌다.
-- 이 칸은 서버가 깨울 때 위임 id 를 찍고(wake) 임대를 낼 때 옮겨(lease) 한 줄로 잇는 자리다(`core/delegation_thread.rs`).
-- 이 마이그레이션은 칸만 더한다 — 있던 행은 null 이고, null 은 「모름」이라 지금처럼 추론한다. 읽는 곳은 아직 없다(W2).
-- 위임 행이 지워지면 이 칸만 비운다(행은 남는다).
--
-- 권한: `wake` 는 쓰기 역할에 표 단위 SELECT·UPDATE 가 있어 더할 것이 없다. `secret_turn_lease` 는 칸 단위 UPDATE 라
--   `grant update (delegation_id) on secret_turn_lease to <쓰기 역할>;` 이 필요하다. 기동 때 권한이 확인되지 않으면 서버는 찍지 않는다.
-- 되돌리기: alter table wake drop column delegation_id; alter table secret_turn_lease drop column delegation_id;
alter table wake
  add column if not exists delegation_id uuid references team_delegation(id) on delete set null;
alter table secret_turn_lease
  add column if not exists delegation_id uuid references team_delegation(id) on delete set null;

-- 위임 행을 지울 때 FK 가 두 표를 훑지 않게 — 찍힌 행만 담는다.
create index if not exists wake_delegation_idx on wake (delegation_id) where delegation_id is not null;
create index if not exists secret_turn_lease_delegation_idx on secret_turn_lease (delegation_id)
  where delegation_id is not null;
