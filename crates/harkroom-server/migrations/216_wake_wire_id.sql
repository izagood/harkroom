-- 깨움 행 칸 넷(E3-1). 깨움 표(181)가 뒤 단계에서 에이전트 inbox 줄 없이도 같은 항목을 내보낼 수 있게 자리를 만든다.
-- 이 마이그레이션은 칸을 더하고 있던 행을 채울 뿐이다: 이 칸을 읽어 판단하는 경로는 아직 없다(동작 변화 없음).
--
-- - `wire_id` 는 러너에게 나가는 숫자 id 다. inbox 줄이 있는 깨움은 그 줄의 `inbox.id` 와 같은 값이고, inbox 줄 없이 쓰는
--   깨움은 **inbox PK 수열에서** 번호를 뽑는다(`core/wake_write.rs` 의 단독 쓰기). 새 수열을 만들지 않는다 — 숫자 공간이
--   하나여야 러너가 쥔 번호와 겹치지 않는다. unique 이고 비어 있을 수 있다(옛 판 서버가 쓴 줄은 거울이 뒤늦게 채운다).
-- - `team_id`(047)·`via_edit`(076)·`stale_notified_at`(049)은 inbox 의 같은 이름 칸을 베낀 값이다. 팀이 지워지면 이 칸만 빈다.
-- - 있던 행: `wire_id = inbox_id`, 나머지 셋은 inbox 줄이 남아 있으면 그 값으로 채운다(지워진 줄이면 기본값 그대로).
-- - 쓰기 역할 GRANT: 같이 쓰기·거울에는 새로 필요한 것 없음(`wake` select·insert·update 는 표 단위라 새 칸도 덮고, inbox 는
--   읽기뿐이다). **단독 쓰기는 inbox PK 수열의 USAGE 가 필요하다** — identity 칸은 `insert on inbox` 만으로 번호가 매겨지므로
--   그 권한이 이미 있다고 볼 수 없다. 단독 쓰기를 부르는 곳은 아직 없다(뒤 단계가 켜기 전에 넣는다):
--     grant usage on sequence inbox_id_seq to <쓰기 역할>;
alter table wake add column if not exists wire_id bigint;
alter table wake add column if not exists team_id uuid references agent_team(id) on delete set null;
alter table wake add column if not exists via_edit boolean not null default false;
alter table wake add column if not exists stale_notified_at timestamptz;

update wake set wire_id = inbox_id where wire_id is null and inbox_id is not null;
update wake w
   set team_id = i.team_id, via_edit = i.via_edit, stale_notified_at = i.stale_notified_at
  from inbox i
 where i.id = w.inbox_id
   and (i.team_id is not null or i.via_edit or i.stale_notified_at is not null);

create unique index if not exists wake_wire_id_key on wake (wire_id);
