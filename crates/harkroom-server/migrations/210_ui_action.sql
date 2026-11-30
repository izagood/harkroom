-- 그림 버튼 누름(R5, 카탈로그 v2 Button·ChoicePicker). 사람이 에이전트가 그린 버튼을 누르면 서버가
-- ① 누름 한 줄(`message_ui_action`)을 적고 ② 시스템 줄(`kind = 'system'`, `meta.uiAction`, 글쓴이 = 누른 사람)을 세우고
-- ③ 그 줄을 원인으로 그 그림을 그린 에이전트 하나에게만 inbox 사유 `ui_action` 을 넣는다(`POST /messages/{id}/ui-action`).
--
-- - 누름은 권한 근거가 아니다(security 조건 2′·11): 그 줄은 위임 키(`mandate_id`)·자동 진행 도장을 받지 않고,
--   임대의 cause_kind 는 그 줄을 사람 원인으로 세지 않는다(`grant_read_lease`·`READ_CREATE_LEASE_SQL`).
-- - 같은 사람이 같은 그림 세대(`ui_rev` = 그 글의 `edited_at` 밀리초, 안 고쳤으면 0)의 같은 컴포넌트를 두 번 누를 수 없다(조건 8).
-- - `label`·`value` 는 저장된 `ui` 에서 서버가 다시 꺼낸 값이다(클라이언트가 보낸 값이 아니다, 조건 5).
-- - 글·사람이 지워지면(hard delete) 누름도 같이 지운다. 줄(`line_message_id`)이 지워지면 그 칸만 빈다.
create table if not exists message_ui_action (
  id uuid primary key default gen_random_uuid(),
  message_id uuid not null references message(id) on delete cascade,
  component_id text not null,
  actor_id uuid not null references account(id) on delete cascade,
  ui_rev bigint not null,
  label text not null,
  value text not null,
  line_message_id uuid references message(id) on delete set null,
  created_at timestamptz not null default now(),
  unique (message_id, component_id, actor_id, ui_rev)
);

-- 상한(계정 시간당·스레드 분당)과 「눌림 · 누가 · 언제」 표시가 읽는다.
create index if not exists message_ui_action_actor_idx on message_ui_action (actor_id, created_at);
create index if not exists message_ui_action_line_idx on message_ui_action (line_message_id) where line_message_id is not null;

-- 새 inbox 사유 `ui_action` — 러너가 이 줄을 「사람의 클릭(데이터)」으로 싣고, 임대 principal 갈래가 `wake` 갈래보다 먼저 이 줄을 본다.
alter table inbox drop constraint inbox_reason_check;
alter table inbox add constraint inbox_reason_check
  check (reason in ('mention', 'thread_reply', 'dm', 'wake', 'ask_answered', 'ask_closed',
                    'team_mention', 'team_delegated', 'delegation_done', 'delegation_followup',
                    'delegation_update', 'ui_action'));

-- 러너·임대가 「이 줄이 누름인가」를 meta 로 찾는다.
create index if not exists message_ui_action_meta_idx on message ((meta->'uiAction'->>'messageId')) where meta ? 'uiAction';
