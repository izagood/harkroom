-- 막힌 지 30분에 카드를 세웠다면 하루 몇 장이었을까 — `HARKROOM_DELEGATION_STUCK` 의 기록(`delegation_block`)으로 센다. 읽기만 한다.
-- 막힌 자리마다 한 장이다. 같은 위임에서 담당과 PR 이 함께 막혔으면 PR 쪽 한 장만 센다. 날짜는 30분째가 된 때의 KST 날짜다.
select ((b.blocked_since + interval '30 minutes') at time zone 'Asia/Seoul')::date as day,
       b.stage,
       count(*) as cards
  from delegation_block b
 where coalesce(b.cleared_at, now()) - b.blocked_since >= interval '30 minutes'
   and not (b.stage = 'agent' and exists (
         select 1 from delegation_block p
          where p.delegation_id = b.delegation_id and p.stage <> 'agent'
            and coalesce(p.cleared_at, now()) - p.blocked_since >= interval '30 minutes'
            and p.blocked_since < coalesce(b.cleared_at, now())
            and coalesce(p.cleared_at, now()) > b.blocked_since))
 group by 1, 2
 order by 1 desc, 2;
