-- 338 — 에이전트마다 **돌 수 있다고 마지막으로 알린 기기**를 적는다. 도는 기기를 「쓰는 차례」의 줄에서 정할 때
-- (`HARKROOM_RUN_DEVICE=on`) 새로 돌게 된 기기와 뺐다가 다시 들어온 기기를 책임자에게 알리려면 앞의 것과 견줄 자리가 있어야 한다.
--
-- - 이 표로 도는 기기를 정하지 않는다. 읽는 곳은 알림(`core/run_device_notice.rs`)뿐이다.
-- - 줄이 없는 에이전트 = 아직 견줄 것이 없다. 처음에는 적기만 하고 알리지 않는다.
-- - `rev`: 알릴 때마다 오른다 — 같은 기기가 다시 들어와도 새 알림이 되게 하는 멱등 열쇠의 조각이다.
--
-- 롤링 배포: 새 표 하나뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다(스위치를 켠 서버가 기동할 때 적는다).
-- 쓰기 역할 GRANT: select, insert, update. 없으면 이 알림만 꺼지고 기동 로그에 적힌다.
-- 되돌리기: drop table agent_run_device_known;
create table if not exists agent_run_device_known (
  agent_id   uuid primary key references account(id) on delete cascade,
  devices    uuid[] not null default '{}',
  rev        integer not null default 0,
  updated_at timestamptz not null default now()
);
