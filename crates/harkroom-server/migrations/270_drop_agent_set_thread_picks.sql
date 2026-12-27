-- 에이전트가 다른 에이전트를 부르며 정한 스레드 모델·실행 자격 지정(`set_by_kind = 'agent'`)을 지운다.
--
-- 에이전트가 고르는 길을 이 판에서 걷었다(소유자 결정, 2026-12-25). 턴의 모델·자격을 읽는 문장은 누가 정했는지 보지 않으므로,
-- 줄을 남기면 그 스레드는 계속 그 값으로 돈다. 지우면 다음 턴부터 에이전트의 원래 설정으로 정해진다 — 지정이 없는 스레드와 같다.
--
-- - 사람(`human`)이 정한 줄은 건드리지 않는다.
-- - `set_by_kind` 의 검사 제약과 기본값은 그대로 둔다 — 앞 판으로 되돌려도 그 판의 쓰기가 깨지지 않는다.
-- - 허용 목록(`agent_config.agent_pickable_models`)·횟수 표(`thread_agent_pick_count`)·`agent_harness.model` 은 다음 판에서 지운다.
-- - 되돌릴 수 없다(지운 줄은 백업에서만 살아난다). 다시 돌아도 결과가 같다.
delete from thread_agent_model where set_by_kind = 'agent';
delete from thread_agent_credential where set_by_kind = 'agent';
