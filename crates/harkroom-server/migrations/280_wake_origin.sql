-- 깨움의 출처와 권한용 일 — 적는 칸만(`core/wake_origin.rs`). 이 판에서 이 칸을 읽어 판정하는 곳은 없다(동작 변화 없음).
--
-- - `wake.origin`: 그 깨움을 낳은 길(글로 부름·위임·예약·PR 감시 …). 깨움 행을 쓰는 함수가 늘 적는다.
-- - `wake.auth_work_id` · `agent_wake.auth_work_id` · `secret_turn_lease.auth_work_id`: 그 깨움·예약·턴이 잇는 일(`work.id`).
--   **정확히 아는 때만** 적고, 모르면 비운다(null = 「모름」). 있던 `wake.work_id`·`work.parent_id` 는 「가장 새 열린 일」을 고른
--   근삿값이 섞여 있어 권한에 쓰지 않는다 — 그 값을 이 칸으로 옮겨 담지도 않는다. 있던 행은 비운 채 둔다.
--   FK 는 없다(265·268 과 같은 까닭): 일이 지워져도 감사에 id 가 남고, 읽는 쪽은 없는 일이면 닫는다. 깨움 넣기가 FK 로 실패하는 일도 없다.
--
-- 롤링 배포(`docs/operations.md` 12절): 옛 서버는 새 칸을 모른 채 `wake` 에 넣고 고친다.
-- - `origin` 의 기본값 `unrecorded`(안 적힘)가 옛 서버의 insert 와 있던 행을 받는다. 그래서 옛 서버의 깨움이 막히지 않는다.
--   새 서버는 이 값을 적지 않는다(적는 함수의 인자 형에 없다). null 은 `not null` 이 거절한다.
-- - 기본값을 걷어 칸을 빼먹은 insert 까지 거절하는 것은 옛 서버가 모두 내려간 **다음 릴리스** 몫이다(contract).
-- - 아래 check 둘은 있던 행·옛 서버가 쓰거나 고치는 행에서 늘 참이다(`unrecorded` + 빈 일).
-- - 옛 서버로 되돌려도 칸이 남아 있으면 그대로 돈다.
--
-- 잠금: 상수 기본값이라 행을 다시 쓰지 않고, check 는 `not valid` 라 표를 훑지 않는다. 인덱스 없음.
-- GRANT: `wake`·`agent_wake`·`secret_turn_lease` 의 insert 는 표 단위라 새 칸도 덮는다. 일을 잇는 데는 쓰기 역할에
--   `select (auth_work_id)` 가 세 표에 있어야 한다(표 단위 select 면 이미 덮는다). 없으면 출처만 적고 일은 비운다.
-- 되돌리기: alter table wake drop column origin, drop column auth_work_id; alter table agent_wake drop column auth_work_id;
--   alter table secret_turn_lease drop column auth_work_id;
alter table wake
  add column origin text not null default 'unrecorded',
  add column auth_work_id uuid,
  add constraint wake_origin_known check (origin in (
    'unrecorded',
    'human_post', 'human_reply', 'message_edit', 'ask_answered', 'ask_closed', 'ask_step', 'ui_action',
    'agent_call', 'system_line', 'automation', 'plan_auto', 'plan_start', 'scheduled_post',
    'delegation', 'delegation_done', 'delegation_update',
    'scheduled', 'quota_wait', 'objective_loop', 'switch_trial',
    'pr_watch', 'pr_watch_lead'
  )) not valid,
  add constraint wake_auth_work_has_origin check (auth_work_id is null or origin <> 'unrecorded') not valid;
alter table agent_wake add column auth_work_id uuid;
alter table secret_turn_lease add column auth_work_id uuid;
