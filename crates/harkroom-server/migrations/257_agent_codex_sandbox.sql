-- 에이전트별 codex 샌드박스 열 칸(`codexSandbox`: `{ networkAccess, writableRoots }`). 켜진 에이전트의 codex 멘션
-- auto 턴에만 러너가 `-c sandbox_workspace_write.network_access`·`writable_roots` 를 덧붙인다. 읽기 전용 턴은 무시한다.
-- **기본 null = 지금 그대로**(네트워크 끔·추가 쓰기 폴더 없음). 값은 소유자(사람)·admin 만 PATCH 로 넣고, 바뀐 기록은
-- 감사 로그(`agent.updated`)에 남는다. 서버도 러너와 같은 규칙(절대 경로·16개·1024바이트)으로 검사하고, 러너는 받은 값을
-- 다시 거른다.
--
-- 쓰기 역할 GRANT — 칸 단위로 준 곳이면 필요하다(없으면 `codexSandbox` 를 담은 PATCH 만 503, 나머지 PATCH 는 그대로):
--   grant insert (codex_sandbox), update (codex_sandbox) on agent_config to <쓰기 역할>;
-- 읽기는 표 단위 select(`agent_config`)가 새 칸도 덮는다.
alter table agent_config add column codex_sandbox jsonb;
