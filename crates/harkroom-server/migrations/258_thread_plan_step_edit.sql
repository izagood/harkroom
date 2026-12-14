-- 계획판 단계 고침 기록(N1 — 진전 지문을 일 단위로).
--
-- 계획판(`thread_plan`)에는 「누가 고쳤나」가 판 전체에 하나(`updated_by`)뿐이라, 목적 루프의 일 단위 진전 지문이
-- 「이 일의 턴이 고친 단계」를 가려낼 수 없었다(위임이 걸린 단계의 내용 전체를 봐서 관리자가 고친 것·옆 일의 단계가 섞였다).
-- 이 표는 에이전트의 계획판 쓰기(`thread.plan`·`thread.plan.item`)가 내용을 바꾼 단계마다 한 줄을 남긴다:
-- 단계 id · 고친 계정 · 그 턴의 원인 글 · 새 판 번호. 지문은 담당이 적었고 원인 글이 그 작업의 턴 끝 판정(`turn.judged`)과
-- 같은 줄만 센다.
-- - 원인 글이 없는 쓰기(사람 세션·서버 훅)는 어느 일에도 이을 수 없어 적지 않는다.
-- - 본문은 싣지 않는다(id·번호뿐). 계획판이 지워져도 줄은 남고, 스레드 루트 글이 지워지면 같이 지워진다.
-- - 이 표가 깔리기 전에 고친 단계는 줄이 없다 — 지문의 계획판 칸은 0에서 시작한다.
--
-- GRANT: 쓰기 역할에 `insert on thread_plan_step_edit`(없으면 계획 쓰기는 그대로 되고 기록만 안 남는다 — 기동 로그).
-- 읽기는 턴 판정이 쓰는 읽기 역할(pg_read_all_data 면 따로 줄 것이 없다. 아니면 `select on thread_plan_step_edit`).
create table thread_plan_step_edit (
  id uuid primary key default gen_random_uuid(),
  -- 채널 삭제는 message 를 실제로 지운다 — 이 기록이 그것을 막으면 안 된다.
  root_id uuid not null references message(id) on delete cascade,
  step_id text not null check (step_id ~ '^s[1-9][0-9]{0,3}$'),
  account_id uuid not null references account(id) on delete cascade,
  -- 그 쓰기를 낸 턴의 원인 글(오퍼레이터가 실은 헤더). 견주기만 하므로 외래키는 걸지 않는다.
  cause_message_id uuid not null,
  rev bigint not null,
  created_at timestamptz not null default now()
);
-- 지문 읽기(루트 + 담당)와 message 외래키의 앞자리 색인을 겸한다.
create index thread_plan_step_edit_root on thread_plan_step_edit (root_id, account_id);
create index thread_plan_step_edit_account on thread_plan_step_edit (account_id);
