-- 「내 차례」 카드마다의 「봤음」 한 칸. 이 마이그레이션만으로는 동작이 바뀌지 않는다.
--
-- `inbox_view_cursor.seen_cards` — `{ "<글 id>": <본 때, epoch 밀리초> }`. `PUT /inbox/today/seen { cards }` 가 더하고,
--   쓸 때마다 30일 지난 것을 버리고 최근 1,000개만 남긴다. 열린 카드는 200개까지만 목록에 서므로 넉넉하다.
--   - 카드만 본 계정의 새 줄은 `seen_at` 을 epoch 로 둔다(= 「목록 전체를 본 적 없음」). 읽는 쪽이 그렇게 푼다.
--
-- 새 GRANT 는 없다 — 쓰기 역할은 이 표 전체의 INSERT·UPDATE 를 이미 가진다(`write::REQUIRED_PRIVILEGES`).
-- 다시 돌려도 같다(`if not exists`). 상수 기본값이라 표를 다시 쓰지 않는다.
alter table inbox_view_cursor
  add column if not exists seen_cards jsonb not null default '{}'::jsonb;
