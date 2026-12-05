-- 열린 선택 카드(ask)의 나이 부분 색인 — 오래된 선택 카드 닫기 sweep(`loops/permission_expire.rs` `expire_stale_asks`)용.
--
-- sweep 은 1분마다 「답·닫힘 없는 선택 카드 중 N 시간 넘은 것」을 찾는다. 이 색인이 없으면 매번 message 표 전체를 훑는다.
-- 색인에는 아직 열린 카드만 든다(닫히거나 답하면 빠진다) — 크기는 열린 카드 수에 비례한다.
-- sweep 의 WHERE 가 이 술어를 그대로 밝혀 적는다(플래너는 조건이 술어를 함의할 때만 부분 색인을 고른다 — 두 자리를 함께 고친다).
--
-- `concurrently` 가 아닌 이유는 198 과 같다: 마이그레이션 하나가 트랜잭션 하나이고, 대상 행이 적어 쓰기를 막는 시간이 짧다.
create index if not exists message_open_ask_created_idx
  on message (created_at)
  where meta->>'kind' = 'ask'
    and deleted_at is null
    and meta->'ask'->>'closedAt' is null
    and meta->'ask'->'answeredWith' is null;
