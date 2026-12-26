-- 건 사람별로 가르는 PR 감시와 스위치 시험의 일(`core/wake_origin.rs`) — **적기만** 한다: 읽어 권한을 판정하는 곳은 없다.
--
-- - `pr_watch_work`: 감시 구독(감시·에이전트·스레드)을 건 턴의 일을 **갈래마다 한 줄**로 적는다. 구독 열쇠는 그대로라 한 구독에 여러 사람의
--   턴이 얹힐 수 있다 — 소식이 오면 갈래마다 감시 줄 하나·깨움 하나가 서고, 저마다 제 일만 잇는다.
--   - `lane`: 시킨 사람과 그 일의 사슬에 든 담당 소유자들. 빈 글자는 「모름」이다(그 갈래의 `auth_work_id` 는 늘 비어 있다).
--     같은 갈래로 다시 걸면 줄이 늘지 않고 가장 나중에 건 턴의 일로 바뀐다.
--   - 줄이 없는 구독(이 판 앞에 건 감시)은 「모름」이다. 그 구독을 다시 걸면 「모름」 줄도 같이 남긴다 — 앞에 건 사람의 몫이다.
-- - `switch_trial.auth_work_id`: 시험을 연 턴의 일. 결과 알림이 그 일을 잇는다.
--
-- 롤링 배포: 옛 서버는 새 표를 모른 채 같은 구독을 다시 걸 수 있다 — 그 몫은 적히지 않는다. 다시 걸면 만료가 늘어나므로 시간만으로는
--   다 빠졌다고 볼 수 없다: 이 값을 읽는 판정은 이 판이 모두 뜨기 전에 만든 감시(`pr_watch.created_at`)가 더는 열려 있지 않을 때 켠다.
-- 잠금: 새 표 하나, `switch_trial`(작은 표)에 기본값 없는 칸 하나.
-- GRANT(쓰기 역할): `select, insert, update (auth_work_id, armed_at) on pr_watch_work`. 없으면 감시로 깬 턴의 일만 비운다.
--   `update (auth_work_id) on agent_wake`: 한도 대기에 다른 일이 기댈 때 예약의 일을 비운다. 없으면 기대지 않고 따로 건다.
--   `switch_trial` 의 insert 는 표 단위라 새 칸도 덮는다.
-- 되돌리기: drop table pr_watch_work; alter table switch_trial drop column auth_work_id;
create table pr_watch_work (
  watch_id       uuid not null,
  account_id     uuid not null,
  thread_root_id uuid not null,
  lane           text not null,
  auth_work_id   uuid,
  armed_at       timestamptz not null default now(),
  primary key (watch_id, account_id, thread_root_id, lane),
  foreign key (watch_id, account_id, thread_root_id)
    references pr_watch_subscriber (watch_id, account_id, thread_root_id) on delete cascade,
  constraint pr_watch_work_unknown_lane check ((lane = '') = (auth_work_id is null))
);
alter table switch_trial add column auth_work_id uuid;
