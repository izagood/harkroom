-- 스레드 제목(스레드 자동 제목 2단계, 소유자 결정 2026-12-09).
--
-- 스레드 창 제목줄·스레드 머리·채널 피드 답글 줄·모바일 머리가 같은 제목을 쓰게 하는 자리다.
-- 앱이 보이는 제목은 「사람이 고친 제목 > 계획판 목표 > 에이전트가 단 제목 > 첫 글 규칙 제목」 순으로 고른다 —
-- 계획판 목표·규칙 제목은 이미 다른 데서 오므로 이 표에는 **사람 것과 에이전트 것 두 칸**만 둔다.
-- - agent_title: 그 스레드에 처음 답하는 에이전트가 MCP `thread.title` 로 한 번 적는다. **한 번 정하면 다시 만들지 않는다**
--   (이미 있으면 도구가 아무것도 바꾸지 않는다) — 창 제목이 흔들리면 창을 못 찾는다.
-- - manual_title: 사람이 ✎/F2 로 고친 제목. 비우면(null) 자동 제목으로 돌아간다. 참여자 모두에게 같은 값이다(개인 별칭 아님).
--
-- 쓰기 역할 GRANT: `thread_title` select·insert·update (+ 이벤트용 `event_outbox` insert·`event_outbox_id_seq` usage — 이미 있는 것). 없으면 MCP `thread.title` 과 사람 쓰기 길이 닫히고(기동 로그),
-- `HARKROOM_REQUIRE_GRANTS=1` 이면 기동을 거절한다. 읽기는 읽기 역할(pg_read_all_data)로 한다.
create table thread_title (
  -- 채널 삭제(#155)는 message 를 실제로 지운다 — 제목이 그것을 막으면 안 된다(thread_note 와 같이 cascade).
  -- 기본 키가 곧 message 외래키의 앞자리 색인이다(123).
  thread_root_id uuid primary key references message(id) on delete cascade,
  agent_title text null check (agent_title is null or char_length(agent_title) between 1 and 80),
  agent_set_by uuid null references account(id) on delete set null,
  agent_set_at timestamptz null,
  manual_title text null check (manual_title is null or char_length(manual_title) between 1 and 80),
  manual_set_by uuid null references account(id) on delete set null,
  manual_set_at timestamptz null,
  updated_at timestamptz not null default now()
);
