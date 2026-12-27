-- EC5 — 스레드 공용 결정 장부(턴 맥락 보완 설계 결정 1~4).
--
-- 긴 스레드에서 「최근 N개」 사람 말 창 밖으로 밀려난 **아직 유효한** 지시·결정을 남기는 자리다.
-- - 한 줄 = 사람 글 id + 그 글 원문의 구간(글자 위치) + 에이전트가 붙인 이름표(40자). 장부는 요지를 **쓰지 않는다** —
--   실을 때 서버가 원문에서 구간을 잘라 싣는다. 에이전트가 지어낸 문장이 사람 지시 자리에 오르지 않게 하는 것이 이 꼴의 이유다.
-- - 종류: directive(지시)·decision(결정)·scope(범위)·close(닫기).
-- - 뒤집기: 새 줄의 `supersedes` 가 옛 줄을 가리키면 옛 줄의 `superseded_by` 가 찍히고 읽기·싣기에서 빠진다.
-- - 단계 범위: `step_id` 가 있는 줄은 그 계획 단계가 끝(done)·뺌·지움이면 읽기에서 빠진다(행은 남는다).
-- - 스레드 공용이다 — 쓴 에이전트가 아니라 그 스레드를 보는 모든 턴이 읽는다.
--
-- 쓰기 역할 GRANT: `thread_decision` select·insert·update. 없으면 MCP `thread.decision` 의 쓰기만 닫히고(기동 로그),
-- `HARKROOM_REQUIRE_GRANTS=1` 이면 기동을 거절한다. 읽기는 읽기 역할(pg_read_all_data)로 한다.
create table thread_decision (
  id uuid primary key default gen_random_uuid(),
  -- 채널 삭제(#155)는 message 를 실제로 지운다 — 장부가 그것을 막으면 안 된다(thread_note 와 같이 cascade).
  thread_root_id uuid not null references message(id) on delete cascade,
  kind text not null check (kind in ('directive', 'decision', 'scope', 'close')),
  -- 근거 사람 글. 이 스레드의 글이거나 위임 사슬 위쪽(이 스레드 글의 laneOrigin)의 글이다 — 검증은 서버(쓰기 때).
  source_message_id uuid not null references message(id) on delete cascade,
  -- 원문 구간 [start, end) — 글자(유니코드 스칼라) 위치.
  span_start int not null check (span_start >= 0),
  span_end int not null,
  -- 쓸 때 근거 글의 edited_at — 나중에 글이 고쳐졌으면 구간이 어긋났을 수 있다(읽기가 `stale` 로 알린다).
  source_edited_at timestamptz null,
  label text not null check (char_length(label) between 1 and 40),
  step_id text null check (step_id ~ '^s[1-9][0-9]{0,3}$'),
  author_id uuid not null references account(id) on delete cascade,
  supersedes uuid[] not null default '{}',
  superseded_by uuid null references thread_decision(id) on delete set null,
  superseded_at timestamptz null,
  created_at timestamptz not null default now(),
  check (span_end > span_start and span_end - span_start <= 2000)
);
create index thread_decision_thread on thread_decision (thread_root_id, created_at);
-- message 를 가리키는 외래키는 앞자리 색인이 있어야 한다(123, messageFkIndexes.test).
create index thread_decision_source on thread_decision (source_message_id);
create index thread_decision_author on thread_decision (author_id);
create index thread_decision_superseded_by on thread_decision (superseded_by) where superseded_by is not null;
