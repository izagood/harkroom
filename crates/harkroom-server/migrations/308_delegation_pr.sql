-- PR 과 위임을 잇는 기록(`core/pr_link.rs`) — 위임이 닫힌 뒤의 CI 실패와 머지도 어느 위임의 것인지 남긴다. **적기만** 한다: 이 표를 읽어
-- 깨우거나 글을 쓰거나 허락하는 곳은 없다.
--
-- - `delegation_push`: push 기록(299) 한 줄이 어느 위임의 것인가. push 한 에이전트가 **받은** 위임만 적는다.
--   - `via`: 찾은 길. `lease` 턴 임대의 위임 · `cause` 원인 글이 위임 글 · `branch` 같은 에이전트가 같은 브랜치에 앞서 올린 것의 위임 ·
--     `thread` 그 스레드에 열린 받은 위임이 하나뿐.
--   - `looked_at`·`looks`: 이 push 의 PR 번호를 오퍼레이터에 물은 때와 횟수.
-- - `delegation_pr`: 위임 하나의 PR 하나. `head_sha`·`checks`·`state` 는 마지막으로 본 값이고 새 커밋이 올라와도 같은 줄이 이어진다.
--   기한이 없고 PR 이 머지되거나 닫힐 때만 `ended_at` 이 찬다. `polled_at` 은 오퍼레이터에 읽으라고 내준 때다.
-- - `report_news`(307)에 PR 소식 셋을 더한다: `pr_ci_failed`(대상 `owner/name#번호@head`) · `pr_merged`·`pr_closed`(대상 `owner/name#번호`).
--   보고 의무가 있는 위임(스위치 `HARKROOM_REPORT_LEDGER` 가 켜진 동안 선 것)에만 적힌다.
-- 제목·커밋 메시지·체크 이름은 담지 않는다. 위임 행이 지워지면 두 표의 줄도 지워진다.
--
-- 롤링 배포: 새 표 둘과 소식 종류 셋이라 옛 서버는 모른 채 그대로 돈다. 있던 push 와 위임은 채우지 않는다.
-- 잠금: FK 를 거는 짧은 잠금과, `report_news` 의 종류 검사를 갈 때의 짧은 ACCESS EXCLUSIVE.
-- GRANT(쓰기 역할):
--   grant select, insert on delegation_push, delegation_pr to <쓰기 역할>;
--   grant update (looked_at, looks) on delegation_push to <쓰기 역할>;
--   grant update (state, head_sha, checks, changed_at, polled_at, ended_at) on delegation_pr to <쓰기 역할>;
--   없으면 이 기록만 꺼지고 push·머지·감시는 그대로 된다. 나머지(307 의 표·`work_push` 읽기 등)는 앞 묶음에서 받았다.
-- 되돌리기: drop table delegation_pr; drop table delegation_push; delete from report_news where kind like 'pr\_%';
--   (종류 검사는 넓은 채로 두어도 된다)
create table delegation_push (
  push_id       uuid primary key references work_push(id) on delete cascade,
  delegation_id uuid not null references team_delegation(id) on delete cascade,
  via           text not null check (via in ('lease', 'cause', 'branch', 'thread')),
  looked_at     timestamptz,
  looks         integer not null default 0
);
create index delegation_push_delegation_idx on delegation_push (delegation_id);

create table delegation_pr (
  id                   uuid primary key default gen_random_uuid(),
  delegation_id        uuid not null references team_delegation(id) on delete cascade,
  -- `repo:<owner>/<name>` 소문자 — `work_push.scope` 와 같은 꼴.
  scope                text not null,
  number               integer not null check (number > 0),
  branch               text not null,
  -- push 한 에이전트와, 그 일을 시킨 사람(모르면 비운다). 이 에이전트의 오퍼레이터가 PR 을 읽는다.
  agent_account_id     uuid not null,
  requester_account_id uuid,
  state                text not null default 'open' check (state in ('open', 'merged', 'closed')),
  head_sha             text not null check (head_sha ~ '^[0-9a-f]{40}$'),
  checks               text not null default 'unknown' check (checks in ('unknown', 'running', 'failed', 'passed')),
  linked_at            timestamptz not null default now(),
  changed_at           timestamptz not null default now(),
  polled_at            timestamptz,
  ended_at             timestamptz,
  constraint delegation_pr_once unique (delegation_id, scope, number),
  check ((state = 'open') = (ended_at is null))
);
create index delegation_pr_number_idx on delegation_pr (scope, number);
create index delegation_pr_open_idx on delegation_pr (agent_account_id, polled_at nulls first) where state = 'open';

alter table report_news drop constraint report_news_kind_check;
alter table report_news add constraint report_news_kind_check check (kind in
  ('reported', 'failed', 'timeout', 'stopped', 'lead_stopped', 'lead_closed', 'expired', 'superseded',
   'pr_ci_failed', 'pr_merged', 'pr_closed'));
