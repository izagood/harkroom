-- 권한용 일(`auth_work`, 281)을 취소로 읽는 범위를 맞춘다(`core/wake_origin.rs` 의 `CANCELED_SQL`) — **적기만** 한다: 이 값으로 권한을
-- 판정하는 곳은 없다.
--
-- - `account.last_off_at`: 에이전트가 마지막으로 꺼져 있던 때. `disabled_at` 이 바뀔 때마다 — 끌 때와 켤 때 모두 — 트리거가 적는다.
--   담당 에이전트가 지금 꺼져 있거나 일이 이 시각까지 생겼으면 그 일은 취소로 읽힌다. 다시 켠 에이전트는 새 부름부터 받는 것과 같은 금이다.
--   지우기도 `disabled_at` 을 채우므로 함께 덮인다. 사람 계정에는 적지 않는다. 이 판 앞에 껐다 켠 적은 비어 있다.
-- - `auth_work.canceled_via` 에 `delegator_stop`(위임자가 `turn.cancel` 로 멈춘 턴의 일)을 더한다. 그때 `canceled_by_account_id` 는 위임자
--   에이전트다.
--
-- 롤링 배포: 옛 서버가 끄고 켠 것도 트리거가 적는다. 옛 서버는 새 값을 쓰지 않는다.
-- 잠금: 기본값 없는 칸 하나, 트리거 하나, `not valid` check 하나라 행을 훑지 않는다.
-- GRANT: 새 쓰기 권한은 없다 — 트리거가 채우는 칸은 쓰기 역할의 칸 권한을 묻지 않는다. 쓰기 역할이 `account` 를 칸마다 읽으면
--   `select (disabled_at, last_off_at) on account` 가 있어야 한다.
-- 되돌리기: drop trigger account_last_off on account; drop function account_last_off(); alter table account drop column last_off_at;
--   check 는 넓은 채로 두어도 옛 서버가 그대로 돈다.
alter table account add column last_off_at timestamptz;

create function account_last_off() returns trigger language plpgsql set search_path = pg_catalog as $$
begin
  new.last_off_at := clock_timestamp();
  return new;
end $$;

create trigger account_last_off before update of disabled_at on account
  for each row when (new.kind = 'agent' and new.disabled_at is distinct from old.disabled_at)
  execute function account_last_off();

alter table auth_work drop constraint auth_work_cancel_shape;
alter table auth_work add constraint auth_work_cancel_shape check (
  (canceled_at is null and canceled_by_account_id is null and canceled_via is null)
  or (canceled_at is not null and canceled_by_account_id is not null and canceled_via is not null
      and canceled_via in ('turn_stop', 'goal_close', 'delegator_stop'))
) not valid;
