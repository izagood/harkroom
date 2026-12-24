-- 공통 지시문 — 여러 에이전트가 함께 지킬 글을 한 번만 적는 자리(`core/shared_instructions.rs`).
--
-- 저장할 때마다 한 줄이 는다. 가장 큰 `revision` 이 지금 글이고, 줄이 없으면(판 0) 빈 글이다. 앱은 아무 글도 넣지 않는다.
-- - 옛 판으로 되돌리면 그 글이 **새 판**이 된다(`reverted_from`). 있던 판은 고치지 않는다.
-- - 예외 하나: 비밀 값이 들어간 판은 소유자가 본문만 지울 수 있다(`redacted_at`). 줄·쓴 사람·시각은 남는다.
-- - 길이 상한 4,000(UTF-16 단위)은 서버가 본다. 여기 검사는 글자 수라 늘 그보다 느슨하다.
-- - 이 마이그레이션은 빈 표만 만든다. 앞 판 서버로 되돌려도 그 판은 이 표를 읽지 않는다.
--
-- GRANT(쓰기 역할): `select, insert on shared_instructions_revision` ·
-- `update (body, redacted_at, redacted_by) on shared_instructions_revision`. 없으면 이 길만 꺼지고 나머지는 그대로다.
create table if not exists shared_instructions_revision (
  revision integer primary key check (revision > 0),
  body text not null check (char_length(body) <= 4000),
  author_id uuid references account(id) on delete set null,
  reverted_from integer references shared_instructions_revision(revision),
  created_at timestamptz not null default now(),
  redacted_at timestamptz,
  redacted_by uuid references account(id) on delete set null,
  check (redacted_at is null or body = '')
);
