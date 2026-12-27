-- 멈춘 일의 취소를 일의 원본(`auth_work`, 281)에 적는다(`core/wake_origin.rs`) — **적기만** 한다: 읽어 권한을 판정하는 곳은 없다.
--
-- - `canceled_at`·`canceled_by_account_id`·`canceled_via`: 사람이 그 일을 멈춘 때·멈춘 사람·길. 처음 적힌 값이 남고 되돌리지 않는다.
--   - `turn_stop`: 도는 턴을 멈췄다 — 그 턴의 임대에 적힌 일. 모르거나 그 에이전트가 담당이 아니면 아무 일도 고르지 않는다.
--   - `goal_close`: 멈춤 카드로 목적을 닫았다 — 그 목적 글이 세운 뿌리 일과, 카드를 부른 턴의 일(같은 갈래일 때만).
-- - 하위 일에는 따로 적지 않는다. 읽는 쪽은 `CANCELED_SQL` 하나로 자기·조상·뿌리와 그 위임의 결말(`canceled`)을 함께 본다.
-- - 이 판 앞에 멈춘 일은 비어 있다.
--
-- 롤링 배포: 옛 서버는 새 칸을 모른 채 일을 넣는다(빈 값). 옛 서버가 받은 멈춤은 적히지 않는다 — 이 값을 읽는 판정은 이 판이 모두 뜬 뒤에
--   생긴 일에만 쓴다.
-- 잠금: 기본값 없는 칸 셋과 `not valid` check 하나라 행을 훑지 않는다.
-- GRANT(쓰기 역할): `update (canceled_at, canceled_by_account_id, canceled_via) on auth_work`. 없으면 취소만 적히지 않고 멈춤은 그대로 된다.
-- 되돌리기: alter table auth_work drop column canceled_at, drop column canceled_by_account_id, drop column canceled_via;
alter table auth_work
  add column canceled_at timestamptz,
  add column canceled_by_account_id uuid,
  add column canceled_via text,
  add constraint auth_work_cancel_shape check (
    (canceled_at is null and canceled_by_account_id is null and canceled_via is null)
    or (canceled_at is not null and canceled_by_account_id is not null and canceled_via is not null
        and canceled_via in ('turn_stop', 'goal_close'))
  ) not valid;
