-- 스레드 이어 가기 — 새 스레드가 「앞 스레드」 하나를 가리키는 줄.
--
-- 스레드가 길어져 새 스레드로 옮기면 지금은 링크 한 줄만 넘어간다. 앞 스레드의 결정 장부(245)·요지판(254)은
-- 새 스레드의 턴에 실리지 않아, 이미 정한 것을 다시 묻거나 틀리게 다시 정한다. 이 표가 그 이음이다.
-- - 한 스레드(root_id)는 앞 스레드(from_root_id)를 **하나만** 가진다. 한 번 적으면 바꾸지 않는다(insert 만).
-- - 넘어가는 것은 **참조**다 — 줄을 복사하지 않는다. 읽는 쪽이 사슬을 따라 앞 스레드의 살아 있는 줄을 그때그때 합친다
--   (앞 스레드에서 줄이 뒤집히면 새 스레드에서도 빠진다).
-- - 읽기는 같은 채널의 앞 스레드만 따른다(가시성이 같다). 채널이 다른 줄은 쓰기에서 막고, 글이 옮겨져 어긋나도 읽기가 건너뛴다.
-- - 사슬 깊이는 읽기에서 3까지(`thread_chain::CHAIN_MAX`).
--
-- 쓰기 역할 GRANT: `thread_continuation` select·insert. 읽기는 읽기 역할(pg_read_all_data).
create table thread_continuation (
  root_id uuid primary key references message(id) on delete cascade,
  from_root_id uuid not null references message(id) on delete cascade,
  created_by uuid not null references account(id) on delete cascade,
  created_at timestamptz not null default now(),
  check (root_id <> from_root_id)
);
-- message·account 를 가리키는 외래키는 앞자리 색인이 있어야 한다(123, messageFkIndexes.test).
create index thread_continuation_from on thread_continuation (from_root_id);
create index thread_continuation_created_by on thread_continuation (created_by);
