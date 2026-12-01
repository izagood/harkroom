-- 서버 루프 주인 표(170)를 걷는다. TS 서버를 지운 뒤(11-21) 루프 주인은 늘 `rust` 이고, 코드는 이 표를 더 읽지 않는다
-- (`loops::run_gated` 는 advisory lock 만 본다 — 여러 벌이 떠도 한 tick 만 돈다).
-- 운영 확인(12-01): 테넌트 셋 모두 줄이 0개이거나 전부 `rust`.
drop table if exists server_loop;
