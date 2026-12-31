-- 342 — 「사용량 올리기」는 안내를 한 번 확인한 사람의 기기만 시작한다(소유자 결정 2026-12-31).
--
-- 자동으로 등록된 기기와 이미 등록돼 있던 기기는 안내를 볼 자리가 없는데도 켜진 채로 시작한다(340 의 기본값). 그래서 사람마다, 이
-- 서버에서 한 번 확인받는다. 줄이 있으면 확인한 것이다. 확인 전에는 서버가 기기에 꺼짐을 알리고, 보고가 와도 저장하지 않는다.
--
-- - 기기마다의 스위치(`operator.usage_upload`)는 그대로다. 확인 전에 끈 기기는 확인한 뒤에도 꺼져 있다.
-- - 확인 전에 저장된 값이 남지 않도록 있던 줄은 비운다. 다시 재면 생기는 값이다.
--
-- 쓰기 역할 GRANT(없으면 이 기능 전체가 꺼지고, 앱에도 안내가 뜨지 않는다):
--   grant select, insert on provider_usage_notice to <쓰기 역할>;
-- 되돌리기: 앞 판은 확인을 보지 않고 받는다. 쓰기 역할의 `provider_usage` 권한을 **먼저** 거둔 뒤 서버를 앞 판으로 돌린다.
--           이 표는 두어도 된다(앞 판이 읽지 않는다).

create table if not exists provider_usage_notice (
  account_id   uuid primary key references account (id) on delete cascade,
  confirmed_at timestamptz not null default now()
);

truncate table provider_usage;
