-- 350 — 샌드박스 안의 일과 밖의 일이 함께 도는 기기라고 주인에게 **이미 알린 기기**를 적는다. 알림은 기기마다 한 번뿐이다.
-- 글 쓰기의 멱등 열쇠는 보존 기간이 지나면 지워지므로 그것만으로는 「한 번」을 지킬 수 없다.
--
-- `device_id` 는 `coalesce(operator.first_operator_id, operator.id)`(339) — 다시 등록한 기기도 같은 기기라 또 알리지 않는다. 맨 처음
-- 줄이 지워져도 남은 등록은 같은 기기이므로 외래 키를 걸지 않는다.
--
-- 읽고 쓰는 곳은 알림(`core/mixed_device_notice.rs`)뿐이다. 줄이 없는 기기 = 아직 알리지 않았다.
--
-- 롤링 배포: 새 표 하나뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다.
-- 쓰기 역할 GRANT: select, insert. 없으면 이 알림만 꺼지고 기동 로그에 적힌다.
-- 되돌리기: drop table operator_mixed_notice;
create table if not exists operator_mixed_notice (
  device_id uuid primary key,
  told_at   timestamptz not null default now()
);
