-- 명령 승인 카드의 새 길이 둘(이번 실행만 · 7일)과, 승인할 때 적어 두는 파일 해시(`core/approval_line.rs`).
--
-- - `permission_request.grant_mode` 에 `turn`·`week` 를 더한다. 값만 넓힌다.
-- - `permission_request.noted_digests` — 요청할 때 잰 `Makefile`·`package.json` 의 `[{path, sha256}]`. 실행 기록에 「승인 뒤 바뀜」을
--   적는 데만 쓴다. 승인을 여닫는 `file_digests` 와 섞지 않는다. 비어 있으면 「견줄 수 없음」이다.
--
-- GRANT(쓰기 역할): `update (noted_digests) on permission_request`. 없으면 스위치 `HARKROOM_JUDGE` 가 `on` 이어도 적지 않고 카드는 선다.
alter table permission_request drop constraint if exists permission_request_grant_mode_check;
alter table permission_request add constraint permission_request_grant_mode_check
  check (grant_mode in ('once', 'hour', 'turn', 'week'));
alter table permission_request add column if not exists noted_digests jsonb;
