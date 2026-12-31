-- 멈춘 일 기록(`HARKROOM_STALLED_WORK`)에서 날짜별 수치를 뽑는다. 읽기만 한다. 날짜는 KST 다. 아래 일이 멈춰 멈춘 줄(`child`)은 뺀다.
-- 화면도 알림도 아직 없으므로 「알렸다면」으로 센다: 멈춘 지 30분이 된 때(이미 넘겨서 찾았으면 찾은 때)에 알렸다고 친다.
--   alert          알렸을 줄의 수(까닭별)          spans          찾은 멈춤 전체
--   cleared_early  알리기 전에 저절로 풀린 수         false_alarm    알린 뒤 10분 안에 풀렸을 수(헛알림)
--   no_person      받을 사람을 못 찾은 수           had_card       서버가 세운 멈춤 카드와 겹친 수
--   at_once        한 사람에게 한때 보였을 줄 수의 최댓값
--   asked_first    멈춤을 찾은 뒤 풀리기 전에 사람이 그 스레드에 글을 쓴 수
--   asked_unseen   안 끝난 일이 있고 30분 넘게 조용하던 스레드에 사람이 글을 썼는데 그때 찾아 둔 멈춤이 없던 수. 새 부탁도 섞이므로 놓친 일의 상한이다.
--   unknown        훑기 한 번에서 가리지 못한 일의 최댓값(까닭별)     quiet  답만 하고 끝났다고 적지 않은 일의 최댓값
--   sweeps·cut·missed·ms_p50·ms_p95·ms_max   훑은 수, 시간 상한에 걸린 수, 상한 밖이라 못 본 일의 최댓값, 훑는 시간
with s as (
  select *, greatest(since + interval '30 minutes', first_at) as alert_at, coalesce(cleared_at, 'infinity') as until
    from stalled_span where why <> 'child'
), d as (
  select (at at time zone 'Asia/Seoul')::date as day, * from stalled_sweep
), k as (
  select d.day, c.key, max(c.value::int8) as n from d cross join lateral jsonb_each_text(d.counts) c group by 1, 2
), asked as (
  select m.created_at, m.thread_root_id from message m join account a on a.id = m.author_id and a.kind = 'human'
   where m.kind = 'user' and m.deleted_at is null and m.created_at >= (select min(at) from stalled_sweep)
     and m.thread_root_id in (select thread_root_id from work)
)
select * from (
  select (alert_at at time zone 'Asia/Seoul')::date as day, 'alert' as metric, why as detail, count(*)::int8 as n from s where until > alert_at group by 1, 3
  union all select (first_at at time zone 'Asia/Seoul')::date, 'spans', '', count(*) from s group by 1
  union all select (first_at at time zone 'Asia/Seoul')::date, 'cleared_early', cleared_how, count(*) from s where until <= alert_at group by 1, 3
  union all select (alert_at at time zone 'Asia/Seoul')::date, 'false_alarm', cleared_how, count(*) from s
             where until > alert_at and until <= alert_at + interval '10 minutes' group by 1, 3
  union all select (alert_at at time zone 'Asia/Seoul')::date, 'no_person', '', count(*) from s where until > alert_at and person_id is null group by 1
  union all select (alert_at at time zone 'Asia/Seoul')::date, 'had_card', '', count(*) from s where until > alert_at and card group by 1
  union all select x.day, 'at_once', '', max(x.n) from (
             select (a.alert_at at time zone 'Asia/Seoul')::date as day, count(*) as n from s a join s b on b.person_id = a.person_id
                and b.alert_at <= a.alert_at and b.until > a.alert_at where a.until > a.alert_at group by a.id, a.alert_at) x group by 1
  union all select (q.created_at at time zone 'Asia/Seoul')::date, 'asked_first', '', count(*) from asked q
             where exists (select 1 from s where s.thread_root_id = q.thread_root_id and q.created_at between s.first_at and s.until) group by 1
  union all select (q.created_at at time zone 'Asia/Seoul')::date, 'asked_unseen', '', count(*) from asked q
             where not exists (select 1 from stalled_span x where x.thread_root_id = q.thread_root_id
                                  and q.created_at between x.first_at and coalesce(x.cleared_at, 'infinity'))
               and not exists (select 1 from message p where (p.thread_root_id = q.thread_root_id or p.id = q.thread_root_id)
                                  and p.created_at < q.created_at and p.created_at > q.created_at - interval '30 minutes')
               and exists (select 1 from work w where w.thread_root_id = q.thread_root_id and w.created_at < q.created_at - interval '30 minutes'
                                  and coalesce(w.closed_at, 'infinity') > q.created_at) group by 1
  union all select day, split_part(key, '.', 2), split_part(key, '.', 1) || '.' || split_part(key, '.', 3), n from k
             where split_part(key, '.', 2) in ('unknown', 'quiet')
  union all select day, 'sweeps', '', count(*) from d group by 1
  union all select day, 'cut', '', count(*) filter (where cut) from d group by 1
  union all select day, 'missed', '', max(missed) from d group by 1
  union all select day, 'ms_p50', '', percentile_disc(0.5) within group (order by ms) from d group by 1
  union all select day, 'ms_p95', '', percentile_disc(0.95) within group (order by ms) from d group by 1
  union all select day, 'ms_max', '', max(ms) from d group by 1
) r order by day desc, metric, detail;
