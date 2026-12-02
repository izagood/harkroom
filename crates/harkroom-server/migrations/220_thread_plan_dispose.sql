-- 계획판의 단계 처분 스냅숏 — 처분 훑기(`loops::plan_dispose`)가 본 미처분 단계를 적어 두고, 읽기 답이 문서와 대조해 싣는다.
-- 모양: `{"at": 초, "steps": {"<단계 id>": {"shape", "state", "since": 초, "wokenAt": 초?, "reviewAt": 초?, "sig": {…}}}}`(초는 epoch).
-- 계획 문서(`doc`)·`rev`·`updated_at` 과 따로 움직인다 — 이 칸을 고쳐도 판은 바뀐 것이 아니다.
-- 스위치(`HARKROOM_PLAN_DISPOSE`)가 `turn`·`on` 이 아니면 아무도 읽거나 쓰지 않는다(동작 변화 없음).
--
-- 옛 시계 칸 `stall`(196)은 이 판부터 읽지도 쓰지도 않는다. 칸은 다음 판의 마이그레이션에서 지운다(돌던 옛 판이 읽는 동안은 둔다).
--
-- 쓰기 역할 GRANT: `thread_plan` 의 `dispose` 칸 SELECT·UPDATE. 없으면 스냅숏만 빠지고 나머지는 그대로 돈다.
-- 읽기 역할: `thread_plan` SELECT 가 표 단위면 더 줄 것이 없다(칸 단위면 `dispose` 칸 SELECT).
alter table thread_plan add column if not exists dispose jsonb not null default '{}'::jsonb;
