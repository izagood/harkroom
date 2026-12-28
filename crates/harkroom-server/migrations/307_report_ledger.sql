-- 처음 요청한 스레드와 보고 장부(`core/report_ledger.rs`) — 넘긴 일의 결과를 어디에 알려야 하고 어떤 소식이 있었는지. **적기만** 한다:
-- 이 칸과 표를 읽어 깨우거나 글을 쓰거나 보고처를 정하는 곳은 없다.
--
-- - `team_delegation.origin_*`: 맨 처음 요청한 스레드와 요청한 사람. 위임할 때마다 앞 위임의 값을 복사한다.
--   - `origin_via`: 찾은 길. `human` 사람 글이 원인 · `delegation` 원인 글이 위임 글 · `lease` 턴 임대에 적힌 위임 · `work_thread` 못 찾아 작업 스레드를 대신 적음.
--   - `origin_miss`: 처음 요청한 스레드를 모르는 까닭. 비어 있으면 찾은 것이다. 앞 위임이 대신 적은 값을 복사했으면 `inherited`.
--   - 다섯 칸이 모두 비어 있으면 스위치가 꺼져 있었거나 기록에 실패한 위임이다.
-- - `report_duty`: 위임 하나에 하나. `settled_at` 은 담당의 의무가 모두 끝난 때이고, 보고 의무가 끝난 때가 아니다(그 판정은 뒤 판).
-- - `report_news`: 알릴 소식. `(위임, 종류, 대상)` 마다 한 줄이라 같은 소식이 두 번 서지 않는다. `subject` 는 지금 담당 계정 id 다.
--   `next_delegation_id` 는 새 위임으로 대체됐을 때 이어받은 위임이다.
-- 글 본문·이름은 담지 않는다. 위임 행이 지워지면 두 표의 줄도 지워진다.
--
-- 롤링 배포: 빈 칸 다섯과 새 표 둘이라 옛 서버는 모른 채 그대로 돈다. 있던 위임은 채우지 않는다.
-- 잠금: `team_delegation` 에 짧은 ACCESS EXCLUSIVE(빈 칸, 훑지 않음)와 FK 를 거는 짧은 잠금.
-- GRANT(쓰기 역할):
--   grant update (origin_channel_id, origin_root_id, origin_requester_id, origin_via, origin_miss) on team_delegation to <쓰기 역할>;
--   grant select, insert on report_duty, report_news to <쓰기 역할>;
--   grant update (settled_at) on report_duty to <쓰기 역할>;
--   grant update (next_delegation_id) on report_news to <쓰기 역할>;
--   없으면 이 기록만 꺼지고 위임은 그대로 된다.
-- 되돌리기: drop table report_news; drop table report_duty; alter table team_delegation drop column origin_channel_id,
--   drop column origin_root_id, drop column origin_requester_id, drop column origin_via, drop column origin_miss;
alter table team_delegation
  add column origin_channel_id   uuid,
  add column origin_root_id      uuid,
  add column origin_requester_id uuid,
  add column origin_via          text,
  add column origin_miss         text;

create table report_duty (
  delegation_id uuid primary key references team_delegation(id) on delete cascade,
  opened_at     timestamptz not null default now(),
  settled_at    timestamptz
);

create table report_news (
  id                 uuid primary key default gen_random_uuid(),
  delegation_id      uuid not null references report_duty(delegation_id) on delete cascade,
  kind               text not null check (kind in
    ('reported', 'failed', 'timeout', 'stopped', 'lead_stopped', 'lead_closed', 'expired', 'superseded')),
  subject            text not null,
  message_id         uuid,
  next_delegation_id uuid,
  created_at         timestamptz not null default now(),
  constraint report_news_once unique (delegation_id, kind, subject)
);
