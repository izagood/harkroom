-- P2a — 턴 임대를 (에이전트, 스레드)에서 (에이전트, 스레드, 작업)으로 넓힌다.
--
-- 같은 스레드라도 같은 에이전트의 작업(목적)이 다르면 턴이 동시에 돌 수 있게 하려는 첫 단계다. 095 의 임대는
-- 한 (에이전트, 스레드)에 줄 하나뿐이라 두 번째 작업의 턴이 늘 409 `thread_claimed` 로 기다렸다.
--
-- work_key 는 그 턴이 맡은 작업 id(글자)다. 빈 글자 '' 는 「작업을 밝히지 않은 잡기」 — 옛 러너는 이 칸을 모르므로
-- 기본값 '' 로 들어가고, 그 러너끼리는 지금과 똑같이 스레드 하나에 임대 하나다.
-- 표는 몇 분 사는 임대 줄뿐이라(만료 줄은 claim 이 치운다) 기본 키 교체가 잠그는 시간은 짧다.
alter table agent_thread_claim add column work_key text not null default '';
alter table agent_thread_claim drop constraint agent_thread_claim_pkey;
alter table agent_thread_claim add primary key (agent_id, channel_id, thread_root_id, work_key);
