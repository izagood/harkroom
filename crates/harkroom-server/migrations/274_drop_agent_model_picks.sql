-- migrate: no-transaction
-- contract: v0.5.601(#3276)부터 서버가 이 칸 셋과 표 하나를 읽지도 쓰지도 않는다.
--
-- 에이전트가 다른 에이전트의 모델을 고르던 기능과 하네스별 기본 모델을 걷은(270) 뒤 남은 자리를 지운다.
--
-- - `agent_config.agent_pickable_models`(087) — 다른 에이전트가 고를 수 있던 모델 목록.
-- - `agent_harness.model`·`effort`(248) — 하네스별 기본 모델·생각 깊이. 줄(에이전트가 쓰는 하네스)은 남는다.
-- - `thread_agent_pick_count`(087) — 스레드에서 에이전트가 지정을 바꾼 횟수.
--
-- 남기는 것: `agent_config.model`·`effort`(에이전트 기본값), `thread_agent_model`(사람이 정한 스레드 모델).
--
-- 되돌릴 수 없다 — 값은 따로 떠 두지 않는다. 이 마이그레이션이 적용된 DB 에는 #3276 보다 앞선 서버 판을 붙일 수 없다
-- (옛 판은 임대 모델을 정할 때 `agent_harness.model` 을 읽는다). 판올림은 #3276 이 든 판을 먼저 거친 뒤에 한다.
--
-- 문장마다 따로 커밋한다(no-transaction). 표를 지우면 FK 가 가리키는 `message` 도 ACCESS EXCLUSIVE 로 잠근다 — 한 트랜잭션으로
-- 묶으면 `agent_config` 를 잠근 채 `message` 를 기다려 앱의 쓰기와 서로 기다릴 수 있다. 중간에 멈춰도 `if exists` 라 다시 돌리면
-- 이어진다. 칸·표 삭제는 카탈로그만 고친다(표를 다시 쓰지 않는다).
-- 쓰기 역할 GRANT: 새로 줄 것 없음. 목록에 이 칸·표의 줄이 있으면 뺀다(없는 칸·표의 GRANT 는 실패한다).
alter table agent_config drop column if exists agent_pickable_models;
alter table agent_harness drop column if exists model, drop column if exists effort;
drop table if exists thread_agent_pick_count;
