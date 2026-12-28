-- 이어진 모델 거절 횟수 — 「모델이 없거나 쓸 수 없다」로 끝난 턴이 그 부름에서 몇 번 이어졌나(`core/turn_lease.rs` 의 `note_model_reject`).
--
-- 러너는 같은 부름에서 세 번 이어지면 다시 시도하지 않는다. 횟수를 깨움 행에 두어 러너가 다시 뜨거나 다른 기기가 이어받아도 잇는다.
-- 새 부름은 새 깨움 행이라 0 부터 센다. 다른 까닭으로 끝난 턴이 끼면 0 으로 돌아간다.
--
-- 롤링 배포: 상수 기본값이라 옛 서버의 insert·update 가 그대로 돈다.
-- 잠금: `wake` 에 ACCESS EXCLUSIVE 를 잠깐. 상수 기본값이라 행을 다시 쓰지 않는다. 인덱스 없음.
-- GRANT: `wake` 는 쓰기 역할에 표 단위 SELECT·UPDATE 가 있어 더할 것이 없다.
-- 되돌리기: alter table wake drop column model_rejects;
alter table wake
  add column model_rejects integer not null default 0;
