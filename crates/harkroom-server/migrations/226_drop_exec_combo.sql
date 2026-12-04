-- contract: v0.5.272(CR8a)부터 서버가 이 표 둘과 칸 하나를 읽지도 쓰지도 않는다.
--
-- 옛 「실행 조합」 자리 정리(CR8b). 자격을 조합에서 떼어 에이전트별 실행 자격으로 옮긴 뒤(CR1~CR7) 읽는 길을
-- 걷었고(CR8a), 남은 자리를 지운다.
--
-- - `thread_agent_model.combo_id`(203) — 스레드×에이전트 모델 지정에 적던 조합. 색인 `thread_agent_model_combo_idx` 도
--   칸과 함께 사라진다. **줄은 남는다** — 그 줄의 model·effort 는 고른 때 베낀 값이라 모델만 고른 줄과 같아진다.
-- - `agent_exec_combo`(185) — 에이전트가 쓸 수 있던 조합 목록.
-- - `exec_combo`(185) — 조합.
--
-- 남기는 것: `exec_key_link`(185·202). API 키 연결은 실행 자격이 그대로 쓴다.
--
-- 되돌릴 수 없다 — 값은 따로 떠 두지 않는다. 이 마이그레이션이 적용된 DB 에는 CR8a 보다 앞선 서버 판을 붙일 수 없다
-- (옛 판은 턴을 띄울 때 이 표들을 읽는다). 판올림은 CR8a 가 든 판을 먼저 거친 뒤에 한다.
--
-- 순서: 칸 → 허용 목록 → 조합. 뒤의 것이 앞의 것을 FK 로 가리키므로 `cascade` 없이 이 순서로 지운다 — 모르는
-- 것이 이 표에 기대고 있으면 조용히 같이 지우지 않고 실패한다.
-- 칸 삭제는 카탈로그만 고친다(표를 다시 쓰지 않는다). `if exists` 라 다시 돌려도 같다.
-- 쓰기 역할 GRANT: 새로 줄 것 없음. 목록에 `exec_combo`·`agent_exec_combo` 줄이 있으면 뺀다(표가 없으면 그 줄이 실패한다).
alter table thread_agent_model
  drop column if exists combo_id;

drop table if exists agent_exec_combo;
drop table if exists exec_combo;
