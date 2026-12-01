-- 계획판(thread_plan)에 「진행 판정에 쓰는 칸만 뽑은 요약」(digest)과 문서 크기(doc_bytes)를 저장 칸으로 둔다.
--
-- 목록 한 쪽(머리 행마다)과 연결 그룹의 자식 계획은 진행률(끝·전체·진행·막힘·대기)만 세면 되는데, 지금까지는 그때마다
-- 문서(`doc`) 전체를 읽었다 — 제목·막힘 사유·링크까지. 요약은 판정이 읽는 칸만 담는다:
--   그룹 = id · dependsOn · linkedRootId      단계 = id · state · groupId · dependsOn
-- 순서는 문서 그대로다. 요약의 크기는 개수 상한(그룹 200·단계 1,000)과 앞 단계 수로만 정해지고 글 길이와는 무관하다.
--
-- 생성 칸(stored)이라 문서를 고치는 어떤 길도 요약을 빠뜨릴 수 없고, 옛 판 서버가 쓴 행도 DB 가 채운다(있던 행은 이 문장이
-- 채운다 — 표를 한 번 다시 쓴다. 계획판은 스레드당 한 줄인 작은 표다).
-- `doc_bytes` 는 계획 진행 루프가 한 번에 읽는 문서의 총량을 묶는 데 쓴다(문서를 풀지 않고 크기를 안다).
--
-- 권한: 새 칸은 SELECT 만 있으면 된다(생성 칸은 쓸 수 없다). 표 단위 SELECT 를 가진 역할은 그대로 읽는다.
-- 되돌리기: alter table thread_plan drop column digest, drop column doc_bytes; drop function thread_plan_digest(jsonb);
create or replace function thread_plan_digest(doc jsonb) returns jsonb
language sql immutable parallel safe
as $$
  select jsonb_build_object(
    'groups', case when jsonb_typeof(doc->'groups') = 'array' then coalesce((
        select jsonb_agg(jsonb_build_object(
                 'id', g->'id', 'dependsOn', g->'dependsOn', 'linkedRootId', g->'linkedRootId') order by n)
          from jsonb_array_elements(doc->'groups') with ordinality as t(g, n)), '[]'::jsonb)
      else '[]'::jsonb end,
    'steps', case when jsonb_typeof(doc->'steps') = 'array' then coalesce((
        select jsonb_agg(jsonb_build_object(
                 'id', s->'id', 'state', s->'state', 'groupId', s->'groupId', 'dependsOn', s->'dependsOn') order by n)
          from jsonb_array_elements(doc->'steps') with ordinality as t(s, n)), '[]'::jsonb)
      else '[]'::jsonb end)
$$;

alter table thread_plan
  add column digest jsonb generated always as (thread_plan_digest(doc)) stored,
  add column doc_bytes integer generated always as (octet_length(doc::text)) stored;
