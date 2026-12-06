-- CL-4 — 사람 칸 답글 수. 스위치 `HARKROOM_CHAT_LANE=on` 이면 본문 피드·스레드 목록의 답글 수가 작업 로그 칸(`lane = 'work'`) 글을 빼고 센다.
--
-- 규칙: 197 의 reply_count 줄(뿌리 아님·지우지 않음·kind 가 progress·wake 아님) 가운데 `coalesce(lane, 'human') <> 'work'` 인 줄.
-- 칸이 없는 글(null — 옛 글, 찍지 않는 판, 원인을 모르는 글)은 지금처럼 센다(숨기지 않는다).
--
-- 칸은 글을 넣은 **뒤** 같은 tx 의 UPDATE 로 찍힌다(CL-2′ `chat_lane::stamp_post`). 그래서 넣기 트리거는 칸 없는 글로 한 번 더하고,
-- 칸이 바뀌는 UPDATE 에서 그 차이만 더하고 뺀다 — 뿌리를 다시 훑지 않는다(글 쓰기 뜨거운 길).
-- last_reply_at·activity_count·참여자는 바꾸지 않는다(답글 수만 가른다).
--
-- 역할: 197 과 같이 함수는 SECURITY DEFINER(search_path 고정)이고 표에는 아무 역할에도 권한을 더 주지 않는다.
-- `thread_stat_of_human` 은 `thread_stat_of` 와 같은 꼴(같은 out 칸 이름·차례)이라 서버가 스위치에 따라 이름만 바꿔 부른다.

alter table thread_stat add column human_reply_count integer not null default 0;

create or replace function thread_stat_recount(p_root uuid) returns void
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  insert into thread_stat (root_id) values (p_root) on conflict (root_id) do nothing;
  perform 1 from thread_stat where root_id = p_root for update;
  delete from thread_participant where root_id = p_root;
  update thread_stat s
     set reply_count = c.reply_count,
         human_reply_count = c.human_reply_count,
         activity_count = c.activity_count,
         last_reply_at = c.last_reply_at
    from (select count(*) filter (where kind not in ('progress', 'wake'))::int as reply_count,
                 count(*) filter (where kind not in ('progress', 'wake') and coalesce(lane, 'human') <> 'work')::int as human_reply_count,
                 count(*)::int as activity_count,
                 max(created_at) filter (where kind not in ('progress', 'wake')) as last_reply_at
            from message where thread_root_id = p_root and deleted_at is null) c
   where s.root_id = p_root;
  insert into thread_participant (root_id, author_id, last_at)
  select p_root, author_id, max(created_at)
    from message
   where thread_root_id = p_root and deleted_at is null and author_id is not null and kind <> 'system'
   group by author_id;
end $$;
revoke execute on function thread_stat_recount(uuid) from public;

create or replace function thread_stat_on_message() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  if tg_op = 'INSERT' then
    if new.thread_root_id is null or new.deleted_at is not null then
      return null;
    end if;
    insert into thread_stat (root_id, reply_count, human_reply_count, activity_count, last_reply_at)
    values (
      new.thread_root_id,
      case when new.kind not in ('progress', 'wake') then 1 else 0 end,
      case when new.kind not in ('progress', 'wake') and coalesce(new.lane, 'human') <> 'work' then 1 else 0 end,
      1,
      case when new.kind not in ('progress', 'wake') then new.created_at end
    )
    on conflict (root_id) do update
      set reply_count = thread_stat.reply_count + excluded.reply_count,
          human_reply_count = thread_stat.human_reply_count + excluded.human_reply_count,
          activity_count = thread_stat.activity_count + 1,
          last_reply_at = greatest(thread_stat.last_reply_at, excluded.last_reply_at);
    if new.author_id is not null and new.kind <> 'system' then
      insert into thread_participant (root_id, author_id, last_at)
      values (new.thread_root_id, new.author_id, new.created_at)
      on conflict (root_id, author_id) do update
        set last_at = greatest(thread_participant.last_at, excluded.last_at);
    end if;
    return null;
  end if;
  -- UPDATE: 세는 데 쓰는 칸이 바뀌었으면 옛 뿌리·새 뿌리를 다시 센다.
  if old.thread_root_id is not null then
    perform thread_stat_recount(old.thread_root_id);
  end if;
  if new.thread_root_id is not null and new.thread_root_id is distinct from old.thread_root_id then
    perform thread_stat_recount(new.thread_root_id);
  end if;
  return null;
end $$;
revoke execute on function thread_stat_on_message() from public;

-- 칸만 바뀐 UPDATE — 사람 칸 답글 수만 차이로 고친다. 다른 세는 칸이 같이 바뀌면 197 의 갱신 트리거가 뿌리를 다시 센다.
create function thread_stat_on_lane() returns trigger
language plpgsql security definer set search_path = public, pg_temp as $$
declare
  was int := case when coalesce(old.lane, 'human') <> 'work' then 1 else 0 end;
  now_ int := case when coalesce(new.lane, 'human') <> 'work' then 1 else 0 end;
begin
  if new.thread_root_id is null or new.deleted_at is not null or new.kind in ('progress', 'wake') then
    return null;
  end if;
  if old.deleted_at is distinct from new.deleted_at
     or old.kind is distinct from new.kind
     or old.thread_root_id is distinct from new.thread_root_id then
    return null;
  end if;
  if was <> now_ then
    update thread_stat set human_reply_count = greatest(human_reply_count + now_ - was, 0)
     where root_id = new.thread_root_id;
  end if;
  return null;
end $$;
revoke execute on function thread_stat_on_lane() from public;

create trigger thread_stat_lane after update of lane on message
  for each row
  when (old.lane is distinct from new.lane)
  execute function thread_stat_on_lane();

-- 읽기: `thread_stat_of` 와 같은 꼴, 답글 수만 사람 칸.
create function thread_stat_of_human(p_root uuid, out reply_count int, out activity_count int, out last_reply_at text, out participant_ids uuid[])
language sql stable security definer set search_path = public, pg_temp as $$
  select coalesce(s.human_reply_count, 0)::int,
         coalesce(s.activity_count, 0)::int,
         s.last_reply_at::text,
         coalesce((select pg_catalog.array_agg(p.author_id order by p.last_at desc)
                     from thread_participant p where p.root_id = p_root), '{}'::uuid[])
    from (select 1) one
    left join thread_stat s on s.root_id = p_root
$$;

-- 백필: 칸이 찍힌 글이 있는 뿌리만 다시 센다(나머지는 reply_count 와 같다).
update thread_stat s set human_reply_count = s.reply_count;
update thread_stat s
   set human_reply_count = c.n
  from (select thread_root_id, count(*) filter (where kind not in ('progress', 'wake') and coalesce(lane, 'human') <> 'work')::int as n
          from message
         where thread_root_id in (select distinct thread_root_id from message where lane = 'work' and thread_root_id is not null)
           and deleted_at is null
         group by thread_root_id) c
 where s.root_id = c.thread_root_id;
