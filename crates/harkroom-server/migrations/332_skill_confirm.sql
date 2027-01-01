-- 설정을 맡은 에이전트가 스킬을 바로 만들고 고치는 것(`core/setting_skill.rs`)의 바탕 — 사람이 마지막으로 확인한 본문과 이전 판.
--
-- - `workspace_skill.unconfirmed_at`: 지금 본문을 사람이 아직 확인하지 않았다(에이전트가 바로 쓴 때). null 이면 사람이 승인한 본문이다.
-- - `workspace_skill.confirmed_body`: 그동안 설정을 맡은 에이전트에게 줄, 마지막으로 확인된 본문. 확인된 적이 없으면 null 이고, 그 에이전트들은
--   이 스킬을 받지 않는다. 다른 에이전트는 늘 지금 본문을 받는다.
-- - `workspace_skill_revision`: 덮인 본문. 스킬마다 최근 20개만 둔다. 스킬을 지우면 함께 사라진다(지운 본문은 `setting_change` 에 남는다).
--
-- 롤링 배포: null 허용 칸 둘과 새 표라 옛 서버는 모른 채 돈다. 채우기는 없다. 잠금: `workspace_skill` 에 ACCESS EXCLUSIVE 를 잠깐(다시 쓰지 않는다).
-- GRANT(쓰기 역할):
--   grant delete on workspace_skill to <쓰기 역할>;
--   grant select, insert, delete on workspace_skill_revision to <쓰기 역할>;
--   없으면 에이전트가 스킬을 바꾸는 것만 `skill_change_unavailable` 로 거절되고, 제안은 이전 판을 남기지 않은 채 전처럼 된다.
-- 되돌리기: drop table workspace_skill_revision; alter table workspace_skill drop column unconfirmed_at, drop column confirmed_body;
alter table workspace_skill
  add column unconfirmed_at timestamptz,
  add column confirmed_body text,
  add constraint workspace_skill_confirmed_body_check check (confirmed_body is null or unconfirmed_at is not null);

create table workspace_skill_revision (
  id         bigint generated always as identity primary key,
  slug       text not null references workspace_skill(slug) on delete cascade,
  body       text not null,
  written_by uuid not null,
  written_at timestamptz not null,
  saved_at   timestamptz not null default now()
);
create index workspace_skill_revision_slug_idx on workspace_skill_revision (slug, id desc);
