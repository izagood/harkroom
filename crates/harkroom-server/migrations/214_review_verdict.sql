-- 검토 판정 기록(MG1). 검토 게이트(security 등)의 OK/막음을 채팅 글이 아니라 서버 기록으로 남긴다.
-- 이 판은 적기만 한다 — 머지 판정은 이 표를 읽지 않는다(`HARKROOM_MERGE_SCOPE` 가 off 면 쓰는 길도 닫혀 있다).
--
-- - 쓰는 길은 오퍼레이터가 가로채는 도구 하나다(`POST /agent/review-verdicts`). head·diff_id·base 는 오퍼레이터가 gh 로
--   읽은 값이고 에이전트가 낸 값이 아니다. 사람·다른 에이전트가 HTTP 로 쓰는 길은 없다.
-- - 덧쌓기만 한다(append-only): 고치거나 지우지 못한다(아래 트리거 + 쓰기 역할에는 INSERT·SELECT 만 준다).
--   그래서 `reviewer_id` 는 계정을 참조(FK)하지 않는다 — 계정이 지워져도 판정 줄은 남는다.
-- - 세는 것은 (repo, pr_number, gate)의 **마지막** 줄 하나다. 나중에 막음이 오면 앞선 OK 는 죽는다.
-- - `diff_id` 빈 값은 「모름」이다(큰 diff 등). 그 줄은 head 가 같을 때만 이어진다.
create table if not exists review_verdict (
  id uuid primary key default gen_random_uuid(),
  repo text not null check (repo = lower(repo) and length(repo) between 3 and 201),
  pr_number bigint not null check (pr_number > 0),
  head_sha text not null check (head_sha ~ '^[0-9a-f]{40}$'),
  diff_id text not null default '' check (diff_id = '' or diff_id ~ '^[0-9a-f]{64}$'),
  base_ref text not null check (length(base_ref) between 1 and 255),
  base_sha text not null check (base_sha ~ '^[0-9a-f]{40}$'),
  gate text not null check (gate ~ '^[a-z][a-z0-9_-]{0,31}$'),
  verdict text not null check (verdict in ('ok', 'block')),
  reviewer_id uuid not null,
  lease_id uuid,
  created_at timestamptz not null default now()
);

create index if not exists review_verdict_latest_idx on review_verdict (repo, pr_number, gate, created_at desc);

create or replace function review_verdict_append_only() returns trigger language plpgsql as $$
begin
  raise exception 'review_verdict is append-only';
end;
$$;

drop trigger if exists review_verdict_no_change on review_verdict;
create trigger review_verdict_no_change before update or delete on review_verdict
  for each row execute function review_verdict_append_only();
