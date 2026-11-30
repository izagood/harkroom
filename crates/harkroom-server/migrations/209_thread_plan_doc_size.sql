-- 계획판(thread_plan) 문서의 전체 크기 상한(64KiB)을 없앤다.
--
-- 158 이 `doc` 칸에 `check (octet_length(doc::text) <= 65536)` 을 뒀다. 그런데 문서의 크기는 이미 서비스 검증
-- (`core::plan_graph::validate_plan`)이 개수(그룹 200·단계 1,000)와 칸별 길이(제목 120·막힘 사유 300·링크 10개·앞 단계 8개 …)로
-- 묶는다 — 그 상한 안에서 정상으로 자란 계획(단계 100여 개에 링크가 붙은 것)이 64KiB 에서 먼저 막혔고, 제약 위반은 이름 없는
-- 쓰기 실패로만 보였다. 상한은 한 곳(서비스 검증)에만 둔다: 개수 × 칸 길이가 문서 크기의 위쪽 끝이다.
--
-- 제약 이름은 158 의 칸 제약에 Postgres 가 붙인 기본 이름이다. 표를 다시 쓰지 않는다(메타데이터만 바뀐다).
-- 되돌리기: alter table thread_plan add constraint thread_plan_doc_check check (octet_length(doc::text) <= 65536) not valid;
alter table thread_plan drop constraint if exists thread_plan_doc_check;
