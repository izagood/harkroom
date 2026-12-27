-- 러너 버전을 **기기(오퍼레이터)마다** 적는다. 한 에이전트의 러너는 배정된 기기 말고도 허용된 기기에서 함께 돌 수 있어서,
-- 에이전트마다 한 줄인 `agent_runner_version`(013)으로는 「어느 기기가 띄운 러너의 버전인가」를 알 수 없다.
--
-- - 화면은 이 줄의 버전을 **같은 기기**의 `operator.version` 과 견준다(`desktop/src/lib/runnerVersions.ts`).
-- - `seen_at` 은 013 과 달리 러너가 폴하는 동안 계속 새로 적힌다(`core/runner_device.rs` 의 간격). 이제 그 기기에서 돌지 않는
--   러너의 옛 줄을 지금 도는 러너로 읽지 않기 위해서다.
-- - 013 은 그대로 적는다 — 옛 앱이 읽는 `runnerVersion` 이 거기서 나온다.
--
-- 롤링 배포: 새 표 하나뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다 — 러너의 다음 폴이 채운다.
-- 쓰기 역할 GRANT: select, insert, update. 없으면 이 기록만 꺼지고 화면은 「버전 모름」이 된다.
-- 되돌리기: drop table agent_runner_device;
create table if not exists agent_runner_device (
  agent_id    uuid not null references account(id) on delete cascade,
  operator_id uuid not null references operator(id) on delete cascade,
  version     text not null,
  seen_at     timestamptz not null default now(),
  primary key (agent_id, operator_id)
);
create index if not exists agent_runner_device_operator_idx on agent_runner_device (operator_id);
