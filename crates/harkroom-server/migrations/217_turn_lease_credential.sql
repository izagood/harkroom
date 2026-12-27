-- 턴이 실제 쓴 자격(s307 ②). 턴 답(`POST /agent/exec-combo/credential`)이 고른 자격 줄 id 를 그 턴의 임대에 적는다.
-- 그 턴이 올리는 글은 이 칸을 읽어 `meta.credentialId` 로 싣는다 — 사람이 「이 답은 어느 자격으로 돌았나」를 글에서 본다.
--
-- - 자격 줄이 지워지면 null 이 된다(set null). 임대 줄은 지우지 않는다.
-- - 적기·읽기는 둘 다 실패해도 턴·글을 막지 않는다(표시용 칸). 그래서 이 칸의 권한은 기동 권한 검사 목록에 넣지 않는다.
-- - 쓰기 역할 GRANT(운영 반영 전에 넣는다 — 없으면 칸만 비고 동작은 그대로다):
--     grant select (credential_id, created_at), update (credential_id) on secret_turn_lease to <쓰기 역할>;
--   (글 길은 최근 임대를 `created_at` 으로 고른다. 나머지 칸은 `agent_secret_reveal.rs` 머리의 GRANT 에 이미 있다.)
alter table secret_turn_lease
  add column if not exists credential_id uuid references exec_credential(id) on delete set null;
