-- 실행 자격 한 목록(Run 탭 2안)의 자리 둘. 이 마이그레이션만으로는 자격을 고르는 동작이 바뀌지 않는다.
--
-- 1) `agent_exec_credential.position` — 한 에이전트의 허용 목록 안 순서(0 이 맨 앞). 맨 앞 줄이 기본 자격이다.
--    - 칸은 처음부터 기본값(큰 수)을 갖는다: 이 칸을 모르는 앞선 서버 판이 판올림 도중 넣은 줄도 값을 갖고 목록 맨 뒤에 선다.
--    - 있던 줄은 「지금 기본 줄 → 넣은 때 → id」 순서로 0 부터 채운다. 그래서 지금 기본 줄이 맨 앞이 된다.
--      채우는 것은 **모든 줄이 아직 기본값인 에이전트**뿐이다 — 한 번 채웠거나 사람이 순서를 정한 목록은 다시 돌려도 그대로다.
--    - 값이 겹쳐도 된다(유일 조건 없음). 읽는 쪽이 `position, is_default desc, added_at, credential_id` 로 순서를 정한다.
--    - `is_default` 는 그대로 둔다 — 앞선 판과 지금의 고르기가 읽는다. 순서를 바꾸는 길이 맨 앞 줄과 같이 맞춘다.
-- 2) `exec_credential_limit` — 「이 자격 줄은 그때까지 한도」 표지. 자격 줄 하나에 많아야 한 줄.
--    - 풀 줄은 자격 줄이 이미 기기 하나에 묶여 있어(`exec_credential.operator_id`) 자격 줄 id 가 곧 (자격, 기기)다.
--    - 풀리는 때는 적은 때부터 하루를 넘지 못한다(조건으로 막는다).
--    - 이 표를 읽고 쓰는 길은 뒤 판에서 붙는다. 이 판은 표만 만든다.
--
-- 다시 돌려도 같다(`if not exists`, 채우기는 손대지 않은 목록만).
-- 쓰기 역할 GRANT: `agent_exec_credential` 은 표 단위 UPDATE 가 이미 있어 새로 줄 것 없음.
--   `exec_credential_limit` 의 GRANT 는 그 표를 쓰는 판이 나갈 때 함께 적는다.
alter table agent_exec_credential
  add column if not exists position integer not null default 1000000;

update agent_exec_credential a
   set position = r.n
  from (select agent_id, credential_id,
               (row_number() over (partition by agent_id
                                   order by is_default desc, added_at, credential_id) - 1)::integer as n
          from agent_exec_credential) r
 where a.agent_id = r.agent_id and a.credential_id = r.credential_id
   and not exists (select 1 from agent_exec_credential z
                    where z.agent_id = a.agent_id and z.position <> 1000000);

create index if not exists agent_exec_credential_order_idx
  on agent_exec_credential (agent_id, position);

create table if not exists exec_credential_limit (
  credential_id uuid primary key references exec_credential(id) on delete cascade,
  reason        text not null check (reason in ('quota', 'key_cap')),
  until         timestamptz not null,
  noted_at      timestamptz not null default now(),
  check (until <= noted_at + interval '25 hours')
);
