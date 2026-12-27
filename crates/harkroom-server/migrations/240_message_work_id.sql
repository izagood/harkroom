-- CL-9 N5 — 글을 일에 붙인다. 작업 로그 칸 글이 어느 작업(`work`, 177)의 글인지 글 행에 적는다.
--
-- 쓰는 곳(서버 `core/message_work.rs`, 글 쓰기 tx 안):
--   · 작업 로그 칸 에이전트 답글 — INSERT 때 쓴 이의 그 스레드 열린 작업(위임으로 받은 하위 작업이 먼저).
--   · 위임 글 — 같은 tx 에서 위임 하위 작업을 세운 뒤 첫 하위 작업으로 UPDATE.
-- 새 글만 채운다. 옛 글은 비어 있고(null) N2(옛 글 이관)가 채운다. 채팅 칸 글은 비운다.
--
-- 작업 행이 지워지면 글은 남고 칸만 빈다(on delete set null). 작업 로그 피드는 (work_id, seq) 로 읽는다.
-- 빈 칸에는 인덱스를 두지 않는다(부분 인덱스) — 옛 글 10만 줄이 비어 있어 바로 선다.
--
-- 되돌리기: 서버 이미지를 먼저 이 칸을 모르는 판으로 내린 뒤(글 INSERT 가 이 칸을 싣는다)
--   `drop index if exists message_work_id_idx; alter table message drop column if exists work_id;`
-- 권한: 글 쓰기 역할에 `insert (work_id)`·`update (work_id) on message` 가 필요하다. 표 단위 insert·update 가 있으면 덮인다.

alter table message add column work_id uuid references work(id) on delete set null;

create index message_work_id_idx on message (work_id, seq) where work_id is not null;
