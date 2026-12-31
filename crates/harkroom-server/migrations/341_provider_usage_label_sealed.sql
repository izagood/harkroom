-- 341 — 구독 사용량의 계정 이름(팀 이름이나 메일)을 암호문으로만 둔다(소유자 결정 2026-12-31).
--
-- DB 전체를 뜨는 물리 백업은 표 하나를 빼지 못한다. 줄을 지워도 옛 백업에는 남으므로, 백업만으로는 이름을 읽지 못하게 한다.
--
-- - 평문 칸 `label` 을 없애고 `label_sealed` 를 둔다. 칸 이름을 바꿨으므로 앞 판 서버가 섞여 돌아도 평문이 적히지 않는다 — 앞 판의
--   이 기능만 오류가 난다.
-- - 꼴: 판 번호 1바이트(1) + 난수 12바이트 + 암호문 + 인증표 16바이트(AES-256-GCM). 이름은 120자(UTF-8 480바이트)까지라 30~509바이트다.
--   키는 서버 환경(`HARKROOM_MACHINE_ID_KEY`)에서 만들고 DB 에 두지 않는다(`core::provider_usage::label`).
-- - 있던 줄은 비운다. 다시 재면 생기는 값이고, 칸만 지우면 앞 줄의 바이트가 표 파일에 남는다.
--
-- 쓰기 역할 GRANT: 새로 줄 것이 없다(340 의 표 단위 권한이 새 칸도 덮는다).
-- 되돌리기: truncate provider_usage; alter table provider_usage drop column label_sealed,
--             add column label text check (char_length(label) between 1 and 120);
--           한 뒤 서버를 앞 판으로 돌린다. 평문으로 돌아가므로 쓰기 역할의 권한을 먼저 거둔다.

truncate table provider_usage;

alter table provider_usage
  drop column if exists label,
  add column if not exists label_sealed bytea check (octet_length(label_sealed) between 30 and 509);
