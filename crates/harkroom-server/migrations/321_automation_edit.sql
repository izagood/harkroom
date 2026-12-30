-- 이미 있는 자동화의 수정 제안(`core/automation_edit.rs`) — 에이전트가 적고, 주인이 앱에서 승인할 때만 자동화에 들어간다.
--
-- - 자동화 하나에 한 줄. 다시 제안하면 앞 제안을 덮고 **id 가 바뀐다** — 승인은 화면에서 본 그 id 에만 듣는다.
-- - 바꿀 칸만 채운다. null 은 「그대로」다. 승인을 기다리는 동안 자동화는 지금 값으로 돈다.
-- - `proposed_by`·`channel_id` 에 FK 를 두지 않는다 — 승인할 때 채널 권한을 다시 본다.
--
-- 롤링 배포: 새 표 하나. 옛 서버는 모른 채 그대로 돈다. 채우기는 없다.
-- 잠금: `automation` 에 SHARE ROW EXCLUSIVE 를 잠깐(FK — 새 표는 비어 있고 `automation` 은 작다).
-- GRANT(쓰기 역할): grant select, insert, update, delete on automation_edit to <쓰기 역할>;
--   없으면 수정 제안만 `edit_unavailable` 로 거절되고 나머지는 그대로다. 읽기는 읽기 역할(pg_read_all_data)로 한다.
-- 되돌리기: drop table automation_edit;
create table automation_edit (
  automation_id uuid primary key references automation(id) on delete cascade,
  id            uuid not null default gen_random_uuid(),
  proposed_by   uuid not null,
  name          text,
  body          text,
  channel_id    uuid,
  trigger       jsonb,
  debounce_sec  integer,
  created_at    timestamptz not null default now()
);
