-- 요지판 — 스레드 공용 「에이전트가 확정한 사실」 판.
--
-- 결정 장부(245 `thread_decision`)는 **사람 말**의 구간만 싣는다. 에이전트가 낸 결론·측정값은 실릴 자리가 없어서
-- 계획판 결과 칸 같은 곳에 조건 없이 남고, 다음 턴이 그 값을 다른 조건의 값으로 읽는다. 이 표가 그 자리다.
-- - 한 줄 = 종류 + 글(160자) + 조건(160자) + 출처 글. 출처는 늘 그 줄을 실어 온 **완료 보고 글**이다 — 서버가 채우고
--   도구 인자로 줄 수 없다. 줄만 따로 쓰는 길은 없다(`message.report` 의 `facts` 칸뿐).
-- - 종류: state(지금 상태)·measure(잰 값)·conclusion(결론)·caution(주의). measure·conclusion 은 조건이 필수다
--   (무엇을·어디서·어떤 설정으로 쟀는지 — 서버는 빈 칸만 막는다).
-- - 뒤집기: 새 줄의 `supersedes` 가 옛 줄을 가리키면 옛 줄의 `superseded_by` 가 찍히고 읽기에서 빠진다(행은 남는다).
-- - 사람 말 장부와 섞지 않는다 — 읽는 쪽은 이 줄을 「에이전트 주장」으로 싣는다.
--
-- 쓰기 역할 GRANT: `thread_fact` select·insert·update. 없으면 `message.report` 의 `facts` 줄만 `unavailable` 로 돌아오고
-- (기동 로그), 글은 그대로 선다. `HARKROOM_REQUIRE_GRANTS=1` 이면 기동을 거절한다. 읽기는 읽기 역할(pg_read_all_data).
create table thread_fact (
  id uuid primary key default gen_random_uuid(),
  -- 채널 삭제는 message 를 실제로 지운다 — 요지판이 그것을 막으면 안 된다(thread_decision 과 같이 cascade).
  thread_root_id uuid not null references message(id) on delete cascade,
  kind text not null check (kind in ('state', 'measure', 'conclusion', 'caution')),
  body text not null check (char_length(body) between 1 and 160),
  condition text null check (condition is null or char_length(condition) between 1 and 160),
  -- 그 줄을 실어 온 완료 보고 글.
  source_message_id uuid not null references message(id) on delete cascade,
  author_id uuid not null references account(id) on delete cascade,
  supersedes uuid[] not null default '{}',
  superseded_by uuid null references thread_fact(id) on delete set null,
  superseded_at timestamptz null,
  created_at timestamptz not null default now(),
  check (kind not in ('measure', 'conclusion') or condition is not null)
);
create index thread_fact_thread on thread_fact (thread_root_id, created_at);
-- message 를 가리키는 외래키는 앞자리 색인이 있어야 한다(123, messageFkIndexes.test).
create index thread_fact_source on thread_fact (source_message_id);
create index thread_fact_author on thread_fact (author_id);
create index thread_fact_superseded_by on thread_fact (superseded_by) where superseded_by is not null;
