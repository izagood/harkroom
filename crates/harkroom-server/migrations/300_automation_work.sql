-- 자동화가 시작한 일의 기록(`core/automation_work.rs`) — 회차 글이 에이전트를 깨울 때마다 한 줄. **적기만** 한다: 읽어 판정하는 곳은 없다.
--
-- - 사람의 일(`auth_work`, 281)과 **다른 표**다. 깨움·임대의 `auth_work_id` 는 자동화면 지금처럼 비므로, 그 칸을 읽는 판정에는 이 일이 없다.
-- - `automation.approved_print`: 사람이 앱에서 승인한(`mandate_session_at`) 그 순간의 본문·채널·트리거 지문. 승인 시각을 쓰는 문장이면
--   어느 것이든 같은 문장 안에서 트리거가 적는다. 승인 시각이 비면 지문도 빈다. 이름은 넣지 않는다.
-- - `automation_work.sent_print`: 회차가 실제로 보낸 본문(값을 채우기 전)·채널·트리거의 지문. 승인한 것과 같은지는 두 지문을 견준다.
-- - 이 판 앞에 승인한 자동화는 `approved_print` 가 빈다(「모름」). 지금 본문으로 채우지 않는다 — 승인한 그 본문인지 알 수 없다.
-- - FK 는 없다(281 과 같은 까닭). 본문은 담지 않는다.
--
-- 롤링 배포: null 을 받는 칸 하나와 새 표 하나. 옛 서버가 승인해도 트리거가 지문을 적는다. 채우기는 없다.
-- 잠금: `automation` 에 ACCESS EXCLUSIVE 를 잠깐(칸 더하기·트리거 — 행을 다시 쓰지 않는다).
-- GRANT(쓰기 역할): `select, insert on automation_work`, `select (approved_print, mandate_session_at) on automation`. 없으면 이 기록만
--   꺼지고 회차는 그대로 나간다. 지문 칸은 트리거가 쓰므로 승인 길의 역할에 더 줄 것은 없다.
-- 되돌리기: drop table automation_work; drop trigger automation_approved_print on automation; drop function automation_note_print();
--   alter table automation drop column approved_print; drop function automation_print(text, uuid, jsonb);
create function automation_print(body text, channel uuid, trig jsonb) returns text
  language sql immutable parallel safe
  as $$ select encode(sha256(convert_to(jsonb_build_array(body, channel, trig)::text, 'UTF8')), 'hex') $$;

alter table automation add column approved_print text null;

create function automation_note_print() returns trigger language plpgsql as $$
begin
  new.approved_print := case when new.mandate_session_at is not null
    then automation_print(new.body, new.channel_id, new.trigger) end;
  return new;
end $$;

create trigger automation_approved_print
  before insert or update of mandate_session_at on automation
  for each row execute function automation_note_print();

create table automation_work (
  id                   uuid primary key default gen_random_uuid(),
  automation_id        uuid not null,
  run_id               uuid not null,
  -- 자동화의 주인 — 회차 글의 글쓴이.
  requester_account_id uuid not null,
  assignee_account_id  uuid not null,
  assignee_owner_id    uuid,
  source_message_id    uuid not null,
  channel_id           uuid not null,
  thread_root_id       uuid not null,
  -- 회차를 낳은 것: schedule · 사건 갈래 · manual.
  trigger_kind         text not null,
  -- 회차를 돌린 에이전트(에이전트가 「지금 한 번」을 부른 때만).
  initiated_by         uuid,
  -- 보낼 때의 승인. 비면 앱에서 한 승인이 없거나 지문을 모른다.
  approved_at          timestamptz,
  approved_print       text,
  sent_print           text not null,
  created_at           timestamptz not null default now(),
  constraint automation_work_once unique (run_id, assignee_account_id)
);
create index automation_work_message_idx on automation_work (source_message_id);
