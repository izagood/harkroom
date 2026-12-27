-- 턴 맥락 층의 구조 지표 — 스레드 길이 구간별 집계. **읽기 전용**이고 본문·id·이름은 내지 않는다(수와 비율만).
--
--   psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1 -f crates/harkroom-server/scripts/thread-context-metrics.sql
--
-- 쓰는 법: 층을 고치기 전에 한 번, 운영에 반영한 뒤 같은 명령으로 한 번 돌려 두 출력을 견준다.
-- 특정 스레드·사람·에이전트를 고르지 않는다 — 에이전트 답이 하나라도 있는 모든 스레드를 길이 구간으로 묶는다.
-- 구간은 채팅 줄기(사람 칸의 에이전트 글, 최근 창이 세는 것과 같은 글) 수: 1–49 · 50–199 · 200+.
--
-- | 지표 | 무엇을 재나 | 좋아지는 방향 |
-- |---|---|---|
-- | A 최근 창 | 최근 12칸 중 실패 줄·되풀이 글(같은 작성자·접은 본문 앞 160자)이 차지한 칸 — 옛 규칙(그대로 12칸)과 접는 규칙을 같은 자료로 나란히 | 소음 칸 ↓ · 창이 닿는 글 범위 ↑ |
-- | B 결정 장부 | 살아 있는 줄 수, 구간이 멘션 토큰 가운데를 자르는 줄(broken)·근거 글이 고쳐진 줄(stale) 비율 | broken ↓ |
-- | C 줄 수명 | (lifespan 칸이 있을 때) 한 번짜리 줄의 비율과 그중 답이 서서 닫힌 비율 | 닫힌 비율 ↑ |
-- | D 요지판 | (thread_fact 표가 있을 때) 스레드당 살아 있는 줄 수·조건 칸 채움 비율·층 글자 수 어림(상한 2,000자와 견줌) | 조건 채움 ↑ |
--
-- 계획판 「다음」 줄에 단계 제목이 실리는지는 DB 에 없는 값(싣는 글자)이라 여기서 재지 않는다 — `turn.context` 문서 표본으로 본다.
-- 판정식은 서버 코드와 같은 뜻으로 맞췄다: 채팅 줄기 = `turn_context_recent.rs` 의 chat_where, broken = `thread_decision.rs` 의 cuts_mention.
\set ON_ERROR_STOP on
\pset footer off
-- 임시 뷰 둘(세션이 끝나면 사라진다)을 만든 뒤 거래를 읽기 전용으로 잠근다 — 그 뒤로는 어떤 쓰기도 거절된다.
begin;

create temporary view tcm_chat as
select m.thread_root_id as root, m.id, m.seq, m.author_id,
       coalesce(m.meta->>'kind', '') = 'failure' as failure,
       left(regexp_replace(btrim(m.body), '\s+', ' ', 'g'), 160) as head
from message m join account a on a.id = m.author_id
where m.thread_root_id is not null and m.deleted_at is null and m.kind = 'user'
  and m.lane = 'human' and a.kind <> 'human';

create temporary view tcm_thread as
select root, count(*) as n,
       case when count(*) < 50 then '1) 1-49' when count(*) < 200 then '2) 50-199' else '3) 200+' end as bucket
from tcm_chat group by root;

set transaction read only;

\echo
\echo '== A. 최근 창(12칸) — 옛 규칙의 소음 칸과 접는 규칙의 닿는 범위 =='
with ranked as (
  select c.*, row_number() over (partition by root order by seq desc) as rn from tcm_chat c
), old_win as (
  -- 옛 규칙: 최근 12개를 그대로 싣는다. 소음 = 실패 줄 + (실패가 아닌 글 가운데) 같은 창의 더 새 글과 작성자·머리가 같은 글.
  select root, count(*) as slots,
         count(*) filter (where failure) as fails,
         count(*) filter (where not failure and exists (
           select 1 from ranked n where n.root = r.root and n.rn < r.rn and n.rn <= 12 and not n.failure
             and n.author_id = r.author_id and n.head = r.head)) as dups
  from ranked r where rn <= 12 group by root
), folded as (
  -- 접는 규칙: 실패 줄을 빼고, 같은 작성자·머리는 가장 새 글만 남긴 뒤 12개. 그 12번째 글이 원래 몇 번째 글이었나(닿는 범위).
  select root, max(rn) as reach from (
    select root, rn, row_number() over (partition by root order by rn) as k from (
      select distinct on (root, author_id, head) root, rn from ranked
      where not failure and rn <= 36 order by root, author_id, head, rn
    ) d
  ) x where k <= 12 group by root
)
select t.bucket as "구간", count(*) as "스레드",
       round(avg(o.slots), 1) as "창 칸(평균)",
       round(100.0 * sum(o.fails) / nullif(sum(o.slots), 0), 1) as "실패 줄 %",
       round(100.0 * sum(o.dups) / nullif(sum(o.slots), 0), 1) as "되풀이 %",
       round(100.0 * count(*) filter (where o.fails + o.dups >= 4) / count(*), 1) as "소음 4칸+ 스레드 %",
       round(avg(f.reach), 1) as "접은 뒤 닿는 글 수(평균)",
       max(f.reach) as "최대"
from tcm_thread t join old_win o using (root) left join folded f using (root)
group by t.bucket order by t.bucket;

\echo
\echo '== B. 결정 장부 — 살아 있는 줄의 broken·stale =='
with live as (
  select d.thread_root_id as root, d.span_start as s, d.span_end as e, m.body,
         (m.edited_at is distinct from d.source_edited_at) as stale
  from thread_decision d join message m on m.id = d.source_message_id
  where d.superseded_by is null and m.deleted_at is null
), flagged as (
  select root, stale,
         -- 구간의 어느 한 끝이 저장된 멘션 토큰 `<@uuid>` 안쪽에 걸렸는가.
         (   (left(body, s) ~ '(<|<@[0-9a-fA-F-]{0,36})$' and substr(body, s + 1) ~ '^(@[0-9a-fA-F-]{36}|[0-9a-fA-F-]{0,36})>')
          or (left(body, e) ~ '(<|<@[0-9a-fA-F-]{0,36})$' and substr(body, e + 1) ~ '^(@[0-9a-fA-F-]{36}|[0-9a-fA-F-]{0,36})>')
         ) as broken
  from live
), per as (
  select root, count(*) as lines, count(*) filter (where broken) as broken, count(*) filter (where stale) as stale
  from flagged group by root
)
select coalesce(t.bucket, '0) 에이전트 답 없음') as "구간", count(*) as "장부 있는 스레드",
       sum(p.lines) as "살아 있는 줄",
       percentile_disc(0.5) within group (order by p.lines) as "줄 수 p50",
       max(p.lines) as "최대",
       round(100.0 * sum(p.broken) / nullif(sum(p.lines), 0), 1) as "broken %",
       round(100.0 * sum(p.stale) / nullif(sum(p.lines), 0), 1) as "stale %"
from per p left join tcm_thread t using (root)
group by 1 order by 1;

select exists(select 1 from information_schema.columns
              where table_schema = current_schema() and table_name = 'thread_decision' and column_name = 'lifespan') as has_lifespan \gset
\echo
\echo '== C. 줄 수명 — 한 번짜리 줄과 닫힌 비율 =='
\if :has_lifespan
with live as (
  select d.thread_root_id as root, d.lifespan,
         (d.lifespan = 'answered' and exists (
            select 1 from message r
            where coalesce(r.thread_root_id, r.id) = d.thread_root_id and r.author_id = d.author_id
              and r.deleted_at is null and r.meta->>'kind' = 'report' and r.created_at > m.created_at)) as closed
  from thread_decision d join message m on m.id = d.source_message_id
  where d.superseded_by is null and m.deleted_at is null
)
select coalesce(t.bucket, '0) 에이전트 답 없음') as "구간", count(*) as "살아 있는 줄",
       round(100.0 * count(*) filter (where l.lifespan = 'answered') / count(*), 1) as "한 번짜리 %",
       round(100.0 * count(*) filter (where l.closed) / nullif(count(*) filter (where l.lifespan = 'answered'), 0), 1) as "그중 닫힘 %"
from live l left join tcm_thread t using (root)
group by 1 order by 1;
\else
\echo '(thread_decision.lifespan 칸이 아직 없다 — 반영 뒤 다시 잰다)'
\endif

select to_regclass('thread_fact') is not null as has_fact \gset
\echo
\echo '== D. 요지판 — 줄 수·조건 칸·층 글자 수 어림 =='
\if :has_fact
with per as (
  select thread_root_id as root, count(*) as lines,
         count(*) filter (where condition is not null) as with_cond,
         count(*) filter (where kind in ('state', 'caution')) as optional_kind,
         count(*) filter (where kind in ('state', 'caution') and condition is not null) as optional_filled,
         -- 한 줄 = 글 + 조건 + 꼬리(종류 표지·출처 링크 어림 80자).
         sum(char_length(body) + coalesce(char_length(condition), 0) + 80) as chars
  from thread_fact where superseded_by is null group by thread_root_id
)
select coalesce(t.bucket, '0) 에이전트 답 없음') as "구간", count(*) as "요지판 있는 스레드",
       percentile_disc(0.5) within group (order by p.lines) as "줄 수 p50",
       max(p.lines) as "최대",
       round(100.0 * sum(p.with_cond) / nullif(sum(p.lines), 0), 1) as "조건 채움 %",
       round(100.0 * sum(p.optional_filled) / nullif(sum(p.optional_kind), 0), 1) as "조건이 선택인 종류의 채움 %",
       percentile_disc(0.95) within group (order by p.chars) as "층 글자 수 p95",
       round(100.0 * count(*) filter (where p.chars > 2000) / count(*), 1) as "상한 2,000자 넘는 스레드 %"
from per p left join tcm_thread t using (root)
group by 1 order by 1;
\else
\echo '(thread_fact 표가 아직 없다 — 반영 뒤 다시 잰다)'
\endif

rollback;
