-- 목적 루프(LP2) — 작업 행에 회차 칸을 더한다. 열린 작업마다 「턴 끝 → 기다릴 근거가 없으면 목적을 다시 넣어 다시 부름」을
-- 돌릴 때 서버가 쓰는 칸이다. 스위치(`HARKROOM_OBJECTIVE_LOOP`, 기본 off)가 `on` 일 때만 값이 바뀐다 — 그 전에는 기본값 그대로다.
--
-- - `loop_round`: 사람의 새 글 없이 이어서 다시 부른 횟수. 사람이 그 스레드에 글을 쓰면 다음 회차는 1 부터 다시 센다.
-- - `loop_idle`: 진전 없이 이어진 회차 수. 다시 부르는 간격(2 → 10 → 30 → 60분)을 고른다. 진전이 있으면 0.
-- - `loop_mark`: 마지막 회차 때의 상태 지문(계획 판·아래 작업 상태·PR 감시 head 를 접은 md5). 본문·제목은 들어가지 않는다.
-- - `loop_recalled_at`: 마지막으로 다시 부른 때.
--
-- 롤링 배포: 옛 파드는 이 칸을 모른다 — 기본값이 채우고 not null 은 기본값이 있는 두 칸에만 건다.
-- 쓰기 역할 GRANT: `work` 에 이미 준 select·update(표 단위)면 더 줄 것이 없다. 칸 단위로 줬다면 네 칸에 select·update 를 더한다.
alter table work add column if not exists loop_round integer not null default 0 check (loop_round >= 0);
alter table work add column if not exists loop_idle integer not null default 0 check (loop_idle >= 0);
alter table work add column if not exists loop_mark text;
alter table work add column if not exists loop_recalled_at timestamptz;
