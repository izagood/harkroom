-- C3 — 결정 장부 줄의 수명 칸(도구 인자 이름은 `until`).
--
-- 「한 번 하고 끝나는 지시」(무엇을 그려 달라·상황을 알려 달라)가 답이 선 뒤에도 유효한 줄로 남아 장부를 채우는 것을 막는다.
-- 문구를 보고 가리지 않는다 — 줄을 올리는 쪽이 수명을 적고, 서버는 사실 하나만 본다.
-- - standing(기본): 뒤집히거나 단계가 끝날 때까지 유효하다(지금까지의 모든 줄).
-- - answered: 근거 글 뒤에, 그 줄을 올린 에이전트의 완료 보고(`message.report`, meta.kind = 'report', 지워지지 않음)가
--   이 스레드에 서면 읽기·싣기에서 빠진다. 행은 남는다(`includeSuperseded` 로 볼 수 있다).
-- 판정은 읽을 때 한다(행을 고치지 않는다) — 보고 글이 지워지면 줄은 다시 보인다.
alter table thread_decision
  add column lifespan text not null default 'standing' check (lifespan in ('standing', 'answered'));
