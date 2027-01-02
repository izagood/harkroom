-- 외부 실행 에이전트에게 보내는 이벤트 = 전달 = 답 자리. 본문은 저장하지 않는다. 아직 쓰는 코드가 없다.
-- 큰 표(message)를 가리키는 외래키라 따로 둔다 — 새 표라 훑을 줄이 없고, 이 파일은 이 표 하나만 만들고 끝난다.
create table external_delivery (
  id uuid primary key default gen_random_uuid(),
  event_id text not null unique check (event_id ~ '^evt_[0-9a-f]{32}$'),
  agent_id uuid not null references external_agent(account_id) on delete cascade,
  kind text not null default 'mention' check (kind in ('mention', 'test')),
  allow_id uuid references external_agent_channel(id) on delete cascade,
  channel_id uuid references channel(id) on delete cascade,
  thread_root_id uuid references message(id) on delete cascade,
  message_id uuid references message(id) on delete cascade,
  message_seq bigint,
  caller_id uuid not null references account(id) on delete cascade,
  status text not null default 'queued' check (status in
    ('queued', 'sending', 'accepted', 'uncertain', 'no_answer', 'answered', 'failed', 'canceled')),
  reason text,                             -- 고정 코드만. 상대 응답 본문은 넣지 않는다
  attempts smallint not null default 0,
  next_attempt_at timestamptz not null default now(),
  locked_until timestamptz,
  first_sent_at timestamptz,
  answer_due_at timestamptz,
  answered_at timestamptz,
  last_http_status smallint,
  read_count smallint not null default 0,
  line_message_id uuid references message(id) on delete set null,
  reply_message_id uuid unique references message(id) on delete set null,
  created_at timestamptz not null default now(),
  constraint external_delivery_mention_shape check (
    kind <> 'mention' or (allow_id is not null and channel_id is not null and thread_root_id is not null
                          and message_id is not null and message_seq is not null)),
  -- 연결 확인은 봇이 꺼져 있어도 열리는 길이라 실제 글·채널을 가리킬 수 없다.
  constraint external_delivery_test_shape check (
    kind <> 'test' or (allow_id is null and channel_id is null and thread_root_id is null
                       and message_id is null and message_seq is null
                       and line_message_id is null and reply_message_id is null)),
  constraint external_delivery_answered_shape check ((status = 'answered') = (answered_at is not null)),
  constraint external_delivery_once unique (agent_id, message_id)
);
create index external_delivery_due_idx on external_delivery (next_attempt_at) where status in ('queued', 'sending');
create index external_delivery_answer_idx on external_delivery (answer_due_at) where status in ('accepted', 'uncertain');
create index external_delivery_cap_idx on external_delivery (agent_id, created_at);
create index external_delivery_message_idx on external_delivery (message_id);
create index external_delivery_root_idx on external_delivery (thread_root_id);
create index external_delivery_line_idx on external_delivery (line_message_id) where line_message_id is not null;
