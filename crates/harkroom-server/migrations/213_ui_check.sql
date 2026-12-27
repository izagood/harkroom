-- 체크 목록(카탈로그 v5 `Checklist`) — 사람이 에이전트가 그린 목록의 항목에 ✓ 를 켜고 끈다(`POST /messages/{id}/ui-check`).
--
-- - 항목마다 공유 상태 한 행이다(사람마다가 아니다). 행 수는 컴포넌트 수 × 항목 20 으로 묶인다.
-- - ✓ 한 사람은 계정 id 로만 적는다. 표시 이름·라벨은 적지 않는다. `label_hash` 는 저장된 그림에서 꺼낸 라벨의 sha256 —
--   읽을 때 지금 라벨과 다르면 그 ✓ 는 없는 것으로 본다(라벨이 바뀐 항목에 옛 ✓ 가 따라가지 않게).
-- - ✓ 는 권한 근거가 아니다. 줄을 세우지 않고 턴도 깨우지 않는다.
-- - `notify = all_done` 인 목록이 처음 다 찼을 때 한 번만 그린 에이전트를 깨운다. `message_ui_check_notify` 의 기본 키가
--   (글, 컴포넌트)당 한 번을 지킨다 — 해제했다 다시 ✓ 해도, 두 사람이 동시에 마지막 ✓ 를 눌러도 한 번이다.
create table if not exists message_ui_check (
  message_id uuid not null references message(id) on delete cascade,
  component_id text not null,
  item_id text not null,
  checked boolean not null,
  actor_id uuid not null references account(id) on delete cascade,
  label_hash text not null,
  updated_at timestamptz not null default now(),
  primary key (message_id, component_id, item_id)
);

create table if not exists message_ui_check_notify (
  message_id uuid not null references message(id) on delete cascade,
  component_id text not null,
  line_message_id uuid references message(id) on delete set null,
  notified_at timestamptz not null default now(),
  primary key (message_id, component_id)
);

-- 러너·임대가 「이 줄이 체크 목록 알림인가」를 meta 로 찾는다.
create index if not exists message_ui_check_meta_idx on message ((meta->'uiCheck'->>'messageId')) where meta ? 'uiCheck';
