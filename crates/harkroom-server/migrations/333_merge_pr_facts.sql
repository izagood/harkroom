-- 머지 판정을 물을 때 오퍼레이터가 본 PR 의 사실(`core/merge_pr_facts.rs`) — 대상 브랜치·바뀐 파일·체크. **적기만** 하고 판정은 읽지 않는다.
--
-- - 값은 오퍼레이터가 말한 것이다. 서버가 GitHub 에서 확인한 것이 아니다.
-- - `files_total`·`checks_total` 은 GitHub 이 말한 전체 수다. 담은 수가 그보다 적으면 다 담지 못한 것이다.
-- - 이름을 바꾼 파일은 새 이름만 온다(`change` 가 `RENAMED`).
-- - 같은 임대가 같은 PR·head 로 다시 물으면 마지막 것으로 덮는다. `allowed` 는 그때 판정의 답이다.
-- - FK 는 없다(299 와 같은 까닭). 파일 내용·커밋 메시지는 담지 않는다.
--
-- 롤링 배포: 새 표 하나뿐이라 옛 서버는 모른 채 그대로 돈다. 채우기는 없다. 잠금: 없음(새 표).
-- GRANT(쓰기 역할): `select, insert, update on merge_pr_facts`. 없으면 이 기록만 꺼지고 머지 판정은 그대로다.
-- 되돌리기: drop table merge_pr_facts;
create table merge_pr_facts (
  lease_id         uuid not null,
  agent_account_id uuid not null,
  operator_id      uuid not null,
  -- `repo:<owner>/<name>` 소문자 — 머지 판정의 범위와 같은 꼴.
  scope            text not null,
  pr_number        bigint not null,
  head_sha         text not null check (head_sha ~ '^[0-9a-f]{40}$'),
  base_ref         text not null,
  base_sha         text not null check (base_sha ~ '^[0-9a-f]{40}$'),
  -- [{path, change}]
  files            jsonb not null,
  files_total      integer not null,
  -- [{kind, name, workflow, app, event, status, conclusion, startedAt}]
  checks           jsonb not null,
  checks_total     integer not null,
  allowed          boolean not null,
  seen_at          timestamptz not null default now(),
  primary key (lease_id, scope, pr_number, head_sha)
);
create index merge_pr_facts_head_idx on merge_pr_facts (scope, pr_number, head_sha);
