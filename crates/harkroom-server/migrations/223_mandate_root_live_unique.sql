-- 위임장 머리 글 유일 조건을 「살아 있는 위임장 하나」로 넓히는 첫 단계(expand). 다음 판(224)에서 133 의 unique 제약을 지운다.
--
-- 왜: 위임장이 끝난 스레드(7일 쉼·소유자가 끝냄)에서는 카드 승인으로 새 위임장을 세울 수 없다 — `root_message_id unique` 가
-- 끝난 행과 부딪힌다. 끝난 행은 기록으로 남기고, 살아 있는(ended_at is null) 행만 머리 글당 하나로 묶는다.
--
-- 이 판은 **동작을 바꾸지 않는다**. 133 의 제약은 그대로 두고, 그 옆에 부분 unique index 를 더한다. 새 SQL 의
-- `on conflict (root_message_id) where ended_at is null` 은 PG 가 조건을 만족하는 unique index 로 추론하는데, 부분이 아닌
-- 제약도 그 대상이다 — 그래서 롤링 배포 중 옛 파드(`on conflict (root_message_id)`)와 새 파드가 둘 다 돈다.
-- 제약을 먼저 지우면 옛 파드의 위임장 insert(새 머리 글 올리기 포함)가 실패하므로 지우기는 이 판이 운영에 오른 뒤에 한다.
--
-- 일반 index 는 224 에서 제약이 빠진 뒤에도 root 로 찾기(글을 지울 때 cascade 등)가 끝난 행까지 빨리 찾게 미리 둔다.
-- 지금은 제약 때문에 중복 행이 없으므로 부분 unique index 는 이전 데이터 그대로 만들어진다.
create unique index if not exists mandate_root_live_uidx on mandate (root_message_id) where ended_at is null;
create index if not exists mandate_root_message_id_idx on mandate (root_message_id);
