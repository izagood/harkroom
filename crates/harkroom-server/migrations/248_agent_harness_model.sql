-- H3(H0 D4·D5) — 하네스별 기본 모델. 설계 최종 시안 harkroom://message/34c873f7-2385-40ce-9ba3-a65ed17247e2.
-- 에이전트 하나가 하네스 여럿을 쓰면(claude-code ↔ codex) 모델 이름이 하네스마다 다르다 — `agent_config.model` 하나로는
-- 다른 하네스의 턴에 맞는 모델을 줄 수 없다. 그래서 `agent_harness` 줄마다 model·effort 를 둔다.
--
-- - null 이면 그 축은 다음 차례로 간다(임대 모델 차례 D5: 키 줄 모델 → 그 하네스 스레드 고정 → 이 칸 → 기본 하네스면
--   `agent_config.model` → 하네스 기본(칸 없음)).
-- - 옮기기 없음 — 자리 1(기본 하네스)은 지금처럼 `agent_config.model` 이 이어 맡는다(null 이면 그리로 떨어진다).
-- - 이름 검증은 애플리케이션이 한다(`thread_agent_model` 과 같은 까닭). 칸 길이만 막는다.
-- - 새 GRANT 없음 — 표 단위 select 권한(244)이 새 칸도 덮는다. 칸 단위로 준 곳이면:
--     grant select (model, effort), update (model, effort) on agent_harness to <쓰기 역할>;
-- - 마이그 번호: H1(247 `agent_exec_credential.harness`)과 겹치지 않게 248. 머지 순서로 밀리면 rebase 때 맞춘다.
alter table agent_harness
  add column if not exists model  text check (model  is null or char_length(model)  between 1 and 200),
  add column if not exists effort text check (effort is null or char_length(effort) between 1 and 64);
